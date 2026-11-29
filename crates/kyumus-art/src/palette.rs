//! Album palettes by median cut: deterministic, fast on a small thumbnail,
//! and good enough to drive accent colours and backdrop gradients.

use std::fmt;

use image::RgbImage;

pub type Rgb = [u8; 3];

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Palette {
    /// Representative colours, most common first.
    pub colors: Vec<Rgb>,
}

impl Palette {
    pub const SIZE: usize = 6;

    pub fn from_image(img: &RgbImage) -> Self {
        let pixels: Vec<Rgb> = img.pixels().map(|p| p.0).collect();
        let mut boxes = vec![pixels];
        while boxes.len() < Self::SIZE {
            // Split the box with the widest channel range.
            let Some((i, _)) = boxes
                .iter()
                .enumerate()
                .filter(|(_, b)| b.len() > 1)
                .map(|(i, b)| (i, widest(b).1))
                .max_by_key(|(_, range)| *range)
            else {
                break;
            };
            let mut b = boxes.swap_remove(i);
            let (channel, _) = widest(&b);
            b.sort_unstable_by_key(|p| p[channel]);
            let upper = b.split_off(b.len() / 2);
            boxes.push(b);
            boxes.push(upper);
        }
        boxes.sort_by_key(|b| std::cmp::Reverse(b.len()));
        Self {
            colors: boxes
                .iter()
                .filter(|b| !b.is_empty())
                .map(|b| mean(b))
                .collect(),
        }
    }

    /// A colour suitable for accents: the most common one with enough
    /// saturation, else the most common colour.
    pub fn accent(&self) -> Option<Rgb> {
        self.colors
            .iter()
            .copied()
            .find(|c| saturation(*c) > 0.25 && luminance(*c) > 0.08)
            .or_else(|| self.colors.first().copied())
    }

    /// Parse the `#rrggbb,#rrggbb,…` form written by `Display`.
    pub fn parse(s: &str) -> Self {
        let colors = s
            .split(',')
            .filter_map(|c| {
                let c = c.trim().strip_prefix('#')?;
                if c.len() != 6 {
                    return None;
                }
                let v = u32::from_str_radix(c, 16).ok()?;
                Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
            })
            .collect();
        Self { colors }
    }
}

impl fmt::Display for Palette {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let parts: Vec<String> = self
            .colors
            .iter()
            .map(|[r, g, b]| format!("#{r:02x}{g:02x}{b:02x}"))
            .collect();
        f.write_str(&parts.join(","))
    }
}

fn widest(pixels: &[Rgb]) -> (usize, u8) {
    (0..3)
        .map(|c| {
            let (lo, hi) = pixels
                .iter()
                .fold((255u8, 0u8), |(lo, hi), p| (lo.min(p[c]), hi.max(p[c])));
            (c, hi.saturating_sub(lo))
        })
        .max_by_key(|(_, r)| *r)
        .unwrap_or((0, 0))
}

fn mean(pixels: &[Rgb]) -> Rgb {
    let n = pixels.len().max(1) as u64;
    let sum = pixels.iter().fold([0u64; 3], |mut s, p| {
        for c in 0..3 {
            s[c] += u64::from(p[c]);
        }
        s
    });
    [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8]
}

/// HSL saturation in 0..=1.
fn saturation([r, g, b]: Rgb) -> f32 {
    let max = r.max(g).max(b) as f32 / 255.0;
    let min = r.min(g).min(b) as f32 / 255.0;
    let l = (max + min) / 2.0;
    if (max - min).abs() < f32::EPSILON {
        0.0
    } else {
        (max - min) / (1.0 - (2.0 * l - 1.0).abs())
    }
}

/// Relative luminance (WCAG) in 0..=1.
pub fn luminance([r, g, b]: Rgb) -> f32 {
    let lin = |c: u8| {
        let c = c as f32 / 255.0;
        if c <= 0.039_28 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_colour_image_gives_both_colours() {
        let img = RgbImage::from_fn(10, 10, |x, _| {
            if x < 7 {
                image::Rgb([200, 30, 30])
            } else {
                image::Rgb([20, 20, 220])
            }
        });
        let p = Palette::from_image(&img);
        assert_eq!(p.colors.first(), Some(&[200, 30, 30]));
        assert!(p.colors.contains(&[20, 20, 220]));
        assert_eq!(p.accent(), Some([200, 30, 30]));
    }

    #[test]
    fn round_trips_through_text() {
        let p = Palette {
            colors: vec![[1, 2, 3], [255, 128, 0]],
        };
        assert_eq!(p.to_string(), "#010203,#ff8000");
        assert_eq!(Palette::parse(&p.to_string()), p);
    }

    #[test]
    fn grey_image_still_has_an_accent() {
        let img = RgbImage::from_pixel(4, 4, image::Rgb([90, 90, 90]));
        assert_eq!(Palette::from_image(&img).accent(), Some([90, 90, 90]));
    }
}
