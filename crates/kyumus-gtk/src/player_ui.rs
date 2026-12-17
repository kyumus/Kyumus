//! The player: a bar along the bottom of the window (cover, title,
//! transport, seek bar, signal path, volume), which opens a now-playing
//! sheet with full-bleed art, the full signal path and the queue.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use adw::{gdk, gio, glib};
use kyumus_library::QueueTrack;
use kyumus_player::{
    AudioFormat, Event, Output, PlayState, Repeat, ReplayGain, SampleFormat, SignalPath, Verdict,
};

use crate::covers::covers;
use crate::ctx::{self, Ctx};
use crate::format;
use crate::i18n::tr;
use crate::playback::Playback;
use crate::widgets::backdrop::Backdrop;
use crate::widgets::cover::CoverImage;
use crate::widgets::rowkeys::{self, RowKey, RowKeys};

const BAR_COVER: i32 = 48;
const SHEET_COVER: i32 = 340;
/// Fits a 360 px wide window with the compact sheet's padding.
const SHEET_COVER_COMPACT: i32 = 240;
const QUEUE_COVER: i32 = 40;

pub struct PlayerUi {
    pub bar: gtk::Widget,
    pub sheet: gtk::Widget,
    /// The sheet's two columns; vertical on narrow windows.
    pub columns: gtk::Box,
    /// Parts of the bar hidden on narrow windows.
    pub wide_only: Vec<gtk::Widget>,
    /// Parts shown only on narrow windows.
    pub narrow_only: Vec<gtk::Widget>,
    /// Chooses the sheet's pane ("queue", "lyrics", "spectrum").
    pub pane: adw::ToggleGroup,
    /// Switches the sheet to its compact layout (smaller cover, less
    /// padding), for narrow windows.
    pub set_compact: Rc<dyn Fn(bool)>,
}

/// Everything that shows "now playing", updated from playback events.
struct View {
    player: Playback,
    bar_progress: gtk::ProgressBar,
    bar_cover: CoverImage,
    bar_title: gtk::Label,
    bar_artist: gtk::Label,
    sheet_cover: CoverImage,
    sheet_title: gtk::Label,
    sheet_artist: gtk::Label,
    sheet_album: gtk::Button,
    backdrop: Backdrop,
    play_buttons: Vec<gtk::Button>,
    shuffle_buttons: Vec<gtk::ToggleButton>,
    repeat_buttons: Vec<gtk::Button>,
    seek_bars: Vec<SeekBar>,
    badges: Vec<gtk::Label>,
    path_detail: gtk::Label,
    volume: gtk::MenuButton,
    volume_scale: gtk::Scale,
    queue_store: gio::ListStore,
    queue_current: Rc<Cell<Option<usize>>>,
    queue_heading: gtk::Label,
    lyrics: Rc<crate::lyrics_ui::LyricsView>,
    spectrum: crate::spectrum_ui::SpectrumView,
    shown_album: Cell<Option<i64>>,
    accent: RefCell<Option<String>>,
    /// Carries the playing cover's accent: the whole window, so the player
    /// bar, the sheet and pages without their own cover share it. Album
    /// pages set their own on top.
    accent_root: gtk::Widget,
}

