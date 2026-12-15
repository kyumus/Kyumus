//! Audio CDs on the Import page: notice a disc in the drive, look it up
//! (only when allowed), let the details be checked and corrected, rip it
//! securely, and hand the result to the usual import preview.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use adw::glib;
use adw::prelude::*;
use kyumus_cd::accuraterip::{self, Record};
use kyumus_cd::disc::{SECTORS_PER_SECOND, msf};
use kyumus_cd::ids::{self, AccurateRipId};
use kyumus_cd::musicbrainz::{self, Candidate};
use kyumus_cd::offsets::{self, Offsets, drive_key};
use kyumus_cd::rip::DEFAULT_RETRIES;
use kyumus_cd::{AlbumMeta, Disc};
use kyumus_import::artwork;
use kyumus_import::cdrip::{self, Outcome, Progress, RipOptions, Verdict};

use crate::ctx::Ctx;
use crate::db::runtime;
use crate::i18n::{tr, trf};

fn offsets_file(ctx: &Ctx) -> PathBuf {
    ctx.data_dir.join("drive-offsets.json")
}

/// Where a disc is ripped to before it's imported.
fn staging(root: &Path, disc: &Disc) -> PathBuf {
    root.join(".kyumus-import")
        .join(format!("cd-{}", ids::musicbrainz(&disc.toc)))
}

fn has_flac(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|e| e.path().extension().is_some_and(|x| x == "flac"))
    })
}

