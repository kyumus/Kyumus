//! The playback engine used by the app: a [`Queue`] driving `playbin3`.
//!
//! Runs on the GLib main context (bus messages arrive there). The only work
//! off the main thread is `playbin3`'s `about-to-finish` signal, which picks
//! the next entry from the shared queue and hands its URI over for gapless
//! playback; the bus's stream-start message then confirms the switch.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use gstreamer as gst;
use gstreamer::glib;
use gstreamer::prelude::*;
use gstreamer_audio as gst_audio;
use gstreamer_audio::prelude::*;

use crate::analog::{self, Analog};
use crate::deemphasis::Deemphasis;
use crate::equalizer::Equalizer;
use crate::format::Verdict;
use crate::output::{self, Output, ReplayGain};
use crate::queue::{Queue, Repeat};
use crate::signal::{SignalPath, pad_format};
use crate::{Error, Result, alsa, format};

/// A queued track: the library ID and the file to play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub id: i64,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayState {
    Stopped,
    Playing,
    Paused,
}

#[derive(Debug, Clone)]
pub enum Event {
    State(PlayState),
    /// The current entry changed (index into the queue).
    Track(Option<usize>),
    /// Entries were added, removed or reordered, or shuffle changed.
    Queue,
    /// Measured once the new track's format has settled.
    SignalPath(SignalPath),
    /// The queue played to the end.
    Ended,
    Error(String),
}

type Listener = Rc<dyn Fn(&Event)>;

/// What playbin's streaming thread needs.
#[derive(Default)]
struct Shared {
    queue: Queue<Track>,
    /// Entry handed to playbin by about-to-finish, not yet audible.
    pending: Option<usize>,
    /// Don't hand over the next file: a track is being loaded to start
    /// part-way, and a short one can finish decoding before that seek, which
    /// playbin3 would then apply to the next file.
    hold: bool,
    /// Which pipeline is current. A retired one can still be running (see
    /// `retire`); its signals must not touch the queue.
    generation: u64,
}

struct Pipeline {
    playbin: gst::Element,
    /// First element of the sink bin: sees the decoder's format.
    input: gst::Element,
    sink: gst::Element,
    sink_bin: gst::Bin,
    _watch: gst::bus::BusWatchGuard,
}

struct Inner {
    output: RefCell<Output>,
    replaygain: Cell<ReplayGain>,
    deemphasis: Arc<Deemphasis>,
    equalizer: RefCell<Option<Equalizer>>,
    analog: Arc<analog::Shared>,
    spectrum: Arc<crate::spectrum::Tap>,
    pipeline: RefCell<Option<Pipeline>>,
    shared: Arc<Mutex<Shared>>,
    state: Cell<PlayState>,
    /// Seek to perform once the pipeline has prerolled.
    pending_seek: Cell<Option<Duration>>,
    /// Go to Playing once that seek is done (start paused so the top of the
    /// track is never heard before the seek).
    play_after_seek: Cell<bool>,
    /// A start-position seek was sent; the hold lifts when it completes.
    seek_in_flight: Cell<bool>,
    /// `start` loaded a file whose stream-start hasn't arrived yet.
    loading: Cell<bool>,
    /// Where a restored queue resumes when Play is pressed. The device is
    /// not opened until then.
    resume_at: Cell<Option<Duration>>,
    volume: Cell<f64>,
    listeners: RefCell<Vec<Listener>>,
    /// Bumped per track so stale signal-path samples are dropped.
    track_serial: Cell<u64>,
}

/// Cheap to clone; main thread only.
#[derive(Clone)]
pub struct Engine(Rc<Inner>);

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

fn uri(path: &std::path::Path) -> Option<String> {
    glib::filename_to_uri(path, None)
        .ok()
        .map(|u| u.to_string())
}

impl Engine {
    pub fn new(output: Output, replaygain: ReplayGain) -> Result<Self> {
        crate::init()?;
        let engine = Self(Rc::new(Inner {
            output: RefCell::new(output),
            replaygain: Cell::new(replaygain),
            deemphasis: Arc::default(),
            equalizer: RefCell::new(None),
            analog: Arc::default(),
            spectrum: Arc::default(),
            pipeline: RefCell::new(None),
            shared: Arc::default(),
            state: Cell::new(PlayState::Stopped),
            pending_seek: Cell::new(None),
            play_after_seek: Cell::new(false),
            seek_in_flight: Cell::new(false),
            loading: Cell::new(false),
            resume_at: Cell::new(None),
            volume: Cell::new(1.0),
            listeners: RefCell::default(),
            track_serial: Cell::new(0),
        }));
        engine.build_pipeline()?;
        Ok(engine)
    }

