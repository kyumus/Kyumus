//! Playback for the app: the engine, details of what's queued, playback
//! settings, and the saved queue so playback resumes after a restart.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use adw::glib;
use kyumus_library::QueueTrack;
use kyumus_player::{
    Analog, Engine, Equalizer, Event, Output, PlayState, Repeat, ReplayGain, Track,
};
use serde::{Deserialize, Serialize};

use crate::db::Db;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// `Output::id()`.
    pub output: String,
    /// "off", "track" or "album".
    pub replaygain: String,
    pub volume: f64,
    pub repeat: String,
    /// Look tracks without lyrics up on LRCLIB.
    pub lyrics_online: bool,
    /// Undo pre-emphasis on tracks tagged with it.
    pub deemphasis: bool,
    /// Equalizer configuration.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub equalizer: Option<Equalizer>,
    /// Tape, vinyl or tube character. Independent of the equalizer.
    pub analog: Analog,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            output: Output::System.id(),
            replaygain: "off".into(),
            volume: 1.0,
            repeat: "off".into(),
            lyrics_online: false,
            deemphasis: false,
            equalizer: None,
            analog: Analog::default(),
        }
    }
}

impl Settings {
    pub fn output(&self) -> Output {
        Output::from_id(&self.output).unwrap_or(Output::System)
    }

    pub fn replaygain(&self) -> ReplayGain {
        match self.replaygain.as_str() {
            "track" => ReplayGain::Track,
            "album" => ReplayGain::Album,
            _ => ReplayGain::Off,
        }
    }
}

fn repeat_name(r: Repeat) -> &'static str {
    match r {
        Repeat::Off => "off",
        Repeat::All => "all",
        Repeat::One => "one",
    }
}

