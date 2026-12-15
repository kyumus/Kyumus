//! Import: zips and folders of music found in Downloads (Qobuz purchases,
//! typically), or chosen or dropped, previewed and then filed into the
//! library by the naming templates. Recent imports can be undone.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use adw::prelude::*;
use adw::{gdk, gio, glib};
use kyumus_import::{
    Album, Journal, Kind, Mode, Naming, Plan, Source, apply, count_tracks, is_zip, plan,
    quality_suffix, undo,
};
use kyumus_library::AlbumDetail;

use crate::ctx::{self, Ctx};
use crate::db::{Command, runtime};
use crate::format;
use crate::i18n::tr;
use crate::import_settings::journal_dir;

pub fn page(ctx: &Ctx) -> adw::NavigationPage {
    let downloads = adw::PreferencesGroup::builder()
        .title(tr("In Downloads"))
        .build();
    let refresh = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text(tr("Look Again"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    downloads.set_header_suffix(Some(&refresh));
    let recent = adw::PreferencesGroup::builder()
        .title(tr("Recent Changes"))
        .description(tr(
            "Imports, and tag, cover and file name changes made in Kyumus",
        ))
        .build();

    let drop_hint = gtk::Label::builder()
        .label(tr("Drop a zip or folder of music here, or choose one above.\nQobuz purchases download from qobuz.com as zips."))
        .justify(gtk::Justification::Center)
        .wrap(true)
        .css_classes(["dim-label", "drop-zone"])
        .build();

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(24)
        .margin_top(24)
        .margin_bottom(36)
        .margin_start(12)
        .margin_end(12)
        .build();
    content.append(&drop_hint);
    content.append(&crate::cd_ui::section(ctx));
    content.append(&downloads);
    content.append(&recent);
    let clamp = adw::Clamp::builder()
        .maximum_size(760)
        .child(&content)
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&clamp)
        .vexpand(true)
        .build();

    // Icon and label; on a very narrow page, icon only.
    let shrinking = |icon: &str, label: String| {
        let content = adw::ButtonContent::builder()
            .icon_name(icon)
            .label(&label)
            .can_shrink(true)
            .build();
        let button = gtk::Button::builder()
            .child(&content)
            .tooltip_text(label)
            .build();
        (button, content)
    };
    let (open_zip, zip_content) = shrinking("package-x-generic-symbolic", tr("Open Zip…"));
    let (open_folder, folder_content) = shrinking("folder-open-symbolic", tr("Open Folder…"));
    let header = adw::HeaderBar::new();
    header.pack_start(&open_zip);
    header.pack_start(&open_folder);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&scroller));
    let bin = adw::BreakpointBin::builder()
        .width_request(300)
        .height_request(150)
        .child(&view)
        .build();
    let icons_only = adw::Breakpoint::new(
        adw::BreakpointCondition::parse("max-width: 420sp").expect("valid condition"),
    );
    for c in [&zip_content, &folder_content] {
        icons_only.add_setter(c, "label", Some(&"".to_value()));
    }
    bin.add_breakpoint(icons_only);
    let page = adw::NavigationPage::builder()
        .title(tr("Import"))
        .tag("import")
        .child(&bin)
        .build();

    let rows: Rc<RefCell<Vec<gtk::Widget>>> = Rc::default();
    let reload = {
        let ctx = ctx.clone();
        let downloads = downloads.clone();
        let recent = recent.clone();
        let rows = rows.clone();
        move || {
            fill_downloads(&ctx, &downloads, &rows);
            fill_recent(&ctx, &recent);
        }
    };
    let reload = Rc::new(reload);
    {
        let reload = reload.clone();
        refresh.connect_clicked(move |_| reload());
    }
    {
        let reload = reload.clone();
        page.connect_showing(move |_| reload());
    }
    {
        // After any library change (an import or undo finishing), refresh.
        let reload = reload.clone();
        let weak = page.downgrade();
        ctx.on_library_changed(move || {
            if weak.upgrade().is_none() {
                return false;
            }
            reload();
            true
        });
    }
    {
        let ctx = ctx.clone();
        open_zip.connect_clicked(move |_| choose(&ctx, false));
    }
    {
        let ctx = ctx.clone();
        open_folder.connect_clicked(move |_| choose(&ctx, true));
    }

    // Drop files or folders anywhere on the page.
    let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    {
        let ctx = ctx.clone();
        drop.connect_drop(move |_, value, _, _| {
            let Ok(list) = value.get::<gdk::FileList>() else {
                return false;
            };
            let paths: Vec<PathBuf> = list.files().iter().filter_map(|f| f.path()).collect();
            for p in paths {
                preview(&ctx, p);
            }
            true
        });
    }
    {
        let hint = drop_hint.clone();
        drop.connect_enter(move |_, _, _| {
            hint.add_css_class("drop-active");
            gdk::DragAction::COPY
        });
        let hint = drop_hint.clone();
        drop.connect_leave(move |_| hint.remove_css_class("drop-active"));
    }
    view.add_controller(drop);
    page
}

