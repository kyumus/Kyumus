//! Preferences → Playback: the output mode and device, and loudness
//! normalisation for standard mode. Organise is in `prefs_organise`.

use adw::prelude::*;
use qobux_player::{Output, ReplayGain, alsa, pipewire};

use crate::ctx::Ctx;

/// One choice in the output list.
struct Choice {
    output: Output,
    title: String,
}

fn choices() -> Vec<Choice> {
    let mut v = vec![
        Choice {
            output: Output::System,
            title: "Standard (system)".into(),
        },
        Choice {
            output: Output::PipeWire,
            title: "Rate-matched (PipeWire)".into(),
        },
    ];
    for d in alsa::playback_devices() {
        v.push(Choice {
            output: Output::Alsa {
                device: d.hw_name(),
            },
            title: format!("Bit-perfect: {} ({})", d.card_name, d.hw_name()),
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
            title: format!("{} (not connected)", current.id()),
            output: current.clone(),
        });
    }

    let titles: Vec<&str> = options.iter().map(|c| c.title.as_str()).collect();
    let output_row = adw::ComboRow::builder()
        .title("Mode")
        .model(&gtk::StringList::new(&titles))
        .selected(
            options
                .iter()
                .position(|c| c.output == current)
                .unwrap_or(0) as u32,
        )
        .build();

    let rg_row = adw::ComboRow::builder()
        .title("ReplayGain")
        .subtitle("Even out loudness using the files' ReplayGain tags")
        .model(&gtk::StringList::new(&["Off", "Per track", "Per album"]))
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
        .title("Output")
        .description(
            "Bit-perfect mode opens the DAC directly and switches it to each track's \
             sample rate. Other programs can't play sound meanwhile.",
        )
        .build();
    output_group.add(&output_row);
    output_group.add(&explain);
    let loudness = adw::PreferencesGroup::builder().title("Loudness").build();
    loudness.add(&rg_row);

    let page = adw::PreferencesPage::builder()
        .title("Playback")
        .icon_name("audio-speakers-symbolic")
        .build();
    page.add(&output_group);
    page.add(&loudness);
    let dialog = adw::PreferencesDialog::builder()
        .title("Preferences")
        .search_enabled(false)
        .build();
    dialog.add(&page);
    dialog.add(&crate::prefs_organise::page(ctx));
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
        Output::System => "Plays through your desktop's sound server like other apps. \
            The signal may be resampled or mixed; the player shows when it is."
            .into(),
        Output::PipeWire => {
            let mut s = String::from(
                "PipeWire can switch the device to each track's rate when its \
                 clock settings allow it.",
            );
            if let Some(c) = pipewire::clock_settings() {
                if let Some(f) = c.force_rate.filter(|f| *f != 0) {
                    s.push_str(&format!(
                        "\n\nYour PipeWire is set to force-rate {f}: every track will be \
                         resampled to {f} Hz. Clear clock.force-rate to let it follow the music."
                    ));
                } else if c.allowed_rates.len() <= 1 {
                    s.push_str(
                        "\n\nYour PipeWire allows only one rate, so other rates are \
                         resampled. Add rates to clock.allowed-rates (e.g. 44100 48000 \
                         88200 96000 176400 192000).",
                    );
                }
            }
            s
        }
        Output::Alsa { device } => format!(
            "Opens {device} exclusively. If it says the device is busy, the desktop's \
             sound server is holding it: pause other audio or pick a different device."
        ),
        Output::Null => String::new(),
    }
}
