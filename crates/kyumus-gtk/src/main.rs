//! Kyumus: an art-first, bit-perfect player for the music you own.
//!
//! Usage: `kyumus [--data-dir DIR]`
//!
//! Development options (for screenshots and timing):
//! `--open album:ID|play:ALBUM_ID|cd:[TRACKS]|press:LABEL|sheet:|prefs:|artist:ID|genre:ID|section:NAME|pair:|menu:TOOLTIP|search:TEXT|import:PATH|confirm:|action:GROUP.NAME|wait:MS` (repeatable),
//! `--size WxH`, `--dark`, `--light`, `--screenshot FILE.png` (then quit),
//! `--no-scan` (leave the index as it is), `--open bench:` (scroll benchmark),
//! and `KYUMUS_DEBUG=1` to print page timings.

mod about;
mod accent;
mod analog_ui;
mod appearance;
mod cd_ui;
mod covers;
mod ctx;
mod db;
mod diag;
mod discogs_ui;
mod edit;
mod equalizer_ui;
mod favourites_ui;
mod format;
mod i18n;
mod import_settings;
mod lyrics_ui;
mod mpris;
mod pages;
mod phone_ui;
mod playback;
mod player_ui;
mod prefs;
mod prefs_organise;
mod shortcuts;
mod spectrum_ui;
mod user_tags_ui;
mod widgets;
mod window;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use adw::{gio, glib};
use gtk::{gdk, graphene};
use kyumus_library::Paths;

use crate::db::{Command, Db, Scanner};
use crate::window::Section;

/// Placeholder ID until the project picks its own reverse-DNS name.
pub const APP_ID: &str = "io.github.kyumus.Kyumus";
const CSS: &str = include_str!("style.css");

#[derive(Default, Clone)]
struct Opts {
    data_dir: Option<PathBuf>,
    open: Vec<String>,
    size: Option<(i32, i32)>,
    scheme: Option<adw::ColorScheme>,
    screenshot: Option<PathBuf>,
    no_scan: bool,
}

fn parse_args() -> Result<Opts, String> {
    let mut o = Opts::default();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = |name: &str| args.next().ok_or(format!("{name} needs a value"));
        match a.as_str() {
            "--data-dir" => o.data_dir = Some(value("--data-dir")?.into()),
            "--open" => o.open.push(value("--open")?),
            "--screenshot" => o.screenshot = Some(value("--screenshot")?.into()),
            "--size" => {
                let v = value("--size")?;
                let (w, h) = v.split_once('x').ok_or("--size is WxH")?;
                o.size = Some((
                    w.parse().map_err(|_| "bad width")?,
                    h.parse().map_err(|_| "bad height")?,
                ));
            }
            "--no-scan" => o.no_scan = true,
            "--dark" => o.scheme = Some(adw::ColorScheme::ForceDark),
            "--light" => o.scheme = Some(adw::ColorScheme::ForceLight),
            "-h" | "--help" => {
                println!("usage: kyumus [--data-dir DIR]");
                std::process::exit(0);
            }
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(o)
}

fn main() -> glib::ExitCode {
    i18n::init();
    let opts = match parse_args() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("kyumus: {e}");
            return glib::ExitCode::FAILURE;
        }
    };
    diag::init(diag::log_dir(opts.data_dir.as_deref()));
    // The app's own icons; built by build.rs.
    gio::resources_register_include!("kyumus.gresource").expect("bundled resources are valid");
    let mut flags = gio::ApplicationFlags::empty();
    if opts.screenshot.is_some() {
        // Don't hand off to an already-running instance.
        flags |= gio::ApplicationFlags::NON_UNIQUE;
        phone_ui::NO_SERVER.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(flags)
        .build();
    app.connect_startup(|_| load_css());
    let window: Rc<RefCell<Option<Rc<window::Window>>>> = Rc::default();
    app.connect_activate(move |app| {
        if let Some(w) = window.borrow().as_ref() {
            w.present();
            return;
        }
        match start(app, &opts) {
            Ok(w) => {
                window.replace(Some(w));
            }
            Err(e) => fatal(app, &format!("{e:#}")),
        }
    });
    app.run_with_args::<&str>(&[])
}

