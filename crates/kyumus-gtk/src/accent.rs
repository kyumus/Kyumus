//! Per-album accent colours. Pages showing an album get a CSS class that
//! sets libadwaita's accent variables from the cover's palette, adjusted so
//! text in the accent colour stays readable on the current light or dark
//! background.

use std::cell::{OnceCell, RefCell};
use std::collections::BTreeMap;

use gtk::gdk;
use kyumus_library::Palette;

type Rgb = [u8; 3];

struct State {
    provider: gtk::CssProvider,
    colors: RefCell<BTreeMap<String, Rgb>>,
}

thread_local! {
    static STATE: OnceCell<State> = const { OnceCell::new() };
    static FOLLOW: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// Take accents from covers (true) or leave the system accent alone.
pub fn set_follow_cover(on: bool) {
    if FOLLOW.with(|f| f.replace(on)) != on {
        reload();
    }
}

pub fn init() {
    let provider = gtk::CssProvider::new();
    gtk::style_context_add_provider_for_display(
        &gdk::Display::default().expect("display"),
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
    );
    adw::StyleManager::default().connect_dark_notify(|_| reload());
    adw::StyleManager::default().connect_high_contrast_notify(|_| reload());
    STATE.with(|s| {
        let _ = s.set(State {
            provider,
            colors: RefCell::default(),
        });
    });
}

/// The CSS class carrying this palette's accent, or `None` for a palette
/// with no colours.
pub fn class_for(palette: &Palette) -> Option<String> {
    let color = palette.accent()?;
    let class = format!("accent-{:02x}{:02x}{:02x}", color[0], color[1], color[2]);
    let added = STATE.with(|s| {
        let s = s.get()?;
        let mut colors = s.colors.borrow_mut();
        Some(colors.insert(class.clone(), color).is_none())
    });
    if added == Some(true) {
        reload();
    }
    Some(class)
}

fn reload() {
    let dark = adw::StyleManager::default().is_dark();
    STATE.with(|s| {
        let Some(s) = s.get() else { return };
        let mut css = String::new();
        let follow = FOLLOW.with(std::cell::Cell::get);
        // High contrast keeps libadwaita's own accent.
        let hc = adw::StyleManager::default().is_high_contrast();
        for (class, c) in s.colors.borrow().iter().filter(|_| follow && !hc) {
            let bg = solid_bg(*c);
            let fg = if luminance(bg) > 0.36 {
                "rgb(0 0 0 / 80%)"
            } else {
                "#ffffff"
            };
            let text = readable(*c, dark);
            css.push_str(&format!(
                ".{class} {{ --accent-bg-color: {}; --accent-fg-color: {fg}; --accent-color: {}; }}\n",
                hex(bg),
                hex(text)
            ));
        }
        s.provider.load_from_string(&css);
    });
}

fn hex([r, g, b]: Rgb) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn luminance(c: Rgb) -> f32 {
    kyumus_art::luminance(c)
}

/// Accent backgrounds (badges, buttons): avoid near-white and near-black,
/// which read as no accent at all.
fn solid_bg(c: Rgb) -> Rgb {
    let mut c = c;
    for _ in 0..20 {
        let l = luminance(c);
        if l > 0.7 {
            c = mix(c, [0, 0, 0], 0.1);
        } else if l < 0.03 {
            c = mix(c, [255, 255, 255], 0.1);
        } else {
            break;
        }
    }
    c
}

/// Text in the accent colour: at least 4.5:1 against the window background.
fn readable(c: Rgb, dark: bool) -> Rgb {
    let (bg_lum, toward) = if dark {
        (0.016, [255, 255, 255])
    } else {
        (0.955, [0, 0, 0])
    };
    let mut c = c;
    for _ in 0..30 {
        let l = luminance(c);
        let ratio = (l.max(bg_lum) + 0.05) / (l.min(bg_lum) + 0.05);
        if ratio >= 4.5 {
            break;
        }
        c = mix(c, toward, 0.08);
    }
    c
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    [m(a[0], b[0]), m(a[1], b[1]), m(a[2], b[2])]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_colours_lighten_for_dark_mode() {
        let navy = [10, 20, 80];
        let text = readable(navy, true);
        assert!(luminance(text) > 0.24);
        assert_eq!(readable([250, 240, 100], true), [250, 240, 100]);
        assert!(luminance(readable([250, 240, 100], false)) < 0.18);
    }
}
