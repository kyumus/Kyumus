//! The album page: blurred-cover backdrop, hero cover, details and badges,
//! a switch between copies (variants) and the track list.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use adw::prelude::*;
use adw::{gio, glib};
use kyumus_library::{AlbumDetail, VariantDetail};
use kyumus_player::Event;

use crate::accent;
use crate::covers::covers;
use crate::ctx::{self, Ctx};
use crate::edit;
use crate::format;
use crate::i18n::tr;
use crate::player_ui::queue_menu;
use crate::widgets::backdrop::Backdrop;
use crate::widgets::cover::CoverImage;

const HERO: i32 = 260;

pub fn page(ctx: &Ctx, d: AlbumDetail) -> adw::NavigationPage {
    let a = &d.summary;

    // Hero: cover beside the details.
    let cover = CoverImage::new(HERO);
    cover.add_css_class("hero-cover");
    cover.set_widget_name(crate::widgets::flight::HERO_NAME);
    cover.set_valign(gtk::Align::End);
    cover.set_art(a.art.as_ref());

    let info = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .valign(gtk::Align::End)
        .hexpand(true)
        .build();
    let kind = gtk::Label::builder()
        .label(kind_label(&d).to_uppercase())
        .xalign(0.0)
        .css_classes(["caption-heading", "dim-label"])
        .build();
    let title = gtk::Label::builder()
        .label(&a.title)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .css_classes(["title-1", "album-title"])
        .build();
    info.append(&kind);
    info.append(&title);
    info.append(&artist_links(ctx, &d));

    let mut meta: Vec<String> = Vec::new();
    if let Some(y) = a.year {
        meta.push(y.to_string());
    }
    if !d.genres.is_empty() {
        meta.push(
            d.genres
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
    if let Some(best) = d.variants.first() {
        meta.push(format::count(best.tracks.len() as u32, "track"));
        meta.push(format::total_time(
            best.tracks.iter().map(|t| t.duration_ms).sum(),
        ));
    }
    info.append(
        &gtk::Label::builder()
            .label(meta.join(" · "))
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dim-label"])
            .build(),
    );
    info.append(&badges(&d));
    let tags_row = crate::user_tags_ui::album_row(ctx, a.id);
    info.append(&tags_row);
    // Filled once the page's actions exist (the menu needs them).
    let buttons_slot = adw::Bin::new();
    info.append(&buttons_slot);

    let hero = gtk::Box::builder()
        .spacing(28)
        .css_classes(["album-hero"])
        .build();
    hero.append(&cover);
    hero.append(&info);

    // Tracks, one list per copy; a toggle group picks the copy.
    let tracks = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .vhomogeneous(false)
        .build();
    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let folder = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::Middle)
        .css_classes(["dim-label", "caption"])
        .build();
    let open_folder = gtk::Button::builder()
        .icon_name("folder-open-symbolic")
        .tooltip_text(tr("Open Folder"))
        .css_classes(["flat", "circular"])
        .build();
    let booklet_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    footer.append(&folder);
    footer.append(&booklet_box);
    footer.append(&open_folder);
    let dirs: Rc<Vec<std::path::PathBuf>> =
        Rc::new(d.variants.iter().map(|v| v.dir.clone()).collect());
    let first_tracks: Rc<Vec<Option<std::path::PathBuf>>> = Rc::new(
        d.variants
            .iter()
            .map(|v| v.tracks.first().map(|t| t.path.clone()))
            .collect(),
    );
    let discogs = crate::discogs_ui::Card::new(ctx, &format!("{} {}", a.artist, a.title));
    // Collector interest is about CDs: only for copies of CD quality (as
    // the grid's CD filter has it), not hi-res or lossy downloads.
    let from_cd: Rc<Vec<bool>> = Rc::new(
        d.variants
            .iter()
            .map(|v| v.quality.lossless && !v.quality.is_hi_res())
            .collect(),
    );
    let details = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .visible(false)
        .build();

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .css_classes(["album-content"])
        .build();
    content.append(&hero);

    let shown = Rc::new(Cell::new(0usize));
    let show_variant = {
        let shown = shown.clone();
        let tracks = tracks.clone();
        let folder = folder.clone();
        let dirs = dirs.clone();
        let booklet_box = booklet_box.clone();
        let details = details.clone();
        let first_tracks = first_tracks.clone();
        let discogs = discogs.clone();
        let from_cd = from_cd.clone();
        move |i: usize| {
            shown.set(i);
            let cd = from_cd.get(i).copied().unwrap_or(false);
            discogs.widget().set_visible(cd);
            discogs.set_release(cd.then(|| first_tracks.get(i).cloned().flatten()).flatten());
            if let Some(Some(t)) = first_tracks.get(i) {
                show_release_details(&details, t.clone());
            }
            tracks.set_visible_child_name(&i.to_string());
            if let Some(dir) = dirs.get(i) {
                folder.set_label(&crate::format::short_path(dir));
                folder.set_tooltip_text(Some(&dir.to_string_lossy()));
                show_booklets(&booklet_box, dir);
            }
        }
    };

    let rows: Rc<RefCell<Vec<(i64, gtk::ListBoxRow)>>> = Rc::default();
    let hearts: Hearts = Rc::default();
    for (i, v) in d.variants.iter().enumerate() {
        tracks.add_named(
            &track_list(ctx, &d, v, &rows, &hearts),
            Some(&i.to_string()),
        );
    }
    if d.variants.len() > 1 {
        let group = adw::ToggleGroup::builder()
            .halign(gtk::Align::Start)
            .css_classes(["round"])
            .build();
        for (i, v) in d.variants.iter().enumerate() {
            let toggle = adw::Toggle::builder()
                .name(i.to_string())
                .label(v.quality.to_string())
                .tooltip(v.dir.to_string_lossy().as_ref())
                .build();
            group.add(toggle);
        }
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        row.append(
            &gtk::Label::builder()
                .label(tr("Copies"))
                .css_classes(["heading"])
                .build(),
        );
        row.append(&group);
        content.append(&row);
        let show = show_variant.clone();
        group.connect_active_notify(move |g| show(g.active() as usize));
        group.set_active(0);
    }
    show_variant(0);
    content.append(&tracks);
    content.append(discogs.widget());
    content.append(&details);
    content.append(&footer);

    {
        let folder = folder.clone();
        let ctx = ctx.clone();
        open_folder.connect_clicked(move |b| {
            let path = folder.label();
            let file = gio::File::for_path(Path::new(path.as_str()));
            let launcher = gtk::FileLauncher::new(Some(&file));
            let window = b.root().and_downcast::<gtk::Window>();
            let ctx = ctx.clone();
            launcher.launch(window.as_ref(), gio::Cancellable::NONE, move |r| {
                if let Err(e) = r {
                    ctx.toast(&crate::i18n::trf(
                        "Could not open the folder: {e}",
                        &[("e", &e)],
                    ));
                }
            });
        });
    }

    let clamp = adw::Clamp::builder()
        .maximum_size(1000)
        .tightening_threshold(700)
        .child(&content)
        .build();

    // The backdrop sits under the content and scrolls with it.
    let backdrop = Backdrop::default();
    let overlay = gtk::Overlay::builder().child(&backdrop).build();
    overlay.add_overlay(&clamp);
    overlay.set_measure_overlay(&clamp, true);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&overlay)
        .vexpand(true)
        .build();

    let header = adw::HeaderBar::builder().show_title(false).build();
    let view = adw::ToolbarView::builder()
        .top_bar_style(adw::ToolbarStyle::Flat)
        .extend_content_to_top_edge(true)
        .content(&scroller)
        .build();
    view.add_top_bar(&header);

    // Show the title in the header once the hero scrolls away.
    {
        let header = header.clone();
        scroller.vadjustment().connect_value_changed(move |adj| {
            header.set_show_title(adj.value() > (HERO as f64) + 40.0);
        });
    }

    // On a narrow page the cover goes above the details instead of beside
    // them, so the page fits a small or tiled window.
    let bin = adw::BreakpointBin::builder()
        .width_request(300)
        .height_request(150)
        .child(&view)
        .build();
    let stacked = adw::Breakpoint::new(
        adw::BreakpointCondition::parse("max-width: 620sp").expect("valid condition"),
    );
    stacked.add_setter(
        &hero,
        "orientation",
        Some(&gtk::Orientation::Vertical.to_value()),
    );
    stacked.add_setter(&cover, "halign", Some(&gtk::Align::Start.to_value()));
    bin.add_breakpoint(stacked);

    let page = adw::NavigationPage::builder()
        .title(&a.title)
        .tag(format!("album-{}", a.id))
        .child(&bin)
        .css_classes(["album-page"])
        .build();
    if let Some(class) = a
        .art
        .as_ref()
        .and_then(|art| accent::class_for(&art.palette))
    {
        page.add_css_class(&class);
    }

    let ids: Vec<Vec<i64>> = d
        .variants
        .iter()
        .map(|v| v.tracks.iter().map(|t| t.id).collect())
        .collect();
    let targets: Vec<edit::Target> = d
        .variants
        .iter()
        .map(|v| edit::Target {
            title: a.title.clone(),
            artist: a.artist.clone(),
            dir: v.dir.clone(),
            tracks: v.tracks.clone(),
        })
        .collect();
    let group = actions(ctx, ids, shown.clone());
    let phone =
        crate::phone_ui::menu_section(ctx, &group, "album", kyumus_library::SyncItem::Album(a.id));
    buttons_slot.set_child(Some(&play_buttons(&phone)));
    edit_actions(ctx, &group, Rc::new(targets), shown);
    {
        let a = gio::SimpleAction::new("add-tag", None);
        a.connect_activate(move |_, _| crate::user_tags_ui::add_to_album(&tags_row));
        group.add_action(&a);
    }
    {
        let a = gio::SimpleAction::new("favourite", Some(glib::VariantTy::INT64));
        let (ctx, hearts) = (ctx.clone(), hearts.clone());
        a.connect_activate(move |_, v| {
            let Some(id) = v.and_then(|v| v.get::<i64>()) else {
                return;
            };
            if let Some((_, path, heart)) = hearts.borrow().iter().find(|(i, ..)| *i == id) {
                crate::favourites_ui::set(&ctx, path.clone(), !heart.is_visible());
            }
        });
        group.add_action(&a);
    }
    page.insert_action_group("album", Some(&group));
    show_playing(ctx, &page, rows);
    show_favourites(ctx, &page, hearts);

    if let Some(art) = a.art.clone() {
        let style = adw::StyleManager::default();
        backdrop.set_strength(if style.is_dark() { 0.6 } else { 0.42 });
        let weak = backdrop.downgrade();
        glib::spawn_future_local(async move {
            let texture = covers().load(art.hash, 256).await;
            if let Some(b) = weak.upgrade() {
                b.set_texture(texture);
            }
        });
    }
    page
}