pub fn build(ctx: &Ctx, sheet_host: &adw::BottomSheet) -> PlayerUi {
    let player = ctx.player.clone();

    // ---- bar ----
    let bar_cover = CoverImage::new(BAR_COVER);
    bar_cover.set_valign(gtk::Align::Center);
    bar_cover.set_crossfade(true);
    let bar_title = label(&["heading"]);
    let bar_artist = label(&["dim-label", "caption"]);
    let names = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .valign(gtk::Align::Center)
        .build();
    names.append(&bar_title);
    names.append(&bar_artist);
    let now = gtk::Box::builder()
        .spacing(12)
        .hexpand(true)
        .width_request(160)
        .build();
    now.append(&bar_cover);
    now.append(&names);
    now.append(&crate::favourites_ui::button(ctx));

    let (bar_transport, bar_play) = transport(&player, false);
    let bar_seek = SeekBar::new(&player, false);
    // Grows with the window; small enough that the wide bar fits just above
    // the narrow breakpoint (640sp).
    bar_seek.root.set_width_request(200);
    bar_seek.root.set_hexpand(true);
    let centre = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .valign(gtk::Align::Center)
        .hexpand(true)
        .css_classes(["player-centre"])
        .build();
    centre.append(&bar_transport);
    centre.append(&bar_seek.root);
    let seek_root = bar_seek.root.clone();

    let bar_badge = gtk::Label::builder()
        .css_classes(["signal-badge"])
        .valign(gtk::Align::Center)
        .visible(false)
        .build();
    let bar_shuffle = shuffle_button(&player);
    let bar_repeat = repeat_button(&player);
    let volume_scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.02);
    volume_scale.update_property(&[gtk::accessible::Property::Label("Volume")]);
    volume_scale.set_width_request(160);
    volume_scale.set_value(player.engine().volume());
    {
        let player = player.clone();
        volume_scale.connect_value_changed(move |s| player.set_volume(s.value()));
    }
    let volume = gtk::MenuButton::builder()
        .icon_name("audio-volume-high-symbolic")
        .popover(&gtk::Popover::builder().child(&volume_scale).build())
        .valign(gtk::Align::Center)
        .css_classes(["flat", "circular"])
        .build();

    let eq_button = equalizer_button(ctx, &player);

    let tail = gtk::Box::builder()
        .spacing(4)
        .halign(gtk::Align::End)
        .hexpand(true)
        .width_request(160)
        .build();
    tail.append(&bar_badge);
    tail.append(&bar_shuffle);
    tail.append(&bar_repeat);
    tail.append(&volume);
    tail.append(&eq_button);

    let bar = gtk::Box::builder()
        .spacing(18)
        .css_classes(["player-bar"])
        .build();
    bar.append(&now);
    bar.append(&centre);
    bar.append(&tail);
    // Narrow windows drop the seek bar: a thin line along the top still
    // shows how far in the track is.
    let bar_progress = gtk::ProgressBar::builder()
        .css_classes(["bar-progress"])
        .visible(false)
        .build();
    bar_progress.update_property(&[gtk::accessible::Property::Label(&tr("Playback position"))]);
    let bar_outer = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .build();
    bar_outer.append(&bar_progress);
    bar_outer.append(&bar);

    // ---- sheet ----
    let sheet_cover = CoverImage::new(SHEET_COVER);
    sheet_cover.add_css_class("hero-cover");
    sheet_cover.set_crossfade(true);
    sheet_cover.set_halign(gtk::Align::Center);
    let sheet_title = gtk::Label::builder()
        .wrap(true)
        .justify(gtk::Justification::Center)
        .css_classes(["title-2"])
        .build();
    let sheet_artist = gtk::Label::builder()
        .wrap(true)
        .justify(gtk::Justification::Center)
        .css_classes(["title-4", "dim-label"])
        .build();
    let sheet_album = gtk::Button::builder()
        .halign(gtk::Align::Center)
        .css_classes(["flat", "album-link"])
        .build();
    {
        let ctx = ctx.clone();
        let host = sheet_host.clone();
        sheet_album.connect_clicked(move |_| {
            if let Some((_, t)) = ctx.player.current() {
                host.set_open(false);
                ctx::open_album(&ctx, t.album_id);
            }
        });
    }
    let (sheet_transport, sheet_play) = transport(&player, true);
    let sheet_seek = SeekBar::new(&player, true);
    let sheet_badge = gtk::Label::builder()
        .css_classes(["signal-badge"])
        .halign(gtk::Align::Center)
        .visible(false)
        .build();
    let path_detail = gtk::Label::builder()
        .css_classes(["caption", "dim-label", "signal-detail", "numeric"])
        .justify(gtk::Justification::Center)
        .wrap(true)
        .build();
    let sheet_shuffle = shuffle_button(&player);
    let sheet_repeat = repeat_button(&player);
    let modes = gtk::Box::builder()
        .spacing(6)
        .halign(gtk::Align::Center)
        .build();
    modes.append(&crate::favourites_ui::button(ctx));
    modes.append(&sheet_shuffle);
    modes.append(&sheet_repeat);
    // The bar is hidden while the sheet is open, so the sheet has its own.
    modes.append(&equalizer_button(ctx, &player));

    let left = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(10)
        .valign(gtk::Align::Center)
        .width_request(SHEET_COVER)
        .css_classes(["now-playing"])
        .build();
    left.append(&sheet_cover);
    left.append(&sheet_title);
    left.append(&sheet_artist);
    left.append(&sheet_album);
    left.append(&sheet_seek.root);
    left.append(&sheet_transport);
    left.append(&modes);
    left.append(&sheet_badge);
    left.append(&path_detail);

    let queue_store = gio::ListStore::new::<glib::BoxedAnyObject>();
    let queue_current: Rc<Cell<Option<usize>>> = Rc::default();
    let queue_view = queue_list(&player, &queue_store, &queue_current);
    let queue_heading = gtk::Label::builder()
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["dim-label", "caption"])
        .build();
    let lyrics = crate::lyrics_ui::LyricsView::new(&player);
    let pane = adw::ToggleGroup::builder().css_classes(["round"]).build();
    pane.add(
        adw::Toggle::builder()
            .name("queue")
            .label(tr("Queue"))
            .build(),
    );
    pane.add(
        adw::Toggle::builder()
            .name("lyrics")
            .label(tr("Lyrics"))
            .build(),
    );
    pane.add(
        adw::Toggle::builder()
            .name("spectrum")
            .label(tr("Spectrum"))
            .build(),
    );
    pane.set_active_name(Some("queue"));
    let spectrum = crate::spectrum_ui::SpectrumView::new(&player);
    let clear = gtk::Button::builder()
        .label(tr("Clear"))
        .css_classes(["flat"])
        .build();
    {
        let player = player.clone();
        let toasts = ctx.toasts.clone();
        clear.connect_clicked(move |_| clear_queue(&player, &toasts));
    }
    // Words, like Clear beside it: the save icon read as "download".
    let save = gtk::Button::builder()
        .label(tr("Save…"))
        .tooltip_text(tr("Save Queue as Playlist"))
        .css_classes(["flat"])
        .build();
    {
        let ctx = ctx.clone();
        save.connect_clicked(move |_| {
            let ids: Vec<i64> = ctx.player.queue().0.iter().map(|t| t.id).collect();
            if ids.is_empty() {
                return;
            }
            crate::pages::playlists::add_to_playlist(&ctx, ids);
        });
    }
    let queue_header = gtk::Box::builder()
        .spacing(6)
        .css_classes(["queue-header"])
        .build();
    queue_header.append(&pane);
    queue_header.append(&queue_heading);
    queue_header.append(&save);
    queue_header.append(&clear);
    // Natural height = the whole queue, so the sheet opens as tall as the
    // window allows; the list scrolls inside whatever it gets.
    let queue_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&queue_view)
        .propagate_natural_height(true)
        .min_content_height(240)
        .vexpand(true)
        .build();
    let right = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(8)
        .hexpand(true)
        .css_classes(["queue-column"])
        .build();
    let panes = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .vexpand(true)
        .build();
    panes.add_named(&queue_scroll, Some("queue"));
    panes.add_named(&lyrics.root, Some("lyrics"));
    panes.add_named(&spectrum.root, Some("spectrum"));
    {
        let (panes, heading, save, clear) = (
            panes.clone(),
            queue_heading.clone(),
            save.clone(),
            clear.clone(),
        );
        pane.connect_active_name_notify(move |g| {
            let name = g.active_name().unwrap_or_else(|| "queue".into());
            panes.set_visible_child_name(&name);
            let queue = name == "queue";
            heading.set_visible(queue);
            save.set_visible(queue);
            clear.set_visible(queue);
        });
    }
    right.append(&queue_header);
    right.append(&panes);

    let columns = gtk::Box::builder()
        .spacing(36)
        .homogeneous(false)
        .css_classes(["sheet-columns"])
        .build();
    columns.append(&left);
    columns.append(&right);

    let backdrop = Backdrop::default();
    let overlay = gtk::Overlay::builder().child(&backdrop).build();
    overlay.add_overlay(&columns);
    overlay.set_measure_overlay(&columns, true);
    // Scrolls when the window is too short for it: the sheet is measured
    // even while closed, so without scrolling its height would become the
    // window's minimum height.
    let sheet = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .child(&overlay)
        .css_classes(["player-sheet"])
        .build();

    let view = Rc::new(View {
        player: player.clone(),
        bar_cover,
        bar_title,
        bar_artist,
        sheet_cover,
        sheet_title,
        sheet_artist,
        sheet_album,
        backdrop,
        play_buttons: vec![bar_play, sheet_play],
        shuffle_buttons: vec![bar_shuffle, sheet_shuffle],
        repeat_buttons: vec![bar_repeat, sheet_repeat],
        seek_bars: vec![bar_seek, sheet_seek],
        bar_progress: bar_progress.clone(),
        badges: vec![bar_badge, sheet_badge],
        path_detail,
        volume,
        volume_scale,
        queue_store,
        queue_current,
        queue_heading: queue_heading.clone(),
        lyrics,
        spectrum,
        shown_album: Cell::new(None),
        accent: RefCell::default(),
        accent_root: ctx.window.clone().upcast(),
    });

    {
        let view = view.clone();
        let host = sheet_host.clone();
        player.connect(move |e| {
            match e {
                Event::State(s) => view.show_state(*s),
                Event::Track(_) => {
                    view.show_track();
                    view.show_queue_current();
                }
                Event::Queue => view.show_queue(),
                Event::SignalPath(p) => view.show_signal_path(Some(p)),
                Event::Ended => view.show_state(PlayState::Stopped),
                Event::Error(m) => {
                    crate::diag::warn(&format!("playback: {m}"));
                    if let Some(root) = host.root().and_downcast::<adw::ApplicationWindow>() {
                        show_toast(&root, m);
                    }
                }
            }
            let has = view.queue_store.n_items() > 0;
            host.set_reveal_bottom_bar(has);
            host.set_can_open(has);
            true
        });
    }
    // Position: tick the seek bars while playing.
    {
        let weak = Rc::downgrade(&view);
        glib::timeout_add_local(Duration::from_millis(250), move || {
            let Some(view) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if view.player.engine().state() == PlayState::Playing {
                view.tick();
            }
            glib::ControlFlow::Continue
        });
    }
    view.show_queue();
    view.show_track();
    view.show_state(player.engine().state());
    view.show_volume();
    sheet_host.set_reveal_bottom_bar(view.queue_store.n_items() > 0);
    sheet_host.set_can_open(view.queue_store.n_items() > 0);

    let set_compact: Rc<dyn Fn(bool)> = {
        let (cover, left, seek, columns) = (
            view.sheet_cover.clone(),
            left.clone(),
            view.seek_bars[1].root.clone(),
            columns.clone(),
        );
        Rc::new(move |compact| {
            let size = if compact {
                SHEET_COVER_COMPACT
            } else {
                SHEET_COVER
            };
            cover.set_size(size);
            left.set_width_request(size);
            seek.set_width_request(size);
            if compact {
                columns.add_css_class("compact");
            } else {
                columns.remove_css_class("compact");
            }
        })
    };

    PlayerUi {
        set_compact,
        bar: bar_outer.upcast(),
        sheet: sheet.upcast(),
        columns,
        wide_only: vec![tail.upcast(), seek_root.upcast(), queue_heading.upcast()],
        narrow_only: vec![bar_progress.upcast()],
        pane,
    }
}

