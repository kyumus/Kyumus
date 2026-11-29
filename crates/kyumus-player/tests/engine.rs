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