    fn build_pipeline(&self) -> Result<()> {
        // Mute the old pipeline's signals before stopping it.
        let generation = {
            let mut s = lock(&self.0.shared);
            s.generation += 1;
            s.generation
        };
        if let Some(old) = self.0.pipeline.take() {
            retire(old);
        }
        let output = self.0.output.borrow().clone();
        let equalizer = self.0.equalizer.borrow().clone();
        let playbin = gst::ElementFactory::make("playbin3").build()?;
        let sink_bin = output::build(
            &output,
            self.0.replaygain.get(),
            &self.0.deemphasis,
            equalizer.as_ref(),
            &self.0.analog,
            &self.0.spectrum,
        )?;
        playbin.set_property("audio-sink", &sink_bin.bin);
        // Bit-perfect: no soft volume and no converters added by playsink.
        playbin.set_property_from_str(
            "flags",
            if output.is_bit_perfect() {
                "audio+native-audio"
            } else {
                "audio+soft-volume"
            },
        );

        let shared = self.0.shared.clone();
        playbin.connect("about-to-finish", false, move |args| {
            let pb = args[0].get::<gst::Element>().expect("playbin3 instance");
            let mut s = lock(&shared);
            if s.hold || s.generation != generation {
                return None;
            }
            if let Some(next) = s.queue.next_auto()
                && let Some(u) = s.queue.get(next).and_then(|t| uri(&t.path))
            {
                pb.set_property("uri", &u);
                s.pending = Some(next);
            }
            None
        });

        let weak = Rc::downgrade(&self.0);
        let watch = playbin
            .bus()
            .ok_or_else(|| Error::Other("playbin has no bus".into()))?
            .add_watch_local(move |_, msg| {
                if let Some(inner) = weak.upgrade() {
                    Engine(inner).on_message(msg);
                }
                glib::ControlFlow::Continue
            })?;
        self.0.pipeline.replace(Some(Pipeline {
            playbin,
            input: sink_bin.input,
            sink: sink_bin.sink,
            sink_bin: sink_bin.bin,
            _watch: watch,
        }));
        self.apply_volume();
        Ok(())
    }

    fn playbin(&self) -> Option<gst::Element> {
        self.0.pipeline.borrow().as_ref().map(|p| p.playbin.clone())
    }

    pub fn connect(&self, f: impl Fn(&Event) + 'static) {
        self.0.listeners.borrow_mut().push(Rc::new(f));
    }

    fn emit(&self, e: Event) {
        let listeners: Vec<_> = self.0.listeners.borrow().clone();
        for l in listeners {
            l(&e);
        }
    }

    fn set_state(&self, s: PlayState) {
        if self.0.state.replace(s) != s {
            self.emit(Event::State(s));
        }
    }

    pub fn state(&self) -> PlayState {
        self.0.state.get()
    }

    pub fn output(&self) -> Output {
        self.0.output.borrow().clone()
    }

    pub fn replaygain(&self) -> ReplayGain {
        self.0.replaygain.get()
    }

    // ---- queue ----

    /// A snapshot of the queue's tracks and the current index.
    pub fn queue(&self) -> (Vec<Track>, Option<usize>) {
        let s = lock(&self.0.shared);
        (
            s.queue.entries().iter().map(|e| e.item.clone()).collect(),
            s.queue.current(),
        )
    }

    pub fn current(&self) -> Option<(usize, Track)> {
        let s = lock(&self.0.shared);
        let i = s.queue.current()?;
        Some((i, s.queue.get(i)?.clone()))
    }

    fn edit_queue(&self, f: impl FnOnce(&mut Queue<Track>)) {
        {
            let mut s = lock(&self.0.shared);
            let before = s.queue.current_item().cloned();
            f(&mut s.queue);
            // A next track already handed to playbin may now be wrong; it
            // will still play, but forget its index so we resync on start.
            if s.queue.current_item().cloned() != before {
                s.pending = None;
            }
        }
        self.emit(Event::Queue);
    }