/// Sectors of data on the disc in `device`, from sysfs: 0 with no disc.
fn disc_size(device: &Path) -> u64 {
    let Some(name) = device.file_name() else {
        return 0;
    };
    std::fs::read_to_string(Path::new("/sys/block").join(name).join("size"))
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

/// The drive's name from sysfs (works with no disc in it).
fn drive_name(device: &Path) -> String {
    let Some(name) = device.file_name() else {
        return String::new();
    };
    let dev = Path::new("/sys/block").join(name).join("device");
    let read = |f: &str| {
        std::fs::read_to_string(dev.join(f))
            .map(|s| s.trim().to_owned())
            .unwrap_or_default()
    };
    format!("{} {}", read("vendor"), read("model"))
        .trim()
        .to_owned()
}

/// The empty drive: a state, not an error, so no Eject button either.
fn show_no_disc(row: &adw::ActionRow, device: &Path) {
    row.set_title(&tr("No disc"));
    let drive = drive_name(device);
    row.set_subtitle(&glib::markup_escape_text(&if drive.is_empty() {
        tr("Insert an audio CD")
    } else {
        trf("Insert an audio CD into the {drive}", &[("drive", &drive)])
    }));
}

/// A lower-case error message as a sentence: "No disc in the drive".
fn sentence(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

fn length(disc: &Disc) -> String {
    let toc = &disc.toc;
    let secs = (toc.audio_leadout() - toc.hidden_pregap()) / SECTORS_PER_SECOND;
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// The "Audio CD" group for the Import page. Hidden with no CD drive.
pub fn section(ctx: &Ctx) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(tr("Audio CD"))
        .visible(false)
        .build();
    let row = adw::ActionRow::builder().build();
    let spinner = adw::Spinner::builder().visible(false).build();
    let eject = gtk::Button::builder()
        .icon_name("media-eject-symbolic")
        .tooltip_text(tr("Eject"))
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .visible(false)
        .build();
    let import_rip = gtk::Button::builder()
        .label(tr("Import Rip…"))
        .valign(gtk::Align::Center)
        .visible(false)
        .build();
    let rip = gtk::Button::builder()
        .label(tr("Rip…"))
        .valign(gtk::Align::Center)
        .css_classes(["suggested-action"])
        .visible(false)
        .build();
    row.add_prefix(
        &gtk::Image::builder()
            .icon_name("media-optical-cd-audio-symbolic")
            .build(),
    );
    row.add_suffix(&spinner);
    row.add_suffix(&eject);
    row.add_suffix(&import_rip);
    row.add_suffix(&rip);
    group.add(&row);

    // (device, size last seen); the disc as read.
    let seen: Rc<RefCell<Option<(PathBuf, u64)>>> = Rc::default();
    let disc: Rc<RefCell<Option<Disc>>> = Rc::default();
    let busy = Rc::new(Cell::new(false));

    let refresh = {
        let ctx = ctx.clone();
        let (group, row, spinner, eject, import_rip, rip) = (
            group.downgrade(),
            row.clone(),
            spinner.clone(),
            eject.clone(),
            import_rip.clone(),
            rip.clone(),
        );
        let (seen, disc, busy) = (seen.clone(), disc.clone(), busy.clone());
        move |force: bool| -> glib::ControlFlow {
            let Some(group) = group.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if busy.get() {
                return glib::ControlFlow::Continue;
            }
            let Some(device) = kyumus_cd::drives().into_iter().next() else {
                group.set_visible(false);
                seen.replace(None);
                return glib::ControlFlow::Continue;
            };
            group.set_visible(true);
            let size = disc_size(&device);
            let now = Some((device.clone(), size));
            if !force && *seen.borrow() == now {
                return glib::ControlFlow::Continue;
            }
            seen.replace(now);
            disc.replace(None);
            for b in [&rip, &import_rip, &eject] {
                b.set_visible(false);
            }
            if size == 0 {
                show_no_disc(&row, &device);
                return glib::ControlFlow::Continue;
            }
            row.set_title(&tr("Reading the disc…"));
            row.set_subtitle("");
            spinner.set_visible(true);
            busy.set(true);
            let ctx = ctx.clone();
            let (row, spinner, eject, import_rip, rip) = (
                row.clone(),
                spinner.clone(),
                eject.clone(),
                import_rip.clone(),
                rip.clone(),
            );
            let (disc, busy) = (disc.clone(), busy.clone());
            glib::spawn_future_local(async move {
                let d = device.clone();
                let read = runtime().spawn_blocking(move || Disc::read_toc(&d)).await;
                let read = match read {
                    Ok(r) => r,
                    Err(e) => Err(kyumus_cd::Error::Drive(e.to_string())),
                };
                let mut d = match read {
                    Ok(d) => d,
                    // Some drives report a size with the tray empty.
                    Err(kyumus_cd::Error::NoDisc) => {
                        busy.set(false);
                        spinner.set_visible(false);
                        show_no_disc(&row, &device);
                        return;
                    }
                    Err(kyumus_cd::Error::NotAudio) => {
                        busy.set(false);
                        spinner.set_visible(false);
                        row.set_title(&tr("Not an audio CD"));
                        row.set_subtitle("");
                        eject.set_visible(true);
                        return;
                    }
                    Err(e) => {
                        busy.set(false);
                        spinner.set_visible(false);
                        row.set_title(&tr("Could not read the disc"));
                        row.set_subtitle(&glib::markup_escape_text(&sentence(&e.to_string())));
                        eject.set_visible(true);
                        return;
                    }
                };
                let tracks = d.toc.audio_tracks().count() as u32;
                let summary = format!("{} · {}", crate::format::count(tracks, "track"), length(&d));
                row.set_title(&tr("Audio CD"));
                row.set_subtitle(&glib::markup_escape_text(&format!(
                    "{summary} · {}",
                    tr("reading CD-Text and track codes…")
                )));
                eject.set_visible(true);
                rip.set_visible(true);
                rip.set_sensitive(false);
                let staged = crate::pages::import::destination(&ctx)
                    .await
                    .map(|root| staging(&root, &d))
                    .filter(|s| has_flac(s));
                import_rip.set_visible(staged.is_some());
                // Enough for Import Rip…; Rip waits for the codes below.
                disc.replace(Some(d.clone()));

                // ISRCs and CD-Text take a second or so per track.
                let dev = device.clone();
                let codes = runtime()
                    .spawn_blocking(move || d.read_codes(&dev).map(|()| d))
                    .await;
                busy.set(false);
                spinner.set_visible(false);
                match codes {
                    Ok(Ok(full)) => d = full,
                    // Ejected while reading the codes.
                    Ok(Err(kyumus_cd::Error::NoDisc)) => {
                        eject.set_visible(false);
                        rip.set_visible(false);
                        import_rip.set_visible(false);
                        disc.replace(None);
                        show_no_disc(&row, &device);
                        return;
                    }
                    Ok(Err(e)) => {
                        row.set_title(&tr("Could not read the disc"));
                        row.set_subtitle(&glib::markup_escape_text(&sentence(&e.to_string())));
                        return;
                    }
                    Err(_) => return,
                }
                if let Some(title) = &d.cdtext.title {
                    row.set_title(&glib::markup_escape_text(title));
                }
                row.set_subtitle(&glib::markup_escape_text(&summary));
                rip.set_sensitive(true);
                disc.replace(Some(d));
            });
            glib::ControlFlow::Continue
        }
    };
    let refresh = Rc::new(refresh);
    {
        let refresh = refresh.clone();
        glib::timeout_add_local(Duration::from_secs(2), move || refresh(false));
    }
    refresh(false);

    {
        let seen = seen.clone();
        let refresh = refresh.clone();
        eject.connect_clicked(move |_| {
            if let Some((device, _)) = seen.borrow().clone() {
                runtime().spawn_blocking(move || kyumus_cd::disc::eject(&device));
            }
            let refresh = refresh.clone();
            glib::timeout_add_local_once(Duration::from_millis(1500), move || {
                refresh(true);
            });
        });
    }
    {
        let ctx = ctx.clone();
        let disc = disc.clone();
        import_rip.connect_clicked(move |_| {
            let Some(d) = disc.borrow().clone() else {
                return;
            };
            let ctx = ctx.clone();
            glib::spawn_future_local(async move {
                if let Some(root) = crate::pages::import::destination(&ctx).await {
                    crate::pages::import::preview_rip(&ctx, staging(&root, &d));
                }
            });
        });
    }
    {
        let ctx = ctx.clone();
        let (seen, disc) = (seen.clone(), disc.clone());
        rip.connect_clicked(move |_| {
            let (Some((device, _)), Some(d)) = (seen.borrow().clone(), disc.borrow().clone())
            else {
                return;
            };
            dialog(&ctx, device, d);
        });
    }
    group
}

/// The details being edited, as entry rows.
struct Fields {
    title: adw::EntryRow,
    artist: adw::EntryRow,
    date: adw::EntryRow,
    original_date: adw::EntryRow,
    label: adw::EntryRow,
    catalog: adw::EntryRow,
    barcode: adw::EntryRow,
    country: adw::EntryRow,
    edition: adw::EntryRow,
    genre: adw::EntryRow,
    tracks: Vec<(u8, adw::EntryRow, adw::EntryRow)>,
}

impl Fields {
    fn show(&self, m: &AlbumMeta) {
        let opt = |o: &Option<String>| o.clone().unwrap_or_default();
        self.title.set_text(&m.title);
        self.artist.set_text(&m.artist);
        self.date.set_text(&opt(&m.date));
        self.original_date.set_text(&opt(&m.original_date));
        self.label.set_text(&m.labels.join("; "));
        self.catalog.set_text(&m.catalog_numbers.join("; "));
        self.barcode.set_text(&opt(&m.barcode));
        self.country.set_text(&opt(&m.country));
        self.edition.set_text(&opt(&m.edition));
        self.genre.set_text(&opt(&m.genre));
        for (n, title, artist) in &self.tracks {
            if let Some(t) = m.tracks.iter().find(|t| t.number == *n) {
                title.set_text(&t.title);
                artist.set_text(&t.artist);
            }
        }
    }

    /// Put the edited values back into `m`.
    fn apply(&self, m: &mut AlbumMeta) {
        let text = |e: &adw::EntryRow| e.text().trim().to_owned();
        let opt = |e: &adw::EntryRow| Some(text(e)).filter(|s| !s.is_empty());
        let list = |e: &adw::EntryRow| {
            text(e)
                .split(';')
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        };
        m.title = text(&self.title);
        m.artist = text(&self.artist);
        m.date = opt(&self.date);
        m.original_date = opt(&self.original_date);
        m.labels = list(&self.label);
        m.catalog_numbers = list(&self.catalog);
        m.barcode = opt(&self.barcode);
        m.country = opt(&self.country);
        m.edition = opt(&self.edition);
        m.genre = opt(&self.genre);
        for (n, title, artist) in &self.tracks {
            if let Some(t) = m.tracks.iter_mut().find(|t| t.number == *n) {
                t.title = text(title);
                t.artist = text(artist);
            }
        }
    }
}

fn entry(title: &str) -> adw::EntryRow {
    adw::EntryRow::builder().title(title).build()
}

/// A release as two lines: what sets it apart from the other versions
/// (date, country, label, catalogue number, barcode, format, edition), then
/// its artist and title, which are usually the same for every version.
fn describe(c: &Candidate) -> String {
    let details: Vec<String> = [
        c.date.clone(),
        c.country.clone(),
        Some(c.labels.join(" / ")).filter(|s| !s.is_empty()),
        Some(c.catalog_numbers.join(" / ")).filter(|s| !s.is_empty()),
        c.barcode.clone(),
        c.format.clone(),
        c.edition.clone(),
        (c.disc.1 > 1).then(|| {
            trf(
                "disc {n} of {total}",
                &[("n", &c.disc.0), ("total", &c.disc.1)],
            )
        }),
        (!c.exact).then(|| tr("similar track layout")),
    ]
    .into_iter()
    .flatten()
    .collect();
    let name = format!("{} — {}", c.artist, c.title);
    if details.is_empty() {
        name
    } else {
        format!("{}\n{name}", details.join(" · "))
    }
}

/// What Discogs can find a release by.
fn release_ids(m: &AlbumMeta) -> kyumus_import::discogs::ReleaseIds {
    kyumus_import::discogs::ReleaseIds {
        musicbrainz: m.musicbrainz.as_ref().map(|ids| ids.release.clone()),
        barcode: m.barcode.clone(),
        catalogue_number: m
            .catalog_numbers
            .first()
            .filter(|c| !c.eq_ignore_ascii_case("none"))
            .cloned(),
    }
}

/// The release list's items: [`describe`]'s two lines, wrapped rather than
/// cut off, so versions can be told apart.
fn release_factory() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let bx = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .margin_top(4)
            .margin_bottom(4)
            .build();
        for class in ["", "dim-label"] {
            let label = gtk::Label::builder()
                .xalign(0.0)
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .width_chars(40)
                .max_width_chars(60)
                .build();
            if !class.is_empty() {
                label.add_css_class(class);
            }
            bx.append(&label);
        }
        item.set_child(Some(&bx));
    });
    factory.connect_bind(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let Some(text) = item
            .item()
            .and_downcast::<gtk::StringObject>()
            .map(|s| s.string())
        else {
            return;
        };
        let Some(bx) = item.child() else { return };
        let first = bx.first_child().and_downcast::<gtk::Label>();
        let second = bx.last_child().and_downcast::<gtk::Label>();
        let (Some(first), Some(second)) = (first, second) else {
            return;
        };
        let (a, b) = text.split_once('\n').unwrap_or((text.as_str(), ""));
        first.set_label(a);
        second.set_label(b);
        second.set_visible(!b.is_empty());
    });
    factory
}

