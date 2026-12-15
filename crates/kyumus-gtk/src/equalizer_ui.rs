//! Equalizer UI: preferences page with vertical sliders for 10 bands,
//! draggable frequency centers, and preset management.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use adw::{glib, gtk};
use gtk::gdk;
use kyumus_player::{Band, Equalizer, FREQ_MAX, FREQ_MIN, GAIN_MAX, GAIN_MIN, NUM_BANDS, Preset};

use crate::ctx::Ctx;
use crate::i18n::{tr, trf};
use crate::playback::Playback;

/// Why the equalizer can't be used, or None when it can.
pub fn unavailable_reason(available: bool) -> Option<String> {
    (!available).then(|| {
        tr(
            "Not available in Rate-matched or Bit-perfect output, which send the \
            music to the DAC unchanged. Choose Standard output mode under \
            Playback to use it.",
        )
    })
}

/// Names for a preset list: the built-ins, then "Custom" last.
pub fn preset_names() -> Vec<String> {
    Preset::BUILTINS
        .iter()
        .map(|p| tr(p.name()))
        .chain(std::iter::once(tr("Custom")))
        .collect()
}

/// Position of `preset` in the list from [`preset_names`].
pub fn preset_index(preset: Preset) -> u32 {
    Preset::BUILTINS
        .iter()
        .position(|p| *p == preset)
        .unwrap_or(Preset::BUILTINS.len()) as u32
}

/// The built-in preset at a list position, or None for "Custom".
pub fn preset_at(index: u32) -> Option<Preset> {
    Preset::BUILTINS.get(index as usize).copied()
}

/// Build the equalizer preferences page.
pub fn page(ctx: &Ctx) -> adw::PreferencesPage {
    let player = ctx.player.clone();
    // Set while the page is updated from the player, so the widget
    // handlers don't send those updates straight back.
    let syncing: Rc<Cell<bool>> = Rc::default();

    let page = adw::PreferencesPage::builder()
        .name("equalizer")
        .title(tr("Equalizer"))
        .icon_name("kyumus-equalizer-symbolic")
        .build();

    // Enable/disable row
    let enabled_row = adw::SwitchRow::builder()
        .title(tr("Enable Equalizer"))
        .build();
    {
        let player = player.clone();
        let syncing = syncing.clone();
        enabled_row.connect_active_notify(move |r| {
            if syncing.get() {
                return;
            }
            if let Err(e) = player.set_equalizer_enabled(r.is_active()) {
                crate::diag::warn(&format!("Failed to set equalizer enabled: {e}"));
            }
        });
    }

    let enable_group = adw::PreferencesGroup::builder().title(tr("Status")).build();
    enable_group.add(&enabled_row);
    page.add(&enable_group);

    // Preset selector. "Custom" is shown when the bands have been edited;
    // choosing it does nothing.
    let names = preset_names();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let preset_row = adw::ComboRow::builder()
        .title(tr("Preset"))
        .subtitle(tr(
            "Choose a built-in curve or Custom for your own settings",
        ))
        .model(&gtk::StringList::new(&names))
        .build();
    {
        let player = player.clone();
        let syncing = syncing.clone();
        preset_row.connect_selected_notify(move |row| {
            if syncing.get() {
                return;
            }
            if let Some(preset) = preset_at(row.selected())
                && let Err(e) = player.set_equalizer_preset(preset)
            {
                crate::diag::warn(&format!("Failed to set equalizer preset: {e}"));
            }
        });
    }

    // Band sliders container
    let bands_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .halign(gtk::Align::Center)
        .homogeneous(true)
        .css_classes(["equalizer-bands"])
        .build();

    let bands: Vec<BandControl> = (0..NUM_BANDS)
        .map(|i| {
            let control = BandControl::new(i, &player, &syncing);
            bands_box.append(&control.widget);
            control
        })
        .collect();

    let bands_group = adw::PreferencesGroup::builder()
        .title(tr("Bands"))
        .description(tr(
            "Drag sliders to adjust gain (dB). Right-click a frequency (Hz) to edit it.",
        ))
        .build();

    let bands_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .min_content_height(200)
        .max_content_height(280)
        .child(&bands_box)
        .build();

    bands_group.add(&bands_scroll);
    page.add(&bands_group);

    let preset_group = adw::PreferencesGroup::builder()
        .title(tr("Presets"))
        .build();
    preset_group.add(&preset_row);
    page.add(&preset_group);

    // Reset button
    let reset_button = gtk::Button::builder()
        .label(tr("Reset to Flat"))
        .halign(gtk::Align::Center)
        .css_classes(["pill"])
        .margin_top(12)
        .margin_bottom(12)
        .build();
    {
        let player = player.clone();
        reset_button.connect_clicked(move |_| {
            if let Err(e) = player.set_equalizer_preset(Preset::Flat) {
                crate::diag::warn(&format!("Failed to reset equalizer: {e}"));
            }
        });
    }

    let reset_group = adw::PreferencesGroup::new();
    reset_group.add(&reset_button);
    page.add(&reset_group);

    page.add(&crate::analog_ui::prefs_group(&player));

    // Show the current state now, then follow every change, from this page
    // or from the player bar popover.
    let view = PageView {
        enabled_row,
        preset_row,
        reset_button,
        bands,
        syncing,
    };
    view.sync(
        &player.equalizer().unwrap_or_default(),
        player.equalizer_available(),
    );
    let weak = page.downgrade();
    player.connect_equalizer(move |eq, available| {
        if weak.upgrade().is_none() {
            return false;
        }
        view.sync(eq, available);
        true
    });

    page
}