fn load_css() {
    let display = gdk::Display::default().expect("display");
    // Running from the source tree: use the icons in data/. Installed
    // builds find them in the icon theme.
    let dev_icons = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/icons");
    if std::path::Path::new(dev_icons).is_dir() {
        gtk::IconTheme::for_display(&display).add_search_path(dev_icons);
    }
    gtk::Window::set_default_icon_name(APP_ID);
    let provider = gtk::CssProvider::new();
    provider.load_from_string(CSS);
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    accent::init();
}

fn start(app: &adw::Application, opts: &Opts) -> anyhow::Result<Rc<window::Window>> {
    if let Some(scheme) = opts.scheme {
        adw::StyleManager::default().set_color_scheme(scheme);
    }
    let paths = Paths::resolve(opts.data_dir.clone())
        .ok_or_else(|| anyhow::anyhow!("no home directory to keep the library in"))?;
    let db = Db::open(&paths)?;
    covers::init(kyumus_library::ArtCache::new(paths.cache.join("covers"))?);
    lyrics_ui::init(paths.cache.clone());
    let data_dir = paths
        .db
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_default();
    appearance::Appearance::load(&data_dir).apply();
    // Development flags win over the saved style.
    if let Some(scheme) = opts.scheme {
        adw::StyleManager::default().set_color_scheme(scheme);
    }
    let player = playback::Playback::new(db.clone(), data_dir.join("player.json"))?;
    let (scanner, events) = Scanner::start(paths);
    if !opts.no_scan {
        scanner.send(Command::ScanAll);
    }

    let win = window::build(app, db, scanner, player.clone(), data_dir);
    mpris::start(player.clone(), win.ctx.window.clone(), APP_ID);
    if opts.screenshot.is_none() {
        about::crash_notice(&win.ctx);
    }
    app.connect_shutdown(move |_| player.save());
    if let Some((w, h)) = opts.size {
        win.ctx.window.set_default_size(w, h);
    }
    win.show_section(Section::Albums);
    win.present();

    let w = win.clone();
    glib::spawn_future_local(async move {
        while let Ok(event) = events.recv().await {
            w.handle(event);
        }
    });

    if !opts.open.is_empty() || opts.screenshot.is_some() {
        script(win.clone(), opts.open.clone(), opts.screenshot.clone());
    }
    Ok(win)
}