/// Clear the queue, with a toast to undo it: the same tracks, place and
/// position, playing again if they were.
fn clear_queue(player: &Playback, toasts: &adw::ToastOverlay) {
    let e = player.engine();
    let (tracks, current) = e.queue();
    if tracks.is_empty() {
        return;
    }
    let position = e.position().unwrap_or_default();
    let was_playing = e.state() == PlayState::Playing;
    e.clear();
    let toast = adw::Toast::builder()
        .title(tr("Queue cleared"))
        .button_label(tr("Undo"))
        .build();
    let player = player.clone();
    toast.connect_button_clicked(move |_| {
        let e = player.engine();
        e.restore(tracks.clone(), current.unwrap_or(0), position);
        if was_playing {
            e.play();
        }
    });
    toasts.add_toast(toast);
}

fn show_toast(window: &adw::ApplicationWindow, text: &str) {
    if let Some(t) = window.content().and_downcast::<adw::ToastOverlay>() {
        t.add_toast(adw::Toast::new(text));
    }
}

fn label(classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(classes.to_vec())
        .build()
}

fn icon_button(icon: &str, tooltip: &str, classes: &[&str]) -> gtk::Button {
    let mut c = vec!["flat", "circular"];
    c.extend_from_slice(classes);
    gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tooltip)
        .valign(gtk::Align::Center)
        .css_classes(c)
        .build()
}