/// The page widgets that show the equalizer state.
struct PageView {
    enabled_row: adw::SwitchRow,
    preset_row: adw::ComboRow,
    reset_button: gtk::Button,
    bands: Vec<BandControl>,
    syncing: Rc<Cell<bool>>,
}

impl PageView {
    /// `available`: whether the output mode applies the equalizer. When it
    /// doesn't, the saved settings are shown but can't be changed.
    fn sync(&self, eq: &Equalizer, available: bool) {
        self.syncing.set(true);
        self.enabled_row.set_active(eq.enabled);
        self.enabled_row.set_sensitive(available);
        self.enabled_row.set_subtitle(
            &unavailable_reason(available)
                .unwrap_or_else(|| tr("Apply a 10-band parametric equalizer to the output")),
        );
        self.preset_row.set_selected(preset_index(eq.preset));
        self.preset_row.set_sensitive(available);
        self.reset_button.set_sensitive(available);
        for (i, control) in self.bands.iter().enumerate() {
            control.sync(&eq.band(i), eq.enabled && available);
        }
        self.syncing.set(false);
    }
}

/// A single band control: vertical slider with frequency label and value display.
struct BandControl {
    widget: gtk::Box,
    scale: gtk::Scale,
    freq_button: gtk::Button,
    spin: gtk::SpinButton,
    value_label: gtk::Label,
    /// Until when the slider is being dragged; updates from the player
    /// leave it alone until then.
    hold: Rc<Cell<Option<Instant>>>,
}

