//! The engine end to end on a silent sink: gapless hand-over between files
//! at different sample rates, queue edits while playing, and restore.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use kyumus_player::gst::glib;
use kyumus_player::{Engine, Event, Output, PlayState, ReplayGain, Track, testsignal};

fn tones(dir: &std::path::Path, rates: &[(u32, u32)]) -> Vec<Track> {
    rates
        .iter()
        .enumerate()
        .map(|(i, (rate, depth))| {
            let path: PathBuf = dir.join(format!("{i:02}-{rate}.flac"));
            testsignal::write_flac(&path, *rate, *depth, 1).unwrap();
            Track {
                id: i as i64 + 1,
                path,
            }
        })
        .collect()
}

/// Run the main loop until `done` returns true or `limit` passes.
fn run_until(limit: Duration, done: impl Fn() -> bool) {
    let ctx = glib::MainContext::ref_thread_default();
    let start = Instant::now();
    while !done() && start.elapsed() < limit {
        ctx.iteration(false);
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Tests run on parallel threads: give each its own main context.
fn isolated(test: impl FnOnce()) {
    let ctx = glib::MainContext::new();
    ctx.with_thread_default(test).unwrap();
}

#[test]
fn plays_a_queue_gaplessly_then_restores() {
    isolated(plays_a_queue_gaplessly_then_restores_);
}

fn plays_a_queue_gaplessly_then_restores_() {
    let tmp = tempfile::tempdir().unwrap();
    let tracks = tones(tmp.path(), &[(44_100, 16), (96_000, 24), (48_000, 24)]);

    let engine = Engine::new(Output::Null, ReplayGain::Off).unwrap();
    let events: Rc<RefCell<Vec<String>>> = Rc::default();
    let log = events.clone();
    engine.connect(move |e| {
        let s = match e {
            Event::Track(i) => format!("track {i:?}"),
            Event::Ended => "ended".into(),
            Event::Error(m) => format!("error {m}"),
            Event::State(s) => format!("{s:?}"),
            _ => return,
        };
        log.borrow_mut().push(s);
    });

    let start = Instant::now();
    engine.play_tracks(tracks[..2].to_vec(), 0);
    // Queue the third while the first plays: it must be picked up.
    engine.append(vec![tracks[2].clone()]);
    run_until(Duration::from_secs(10), || {
        events
            .borrow()
            .iter()
            .any(|e| e == "ended" || e.starts_with("error"))
    });
    let took = start.elapsed();
    assert_eq!(
        *events.borrow(),
        [
            "track Some(0)",
            "Playing",
            "track Some(1)",
            "track Some(2)",
            "Stopped",
            "ended"
        ]
    );
    // The event order shows playbin was started once and handed each next
    // file over without stopping. Timing is only a loose sanity check.
    assert!(took < Duration::from_secs(6), "took {took:?}");

    // Restore part-way into the second track: nothing opens until Play.
    events.borrow_mut().clear();
    engine.restore(tracks.clone(), 1, Duration::from_millis(500));
    assert_eq!(engine.state(), PlayState::Stopped);
    assert_eq!(engine.current().map(|(i, _)| i), Some(1));
    assert_eq!(engine.position(), Some(Duration::from_millis(500)));
    engine.play();
    run_until(Duration::from_secs(3), || {
        engine
            .position()
            .is_some_and(|p| p >= Duration::from_millis(650))
    });
    assert_eq!(engine.state(), PlayState::Playing);
    let pos = engine.position().unwrap();
    assert!(
        (Duration::from_millis(650)..Duration::from_millis(900)).contains(&pos),
        "{pos:?}"
    );
    engine.stop();
}

/// playbin3 applies a seek made after `about-to-finish` to the *next* file.
/// The engine must reload the current one instead, so no track is cut short.
#[test]
fn seek_after_handover_plays_every_track_in_full() {
    isolated(seek_after_handover_plays_every_track_in_full_);
}

fn seek_after_handover_plays_every_track_in_full_() {
    let tmp = tempfile::tempdir().unwrap();
    let tracks = tones(tmp.path(), &[(44_100, 16), (48_000, 24), (96_000, 24)]);
    let engine = Engine::new(Output::Null, ReplayGain::Off).unwrap();
    let starts: Rc<RefCell<Vec<(usize, Instant)>>> = Rc::default();
    let ended = Rc::new(std::cell::Cell::new(false));
    let errors: Rc<RefCell<Vec<String>>> = Rc::default();
    {
        let starts = starts.clone();
        let ended = ended.clone();
        let errors = errors.clone();
        engine.connect(move |e| match e {
            Event::Track(Some(i)) => starts.borrow_mut().push((*i, Instant::now())),
            Event::Ended => ended.set(true),
            Event::Error(m) => {
                errors.borrow_mut().push(m.clone());
                ended.set(true);
            }
            _ => {}
        });
    }
    engine.play_tracks(tracks, 0);
    run_until(Duration::from_secs(2), || engine.next_handed_over());
    assert!(engine.next_handed_over());
    engine.seek(Duration::from_millis(500));
    run_until(Duration::from_secs(10), || ended.get());

    let starts = starts.borrow();
    let order: Vec<usize> = starts.iter().map(|(i, _)| *i).collect();
    assert_eq!(
        order,
        [0, 0, 1, 2],
        "reload of 0, then each track once; errors: {:?}",
        errors.borrow()
    );
    let t1 = starts[2].1;
    let t2 = starts[3].1;
    let played = t2 - t1;
    assert!(
        played > Duration::from_millis(800),
        "track 1 cut short: {played:?}"
    );
}

/// A 4 s tone, tagged `PREEMPHASIS=1` the way the CD ripper writes it.
fn preemphasised(path: &std::path::Path) {
    use kyumus_player::gst::{self, prelude::*};
    kyumus_player::gst::init().unwrap();
    let pipeline = gst::parse::launch(&format!(
        "audiotestsrc num-buffers=172 samplesperbuffer=1024 volume=0.01 \
         ! audio/x-raw,format=S16LE,rate=44100,channels=2 \
         ! flacenc name=enc ! filesink location=\"{}\"",
        path.display()
    ))
    .unwrap()
    .downcast::<gst::Pipeline>()
    .unwrap();
    let enc = pipeline.by_name("enc").unwrap();
    enc.dynamic_cast_ref::<gst::TagSetter>()
        .unwrap()
        .add_tag::<gst::tags::ExtendedComment>(&"PREEMPHASIS=1", gst::TagMergeMode::Append);
    pipeline.set_state(gst::State::Playing).unwrap();
    let bus = pipeline.bus().unwrap();
    bus.timed_pop_filtered(
        gst::ClockTime::from_seconds(10),
        &[gst::MessageType::Eos, gst::MessageType::Error],
    );
    pipeline.set_state(gst::State::Null).unwrap();
}

/// Tagged tracks are de-emphasised while the option is on, and the signal
/// path says so; switching it off mid-track takes effect at once.
#[test]
fn deemphasis_follows_the_tag_and_the_switch() {
    isolated(deemphasis_follows_the_tag_and_the_switch_);
}

fn deemphasis_follows_the_tag_and_the_switch_() {
    use kyumus_player::{Conversion, Verdict};
    let tmp = tempfile::tempdir().unwrap();
    let tagged = tmp.path().join("tagged.flac");
    preemphasised(&tagged);
    let plain = tmp.path().join("plain.flac");
    testsignal::write_flac(&plain, 44_100, 16, 3).unwrap();
    let plain = Track { id: 2, path: plain };

    let engine = Engine::new(Output::Null, ReplayGain::Off).unwrap();
    engine.set_deemphasis(true);
    let paths: Rc<RefCell<Vec<Option<Verdict>>>> = Rc::default();
    {
        let paths = paths.clone();
        engine.connect(move |e| {
            if let Event::SignalPath(p) = e {
                paths.borrow_mut().push(p.verdict.clone());
            }
        });
    }
    let deemphasised = |v: &Option<Verdict>| matches!(v, Some(Verdict::Converted(c)) if c.contains(&Conversion::Deemphasised));
    let wait_for = |n: usize| {
        run_until(Duration::from_secs(5), || paths.borrow().len() >= n);
        assert!(paths.borrow().len() >= n, "no signal path measured");
    };

    engine.play_tracks(
        vec![Track {
            id: 1,
            path: tagged,
        }],
        0,
    );
    wait_for(2);
    assert!(
        paths.borrow().iter().all(deemphasised),
        "{:?}",
        paths.borrow()
    );

    // Off mid-track: the next measurement shows the plain signal.
    paths.borrow_mut().clear();
    engine.set_deemphasis(false);
    wait_for(2);
    assert!(
        !paths.borrow().iter().any(deemphasised),
        "{:?}",
        paths.borrow()
    );

    // An untagged track is never touched, even with the option on.
    engine.stop();
    engine.set_deemphasis(true);
    paths.borrow_mut().clear();
    engine.play_tracks(vec![plain], 0);
    wait_for(2);
    assert!(
        !paths.borrow().iter().any(deemphasised),
        "{:?}",
        paths.borrow()
    );
    engine.stop();
}

#[test]
fn spectrum_shows_the_tone_being_played() {
    isolated(spectrum_shows_the_tone_being_played_);
}

fn spectrum_shows_the_tone_being_played_() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("tone.flac");
    // 440 Hz at about -50 dBFS.
    testsignal::write_flac(&path, 96_000, 24, 3).unwrap();
    let engine = Engine::new(Output::Null, ReplayGain::Off).unwrap();
    // Off by default: nothing is copied.
    engine.play_tracks(vec![Track { id: 1, path }], 0);
    run_until(Duration::from_secs(5), || {
        engine
            .position()
            .is_some_and(|p| p > Duration::from_millis(300))
    });
    assert!(engine.spectrum_window(8192).is_none());

    engine.set_spectrum_enabled(true);
    let n = 8192;
    run_until(Duration::from_secs(5), || {
        engine.spectrum_window(n).is_some()
    });
    let (samples, rate) = engine.spectrum_window(n).expect("a window while playing");
    assert_eq!(rate, 96_000);
    let db = kyumus_player::spectrum::spectrum(&samples);
    let (peak, level) = db
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .unwrap();
    let hz = peak as f32 * rate as f32 / n as f32;
    assert!((hz - 440.0).abs() < 15.0, "peak at {hz} Hz");
    assert!((-54.0..-48.0).contains(level), "peak level {level} dB");
    engine.stop();
}