enum Msg {
    Status(String),
    Progress(Progress),
    Finished(Result<Outcome, String>),
}

fn verdict_text(v: Verdict) -> (String, &'static str) {
    match v {
        Verdict::Accurate { confidence, .. } => (
            trf(
                "Accurate (matches {n} other rips)",
                &[("n", &confidence.to_string())],
            ),
            "success",
        ),
        Verdict::Copied => (tr("Verified by reading twice"), "success"),
        Verdict::Unverified => (tr("Not verified"), "warning"),
    }
}

/// The strip at the foot of the sidebar that follows a rip while its
/// dialog is hidden, so the rest of the app (playback above all) stays usable.
struct Background {
    revealer: gtk::Revealer,
    label: gtk::Label,
    bar: gtk::ProgressBar,
}

thread_local! {
    static BACKGROUND: RefCell<Option<Background>> = const { RefCell::new(None) };
    /// The rip dialog while a rip runs or waits to be imported; hiding it
    /// keeps it here so it can be shown again.
    static ACTIVE: RefCell<Option<adw::Dialog>> = const { RefCell::new(None) };
}

/// The sidebar strip for a rip running in the background.
pub fn background_bar(ctx: &Ctx) -> gtk::Revealer {
    let label = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption"])
        .build();
    let show = gtk::Button::builder()
        .label(tr("Show"))
        .valign(gtk::Align::Center)
        .css_classes(["flat", "caption"])
        .build();
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    top.append(&label);
    top.append(&show);
    let bar = gtk::ProgressBar::new();
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(6)
        .margin_start(12)
        .margin_end(12)
        .margin_top(6)
        .margin_bottom(12)
        .build();
    content.append(&top);
    content.append(&bar);
    let revealer = gtk::Revealer::builder()
        .child(&content)
        .transition_type(gtk::RevealerTransitionType::SlideUp)
        .build();
    let window = ctx.window.clone();
    show.connect_clicked(move |_| {
        show_active(&window);
    });
    BACKGROUND.with_borrow_mut(|b| {
        *b = Some(Background {
            revealer: revealer.clone(),
            label,
            bar,
        });
    });
    revealer
}

fn with_background(f: impl FnOnce(&Background)) {
    BACKGROUND.with_borrow(|b| {
        if let Some(b) = b {
            f(b);
        }
    });
}

/// Show the rip dialog again; true if there was one.
fn show_active(window: &adw::ApplicationWindow) -> bool {
    let Some(dialog) = ACTIVE.with_borrow(|a| a.clone()) else {
        return false;
    };
    with_background(|b| b.revealer.set_reveal_child(false));
    if dialog.parent().is_none() {
        dialog.present(Some(window));
    }
    true
}