/// Development helper: open pages in order, then optionally save a
/// screenshot of the window and quit.
fn script(win: Rc<window::Window>, open: Vec<String>, shot: Option<PathBuf>) {
    glib::spawn_future_local(async move {
        glib::timeout_future(Duration::from_millis(600)).await;
        for spec in open {
            let (kind, arg) = spec.split_once(':').unwrap_or((spec.as_str(), ""));
            let id = arg.parse::<i64>().ok();
            match (kind, id) {
                ("album", Some(id)) => ctx::open_album(&win.ctx, id),
                ("user-tag", Some(id)) => {
                    crate::user_tags_ui::open_tag(&win.ctx, id, &format!("Tag {id}"))
                }
                ("fly", Some(id)) => {
                    // As if the first cover on the page were clicked.
                    if let Some(c) = win
                        .ctx
                        .nav
                        .visible_page()
                        .and_then(|p| find::<crate::widgets::cover::CoverImage>(p.upcast_ref()))
                    {
                        crate::widgets::flight::set_origin(&c);
                    }
                    ctx::open_album(&win.ctx, id);
                }
                ("artist", Some(id)) => ctx::open_artist(&win.ctx, id),
                ("genre", Some(id)) => ctx::open_genre(&win.ctx, id, "Genre"),
                ("section", _) => match Section::from_name(arg) {
                    Some(s) => {
                        // As if its sidebar row were clicked.
                        win.show_section(s);
                        win.show_content();
                    }
                    None => eprintln!("unknown section {arg}"),
                },
                ("search", _) => win.search_entry.set_text(arg),
                ("press", _) => {
                    // Click the button labelled `arg` (in a dialog too).
                    // Like a person, wait (up to a minute) for it to be enabled.
                    let mut pressed = false;
                    for _ in 0..600 {
                        if let Some(b) = find_button(win.ctx.window.upcast_ref(), arg)
                            && b.is_sensitive()
                        {
                            b.emit_clicked();
                            pressed = true;
                            break;
                        }
                        glib::timeout_future(Duration::from_millis(100)).await;
                    }
                    if !pressed {
                        eprintln!("no enabled button labelled {arg}");
                    }
                }
                ("cd", _) => {
                    // Open the rip dialog for the disc in the first drive.
                    let Some(device) = kyumus_cd::drives().into_iter().next() else {
                        eprintln!("no CD drive");
                        continue;
                    };
                    let d = device.clone();
                    match db::runtime()
                        .spawn_blocking(move || kyumus_cd::Disc::read(&d))
                        .await
                    {
                        Ok(Ok(disc)) => {
                            // `cd:3,7` rips only those tracks.
                            let only: Vec<u8> = arg
                                .split(',')
                                .filter_map(|t| t.trim().parse().ok())
                                .collect();
                            cd_ui::dialog_for(
                                &win.ctx,
                                device,
                                disc,
                                (!only.is_empty()).then_some(only),
                            );
                        }
                        other => eprintln!("could not read the disc: {other:?}"),
                    }
                }
                ("play", Some(id)) => {
                    let ids = win
                        .ctx
                        .db
                        .query(move |lib| lib.album(id))
                        .await
                        .ok()
                        .flatten()
                        .and_then(|d| d.variants.into_iter().next())
                        .map(|v| v.tracks.iter().map(|t| t.id).collect())
                        .unwrap_or_default();
                    if let Err(e) = win.ctx.player.play(ids, None, false).await {
                        eprintln!("play: {e:#}");
                    }
                }
                ("playlist", Some(id)) => pages::playlists::open_playlist(&win.ctx, id),
                ("m3u", _) => pages::playlists::import_m3u_file(&win.ctx, arg.into()),
                ("prefs", _) => crate::prefs::show(&win.ctx, (!arg.is_empty()).then_some(arg)),
                ("import", _) => pages::import::preview(&win.ctx, arg.into()),
                ("action", _) => {
                    let page = win.ctx.nav.visible_page();
                    // NAME() activates with a unit target, as menu items do.
                    let (name, target) = match arg.strip_suffix("()") {
                        Some(n) => (n, Some(().to_variant())),
                        None => (arg, None),
                    };
                    if page
                        .and_then(|p| p.activate_action(name, target.as_ref()).ok())
                        .is_none()
                    {
                        eprintln!("no action {arg} here");
                    }
                }
                ("confirm", _) => {
                    // Press the open dialog's main (suggested) button.
                    match win
                        .ctx
                        .window
                        .visible_dialog()
                        .and_then(|d| suggested(d.upcast_ref()))
                    {
                        Some(b) => b.emit_clicked(),
                        None => eprintln!("no dialog to confirm"),
                    }
                }
                ("menu", _) => {
                    // Open the visible page's menu button with this tooltip.
                    match win
                        .ctx
                        .nav
                        .visible_page()
                        .and_then(|p| find_menu_button(p.upcast_ref(), arg))
                    {
                        Some(m) => m.popup(),
                        None => eprintln!("no menu {arg} here"),
                    }
                }
                ("pair", _) => crate::phone_ui::pair_dialog(&win.ctx, &win.ctx.window),
                ("about", _) => about::show(&win.ctx),
                ("crash-notice", _) => about::crash_notice(&win.ctx),
                ("diagnostics", _) => println!("{}", about::diagnostics(&win.ctx).await),
                // Exercises the crash report; never reached in normal use.
                ("panic", _) => panic!("test panic from --open panic:"),
                ("wait", Some(ms)) => glib::timeout_future(Duration::from_millis(ms as u64)).await,
                ("sheet", _) => {
                    if let Some(s) = find::<adw::BottomSheet>(win.ctx.window.upcast_ref()) {
                        s.set_open(true);
                    }
                }
                ("bench", _) => bench_scroll(&win).await,
                // Print the widgets whose minimum size is at least PX.
                ("sizes", px) => {
                    let content: gtk::Widget = win.ctx.window.clone().upcast();
                    print_min_sizes(&content, px.unwrap_or(300) as i32, 0);
                }
                _ => eprintln!("cannot open {spec}"),
            }
            glib::timeout_future(Duration::from_millis(500)).await;
        }
        let Some(path) = shot else { return };
        // Let covers decode and fades finish.
        glib::timeout_future(Duration::from_millis(1500)).await;
        match screenshot(&win.ctx.window, &path) {
            Ok(()) => eprintln!("saved {}", path.display()),
            Err(e) => eprintln!("screenshot failed: {e:#}"),
        }
        if let Some(app) = win.ctx.window.application() {
            app.quit();
        }
    });
}

