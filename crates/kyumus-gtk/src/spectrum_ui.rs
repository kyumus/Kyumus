//! The sheet's spectrum pane: a waterfall of what is playing. Frequency runs
//! up on a log scale and time runs across, newest at the right, scrolling
//! left; a click switches to the falling layout (frequency across, newest at
//! the top). Loudness is the playing cover's colour, brightening to the text
//! colour at the top of the range. Quiet parts are transparent, so the cover
//! backdrop shows.
//!
//! The engine only copies audio for it while the pane is on screen.

use adw::glib;
use adw::prelude::*;
use gtk::cairo;
use kyumus_player::PlayState;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::i18n::tr;
use crate::playback::Playback;

/// The image the waterfall is drawn into, scaled to the widget.
const COLS: usize = 480;
const ROWS: usize = 320;
/// New rows per second: the image holds 8 seconds.
const ROWS_PER_SEC: f64 = 40.0;
/// The colour range, in dBFS.
const FLOOR_DB: f32 = -96.0;
const TOP_DB: f32 = -12.0;
const F_MIN: f32 = 20.0;
const F_MAX: f32 = 20_000.0;
/// Room below the image for the frequency labels (falling layout).
const AXIS: f64 = 22.0;
/// Room left of the image for them (sideways layout).
const AXIS_W: f64 = 34.0;
const MARKS: [(f32, &str); 9] = [
    (50.0, "50"),
    (100.0, "100"),
    (200.0, "200"),
    (500.0, "500"),
    (1000.0, "1k"),
    (2000.0, "2k"),
    (5000.0, "5k"),
    (10_000.0, "10k"),
    (20_000.0, "20k"),
];
/// Used until a cover gives a colour: libadwaita's blue.
const DEFAULT_TINT: [u8; 3] = [0x35, 0x84, 0xe4];

pub struct SpectrumView {
    pub root: gtk::Widget,
    tint: Rc<Cell<[u8; 3]>>,
}

/// Bytes per row of the image.
const STRIDE: usize = COLS * 4;

struct State {
    /// The image in cairo's ARGB32 layout. Kept as plain bytes: a cairo
    /// surface handed to GTK stays referenced by its render node, after
    /// which cairo refuses write access to it.
    image: Vec<u8>,
    /// Rows owed by elapsed time, carried between frames.
    due: f64,
    last_frame: Option<i64>,
    /// The FFT length for the stream's sample rate.
    n: usize,
    /// The highest frequency drawn: 20 kHz, or less for low sample rates.
    f_max: f32,
    tick: Option<gtk::TickCallbackId>,
    layout: Layout,
}

/// How the waterfall is laid out. The image is always kept falling, one row
/// per moment with frequency across; the sideways layout only turns it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// Frequency up, time across: newest at the right, scrolling left.
    Sideways,
    /// Frequency across, time down: newest at the top.
    Falling,
}

impl SpectrumView {
    pub fn new(player: &Playback) -> Self {
        let area = gtk::DrawingArea::builder()
            .hexpand(true)
            .vexpand(true)
            .content_height(240)
            .accessible_role(gtk::AccessibleRole::Img)
            .build();
        area.update_property(&[gtk::accessible::Property::Label(&tr(
            "Spectrum of what is playing",
        ))]);
        let image = vec![0u8; STRIDE * ROWS];
        let state = Rc::new(RefCell::new(State {
            image,
            due: 0.0,
            last_frame: None,
            n: 4096,
            f_max: F_MAX,
            tick: None,
            layout: Layout::Sideways,
        }));
        let tint = Rc::new(Cell::new(DEFAULT_TINT));

        {
            let state = state.clone();
            area.set_draw_func(move |area, cr, w, h| draw(&state.borrow(), area, cr, w, h));
        }
        // A click switches layout (an experiment; not remembered).
        {
            let click = gtk::GestureClick::new();
            let state = state.clone();
            click.connect_released(move |g, _, _, _| {
                let mut st = state.borrow_mut();
                st.layout = match st.layout {
                    Layout::Sideways => Layout::Falling,
                    Layout::Falling => Layout::Sideways,
                };
                drop(st);
                if let Some(w) = g.widget() {
                    w.queue_draw();
                }
            });
            area.add_controller(click);
        }
        // Only while on screen: start the engine's copy and the frame clock.
        {
            let (state, player, tint) = (state.clone(), player.clone(), tint.clone());
            area.connect_map(move |area| {
                player.engine().set_spectrum_enabled(true);
                let (s, p, t) = (state.clone(), player.clone(), tint.clone());
                let id = area.add_tick_callback(move |area, clock| {
                    step(&s, &p, t.get(), area, clock.frame_time());
                    glib::ControlFlow::Continue
                });
                let mut st = state.borrow_mut();
                st.last_frame = None;
                if let Some(old) = st.tick.replace(id) {
                    old.remove();
                }
            });
        }
        {
            let (state, player) = (state.clone(), player.clone());
            area.connect_unmap(move |_| {
                player.engine().set_spectrum_enabled(false);
                if let Some(id) = state.borrow_mut().tick.take() {
                    id.remove();
                }
            });
        }

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["spectrum"])
            .build();
        root.append(&area);
        Self {
            root: root.upcast(),
            tint,
        }
    }

    /// The playing cover's colour, or `None` for the default.
    pub fn set_tint(&self, rgb: Option<[u8; 3]>) {
        self.tint.set(rgb.unwrap_or(DEFAULT_TINT));
    }
}

