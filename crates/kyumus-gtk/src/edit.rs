//! Changing an album: its tags, cover, file names and ReplayGain values.
//! Every change is journaled; a toast offers Undo, and Import → Recent
//! Changes keeps the history.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use adw::{gdk, gio, glib};
use kyumus_import::tags::{self, Field, Gain, Values};
use kyumus_import::{Journal, Mode, Naming, Source, apply, artwork, plan, remove_emptied, undo};
use kyumus_library::TrackRow;
use kyumus_player::loudness::{self, format_gain, format_peak};

use crate::ctx::{Ctx, open_album_page};
use crate::db::{Command, runtime};
use crate::i18n::tr;
use crate::import_settings::journal_dir;

/// The copy of an album being changed.
#[derive(Clone)]
pub struct Target {
    pub title: String,
    pub artist: String,
    pub dir: PathBuf,
    pub tracks: Vec<TrackRow>,
}

impl Target {
    fn paths(&self) -> Vec<PathBuf> {
        self.tracks.iter().map(|t| t.path.clone()).collect()
    }

    fn first(&self) -> PathBuf {
        self.tracks
            .first()
            .map(|t| t.path.clone())
            .unwrap_or_default()
    }
}

/// Save `j`, rescan `dirs`, reopen the album holding `track` once indexed,
/// and offer Undo.
fn finish(
    ctx: &Ctx,
    j: Journal,
    message: &str,
    dirs: Vec<PathBuf>,
    track: PathBuf,
    undo_track: PathBuf,
) {
    let file = match j.save(&journal_dir(&ctx.data_dir)) {
        Ok(f) => Some(f),
        Err(e) => {
            crate::diag::warn(&format!("could not save the change history: {e}"));
            None
        }
    };
    ctx.relink(&j, false);
    rescan_and_reopen(ctx, dirs.clone(), track);
    let toast = adw::Toast::builder()
        .title(message)
        .button_label(tr("Undo"))
        .timeout(8)
        .build();
    let ctx2 = ctx.clone();
    toast.connect_button_clicked(move |_| {
        let (ctx, j, file, dirs, undo_track) = (
            ctx2.clone(),
            j.clone(),
            file.clone(),
            dirs.clone(),
            undo_track.clone(),
        );
        glib::spawn_future_local(async move {
            let j2 = j.clone();
            let r = runtime().spawn_blocking(move || undo(&j2)).await;
            match r {
                Ok(Ok(())) => {
                    ctx.relink(&j, true);
                    if let Some(f) = file {
                        let _ = std::fs::remove_file(f);
                    }
                    ctx.toast("Undone");
                    ctx.trash_note(&j);
                    rescan_and_reopen(&ctx, dirs, undo_track);
                }
                Ok(Err(e)) => ctx.error("Could not undo", &e.into()),
                Err(e) => ctx.error("Could not undo", &e.into()),
            }
        });
    });
    crate::ctx::add_toast(ctx, toast);
}

fn rescan_and_reopen(ctx: &Ctx, dirs: Vec<PathBuf>, track: PathBuf) {
    ctx.scanner.send(Command::ScanPaths(dirs));
    let ctx2 = ctx.clone();
    let once = Rc::new(Cell::new(false));
    ctx.on_library_changed(move || {
        if once.replace(true) {
            return false;
        }
        let ctx = ctx2.clone();
        let track = track.clone();
        glib::spawn_future_local(async move {
            if let Ok(Some(id)) = ctx.db.query(move |lib| lib.album_of_path(&track)).await {
                open_album_page(&ctx, id, true);
            }
        });
        false
    });
}

fn fail(ctx: &Ctx, what: &str, e: impl std::fmt::Display) {
    ctx.error(what, &anyhow::anyhow!("{e}"));
}

// ---------------------------------------------------------------- tags

struct FieldRow {
    field: Field,
    entry: adw::EntryRow,
    dirty: Rc<Cell<bool>>,
}

fn field_row(field: Field, values: &[Option<Vec<String>>]) -> FieldRow {
    // The same in every file, or mixed?
    let first = values.first().cloned().flatten().unwrap_or_default();
    let same = values
        .iter()
        .all(|v| v.clone().unwrap_or_default() == first);
    let entry = adw::EntryRow::builder()
        .title(if same {
            field.label().to_owned()
        } else {
            crate::i18n::trf(
                "{0} · mixed, left as is unless changed",
                &[("0", &field.label())],
            )
        })
        .text(if same {
            tags::join(&first)
        } else {
            String::new()
        })
        .build();
    if field.multi() {
        entry.set_tooltip_text(Some(&tr("Separate several with “;”")));
    }
    let dirty = Rc::new(Cell::new(false));
    let d = dirty.clone();
    entry.connect_changed(move |_| d.set(true));
    FieldRow {
        field,
        entry,
        dirty,
    }
}