fn kind_label(d: &AlbumDetail) -> &'static str {
    let rt = d.release_type.as_deref().unwrap_or("").to_lowercase();
    if d.summary.is_compilation || rt.contains("compilation") {
        "Compilation"
    } else if rt.contains("live") {
        "Live Album"
    } else if rt.contains("ep") {
        "EP"
    } else if rt.contains("single") {
        "Single"
    } else if rt.contains("soundtrack") {
        "Soundtrack"
    } else {
        "Album"
    }
}

/// The album artists as links to their pages.
fn artist_links(ctx: &Ctx, d: &AlbumDetail) -> gtk::Widget {
    if d.artists.is_empty() {
        return gtk::Label::builder()
            .label(&d.summary.artist)
            .xalign(0.0)
            .css_classes(["title-4", "album-artist"])
            .build()
            .upcast();
    }
    let row = adw::WrapBox::builder().child_spacing(4).build();
    for (i, (id, name)) in d.artists.iter().enumerate() {
        if i > 0 {
            row.append(
                &gtk::Label::builder()
                    .label(tr("·"))
                    .css_classes(["title-4", "dim-label"])
                    .build(),
            );
        }
        let button = gtk::Button::builder()
            .label(name)
            .css_classes(["flat", "title-4", "album-artist", "artist-link"])
            .tooltip_text(format!("Go to {name}"))
            .build();
        let ctx = ctx.clone();
        let id = *id;
        button.connect_clicked(move |_| ctx::open_artist(&ctx, id));
        row.append(&button);
    }
    row.upcast()
}