/// Previous / play-pause / next. Returns the row and the play button.
fn transport(player: &Playback, large: bool) -> (gtk::Box, gtk::Button) {
    let class = if large { "large" } else { "small" };
    let prev = icon_button("media-skip-backward-symbolic", "Previous", &[class]);
    let play = icon_button(
        "media-playback-start-symbolic",
        "Play",
        &["play-button", class],
    );
    play.remove_css_class("flat");
    play.add_css_class("suggested-action");
    let next = icon_button("media-skip-forward-symbolic", "Next", &[class]);
    let p = player.clone();
    prev.connect_clicked(move |_| p.engine().previous());
    let p = player.clone();
    play.connect_clicked(move |_| p.engine().toggle());
    let p = player.clone();
    next.connect_clicked(move |_| p.engine().next());
    let row = gtk::Box::builder()
        .spacing(if large { 18 } else { 8 })
        .halign(gtk::Align::Center)
        .css_classes(["transport"])
        .build();
    row.append(&prev);
    row.append(&play);
    row.append(&next);
    (row, play)
}

fn shuffle_button(player: &Playback) -> gtk::ToggleButton {
    let b = gtk::ToggleButton::builder()
        .icon_name("media-playlist-shuffle-symbolic")
        .tooltip_text(tr("Shuffle"))
        .valign(gtk::Align::Center)
        .css_classes(["flat", "circular"])
        .active(player.engine().shuffle())
        .build();
    let p = player.clone();
    b.connect_toggled(move |b| {
        if p.engine().shuffle() != b.is_active() {
            p.engine().set_shuffle(b.is_active());
        }
    });
    b
}

fn repeat_button(player: &Playback) -> gtk::Button {
    let b = icon_button("media-playlist-repeat-symbolic", "Repeat", &[]);
    let p = player.clone();
    b.connect_clicked(move |_| {
        p.cycle_repeat();
    });
    b
}

/// A seek slider with elapsed and total time.
struct SeekBar {
    root: gtk::Box,
    scale: gtk::Scale,
    elapsed: gtk::Label,
    total: gtk::Label,
    /// Ignore position updates until then: the user is dragging.
    hold: Rc<Cell<Option<Instant>>>,
}

impl SeekBar {
    fn new(player: &Playback, large: bool) -> Self {
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 1.0);
        scale.set_hexpand(true);
        scale.update_property(&[gtk::accessible::Property::Label("Position")]);
        scale.add_css_class("seek");
        let time = |xalign| {
            gtk::Label::builder()
                .xalign(xalign)
                .width_chars(5)
                .css_classes(["caption", "numeric", "dim-label"])
                .build()
        };
        let elapsed = time(1.0);
        let total = time(0.0);
        let root = gtk::Box::builder().spacing(6).build();
        if large {
            root.set_width_request(SHEET_COVER);
        }
        root.append(&elapsed);
        root.append(&scale);
        root.append(&total);

        let hold: Rc<Cell<Option<Instant>>> = Rc::default();
        let target: Rc<Cell<Option<f64>>> = Rc::default();
        {
            let player = player.clone();
            let hold = hold.clone();
            let elapsed = elapsed.clone();
            scale.connect_change_value(move |_, _, v| {
                hold.set(Some(Instant::now() + Duration::from_millis(400)));
                elapsed.set_label(&format::track_time((v.max(0.0) * 1000.0) as u64));
                // Seek once the slider settles, not on every pixel.
                if target.replace(Some(v)).is_none() {
                    let player = player.clone();
                    let target = target.clone();
                    glib::timeout_add_local_once(Duration::from_millis(80), move || {
                        if let Some(v) = target.take() {
                            player.engine().seek(Duration::from_secs_f64(v.max(0.0)));
                        }
                    });
                }
                glib::Propagation::Proceed
            });
        }
        Self {
            root,
            scale,
            elapsed,
            total,
            hold,
        }
    }

    fn show(&self, position: Option<Duration>, duration: Option<Duration>) {
        if self.hold.get().is_some_and(|t| Instant::now() < t) {
            return;
        }
        let d = duration.map_or(0.0, |d| d.as_secs_f64());
        let p = position.map_or(0.0, |p| p.as_secs_f64()).min(d.max(0.0));
        let adj = self.scale.adjustment();
        if (adj.upper() - d.max(1.0)).abs() > 0.01 {
            adj.set_upper(d.max(1.0));
        }
        self.scale.set_value(p);
        self.scale.set_sensitive(d > 0.0);
        self.elapsed
            .set_label(&format::track_time((p * 1000.0) as u64));
        self.total.set_label(&if d > 0.0 {
            format::track_time((d * 1000.0) as u64)
        } else {
            String::new()
        });
    }
}

impl View {
    fn show_state(&self, s: PlayState) {
        let (icon, tip) = if s == PlayState::Playing {
            ("media-playback-pause-symbolic", "Pause")
        } else {
            ("media-playback-start-symbolic", "Play")
        };
        for b in &self.play_buttons {
            b.set_icon_name(icon);
            b.set_tooltip_text(Some(tip));
            b.set_sensitive(self.player.current().is_some());
        }
        if s == PlayState::Stopped {
            self.show_signal_path(None);
        }
        self.tick();
    }