/// The tag editor: album-wide fields for every track, then each track.
pub fn edit_tags(ctx: &Ctx, t: &Target) {
    let cancel = gtk::Button::with_label(&tr("Cancel"));
    let save = gtk::Button::builder()
        .label(tr("Save"))
        .sensitive(false)
        .css_classes(["suggested-action"])
        .build();
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    header.pack_start(&cancel);
    header.pack_end(&save);
    let stack = gtk::Stack::new();
    stack.add_named(
        &adw::Spinner::builder()
            .width_request(32)
            .height_request(32)
            .build(),
        Some("wait"),
    );
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&stack));
    let dialog = adw::Dialog::builder()
        .title(crate::i18n::trf("Edit Tags · {0}", &[("0", &t.title)]))
        .content_width(620)
        .content_height(780)
        .child(&view)
        .build();
    dialog.present(Some(&ctx.window));
    {
        let d = dialog.clone();
        cancel.connect_clicked(move |_| {
            d.close();
        });
    }

    let ctx = ctx.clone();
    let t = t.clone();
    glib::spawn_future_local(async move {
        let paths = t.paths();
        let read = runtime()
            .spawn_blocking(move || {
                paths
                    .iter()
                    .map(|p| tags::read(p).map_err(|e| e.to_string()))
                    .collect::<Vec<Result<Values, String>>>()
            })
            .await
            .unwrap_or_default();
        if let Some(Err(e)) = read.iter().find(|r| r.is_err()) {
            let status = adw::StatusPage::builder()
                .icon_name("dialog-warning-symbolic")
                .title(tr("These Files Can't Be Edited"))
                .description(glib::markup_escape_text(e))
                .build();
            stack.add_named(&status, Some("error"));
            stack.set_visible_child_name("error");
            return;
        }
        let values: Vec<Values> = read.into_iter().map(|r| r.unwrap_or_default()).collect();

        let page = adw::PreferencesPage::new();
        let album = adw::PreferencesGroup::builder()
            .title(tr("Album"))
            .description(crate::i18n::trf(
                "Applies to all {0} tracks of this copy",
                &[("0", &values.len())],
            ))
            .build();
        let mut album_rows = Vec::new();
        for f in Field::ALBUM {
            let per: Vec<Option<Vec<String>>> = values.iter().map(|v| v.get(f).cloned()).collect();
            let row = field_row(*f, &per);
            album.add(&row.entry);
            album_rows.push(row);
        }
        page.add(&album);

        let tracks = adw::PreferencesGroup::builder().title(tr("Tracks")).build();
        let mut track_rows: Vec<Vec<FieldRow>> = Vec::new();
        for (i, (v, tr)) in values.iter().zip(&t.tracks).enumerate() {
            let exp = adw::ExpanderRow::builder()
                .title(glib::markup_escape_text(&tr.title))
                .subtitle(glib::markup_escape_text(&format!(
                    "{} · {}",
                    tr.track.map_or(format!("{}", i + 1), |n| n.to_string()),
                    tr.path.file_name().unwrap_or_default().to_string_lossy()
                )))
                .build();
            let mut rows = Vec::new();
            for f in Field::TRACK {
                let row = field_row(*f, &[v.get(f).cloned()]);
                exp.add_row(&row.entry);
                rows.push(row);
            }
            tracks.add(&exp);
            track_rows.push(rows);
        }
        page.add(&tracks);
        let note = adw::PreferencesGroup::builder()
            .description(tr(
                "Only the fields you change are written; the old values are kept so the \
                 edit can be undone.",
            ))
            .build();
        page.add(&note);
        stack.add_named(&page, Some("form"));
        stack.set_visible_child_name("form");
        save.set_sensitive(true);

        let album_rows = Rc::new(album_rows);
        let track_rows = Rc::new(track_rows);
        let (ctx2, t2, dialog2) = (ctx.clone(), t.clone(), dialog.clone());
        save.connect_clicked(move |b| {
            // Album-wide first; a track's own change wins.
            let mut changes = Vec::new();
            for (tr, rows) in t2.tracks.iter().zip(track_rows.iter()) {
                let mut fields: BTreeMap<Field, Vec<String>> = BTreeMap::new();
                for r in album_rows.iter().chain(rows.iter()) {
                    if r.dirty.get() {
                        fields.insert(r.field, tags::split(r.field, &r.entry.text()));
                    }
                }
                if !fields.is_empty() {
                    changes.push((tr.path.clone(), fields.into_iter().collect::<Vec<_>>()));
                }
            }
            if changes.is_empty() {
                dialog2.close();
                return;
            }
            b.set_sensitive(false);
            let n = changes.len();
            let (ctx, t, dialog) = (ctx2.clone(), t2.clone(), dialog2.clone());
            glib::spawn_future_local(async move {
                let (title, dir) = (
                    crate::i18n::trf("Tags · {0}", &[("0", &t.title)]),
                    t.dir.clone(),
                );
                let r = runtime()
                    .spawn_blocking(move || tags::write(&changes, &title, &dir))
                    .await;
                dialog.close();
                match r {
                    Ok(Ok(j)) => finish(
                        &ctx,
                        j,
                        &crate::i18n::trf(
                            "Updated tags in {0}",
                            &[("0", &crate::format::count(n as u32, "file"))],
                        ),
                        vec![t.dir.clone()],
                        t.first(),
                        t.first(),
                    ),
                    Ok(Err(e)) => fail(&ctx, "Could not save tags", e),
                    Err(e) => fail(&ctx, "Could not save tags", e),
                }
            });
        });
    });
}