/// Marks a track mastered with pre-emphasis.
fn preemphasis_badge() -> gtk::Label {
    gtk::Label::builder()
        .label(tr("Pre-emphasis"))
        .valign(gtk::Align::Center)
        .css_classes(["quality-badge", "outline"])
        .tooltip_text(tr(
            "Mastered with pre-emphasis. Preferences → Playback can undo it while playing.",
        ))
        .build()
}

fn badges(d: &AlbumDetail) -> gtk::Box {
    let row = gtk::Box::builder()
        .spacing(6)
        .margin_top(6)
        .css_classes(["badges"])
        .build();
    let best = &d.summary.best;
    if best.is_hi_res() {
        row.append(
            &gtk::Label::builder()
                .label(tr("Hi-Res"))
                .css_classes(["quality-badge", "hires"])
                .build(),
        );
    }
    row.append(
        &gtk::Label::builder()
            .label(best.to_string())
            .css_classes(["quality-badge"])
            .tooltip_text(if best.lossless { "Lossless" } else { "Lossy" })
            .build(),
    );
    if d.variants.len() > 1 {
        row.append(
            &gtk::Label::builder()
                .label(format::count(d.variants.len() as u32, "copy").replace("copys", "copies"))
                .css_classes(["quality-badge", "outline"])
                .build(),
        );
    }
    row
}