    /// Replace the queue and play from `start`.
    pub fn play_tracks(&self, tracks: Vec<Track>, start: usize) {
        self.edit_queue(|q| q.set(tracks, start));
        let current = lock(&self.0.shared).queue.current();
        if let Some(i) = current {
            self.start(i, true, None);
        }
    }

    pub fn insert_next(&self, tracks: Vec<Track>) {
        let was_empty = lock(&self.0.shared).queue.is_empty();
        self.edit_queue(|q| q.insert_next(tracks));
        if was_empty {
            self.start(0, true, None);
        }
    }

    pub fn append(&self, tracks: Vec<Track>) {
        let was_empty = lock(&self.0.shared).queue.is_empty();
        self.edit_queue(|q| q.append(tracks));
        if was_empty {
            self.start(0, true, None);
        }
    }

    pub fn remove(&self, i: usize) {
        self.edit_queue(|q| {
            q.remove(i);
        });
    }

    pub fn move_entry(&self, from: usize, to: usize) {
        self.edit_queue(|q| q.move_entry(from, to));
    }

    pub fn clear(&self) {
        self.stop();
        self.edit_queue(Queue::clear);
        self.emit(Event::Track(None));
    }

    pub fn set_shuffle(&self, on: bool) {
        self.edit_queue(|q| q.set_shuffle(on));
        self.emit(Event::Track(lock(&self.0.shared).queue.current()));
    }

    /// Whether playbin already holds the next file for a gapless switch.
    #[doc(hidden)]
    pub fn next_handed_over(&self) -> bool {
        lock(&self.0.shared).pending.is_some()
    }

    pub fn shuffle(&self) -> bool {
        lock(&self.0.shared).queue.is_shuffled()
    }

    pub fn set_repeat(&self, r: Repeat) {
        lock(&self.0.shared).queue.set_repeat(r);
        self.emit(Event::Queue);
    }

    pub fn repeat(&self) -> Repeat {
        lock(&self.0.shared).queue.repeat()
    }

    // ---- transport ----

    /// Load entry `i` and play it (or pause on it, seeking to `at`).
    fn start(&self, i: usize, play: bool, at: Option<Duration>) {
        let Some(playbin) = self.playbin() else {
            return;
        };
        self.0.resume_at.set(None);
        let (path, was_pending) = {
            let mut s = lock(&self.0.shared);
            s.queue.set_current(i);
            let was_pending = s.pending.take().is_some();
            s.hold = at.is_some_and(|d| !d.is_zero());
            (s.queue.get(i).map(|t| t.path.clone()), was_pending)
        };
        let Some(u) = path.as_deref().and_then(uri) else {
            return;
        };
        let playbin = if was_pending {
            // playbin3 has the next file queued. Tearing it down now can
            // deadlock inside GStreamer (a streaming thread's probe and the
            // state change take two locks in opposite orders), so retire
            // this pipeline off the main thread and start a fresh one.
            if let Err(e) = self.build_pipeline() {
                self.emit(Event::Error(e.to_string()));
                return;
            }
            match self.playbin() {
                Some(p) => p,
                None => return,
            }
        } else {
            let _ = playbin.set_state(gst::State::Ready);
            playbin
        };
        playbin.set_property("uri", &u);
        self.0.loading.set(true);
        let at = at.filter(|d| !d.is_zero());
        self.0.pending_seek.set(at);
        self.0.play_after_seek.set(play && at.is_some());
        let target = if play && at.is_none() {
            gst::State::Playing
        } else {
            gst::State::Paused
        };
        if let Err(e) = playbin.set_state(target) {
            self.emit(Event::Error(format!("Could not start playback: {e}")));
            self.set_state(PlayState::Stopped);
            return;
        }
        self.emit(Event::Track(Some(i)));
        self.set_state(if play {
            PlayState::Playing
        } else {
            PlayState::Paused
        });
        self.sample_signal_path();
    }

    pub fn play_index(&self, i: usize) {
        self.start(i, true, None);
    }

    /// Load a queue stopped at `index`, to resume from `position` when
    /// Play is pressed (as after a restart). Opens no device.
    pub fn restore(&self, tracks: Vec<Track>, index: usize, position: Duration) {
        self.stop();
        self.edit_queue(|q| q.set(tracks, index));
        // Bind first: a guard in an `if let` scrutinee lives through the
        // block, and `start` takes the lock again.
        let current = lock(&self.0.shared).queue.current();
        self.0.resume_at.set(current.map(|_| position));
        self.emit(Event::Track(current));
    }