// ---------------------------------------------------------------- covers

fn texture(bytes: &[u8]) -> Option<gdk::Texture> {
    gdk::Texture::from_bytes(&glib::Bytes::from(bytes)).ok()
}

/// Show `bytes` and ask before making it the cover.
fn confirm_cover(ctx: &Ctx, t: &Target, bytes: Vec<u8>, heading: &str, body: &str) {
    let Some(tex) = texture(&bytes) else {
        ctx.toast("That image could not be read");
        return;
    };
    let pic = gtk::Picture::builder()
        .paintable(&tex)
        .content_fit(gtk::ContentFit::Contain)
        .width_request(300)
        .height_request(300)
        .css_classes(["import-cover"])
        .build();
    let size = gtk::Label::builder()
        .label(format!(
            "{} × {} · {}",
            tex.width(),
            tex.height(),
            glib::format_size(bytes.len() as u64)
        ))
        .css_classes(["dim-label", "caption"])
        .build();
    let bx = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .build();
    bx.append(&pic);
    bx.append(&size);
    let dialog = adw::AlertDialog::builder()
        .heading(heading)
        .body(body)
        .extra_child(&bx)
        .close_response("cancel")
        .default_response("use")
        .build();
    dialog.add_responses(&[
        ("cancel", tr("Cancel").as_str()),
        ("use", tr("Use This Cover").as_str()),
    ]);
    dialog.set_response_appearance("use", adw::ResponseAppearance::Suggested);
    let (ctx2, t) = (ctx.clone(), t.clone());
    dialog.connect_response(None, move |_, r| {
        if r != "use" {
            return;
        }
        let (ctx, t, bytes) = (ctx2.clone(), t.clone(), bytes.clone());
        glib::spawn_future_local(async move {
            let (dir, title) = (
                t.dir.clone(),
                crate::i18n::trf("Cover · {0}", &[("0", &t.title)]),
            );
            let r = runtime()
                .spawn_blocking(move || artwork::set_cover(&dir, &bytes, &title))
                .await;
            match r {
                Ok(Ok(j)) => finish(
                    &ctx,
                    j,
                    "Cover changed",
                    vec![t.dir.clone()],
                    t.first(),
                    t.first(),
                ),
                Ok(Err(e)) => fail(&ctx, "Could not change the cover", e),
                Err(e) => fail(&ctx, "Could not change the cover", e),
            }
        });
    });
    dialog.present(Some(&ctx.window));
}