/// Development helper: scroll the visible page's grid top to bottom over
/// ten seconds, then report frame timing and memory.
async fn bench_scroll(win: &window::Window) {
    let Some(scroller) = win
        .ctx
        .nav
        .visible_page()
        .and_then(|p| find::<gtk::ScrolledWindow>(p.upcast_ref()))
    else {
        return eprintln!("bench: no scrolling view");
    };
    let adj = scroller.vadjustment();
    let frames: Rc<RefCell<Vec<i64>>> = Rc::default();
    let (tx, rx) = async_channel::bounded::<()>(1);
    let start = Rc::new(std::cell::Cell::new(None::<i64>));
    let f = frames.clone();
    scroller.add_tick_callback(move |_, clock| {
        let now = clock.frame_time();
        let t0 = *start.get().get_or_insert(now);
        start.set(Some(t0));
        f.borrow_mut().push(now);
        let progress = (now - t0) as f64 / 10_000_000.0;
        adj.set_value(progress.min(1.0) * (adj.upper() - adj.page_size()));
        if progress >= 1.0 {
            let _ = tx.try_send(());
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
    let _ = rx.recv().await;
    let frames = frames.borrow();
    let gaps: Vec<f64> = frames
        .windows(2)
        .map(|w| (w[1] - w[0]) as f64 / 1000.0)
        .collect();
    let mut sorted = gaps.clone();
    sorted.sort_by(f64::total_cmp);
    let pct = |p: f64| {
        sorted
            .get(((sorted.len() as f64 - 1.0) * p) as usize)
            .copied()
            .unwrap_or(0.0)
    };
    let secs = gaps.iter().sum::<f64>() / 1000.0;
    let rss = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS"))
                .map(str::to_owned)
        })
        .unwrap_or_default();
    eprintln!(
        "bench: {} frames in {secs:.1} s = {:.1} fps; frame ms p50 {:.1}, p95 {:.1}, p99 {:.1}, max {:.1}; {}",
        gaps.len(),
        gaps.len() as f64 / secs,
        pct(0.5),
        pct(0.95),
        pct(0.99),
        pct(1.0),
        rss.split_whitespace().skip(1).collect::<Vec<_>>().join(" ")
    );
}

fn find_button(w: &gtk::Widget, label: &str) -> Option<gtk::Button> {
    if let Some(b) = w.downcast_ref::<gtk::Button>()
        && b.is_visible()
        && b.label().is_some_and(|l| l == label)
    {
        return Some(b.clone());
    }
    let mut child = w.first_child();
    while let Some(c) = child {
        if let Some(b) = find_button(&c, label) {
            return Some(b);
        }
        child = c.next_sibling();
    }
    None
}

fn find_menu_button(w: &gtk::Widget, tooltip: &str) -> Option<gtk::MenuButton> {
    if let Some(m) = w.downcast_ref::<gtk::MenuButton>()
        && m.is_visible()
        && m.tooltip_text().is_some_and(|t| t == tooltip)
    {
        return Some(m.clone());
    }
    let mut child = w.first_child();
    while let Some(c) = child {
        if let Some(m) = find_menu_button(&c, tooltip) {
            return Some(m);
        }
        child = c.next_sibling();
    }
    None
}

fn find<T: IsA<gtk::Widget>>(w: &gtk::Widget) -> Option<T> {
    if let Some(t) = w.downcast_ref::<T>() {
        return Some(t.clone());
    }
    let mut child = w.first_child();
    while let Some(c) = child {
        if let Some(t) = find::<T>(&c) {
            return Some(t);
        }
        child = c.next_sibling();
    }
    None
}

/// Development helper: the widget tree, pruned to widgets whose minimum
/// width or height is at least `px`, to find what keeps the window large.
fn print_min_sizes(w: &gtk::Widget, px: i32, depth: usize) {
    let (min_w, ..) = w.measure(gtk::Orientation::Horizontal, -1);
    let (min_h, ..) = w.measure(gtk::Orientation::Vertical, -1);
    // Keep walking below small widgets: a breakpoint bin reports a small
    // minimum while its child is large.
    let big = min_w >= px || min_h >= px;
    let classes = w.css_classes().join(".");
    if big {
        println!(
            "{:indent$}{} {}{}{} min {min_w}×{min_h}{}",
            "",
            w.type_().name(),
            w.widget_name(),
            if classes.is_empty() { "" } else { " ." },
            classes,
            if w.is_visible() { "" } else { " (hidden)" },
            indent = depth * 2
        );
    }
    let mut child = w.first_child();
    while let Some(c) = child {
        print_min_sizes(&c, px, depth + 1);
        child = c.next_sibling();
    }
}

fn suggested(w: &gtk::Widget) -> Option<gtk::Button> {
    if let Some(b) = w.downcast_ref::<gtk::Button>()
        && b.has_css_class("suggested-action")
    {
        return Some(b.clone());
    }
    let mut child = w.first_child();
    while let Some(c) = child {
        if let Some(b) = suggested(&c) {
            return Some(b);
        }
        child = c.next_sibling();
    }
    None
}

fn screenshot(window: &adw::ApplicationWindow, path: &std::path::Path) -> anyhow::Result<()> {
    // The window's top child hosts both the content and any open dialog.
    let content = window
        .first_child()
        .or_else(|| window.content())
        .ok_or_else(|| anyhow::anyhow!("window has no content"))?;
    let (w, h) = (content.width() as f32, content.height() as f32);
    let snapshot = gtk::Snapshot::new();
    let bg = if adw::StyleManager::default().is_dark() {
        gdk::RGBA::new(0.133, 0.133, 0.149, 1.0)
    } else {
        gdk::RGBA::new(0.98, 0.98, 0.984, 1.0)
    };
    snapshot.append_color(&bg, &graphene::Rect::new(0.0, 0.0, w, h));
    gtk::WidgetPaintable::new(Some(&content)).snapshot(&snapshot, w as f64, h as f64);
    let node = snapshot
        .to_node()
        .ok_or_else(|| anyhow::anyhow!("nothing drawn"))?;
    let renderer = window
        .renderer()
        .ok_or_else(|| anyhow::anyhow!("window not realized"))?;
    let texture = renderer.render_texture(&node, Some(&graphene::Rect::new(0.0, 0.0, w, h)));
    texture.save_to_png(path)?;
    Ok(())
}

fn fatal(app: &adw::Application, msg: &str) {
    diag::error(&format!("kyumus: {msg}"));
    let status = adw::StatusPage::builder()
        .icon_name("dialog-error-symbolic")
        .title("Kyumus Could Not Start")
        .description(glib::markup_escape_text(msg).as_str())
        .build();
    adw::ApplicationWindow::builder()
        .application(app)
        .title("Kyumus")
        .default_width(600)
        .default_height(400)
        .content(&status)
        .build()
        .present();
}