/// Add the rows due since the last frame.
fn step(
    state: &RefCell<State>,
    player: &Playback,
    tint: [u8; 3],
    area: &gtk::DrawingArea,
    now_us: i64,
) {
    let mut st = state.borrow_mut();
    let elapsed = st
        .last_frame
        .replace(now_us)
        .map_or(0.0, |t| (now_us - t) as f64 / 1e6);
    let engine = player.engine();
    if engine.state() != PlayState::Playing {
        // Paused: hold the picture still.
        st.due = 0.0;
        return;
    }
    st.due += elapsed * ROWS_PER_SEC;
    let rows = st.due.floor() as usize;
    if rows == 0 {
        return;
    }
    st.due -= rows as f64;
    let Some((samples, rate)) = engine.spectrum_window(st.n) else {
        return;
    };
    // About 90 ms of audio: enough for the bass at any rate.
    let n = (rate as usize * 9 / 100)
        .next_power_of_two()
        .clamp(1024, 32_768);
    st.n = n;
    if samples.len() != n {
        return;
    }
    st.f_max = F_MAX.min(rate as f32 / 2.0);
    let db = kyumus_player::spectrum::spectrum(&samples);
    let row = columns(&db, rate, n, st.f_max);
    let hot = fg(area);
    push_rows(&mut st.image, &row, rows.min(ROWS), tint, hot);
    drop(st);
    area.queue_draw();
}

/// The level for each column: frequencies spaced evenly on a log scale.
fn columns(db: &[f32], rate: u32, n: usize, f_max: f32) -> Vec<f32> {
    let bin = |f: f32| f * n as f32 / rate as f32;
    let at = |c: f32| F_MIN * (f_max / F_MIN).powf(c / COLS as f32);
    (0..COLS)
        .map(|c| {
            let (lo, hi) = (bin(at(c as f32)), bin(at(c as f32 + 1.0)));
            let last = db.len() - 1;
            if hi - lo < 1.0 {
                // Narrower than a bin (the bass): interpolate.
                let x = (lo + hi) / 2.0;
                let i = (x.floor() as usize).min(last);
                let j = (i + 1).min(last);
                let t = x - x.floor();
                db[i] * (1.0 - t) + db[j] * t
            } else {
                // Wider (the treble): the loudest bin in it.
                let (i, j) = (
                    (lo.ceil() as usize).min(last),
                    (hi.floor() as usize).min(last),
                );
                db[i..=j.max(i)].iter().copied().fold(f32::MIN, f32::max)
            }
        })
        .collect()
}

/// Move the picture down by `count` rows and fill the top with `row`.
fn push_rows(image: &mut [u8], row: &[f32], count: usize, tint: [u8; 3], hot: [u8; 3]) {
    let shift = count * STRIDE;
    image.copy_within(..(ROWS * STRIDE - shift), shift);
    let pixels: Vec<[u8; 4]> = row.iter().map(|&db| pixel(db, tint, hot)).collect();
    for line in image[..shift].as_chunks_mut::<STRIDE>().0 {
        line.copy_from_slice(pixels.as_flattened());
    }
}