    fn tick(&self) {
        let e = self.player.engine();
        let duration = e.duration().or_else(|| {
            self.player
                .current()
                .map(|(_, t)| Duration::from_millis(t.duration_ms))
        });
        for s in &self.seek_bars {
            s.show(e.position(), duration);
        }
        let fraction = match (e.position(), duration) {
            (Some(p), Some(d)) if !d.is_zero() => p.as_secs_f64() / d.as_secs_f64(),
            _ => 0.0,
        };
        self.bar_progress.set_fraction(fraction.clamp(0.0, 1.0));
    }

    fn show_track(&self) {
        let current = self.player.current();
        self.lyrics
            .show_track(current.as_ref().map(|(_, t)| t.clone()));
        let t = current.as_ref().map(|(_, t)| t);
        let title = t.map_or("", |t| t.title.as_str());
        let artist = t.map_or("", |t| t.artist.as_str());
        self.bar_title.set_label(title);
        self.bar_title.set_tooltip_text(Some(title));
        self.bar_artist.set_label(artist);
        self.sheet_title.set_label(title);
        self.sheet_artist.set_label(artist);
        self.sheet_album
            .set_label(t.map_or("", |t| t.album.as_str()));
        self.sheet_album
            .set_tooltip_text(t.map(|t| format!("Go to {}", t.album)).as_deref());
        self.sheet_album.set_visible(t.is_some());

        // Art only changes with the album.
        let album = t.map(|t| t.album_id);
        if self.shown_album.replace(album) != album || album.is_none() {
            let art = t.and_then(|t| t.art.clone());
            self.bar_cover.set_art(art.as_ref());
            self.sheet_cover.set_art(art.as_ref());
            self.show_accent(art.as_ref());
            // Keep the old backdrop until the new one is ready, then
            // crossfade.
            if art.is_none() {
                self.backdrop.set_texture(None);
            }
            if let Some(art) = art {
                let backdrop = self.backdrop.downgrade();
                glib::spawn_future_local(async move {
                    let texture = covers().load(art.hash, 256).await;
                    if let Some(b) = backdrop.upgrade() {
                        b.set_texture(texture);
                    }
                });
            }
        }
        self.backdrop
            .set_strength(if adw::StyleManager::default().is_dark() {
                0.62
            } else {
                0.45
            });
        for b in &self.play_buttons {
            b.set_sensitive(t.is_some());
        }
        self.show_modes();
        self.show_volume();
        // Until the new track's path is measured.
        self.show_signal_path(None);
        self.tick();
    }

    fn show_accent(&self, art: Option<&kyumus_library::ArtRef>) {
        self.spectrum.set_tint(art.and_then(|a| a.palette.accent()));
        let class = art.and_then(|a| crate::accent::class_for(&a.palette));
        let old = self.accent.replace(class.clone());
        if let Some(old) = old {
            self.accent_root.remove_css_class(&old);
        }
        if let Some(c) = class {
            self.accent_root.add_css_class(&c);
        }
    }

    fn show_modes(&self) {
        let e = self.player.engine();
        for b in &self.shuffle_buttons {
            if b.is_active() != e.shuffle() {
                b.set_active(e.shuffle());
            }
        }
        let (icon, tip, on) = match e.repeat() {
            Repeat::Off => ("media-playlist-repeat-symbolic", "Repeat: Off", false),
            Repeat::All => ("media-playlist-repeat-symbolic", "Repeat: All", true),
            Repeat::One => ("media-playlist-repeat-song-symbolic", "Repeat: One", true),
        };
        for b in &self.repeat_buttons {
            b.set_icon_name(icon);
            b.set_tooltip_text(Some(tip));
            if on {
                b.add_css_class("mode-on");
            } else {
                b.remove_css_class("mode-on");
            }
        }
    }

    fn show_volume(&self) {
        let e = self.player.engine();
        let fixed = e.output().is_bit_perfect();
        self.volume.set_sensitive(!fixed);
        self.volume.set_tooltip_text(Some(if fixed {
            "Volume is fixed in bit-perfect mode: use your DAC or amplifier"
        } else {
            "Volume"
        }));
        let v = e.volume();
        if (self.volume_scale.value() - v).abs() > 0.001 {
            self.volume_scale.set_value(v);
        }
        self.volume.set_icon_name(if fixed || v > 0.66 {
            "audio-volume-high-symbolic"
        } else if v > 0.33 {
            "audio-volume-medium-symbolic"
        } else if v > 0.0 {
            "audio-volume-low-symbolic"
        } else {
            "audio-volume-muted-symbolic"
        });
    }

    fn show_signal_path(&self, path: Option<&SignalPath>) {
        let e = self.player.engine();
        let Some(path) = path else {
            for b in &self.badges {
                b.set_visible(false);
            }
            self.path_detail.set_label("");
            return;
        };
        let s = describe(path, &e.output(), e.replaygain(), e.volume());
        for b in &self.badges {
            b.set_label(&s.badge);
            b.set_tooltip_text(Some(&s.detail));
            b.set_visible(true);
            for c in ["ok", "converted", "neutral"] {
                b.remove_css_class(c);
            }
            b.add_css_class(s.class);
        }
        self.path_detail.set_label(&s.detail);
    }

