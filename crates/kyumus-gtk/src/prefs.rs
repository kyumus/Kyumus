//! Preferences → Playback: the output mode and device, and loudness
//! normalisation for standard mode. Organise is in `prefs_organise`.

use adw::prelude::*;
use kyumus_player::{Output, ReplayGain, alsa, pipewire};

use crate::ctx::Ctx;
use crate::i18n::tr;

/// One choice in the output list.
struct Choice {
    output: Output,
    title: String,
}

fn choices() -> Vec<Choice> {
    let mut v = vec![
        Choice {
            output: Output::System,
            title: tr("Standard (system)"),
        },
        Choice {
            output: Output::PipeWire,
            title: tr("Rate-matched (PipeWire)"),
        },
    ];
    for d in alsa::playback_devices() {
        v.push(Choice {
            output: Output::Alsa {
                device: d.hw_name(),
            },
            title: crate::i18n::trf(
                "Bit-perfect: {card} ({device})",
                &[("card", &d.card_name), ("device", &d.hw_name())],
            ),
        });
    }
    v
}

pub fn show(ctx: &Ctx, page_name: Option<&str>) {
    let player = ctx.player.clone();
    let settings = player.settings();
    let current = settings.output();
    let mut options = choices();
    // Keep a saved device listed even when it's unplugged.
    if !options.iter().any(|c| c.output == current) {
        options.push(Choice {
            title: crate::i18n::trf("{0} (not connected)", &[("0", &current.id())]),
            output: current.clone(),
        });
    }

    let titles: Vec<&str> = options.iter().map(|c| c.title.as_str()).collect();
    let output_row = adw::ComboRow::builder()
        .title(tr("Mode"))
        .model(&gtk::StringList::new(&titles))
        .selected(
            options
                .iter()
                .position(|c| c.output == current)
                .unwrap_or(0) as u32,
        )
        .build();

    let rg_row = adw::ComboRow::builder()
        .title(tr("ReplayGain"))
        .subtitle(tr("Even out loudness using the files' ReplayGain tags"))
        .model(&gtk::StringList::new(&[
            &tr("Off"),
            &tr("Per track"),
            &tr("Per album"),
        ]))
        .selected(match settings.replaygain() {
            ReplayGain::Off => 0,
            ReplayGain::Track => 1,
            ReplayGain::Album => 2,
        })
        .build();

    let explain = gtk::Label::builder()
        .wrap(true)
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .margin_top(6)
        .build();

    let output_group = adw::PreferencesGroup::builder()
        .title(tr("Output"))
        .description(tr(
            "Bit-perfect mode opens the DAC directly and switches it to each track's \
             sample rate. Other programs can't play sound meanwhile.",
        ))
        .build();
    output_group.add(&output_row);
    output_group.add(&explain);
    let loudness = adw::PreferencesGroup::builder()
        .title(tr("Loudness"))
        .build();
    loudness.add(&rg_row);
    let lyrics_row = adw::SwitchRow::builder()
        .title(tr("Find Lyrics Online"))
        .subtitle(tr("For tracks without lyrics, ask LRCLIB (lrclib.net). \
             It is sent the artist, title, album and length, nothing else."))
        .active(settings.lyrics_online)
        .build();
    {
        let p = player.clone();
        lyrics_row.connect_active_notify(move |r| p.set_lyrics_online(r.is_active()));
    }
    let lyrics_group = adw::PreferencesGroup::builder().title(tr("Lyrics")).build();
    lyrics_group.add(&lyrics_row);

    let page = adw::PreferencesPage::builder()
        .title(tr("Playback"))
        .icon_name("audio-speakers-symbolic")
        .build();
    page.add(&output_group);
    page.add(&loudness);
    page.add(&lyrics_group);
    let dialog = adw::PreferencesDialog::builder()
        .title(tr("Preferences"))
        .search_enabled(false)
        .build();
    dialog.add(&page);
    dialog.add(&crate::prefs_organise::page(ctx));
    dialog.add(&crate::appearance::page(ctx));
    if let Some(name) = page_name {
        dialog.set_visible_page_name(name);
    }

    let options = std::rc::Rc::new(options);
    let update = {
        let options = options.clone();
        let output_row = output_row.clone();
        let rg_row = rg_row.clone();
        let explain = explain.clone();
        move || {
            let out = &options[output_row.selected() as usize].output;
            rg_row.set_sensitive(!out.is_bit_perfect());
            explain.set_label(&explanation(out));
        }
    };
    update();

    let apply = {
        let options = options.clone();
        let output_row = output_row.clone();
        let rg_row = rg_row.clone();
        let ctx = ctx.clone();
        move || {
            let out = options[output_row.selected() as usize].output.clone();
            let rg = match rg_row.selected() {
                1 => ReplayGain::Track,
                2 => ReplayGain::Album,
                _ => ReplayGain::Off,
            };
            if let Err(e) = ctx.player.set_output(out, rg) {
                ctx.error("Could not switch output", &e);
            }
        }
    };
    {
        let apply = apply.clone();
        let update = update.clone();
        output_row.connect_selected_notify(move |_| {
            update();
            apply();
        });
    }
    rg_row.connect_selected_notify(move |_| apply());
    dialog.present(Some(&ctx.window));
}

fn explanation(out: &Output) -> String {
    match out {
        Output::System => tr(
            "Plays through your desktop's sound server like other apps. \
            The signal may be resampled or mixed; the player shows when it is.",
        ),
        Output::PipeWire => {
            let mut s = tr(
                "PipeWire can switch the device to each track's rate when its \
                 clock settings allow it.",
            );
            if let Some(c) = pipewire::clock_settings() {
                if let Some(f) = c.force_rate.filter(|f| *f != 0) {
                    s.push_str(&crate::i18n::trf(
                        "\n\nYour PipeWire is set to force-rate {f}: every track will be \
                         resampled to {f} Hz. Clear clock.force-rate to let it follow the music.",
                        &[("f", &f)],
                    ));
                } else if c.allowed_rates.len() <= 1 {
                    s.push_str(&tr(
                        "\n\nYour PipeWire allows only one rate, so other rates are \
                         resampled. Add rates to clock.allowed-rates (e.g. 44100 48000 \
                         88200 96000 176400 192000).",
                    ));
                }
            }
            s
        }
        Output::Alsa { device } => crate::i18n::trf(
            "Opens {device} exclusively. If it says the device is busy, the desktop's \
             sound server is holding it: pause other audio or pick a different device.",
            &[("device", &device)],
        ),
        Output::Null => String::new(),
    }
}