fn play_buttons(phone: &gio::Menu) -> gtk::Box {
    let row = gtk::Box::builder()
        .spacing(8)
        .margin_top(12)
        .css_classes(["album-actions"])
        .build();
    let play = gtk::Button::builder()
        .child(
            &adw::ButtonContent::builder()
                .icon_name("media-playback-start-symbolic")
                .label(tr("Play"))
                .build(),
        )
        .action_name("album.play")
        .css_classes(["pill", "suggested-action"])
        .build();
    let shuffle = gtk::Button::builder()
        .child(
            &adw::ButtonContent::builder()
                .icon_name("media-playlist-shuffle-symbolic")
                .label(tr("Shuffle"))
                .build(),
        )
        .action_name("album.shuffle")
        .css_classes(["pill"])
        .build();
    let more = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text(tr("More"))
        .menu_model(&more_menu(phone))
        .valign(gtk::Align::Center)
        .css_classes(["circular", "flat"])
        .build();
    row.append(&play);
    row.append(&shuffle);
    row.append(&more);
    row
}

fn more_menu(phone: &gio::Menu) -> gio::Menu {
    let menu = gio::Menu::new();
    let queue = queue_menu("album.play-next-all", "album.add-all", &().to_variant());
    let item = gio::MenuItem::new(Some(&tr("Add to Playlist…")), None);
    item.set_action_and_target_value(Some("album.add-to-playlist-all"), Some(&().to_variant()));
    queue.append_item(&item);
    menu.append_section(None, &queue);
    let edit = gio::Menu::new();
    // Personal tags, not the files' tags (Edit Tags…).
    edit.append(Some(&tr("Add Personal Tag…")), Some("album.add-tag"));
    edit.append(Some(&tr("Edit Tags…")), Some("album.edit-tags"));
    edit.append(Some(&tr("Change Cover…")), Some("album.change-cover"));
    edit.append(Some(&tr("Find Cover Online…")), Some("album.find-cover"));
    edit.append(Some(&tr("Measure Loudness…")), Some("album.loudness"));
    edit.append(Some(&tr("Rename Files…")), Some("album.rename"));
    menu.append_section(None, &edit);
    menu.append_section(None, phone);
    menu
}