fn downloads_dir() -> Option<PathBuf> {
    glib::user_special_dir(glib::UserDirectory::Downloads)
}

/// List zips and folders in Downloads that hold music, newest first.
fn fill_downloads(ctx: &Ctx, group: &adw::PreferencesGroup, rows: &Rc<RefCell<Vec<gtk::Widget>>>) {
    // No Downloads folder set up: nowhere to look, so no empty heading.
    let Some(dir) = downloads_dir() else {
        group.set_visible(false);
        return;
    };
    group.set_visible(true);
    group.set_description(Some(&dir.to_string_lossy()));
    let ctx = ctx.clone();
    let group = group.clone();
    let rows = rows.clone();
    glib::spawn_future_local(async move {
        let found = runtime()
            .spawn_blocking(move || {
                let mut out: Vec<(PathBuf, usize, u64, SystemTime)> = std::fs::read_dir(&dir)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
                    .filter_map(|e| {
                        let p = e.path();
                        let meta = e.metadata().ok()?;
                        if !(meta.is_dir() || is_zip(&p)) {
                            return None;
                        }
                        let n = count_tracks(&p)?;
                        let size = if meta.is_dir() { 0 } else { meta.len() };
                        Some((
                            p,
                            n,
                            size,
                            meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                        ))
                    })
                    .collect();
                out.sort_by_key(|e| std::cmp::Reverse(e.3));
                out
            })
            .await
            .unwrap_or_default();
        for r in rows.borrow_mut().drain(..) {
            group.remove(&r);
        }
        if found.is_empty() {
            let row = adw::ActionRow::builder()
                .title(tr("Nothing to import"))
                .subtitle(tr("Zips and folders of music you download appear here"))
                .build();
            group.add(&row);
            rows.borrow_mut().push(row.upcast());
            return;
        }
        for (path, tracks, size, modified) in found {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mut sub = vec![format::count(tracks as u32, "track")];
            if size > 0 {
                sub.push(glib::format_size(size).to_string());
            }
            if let Ok(dt) = glib::DateTime::from_unix_local(
                modified
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs() as i64),
            ) && let Ok(s) = dt.format("%-d %b %Y")
            {
                sub.push(s.to_string());
            }
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&name))
                .subtitle(sub.join(" · "))
                .activatable(true)
                .build();
            row.add_prefix(&gtk::Image::from_icon_name(if is_zip(&path) {
                "package-x-generic-symbolic"
            } else {
                "folder-music-symbolic"
            }));
            let button = gtk::Button::builder()
                .label(tr("Import…"))
                .valign(gtk::Align::Center)
                .css_classes(["suggested-action", "pill"])
                .build();
            row.add_suffix(&button);
            row.set_activatable_widget(Some(&button));
            let ctx = ctx.clone();
            button.connect_clicked(move |_| preview(&ctx, path.clone()));
            group.add(&row);
            rows.borrow_mut().push(row.upcast());
        }
    });
}

/// The last few imports, each with Undo.
fn fill_recent(ctx: &Ctx, group: &adw::PreferencesGroup) {
    // PreferencesGroup has no clear(); rebuild its rows by tracking them.
    thread_local! {
        static ROWS: RefCell<Vec<(glib::WeakRef<adw::PreferencesGroup>, gtk::Widget)>> =
            const { RefCell::new(Vec::new()) };
    }
    ROWS.with(|rows| {
        let mut rows = rows.borrow_mut();
        rows.retain(|(g, w)| {
            if g.upgrade().as_ref() == Some(group) {
                group.remove(w);
                false
            } else {
                g.upgrade().is_some()
            }
        });
    });
    let dir = journal_dir(&ctx.data_dir);
    let journals = Journal::all(&dir);
    group.set_visible(!journals.is_empty());
    for (file, j) in journals.into_iter().take(8) {
        let when = glib::DateTime::from_unix_local(j.at as i64)
            .ok()
            .and_then(|d| d.format("%-d %b, %H:%M").ok())
            .map(|s| s.to_string())
            .unwrap_or_default();
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&j.title))
            .subtitle(glib::markup_escape_text(&format!(
                "{when} · {}",
                j.album_dir.display()
            )))
            .subtitle_lines(1)
            .build();
        let button = gtk::Button::builder()
            .label(tr("Undo"))
            .valign(gtk::Align::Center)
            .build();
        row.add_suffix(&button);
        let ctx = ctx.clone();
        button.connect_clicked(move |b| {
            b.set_sensitive(false);
            undo_import(&ctx, file.clone(), j.clone());
        });
        group.add(&row);
        ROWS.with(|rows| rows.borrow_mut().push((group.downgrade(), row.upcast())));
    }
}