pub fn choose_cover(ctx: &Ctx, t: &Target) {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("Images"));
    for s in ["jpg", "jpeg", "png", "webp"] {
        filter.add_suffix(s);
    }
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let dialog = gtk::FileDialog::builder()
        .title(tr("Choose a Cover"))
        .modal(true)
        .filters(&filters)
        .initial_folder(&gio::File::for_path(&t.dir))
        .build();
    let (ctx2, t) = (ctx.clone(), t.clone());
    dialog.open(Some(&ctx.window), gio::Cancellable::NONE, move |r| {
        let Some(path) = r.ok().and_then(|f| f.path()) else {
            return;
        };
        match artwork::read_image(&path) {
            Ok(bytes) => confirm_cover(
                &ctx2,
                &t,
                bytes,
                "Use This Cover?",
                &crate::i18n::trf(
                    "For {0} by {1}. The current cover goes to the trash.",
                    &[("0", &t.title), ("1", &t.artist)],
                ),
            ),
            Err(e) => fail(&ctx2, "Could not read the image", e),
        }
    });
}

pub fn find_cover(ctx: &Ctx, t: &Target) {
    let toast = adw::Toast::builder()
        .title(tr("Looking on the Cover Art Archive…"))
        .timeout(0)
        .build();
    crate::ctx::add_toast(ctx, toast.clone());
    let (ctx, t) = (ctx.clone(), t.clone());
    glib::spawn_future_local(async move {
        let first = t.first();
        let (artist, album) = (t.artist.clone(), t.title.clone());
        let r = runtime()
            .spawn_blocking(move || {
                let scanned = kyumus_library::read_path(&first);
                let q = artwork::Query {
                    musicbrainz_release: tags::musicbrainz_release(&first),
                    barcode: scanned.barcode,
                    artist: scanned.album_artists.first().cloned().unwrap_or(artist),
                    album: scanned.album.unwrap_or(album),
                };
                artwork::find_online(&q)
            })
            .await;
        toast.dismiss();
        match r {
            Ok(Ok(Some(f))) => {
                let how = match f.via {
                    "tagged" => "the MusicBrainz release tagged in the files",
                    "barcode" => "the album's barcode",
                    _ => "the artist and title",
                };
                let body = crate::i18n::trf(
                    "Found by {how}: {0} — {1}. The current cover goes to the trash.",
                    &[("how", &how), ("0", &f.artist), ("1", &f.title)],
                );
                confirm_cover(&ctx, &t, f.bytes, "Use This Cover?", &body);
            }
            Ok(Ok(None)) => ctx.toast("No cover found for this album on the Cover Art Archive"),
            Ok(Err(e)) => fail(&ctx, "Could not look for a cover", e),
            Err(e) => fail(&ctx, "Could not look for a cover", e),
        }
    });
}

// ---------------------------------------------------------------- loudness