/// `album.*` actions that change the copy currently shown.
fn edit_actions(
    ctx: &Ctx,
    group: &gio::SimpleActionGroup,
    targets: Rc<Vec<edit::Target>>,
    shown: Rc<Cell<usize>>,
) {
    let add = |name: &str, f: fn(&Ctx, &edit::Target)| {
        let a = gio::SimpleAction::new(name, None);
        let (ctx, targets, shown) = (ctx.clone(), targets.clone(), shown.clone());
        a.connect_activate(move |_, _| {
            if let Some(t) = targets.get(shown.get()) {
                f(&ctx, t);
            }
        });
        group.add_action(&a);
    };
    add("edit-tags", edit::edit_tags);
    add("change-cover", edit::choose_cover);
    add("find-cover", edit::find_cover);
    add("loudness", edit::analyse_loudness);
    add("rename", edit::rename_files);
}

/// A button per digital booklet (PDF) in `dir`.
/// Label, catalogue number, barcode, dates and credits from the tags, in a
/// collapsed row: for rips of rare discs, where these details matter.
fn show_release_details(list: &gtk::ListBox, track: std::path::PathBuf) {
    let weak = list.downgrade();
    glib::spawn_future_local(async move {
        let found = crate::db::runtime()
            .spawn_blocking(move || kyumus_import::tags::release_details(&track))
            .await
            .unwrap_or_default();
        let Some(list) = weak.upgrade() else { return };
        list.remove_all();
        list.set_visible(!found.is_empty());
        if found.is_empty() {
            return;
        }
        let get = |l: &str| found.iter().find(|(k, _)| k == l).map(|(_, v)| v.as_str());
        let summary: Vec<&str> = ["Label", "Catalogue number", "Release date", "Country"]
            .iter()
            .filter_map(|l| get(l))
            .collect();
        let expander = adw::ExpanderRow::builder()
            .title(tr("Release Details"))
            .subtitle(glib::markup_escape_text(&summary.join(" · ")).as_str())
            .build();
        for (label, value) in &found {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(label).as_str())
                .subtitle(glib::markup_escape_text(value).as_str())
                .subtitle_selectable(true)
                .css_classes(["property"])
                .build();
            expander.add_row(&row);
        }
        list.append(&expander);
    });
}

fn show_booklets(bx: &gtk::Box, dir: &Path) {
    while let Some(c) = bx.first_child() {
        bx.remove(&c);
    }
    let found = edit::booklets(dir);
    let many = found.len() > 1;
    for pdf in found {
        let label = if many {
            pdf.file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        } else {
            "Booklet".to_owned()
        };
        let b = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("x-office-document-symbolic")
                    .label(&label)
                    .build(),
            )
            .tooltip_text(
                pdf.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .as_ref(),
            )
            .css_classes(["flat", "booklet"])
            .build();
        b.connect_clicked(move |b| {
            let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(&pdf)));
            let window = b.root().and_downcast::<gtk::Window>();
            launcher.launch(window.as_ref(), gio::Cancellable::NONE, |r| {
                if let Err(e) = r {
                    crate::diag::warn(&format!("could not open the booklet: {e}"));
                }
            });
        });
        bx.append(&b);
    }
}

/// Run a playback request, reporting failure as a toast.
fn spawn(ctx: &Ctx, f: impl std::future::Future<Output = anyhow::Result<()>> + 'static) {
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        if let Err(e) = f.await {
            ctx.error("Could not play", &e);
        }
    });
}

