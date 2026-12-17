//! Preferences → Playback: the output mode and device, and loudness
//! normalisation for standard mode. Organise is in `prefs_organise`.

use adw::prelude::*;
use kyumus_player::{Output, ReplayGain, alsa, pipewire};

use crate::ctx::Ctx;
use crate::i18n::tr;

/// Positions in the Mode list. Bit-perfect is there only when a device is.
const MODE_STANDARD: u32 = 0;
const MODE_RATE_MATCHED: u32 = 1;
const MODE_BIT_PERFECT: u32 = 2;

/// A device for bit-perfect mode.
struct Device {
    output: Output,
    /// Short, so the list can tell devices apart without truncating.
    title: String,
    /// The ALSA name, e.g. `hw:2,0`.
    hw: String,
}

fn devices(current: &Output) -> Vec<Device> {
    let mut v: Vec<Device> = alsa::playback_devices()
        .iter()
        .map(|d| Device {
            output: Output::Alsa {
                device: d.hw_name(),
            },
            title: device_title(d),
            hw: d.hw_name(),
        })
        .collect();
    // Two of the same model share a name: add what tells them apart.
    let titles: Vec<String> = v.iter().map(|d| d.title.clone()).collect();
    for d in &mut v {
        if titles.iter().filter(|t| **t == d.title).count() > 1 {
            d.title = format!("{} ({})", d.title, d.hw);
        }
    }
    // Keep a saved device listed even when it's unplugged.
    if let Output::Alsa { device } = current
        && !v.iter().any(|d| d.output == *current)
    {
        v.push(Device {
            output: current.clone(),
            title: crate::i18n::trf("{0} (not connected)", &[("0", device)]),
            hw: device.clone(),
        });
    }
    v
}

/// USB DACs call every PCM "USB Audio", so their card name (e.g. "SMSL USB
/// AUDIO") is what tells them apart. Onboard cards are all "HD-Audio Generic",
/// so there the PCM name ("HDMI 1", "ALC245 Analog") is.
fn device_title(d: &alsa::PcmDevice) -> String {
    let generic = d.name.is_empty() || d.name.starts_with("USB Audio");
    if generic && !d.card_name.is_empty() {
        d.card_name.clone()
    } else if !d.name.is_empty() {
        d.name.clone()
    } else {
        d.hw_name()
    }
}

pub fn show(ctx: &Ctx, page_name: Option<&str>) {
    let player = ctx.player.clone();
    let settings = player.settings();
    let current = settings.output();
    let devices = devices(&current);

    let mut modes = vec![tr("Standard (system)"), tr("Rate-matched (PipeWire)")];
    if !devices.is_empty() {
        modes.push(tr("Bit-perfect"));
    }
    let modes: Vec<&str> = modes.iter().map(String::as_str).collect();
    let output_row = adw::ComboRow::builder()
        .title(tr("Mode"))
        .model(&gtk::StringList::new(&modes))
        .selected(match current {
            Output::System | Output::Null => MODE_STANDARD,
            Output::PipeWire => MODE_RATE_MATCHED,
            Output::Alsa { .. } => MODE_BIT_PERFECT,
        })
        .build();

    let titles: Vec<&str> = devices.iter().map(|d| d.title.as_str()).collect();
    let device_row = adw::ComboRow::builder()
        .title(tr("Device"))
        .model(&gtk::StringList::new(&titles))
        .selected(
            devices
                .iter()
                .position(|d| d.output == current)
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
    output_group.add(&device_row);
    output_group.add(&explain);
    let loudness = adw::PreferencesGroup::builder()
        .title(tr("Loudness"))
        .build();
    loudness.add(&rg_row);

    let deemphasis_row = adw::SwitchRow::builder()
        .title(tr("Undo Pre-emphasis"))
        .subtitle(tr(
            "Filters tracks tagged as pre-emphasised (mostly CDs from the 1980s) to \
             remove their boosted treble. Those tracks are then not bit-perfect. Takes \
             effect at once, so you can compare.",
        ))
        .active(settings.deemphasis)
        .build();
    {
        let p = player.clone();
        deemphasis_row.connect_active_notify(move |r| p.set_deemphasis(r.is_active()));
    }
    let emphasis_group = adw::PreferencesGroup::builder()
        .title(tr("Pre-emphasis"))
        .build();
    emphasis_group.add(&deemphasis_row);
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
        .name("playback")
        .title(tr("Playback"))
        .icon_name("audio-speakers-symbolic")
        .build();
    page.add(&output_group);
    page.add(&loudness);
    page.add(&emphasis_group);
    page.add(&lyrics_group);
    page.add(&crate::discogs_ui::prefs_group(ctx));
    let dialog = adw::PreferencesDialog::builder()
        .title(tr("Preferences"))
        .search_enabled(false)
        .build();
    dialog.add(&page);
    dialog.add(&crate::prefs_organise::page(ctx));
    dialog.add(&crate::appearance::page(ctx));
    dialog.add(&crate::equalizer_ui::page(ctx));
    dialog.add(&crate::phone_ui::prefs_page(ctx));
    if let Some(name) = page_name {
        dialog.set_visible_page_name(name);
    }

    let devices = std::rc::Rc::new(devices);
    // What the two rows together select.
    let selected = {
        let devices = devices.clone();
        let output_row = output_row.clone();
        let device_row = device_row.clone();
        move || match output_row.selected() {
            MODE_RATE_MATCHED => Output::PipeWire,
            MODE_BIT_PERFECT => devices
                .get(device_row.selected() as usize)
                .map_or(Output::System, |d| d.output.clone()),
            _ => Output::System,
        }
    };
    let update = {
        let selected = selected.clone();
        let devices = devices.clone();
        let device_row = device_row.clone();
        let rg_row = rg_row.clone();
        let explain = explain.clone();
        move || {
            let out = selected();
            device_row.set_visible(matches!(out, Output::Alsa { .. }));
            if let Some(d) = devices.get(device_row.selected() as usize) {
                device_row.set_subtitle(&d.hw);
            }
            rg_row.set_sensitive(!out.is_bit_perfect());
            explain.set_label(&explanation(&out));
        }
    };
    update();

    let apply = {
        let rg_row = rg_row.clone();
        let ctx = ctx.clone();
        move || {
            let out = selected();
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
    for row in [&output_row, &device_row] {
        let apply = apply.clone();
        let update = update.clone();
        row.connect_selected_notify(move |_| {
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