/// One pixel in cairo's premultiplied ARGB32 (native-endian).
fn pixel(db: f32, tint: [u8; 3], hot: [u8; 3]) -> [u8; 4] {
    let t = ((db - FLOOR_DB) / (TOP_DB - FLOOR_DB)).clamp(0.0, 1.0);
    // The lower half fades the tint in; the upper half heats it towards
    // the text colour.
    let (alpha, heat) = if t < 0.5 {
        (t * 2.0, 0.0)
    } else {
        (1.0, (t - 0.5) * 2.0 * 0.85)
    };
    let alpha = alpha * alpha * (3.0 - 2.0 * alpha);
    let c = |i: usize| {
        let v = f32::from(tint[i]) + (f32::from(hot[i]) - f32::from(tint[i])) * heat;
        (v * alpha).round() as u8
    };
    let argb = u32::from_be_bytes([(alpha * 255.0).round() as u8, c(0), c(1), c(2)]);
    argb.to_ne_bytes()
}

fn fg(w: &impl IsA<gtk::Widget>) -> [u8; 3] {
    let c = w.color();
    let b = |v: f32| (v * 255.0).round() as u8;
    [b(c.red()), b(c.green()), b(c.blue())]
}

fn draw(st: &State, area: &gtk::DrawingArea, cr: &cairo::Context, w: i32, h: i32) {
    match st.layout {
        Layout::Sideways => draw_sideways(st, area, cr, f64::from(w), f64::from(h)),
        Layout::Falling => draw_falling(st, area, cr, f64::from(w), f64::from(h)),
    }
}

/// The image as a fresh surface over a copy, each frame (see State::image).
fn paint_image(st: &State, cr: &cairo::Context) {
    if let Ok(image) = cairo::ImageSurface::create_for_data(
        st.image.clone(),
        cairo::Format::ARgb32,
        COLS as i32,
        ROWS as i32,
        STRIDE as i32,
    ) && cr.set_source_surface(&image, 0.0, 0.0).is_ok()
    {
        cr.source().set_filter(cairo::Filter::Good);
        let _ = cr.paint();
    }
}

/// Where `f` falls between 20 Hz and the top frequency, from 0 to 1.
fn log_pos(f: f32, f_max: f32) -> f64 {
    f64::from((f / F_MIN).ln() / (f_max / F_MIN).ln())
}

/// Frequency up the left, time across: the newest moment at the right edge.
fn draw_sideways(st: &State, area: &gtk::DrawingArea, cr: &cairo::Context, w: f64, h: f64) {
    let (gx, gw, gh) = (AXIS_W, (w - AXIS_W).max(1.0), h.max(1.0));
    let fg = area.color();
    let _ = cr.save();
    cr.translate(gx, 0.0);
    rounded_rect(cr, gw, gh, f64::from(crate::widgets::cover::RADIUS));
    cr.clip();
    cr.set_source_rgba(fg.red().into(), fg.green().into(), fg.blue().into(), 0.04);
    let _ = cr.paint();
    // Turn the falling image a quarter: its columns (frequency) go up from
    // the bottom, its rows (newest first) go left from the right edge.
    let _ = cr.save();
    cr.transform(cairo::Matrix::new(
        0.0,
        -gh / COLS as f64,
        -gw / ROWS as f64,
        0.0,
        gw,
        gh,
    ));
    paint_image(st, cr);
    let _ = cr.restore();
    let y_of = |f: f32| (gh - log_pos(f, st.f_max) * gh).round() + 0.5;
    for (f, _) in MARKS.iter().filter(|(f, _)| *f <= st.f_max) {
        cr.set_source_rgba(fg.red().into(), fg.green().into(), fg.blue().into(), 0.12);
        cr.set_line_width(1.0);
        cr.move_to(0.0, y_of(*f));
        cr.line_to(gw, y_of(*f));
        let _ = cr.stroke();
    }
    let _ = cr.restore();
    // Labels to the left, right-aligned against the picture.
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    cr.set_font_size(11.0);
    for (f, label) in MARKS.iter().filter(|(f, _)| *f <= st.f_max) {
        let Ok(ext) = cr.text_extents(label) else {
            continue;
        };
        let ty = (y_of(*f) + ext.height() / 2.0).clamp(ext.height(), gh);
        cr.set_source_rgba(fg.red().into(), fg.green().into(), fg.blue().into(), 0.6);
        cr.move_to(gx - 6.0 - ext.x_advance(), ty);
        let _ = cr.show_text(label);
    }
}

