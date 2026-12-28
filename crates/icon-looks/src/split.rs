use crate::{
    color::{Rgb, difference, high, low, luma, mix},
    source::{Shape, Source, straight},
};

pub(crate) struct Layers<'a> {
    source: Source<'a>,
    ground: Rgb,
    flat: bool,
    inset: f32,
    scale: f32,
    pale_sign: bool,
    black_sign: bool,
}

pub(crate) struct Row {
    y: f32,
    background: Rgb,
}

pub(crate) struct Sample {
    pub color: Rgb,
    pub dark: Rgb,
    pub mono: f32,
    pub alpha: f32,
}

fn median(colors: &[Rgb]) -> Rgb {
    std::array::from_fn(|i| {
        let mut channel: Vec<_> = colors.iter().map(|c| c[i]).collect();
        let mid = channel.len() / 2;
        *channel.select_nth_unstable_by(mid, f32::total_cmp).1
    })
}

fn ring(src: &Source, radius: f32) -> Vec<Rgb> {
    (0..96)
        .map(|i| {
            let (s, c) = (std::f32::consts::TAU * i as f32 / 96.).sin_cos();
            straight(src.pixel(0.5 + radius * c, 0.5 + radius * s))
        })
        .collect()
}

// The left and right ends of a chord usually tell us the colour of the
// ground. A stroke can run all the way to one side of the disc.
fn chord(src: &Source, base: Rgb, y: f32) -> Rgb {
    let dy = (y - 0.5).clamp(-0.45, 0.45);
    let dx = (0.45_f32.powi(2) - dy * dy).max(0.).sqrt();
    let a = straight(src.pixel(0.5 - dx, 0.5 + dy));
    let b = straight(src.pixel(0.5 + dx, 0.5 + dy));
    if difference(a, b) < 25. {
        mix(a, b, 0.5)
    } else if difference(a, base) < difference(b, base) {
        a
    } else {
        b
    }
}

impl<'a> Layers<'a> {
    pub fn new(mut source: Source<'a>) -> Self {
        let samples = ring(&source, 0.425);
        let ground = median(&samples);
        let matches = |c: &&Rgb| difference(**c, ground) < 5.;
        let flat = samples.iter().filter(matches).count() >= 90;
        let mut inset = 0.024;

        if source.shape == Shape::Disc {
            // A multicolour wheel, dial or glossy button needs its own outline.
            let outer = ring(&source, 0.45);
            let mismatch = outer
                .iter()
                .zip(outer.iter().rev().cycle().skip(47))
                .filter(|(a, b)| difference(**a, **b) > 38.)
                .count();
            if mismatch > 30 || difference(median(&outer), ground) > 65. {
                source.shape = Shape::Loose;
            }
        }
        if source.shape == Shape::Plate {
            // A solid stripe all around the outside is a baked-in frame.
            let sides = [[0.04, 0.5], [0.96, 0.5], [0.5, 0.04], [0.5, 0.96]];
            if sides
                .iter()
                .all(|&[u, v]| difference(straight(source.pixel(u, v)), ground) > 85.)
                && flat
            {
                inset = 0.07;
            }
        }

        let mut left = 64;
        let mut right = 0;
        let (mut count, mut pale, mut black) = (0, 0, 0);
        for j in 0..64 {
            let v = (j as f32 + 0.5) / 64.;
            let bg = if source.shape == Shape::Disc && !flat {
                chord(&source, ground, v)
            } else {
                ground
            };
            for i in 0..64 {
                let u = (i as f32 + 0.5) / 64.;
                let r = (u - 0.5).powi(2) + (v - 0.5).powi(2);
                if r > 0.46 * 0.46 {
                    continue;
                }
                let c = straight(source.pixel(u, v));
                if difference(c, bg) > 72. {
                    count += 1;
                    pale += usize::from(low(c) > 170.);
                    black += usize::from(high(c) < 68.);
                    left = left.min(i);
                    right = right.max(i);
                }
            }
        }
        let pale_sign = pale * 2 > count;
        let black_sign = black * 2 > count;
        let scale = match source.shape {
            Shape::Disc if count > 25 => (0.735 * 64. / (right + 1 - left) as f32).clamp(1., 1.24),
            Shape::Loose => 0.73,
            _ => 1.,
        };
        Self {
            source,
            ground,
            flat,
            inset,
            scale,
            pale_sign,
            black_sign,
        }
    }