fn undo_import(ctx: &Ctx, file: PathBuf, j: Journal) {
    let ctx = ctx.clone();
    glib::spawn_future_local(async move {
        let title = j.title.clone();
        let j2 = j.clone();
        let r = runtime()
            .spawn_blocking(move || {
                undo(&j2)?;
                let _ = std::fs::remove_file(&file);
                Ok::<_, kyumus_import::Error>(())
            })
            .await;
        match r {
            Ok(Ok(())) => {
                ctx.relink(&j, true);
                ctx.toast(&crate::i18n::trf("Undid {title}", &[("title", &title)]));
                ctx.trash_note(&j);
                ctx.scanner.send(Command::ScanAll);
            }
            Ok(Err(e)) => ctx.error("Could not undo", &e.into()),
            Err(e) => ctx.error("Could not undo", &e.into()),
        }
    });
}

fn choose(ctx: &Ctx, folder: bool) {
    let dialog = gtk::FileDialog::builder()
        .title(if folder {
            "Import a Folder"
        } else {
            "Import a Zip"
        })
        .modal(true)
        .build();
    if let Some(d) = downloads_dir() {
        dialog.set_initial_folder(Some(&gio::File::for_path(d)));
    }
    let ctx2 = ctx.clone();
    let done = move |r: Result<gio::File, glib::Error>| {
        if let Some(path) = r.ok().and_then(|f| f.path()) {
            preview(&ctx2, path);
        }
    };
    if folder {
        dialog.select_folder(Some(&ctx.window), gio::Cancellable::NONE, done);
    } else {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Zip archives"));
        filter.add_suffix("zip");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        dialog.set_filters(Some(&filters));
        dialog.open(Some(&ctx.window), gio::Cancellable::NONE, done);
    }
}

/// What to do when an album is already in the library.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Existing {
    KeepBoth,
    Replace,
    Skip,
}

struct Choice {
    album: Album,
    existing: Option<AlbumDetail>,
    action: Cell<Existing>,
    dest: gtk::Label,
    /// Personal tags to give it, and their chips.
    tags: Rc<RefCell<Vec<String>>>,
    tag_row: adw::WrapBox,
    discogs: crate::discogs_ui::Card,
}

/// Open `path`, show what's in it and where it will go, and import on
/// confirmation.
pub fn preview(ctx: &Ctx, path: PathBuf) {
    preview_with(ctx, path, false);
}

/// Import a finished CD rip: its files are moved, and the staging folder
/// goes afterwards.
pub fn preview_rip(ctx: &Ctx, folder: PathBuf) {
    preview_with(ctx, folder, true);
}