/// Frequency across, time down: the newest moment at the top.
fn draw_falling(st: &State, area: &gtk::DrawingArea, cr: &cairo::Context, w: f64, h: f64) {
    let graph = (h - AXIS).max(1.0);
    let fg = area.color();
    // Rounded like the covers, on a faint backing so the shape shows
    // while it is quiet (quiet is transparent).
    let _ = cr.save();
    rounded_rect(cr, w, graph, f64::from(crate::widgets::cover::RADIUS));
    cr.clip();
    cr.set_source_rgba(fg.red().into(), fg.green().into(), fg.blue().into(), 0.04);
    let _ = cr.paint();
    // The waterfall, scaled smoothly to the space.
    let _ = cr.save();
    cr.scale(w / COLS as f64, graph / ROWS as f64);
    paint_image(st, cr);
    let _ = cr.restore();

    // Frequency marks: faint lines through the picture (still clipped to
    // its corners), labels below.
    let x_of = |f: f32| log_pos(f, st.f_max) * w;
    for (f, _) in MARKS.iter().filter(|(f, _)| *f <= st.f_max) {
        let x = x_of(*f).round() + 0.5;
        cr.set_source_rgba(fg.red().into(), fg.green().into(), fg.blue().into(), 0.12);
        cr.set_line_width(1.0);
        cr.move_to(x, 0.0);
        cr.line_to(x, graph);
        let _ = cr.stroke();
    }
    let _ = cr.restore();
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    cr.set_font_size(11.0);
    for (f, label) in MARKS.iter().filter(|(f, _)| *f <= st.f_max) {
        let x = x_of(*f).round() + 0.5;
        let Ok(ext) = cr.text_extents(label) else {
            continue;
        };
        let tx = (x - ext.width() / 2.0).clamp(0.0, w - ext.width());
        cr.set_source_rgba(fg.red().into(), fg.green().into(), fg.blue().into(), 0.6);
        cr.move_to(tx, graph + 15.0);
        let _ = cr.show_text(label);
    }
}

/// A `w` × `h` rectangle at the origin with corners of radius `r`.
fn rounded_rect(cr: &cairo::Context, w: f64, h: f64, r: f64) {
    use std::f64::consts::{FRAC_PI_2, PI};
    let r = r.min(w / 2.0).min(h / 2.0);
    cr.new_sub_path();
    cr.arc(w - r, r, r, -FRAC_PI_2, 0.0);
    cr.arc(w - r, h - r, r, 0.0, FRAC_PI_2);
    cr.arc(r, h - r, r, FRAC_PI_2, PI);
    cr.arc(r, r, r, PI, 3.0 * FRAC_PI_2);
    cr.close_path();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_is_transparent_and_loud_is_opaque() {
        let tint = [200, 100, 50];
        let hot = [255, 255, 255];
        let alpha = |db| u32::from_ne_bytes(pixel(db, tint, hot)) >> 24;
        assert_eq!(alpha(-120.0), 0);
        assert_eq!(alpha(0.0), 255);
        assert!(alpha(-70.0) > 0 && alpha(-70.0) < 255);
    }

    #[test]
    fn a_tone_lands_in_its_column() {
        let (n, rate) = (4096usize, 48_000u32);
        let mut db = vec![-120.0f32; n / 2 + 1];
        // 1 kHz is bin 85.33; put the tone in the bins around it.
        db[85] = -6.0;
        db[86] = -6.0;
        let cols = columns(&db, rate, n, F_MAX);
        let loudest = cols
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap()
            .0;
        // 1 kHz on a 20 Hz to 20 kHz log axis: log(50)/log(1000) of the way.
        let expect = (COLS as f32 * 50f32.ln() / 1000f32.ln()) as usize;
        assert!(loudest.abs_diff(expect) <= 2, "{loudest} vs {expect}");
    }
}