    pub fn play(&self) {
        match self.state() {
            PlayState::Playing => {}
            PlayState::Paused => {
                if let Some(pb) = self.playbin()
                    && pb.set_state(gst::State::Playing).is_ok()
                {
                    self.set_state(PlayState::Playing);
                }
            }
            PlayState::Stopped => {
                let cur = lock(&self.0.shared).queue.current();
                if let Some(i) = cur {
                    let at = self.0.resume_at.take();
                    self.start(i, true, at);
                }
            }
        }
    }

    pub fn pause(&self) {
        self.0.play_after_seek.set(false);
        if self.state() == PlayState::Playing
            && let Some(pb) = self.playbin()
            && pb.set_state(gst::State::Paused).is_ok()
        {
            self.set_state(PlayState::Paused);
        }
    }

    pub fn toggle(&self) {
        if self.state() == PlayState::Playing {
            self.pause();
        } else {
            self.play();
        }
    }

    pub fn stop(&self) {
        let was_pending = {
            let mut s = lock(&self.0.shared);
            s.hold = false;
            s.pending.take().is_some()
        };
        if was_pending {
            // See `start`: don't tear down with a handover queued.
            if let Err(e) = self.build_pipeline() {
                self.emit(Event::Error(e.to_string()));
            }
        } else if let Some(pb) = self.playbin() {
            let _ = pb.set_state(gst::State::Null);
        }
        self.0.pending_seek.set(None);
        self.0.seek_in_flight.set(false);
        self.0.loading.set(false);
        self.0.resume_at.set(None);
        self.set_state(PlayState::Stopped);
    }

    pub fn next(&self) {
        let next = lock(&self.0.shared).queue.next_manual();
        if let Some(i) = next {
            let play = self.state() != PlayState::Paused;
            self.start(i, play, None);
        }
    }

    /// Restart the track if it has played a while, else go back one.
    pub fn previous(&self) {
        let played = self.position().unwrap_or_default();
        let prev = lock(&self.0.shared).queue.previous();
        match prev {
            Some(i) if played < Duration::from_secs(3) => {
                let play = self.state() != PlayState::Paused;
                self.start(i, play, None);
            }
            _ => self.seek(Duration::ZERO),
        }
    }

    pub fn seek(&self, to: Duration) {
        if self.state() == PlayState::Stopped {
            if self.0.resume_at.get().is_some() {
                self.0.resume_at.set(Some(to));
            }
            return;
        }
        if self.0.pending_seek.get().is_some() {
            self.0.pending_seek.set(Some(to));
            return;
        }
        // Once about-to-finish has handed playbin3 the next file, a seek
        // lands in that file instead. Reload the current one at the target;
        // only this transition loses gaplessness.
        let (pending, current) = {
            let s = lock(&self.0.shared);
            (s.pending.is_some(), s.queue.current())
        };
        if pending && let Some(i) = current {
            let play = self.state() == PlayState::Playing;
            self.start(i, play, Some(to));
            return;
        }
        if let Some(pb) = self.playbin() {
            let _ = pb.seek_simple(
                gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
                gst::ClockTime::from_nseconds(to.as_nanos() as u64),
            );
        }
    }

    pub fn position(&self) -> Option<Duration> {
        if self.state() == PlayState::Stopped {
            return self.0.resume_at.get();
        }
        // While restoring, report where we're about to be.
        if let Some(at) = self.0.pending_seek.get() {
            return Some(at);
        }
        self.playbin()?
            .query_position::<gst::ClockTime>()
            .map(|t| Duration::from_nanos(t.nseconds()))
    }

    /// Start or stop copying audio for [`Engine::spectrum_window`]. Off by
    /// default; it costs a little while on.
    pub fn set_spectrum_enabled(&self, on: bool) {
        self.0.spectrum.set_enabled(on);
    }

    /// The last `n` samples heard (mono, -1 to 1) and their sample rate, for
    /// a spectrum: see [`crate::spectrum::spectrum`]. `None` while stopped or
    /// until enough has played since the tap was enabled.
    pub fn spectrum_window(&self, n: usize) -> Option<(Vec<f32>, u32)> {
        if self.state() == PlayState::Stopped {
            return None;
        }
        self.0.spectrum.window(self.position()?, n)
    }

