use crate::{
    source::Source,
    split::{Layers, Sample},
};
use tiny_skia::Pixmap;

type Texel = [u8; 8];

pub(crate) struct Texture {
    side: usize,
    pixels: Vec<Texel>,
}

fn byte(x: f32) -> u8 {
    (x + 0.5) as u8
}

// A soft contact shadow separates white pages and pale tools from the new
// plate. Sum the coverage once so the blur costs the same at every size.
fn shadow(pixels: &mut [Texel], side: usize) {
    let stride = side + 1;
    let mut sum = vec![0u32; stride * stride];
    for y in 0..side {
        let mut row = 0;
        for x in 0..side {
            row += pixels[y * side + x][7] as u32;
            sum[(y + 1) * stride + x + 1] = sum[y * stride + x + 1] + row;
        }
    }
    let r = side / 32;
    for y in r..side - r {
        let top = y.saturating_sub(r + r / 2) * stride;
        let bottom = (y + r - r / 2) * stride;
        for x in r..side - r {
            let area =
                sum[bottom + x + r] + sum[top + x - r] - sum[top + x + r] - sum[bottom + x - r];
            let pixel = &mut pixels[y * side + x];
            let shade = area as f32 / (4 * r * r) as f32 * (1. - pixel[7] as f32 / 255.) * 0.26;
            for c in &mut pixel[..3] {
                *c = byte(*c as f32 - shade);
            }
        }
    }
}

impl Texture {
    pub fn from_icon(image: &Pixmap) -> Option<Self> {
        let src = Source::crop(image)?;
        let side = src.w.max(src.h).clamp(64, 256).next_power_of_two();
        let layers = Layers::new(src);
        let mut pixels = Vec::with_capacity(side * side * 4 / 3);
        for y in 0..side {
            let row = layers.row((y as f32 + 0.5) / side as f32);
            for x in 0..side {
                let s = layers.at((x as f32 + 0.5) / side as f32, &row);
                let [r, g, b] = s.color.map(byte);
                let [dr, dg, db] = s.dark.map(byte);
                pixels.push([
                    r,
                    g,
                    b,
                    dr,
                    dg,
                    db,
                    byte(s.mono * 255.),
                    byte(s.alpha * 255.),
                ]);
            }
        }

        if layers.casts_shadow() {
            shadow(&mut pixels, side);
        }

        // Box filter once at load time. At small sizes a single bilinear
        // lookup in the original loses thin strokes as the Dock zooms.
        let mut n = side;
        while n > 32 {
            let offset = pixels.len() - n * n;
            for y in (0..n).step_by(2) {
                for x in (0..n).step_by(2) {
                    let i = offset + y * n + x;
                    let average = std::array::from_fn(|c| {
                        let sum = pixels[i][c] as u16
                            + pixels[i + 1][c] as u16
                            + pixels[i + n][c] as u16
                            + pixels[i + n + 1][c] as u16;
                        ((sum + 2) / 4) as u8
                    });
                    pixels.push(average);
                }
            }
            n /= 2;
        }
        Some(Self { side, pixels })
    }

    pub fn level(&self, side: u32) -> Level<'_> {
        let mut n = self.side;
        let mut pixels = &self.pixels[..];
        while n > 32 && n as f32 > side as f32 * 1.6 {
            pixels = &pixels[n * n..];
            n /= 2;
        }
        Level { n, pixels }
    }
}

pub(crate) struct Level<'a> {
    n: usize,
    pixels: &'a [Texel],
}

impl Level<'_> {
    pub fn sample(&self, x: f32, y: f32) -> Sample {
        let n = self.n;
        let coord = |p: f32| {
            let f = (p * n as f32 - 0.5).clamp(0., (n - 1) as f32);
            let i = (f as usize).min(n - 2);
            (i, f - i as f32)
        };
        let (u, fx) = coord(x);
        let (v, fy) = coord(y);
        let i = u + v * n;
        let read = |c: usize| {
            let lerp = |j: usize| {
                let a = self.pixels[j][c] as f32;
                a + (self.pixels[j + 1][c] as f32 - a) * fx
            };
            let a = lerp(i);
            a + (lerp(i + n) - a) * fy
        };
        Sample {
            color: [read(0), read(1), read(2)],
            dark: [read(3), read(4), read(5)],
            mono: read(6) / 255.,
            alpha: read(7) / 255.,
        }
    }
}