    fn show_queue(&self) {
        let (tracks, cur) = self.player.queue();
        self.queue_current.set(cur);
        let n = tracks.len();
        let objs: Vec<glib::BoxedAnyObject> =
            tracks.into_iter().map(glib::BoxedAnyObject::new).collect();
        self.queue_store
            .splice(0, self.queue_store.n_items(), &objs);
        self.queue_heading.set_label(&if n == 0 {
            String::new()
        } else {
            format::count(n as u32, "track")
        });
        self.show_modes();
    }

    fn show_queue_current(&self) {
        let cur = self.player.engine().current().map(|(i, _)| i);
        let old = self.queue_current.replace(cur);
        let n = self.queue_store.n_items();
        for i in [old, cur].into_iter().flatten() {
            if (i as u32) < n {
                self.queue_store.items_changed(i as u32, 1, 1);
            }
        }
    }
}

/// The signal path in words.
struct PathText {
    badge: String,
    detail: String,
    class: &'static str,
}

fn short_format(f: &AudioFormat) -> String {
    let k = format::khz(f.rate);
    match &f.sample {
        SampleFormat::Int { bits, .. } => format!("{bits}/{k}"),
        SampleFormat::Float { bits } => format!("{bits}f/{k}"),
        SampleFormat::Dsd => format!("DSD/{k}"),
        SampleFormat::Unknown(s) => format!("{s}/{k}"),
    }
}

fn describe(p: &SignalPath, output: &Output, rg: ReplayGain, volume: f64) -> PathText {
    let src = p.source.as_ref().map(short_format).unwrap_or_default();
    let mut lines = Vec::new();
    if let Some(s) = &p.source {
        lines.push(crate::i18n::trf("Source  {s}", &[("s", &s)]));
    }
    match &p.hardware {
        Some((dev, f)) => lines.push(crate::i18n::trf(
            "Device  {f}  ({dev})",
            &[("f", &f), ("dev", &dev)],
        )),
        None => lines.push(tr("Device  not reported")),
    }
    let mut changes: Vec<String> = match &p.verdict {
        Some(Verdict::Converted(c)) => c.iter().map(ToString::to_string).collect(),
        _ => Vec::new(),
    };
    if !output.is_bit_perfect() {
        if rg != ReplayGain::Off {
            changes.push(tr("ReplayGain applied"));
        }
        if volume < 0.999 {
            changes.push(tr("software volume"));
        }
    }
    // The analog character and the equalizer lead the badge, so it is clear
    // whether either is on: "Tape + EQ".
    let chosen: Vec<String> = match &p.verdict {
        Some(Verdict::Converted(c)) => c
            .iter()
            .filter_map(|x| match x {
                kyumus_player::Conversion::Analog { character } => Some(crate::i18n::tr(character)),
                kyumus_player::Conversion::Equalized { .. } => Some(crate::i18n::tr("EQ")),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let (badge, class, verdict) = if !changes.is_empty() {
        let first = if chosen.is_empty() {
            // By character: a translation may start with a letter that
            // takes more than one byte.
            let mut c = changes[0].chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect())
                .unwrap_or_default()
        } else {
            chosen.join(" + ")
        };
        (
            format!("{src} · {first}"),
            "converted",
            crate::i18n::trf("Converted: {0}", &[("0", &changes.join(", "))]),
        )
    } else if p.verdict.is_none() {
        (
            src.clone(),
            "neutral",
            tr("Could not read the device's format"),
        )
    } else {
        match output {
            Output::Alsa { .. } => (
                crate::i18n::trf("{src} · Bit-perfect", &[("src", &src)]),
                "ok",
                tr("Bit-perfect: exclusive access, every sample unchanged"),
            ),
            Output::PipeWire => (
                crate::i18n::trf("{src} · Rate-matched", &[("src", &src)]),
                "ok",
                tr("Rate-matched through PipeWire: no resampling or volume, but not exclusive"),
            ),
            _ => (
                crate::i18n::trf("{src} · Unaltered", &[("src", &src)]),
                "neutral",
                tr("Unaltered right now; standard mode may convert when needed"),
            ),
        }
    };
    lines.push(verdict);
    PathText {
        badge,
        detail: lines.join("\n"),
        class,
    }
}

/// The queue: tap to play, drag to reorder, × to remove.
fn queue_list(
    player: &Playback,
    store: &gio::ListStore,
    current: &Rc<Cell<Option<usize>>>,
) -> gtk::ListView {
    let factory = gtk::SignalListItemFactory::new();
    let keys = RowKeys::default();
    {
        let player = player.clone();
        let keys = keys.clone();
        factory.connect_setup(move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
            let cover = CoverImage::new(QUEUE_COVER);
            let title = label(&[]);
            let artist = label(&["dim-label", "caption"]);
            let names = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .valign(gtk::Align::Center)
                .hexpand(true)
                .build();
            names.append(&title);
            names.append(&artist);
            let time = gtk::Label::builder()
                .css_classes(["dim-label", "numeric", "caption"])
                .build();
            let remove = icon_button("window-close-symbolic", "Remove from Queue", &["small"]);
            // The playing entry can't be removed: it shows a speaker in the
            // same place, so the times stay lined up.
            let playing = gtk::Image::builder()
                .icon_name("audio-volume-high-symbolic")
                .tooltip_text(tr("Playing"))
                .css_classes(["playing-icon"])
                .build();
            let end = gtk::Stack::builder().hhomogeneous(true).build();
            end.add_named(&remove, Some("remove"));
            end.add_named(&playing, Some("playing"));
            let row = gtk::Box::builder()
                .spacing(12)
                .css_classes(["queue-row"])
                .build();
            row.append(&cover);
            row.append(&names);
            row.append(&time);
            row.append(&end);
            item.set_child(Some(&row));
            keys.register(&row, item);

            let weak = item.downgrade();
            let p = player.clone();
            remove.connect_clicked(move |_| {
                if let Some(item) = weak.upgrade() {
                    p.engine().remove(item.position() as usize);
                }
            });

            // Drag a row onto another to move it there.
            let drag = gtk::DragSource::new();
            drag.set_actions(gdk::DragAction::MOVE);
            let weak = item.downgrade();
            drag.connect_prepare(move |_, _, _| {
                let item = weak.upgrade()?;
                Some(gdk::ContentProvider::for_value(&item.position().to_value()))
            });
            let r = row.clone();
            drag.connect_drag_begin(move |src, _| {
                let icon = gtk::WidgetPaintable::new(Some(&r));
                src.set_icon(Some(&icon), 0, 0);
            });
            row.add_controller(drag);
            let drop = gtk::DropTarget::new(u32::static_type(), gdk::DragAction::MOVE);
            let weak = item.downgrade();
            let p = player.clone();
            drop.connect_drop(move |_, value, _, _| {
                let (Some(item), Ok(from)) = (weak.upgrade(), value.get::<u32>()) else {
                    return false;
                };
                p.engine()
                    .move_entry(from as usize, item.position() as usize);
                true
            });
            row.add_controller(drop);
        });
    }
    {
        let current = current.clone();
        factory.connect_bind(move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
            let (Some(row), Some(obj)) = (
                item.child().and_downcast::<gtk::Box>(),
                item.item().and_downcast::<glib::BoxedAnyObject>(),
            ) else {
                return;
            };
            {
                let t = obj.borrow::<QueueTrack>();
                let label = format!(
                    "{}, {}, {}",
                    t.title,
                    t.artist,
                    format::track_time(t.duration_ms)
                );
                item.set_accessible_label(&label);
            }
            let t = obj.borrow::<QueueTrack>();
            let mut child = row.first_child();
            if let Some(cover) = child.as_ref().and_then(|c| c.downcast_ref::<CoverImage>()) {
                cover.set_art(t.art.as_ref());
            }
            child = child.and_then(|c| c.next_sibling());
            if let Some(names) = child.as_ref().and_then(|c| c.downcast_ref::<gtk::Box>()) {
                if let Some(l) = names.first_child().and_downcast::<gtk::Label>() {
                    l.set_label(&t.title);
                }
                if let Some(l) = names.last_child().and_downcast::<gtk::Label>() {
                    l.set_label(&format!("{} · {}", t.artist, t.album));
                }
            }
            child = child.and_then(|c| c.next_sibling());
            if let Some(l) = child.as_ref().and_then(|c| c.downcast_ref::<gtk::Label>()) {
                l.set_label(&format::track_time(t.duration_ms));
            }
            let is_current = current.get() == Some(item.position() as usize);
            if is_current {
                row.add_css_class("current");
            } else {
                row.remove_css_class("current");
            }
            if let Some(end) = row.last_child().and_downcast::<gtk::Stack>() {
                end.set_visible_child_name(if is_current { "playing" } else { "remove" });
            }
        });
    }
    let list = gtk::ListView::builder()
        .model(&gtk::NoSelection::new(Some(store.clone())))
        .factory(&factory)
        .single_click_activate(true)
        .css_classes(["queue-list", "navigation-sidebar"])
        .build();
    let p = player.clone();
    list.connect_activate(move |_, pos| p.engine().play_index(pos as usize));
    {
        let (p, cur, store, weak) = (
            player.clone(),
            current.clone(),
            store.clone(),
            list.downgrade(),
        );
        keys.attach(&list, move |key, pos| {
            let len = store.n_items();
            let i = pos as usize;
            match key {
                // The playing entry stays.
                RowKey::Remove if cur.get() == Some(i) => return,
                RowKey::Remove => p.engine().remove(i),
                RowKey::Up if pos > 0 => p.engine().move_entry(i, i - 1),
                RowKey::Down if pos + 1 < len => p.engine().move_entry(i, i + 1),
                _ => return,
            }
            if let (Some(to), Some(list)) = (rowkeys::focus_after(key, pos, len), weak.upgrade()) {
                list.scroll_to(to, gtk::ListScrollFlags::FOCUS, None);
            }
        });
    }
    list
}