    pub fn duration(&self) -> Option<Duration> {
        self.playbin()?
            .query_duration::<gst::ClockTime>()
            .map(|t| Duration::from_nanos(t.nseconds()))
    }

    // ---- volume and output ----

    /// Volume 0–1 on a perceptual (cubic) scale. Ignored in bit-perfect
    /// modes, where the stream is never scaled.
    pub fn set_volume(&self, v: f64) {
        self.0.volume.set(v.clamp(0.0, 1.0));
        self.apply_volume();
    }

    pub fn volume(&self) -> f64 {
        self.0.volume.get()
    }

    fn apply_volume(&self) {
        let Some(pb) = self.playbin() else { return };
        let v = if self.0.output.borrow().is_bit_perfect() {
            1.0
        } else {
            self.0.volume.get()
        };
        if let Some(sv) = pb.dynamic_cast_ref::<gst_audio::StreamVolume>() {
            sv.set_volume(gst_audio::StreamVolumeFormat::Cubic, v);
        }
    }

    /// Switch output or ReplayGain, carrying on from the same place.
    pub fn set_output(&self, output: Output, replaygain: ReplayGain) -> Result<()> {
        let state = self.state();
        let position = self.position();
        self.0.output.replace(output);
        self.0.replaygain.set(replaygain);
        self.build_pipeline()?;
        self.0.state.set(PlayState::Stopped);
        let current = lock(&self.0.shared).queue.current();
        if state != PlayState::Stopped
            && let Some(i) = current
        {
            self.start(i, state == PlayState::Playing, position);
        } else {
            self.emit(Event::State(PlayState::Stopped));
        }
        Ok(())
    }

    /// Undo pre-emphasis on tracks tagged with it. Takes effect at once,
    /// mid-track, so the two can be compared.
    pub fn set_deemphasis(&self, on: bool) {
        self.0.deemphasis.set_enabled(on);
        // Re-measure so the signal path shows the change.
        if self.state() != PlayState::Stopped {
            self.sample_signal_path();
        }
    }

    pub fn deemphasis(&self) -> bool {
        self.0.deemphasis.enabled()
    }

    /// Whether the current output applies the equalizer (see
    /// [`Output::allows_equalizer`]).
    pub fn equalizer_available(&self) -> bool {
        self.0.output.borrow().allows_equalizer()
    }

    /// Get the current equalizer configuration.
    pub fn equalizer(&self) -> Option<Equalizer> {
        self.0.equalizer.borrow().clone()
    }

    /// Set the equalizer configuration. Rebuilds the pipeline if the output
    /// mode is standard (not bit-perfect), since the equalizer is only in
    /// the standard mode chain. In bit-perfect modes this is a no-op.
    pub fn set_equalizer(&self, eq: Option<Equalizer>) -> Result<()> {
        let available = self.equalizer_available();
        let was_enabled = self
            .0
            .equalizer
            .borrow()
            .as_ref()
            .map(|e| e.enabled)
            .unwrap_or(false);
        let will_be_enabled = eq.as_ref().map(|e| e.enabled).unwrap_or(false);

        self.0.equalizer.replace(eq);

        // Only rebuild pipeline if equalizer enable state changed AND we're in standard mode
        if available && was_enabled != will_be_enabled {
            self.rebuild_in_place()?;
        } else if available && will_be_enabled {
            // Equalizer stays enabled but bands changed: update live
            if let Some(pipeline) = self.0.pipeline.borrow().as_ref() {
                // Find the equalizer element in the sink bin
                if let Some(eq_elem) = pipeline.sink_bin.by_name(crate::equalizer::ELEMENT_NAME)
                    && let Some(ref eq) = *self.0.equalizer.borrow()
                {
                    eq.configure_element(&eq_elem)?;
                }
            }
            self.resample_signal_path();
        }
        Ok(())
    }

    /// Re-measure the signal path while playing, so it shows a settings
    /// change. Repeated calls in quick succession measure once.
    fn resample_signal_path(&self) {
        if self.state() != PlayState::Stopped {
            self.sample_signal_path();
        }
    }