impl BandControl {
    fn new(index: usize, player: &Playback, syncing: &Rc<Cell<bool>>) -> Self {
        let player = player.clone();

        // Vertical box for the band
        let vbox = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .css_classes(["equalizer-band"])
            .build();

        // Frequency button (shows frequency, clickable to edit)
        let freq_hz = kyumus_player::DEFAULT_FREQUENCIES[index];
        let freq_button = gtk::Button::builder()
            .label(format_freq(freq_hz))
            .halign(gtk::Align::Center)
            .css_classes(["flat", "equalizer-freq-button"])
            .build();

        // Vertical scale for gain (-24 to +12 dB)
        let scale = gtk::Scale::builder()
            .orientation(gtk::Orientation::Vertical)
            .draw_value(false)
            .inverted(true) // High values at top
            .hexpand(true)
            .vexpand(true)
            .build();
        scale.set_range(GAIN_MIN, GAIN_MAX);
        scale.set_value(0.0);
        scale.set_size_request(32, 160);
        // A tick only: a text label beside a 40 px slider collides with
        // the handle. The gain is shown below the slider.
        scale.add_mark(0.0, gtk::PositionType::Right, None);

        // Value label (shows current gain)
        let value_label = gtk::Label::builder()
            .label(format_gain(0.0))
            .halign(gtk::Align::Center)
            .css_classes(["caption", "dim-label", "equalizer-value"])
            .build();

        vbox.append(&freq_button);
        vbox.append(&scale);
        vbox.append(&value_label);

        // Popover for frequency editing
        let popover = gtk::Popover::builder()
            .position(gtk::PositionType::Bottom)
            .build();
        let popover_content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .build();

        let spin = gtk::SpinButton::builder()
            .adjustment(&gtk::Adjustment::new(
                freq_hz, FREQ_MIN, FREQ_MAX, 1.0, 10.0, 0.0,
            ))
            .climb_rate(10.0)
            .digits(0)
            .numeric(true)
            .build();
        spin.set_size_request(120, -1);

        let spin_label = gtk::Label::builder()
            .label(tr("Center Frequency (Hz)"))
            .halign(gtk::Align::Start)
            .css_classes(["caption", "dim-label"])
            .build();

        popover_content.append(&spin_label);
        popover_content.append(&spin);
        popover.set_child(Some(&popover_content));
        popover.set_parent(&freq_button);
        // A popover given a parent by hand must be detached by hand, or GTK
        // warns when the page is destroyed.
        {
            let popover = popover.clone();
            freq_button.connect_destroy(move |_| popover.unparent());
        }

        // Right-click or long press opens the editor.
        let gesture = gtk::GestureClick::builder()
            .button(gdk::BUTTON_SECONDARY)
            .build();
        {
            let popover = popover.clone();
            gesture.connect_pressed(move |_, _, _, _| popover.popup());
        }
        freq_button.add_controller(gesture);
        let long_press = gtk::GestureLongPress::new();
        {
            let popover = popover.clone();
            long_press.connect_pressed(move |_, _, _| popover.popup());
        }
        freq_button.add_controller(long_press);

        // Spin button value change -> update frequency
        {
            let player = player.clone();
            let syncing = syncing.clone();
            spin.connect_value_changed(move |spin| {
                if !syncing.get() {
                    player.set_equalizer_band_frequency(index, spin.value());
                }
            });
        }

        // Scale value change -> update gain, at most every 100 ms.
        let hold: Rc<Cell<Option<Instant>>> = Rc::default();
        let target: Rc<Cell<Option<f64>>> = Rc::default();
        {
            let value_label = value_label.clone();
            let hold = hold.clone();
            scale.connect_change_value(move |_, _, v| {
                let v = v.clamp(GAIN_MIN, GAIN_MAX);
                hold.set(Some(Instant::now() + Duration::from_millis(300)));
                value_label.set_label(&format_gain(v));
                if target.replace(Some(v)).is_none() {
                    let player = player.clone();
                    let target = target.clone();
                    glib::timeout_add_local_once(Duration::from_millis(100), move || {
                        if let Some(v) = target.take() {
                            player.set_equalizer_band_gain(index, v);
                        }
                    });
                }
                glib::Propagation::Proceed
            });
        }

        Self {
            widget: vbox,
            scale,
            freq_button,
            spin,
            value_label,
            hold,
        }
    }

    fn sync(&self, band: &Band, enabled: bool) {
        self.scale.set_sensitive(enabled);
        self.freq_button.set_sensitive(enabled);
        self.freq_button.set_label(&format_freq(band.frequency));
        self.freq_button.set_tooltip_text(Some(&trf(
            "{hz} Hz — right-click or long-press to edit",
            &[("hz", &format!("{:.0}", band.frequency))],
        )));
        self.spin.set_value(band.frequency);
        let dragging = self.hold.get().is_some_and(|t| Instant::now() < t);
        if !dragging {
            self.scale.set_value(band.gain);
            self.value_label.set_label(&format_gain(band.gain));
        }
    }
}

/// Compact frequency for the narrow band column: "62", "1k", "2.5k".
fn format_freq(hz: f64) -> String {
    if hz >= 1000.0 {
        let k = format!("{:.1}", hz / 1000.0);
        format!("{}k", k.trim_end_matches(".0"))
    } else {
        format!("{hz:.0}")
    }
}

/// Gain for the narrow band column; the unit is in the group description.
fn format_gain(db: f64) -> String {
    format!("{db:.1}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_frequencies() {
        assert_eq!(format_freq(31.0), "31");
        assert_eq!(format_freq(1000.0), "1k");
        assert_eq!(format_freq(2500.0), "2.5k");
        assert_eq!(format_freq(16000.0), "16k");
    }
}
