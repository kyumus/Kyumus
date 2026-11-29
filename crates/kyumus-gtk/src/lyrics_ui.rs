//! The lyrics pane in the now-playing sheet. Synced lyrics highlight the
//! current line and scroll it to the middle; clicking a line seeks to it.
//!
//! Lyrics come from beside the file or its tags. If the user turns it on
//! (or presses "Search Online"), tracks without them are looked up on
//! LRCLIB, and the answer is cached so each track is asked about once.

use std::cell::{Cell, RefCell};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

use adw::glib;
use adw::prelude::*;
use kyumus_import::lrclib;
use kyumus_library::QueueTrack;
use kyumus_library::lyrics::{self, Lyrics, LyricsSource};

use crate::db::runtime;
use crate::i18n::tr;
use crate::playback::Playback;

static CACHE: OnceLock<PathBuf> = OnceLock::new();

pub fn init(cache_dir: PathBuf) {
    let _ = CACHE.set(cache_dir.join("lyrics"));
}

/// "Not found" answers are asked again after this long.
const RETRY_MISSING: Duration = Duration::from_secs(14 * 86_400);

#[derive(Debug, Clone)]
enum Answer {
    Found(Lyrics),
    Instrumental,
    None,
    Failed(String),
}

fn cache_key(t: &QueueTrack) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (
        t.artist.to_lowercase(),
        t.title.to_lowercase(),
        t.album.to_lowercase(),
        t.duration_ms / 1000,
    )
        .hash(&mut h);
    format!("{:016x}", h.finish())
}

/// Look in the cache; `None` means "not asked yet".
fn cached(key: &str) -> Option<Answer> {
    let dir = CACHE.get()?;
    for (ext, instrumental) in [("lrc", false), ("txt", false), ("instrumental", true)] {
        let p = dir.join(format!("{key}.{ext}"));
        if let Ok(text) = std::fs::read_to_string(&p) {
            return Some(if instrumental {
                Answer::Instrumental
            } else {
                Answer::Found(Lyrics {
                    lines: lyrics::parse(&text),
                    source: LyricsSource::Online,
                })
            });
        }
    }
    let none = dir.join(format!("{key}.none"));
    let fresh = std::fs::metadata(&none)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age < RETRY_MISSING);
    fresh.then_some(Answer::None)
}

fn remember(key: &str, ext: &str, text: &str) {
    let Some(dir) = CACHE.get() else { return };
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(dir.join(format!("{key}.{ext}")), text);
}

/// Find lyrics for `t` (on a worker thread).
fn find(t: &QueueTrack, online: bool, force: bool) -> Answer {
    if let Some(l) = lyrics::read_local(&t.path) {
        return Answer::Found(l);
    }
    if !online {
        return Answer::None;
    }
    let key = cache_key(t);
    if !force && let Some(a) = cached(&key) {
        return a;
    }
    let q = lrclib::Query {
        artist: t.artist.clone(),
        title: t.title.clone(),
        album: t.album.clone(),
        duration: Duration::from_millis(t.duration_ms),
    };
    match lrclib::find(&q) {
        Ok(Some(lrclib::Found::Synced(s))) => {
            remember(&key, "lrc", &s);
            Answer::Found(Lyrics {
                lines: lyrics::parse(&s),
                source: LyricsSource::Online,
            })
        }
        Ok(Some(lrclib::Found::Plain(s))) => {
            remember(&key, "txt", &s);
            Answer::Found(Lyrics {
                lines: lyrics::parse(&s),
                source: LyricsSource::Online,
            })
        }
        Ok(Some(lrclib::Found::Instrumental)) => {
            remember(&key, "instrumental", "");
            Answer::Instrumental
        }
        Ok(None) => {
            remember(&key, "none", "");
            Answer::None
        }
        Err(e) => Answer::Failed(e.to_string()),
    }
}

pub struct LyricsView {
    pub root: gtk::Stack,
    player: Playback,
    lines_box: gtk::Box,
    scroll: gtk::ScrolledWindow,
    source: gtk::Label,
    none: adw::StatusPage,
    search: gtk::Button,
    shown: RefCell<Option<Lyrics>>,
    buttons: RefCell<Vec<gtk::Button>>,
    current: Cell<Option<usize>>,
    track: RefCell<Option<QueueTrack>>,
    generation: Cell<u64>,
    /// Don't auto-scroll until then: the user scrolled.
    user_until: Cell<Option<Instant>>,
    /// Set while we scroll, so it isn't taken for the user scrolling.
    ours: Rc<Cell<bool>>,
    animation: RefCell<Option<adw::TimedAnimation>>,
    timer: RefCell<Option<glib::SourceId>>,
}