    /// Update a single band's gain live (without rebuilding pipeline).
    pub fn set_equalizer_band_gain(&self, index: usize, gain: f64) {
        {
            let mut guard = self.0.equalizer.borrow_mut();
            let eq = guard.get_or_insert_with(Equalizer::new);
            eq.set_band_gain(index, gain);
            if let Some(pipeline) = self.0.pipeline.borrow().as_ref()
                && let Some(eq_elem) = pipeline.sink_bin.by_name(crate::equalizer::ELEMENT_NAME)
            {
                eq.update_band_gain(&eq_elem, index, gain);
            }
        }
        // The preset may have become Custom.
        self.resample_signal_path();
    }

    /// Update a single band's frequency live.
    pub fn set_equalizer_band_frequency(&self, index: usize, frequency: f64) {
        {
            let mut guard = self.0.equalizer.borrow_mut();
            let eq = guard.get_or_insert_with(Equalizer::new);
            eq.set_band_frequency(index, frequency);
            if let Some(pipeline) = self.0.pipeline.borrow().as_ref()
                && let Some(eq_elem) = pipeline.sink_bin.by_name(crate::equalizer::ELEMENT_NAME)
            {
                eq.update_band_frequency(&eq_elem, index);
            }
        }
        self.resample_signal_path();
    }

    /// Enable or disable the equalizer.
    pub fn set_equalizer_enabled(&self, enabled: bool) -> Result<()> {
        // Change a copy: set_equalizer compares it with the stored state to
        // decide whether the pipeline needs the element added or removed.
        let mut eq = self.0.equalizer.borrow().clone().unwrap_or_default();
        if eq.enabled == enabled {
            return Ok(());
        }
        eq.enabled = enabled;
        self.set_equalizer(Some(eq))
    }

    /// Rebuild the pipeline and carry on from the same place. The position
    /// is read first: the new pipeline has none.
    fn rebuild_in_place(&self) -> Result<()> {
        let state = self.state();
        let position = self.position();
        self.build_pipeline()?;
        self.0.state.set(PlayState::Stopped);
        let current = lock(&self.0.shared).queue.current();
        if state != PlayState::Stopped
            && let Some(i) = current
        {
            self.start(i, state == PlayState::Playing, position);
        } else {
            self.emit(Event::State(PlayState::Stopped));
        }
        Ok(())
    }

    /// The analog character settings.
    pub fn analog(&self) -> Analog {
        self.0.analog.get()
    }

    /// Change the analog character. Character and drive apply live;
    /// switching it on or off rebuilds the pipeline (standard mode only),
    /// so the float conversion it needs is only there while it is used.
    pub fn set_analog(&self, a: Analog) -> Result<()> {
        let was_enabled = self.0.analog.get().enabled;
        self.0.analog.set(a);
        if self.equalizer_available() && was_enabled != a.enabled {
            self.rebuild_in_place()?;
        } else if self.state() != PlayState::Stopped {
            self.sample_signal_path();
        }
        Ok(())
    }

    pub fn equalizer_enabled(&self) -> bool {
        self.0
            .equalizer
            .borrow()
            .as_ref()
            .map(|e| e.enabled)
            .unwrap_or(false)
    }

    // ---- signal path ----