/// `album.*` actions: whole-album and per-track playback, acting on the
/// copy currently shown.
fn actions(ctx: &Ctx, ids: Vec<Vec<i64>>, shown: Rc<Cell<usize>>) -> gio::SimpleActionGroup {
    let group = gio::SimpleActionGroup::new();
    let ids = Rc::new(ids);
    let visible = move |ids: &[Vec<i64>]| ids.get(shown.get()).cloned().unwrap_or_default();
    let visible = Rc::new(visible);
    let whole = |name: &str, f: fn(&Ctx, Vec<i64>)| {
        // Menu items carry a unit target; buttons carry none.
        let unit = name.ends_with("-all");
        let a = gio::SimpleAction::new(name, unit.then_some(glib::VariantTy::UNIT));
        let (ctx, ids, visible) = (ctx.clone(), ids.clone(), visible.clone());
        a.connect_activate(move |_, _| f(&ctx, visible(&ids)));
        group.add_action(&a);
    };
    whole("play", |ctx, ids| {
        let p = ctx.player.clone();
        spawn(ctx, async move { p.play(ids, None, false).await });
    });
    whole("shuffle", |ctx, ids| {
        let p = ctx.player.clone();
        spawn(ctx, async move { p.play(ids, None, true).await });
    });
    whole("play-next-all", |ctx, ids| {
        let p = ctx.player.clone();
        spawn(ctx, async move { p.insert_next(ids).await });
    });
    whole("add-all", |ctx, ids| {
        let p = ctx.player.clone();
        spawn(ctx, async move { p.append(ids).await });
    });
    whole("add-to-playlist-all", |ctx, ids| {
        crate::pages::playlists::add_to_playlist(ctx, ids);
    });
    let track = |name: &str, f: fn(&Ctx, Vec<i64>, i64)| {
        let a = gio::SimpleAction::new(name, Some(glib::VariantTy::INT64));
        let (ctx, ids) = (ctx.clone(), ids.clone());
        a.connect_activate(move |_, v| {
            let Some(id) = v.and_then(|v| v.get::<i64>()) else {
                return;
            };
            // The copy that holds this track.
            let tracks = ids
                .iter()
                .find(|v| v.contains(&id))
                .cloned()
                .unwrap_or_default();
            f(&ctx, tracks, id);
        });
        group.add_action(&a);
    };
    track("play-track", |ctx, tracks, id| {
        let p = ctx.player.clone();
        let start = tracks.iter().position(|t| *t == id);
        // Keep shuffle as the user left it.
        let shuffle = p.engine().shuffle();
        spawn(ctx, async move { p.play(tracks, start, shuffle).await });
    });
    track("play-next", |ctx, _, id| {
        let p = ctx.player.clone();
        spawn(ctx, async move { p.insert_next(vec![id]).await });
    });
    track("add", |ctx, _, id| {
        let p = ctx.player.clone();
        spawn(ctx, async move { p.append(vec![id]).await });
    });
    track("add-to-playlist", |ctx, _, id| {
        crate::pages::playlists::add_to_playlist(ctx, vec![id]);
    });
    group
}

/// Mark the playing track's row while the page exists.
fn show_playing(
    ctx: &Ctx,
    page: &adw::NavigationPage,
    rows: Rc<RefCell<Vec<(i64, gtk::ListBoxRow)>>>,
) {
    let mark = {
        let rows = rows.clone();
        move |playing: Option<i64>| {
            for (id, row) in rows.borrow().iter() {
                let is_playing = Some(*id) == playing;
                if is_playing {
                    row.add_css_class("playing");
                } else {
                    row.remove_css_class("playing");
                }
                if let Some(number) = row
                    .child()
                    .and_then(|c| c.first_child())
                    .and_downcast::<gtk::Stack>()
                {
                    number.set_visible_child_name(if is_playing { "playing" } else { "number" });
                }
            }
        }
    };
    mark(ctx.player.current().map(|(_, t)| t.id));
    let weak = page.downgrade();
    let player = ctx.player.clone();
    ctx.player.connect(move |e| {
        if weak.upgrade().is_none() {
            return false;
        }
        if matches!(e, Event::Track(_)) {
            mark(player.current().map(|(_, t)| t.id));
        }
        true
    });
}

/// Each track's heart, shown while it's a favourite.
type Hearts = Rc<RefCell<Vec<(i64, std::path::PathBuf, gtk::Image)>>>;