impl LyricsView {
    pub fn new(player: &Playback) -> Rc<Self> {
        let lines_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .css_classes(["lyrics"])
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&lines_box)
            .vexpand(true)
            .min_content_height(240)
            .build();
        let source = gtk::Label::builder()
            .xalign(0.0)
            .css_classes(["dim-label", "caption"])
            .margin_top(6)
            .build();
        let shown = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .build();
        shown.append(&scroll);
        shown.append(&source);

        let search = gtk::Button::builder()
            .label(tr("Search Online"))
            .halign(gtk::Align::Center)
            .css_classes(["pill"])
            .tooltip_text(tr(
                "Look this track up on LRCLIB (sends its artist, title, album and length)",
            ))
            .build();
        let none = adw::StatusPage::builder()
            .icon_name("format-justify-left-symbolic")
            .title(tr("No Lyrics"))
            .child(&search)
            .css_classes(["compact"])
            .vexpand(true)
            .build();
        let loading = adw::Spinner::builder()
            .width_request(32)
            .height_request(32)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        let root = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .vexpand(true)
            .build();
        root.add_named(&shown, Some("lyrics"));
        root.add_named(&none, Some("none"));
        root.add_named(&loading, Some("loading"));
        root.set_visible_child_name("none");

        let view = Rc::new(Self {
            root,
            player: player.clone(),
            lines_box,
            scroll,
            source,
            none,
            search,
            shown: RefCell::default(),
            buttons: RefCell::default(),
            current: Cell::new(None),
            track: RefCell::default(),
            generation: Cell::new(0),
            user_until: Cell::new(None),
            ours: Rc::default(),
            animation: RefCell::default(),
            timer: RefCell::default(),
        });
        {
            let weak = Rc::downgrade(&view);
            view.search.connect_clicked(move |_| {
                if let Some(v) = weak.upgrade() {
                    let t = v.track.borrow().clone();
                    v.load(t, true, true);
                }
            });
        }
        {
            // Scrolling by hand pauses following for a few seconds.
            let weak = Rc::downgrade(&view);
            view.scroll.vadjustment().connect_value_changed(move |_| {
                if let Some(v) = weak.upgrade()
                    && !v.ours.get()
                {
                    v.user_until
                        .set(Some(Instant::now() + Duration::from_secs(4)));
                }
            });
        }
        {
            // Follow the position only while visible.
            let weak = Rc::downgrade(&view);
            view.root.connect_map(move |_| {
                let Some(v) = weak.upgrade() else { return };
                let w = Rc::downgrade(&v);
                let id = glib::timeout_add_local(Duration::from_millis(100), move || {
                    match w.upgrade() {
                        Some(v) => {
                            v.follow(false);
                            glib::ControlFlow::Continue
                        }
                        None => glib::ControlFlow::Break,
                    }
                });
                if let Some(old) = v.timer.replace(Some(id)) {
                    old.remove();
                }
                v.follow(true);
            });
            let weak = Rc::downgrade(&view);
            view.root.connect_unmap(move |_| {
                if let Some(v) = weak.upgrade()
                    && let Some(id) = v.timer.take()
                {
                    id.remove();
                }
            });
        }
        view
    }

    /// Show the lyrics for `t` (the playing track).
    pub fn show_track(self: &Rc<Self>, t: Option<QueueTrack>) {
        let same = match (&*self.track.borrow(), &t) {
            (Some(a), Some(b)) => a.id == b.id,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        let online = self.player.settings().lyrics_online;
        self.load(t, online, false);
    }

    fn load(self: &Rc<Self>, t: Option<QueueTrack>, online: bool, force: bool) {
        self.track.replace(t.clone());
        let g = self.generation.get() + 1;
        self.generation.set(g);
        let Some(t) = t else {
            self.set(Answer::None, false);
            return;
        };
        self.root.set_visible_child_name("loading");
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let answer = runtime()
                .spawn_blocking(move || find(&t, online, force))
                .await
                .unwrap_or_else(|e| Answer::Failed(e.to_string()));
            if let Some(v) = weak.upgrade()
                && v.generation.get() == g
            {
                v.set(answer, online);
            }
        });
    }

    fn set(&self, a: Answer, asked_online: bool) {
        // Clear the old lines.
        while let Some(c) = self.lines_box.first_child() {
            self.lines_box.remove(&c);
        }
        self.buttons.borrow_mut().clear();
        self.current.set(None);
        self.shown.replace(None);
        self.search.set_visible(!asked_online);
        match a {
            Answer::Found(l) if !l.lines.is_empty() => {
                let synced = l.synced();
                // Room above the first line and below the last, so either
                // can sit in the middle.
                self.lines_box
                    .append(&gtk::Box::builder().height_request(120).build());
                for line in &l.lines {
                    let text = if line.text.is_empty() && synced {
                        "♪".to_owned()
                    } else {
                        line.text.clone()
                    };
                    let label = gtk::Label::builder()
                        .label(&text)
                        .wrap(true)
                        .wrap_mode(gtk::pango::WrapMode::WordChar)
                        .xalign(0.0)
                        .build();
                    let b = gtk::Button::builder()
                        .child(&label)
                        .css_classes(["flat", "lyric-line"])
                        .build();
                    if synced {
                        b.add_css_class("synced");
                        if let Some(at) = line.at {
                            let p = self.player.clone();
                            b.connect_clicked(move |_| p.engine().seek(at));
                            b.set_tooltip_text(Some(&tr("Play from here")));
                        }
                    } else {
                        b.set_can_target(false);
                        b.set_focusable(false);
                        if line.text.is_empty() {
                            b.add_css_class("gap");
                        }
                    }
                    self.lines_box.append(&b);
                    self.buttons.borrow_mut().push(b);
                }
                self.lines_box
                    .append(&gtk::Box::builder().height_request(160).build());
                self.source.set_label(match &l.source {
                    LyricsSource::File(_) => "From the .lrc file beside the track",
                    LyricsSource::Embedded => "From the track’s tags",
                    LyricsSource::Online => "From LRCLIB",
                });
                self.shown.replace(Some(l));
                self.scroll.vadjustment().set_value(0.0);
                self.root.set_visible_child_name("lyrics");
                self.follow(true);
            }
            Answer::Instrumental => {
                self.none.set_title(&tr("Instrumental"));
                self.none.set_description(None);
                self.search.set_visible(false);
                self.root.set_visible_child_name("none");
            }
            Answer::Failed(e) => {
                self.none.set_title(&tr("Lyrics Unavailable"));
                self.none
                    .set_description(Some(&glib::markup_escape_text(&e)));
                self.search.set_visible(true);
                self.search.set_label(&tr("Try Again"));
                self.root.set_visible_child_name("none");
            }
            Answer::Found(_) | Answer::None => {
                self.none.set_title(&tr("No Lyrics"));
                self.none.set_description(Some(if asked_online {
                    "None found here or on LRCLIB."
                } else {
                    "Put an .lrc file beside the track, or search LRCLIB. \
                     Preferences → Playback can look every track up."
                }));
                self.search.set_label(&tr("Search Online"));
                self.root.set_visible_child_name("none");
            }
        }
    }

    /// Highlight the line at the current position, and scroll to it.
    fn follow(&self, jump: bool) {
        let Some(pos) = self.player.engine().position() else {
            return;
        };
        let idx = self.shown.borrow().as_ref().and_then(|l| l.line_at(pos));
        let changed = self.current.replace(idx) != idx;
        if !changed && !jump {
            return;
        }
        let buttons = self.buttons.borrow();
        for (i, b) in buttons.iter().enumerate() {
            let past = idx.is_some_and(|c| i < c);
            if Some(i) == idx {
                b.add_css_class("current");
            } else {
                b.remove_css_class("current");
            }
            if past {
                b.add_css_class("past");
            } else {
                b.remove_css_class("past");
            }
        }
        if self.user_until.get().is_some_and(|t| Instant::now() < t) {
            return;
        }
        let Some(b) = idx.and_then(|i| buttons.get(i)) else {
            return;
        };
        let Some(bounds) = b.compute_bounds(&self.lines_box) else {
            return;
        };
        let adj = self.scroll.vadjustment();
        let target = (f64::from(bounds.y()) + f64::from(bounds.height()) / 2.0
            - adj.page_size() / 2.0)
            .clamp(0.0, (adj.upper() - adj.page_size()).max(0.0));
        if let Some(a) = self.animation.take() {
            a.skip();
        }
        self.ours.set(true);
        if jump {
            adj.set_value(target);
            self.ours.set(false);
            return;
        }
        // Animations follow the system's reduced-motion setting.
        let anim = adw::TimedAnimation::builder()
            .widget(&self.scroll)
            .value_from(adj.value())
            .value_to(target)
            .duration(450)
            .easing(adw::Easing::EaseOutCubic)
            .target(&adw::PropertyAnimationTarget::new(&adj, "value"))
            .build();
        let ours = self.ours.clone();
        anim.connect_done(move |_| ours.set(false));
        anim.play();
        self.animation.replace(Some(anim));
    }
}