    pub fn signal_path(&self) -> SignalPath {
        let pipeline = self.0.pipeline.borrow();
        let Some(p) = pipeline.as_ref() else {
            return SignalPath {
                source: None,
                sink: None,
                hardware: None,
                verdict: None,
            };
        };
        let source = pad_format(&p.input, "sink");
        let sink = pad_format(&p.sink, "sink");
        let hardware = match &*self.0.output.borrow() {
            Output::Alsa { device } => alsa::resolve(device)
                .and_then(|(c, d)| alsa::hw_params(c, d))
                .map(|hw| (device.clone(), hw.format)),
            _ => alsa::open_playback_streams()
                .into_iter()
                .next()
                .map(|(dev, hw)| (format!("{} ({})", dev.hw_name(), dev.card_name), hw.format)),
        };
        let mut verdict = match (&source, &hardware) {
            (Some(s), Some((_, h))) => Some(format::assess(s, h)),
            _ => None,
        };
        // DSD decodes to float PCM: say so, rather than "lossy source".
        let dsd = self.current().is_some_and(|(_, t)| {
            t.path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("dsf") || e.eq_ignore_ascii_case("dff"))
        });
        if dsd && let (Some(Verdict::Converted(c)), Some(s)) = (&mut verdict, &source) {
            for x in c.iter_mut() {
                if *x == format::Conversion::FloatSource {
                    *x = format::Conversion::DsdToPcm { rate: s.rate };
                }
            }
        }
        // The user's choices lead, in pipeline order: analog, then EQ.
        if p.sink_bin.by_name(crate::equalizer::ELEMENT_NAME).is_some() {
            let preset = self
                .0
                .equalizer
                .borrow()
                .as_ref()
                .map_or("Custom", |e| e.preset.name());
            let eq = format::Conversion::Equalized { preset };
            match &mut verdict {
                Some(Verdict::Converted(c)) => c.insert(0, eq),
                v => *v = Some(Verdict::Converted(vec![eq])),
            }
        }
        if self.0.analog.applied() {
            let character = self.0.analog.get().character.name();
            match &mut verdict {
                Some(Verdict::Converted(c)) => {
                    c.insert(0, format::Conversion::Analog { character });
                }
                v => {
                    *v = Some(Verdict::Converted(vec![format::Conversion::Analog {
                        character,
                    }]))
                }
            }
        }
        if self.0.deemphasis.applied() {
            match &mut verdict {
                Some(Verdict::Converted(c)) => c.push(format::Conversion::Deemphasised),
                v => *v = Some(Verdict::Converted(vec![format::Conversion::Deemphasised])),
            }
        }
        SignalPath {
            source,
            sink,
            hardware,
            verdict,
        }
    }

    /// Measure the signal path once the new track has settled, and again a
    /// little later in case the device switched rate late.
    fn sample_signal_path(&self) {
        let serial = self.0.track_serial.get() + 1;
        self.0.track_serial.set(serial);
        for delay in [400, 1500] {
            let weak: Weak<Inner> = Rc::downgrade(&self.0);
            // On the thread-default context, like the bus watch.
            glib::MainContext::ref_thread_default().spawn_local(async move {
                glib::timeout_future(Duration::from_millis(delay)).await;
                if let Some(inner) = weak.upgrade()
                    && inner.track_serial.get() == serial
                {
                    let e = Engine(inner);
                    if e.state() != PlayState::Stopped {
                        let path = e.signal_path();
                        if path.source.is_some() {
                            e.emit(Event::SignalPath(path));
                        }
                    }
                }
            });
        }
    }

    // ---- bus ----

    fn on_message(&self, msg: &gst::Message) {
        use gst::MessageView;
        match msg.view() {
            MessageView::StreamStart(_) => {
                // The first stream-start after `start` is the track we just
                // loaded, even if a short file already handed over the next.
                // (playbin3's current-uri can name the queued next file by
                // then, so it can't be used to tell.)
                if self.0.loading.replace(false) {
                    return;
                }
                let advanced = {
                    let mut s = lock(&self.0.shared);
                    let next = s.pending.take();
                    if let Some(i) = next {
                        s.queue.set_current(i);
                    }
                    next
                };
                if let Some(i) = advanced {
                    self.emit(Event::Track(Some(i)));
                    self.sample_signal_path();
                }
            }
            MessageView::AsyncDone(_) => {
                if self.0.seek_in_flight.replace(false) {
                    // The start-position seek is done: hand-overs may resume.
                    // If about-to-finish was skipped meanwhile, playbin3 emits
                    // it again as the file drains after the seek; failing
                    // that, EOS moves on.
                    lock(&self.0.shared).hold = false;
                }
                if let Some(at) = self.0.pending_seek.take() {
                    if let Some(pb) = self.playbin() {
                        let _ = pb.seek_simple(
                            gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
                            gst::ClockTime::from_nseconds(at.as_nanos() as u64),
                        );
                    }
                    self.0.seek_in_flight.set(true);
                    if self.0.play_after_seek.replace(false)
                        && self.state() == PlayState::Playing
                        && let Some(pb) = self.playbin()
                    {
                        let _ = pb.set_state(gst::State::Playing);
                    }
                }
            }
            MessageView::Eos(_) => {
                // Normally the next file was handed over gaplessly and there
                // is no EOS until the queue ends. If something came up since
                // (tracks added at the last moment, a held hand-over), go on.
                let next = {
                    let mut s = lock(&self.0.shared);
                    s.hold = false;
                    s.queue.next_auto()
                };
                if let Some(i) = next {
                    self.start(i, true, None);
                    return;
                }
                if let Some(pb) = self.playbin() {
                    let _ = pb.set_state(gst::State::Ready);
                }
                self.set_state(PlayState::Stopped);
                self.emit(Event::Ended);
            }
            MessageView::Error(e) => {
                let err = e.error();
                let text = err.to_string();
                // Match the error code, not the message: GStreamer translates
                // the message. alsasink raises RESOURCE/BUSY on EBUSY.
                let hint = if err.matches(gst::ResourceError::Busy) {
                    " — another program (usually PipeWire) holds the device"
                } else {
                    ""
                };
                if let Some(pb) = self.playbin() {
                    let _ = pb.set_state(gst::State::Null);
                }
                self.0.pending_seek.set(None);
                self.set_state(PlayState::Stopped);
                self.emit(Event::Error(format!("{text}{hint}")));
            }
            _ => {}
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(p) = self.pipeline.get_mut().take() {
            retire(p);
        }
    }
}

