//! Analog character controls: a section in the player bar's equalizer
//! popover and a group on the Equalizer preferences page. Independent of
//! the equalizer and its presets: either can be on without the other.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;
use adw::{glib, gtk};
use kyumus_player::{Analog, Character};

use crate::i18n::tr;
use crate::playback::Playback;

/// Translated name. Spelled out so the strings are extracted.
fn name(c: Character) -> String {
    match c {
        Character::Tape => tr("Tape"),
        Character::Vinyl => tr("Vinyl"),
        Character::Tube => tr("Tube"),
    }
}

/// Translated one-line description.
fn description(c: Character) -> String {
    match c {
        Character::Tape => tr("Soft saturation, a low-end bump and gentle treble loss"),
        Character::Vinyl => tr("Mono bass, slight crosstalk and a softer top end"),
        Character::Tube => tr("Warm, even-harmonic saturation"),
    }
}

fn names() -> gtk::StringList {
    let names: Vec<String> = Character::ALL.iter().map(|c| name(*c)).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    gtk::StringList::new(&names)
}

fn index(c: Character) -> u32 {
    Character::ALL.iter().position(|x| *x == c).unwrap_or(0) as u32
}

fn at(i: u32) -> Option<Character> {
    Character::ALL.get(i as usize).copied()
}

fn drive_scale() -> gtk::Scale {
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.05);
    scale.set_draw_value(false);
    scale.add_mark(0.5, gtk::PositionType::Bottom, None);
    scale.set_width_request(160);
    scale.set_valign(gtk::Align::Center);
    scale.update_property(&[gtk::accessible::Property::Label(&tr("Drive"))]);
    scale
}

/// Apply `change` to the current settings.
fn update(player: &Playback, change: impl FnOnce(&mut Analog)) {
    let mut a = player.analog();
    change(&mut a);
    if let Err(e) = player.set_analog(a) {
        crate::diag::warn(&format!("Failed to set analog character: {e}"));
    }
}

/// Wire the three controls to the player, both ways.
fn connect(
    player: &Playback,
    syncing: &Rc<Cell<bool>>,
    switch: &impl IsA<glib::Object>,
    character: &impl IsA<glib::Object>,
    drive: &gtk::Scale,
) {
    {
        let player = player.clone();
        let syncing = syncing.clone();
        switch.connect_notify_local(Some("active"), move |w, _| {
            if !syncing.get() {
                let on = w.property::<bool>("active");
                update(&player, |a| a.enabled = on);
            }
        });
    }
    {
        let player = player.clone();
        let syncing = syncing.clone();
        character.connect_notify_local(Some("selected"), move |w, _| {
            if !syncing.get()
                && let Some(c) = at(w.property::<u32>("selected"))
            {
                update(&player, |a| a.character = c);
            }
        });
    }
    {
        let player = player.clone();
        let syncing = syncing.clone();
        drive.connect_value_changed(move |s| {
            if !syncing.get() {
                let v = s.value();
                update(&player, |a| a.drive = v);
            }
        });
    }
}

/// The section for the player bar popover.
pub fn popover_section(player: &Playback) -> gtk::Box {
    let section = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .build();
    let row = |label: &str, widget: &gtk::Widget| {
        let b = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(12)
            .build();
        b.append(
            &gtk::Label::builder()
                .label(label)
                .xalign(0.0)
                .hexpand(true)
                .build(),
        );
        b.append(widget);
        b
    };
    let switch = gtk::Switch::builder().valign(gtk::Align::Center).build();
    let character = gtk::DropDown::builder()
        .model(&names())
        .valign(gtk::Align::Center)
        .build();
    let drive = drive_scale();
    let switch_row = row(&tr("Analogue Character"), switch.upcast_ref());
    let character_row = row(&tr("Character"), character.upcast_ref());
    let drive_row = row(&tr("Drive"), drive.upcast_ref());
    section.append(&switch_row);
    section.append(&character_row);
    section.append(&drive_row);

    let syncing: Rc<Cell<bool>> = Rc::default();
    connect(player, &syncing, &switch, &character, &drive);
    let sync = move |a: &Analog, available: bool| {
        syncing.set(true);
        switch.set_active(a.enabled);
        character.set_selected(index(a.character));
        character.set_tooltip_text(Some(&description(a.character)));
        drive.set_value(a.drive);
        switch_row.set_sensitive(available);
        character_row.set_sensitive(available);
        drive_row.set_sensitive(available);
        syncing.set(false);
    };
    sync(&player.analog(), player.equalizer_available());
    player.connect_analog(move |a, available| {
        sync(a, available);
        true
    });
    section
}

/// The group for the Equalizer preferences page.
pub fn prefs_group(player: &Playback) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(tr("Analogue Character"))
        .description(tr(
            "Colour the sound the way tape, vinyl or a tube amplifier would. \
            Separate from the equalizer, and without noise or clicks.",
        ))
        .build();
    let switch = adw::SwitchRow::builder()
        .title(tr("Enable Analogue Character"))
        .build();
    let character = adw::ComboRow::builder()
        .title(tr("Character"))
        .model(&names())
        .build();
    let drive = drive_scale();
    let drive_row = adw::ActionRow::builder()
        .title(tr("Drive"))
        .subtitle(tr(
            "How hard the medium is pushed: more colour, not more volume",
        ))
        .build();
    drive_row.add_suffix(&drive);
    group.add(&switch);
    group.add(&character);
    group.add(&drive_row);

    let syncing: Rc<Cell<bool>> = Rc::default();
    connect(player, &syncing, &switch, &character, &drive);
    let sync = {
        let group = group.downgrade();
        move |a: &Analog, available: bool| -> bool {
            if group.upgrade().is_none() {
                return false;
            }
            syncing.set(true);
            switch.set_active(a.enabled);
            switch.set_sensitive(available);
            switch.set_subtitle(
                &crate::equalizer_ui::unavailable_reason(available)
                    .unwrap_or_else(|| tr("Applied before the equaliser")),
            );
            character.set_selected(index(a.character));
            character.set_subtitle(&description(a.character));
            character.set_sensitive(available);
            drive.set_value(a.drive);
            drive_row.set_sensitive(available);
            syncing.set(false);
            true
        }
    };
    sync(&player.analog(), player.equalizer_available());
    player.connect_analog(sync);
    group
}