fn repeat_from(s: &str) -> Repeat {
    match s {
        "all" => Repeat::All,
        "one" => Repeat::One,
        _ => Repeat::Off,
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    settings: Settings,
    /// Track IDs in queue order.
    queue: Vec<i64>,
    index: Option<usize>,
    position_ms: u64,
}

/// Returns false to unregister.
type Listener = Box<dyn Fn(&Event) -> bool>;
type EqListener = Box<dyn Fn(&Equalizer, bool) -> bool>;
type AnalogListener = Box<dyn Fn(&Analog, bool) -> bool>;

/// Cheap to clone; main thread only.
#[derive(Clone)]
pub struct Playback(Rc<Inner>);

struct Inner {
    engine: Engine,
    db: Db,
    details: RefCell<HashMap<i64, QueueTrack>>,
    settings: RefCell<Settings>,
    file: PathBuf,
    save_pending: Cell<bool>,
    listeners: RefCell<Vec<Listener>>,
    eq_listeners: RefCell<Vec<EqListener>>,
    analog_listeners: RefCell<Vec<AnalogListener>>,
}

impl Playback {
    pub fn new(db: Db, file: PathBuf) -> anyhow::Result<Self> {
        let saved: Saved = std::fs::read(&file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let settings = saved.settings.clone();
        let engine = match Engine::new(settings.output(), settings.replaygain()) {
            Ok(e) => e,
            // A saved device may be gone; fall back to the system output.
            Err(_) => Engine::new(Output::System, ReplayGain::Off)?,
        };
        engine.set_volume(settings.volume);
        engine.set_deemphasis(settings.deemphasis);
        engine.set_repeat(repeat_from(&settings.repeat));
        if let Some(ref eq) = settings.equalizer {
            let _ = engine.set_equalizer(Some(eq.clone()));
        }
        let _ = engine.set_analog(settings.analog);
        let this = Self(Rc::new(Inner {
            engine,
            db,
            details: RefCell::default(),
            settings: RefCell::new(settings),
            file,
            save_pending: Cell::new(false),
            listeners: RefCell::default(),
            eq_listeners: RefCell::default(),
            analog_listeners: RefCell::default(),
        }));
        let weak = Rc::downgrade(&this.0);
        this.0.engine.connect(move |e| {
            if let Some(inner) = weak.upgrade() {
                // Listeners may add listeners, so run them unborrowed.
                let current = inner.listeners.take();
                let kept: Vec<_> = current.into_iter().filter(|f| f(e)).collect();
                let mut l = inner.listeners.borrow_mut();
                let added = std::mem::replace(&mut *l, kept);
                l.extend(added);
            }
        });

        if std::env::var_os("KYUMUS_DEBUG").is_some() {
            let weak = Rc::downgrade(&this.0);
            this.connect(move |e| {
                let Some(inner) = weak.upgrade() else {
                    return false;
                };
                match e {
                    Event::Track(Some(i)) => {
                        let name = Playback(inner).current().map(|(_, t)| t.title);
                        eprintln!(
                            "{} track {i}: {}",
                            glib::monotonic_time() / 1000 % 100_000,
                            name.unwrap_or_default()
                        );
                    }
                    Event::SignalPath(p) => eprintln!(
                        "{}  signal path: {} -> {} : {}",
                        glib::monotonic_time() / 1000 % 100_000,
                        p.source
                            .as_ref()
                            .map(ToString::to_string)
                            .unwrap_or_default(),
                        p.hardware
                            .as_ref()
                            .map(|(d, f)| format!("{f} [{d}]"))
                            .unwrap_or_default(),
                        p.verdict
                            .as_ref()
                            .map(ToString::to_string)
                            .unwrap_or_default(),
                    ),
                    Event::Error(m) => eprintln!("  error: {m}"),
                    Event::State(st) => {
                        eprintln!("{} state {st:?}", glib::monotonic_time() / 1000 % 100_000)
                    }
                    _ => {}
                }
                true
            });
        }
        // Save after queue changes (coalesced), and every few seconds while
        // playing so a crash loses little.
        let weak = Rc::downgrade(&this.0);
        this.0.engine.connect(move |e| {
            if let Some(inner) = weak.upgrade()
                && matches!(e, Event::Queue | Event::Track(_) | Event::State(_))
            {
                Playback(inner).save_soon();
            }
        });
        let weak = Rc::downgrade(&this.0);
        glib::timeout_add_seconds_local(5, move || {
            let Some(inner) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let p = Playback(inner);
            if p.engine().state() == PlayState::Playing {
                p.save();
            }
            glib::ControlFlow::Continue
        });

        this.count_plays();

        if !saved.queue.is_empty() {
            let p = this.clone();
            glib::spawn_future_local(async move {
                let ids = saved.queue;
                // Keep the index pointing at the same track if some are gone.
                let want = saved.index.and_then(|i| ids.get(i).copied());
                let Ok(tracks) = p.fetch(ids).await else {
                    return;
                };
                if tracks.is_empty() {
                    return;
                }
                let index = want
                    .and_then(|id| tracks.iter().position(|t| t.id == id))
                    .unwrap_or(0);
                let position = if want.is_some_and(|id| tracks[index].id == id) {
                    Duration::from_millis(saved.position_ms)
                } else {
                    Duration::ZERO
                };
                p.engine().restore(tracks, index, position);
            });
        }
        Ok(this)
    }

    /// Records a play once a track has played far enough (see
    /// [`kyumus_library::counts_as_played`]): once each time it starts, so
    /// repeat-one counts each time round, and a track picked up part-way
    /// past that point (a restored session) doesn't count again.
    fn count_plays(&self) {
        // The track that may still count, while armed.
        let armed: Rc<Cell<Option<i64>>> = Rc::default();
        let weak = Rc::downgrade(&self.0);
        {
            let armed = armed.clone();
            self.connect(move |e| {
                let Some(inner) = weak.upgrade() else {
                    return false;
                };
                if matches!(e, Event::Track(_)) {
                    let p = Playback(inner);
                    let early = p.engine().position().is_none_or(|d| d.as_secs() < 2);
                    armed.set(p.current().filter(|_| early).map(|(_, t)| t.id));
                }
                true
            });
        }
        let weak = Rc::downgrade(&self.0);
        glib::timeout_add_seconds_local(1, move || {
            let Some(inner) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let p = Playback(inner);
            if p.engine().state() != PlayState::Playing {
                return glib::ControlFlow::Continue;
            }
            let Some((_, t)) = p.current() else {
                return glib::ControlFlow::Continue;
            };
            let pos = p.engine().position().unwrap_or_default().as_millis() as u64;
            // Back at the start (repeat one, or Previous): it may count again.
            if pos < 2_000 {
                armed.set(Some(t.id));
            } else if armed.get() == Some(t.id)
                && kyumus_library::counts_as_played(pos, t.duration_ms)
            {
                armed.set(None);
                let db = p.0.db.clone();
                let path = t.path.clone();
                glib::spawn_future_local(async move {
                    if let Err(e) = db.query(move |lib| lib.record_play(&path)).await {
                        eprintln!("kyumus: could not record a play: {e:#}");
                    }
                });
            }
            glib::ControlFlow::Continue
        });
    }

    pub fn engine(&self) -> &Engine {
        &self.0.engine
    }

    /// Call `f` on every playback event. `f` returns false once whatever it
    /// updates is gone, which unregisters it.
    pub fn connect(&self, f: impl Fn(&Event) -> bool + 'static) {
        self.0.listeners.borrow_mut().push(Box::new(f));
    }

    pub fn settings(&self) -> Settings {
        self.0.settings.borrow().clone()
    }

    pub fn current(&self) -> Option<(usize, QueueTrack)> {
        let (i, t) = self.0.engine.current()?;
        Some((i, self.0.details.borrow().get(&t.id)?.clone()))
    }

    /// Details for the whole queue, in order, and the current index.
    pub fn queue(&self) -> (Vec<QueueTrack>, Option<usize>) {
        let (tracks, cur) = self.0.engine.queue();
        let details = self.0.details.borrow();
        let list = tracks
            .iter()
            .filter_map(|t| details.get(&t.id).cloned())
            .collect();
        (list, cur)
    }

    /// Look the tracks up and remember their details.
    async fn fetch(&self, ids: Vec<i64>) -> anyhow::Result<Vec<Track>> {
        let rows = self.0.db.query(move |lib| lib.queue_tracks(&ids)).await?;
        let mut details = self.0.details.borrow_mut();
        Ok(rows
            .into_iter()
            .map(|t| {
                let track = Track {
                    id: t.id,
                    path: t.path.clone(),
                };
                details.insert(t.id, t);
                track
            })
            .collect())
    }

    /// Replace the queue with `ids` and play from `start` (an index into
    /// `ids`; `None` picks a random track when shuffling, else the first).
    /// With `shuffle`, everything after the start plays in random order.
    pub async fn play(
        &self,
        ids: Vec<i64>,
        start: Option<usize>,
        shuffle: bool,
    ) -> anyhow::Result<()> {
        let want = start.and_then(|i| ids.get(i).copied());
        let tracks = self.fetch(ids).await?;
        if tracks.is_empty() {
            anyhow::bail!("none of these tracks are in the library any more");
        }
        let start = match want.and_then(|id| tracks.iter().position(|t| t.id == id)) {
            Some(i) => i,
            None if shuffle => glib::random_int_range(0, tracks.len() as i32) as usize,
            None => 0,
        };
        let engine = &self.0.engine;
        if engine.shuffle() != shuffle {
            engine.set_shuffle(shuffle);
        }
        engine.play_tracks(tracks, start);
        Ok(())
    }

    pub async fn insert_next(&self, ids: Vec<i64>) -> anyhow::Result<()> {
        let tracks = self.fetch(ids).await?;
        self.0.engine.insert_next(tracks);
        Ok(())
    }

    pub async fn append(&self, ids: Vec<i64>) -> anyhow::Result<()> {
        let tracks = self.fetch(ids).await?;
        self.0.engine.append(tracks);
        Ok(())
    }

    /// Change output or ReplayGain. Playback carries on from where it was.
    pub fn set_output(&self, output: Output, replaygain: ReplayGain) -> anyhow::Result<()> {
        self.0.engine.set_output(output.clone(), replaygain)?;
        {
            let mut s = self.0.settings.borrow_mut();
            s.output = output.id();
            s.replaygain = match replaygain {
                ReplayGain::Off => "off",
                ReplayGain::Track => "track",
                ReplayGain::Album => "album",
            }
            .into();
        }
        self.save();
        // Whether the equalizer and analog character are available
        // depends on the output.
        self.equalizer_changed();
        self.analog_changed();
        Ok(())
    }

    /// Undo pre-emphasis on tagged tracks. Applies at once, mid-track.
    pub fn set_deemphasis(&self, on: bool) {
        self.0.engine.set_deemphasis(on);
        self.0.settings.borrow_mut().deemphasis = on;
        self.save();
    }

    pub fn set_lyrics_online(&self, on: bool) {
        self.0.settings.borrow_mut().lyrics_online = on;
        self.save();
    }

    pub fn set_volume(&self, v: f64) {
        self.0.engine.set_volume(v);
        self.0.settings.borrow_mut().volume = self.0.engine.volume();
        self.save_soon();
    }

    pub fn cycle_repeat(&self) -> Repeat {
        let r = self.0.engine.cycle_repeat();
        self.0.settings.borrow_mut().repeat = repeat_name(r).into();
        self.save_soon();
        r
    }

    pub fn set_repeat(&self, r: Repeat) {
        self.0.engine.set_repeat(r);
        self.0.settings.borrow_mut().repeat = repeat_name(r).into();
        self.save_soon();
    }

    /// Enable or disable the equalizer.
    pub fn set_equalizer_enabled(&self, enabled: bool) -> anyhow::Result<()> {
        let result = self.0.engine.set_equalizer_enabled(enabled);
        self.equalizer_changed();
        Ok(result?)
    }

    /// Update a single band's gain.
    pub fn set_equalizer_band_gain(&self, index: usize, gain: f64) {
        self.0.engine.set_equalizer_band_gain(index, gain);
        self.equalizer_changed();
    }

    /// Update a single band's frequency.
    pub fn set_equalizer_band_frequency(&self, index: usize, frequency: f64) {
        self.0.engine.set_equalizer_band_frequency(index, frequency);
        self.equalizer_changed();
    }

    /// Apply a preset to the equalizer.
    pub fn set_equalizer_preset(&self, preset: kyumus_player::Preset) -> anyhow::Result<()> {
        let mut eq = self.0.engine.equalizer().unwrap_or_default();
        eq.apply_preset(preset);
        let result = self.0.engine.set_equalizer(Some(eq));
        self.equalizer_changed();
        Ok(result?)
    }

    /// Get the current equalizer configuration.
    pub fn equalizer(&self) -> Option<Equalizer> {
        self.0.engine.equalizer()
    }

    /// Whether the current output mode applies the equalizer. The bit-perfect
    /// modes don't; the configuration is kept for when it is available again.
    pub fn equalizer_available(&self) -> bool {
        self.0.engine.equalizer_available()
    }

    /// Call `f` with the new configuration, and whether the output mode
    /// allows the equalizer, whenever either changes. `f` returns false once
    /// whatever it updates is gone, which unregisters it.
    pub fn connect_equalizer(&self, f: impl Fn(&Equalizer, bool) -> bool + 'static) {
        self.0.eq_listeners.borrow_mut().push(Box::new(f));
    }

    /// The engine holds the equalizer state; copy it into the saved
    /// settings and tell the equalizer UIs.
    fn equalizer_changed(&self) {
        let eq = self.0.engine.equalizer();
        self.0.settings.borrow_mut().equalizer = eq.clone();
        self.save_soon();
        let eq = eq.unwrap_or_default();
        let available = self.equalizer_available();
        // Listeners may change the equalizer again, so run them unborrowed.
        let current = self.0.eq_listeners.take();
        let kept: Vec<_> = current.into_iter().filter(|f| f(&eq, available)).collect();
        let mut l = self.0.eq_listeners.borrow_mut();
        let added = std::mem::replace(&mut *l, kept);
        l.extend(added);
    }

    /// The analog character settings.
    pub fn analog(&self) -> Analog {
        self.0.engine.analog()
    }

    /// Change the analog character. Character and drive apply live.
    pub fn set_analog(&self, a: Analog) -> anyhow::Result<()> {
        let result = self.0.engine.set_analog(a);
        self.analog_changed();
        Ok(result?)
    }

    /// Like [`Self::connect_equalizer`], for the analog character. It is
    /// available in the same output modes as the equalizer.
    pub fn connect_analog(&self, f: impl Fn(&Analog, bool) -> bool + 'static) {
        self.0.analog_listeners.borrow_mut().push(Box::new(f));
    }

    fn analog_changed(&self) {
        let a = self.0.engine.analog();
        self.0.settings.borrow_mut().analog = a;
        self.save_soon();
        let available = self.equalizer_available();
        let current = self.0.analog_listeners.take();
        let kept: Vec<_> = current.into_iter().filter(|f| f(&a, available)).collect();
        let mut l = self.0.analog_listeners.borrow_mut();
        let added = std::mem::replace(&mut *l, kept);
        l.extend(added);
    }

    fn save_soon(&self) {
        if self.0.save_pending.replace(true) {
            return;
        }
        let weak = Rc::downgrade(&self.0);
        glib::timeout_add_local_once(Duration::from_millis(500), move || {
            if let Some(inner) = weak.upgrade() {
                inner.save_pending.set(false);
                Playback(inner).save();
            }
        });
    }

    /// Write settings and the queue now.
    pub fn save(&self) {
        let (tracks, index) = self.0.engine.queue();
        let saved = Saved {
            settings: self.0.settings.borrow().clone(),
            queue: tracks.iter().map(|t| t.id).collect(),
            index,
            position_ms: self.0.engine.position().map_or(0, |p| p.as_millis() as u64),
        };
        let Ok(json) = serde_json::to_vec(&saved) else {
            return;
        };
        let tmp = self.0.file.with_extension("json.tmp");
        let result = std::fs::write(&tmp, json).and_then(|()| std::fs::rename(&tmp, &self.0.file));
        if let Err(e) = result {
            crate::diag::warn(&format!("could not save {}: {e}", self.0.file.display()));
        }
    }
}