/// Stop a pipeline that's being replaced, on another thread. Normally this
/// takes milliseconds and we wait for it, so an exclusive device is free
/// before the next pipeline opens it. If GStreamer deadlocks in teardown
/// (see `Engine::start`), only that thread is stuck: give up waiting after
/// a second. Sinks stop first, so the device has been released by then.
fn retire(p: Pipeline) {
    let Pipeline {
        playbin, _watch, ..
    } = p;
    drop(_watch);
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("kyumus-retire".into())
        .spawn(move || {
            let _ = playbin.set_state(gst::State::Null);
            let _ = tx.send(());
        });
    if spawned.is_ok() && rx.recv_timeout(std::time::Duration::from_secs(1)).is_err() {
        eprintln!("kyumus: an old playback pipeline is stuck shutting down; continuing without it");
    }
}

impl Engine {
    /// Whether a sink element for `output` can be created at all.
    pub fn output_available(output: &Output) -> bool {
        crate::init().is_ok()
            && gst::ElementFactory::find(match output {
                Output::System => "autoaudiosink",
                Output::PipeWire => "pipewiresink",
                Output::Alsa { .. } => "alsasink",
                Output::Null => "fakesink",
            })
            .is_some()
    }

    /// Repeat mode helper for UIs cycling Off → All → One.
    pub fn cycle_repeat(&self) -> Repeat {
        let next = match self.repeat() {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        };
        self.set_repeat(next);
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Which optional stages the current output bin holds.
    fn stages(e: &Engine) -> (bool, bool) {
        let p = e.0.pipeline.borrow();
        let bin = &p.as_ref().unwrap().sink_bin;
        (
            bin.by_name(crate::equalizer::ELEMENT_NAME).is_some(),
            bin.by_name(analog::ELEMENT_NAME).is_some(),
        )
    }

    #[test]
    fn switches_add_and_remove_stages_in_either_order() {
        // The bus watch needs a thread-default main context. Nothing plays,
        // so no device is opened.
        let ctx = glib::MainContext::new();
        ctx.with_thread_default(|| {
            let e = Engine::new(Output::System, ReplayGain::Off).unwrap();
            let analog = |on: bool| Analog {
                enabled: on,
                ..Analog::default()
            };
            assert_eq!(stages(&e), (false, false));

            // Equalizer, off and on again: the second time it already has
            // a configuration, which used to leave the pipeline unchanged.
            e.set_equalizer_enabled(true).unwrap();
            assert_eq!(stages(&e), (true, false));
            e.set_equalizer_enabled(false).unwrap();
            assert_eq!(stages(&e), (false, false));
            e.set_equalizer_enabled(true).unwrap();
            assert_eq!(stages(&e), (true, false));
            e.set_equalizer_enabled(false).unwrap();

            // Analog first, then the equalizer.
            e.set_analog(analog(true)).unwrap();
            assert_eq!(stages(&e), (false, true));
            e.set_equalizer_enabled(true).unwrap();
            assert_eq!(stages(&e), (true, true));
            e.set_analog(analog(false)).unwrap();
            assert_eq!(stages(&e), (true, false));
            e.set_equalizer_enabled(false).unwrap();
            assert_eq!(stages(&e), (false, false));
        })
        .unwrap();
    }
}
