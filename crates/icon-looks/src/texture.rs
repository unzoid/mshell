use crate::{source::Source, split::Layers};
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
        let mut pixels = Vec::with_capacity(side * side);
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

        Some(Self { side, pixels })
    }

    /// Average the exact area covered by a destination pixel. For enlargement
    /// use a one-texel footprint, which gives ordinary bilinear interpolation.
    pub fn resized(&self, side: usize) -> Vec<[f32; 8]> {
        let scale = self.side as f32 / side as f32;
        let width = scale.max(1.);
        let spans: Vec<_> = (0..side)
            .map(|p| {
                let left =
                    ((p as f32 + 0.5) * scale - 0.5 * width).clamp(0., self.side as f32 - width);
                let right = left + width;
                (left as usize..(right.ceil() as usize).min(self.side))
                    .map(|i| {
                        let overlap = right.min((i + 1) as f32) - left.max(i as f32);
                        (i, overlap / width)
                    })
                    .collect::<Vec<_>>()
            })
            .collect();

        let mut out = Vec::with_capacity(side * side);
        for rows in &spans {
            for cols in &spans {
                let mut sample = [0.; 8];
                for &(y, wy) in rows {
                    for &(x, wx) in cols {
                        let pixel = self.pixels[y * self.side + x];
                        let weight = wy * wx;
                        for c in 0..8 {
                            sample[c] += pixel[c] as f32 * weight;
                        }
                    }
                }
                out.push(sample);
            }
        }
        out
    }
}