    pub fn row(&self, y: f32) -> Row {
        let background = if self.source.shape == Shape::Disc && !self.flat {
            chord(&self.source, self.ground, 0.5 + (y - 0.5) / self.scale)
        } else {
            self.ground
        };
        Row { y, background }
    }

    fn loose(&self, x: f32, y: f32) -> Sample {
        let src = &self.source;
        let side = src.w.max(src.h) as f32 / self.scale;
        let u = src.center[0] + (x - 0.5) * side / src.w as f32;
        let v = src.center[1] + (y - 0.5) * side / src.h as f32;
        let (c, alpha) = src.sample(u, v);
        let light = luma(c) / 255.;
        let ink = if src.white { [31.; 3] } else { c };
        let night = if src.black { [239.; 3] } else { c };
        let tone = if src.black || src.white {
            1.
        } else {
            0.12 + 0.81 * light + 0.10 * (high(c) - low(c)) / 255.
        };
        Sample {
            color: mix([255. - 19. * y; 3], ink, alpha),
            dark: mix([49. - 29. * y; 3], night, alpha),
            mono: alpha * tone,
            alpha,
        }
    }

    fn square(&self, x: f32, y: f32) -> Rgb {
        // Continue the last interior colour outwards, including where the
        // old corner was rounder than ours. Leave the centre at its own size.
        let mut u = x.clamp(self.inset, 1. - self.inset);
        let mut v = y.clamp(self.inset, 1. - self.inset);
        if (u - 0.5).abs() > 0.22 && (v - 0.5).abs() > 0.22 {
            let dx = (0.5 - u).signum() * self.inset * 0.72;
            let dy = (0.5 - v).signum() * self.inset * 0.72;
            for _ in 0..20 {
                if self.source.pixel(u - dx, v - dy).alpha() > 242 {
                    break;
                }
                u += 0.005 * dx.signum();
                v += 0.005 * dy.signum();
            }
        }
        self.source.sample(u, v).0
    }

    pub fn at(&self, x: f32, row: &Row) -> Sample {
        let Row { y, background: bg } = *row;
        let c = match self.source.shape {
            Shape::Loose => return self.loose(x, y),
            Shape::Plate => self.square(x, y),
            Shape::Disc => {
                let u = (x - 0.5) / self.scale;
                let v = (y - 0.5) / self.scale;
                if u * u + v * v > 0.48 * 0.48 {
                    bg
                } else {
                    self.source.sample(0.5 + u, 0.5 + v).0
                }
            }
        };
        let light = luma(c);
        let base = luma(bg);
        let delta = difference(c, bg);
        let mut color = c;
        let (alpha, mono) = if self.pale_sign && low(bg) < 150. {
            // A light glyph on colour. The darkest channel gives the most
            // separation, even on a bright blue plate.
            let strength = ((low(c) - low(bg) - 5.) / (244. - low(bg))).clamp(0., 1.);
            let a = (strength * 1.65).min(1.);
            if self.flat
                && base < 115.
                && base > 55.
                && high(bg) - low(bg) > 90.
                && self.source.shape == Shape::Plate
            {
                // Flat, saturated grounds get the deep top and pale reflection
                // of a coloured glass plate.
                let top = bg.map(|k| (k * 0.51 - 13.).max(0.));
                let bottom = mix(bg, [255.; 3], 0.17);
                let t = ((y - 0.065) / 0.88).clamp(0., 1.);
                let plate = mix(top, bottom, t);
                let sign = mix([255.; 3], bottom, 0.6 * y * y);
                color = mix(plate, sign, strength);
            }
            (a, strength)
        } else if self.black_sign {
            let a = ((base - light) / (base - 20.).max(1.)).clamp(0., 1.);
            (a, a)
        } else {
            let a = ((delta - 14.) / 64.).clamp(0., 1.);
            let tone = if base < 100. {
                ((light - base).abs() * 0.8 + delta * 0.35) / (255. - base)
            } else {
                0.18 + 0.60 * light / 255. + 0.22 * delta / 255.
            };
            (a, a * tone.clamp(0., 1.))
        };
        let dark = if luma(self.ground) < 72. {
            color
        } else if self.black_sign {
            mix([49. - 29. * y; 3], [240.; 3], alpha)
        } else {
            // Recover premultiplied ink before exchanging its background.
            let plate = 49. - 29. * y;
            std::array::from_fn(|i| c[i] + (plate - bg[i]) * (1. - alpha))
        };
        Sample {
            color,
            dark,
            mono,
            alpha,
        }
    }
}