pub fn analyse_loudness(ctx: &Ctx, t: &Target) {
    let close = gtk::Button::with_label(&tr("Close"));
    let write = gtk::Button::builder()
        .label(tr("Write Tags"))
        .sensitive(false)
        .css_classes(["suggested-action"])
        .build();
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    header.pack_start(&close);
    header.pack_end(&write);
    let bar = gtk::ProgressBar::builder()
        .margin_start(24)
        .margin_end(24)
        .build();
    let status = gtk::Label::builder()
        .label(tr("Measuring loudness…"))
        .css_classes(["dim-label"])
        .build();
    let waiting = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .valign(gtk::Align::Center)
        .build();
    waiting.append(&status);
    waiting.append(&bar);
    let stack = gtk::Stack::new();
    stack.add_named(&waiting, Some("wait"));
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&stack));
    let dialog = adw::Dialog::builder()
        .title(crate::i18n::trf("Loudness · {0}", &[("0", &t.title)]))
        .content_width(600)
        .content_height(640)
        .child(&view)
        .build();
    dialog.present(Some(&ctx.window));
    {
        let d = dialog.clone();
        close.connect_clicked(move |_| {
            d.close();
        });
    }
    let (ctx, t) = (ctx.clone(), t.clone());
    glib::spawn_future_local(async move {
        let (tx, rx) = async_channel::unbounded::<f64>();
        {
            let bar = bar.clone();
            glib::spawn_future_local(async move {
                while let Ok(f) = rx.recv().await {
                    bar.set_fraction(f);
                }
            });
        }
        let paths = t.paths();
        let r = runtime()
            .spawn_blocking(move || {
                loudness::analyse_album(&paths, &|d, n| {
                    let _ = tx.send_blocking(d as f64 / n.max(1) as f64);
                })
            })
            .await;
        let r = match r {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                status.set_label(&crate::i18n::trf("Could not measure: {e}", &[("e", &e)]));
                return;
            }
            Err(e) => {
                status.set_label(&crate::i18n::trf("Could not measure: {e}", &[("e", &e)]));
                return;
            }
        };
        let page = adw::PreferencesPage::new();
        let album = adw::PreferencesGroup::builder()
            .title(tr("Album"))
            .description(tr(
                "Measured to EBU R128; gains bring each to ReplayGain 2.0's −18 LUFS. \
                 Kyumus applies them in standard output when ReplayGain is on in \
                 Preferences; bit-perfect output never changes volume.",
            ))
            .build();
        let row = |title: &str, lufs: f64, gain: f64, peak: f64| {
            let r = adw::ActionRow::builder()
                .title(glib::markup_escape_text(title))
                .subtitle(format!("{lufs:.1} LUFS · peak {}", format_peak(peak)))
                .build();
            r.add_suffix(
                &gtk::Label::builder()
                    .label(format_gain(gain))
                    .css_classes(["numeric", "heading"])
                    .build(),
            );
            r
        };
        album.add(&row(&t.title, r.lufs, r.gain(), r.peak));
        page.add(&album);
        let tracks = adw::PreferencesGroup::builder().title(tr("Tracks")).build();
        for (tl, tr) in r.tracks.iter().zip(&t.tracks) {
            tracks.add(&row(&tr.title, tl.lufs, tl.gain(), tl.peak));
        }
        page.add(&tracks);
        stack.add_named(&page, Some("result"));
        stack.set_visible_child_name("result");
        write.set_sensitive(true);
        let (ctx2, t2, dialog2) = (ctx.clone(), t.clone(), dialog.clone());
        write.connect_clicked(move |b| {
            b.set_sensitive(false);
            let gains: Vec<Gain> = r
                .tracks
                .iter()
                .map(|x| Gain {
                    path: x.path.clone(),
                    gain: x.gain(),
                    peak: x.peak,
                })
                .collect();
            let changes = tags::replaygain_changes(&gains, r.gain(), r.peak);
            let (ctx, t, dialog) = (ctx2.clone(), t2.clone(), dialog2.clone());
            glib::spawn_future_local(async move {
                let (title, dir) = (
                    crate::i18n::trf("ReplayGain · {0}", &[("0", &t.title)]),
                    t.dir.clone(),
                );
                let res = runtime()
                    .spawn_blocking(move || tags::write(&changes, &title, &dir))
                    .await;
                dialog.close();
                match res {
                    Ok(Ok(j)) => finish(
                        &ctx,
                        j,
                        "ReplayGain tags written",
                        vec![t.dir.clone()],
                        t.first(),
                        t.first(),
                    ),
                    Ok(Err(e)) => fail(&ctx, "Could not write tags", e),
                    Err(e) => fail(&ctx, "Could not write tags", e),
                }
            });
        });
    });
}

// ---------------------------------------------------------------- rename

