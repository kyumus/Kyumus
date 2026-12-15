//! Per-album accent colours. Pages showing an album, and the whole window
//! while something plays, get a CSS class that sets libadwaita's accent
//! variables from the cover's palette, adjusted so text in the accent colour
//! stays readable on the current light or dark background and on the
//! cover-tinted backdrop behind album pages and the now-playing sheet.

use std::cell::{OnceCell, RefCell};
use std::collections::BTreeMap;

use gtk::gdk;
use kyumus_library::Palette;

type Rgb = [u8; 3];

/// A palette's accent, and the average of its colours, which is roughly
/// what the blurred cover backdrop shows.
#[derive(Clone, Copy)]
struct Accent {
    color: Rgb,
    mean: Rgb,
}

struct State {
    provider: gtk::CssProvider,
    colors: RefCell<BTreeMap<String, Accent>>,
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
    let mean = mean(&palette.colors).unwrap_or(color);
    let class = format!("accent-{}-{}", &hex(color)[1..], &hex(mean)[1..]);
    let added = STATE.with(|s| {
        let s = s.get()?;
        let mut colors = s.colors.borrow_mut();
        Some(
            colors
                .insert(class.clone(), Accent { color, mean })
                .is_none(),
        )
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
        for (class, a) in s.colors.borrow().iter().filter(|_| follow && !hc) {
            let bg = solid_bg(a.color);
            let fg = if luminance(bg) > 0.36 {
                "rgb(0 0 0 / 80%)"
            } else {
                "#ffffff"
            };
            let text = readable(a.color, a.mean, dark);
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

/// libadwaita's window backgrounds.
const DARK_BG: Rgb = [0x22, 0x22, 0x26];
const LIGHT_BG: Rgb = [0xfa, 0xfa, 0xfb];
/// How strongly the blurred cover shows through, for contrast checks: the
/// backdrop's 0.55 at the top (widgets/backdrop.rs), plus a margin for its
/// glow, which is brighter than the palette's average.
const BACKDROP: f32 = 0.7;

/// Text in the accent colour: at least 4.5:1 against the window background
/// and against the cover backdrop (the window tinted by the palette's
/// average colour), so it reads on album pages and in the sheet too.
fn readable(c: Rgb, mean: Rgb, dark: bool) -> Rgb {
    let (window, toward) = if dark {
        (DARK_BG, [255, 255, 255])
    } else {
        (LIGHT_BG, [0, 0, 0])
    };
    let surfaces = [luminance(window), luminance(mix(window, mean, BACKDROP))];
    let mut c = c;
    for _ in 0..40 {
        let l = luminance(c);
        let ok = surfaces
            .iter()
            .all(|&bg| (l.max(bg) + 0.05) / (l.min(bg) + 0.05) >= 4.5);
        if ok || c == toward {
            break;
        }
        c = mix(c, toward, 0.08);
    }
    c
}

/// The average of the palette's colours.
fn mean(colors: &[Rgb]) -> Option<Rgb> {
    if colors.is_empty() {
        return None;
    }
    let n = colors.len() as u32;
    let sum = colors.iter().fold([0u32; 3], |s, c| {
        [s[0] + c[0] as u32, s[1] + c[1] as u32, s[2] + c[2] as u32]
    });
    Some([(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8])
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
        let text = readable(navy, navy, true);
        assert!(luminance(text) > 0.24);
        let yellow = [250, 240, 100];
        assert_eq!(readable(yellow, DARK_BG, true), yellow);
        assert!(luminance(readable(yellow, LIGHT_BG, false)) < 0.18);
    }

    fn ratio(a: Rgb, b: Rgb) -> f32 {
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn text_reads_on_the_cover_backdrop() {
        // A warm cover (browns and a pale yellow), as in the demo library.
        let palette = [
            [70, 30, 15],
            [120, 60, 30],
            [170, 100, 60],
            [200, 130, 70],
            [240, 220, 130],
            [150, 80, 40],
        ];
        let m = mean(&palette).unwrap();
        for dark in [true, false] {
            let window = if dark { DARK_BG } else { LIGHT_BG };
            let text = readable([170, 100, 60], m, dark);
            assert!(ratio(text, window) >= 4.5);
            assert!(ratio(text, mix(window, m, BACKDROP)) >= 4.5);
        }
    }
}