fn preview_with(ctx: &Ctx, path: PathBuf, rip: bool) {
    let name = if rip {
        // Not the staging folder's name ("cd-<disc id>").
        tr("CD")
    } else {
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let status = gtk::Label::builder()
        .label(crate::i18n::trf("Reading {name}…", &[("name", &name)]))
        .wrap(true)
        .build();
    let bar = gtk::ProgressBar::builder().show_text(false).build();
    let waiting = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .valign(gtk::Align::Center)
        .margin_top(48)
        .margin_bottom(48)
        .margin_start(24)
        .margin_end(24)
        .build();
    waiting.append(&status);
    waiting.append(&bar);
    let stack = gtk::Stack::new();
    stack.add_named(&waiting, Some("wait"));

    let cancel = gtk::Button::with_label(&tr("Cancel"));
    let import = gtk::Button::builder()
        .label(tr("Import"))
        .sensitive(false)
        .css_classes(["suggested-action"])
        .build();
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    header.pack_start(&cancel);
    header.pack_end(&import);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&stack));
    let dialog = adw::Dialog::builder()
        .title(crate::i18n::trf("Import {name}", &[("name", &name)]))
        .content_width(640)
        .content_height(720)
        .child(&view)
        .build();
    dialog.present(Some(&ctx.window));

    // The opened source, shared between steps; discarded on cancel.
    let source: Rc<RefCell<Option<Source>>> = Rc::default();
    let choices: Rc<RefCell<Vec<Rc<Choice>>>> = Rc::default();
    let mode_copy = Rc::new(Cell::new(!rip));
    let trash_zip = Rc::new(Cell::new(ctx.import.borrow().trash_zip));
    let busy = Rc::new(Cell::new(false));

    {
        let source = source.clone();
        let busy = busy.clone();
        dialog.connect_closed(move |_| {
            if !busy.get()
                && let Some(s) = source.borrow_mut().take()
            {
                // Unpacked files are only removed off the main thread.
                runtime().spawn_blocking(move || s.discard());
            }
        });
    }
    {
        let d = dialog.clone();
        cancel.connect_clicked(move |_| {
            d.close();
        });
    }

    let settings = ctx.import.borrow().clone();
    let naming = match Naming::new(&settings.naming) {
        Ok(n) => Rc::new(n),
        Err((which, e)) => {
            status.set_label(&crate::i18n::trf(
                "The {which} naming template has a problem: {e}. Fix it in Preferences.",
                &[("which", &which), ("e", &e)],
            ));
            bar.set_visible(false);
            return;
        }
    };

    // 1. Unpack and read, off the main thread.
    let ctx2 = ctx.clone();
    let stack2 = stack.clone();
    let import2 = import.clone();
    let dialog2 = dialog.clone();
    let (source2, choices2, mode_copy2, trash_zip2, naming2) = (
        source.clone(),
        choices.clone(),
        mode_copy.clone(),
        trash_zip.clone(),
        naming.clone(),
    );
    let bar2 = bar.clone();
    glib::spawn_future_local(async move {
        let ctx = ctx2;
        let (source, choices, mode_copy, trash_zip, naming, bar) =
            (source2, choices2, mode_copy2, trash_zip2, naming2, bar2);
        let stack = stack2.clone();
        let root = match destination(&ctx).await {
            Some(r) => r,
            None => {
                status.set_label(&tr(
                    "Add a music folder first: Kyumus files imports into it.",
                ));
                bar.set_visible(false);
                return;
            }
        };
        let (tx, rx) = async_channel::unbounded::<f64>();
        {
            let bar = bar.clone();
            glib::spawn_future_local(async move {
                while let Ok(f) = rx.recv().await {
                    bar.set_fraction(f);
                }
            });
        }
        let staging = root.join(".kyumus-import");
        let p = path.clone();
        let opened = runtime()
            .spawn_blocking(move || {
                Source::open(&p, &staging, &|done, total| {
                    let _ = tx.send_blocking(done as f64 / total.max(1) as f64);
                })
            })
            .await;
        let src = match opened {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => {
                status.set_label(&crate::i18n::trf(
                    "Could not import {name}: {e}",
                    &[("name", &name), ("e", &e)],
                ));
                bar.set_visible(false);
                return;
            }
            Err(e) => {
                status.set_label(&crate::i18n::trf(
                    "Could not import {name}: {e}",
                    &[("name", &name), ("e", &e)],
                ));
                bar.set_visible(false);
                return;
            }
        };
        // 2. Group and match against the library.
        status.set_label(&tr("Matching with your library…"));
        bar.pulse();
        let shared = Rc::new(RefCell::new(Some(src)));
        let src = shared.borrow_mut().take().expect("just set");
        let result = ctx
            .db
            .query(move |lib| {
                let albums = src.albums(lib).map_err(|e| match e {
                    kyumus_import::Error::Library(l) => l,
                    other => kyumus_library::Error::Io(std::io::Error::other(other.to_string())),
                });
                let albums = match albums {
                    Ok(a) => a,
                    Err(e) => return Ok((src, Err(e))),
                };
                let mut out = Vec::new();
                for a in albums {
                    let existing = match a.existing {
                        Some(id) => lib.album(id)?,
                        None => None,
                    };
                    // A copy of an album already tagged starts with its tags.
                    let tags = match &existing {
                        Some(e) => lib
                            .album_user_tags(e.summary.id)?
                            .into_iter()
                            .map(|t| t.name)
                            .collect(),
                        None => Vec::new(),
                    };
                    out.push((a, existing, tags));
                }
                Ok((src, Ok(out)))
            })
            .await;
        let (src, albums) = match result {
            Ok((s, Ok(a))) => (s, a),
            Ok((s, Err(e))) => {
                runtime().spawn_blocking(move || s.discard());
                status.set_label(&crate::i18n::trf(
                    "Could not read the library: {e}",
                    &[("e", &e)],
                ));
                return;
            }
            Err(e) => {
                status.set_label(&crate::i18n::trf(
                    "Could not read the library: {e}",
                    &[("e", &e)],
                ));
                return;
            }
        };
        let kind = src.kind;
        source.replace(Some(src));
        if dialog2.parent().is_none() {
            // Closed while reading.
            if let Some(s) = source.borrow_mut().take() {
                runtime().spawn_blocking(move || s.discard());
            }
            return;
        }

        // 3. Show it.
        let body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(24)
            .margin_top(12)
            .margin_bottom(24)
            .margin_start(18)
            .margin_end(18)
            .build();
        for (album, existing, tags) in albums {
            let (tag_row, tags) = crate::user_tags_ui::pending_row(&ctx, tags);
            let discogs = crate::discogs_ui::Card::new(
                &ctx,
                &format!("{} {}", album.group.artist_display, album.group.title),
            );
            discogs.set_release(album.tracks.first().map(|t| PathBuf::from(&t.path_str)));
            let choice = Rc::new(Choice {
                album,
                existing,
                action: Cell::new(Existing::KeepBoth),
                dest: gtk::Label::new(None),
                tags,
                tag_row,
                discogs,
            });
            body.append(&album_card(&choice, &root, &naming));
            choices.borrow_mut().push(choice);
        }
        let options = adw::PreferencesGroup::new();
        if rip {
            // A rip's staging folder: always moved.
        } else if kind == Kind::Folder {
            let row = adw::SwitchRow::builder()
                .title(tr("Keep the original folder"))
                .subtitle(tr("Copy the files rather than moving them"))
                .active(true)
                .build();
            let m = mode_copy.clone();
            row.connect_active_notify(move |r| m.set(r.is_active()));
            options.add(&row);
        } else {
            mode_copy.set(false);
            let row = adw::SwitchRow::builder()
                .title(tr("Move the zip to the trash afterwards"))
                .active(trash_zip.get())
                .build();
            let t = trash_zip.clone();
            row.connect_active_notify(move |r| t.set(r.is_active()));
            options.add(&row);
        }
        body.append(&options);
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&body)
            .propagate_natural_height(true)
            .build();
        stack.add_named(&scroller, Some("albums"));
        stack2.set_visible_child_name("albums");
        import2.set_sensitive(true);
    });

    // 4. Import on confirmation.
    let ctx = ctx.clone();
    import.connect_clicked(move |b| {
        b.set_sensitive(false);
        busy.set(true);
        let Some(src) = source.borrow_mut().take() else {
            return;
        };
        type Work = (Plan, Vec<PathBuf>, String, String, Vec<String>);
        let work: Vec<Work> = choices
            .borrow()
            .iter()
            .filter(|c| c.action.get() != Existing::Skip)
            .map(|c| {
                let (p, replace) = plan_for(c, &src_root(&ctx), &naming);
                let title = format!("{} — {}", c.album.group.artist_display, c.album.group.title);
                let tags = c.tags.borrow().clone();
                (p, replace, title, c.album.group.key.clone(), tags)
            })
            .collect();
        let mode = match src.kind {
            Kind::Zip => Mode::MoveUnpacked,
            Kind::Folder if mode_copy.get() => Mode::Copy,
            Kind::Folder => Mode::Move,
        };
        let trash = trash_zip.get() && src.kind == Kind::Zip;
        if src.kind == Kind::Zip {
            let mut s = ctx.import.borrow_mut();
            s.trash_zip = trash_zip.get();
            s.save(&ctx.data_dir);
        }
        let origin = src.origin.clone();
        let jdir = journal_dir(&ctx.data_dir);
        stack.set_visible_child_name("wait");
        let ctx = ctx.clone();
        let dialog = dialog.clone();
        let bar = bar_of(&stack);
        glib::spawn_future_local(async move {
            if let Some(b) = &bar {
                b.set_fraction(0.0);
            }
            let (tx, rx) = async_channel::unbounded::<f64>();
            if let Some(bar) = bar.clone() {
                glib::spawn_future_local(async move {
                    while let Ok(f) = rx.recv().await {
                        bar.set_fraction(f);
                    }
                });
            }
            let result = runtime()
                .spawn_blocking(move || {
                    let mut done = Vec::new();
                    let n = work.len().max(1);
                    for (k, (p, mut replace, title, key, tags)) in work.into_iter().enumerate() {
                        let tx = tx.clone();
                        // The zip goes to the trash with the last album, so
                        // undoing that import brings it back.
                        if trash && k + 1 == n {
                            replace.push(origin.clone());
                        }
                        let r = apply(&p, mode, &title, &replace, &move |i, total| {
                            let _ = tx.send_blocking(
                                (k as f64 + i as f64 / total.max(1) as f64) / n as f64,
                            );
                        });
                        match r {
                            Ok(j) => {
                                let _ = j.save(&jdir);
                                // The new folder, and any it replaced: the
                                // rescan drops the old copy's tracks.
                                let mut dirs = vec![p.album_dir.clone()];
                                dirs.extend(j.trashed());
                                let files: Vec<(PathBuf, PathBuf)> = p
                                    .files
                                    .iter()
                                    .map(|f| (f.src.clone(), f.dst.clone()))
                                    .collect();
                                done.push(Done {
                                    dirs,
                                    title,
                                    key,
                                    moves: j.moves(),
                                    tags: (p.album_dir.clone(), tags),
                                    files,
                                });
                            }
                            Err(e) => {
                                src.discard();
                                return Err((done, Box::new(e)));
                            }
                        }
                    }
                    src.discard();
                    if rip {
                        // Only an empty folder is removed: anything not
                        // imported stays.
                        let _ = std::fs::remove_dir(&origin);
                    }
                    Ok(done)
                })
                .await;
            let done = match result {
                Ok(Ok(done)) => done,
                Ok(Err((done, e))) => {
                    ctx.error("Import stopped", &(*e).into());
                    done
                }
                Err(e) => {
                    ctx.error("Import failed", &e.into());
                    Vec::new()
                }
            };
            dialog.close();
            if done.is_empty() {
                return;
            }
            let dirs: Vec<PathBuf> = done.iter().flat_map(|d| d.dirs.iter().cloned()).collect();
            let titles: Vec<String> = done.iter().map(|d| d.title.clone()).collect();
            let moves: Vec<(PathBuf, PathBuf)> =
                done.iter().flat_map(|d| d.moves.iter().cloned()).collect();
            let files: Vec<(PathBuf, PathBuf)> =
                done.iter().flat_map(|d| d.files.iter().cloned()).collect();
            crate::discogs_ui::carry_over(&files);
            let tags: Vec<(PathBuf, Vec<String>)> = done
                .iter()
                .filter(|d| !d.tags.1.is_empty())
                .map(|d| d.tags.clone())
                .collect();
            let keys: Vec<String> = done.into_iter().map(|d| d.key).collect();
            {
                // Tags go on before the scan, so it fingerprints the folders.
                let ctx = ctx.clone();
                glib::spawn_future_local(async move {
                    if !moves.is_empty() {
                        let _ = ctx.db.write(move |lib| lib.relink(&moves)).await;
                    }
                    if !tags.is_empty() {
                        let tagged = ctx
                            .db
                            .write(move |lib| {
                                for (dir, names) in &tags {
                                    lib.tag_dirs(std::slice::from_ref(dir), names)?;
                                }
                                Ok(())
                            })
                            .await;
                        match tagged {
                            Ok(()) => ctx.tags_changed(),
                            Err(e) => ctx.error("Could not tag the imported albums", &e),
                        }
                    }
                    ctx.scanner.send(Command::ScanPaths(dirs));
                });
            }
            ctx.toast(&if titles.len() == 1 {
                crate::i18n::trf("Imported {0}", &[("0", &titles[0])])
            } else {
                crate::i18n::ntr(
                    "Imported {n} album",
                    "Imported {n} albums",
                    titles.len() as u32,
                )
            });
            open_when_indexed(&ctx, keys);
        });
    });
}