/// The equalizer button, for the player bar and the sheet: it opens the
/// equalizer popover and shows in the accent colour while the equalizer or
/// the analog character is applied.
fn equalizer_button(ctx: &Ctx, player: &Playback) -> gtk::MenuButton {
    let eq_popover = build_eq_popover(ctx, player);
    let eq_button = gtk::MenuButton::builder()
        .icon_name("kyumus-equalizer-symbolic")
        .popover(&eq_popover)
        .valign(gtk::Align::Center)
        .css_classes(["flat", "circular"])
        .build();
    // Show in the accent colour while the equalizer or the analog
    // character is applied. The button stays clickable when the output mode
    // rules them out, so the popover can say why.
    {
        let show = {
            let eq_button = eq_button.clone();
            let player = player.clone();
            move || {
                let available = player.equalizer_available();
                let eq = player.equalizer().is_some_and(|e| e.enabled);
                let analog = player.analog().enabled;
                eq_button.set_css_classes(if (eq || analog) && available {
                    &["flat", "circular", "eq-on"]
                } else {
                    &["flat", "circular"]
                });
                eq_button.set_tooltip_text(Some(&match (available, eq, analog) {
                    (false, _, _) => tr("Equaliser (not available with this output mode)"),
                    (true, true, true) => tr("Equaliser and analogue character (on)"),
                    (true, true, false) => tr("Equaliser (on)"),
                    (true, false, true) => tr("Analogue character (on)"),
                    (true, false, false) => tr("Equaliser"),
                }));
            }
        };
        show();
        let show = Rc::new(show);
        {
            let show = show.clone();
            player.connect_equalizer(move |_, _| {
                show();
                true
            });
        }
        player.connect_analog(move |_, _| {
            show();
            true
        });
    }
    eq_button
}

