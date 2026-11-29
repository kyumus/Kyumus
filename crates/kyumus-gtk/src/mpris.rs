//! Media keys and desktop media controls, over MPRIS.

use std::rc::Rc;
use std::time::Duration;

use adw::glib;
use adw::prelude::*;
use kyumus_player::{Event, PlayState, Repeat};
use mpris_server::{LoopStatus, Metadata, PlaybackStatus, Player, Time, TrackId};

use crate::covers::covers;
use crate::playback::Playback;

pub fn start(player: Playback, window: adw::ApplicationWindow, app_id: &'static str) {
    glib::spawn_future_local(async move {
        let built = Player::builder("Kyumus")
            .identity("Kyumus")
            .desktop_entry(app_id)
            .can_play(true)
            .can_pause(true)
            .can_go_next(true)
            .can_go_previous(true)
            .can_seek(true)
            .can_control(true)
            .can_raise(true)
            .can_quit(false)
            .build()
            .await;
        let mp = match built {
            Ok(p) => Rc::new(p),
            Err(e) => {
                crate::diag::warn(&format!("MPRIS unavailable: {e}"));
                return;
            }
        };

        let p = player.clone();
        mp.connect_play_pause(move |_| p.engine().toggle());
        let p = player.clone();
        mp.connect_play(move |_| p.engine().play());
        let p = player.clone();
        mp.connect_pause(move |_| p.engine().pause());
        let p = player.clone();
        mp.connect_stop(move |_| p.engine().stop());
        let p = player.clone();
        mp.connect_next(move |_| p.engine().next());
        let p = player.clone();
        mp.connect_previous(move |_| p.engine().previous());
        let p = player.clone();
        mp.connect_seek(move |_, offset| {
            let e = p.engine();
            let now = e.position().unwrap_or_default().as_micros() as i64;
            let to = (now + offset.as_micros()).max(0);
            e.seek(Duration::from_micros(to as u64));
        });
        let p = player.clone();
        mp.connect_set_position(move |_, id, at| {
            if p.current().is_some_and(|(_, t)| *id == track_id(t.id)) {
                p.engine()
                    .seek(Duration::from_micros(at.as_micros().max(0) as u64));
            }
        });
        let p = player.clone();
        mp.connect_set_shuffle(move |_, on| p.engine().set_shuffle(on));
        let p = player.clone();
        mp.connect_set_loop_status(move |_, s| {
            p.set_repeat(match s {
                LoopStatus::None => Repeat::Off,
                LoopStatus::Track => Repeat::One,
                LoopStatus::Playlist => Repeat::All,
            })
        });
        let p = player.clone();
        mp.connect_set_volume(move |_, v| p.set_volume(v));
        let w = window.clone();
        mp.connect_raise(move |_| w.present());

        // Mirror our state.
        let weak = Rc::downgrade(&mp);
        let p = player.clone();
        let update = move |e: &Event| {
            let Some(mp) = weak.upgrade() else {
                return false;
            };
            let p = p.clone();
            let e = e.clone();
            glib::spawn_future_local(async move {
                let _ = match e {
                    Event::State(s) => mp.set_playback_status(status(s)).await,
                    Event::Ended => mp.set_playback_status(PlaybackStatus::Stopped).await,
                    Event::Track(_) => {
                        mp.set_position(position(&p));
                        mp.set_metadata(metadata(&p)).await
                    }
                    Event::Queue => {
                        let e = p.engine();
                        let _ = mp.set_shuffle(e.shuffle()).await;
                        mp.set_loop_status(match e.repeat() {
                            Repeat::Off => LoopStatus::None,
                            Repeat::One => LoopStatus::Track,
                            Repeat::All => LoopStatus::Playlist,
                        })
                        .await
                    }
                    _ => Ok(()),
                };
            });
            true
        };
        update(&Event::Track(None));
        update(&Event::Queue);
        update(&Event::State(player.engine().state()));
        player.connect(update);

        // Position is polled by clients; keep it fresh, and announce jumps.
        let weak = Rc::downgrade(&mp);
        let p = player.clone();
        let mut last: Option<(Duration, std::time::Instant)> = None;
        glib::timeout_add_local(Duration::from_millis(500), move || {
            let Some(mp) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let now = p.engine().position().unwrap_or_default();
            mp.set_position(Time::from_micros(now.as_micros() as i64));
            let playing = p.engine().state() == PlayState::Playing;
            if let Some((was, at)) = last {
                let expected = if playing { was + at.elapsed() } else { was };
                let drift = now.as_millis() as i64 - expected.as_millis() as i64;
                if drift.abs() > 1500 {
                    let mp = mp.clone();
                    glib::spawn_future_local(async move {
                        let _ = mp.seeked(Time::from_micros(now.as_micros() as i64)).await;
                    });
                }
            }
            last = Some((now, std::time::Instant::now()));
            glib::ControlFlow::Continue
        });

        mp.run().await;
    });
}

fn status(s: PlayState) -> PlaybackStatus {
    match s {
        PlayState::Playing => PlaybackStatus::Playing,
        PlayState::Paused => PlaybackStatus::Paused,
        PlayState::Stopped => PlaybackStatus::Stopped,
    }
}

fn track_id(id: i64) -> TrackId {
    TrackId::try_from(format!("/net/kyumus/track/{id}")).unwrap_or(TrackId::NO_TRACK)
}

fn position(p: &Playback) -> Time {
    Time::from_micros(p.engine().position().unwrap_or_default().as_micros() as i64)
}

fn metadata(p: &Playback) -> Metadata {
    let Some((_, t)) = p.current() else {
        return Metadata::builder().trackid(TrackId::NO_TRACK).build();
    };
    let mut b = Metadata::builder()
        .trackid(track_id(t.id))
        .title(t.title.clone())
        .artist([t.artist.clone()])
        .album(t.album.clone())
        .album_artist([t.album_artist.clone()])
        .length(Time::from_micros(t.duration_ms as i64 * 1000));
    if let Some(art) = &t.art {
        let file = covers().file(&art.hash, 512);
        if file.exists()
            && let Ok(uri) = glib::filename_to_uri(&file, None)
        {
            b = b.art_url(uri.to_string());
        }
    }
    b.build()
}