/// One album imported.
struct Done {
    /// Its folder, and any folders of a copy it replaced.
    dirs: Vec<PathBuf>,
    title: String,
    key: String,
    moves: Vec<(PathBuf, PathBuf)>,
    /// Its folder and the personal tags to give it.
    tags: (PathBuf, Vec<String>),
    /// Every file, from where it was to where it went.
    files: Vec<(PathBuf, PathBuf)>,
}

fn bar_of(stack: &gtk::Stack) -> Option<gtk::ProgressBar> {
    let wait = stack.child_by_name("wait")?;
    let mut c = wait.first_child();
    while let Some(w) = c {
        if let Ok(b) = w.clone().downcast::<gtk::ProgressBar>() {
            return Some(b);
        }
        c = w.next_sibling();
    }
    None
}

/// The music folder imports go into.
pub(crate) async fn destination(ctx: &Ctx) -> Option<PathBuf> {
    let wanted = ctx.import.borrow().destination.clone();
    let roots = ctx.db.query(|lib| lib.roots()).await.ok()?;
    let root = match wanted {
        Some(w) if roots.contains(&w) => w,
        _ => roots.into_iter().next()?,
    };
    ROOT.with(|r| r.replace(Some(root.clone())));
    Some(root)
}

thread_local! {
    static ROOT: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

fn src_root(_ctx: &Ctx) -> PathBuf {
    ROOT.with(|r| r.borrow().clone()).unwrap_or_default()
}

/// The plan for one album given the user's choice, plus folders to trash.
fn plan_for(c: &Choice, root: &Path, naming: &Naming) -> (Plan, Vec<PathBuf>) {
    let a = &c.album;
    match (c.action.get(), &c.existing) {
        (Existing::Replace, Some(old)) => {
            let old_dirs: Vec<PathBuf> = old.variants.iter().map(|v| v.dir.clone()).collect();
            let mut p = plan(a, root, naming, None);
            // Same folder as the copy being replaced: keep apart until it goes.
            if p.album_dir.exists() {
                p = plan(a, root, naming, Some(&quality_suffix(a)));
            }
            (p, old_dirs)
        }
        (_, Some(_)) => {
            let p = plan(a, root, naming, None);
            if p.album_dir.exists() {
                (plan(a, root, naming, Some(&quality_suffix(a))), Vec::new())
            } else {
                (p, Vec::new())
            }
        }
        _ => {
            let p = plan(a, root, naming, None);
            if p.album_dir.exists() && !p.conflicts().is_empty() {
                (plan(a, root, naming, Some(&quality_suffix(a))), Vec::new())
            } else {
                (p, Vec::new())
            }
        }
    }
}

/// Orders copies of an album: lossless first, then bit depth, then rate.
fn rank(q: &kyumus_library::Quality) -> (bool, u32, u32) {
    (
        q.lossless,
        q.bit_depth.filter(|_| q.lossless).unwrap_or(0),
        q.sample_rate.unwrap_or(0),
    )
}

/// Cover, names, quality, tracks, destination and the duplicate choice.
fn album_card(c: &Rc<Choice>, root: &Path, naming: &Rc<Naming>) -> gtk::Box {
    let a = &c.album;
    let card = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(14)
        .build();

    let top = gtk::Box::builder().spacing(18).build();
    let cover = gtk::Picture::builder()
        .width_request(140)
        .height_request(140)
        .content_fit(gtk::ContentFit::Cover)
        .css_classes(["import-cover"])
        .build();
    if let Some(p) = &a.cover {
        cover.set_filename(Some(p));
    }
    let info = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .valign(gtk::Align::Center)
        .hexpand(true)
        .build();
    let title = gtk::Label::builder()
        .label(&a.group.title)
        .xalign(0.0)
        .wrap(true)
        .css_classes(["title-2"])
        .build();
    let artist = gtk::Label::builder()
        .label(&a.group.artist_display)
        .xalign(0.0)
        .wrap(true)
        .css_classes(["title-4"])
        .build();
    let mut meta = Vec::new();
    if let Some(y) = a.group.year {
        meta.push(y.to_string());
    }
    meta.push(format::count(a.tracks.len() as u32, "track"));
    meta.push(format::total_time(
        a.tracks.iter().map(|t| t.stream.duration_ms).sum(),
    ));
    let new_q = a.tracks.first().map(|t| kyumus_library::Quality {
        codec: t.stream.codec.to_owned(),
        lossless: t.stream.lossless,
        sample_rate: a.tracks.iter().filter_map(|t| t.stream.sample_rate).max(),
        bit_depth: a.tracks.iter().filter_map(|t| t.stream.bit_depth).max(),
    });
    if let Some(q) = &new_q {
        meta.push(q.to_string());
    }
    if !a.booklets.is_empty() {
        meta.push("booklet".into());
    }
    let meta = gtk::Label::builder()
        .label(meta.join(" · "))
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();
    info.append(&title);
    info.append(&artist);
    info.append(&meta);
    c.tag_row.set_margin_top(6);
    info.append(&c.tag_row);
    top.append(&cover);
    top.append(&info);
    card.append(&top);

    // Already in the library?
    if let Some(old) = &c.existing {
        let quals: Vec<String> = old.variants.iter().map(|v| v.quality.to_string()).collect();
        let best_old = old.variants.iter().map(|v| rank(&v.quality)).max();
        let new_rank = new_q.as_ref().map(rank);
        // A better copy replaces by default; the same or worse is skipped.
        let (verdict, default) = match (new_rank, best_old) {
            (Some(n), Some(o)) if n > o => ("This copy is better.", "replace"),
            (Some(n), Some(o)) if n == o => ("This copy is the same quality.", "skip"),
            _ => ("The copy you have is better.", "skip"),
        };
        let note = gtk::Label::builder()
            .label(crate::i18n::trf(
                "Already in your library as {0}. {verdict}",
                &[("0", &quals.join(" and ")), ("verdict", &verdict)],
            ))
            .xalign(0.0)
            .wrap(true)
            .build();
        let group = adw::ToggleGroup::builder()
            .halign(gtk::Align::Start)
            .build();
        for (name, label) in [
            ("both", "Keep Both"),
            ("replace", "Replace"),
            ("skip", "Skip"),
        ] {
            group.add(adw::Toggle::builder().name(name).label(label).build());
        }
        group.set_active_name(Some(default));
        let bx = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["card", "duplicate-card"])
            .build();
        bx.append(&note);
        bx.append(&group);
        let explain = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dim-label", "caption"])
            .build();
        bx.append(&explain);
        card.append(&bx);
        let c2 = c.clone();
        let root = root.to_path_buf();
        let naming = naming.clone();
        let update = move |name: &str| {
            c2.action.set(match name {
                "replace" => Existing::Replace,
                "skip" => Existing::Skip,
                _ => Existing::KeepBoth,
            });
            explain.set_label(match c2.action.get() {
                Existing::KeepBoth => {
                    "Both copies stay; the album page lets you pick which to play."
                }
                Existing::Replace => {
                    "The copy already there goes to the trash once the new one is in."
                }
                Existing::Skip => "This album won't be imported.",
            });
            show_dest(&c2, &root, &naming);
        };
        update(default);
        group.connect_active_name_notify(move |g| {
            update(g.active_name().as_deref().unwrap_or("both"));
        });
    }

    c.dest.set_xalign(0.0);
    c.dest.set_wrap(true);
    c.dest.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    c.dest.set_selectable(true);
    c.dest.add_css_class("monospace");
    c.dest.add_css_class("caption");
    let dest_title = gtk::Label::builder()
        .label(tr("Goes to"))
        .xalign(0.0)
        .css_classes(["heading"])
        .build();
    card.append(&dest_title);
    card.append(&c.dest);
    show_dest(c, root, naming);
    card.append(c.discogs.widget());

    let tracks = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    for t in &a.tracks {
        let row = gtk::Box::builder()
            .spacing(12)
            .css_classes(["import-track"])
            .build();
        row.append(
            &gtk::Label::builder()
                .label(t.track.map(|n| n.to_string()).unwrap_or_default())
                .width_chars(3)
                .xalign(1.0)
                .css_classes(["dim-label", "numeric"])
                .build(),
        );
        row.append(
            &gtk::Label::builder()
                .label(&t.title)
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build(),
        );
        row.append(
            &gtk::Label::builder()
                .label(format::track_time(t.stream.duration_ms))
                .css_classes(["dim-label", "numeric"])
                .build(),
        );
        tracks.append(
            &gtk::ListBoxRow::builder()
                .child(&row)
                .activatable(false)
                .build(),
        );
    }
    card.append(&tracks);
    card
}