/// Show the hearts of the favourites while the page exists.
fn show_favourites(ctx: &Ctx, page: &adw::NavigationPage, hearts: Hearts) {
    let load = {
        let ctx = ctx.clone();
        move || {
            let (ctx, hearts) = (ctx.clone(), hearts.clone());
            glib::spawn_future_local(async move {
                let Ok(ids) = ctx.db.query(|lib| lib.favourite_track_ids()).await else {
                    return;
                };
                let ids: std::collections::HashSet<i64> = ids.into_iter().collect();
                for (id, _, heart) in hearts.borrow().iter() {
                    heart.set_visible(ids.contains(id));
                }
            });
        }
    };
    load();
    let weak = page.downgrade();
    ctx.on_playlists_changed(move || {
        let alive = weak.upgrade().is_some();
        if alive {
            load();
        }
        alive
    });
}

fn track_list(
    ctx: &Ctx,
    d: &AlbumDetail,
    v: &VariantDetail,
    rows: &RefCell<Vec<(i64, gtk::ListBoxRow)>>,
    hearts: &Hearts,
) -> gtk::Box {
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .build();
    // A track with no disc number goes with disc 1, as tags often leave it
    // out there (the query sorts it that way too).
    let disc_of = |t: &kyumus_library::TrackRow| t.disc.unwrap_or(1);
    let multi_disc = {
        let mut ds: Vec<u32> = v.tracks.iter().map(disc_of).collect();
        ds.sort_unstable();
        ds.dedup();
        ds.len() > 1
    };
    let mut list: Option<gtk::ListBox> = None;
    let mut current_disc = None;
    for (i, t) in v.tracks.iter().enumerate() {
        if list.is_none() || (multi_disc && Some(disc_of(t)) != current_disc) {
            current_disc = Some(disc_of(t));
            if multi_disc {
                column.append(
                    &gtk::Label::builder()
                        .label(crate::i18n::trf("Disc {n}", &[("n", &disc_of(t))]))
                        .xalign(0.0)
                        .margin_top(if i == 0 { 0 } else { 12 })
                        .css_classes(["heading", "disc-heading"])
                        .build(),
                );
            }
            let l = gtk::ListBox::builder()
                .selection_mode(gtk::SelectionMode::None)
                .css_classes(["boxed-list", "track-list"])
                .build();
            column.append(&l);
            list = Some(l);
        }
        let row = gtk::Box::builder()
            .spacing(14)
            .css_classes(["track-row"])
            .build();
        // The track number, or a speaker while it plays (see show_playing).
        let number = gtk::Stack::builder().hhomogeneous(true).build();
        number.add_named(
            &gtk::Label::builder()
                .label(t.track.map_or(String::new(), |n| n.to_string()))
                .width_chars(2)
                .xalign(1.0)
                .css_classes(["dim-label", "numeric", "track-number"])
                .build(),
            Some("number"),
        );
        number.add_named(
            &gtk::Image::builder()
                .icon_name("audio-volume-high-symbolic")
                .halign(gtk::Align::End)
                .tooltip_text(tr("Playing"))
                .css_classes(["playing-icon"])
                .build(),
            Some("playing"),
        );
        row.append(&number);
        let names = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();
        names.append(
            &gtk::Label::builder()
                .label(&t.title)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .tooltip_text(&t.title)
                .build(),
        );
        let mut credit = Vec::new();
        if t.artist != d.summary.artist && !t.artist.is_empty() {
            credit.push(t.artist.clone());
        }
        if let Some(c) = t.composer.as_ref().filter(|_| is_classical(d)) {
            credit.push(c.clone());
        }
        if !credit.is_empty() {
            names.append(
                &gtk::Label::builder()
                    .label(credit.join(" · "))
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["dim-label", "caption"])
                    .build(),
            );
        }
        row.append(&names);
        let heart = gtk::Image::builder()
            .icon_name("kyumus-heart-symbolic")
            .tooltip_text(tr("Favourite"))
            .css_classes(["track-favourite"])
            .visible(false)
            .build();
        row.append(&heart);
        hearts
            .borrow_mut()
            .push((t.id, t.path.clone(), heart.clone()));
        if t.preemphasis {
            row.append(&preemphasis_badge());
        }
        let q = &t.quality;
        let quality = gtk::Label::builder()
            .label(format::short_quality(q))
            .css_classes(["dim-label", "caption", "numeric", "track-quality"])
            .tooltip_text(q.to_string())
            .build();
        if q.is_hi_res() {
            quality.add_css_class("hires-text");
        }
        row.append(&quality);
        row.append(
            &gtk::Label::builder()
                .label(format::track_time(t.duration_ms))
                .width_chars(5)
                .xalign(1.0)
                .css_classes(["dim-label", "numeric"])
                .build(),
        );
        if let Some(l) = &list {
            let r = gtk::ListBoxRow::builder()
                .child(&row)
                .action_name("album.play-track")
                .action_target(&t.id.to_variant())
                .tooltip_text(tr("Play"))
                .build();
            // Read as "3. Home, 3:08", not as its tooltip.
            r.update_property(&[
                gtk::accessible::Property::Label(&format!(
                    "{}{}, {}{}",
                    t.track.map(|n| format!("{n}. ")).unwrap_or_default(),
                    t.title,
                    format::track_time(t.duration_ms),
                    if t.preemphasis {
                        format!(", {}", tr("pre-emphasis"))
                    } else {
                        String::new()
                    }
                )),
                gtk::accessible::Property::Description("Play"),
            ]);
            // Right-click (or long-press) for queue options. The menu is
            // made on demand and removed when it closes.
            let open = {
                let r = r.downgrade();
                let heart = heart.clone();
                let id = t.id;
                let (ctx, path) = (ctx.clone(), t.path.clone());
                move |x: f64, y: f64| {
                    let Some(r) = r.upgrade() else { return };
                    let menu = queue_menu("album.play-next", "album.add", &id.to_variant());
                    let item = gio::MenuItem::new(Some(&tr("Add to Playlist…")), None);
                    item.set_action_and_target_value(
                        Some("album.add-to-playlist"),
                        Some(&id.to_variant()),
                    );
                    menu.append_item(&item);
                    let item = gio::MenuItem::new(
                        Some(&if heart.is_visible() {
                            tr("Remove from Favourites")
                        } else {
                            tr("Add to Favourites")
                        }),
                        None,
                    );
                    item.set_action_and_target_value(
                        Some("album.favourite"),
                        Some(&id.to_variant()),
                    );
                    menu.append_item(&item);
                    // "Keep on <phone>", in the popover's own group, so it
                    // goes when the popover does.
                    let group = gio::SimpleActionGroup::new();
                    menu.append_section(
                        None,
                        &crate::phone_ui::menu_section(
                            &ctx,
                            &group,
                            "track",
                            kyumus_library::SyncItem::Track(path.clone()),
                        ),
                    );
                    let popover = gtk::PopoverMenu::from_model(Some(&menu));
                    popover.insert_action_group("track", Some(&group));
                    popover.set_parent(&r);
                    popover.set_has_arrow(false);
                    popover
                        .set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
                    popover.connect_closed(|p| {
                        let p = p.clone();
                        glib::idle_add_local_once(move || p.unparent());
                    });
                    popover.popup();
                }
            };
            let click = gtk::GestureClick::builder().button(3).build();
            let o = open.clone();
            click.connect_pressed(move |g, _, x, y| {
                g.set_state(gtk::EventSequenceState::Claimed);
                o(x, y);
            });
            r.add_controller(click);
            let press = gtk::GestureLongPress::builder().touch_only(true).build();
            press.connect_pressed(move |_, x, y| open(x, y));
            r.add_controller(press);
            rows.borrow_mut().push((t.id, r.clone()));
            l.append(&r);
        }
    }
    column
}

fn is_classical(d: &AlbumDetail) -> bool {
    d.genres
        .iter()
        .any(|g| g.to_lowercase().contains("classical") || g.to_lowercase().contains("classique"))
}
