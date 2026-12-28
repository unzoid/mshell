use crate::color::{Rgb, luma};
use tiny_skia::{Pixmap, PremultipliedColorU8};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shape {
    Plate,
    Disc,
    Loose,
}

pub(crate) struct Source<'a> {
    pixels: &'a [PremultipliedColorU8],
    stride: usize,
    pub w: usize,
    pub h: usize,
    pub shape: Shape,
    pub center: [f32; 2],
    pub white: bool,
    pub black: bool,
}

impl<'a> Source<'a> {
    pub fn crop(image: &'a Pixmap) -> Option<Self> {
        let stride = image.width() as usize;
        let pixels = image.pixels();
        // The grey frame Windows adds to a tiny icon has alpha up to 77.
        let peak = pixels.iter().map(|p| p.alpha()).max()?;
        if peak == 0 {
            return None;
        }
        let cutoff = peak.min(144);
        let mut left = stride;
        let mut top = image.height() as usize;
        let (mut right, mut bottom) = (0, 0);
        for (i, p) in pixels.iter().enumerate() {
            if p.alpha() >= cutoff {
                left = left.min(i % stride);
                right = right.max(i % stride);
                top = top.min(i / stride);
                bottom = bottom.max(i / stride);
            }
        }
        let w = right + 1 - left;
        let h = bottom + 1 - top;
        let pixels = &pixels[top * stride + left..];
        let mut count = 0;
        let mut errors = 0;
        let mut missing = 0;
        let (mut sx, mut sy, mut white, mut black) = (0., 0., 0, 0);
        for y in 0..h {
            for x in 0..w {
                let p = pixels[y * stride + x];
                let u = (x as f32 + 0.5) / w as f32 - 0.5;
                let v = (y as f32 + 0.5) / h as f32 - 0.5;
                let solid = p.alpha() >= cutoff;
                let inside = u * u + v * v <= 0.25;
                errors += usize::from(solid != inside);
                missing += usize::from(!solid && inside);
                if solid {
                    count += 1;
                    sx += u;
                    sy += v;
                    let light = luma(straight(p));
                    white += usize::from(light > 228.);
                    black += usize::from(light < 65.);
                }
            }
        }
        let area = (w * h) as f32;
        let n = count as f32;
        let aspect = w.min(h) as f32 / w.max(h) as f32;
        let shape = if aspect < 0.948 || peak < 200 {
            Shape::Loose
        } else if aspect > 0.985
            && (n / area > 0.915
                || (n / area > 0.81
                    && missing as f32 / area < 0.003
                    && sx.abs() + sy.abs() < 0.008 * n))
        {
            Shape::Plate
        } else if errors as f32 / area < 0.021 {
            Shape::Disc
        } else {
            Shape::Loose
        };
        Some(Self {
            pixels,
            stride,
            w,
            h,
            shape,
            center: [sx / n, sy / n].map(|s| (0.5 + 0.55 * s).clamp(0.45, 0.55)),
            white: white as f32 > 0.96 * n,
            black: black as f32 > 0.93 * n,
        })
    }

    pub fn pixel(&self, u: f32, v: f32) -> PremultipliedColorU8 {
        let x = ((u * self.w as f32) as usize).min(self.w - 1);
        let y = ((v * self.h as f32) as usize).min(self.h - 1);
        self.pixels[y * self.stride + x]
    }

    // Interpolate premultiplied samples first. Unmultiplying before filtering
    // would pull black from transparent pixels into the edge.
    pub fn sample(&self, u: f32, v: f32) -> (Rgb, f32) {
        let x = u * self.w as f32 - 0.5;
        let y = v * self.h as f32 - 0.5;
        let (i, j) = (x.floor() as isize, y.floor() as isize);
        let (fx, fy) = (x - i as f32, y - j as f32);
        let mut color = [0.; 3];
        let mut a = 0.;
        for (y, wy) in [(j, 1. - fy), (j + 1, fy)] {
            for (x, wx) in [(i, 1. - fx), (i + 1, fx)] {
                if x as usize >= self.w || y as usize >= self.h {
                    continue;
                }
                let p = self.pixels[y as usize * self.stride + x as usize];
                let weight = wx * wy;
                a += weight * p.alpha() as f32;
                color[0] += weight * p.red() as f32;
                color[1] += weight * p.green() as f32;
                color[2] += weight * p.blue() as f32;
            }
        }
        (color.map(|c| c * 255. / a.max(0.001)), a / 255.)
    }
}

pub(crate) fn straight(p: PremultipliedColorU8) -> Rgb {
    let scale = 255. / p.alpha().max(1) as f32;
    [p.red(), p.green(), p.blue()].map(|c| c as f32 * scale)
}