fn show_dest(c: &Choice, root: &Path, naming: &Naming) {
    if c.action.get() == Existing::Skip {
        c.dest.set_label(&tr("—"));
        return;
    }
    let (p, _) = plan_for(c, root, naming);
    let rel = p.album_dir.strip_prefix(root).unwrap_or(&p.album_dir);
    let mut lines = vec![format!("{}/", rel.display())];
    for f in p.files.iter().take(3) {
        if let Ok(r) = f.dst.strip_prefix(&p.album_dir) {
            lines.push(format!("  {}", r.display()));
        }
    }
    if p.files.len() > 3 {
        lines.push(crate::i18n::trf(
            "  … {0} more",
            &[("0", &(p.files.len() - 3))],
        ));
    }
    c.dest.set_label(&lines.join("\n"));
    c.dest
        .set_tooltip_text(Some(&p.album_dir.to_string_lossy()));
}

/// Once the scan has indexed the import, open it (the first album).
fn open_when_indexed(ctx: &Ctx, keys: Vec<String>) {
    let tries = Rc::new(Cell::new(0));
    let ctx2 = ctx.clone();
    ctx.on_library_changed(move || {
        tries.set(tries.get() + 1);
        if tries.get() > 5 {
            return false;
        }
        let key = keys.first().cloned().unwrap_or_default();
        let ctx = ctx2.clone();
        let done = Rc::new(Cell::new(false));
        let d = done.clone();
        glib::spawn_future_local(async move {
            if let Ok(Some(id)) = ctx.db.query(move |lib| lib.album_by_key(&key)).await {
                d.set(true);
                ctx::open_album(&ctx, id);
            }
        });
        // Keep listening until found (the query above runs later, so check
        // on the next change too).
        !done.get()
    });
}