/// Rename an album's files (and move its folder) by the naming templates,
/// after showing what will change.
pub fn rename_files(ctx: &Ctx, t: &Target) {
    let settings = ctx.import.borrow().naming.clone();
    let naming = match Naming::new(&settings) {
        Ok(n) => n,
        Err((which, e)) => {
            ctx.toast(&crate::i18n::trf(
                "The {which} naming template has a problem: {e}",
                &[("which", &which), ("e", &e)],
            ));
            return;
        }
    };
    let (ctx, t) = (ctx.clone(), t.clone());
    glib::spawn_future_local(async move {
        let dir = t.dir.clone();
        let first = t.first();
        let planned = ctx
            .db
            .query(move |lib| {
                let root = lib
                    .roots()?
                    .into_iter()
                    .filter(|r| dir.starts_with(r))
                    .max_by_key(|r| r.components().count());
                let Some(root) = root else {
                    return Ok(Err("not inside a music folder".to_owned()));
                };
                let src = match Source::open(&dir, &root.join(".kyumus-import"), &|_, _| {}) {
                    Ok(s) => s,
                    Err(e) => return Ok(Err(e.to_string())),
                };
                let albums = match src.albums(lib) {
                    Ok(a) => a,
                    Err(e) => return Ok(Err(e.to_string())),
                };
                let album = albums
                    .into_iter()
                    .find(|a| a.tracks.iter().any(|x| Path::new(&x.path_str) == first));
                Ok(match album {
                    Some(a) => Ok((plan(&a, &root, &naming, None).without_noops(), root)),
                    None => Err("could not read the album's files".to_owned()),
                })
            })
            .await;
        let (p, root) = match planned {
            Ok(Ok(x)) => x,
            Ok(Err(e)) => {
                return ctx.toast(&crate::i18n::trf(
                    "Could not plan the rename: {e}",
                    &[("e", &e)],
                ));
            }
            Err(e) => return ctx.error("Could not plan the rename", &e),
        };
        if p.files.is_empty() {
            ctx.toast("Already named by your templates");
            return;
        }
        let conflicts = p.conflicts().len();
        let list = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .css_classes(["monospace", "caption"])
            .build();
        let rel = |x: &Path| x.strip_prefix(&root).unwrap_or(x).display().to_string();
        let mut lines = Vec::new();
        if p.album_dir != t.dir {
            lines.push(crate::i18n::trf(
                "Folder\n  {0}\n→ {1}\n",
                &[("0", &rel(&t.dir)), ("1", &rel(&p.album_dir))],
            ));
        }
        // Files by name, relative to their album folder.
        let inside = |x: &Path, dir: &Path| x.strip_prefix(dir).unwrap_or(x).display().to_string();
        for f in p.files.iter().take(60) {
            let (old, new) = (inside(&f.src, &t.dir), inside(&f.dst, &p.album_dir));
            if old != new {
                lines.push(format!("{old}\n→ {new}"));
            }
        }
        if p.files.len() > 60 {
            lines.push(crate::i18n::trf(
                "… and {0} more",
                &[("0", &(p.files.len() - 60))],
            ));
        }
        list.set_label(&lines.join("\n"));
        list.set_margin_top(10);
        list.set_margin_bottom(10);
        list.set_margin_start(12);
        list.set_margin_end(12);
        let scroller = gtk::ScrolledWindow::builder()
            .child(&list)
            .css_classes(["card"])
            .width_request(520)
            .min_content_height(280)
            .max_content_height(420)
            .propagate_natural_height(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        let body = if conflicts > 0 {
            crate::i18n::trf(
                "{0} can't be renamed: a file with the new name is already there.",
                &[("0", &crate::format::count(conflicts as u32, "file"))],
            )
        } else {
            crate::i18n::trf(
                "{0} will be renamed by your naming templates. This can be undone.",
                &[("0", &crate::format::count(p.files.len() as u32, "file"))],
            )
        };
        let dialog = adw::AlertDialog::builder()
            .heading(tr("Rename Files?"))
            .prefer_wide_layout(true)
            .body(body)
            .extra_child(&scroller)
            .close_response("cancel")
            .default_response("rename")
            .build();
        dialog.add_responses(&[
            ("cancel", tr("Cancel").as_str()),
            ("rename", tr("Rename").as_str()),
        ]);
        dialog.set_response_appearance("rename", adw::ResponseAppearance::Suggested);
        dialog.set_response_enabled("rename", conflicts == 0);
        let p = Rc::new(p);
        let (ctx2, t2) = (ctx.clone(), t.clone());
        dialog.connect_response(None, move |_, r| {
            if r != "rename" {
                return;
            }
            let (ctx, t, p, root) = (ctx2.clone(), t2.clone(), p.clone(), root.clone());
            glib::spawn_future_local(async move {
                let new_first = p
                    .files
                    .iter()
                    .find(|f| f.src == t.first())
                    .map_or(t.first(), |f| f.dst.clone());
                let dirs = vec![t.dir.clone(), p.album_dir.clone()];
                let (plan2, title) = (
                    (*p).clone(),
                    crate::i18n::trf("Rename · {0}", &[("0", &t.title)]),
                );
                let res = runtime()
                    .spawn_blocking(move || {
                        let mut j = apply(&plan2, Mode::Move, &title, &[], &|_, _| {})?;
                        remove_emptied(&mut j, &root);
                        Ok::<_, kyumus_import::Error>(j)
                    })
                    .await;
                match res {
                    Ok(Ok(j)) => finish(&ctx, j, "Files renamed", dirs, new_first, t.first()),
                    Ok(Err(e)) => fail(&ctx, "Could not rename", e),
                    Err(e) => fail(&ctx, "Could not rename", e),
                }
            });
        });
        dialog.present(Some(&ctx.window));
    });
}

// ---------------------------------------------------------------- booklets

/// PDFs in `dir`: digital booklets.
pub fn booklets(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")))
        .collect();
    v.sort();
    v
}