fn dialog(ctx: &Ctx, device: PathBuf, disc: Disc) {
    if show_active(&ctx.window) {
        return;
    }
    dialog_for(ctx, device, disc, None);
}

/// The rip dialog; `only` limits Rip to some tracks (a development option
/// for quick tests).
pub fn dialog_for(ctx: &Ctx, device: PathBuf, disc: Disc, only: Option<Vec<u8>>) {
    let disc = Rc::new(disc);
    let meta = Rc::new(RefCell::new(AlbumMeta::from_disc(&disc)));
    let record: Rc<RefCell<Option<Record>>> = Rc::default();
    let online = Rc::new(Cell::new(false));

    let cancel = gtk::Button::with_label(&tr("Cancel"));
    let start = gtk::Button::builder()
        .label(tr("Rip"))
        .css_classes(["suggested-action"])
        .build();
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    header.pack_start(&cancel);
    header.pack_end(&start);
    // While ripping: put the dialog away and keep using the app.
    let hide = gtk::Button::builder()
        .label(tr("Hide"))
        .tooltip_text(tr("Keep ripping in the background"))
        .visible(false)
        .build();
    header.pack_end(&hide);
    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .build();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&stack));
    let dialog = adw::Dialog::builder()
        .title(tr("Rip CD"))
        .content_width(640)
        .content_height(760)
        .child(&view)
        .build();

    // ---- Setup ----
    let page = adw::PreferencesPage::new();

    let lookup = adw::PreferencesGroup::builder()
        .title(tr("Look Up"))
        .build();
    let ask = adw::ActionRow::builder()
        .title(tr("Find this disc on MusicBrainz"))
        .subtitle(tr(
            "Fills in the label, catalogue number, credits and cover, and checks \
             the rip against AccurateRip. Only the disc's ID and track layout are sent.",
        ))
        .build();
    let look = gtk::Button::builder()
        .label(tr("Look Up"))
        .valign(gtk::Align::Center)
        .build();
    ask.add_suffix(&look);
    lookup.add(&ask);
    let releases = gtk::StringList::new(&[]);
    let release_row = adw::ComboRow::builder()
        .title(tr("Release"))
        .use_subtitle(true)
        .model(&releases)
        .list_factory(&release_factory())
        .visible(false)
        .build();
    lookup.add(&release_row);
    let lookup_status = adw::ActionRow::builder().visible(false).build();
    let lookup_spinner = adw::Spinner::new();
    lookup_status.add_suffix(&lookup_spinner);
    let add_link = gtk::LinkButton::builder()
        .label(tr("Add to MusicBrainz"))
        .uri(musicbrainz::submit_url(&disc))
        .valign(gtk::Align::Center)
        .visible(false)
        .build();
    lookup_status.add_suffix(&add_link);
    // After a failed lookup or fetch; repeats whichever failed.
    let retry = gtk::Button::builder()
        .label(tr("Try Again"))
        .valign(gtk::Align::Center)
        .visible(false)
        .build();
    lookup_status.add_suffix(&retry);
    let retry_release = Rc::new(Cell::new(false));
    lookup.add(&lookup_status);
    page.add(&lookup);

    // How sought-after the chosen release is: checked before ripping.
    let discogs = crate::discogs_ui::Card::new(ctx, "");
    discogs.set_ids(None, "");
    let collector = adw::PreferencesGroup::new();
    collector.add(discogs.widget());
    page.add(&collector);

    let album = adw::PreferencesGroup::builder().title(tr("Album")).build();
    let fields = Rc::new(Fields {
        title: entry(&tr("Title")),
        artist: entry(&tr("Artist")),
        date: entry(&tr("Release Date")),
        original_date: entry(&tr("First Released")),
        label: entry(&tr("Label")),
        catalog: entry(&tr("Catalogue Number")),
        barcode: entry(&tr("Barcode")),
        country: entry(&tr("Country")),
        edition: entry(&tr("Edition")),
        genre: entry(&tr("Genre")),
        tracks: disc
            .toc
            .audio_tracks()
            .map(|t| {
                (
                    t.number,
                    entry(&trf("Track {n}", &[("n", &t.number.to_string())])),
                    entry(&tr("Artist")),
                )
            })
            .collect(),
    });
    for e in [
        &fields.title,
        &fields.artist,
        &fields.date,
        &fields.original_date,
        &fields.label,
        &fields.catalog,
        &fields.barcode,
        &fields.country,
        &fields.edition,
        &fields.genre,
    ] {
        album.add(e);
    }
    page.add(&album);
    let tracks = adw::PreferencesGroup::builder().title(tr("Tracks")).build();
    for (n, title, artist) in &fields.tracks {
        let expander = adw::ExpanderRow::builder()
            .title(format!(
                "{n}  ·  {}",
                msf(disc.toc.track_sectors(*n).unwrap_or(0))
            ))
            .build();
        // Keep the row's subtitle in step with the title being typed.
        let e = expander.clone();
        title.connect_changed(move |t| e.set_subtitle(&glib::markup_escape_text(&t.text())));
        expander.add_row(title);
        expander.add_row(artist);
        tracks.add(&expander);
    }
    page.add(&tracks);

    let settings = adw::PreferencesGroup::builder()
        .title(tr("Ripping"))
        .build();
    let known = disc
        .drive
        .as_ref()
        .and_then(|d| Offsets::load(&offsets_file(ctx)).get(d).cloned());
    let offset_row = adw::SpinRow::builder()
        .title(tr("Read Offset"))
        .adjustment(&gtk::Adjustment::new(
            f64::from(known.as_ref().map_or(0, |k| k.offset)),
            -3000.0,
            3000.0,
            1.0,
            10.0,
            0.0,
        ))
        .build();
    let offset_auto = Rc::new(Cell::new(known.is_none()));
    offset_row.set_subtitle(&match (&known, &disc.drive) {
        (Some(k), Some(d)) if k.confirmed() => trf(
            "Samples, for the {drive}. Confirmed.",
            &[("drive", &drive_key(d))],
        ),
        (Some(_), Some(d)) => trf(
            "Samples, for the {drive}. Found from one disc so far.",
            &[("drive", &drive_key(d))],
        ),
        _ => tr("Not known yet: it will be measured if AccurateRip knows this disc"),
    });
    {
        let auto = offset_auto.clone();
        offset_row.connect_value_notify(move |_| auto.set(false));
    }
    let verify_row = adw::ActionRow::builder()
        .title(tr("Verification"))
        .subtitle(tr("Each track is read twice and compared"))
        .build();
    settings.add(&offset_row);
    settings.add(&verify_row);
    page.add(&settings);

    fields.show(&meta.borrow());
    stack.add_named(&page, Some("setup"));

    // ---- Progress ----
    let progress_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(18)
        .margin_top(24)
        .margin_bottom(24)
        .margin_start(18)
        .margin_end(18)
        .build();
    let status = gtk::Label::builder()
        .wrap(true)
        .xalign(0.0)
        .css_classes(["title-4"])
        .build();
    let bar = gtk::ProgressBar::new();
    let track_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let track_rows: Rc<Vec<(u8, adw::ActionRow, gtk::Label)>> = Rc::new(
        disc.toc
            .audio_tracks()
            .map(|t| {
                let row = adw::ActionRow::builder()
                    .title(t.number.to_string())
                    .build();
                let state = gtk::Label::builder().css_classes(["dim-label"]).build();
                row.add_suffix(&state);
                track_list.append(&row);
                (t.number, row, state)
            })
            .collect(),
    );
    let done_page = Summary::new();
    let done_buttons = gtk::Box::builder()
        .spacing(12)
        .halign(gtk::Align::Center)
        .build();
    let rerip = gtk::Button::builder()
        .label(tr("Rip Unverified Tracks Again"))
        .css_classes(["pill"])
        .visible(false)
        .build();
    let import = gtk::Button::builder()
        .label(tr("Import…"))
        .css_classes(["pill", "suggested-action"])
        .build();
    done_buttons.append(&rerip);
    done_buttons.append(&import);
    done_page.set_child(&done_buttons);
    done_page.set_visible(false);
    progress_box.append(&done_page.root);
    progress_box.append(&status);
    progress_box.append(&bar);
    progress_box.append(&track_list);
    let progress_scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&adw::Clamp::builder().child(&progress_box).build())
        .build();
    stack.add_named(&progress_scroller, Some("progress"));

    // ---- Look up ----
    let candidates: Rc<RefCell<Vec<Candidate>>> = Rc::default();
    let do_lookup = {
        let ctx = ctx.clone();
        let disc = disc.clone();
        let (record, online, candidates) = (record.clone(), online.clone(), candidates.clone());
        let (ask, release_row, releases, lookup_status, lookup_spinner, add_link, verify_row) = (
            ask.clone(),
            release_row.clone(),
            releases.clone(),
            lookup_status.clone(),
            lookup_spinner.clone(),
            add_link.clone(),
            verify_row.clone(),
        );
        let start = start.clone();
        let (retry, retry_release) = (retry.clone(), retry_release.clone());
        let discogs = discogs.clone();
        move || {
            online.set(true);
            retry.set_visible(false);
            discogs.set_ids(None, "");
            releases.splice(0, releases.n_items(), &[]);
            // Not until the details are in: they're what gets tagged.
            start.set_sensitive(false);
            {
                let mut s = ctx.import.borrow_mut();
                if !s.cd_online {
                    s.cd_online = true;
                    s.save(&ctx.data_dir);
                }
            }
            ask.set_visible(false);
            lookup_status.set_visible(true);
            lookup_status.set_title(&tr("Looking up the disc…"));
            lookup_spinner.set_visible(true);
            let d = (*disc).clone();
            let (record, candidates, start) = (record.clone(), candidates.clone(), start.clone());
            let (retry, retry_release) = (retry.clone(), retry_release.clone());
            let (release_row, releases, lookup_status, lookup_spinner, add_link, verify_row) = (
                release_row.clone(),
                releases.clone(),
                lookup_status.clone(),
                lookup_spinner.clone(),
                add_link.clone(),
                verify_row.clone(),
            );
            glib::spawn_future_local(async move {
                let found = runtime()
                    .spawn_blocking(move || {
                        let mb = musicbrainz::lookup(&d).map_err(|e| e.to_string());
                        let ar = accuraterip::fetch(&AccurateRipId::new(&d.toc))
                            .map_err(|e| e.to_string());
                        (mb, ar)
                    })
                    .await;
                lookup_spinner.set_visible(false);
                let Ok((mb, ar)) = found else {
                    start.set_sensitive(true);
                    return;
                };
                match ar {
                    Ok(Some(r)) => {
                        let rips = r.sets.len();
                        verify_row.set_subtitle(&trf(
                            "Against AccurateRip ({n} sets of results); tracks it doesn't match are read twice",
                            &[("n", &rips.to_string())],
                        ));
                        record.replace(Some(r));
                    }
                    Ok(None) => verify_row.set_subtitle(&tr(
                        "AccurateRip doesn't know this disc: each track is read twice and compared",
                    )),
                    Err(_) => {}
                }
                match mb {
                    Ok(list) if list.is_empty() => {
                        lookup_status.set_title(&tr("MusicBrainz doesn't know this disc"));
                        lookup_status.set_subtitle(&tr(
                            "Fill in the details below. Adding the disc to MusicBrainz helps the next person.",
                        ));
                        add_link.set_visible(true);
                        start.set_sensitive(true);
                    }
                    Ok(list) => {
                        lookup_status.set_visible(false);
                        for c in &list {
                            releases.append(&describe(c));
                        }
                        releases.append(&tr("None of these (use what's on the disc)"));
                        let best = list.iter().position(|c| c.exact).unwrap_or(0);
                        candidates.replace(list);
                        release_row.set_visible(true);
                        release_row.set_selected(best as u32);
                        // Selecting fetches the details (see below); the
                        // first selection may not change the index.
                        release_row.notify("selected");
                    }
                    Err(e) => {
                        lookup_status.set_title(&tr("Could not look the disc up"));
                        lookup_status.set_subtitle(&glib::markup_escape_text(&e));
                        retry_release.set(false);
                        retry.set_visible(true);
                        start.set_sensitive(true);
                    }
                }
            });
        }
    };
    let do_lookup = Rc::new(do_lookup);
    {
        let l = do_lookup.clone();
        look.connect_clicked(move |_| l());
    }
    {
        let disc = disc.clone();
        let (meta, fields, candidates) = (meta.clone(), fields.clone(), candidates.clone());
        let (lookup_status, lookup_spinner) = (lookup_status.clone(), lookup_spinner.clone());
        let generation = Rc::new(Cell::new(0u32));
        let start = start.clone();
        let (retry, retry_release) = (retry.clone(), retry_release.clone());
        let discogs = discogs.clone();
        release_row.connect_selected_notify(move |row| {
            discogs.set_ids(None, "");
            retry.set_visible(false);
            let i = row.selected() as usize;
            let id = candidates.borrow().get(i).map(|c| c.id.clone());
            let g = generation.get() + 1;
            generation.set(g);
            let Some(id) = id else {
                // "None of these".
                meta.replace(AlbumMeta::from_disc(&disc));
                fields.show(&meta.borrow());
                lookup_status.set_visible(false);
                start.set_sensitive(true);
                return;
            };
            lookup_status.set_visible(true);
            lookup_status.set_title(&tr("Fetching the release's details…"));
            lookup_status.set_subtitle("");
            lookup_spinner.set_visible(true);
            start.set_sensitive(false);
            let d = (*disc).clone();
            let (meta, fields, generation) = (meta.clone(), fields.clone(), generation.clone());
            let start = start.clone();
            let (retry, retry_release) = (retry.clone(), retry_release.clone());
            let (lookup_status, lookup_spinner) = (lookup_status.clone(), lookup_spinner.clone());
            let discogs = discogs.clone();
            glib::spawn_future_local(async move {
                let r = runtime()
                    .spawn_blocking(move || musicbrainz::release(&id, &d))
                    .await;
                if generation.get() != g {
                    return;
                }
                lookup_spinner.set_visible(false);
                start.set_sensitive(true);
                match r {
                    Ok(Ok(m)) => {
                        lookup_status.set_visible(false);
                        fields.show(&m);
                        discogs
                            .set_ids(Some(release_ids(&m)), &format!("{} {}", m.artist, m.title));
                        meta.replace(m);
                    }
                    Ok(Err(e)) => {
                        lookup_status.set_title(&tr("Could not fetch the release"));
                        lookup_status.set_subtitle(&glib::markup_escape_text(&e.to_string()));
                        retry_release.set(true);
                        retry.set_visible(true);
                    }
                    Err(_) => {}
                }
            });
        });
    }
    {
        let (l, release_row) = (do_lookup.clone(), release_row.clone());
        let retry_release = retry_release.clone();
        retry.connect_clicked(move |_| {
            if retry_release.get() {
                release_row.notify("selected");
            } else {
                l();
            }
        });
    }
    if ctx.import.borrow().cd_online {
        do_lookup();
    }

    // ---- Rip ----
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let ripping = Rc::new(Cell::new(false));
    let folder: Rc<RefCell<Option<PathBuf>>> = Rc::default();
    let outcome: Rc<RefCell<Option<Outcome>>> = Rc::default();
    let run = {
        let ctx = ctx.clone();
        let disc = disc.clone();
        let (meta, fields, record, online) =
            (meta.clone(), fields.clone(), record.clone(), online.clone());
        let (stack, status, bar, track_rows, done_page, rerip, start, cancel, dialog) = (
            stack.clone(),
            status.clone(),
            bar.clone(),
            track_rows.clone(),
            done_page.clone(),
            rerip.clone(),
            start.clone(),
            cancel.clone(),
            dialog.clone(),
        );
        let hide = hide.clone();
        let (cancel_flag, ripping, folder, outcome) = (
            cancel_flag.clone(),
            ripping.clone(),
            folder.clone(),
            outcome.clone(),
        );
        let (offset_row, offset_auto) = (offset_row.clone(), offset_auto.clone());
        move |only: Option<Vec<u8>>| {
            fields.apply(&mut meta.borrow_mut());
            let m = meta.borrow().clone();
            let d = (*disc).clone();
            let rec = record.borrow().clone();
            let online = online.get();
            let measure = offset_auto.get();
            let offset = offset_row.value() as i32;
            let device = device.clone();
            let offsets_path = offsets_file(&ctx);
            cancel_flag.store(false, Ordering::Relaxed);
            ripping.set(true);
            dialog.set_can_close(false);
            start.set_visible(false);
            hide.set_visible(true);
            ACTIVE.with_borrow_mut(|a| *a = Some(dialog.clone()));
            with_background(|b| {
                b.label.set_label(&tr("Ripping CD…"));
                b.bar.set_fraction(0.0);
            });
            cancel.set_label(&tr("Stop"));
            done_page.set_visible(false);
            stack.set_visible_child_name("progress");
            status.set_label(&tr("Starting…"));
            bar.set_fraction(0.0);
            for (n, row, state) in track_rows.iter() {
                if only.as_ref().is_none_or(|o| o.contains(n)) {
                    state.set_label(&tr("Waiting"));
                    state.set_css_classes(&["dim-label"]);
                }
                if let Some(t) = m.tracks.iter().find(|t| t.number == *n) {
                    row.set_title(&glib::markup_escape_text(&format!("{n}. {}", t.title)));
                }
            }
            let total = only.as_ref().map_or(track_rows.len(), |o| o.len()).max(1);
            let (tx, rx) = async_channel::unbounded::<Msg>();
            let flag = cancel_flag.clone();
            let ctx2 = ctx.clone();
            let folder_cell = folder.clone();
            glib::spawn_future_local(async move {
                let Some(root) = crate::pages::import::destination(&ctx2).await else {
                    let _ = tx
                        .send(Msg::Finished(Err(tr(
                            "Add a music folder first: Kyumus files rips into it.",
                        ))))
                        .await;
                    return;
                };
                let dir = staging(&root, &d);
                folder_cell.replace(Some(dir.clone()));
                runtime().spawn_blocking(move || {
                    let send = |m: Msg| {
                        let _ = tx.send_blocking(m);
                    };
                    let result = (|| -> Result<Outcome, String> {
                        let mut offset = offset;
                        if measure && let (Some(r), Some(drive)) = (&rec, &d.drive) {
                            send(Msg::Status(tr("Measuring the drive's read offset…")));
                            let found =
                                offsets::calibrate(&device, &d, r, None, &flag, &mut |_, _| {})
                                    .map_err(|e| e.to_string())?;
                            let mut known = Offsets::load(&offsets_path);
                            if let Some(o) = known.learn(drive, &ids::musicbrainz(&d.toc), &found) {
                                offset = o;
                                let _ = known.save(&offsets_path);
                            }
                        }
                        let (cover, scans) = match m.musicbrainz.as_ref().filter(|_| online) {
                            Some(mb) if only.is_none() => {
                                send(Msg::Status(tr("Fetching the cover and scans…")));
                                (
                                    artwork::release_front(&mb.release).ok().flatten(),
                                    artwork::release_scans(&mb.release).unwrap_or_default(),
                                )
                            }
                            _ => (None, Vec::new()),
                        };
                        if only.is_none() && dir.exists() {
                            // A fresh rip: clear an earlier unfinished one.
                            std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
                        }
                        let opts = RipOptions {
                            device: device.clone(),
                            offset,
                            retries: DEFAULT_RETRIES,
                            accuraterip: rec.clone(),
                            cover,
                            scans,
                            only: only.clone(),
                        };
                        let r = cdrip::rip(&d, &m, &opts, &dir, &flag, &|p| {
                            send(Msg::Progress(p));
                        })
                        .map_err(|e| e.to_string());
                        // Tracks AccurateRip matched confirm the offset.
                        if let (Ok(o), Some(drive)) = (&r, &d.drive)
                            && let Some(t) = o
                                .tracks
                                .iter()
                                .find(|t| matches!(t.verdict, Verdict::Accurate { .. }))
                            && let Verdict::Accurate { confidence, .. } = t.verdict
                        {
                            let mut known = Offsets::load(&offsets_path);
                            known.learn(drive, &ids::musicbrainz(&d.toc), &[(offset, confidence)]);
                            let _ = known.save(&offsets_path);
                        }
                        if r.is_err() && only.is_none() && flag.load(Ordering::Relaxed) {
                            let _ = std::fs::remove_dir_all(&dir);
                        }
                        r
                    })();
                    send(Msg::Finished(result));
                });
            });

            let (stack, status, bar, track_rows, done_page, rerip, cancel, dialog) = (
                stack.clone(),
                status.clone(),
                bar.clone(),
                track_rows.clone(),
                done_page.clone(),
                rerip.clone(),
                cancel.clone(),
                dialog.clone(),
            );
            let (hide, ctx) = (hide.clone(), ctx.clone());
            let (ripping, outcome, cancel_flag) =
                (ripping.clone(), outcome.clone(), cancel_flag.clone());
            let _ = &stack;
            glib::spawn_future_local(async move {
                let mut finished = 0usize;
                while let Ok(msg) = rx.recv().await {
                    match msg {
                        Msg::Status(s) => {
                            status.set_label(&s);
                            with_background(|b| b.label.set_label(&s));
                        }
                        Msg::Progress(Progress::Reading {
                            track,
                            pass,
                            fraction,
                        }) => {
                            status.set_label(&if pass == 1 {
                                trf("Reading track {n}", &[("n", &track.to_string())])
                            } else {
                                trf(
                                    "Reading track {n} again to check it",
                                    &[("n", &track.to_string())],
                                )
                            });
                            bar.set_fraction((finished as f64 + fraction) / total as f64);
                            with_background(|b| {
                                b.label.set_label(&trf(
                                    "Ripping track {n} of {total}",
                                    &[
                                        ("n", &(finished + 1).to_string()),
                                        ("total", &total.to_string()),
                                    ],
                                ));
                                b.bar.set_fraction(bar.fraction());
                            });
                            if let Some((_, _, state)) =
                                track_rows.iter().find(|(n, ..)| *n == track)
                            {
                                state.set_label(&format!("{:.0}%", fraction * 100.0));
                            }
                        }
                        Msg::Progress(Progress::Encoding { track }) => {
                            if let Some((_, _, state)) =
                                track_rows.iter().find(|(n, ..)| *n == track)
                            {
                                state.set_label(&tr("Saving"));
                            }
                        }
                        Msg::Progress(Progress::Done { track, verdict }) => {
                            finished += 1;
                            bar.set_fraction(finished as f64 / total as f64);
                            with_background(|b| b.bar.set_fraction(bar.fraction()));
                            if let Some((_, _, state)) =
                                track_rows.iter().find(|(n, ..)| *n == track)
                            {
                                let (text, class) = verdict_text(verdict);
                                state.set_label(&text);
                                state.set_css_classes(&[class]);
                            }
                        }
                        Msg::Finished(r) => {
                            ripping.set(false);
                            dialog.set_can_close(true);
                            cancel.set_label(&tr("Close"));
                            hide.set_visible(false);
                            // Hidden: say so in the sidebar and with a toast.
                            if dialog.parent().is_none() {
                                let text = match &r {
                                    Ok(_) => tr("CD ripped: ready to import"),
                                    Err(_) if cancel_flag.load(Ordering::Relaxed) => String::new(),
                                    Err(_) => tr("Ripping stopped"),
                                };
                                if !text.is_empty() {
                                    with_background(|b| {
                                        b.label.set_label(&text);
                                        b.bar.set_fraction(1.0);
                                    });
                                    let toast = adw::Toast::builder()
                                        .title(&text)
                                        .button_label(tr("Show"))
                                        .timeout(0)
                                        .build();
                                    let window = ctx.window.clone();
                                    toast.connect_button_clicked(move |_| {
                                        show_active(&window);
                                    });
                                    crate::ctx::add_toast(&ctx, toast);
                                }
                            }
                            match r {
                                Ok(o) => {
                                    let merged = merge(outcome.borrow_mut().take(), o);
                                    let bad: Vec<u8> = merged
                                        .tracks
                                        .iter()
                                        .filter(|t| t.verdict == Verdict::Unverified)
                                        .map(|t| t.number)
                                        .collect();
                                    status.set_label("");
                                    bar.set_visible(false);
                                    done_page.set_visible(true);
                                    if bad.is_empty() {
                                        done_page.set_icon_name(Some("object-select-symbolic"));
                                        done_page.set_title(&tr("Ripped"));
                                        done_page.set_description(Some(&tr(
                                            "Every track is a verified copy of the disc.",
                                        )));
                                    } else {
                                        done_page.set_icon_name(Some("dialog-warning-symbolic"));
                                        done_page.set_title(&tr("Ripped, with doubts"));
                                        done_page.set_description(Some(&crate::i18n::ntr(
                                            "One track couldn't be verified: the disc may be scratched or dirty. Clean it and rip that track again, or import it as it is.",
                                            "{n} tracks couldn't be verified: the disc may be scratched or dirty. Clean it and rip them again, or import them as they are.",
                                            bad.len() as u32,
                                        )));
                                    }
                                    rerip.set_visible(!bad.is_empty());
                                    outcome.replace(Some(merged));
                                }
                                Err(e) if cancel_flag.load(Ordering::Relaxed) => {
                                    let _ = e;
                                    dialog.close();
                                }
                                Err(e) => {
                                    status.set_label(&trf("Ripping stopped: {e}", &[("e", &e)]));
                                }
                            }
                            break;
                        }
                    }
                }
            });
        }
    };
    let run = Rc::new(run);
    {
        let run = run.clone();
        start.connect_clicked(move |_| run(only.clone()));
    }
    {
        let run = run.clone();
        let outcome = outcome.clone();
        rerip.connect_clicked(move |_| {
            let bad: Vec<u8> = outcome
                .borrow()
                .as_ref()
                .map(|o| {
                    o.tracks
                        .iter()
                        .filter(|t| t.verdict == Verdict::Unverified)
                        .map(|t| t.number)
                        .collect()
                })
                .unwrap_or_default();
            if !bad.is_empty() {
                run(Some(bad));
            }
        });
    }
    {
        let ctx = ctx.clone();
        let (dialog, folder) = (dialog.clone(), folder.clone());
        import.connect_clicked(move |_| {
            dialog.close();
            if let Some(f) = folder.borrow().clone() {
                crate::pages::import::preview_rip(&ctx, f);
            }
        });
    }
    {
        let (dialog, ripping, flag) = (dialog.clone(), ripping.clone(), cancel_flag.clone());
        let status = status.clone();
        cancel.connect_clicked(move |_| {
            if ripping.get() {
                flag.store(true, Ordering::Relaxed);
                status.set_label(&tr("Stopping…"));
            } else {
                dialog.close();
            }
        });
    }
    {
        let dialog2 = dialog.clone();
        hide.connect_clicked(move |_| dialog2.force_close());
        // Escape while ripping hides rather than doing nothing.
        let ripping2 = ripping.clone();
        dialog.connect_close_attempt(move |d| {
            if ripping2.get() {
                d.force_close();
            }
        });
        let ripping = ripping.clone();
        dialog.connect_closed(move |d| {
            let is_active = ACTIVE.with_borrow(|a| a.as_ref() == Some(d));
            if !is_active {
                return;
            }
            if ripping.get() {
                with_background(|b| b.revealer.set_reveal_child(true));
            } else {
                // Closed for good (imported, closed or stopped).
                ACTIVE.with_borrow_mut(|a| *a = None);
                with_background(|b| b.revealer.set_reveal_child(false));
            }
        });
    }
    dialog.present(Some(&ctx.window));
}