// Build the equalizer popover for an equalizer button.
fn build_eq_popover(ctx: &Ctx, player: &Playback) -> gtk::Popover {
    let popover = gtk::Popover::builder()
        .position(gtk::PositionType::Top)
        .build();

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();

    // Enable switch row
    let enabled_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .build();
    let enabled_label = gtk::Label::builder()
        .label(tr("Enable Equaliser"))
        .xalign(0.0)
        .hexpand(true)
        .build();
    let syncing: Rc<Cell<bool>> = Rc::default();
    let enabled_switch = gtk::Switch::builder().valign(gtk::Align::Center).build();
    {
        let player = player.clone();
        let syncing = syncing.clone();
        enabled_switch.connect_active_notify(move |s| {
            if syncing.get() {
                return;
            }
            if let Err(e) = player.set_equalizer_enabled(s.is_active()) {
                crate::diag::warn(&format!("Failed to set equalizer enabled: {e}"));
            }
        });
    }
    enabled_box.append(&enabled_label);
    enabled_box.append(&enabled_switch);
    content.append(&enabled_box);

    // Preset selector row
    let preset_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .build();
    let preset_label = gtk::Label::builder()
        .label(tr("Preset"))
        .xalign(0.0)
        .hexpand(true)
        .build();
    let names = crate::equalizer_ui::preset_names();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let preset_combo = gtk::DropDown::builder()
        .model(&gtk::StringList::new(&names))
        .valign(gtk::Align::Center)
        .build();
    {
        let player = player.clone();
        let syncing = syncing.clone();
        preset_combo.connect_selected_notify(move |combo| {
            if syncing.get() {
                return;
            }
            if let Some(preset) = crate::equalizer_ui::preset_at(combo.selected())
                && let Err(e) = player.set_equalizer_preset(preset)
            {
                crate::diag::warn(&format!("Failed to set equalizer preset: {e}"));
            }
        });
    }

    // Show the current state, then follow changes made here or in
    // Preferences.
    // Shown instead of usable controls when the output mode rules the
    // equalizer out.
    let unavailable = gtk::Label::builder()
        .wrap(true)
        .max_width_chars(32)
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .build();
    // Goes straight to the output mode setting.
    let output_link = gtk::Label::builder()
        .use_markup(true)
        .label(format!(
            "<a href=\"prefs:playback\">{}</a>",
            glib::markup_escape_text(&tr("Output Settings…"))
        ))
        .xalign(0.0)
        .css_classes(["caption"])
        .build();
    {
        let ctx = ctx.clone();
        let popover = popover.clone();
        output_link.connect_activate_link(move |_, _| {
            popover.popdown();
            crate::prefs::show(&ctx, Some("playback"));
            glib::Propagation::Stop
        });
    }

    let sync = {
        let enabled_box = enabled_box.clone();
        let preset_box = preset_box.clone();
        let enabled_switch = enabled_switch.clone();
        let preset_combo = preset_combo.clone();
        let unavailable = unavailable.clone();
        let output_link = output_link.clone();
        move |eq: &kyumus_player::Equalizer, available: bool| {
            syncing.set(true);
            enabled_switch.set_active(eq.enabled);
            preset_combo.set_selected(crate::equalizer_ui::preset_index(eq.preset));
            enabled_box.set_sensitive(available);
            preset_box.set_sensitive(available);
            match crate::equalizer_ui::unavailable_reason(available) {
                Some(reason) => {
                    unavailable.set_label(&reason);
                    unavailable.set_visible(true);
                    output_link.set_visible(true);
                }
                None => {
                    unavailable.set_visible(false);
                    output_link.set_visible(false);
                }
            }
            syncing.set(false);
        }
    };
    sync(
        &player.equalizer().unwrap_or_default(),
        player.equalizer_available(),
    );
    player.connect_equalizer(move |eq, available| {
        sync(eq, available);
        true
    });
    preset_box.append(&preset_label);
    preset_box.append(&preset_combo);
    content.append(&preset_box);
    content.append(&unavailable);
    content.append(&output_link);
    content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    content.append(&crate::analog_ui::popover_section(player));

    // Quick link to full preferences
    let prefs_button = gtk::Button::builder()
        .label(tr("Open Full Equaliser…"))
        .halign(gtk::Align::Center)
        .margin_top(4)
        .build();
    {
        let ctx = ctx.clone();
        prefs_button.connect_clicked(move |_| {
            crate::prefs::show(&ctx, Some("equalizer"));
        });
    }
    content.append(&prefs_button);

    popover.set_child(Some(&content));
    popover
}

/// What queue changes a track or album offers in menus.
pub fn queue_menu(play_next: &str, add: &str, target: &glib::Variant) -> gio::Menu {
    let menu = gio::Menu::new();
    let item = gio::MenuItem::new(Some(&tr("Play Next")), None);
    item.set_action_and_target_value(Some(play_next), Some(target));
    menu.append_item(&item);
    let item = gio::MenuItem::new(Some(&tr("Add to Queue")), None);
    item.set_action_and_target_value(Some(add), Some(target));
    menu.append_item(&item);
    menu
}