/// The result above the track list: icon, title, explanation and buttons.
/// (An `AdwStatusPage` scrolls on its own and collapses inside a box.)
#[derive(Clone)]
struct Summary {
    root: gtk::Box,
    icon: gtk::Image,
    title: gtk::Label,
    description: gtk::Label,
}

impl Summary {
    fn new() -> Self {
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_bottom(12)
            .build();
        let icon = gtk::Image::builder()
            .pixel_size(64)
            .css_classes(["dim-label"])
            .build();
        let title = gtk::Label::builder()
            .wrap(true)
            .justify(gtk::Justification::Center)
            .css_classes(["title-1"])
            .build();
        let description = gtk::Label::builder()
            .wrap(true)
            .justify(gtk::Justification::Center)
            .build();
        root.append(&icon);
        root.append(&title);
        root.append(&description);
        Self {
            root,
            icon,
            title,
            description,
        }
    }

    fn set_visible(&self, v: bool) {
        self.root.set_visible(v);
    }

    fn set_icon_name(&self, name: Option<&str>) {
        self.icon.set_icon_name(name);
    }

    fn set_title(&self, t: &str) {
        self.title.set_label(t);
    }

    fn set_description(&self, d: Option<&str>) {
        self.description.set_label(d.unwrap_or_default());
    }

    fn set_child(&self, w: &impl IsA<gtk::Widget>) {
        w.set_margin_top(6);
        self.root.append(w);
    }
}

/// After re-ripping some tracks, combine with the first rip's results.
fn merge(first: Option<Outcome>, again: Outcome) -> Outcome {
    let Some(mut first) = first else {
        return again;
    };
    for t in again.tracks {
        match first.tracks.iter_mut().find(|f| f.number == t.number) {
            Some(f) => *f = t,
            None => first.tracks.push(t),
        }
    }
    first
}
