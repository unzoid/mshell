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
    radius: f32,
    black_sign: bool,
    picture: bool,
}

pub(crate) struct Row {
    y: f32,
    background: Rgb,
    right: Rgb,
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

fn disc_radius(source: &Source) -> Option<f32> {
    // A multicolour wheel, dial or glossy button needs its own outline.
    let outer = ring(source, 0.47);
    let across = ring(source, 0.44);
    let jumps = across
        .iter()
        .zip(&outer)
        .filter(|(a, b)| difference(**a, **b) > 30.)
        .count();
    let mismatch = across
        .iter()
        .enumerate()
        .filter(|(i, a)| difference(**a, across[(144 - i) % 96]) > 38.)
        .count();
    let detail = across
        .iter()
        .zip(across.iter().cycle().skip(1))
        .filter(|(a, b)| difference(**a, **b) > 24.)
        .count();
    if mismatch > 30 || detail > 9 {
        return None;
    }
    // A light keyline can be dropped, but keep a dial with its bezel.
    if jumps >= 90 && outer.iter().all(|c| low(*c) > 198.) {
        return Some(0.435);
    }
    (jumps <= 10).then_some(0.49)
}

#[derive(Default)]
struct SignStats {
    count: usize,
    pale: usize,
    black: usize,
    width: f32,
    offset: f32,
}

fn sign_stats(source: &Source, ground: Rgb, flat: bool) -> SignStats {
    if source.shape == Shape::Loose {
        return SignStats::default();
    }
    let (mut sx, mut sy) = (0., 0.);
    let mut left = 64;
    let mut right = 0;
    let (mut count, mut pale, mut black) = (0, 0, 0);
    for j in 0..64 {
        let v = (j as f32 + 0.5) / 64.;
        let bg = if source.shape == Shape::Disc && !flat {
            chord(source, ground, v)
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
                sx += u - 0.5;
                sy += v - 0.5;
                pale += usize::from(low(c) > 170.);
                black += usize::from(high(c) < 68.);
                left = left.min(i);
                right = right.max(i);
            }
        }
    }

    let width = if count == 0 {
        0.
    } else {
        (right + 1 - left) as f32 / 64.
    };
    SignStats {
        count,
        pale,
        black,
        width,
        offset: sx.hypot(sy) / count.max(1) as f32,
    }
}

impl<'a> Layers<'a> {
    pub fn new(mut source: Source<'a>) -> Self {
        let samples = ring(&source, 0.425);
        let ground = median(&samples);
        let matches = |c: &&Rgb| difference(**c, ground) < 5.;
        let flat = samples.iter().filter(matches).count() >= 90;
        let mut inset = 0.03;
        let mut radius = 0.49;

        if source.shape == Shape::Disc {
            match disc_radius(&source) {
                Some(r) => radius = r,
                None => source.shape = Shape::Loose,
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

        let sign = sign_stats(&source, ground, flat);
        let pale_sign = sign.pale * 2 > sign.count;
        let black_sign = sign.black * 2 > sign.count;
        // If only a folded corner differs, keep the page it belongs to.
        if source.shape == Shape::Plate && black_sign && sign.offset > 0.20 {
            source.shape = Shape::Loose;
        }
        let varied = samples
            .iter()
            .filter(|c| difference(**c, ground) > 40.)
            .count();
        let picture = source.shape == Shape::Plate
            && luma(ground) > 75.
            && (varied > 60 || (varied > 20 && !pale_sign && !black_sign));
        let scale = match source.shape {
            Shape::Disc if sign.count > 25 => (0.735 / sign.width).clamp(1., 1.24),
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
            radius,
            black_sign,
            picture,
        }
    }

    pub fn row(&self, y: f32) -> Row {
        let background = if self.source.shape == Shape::Disc && !self.flat {
            chord(&self.source, self.ground, 0.5 + (y - 0.5) / self.scale)
        } else {
            self.ground
        };
        if self.source.shape == Shape::Plate
            && self.pale_sign
            && !self.flat
            && luma(background) > 55.
        {
            let v = y.clamp(0.10, 0.90);
            let edge = |u| {
                let c = self.square(u, v);
                if low(c) > low(background) + 88. {
                    background
                } else {
                    c
                }
            };
            Row {
                y,
                background: edge(0.105),
                right: edge(0.895),
            }
        } else {
            Row {
                y,
                background,
                right: background,
            }
        }
    }

    pub fn casts_shadow(&self) -> bool {
        self.source.shape == Shape::Loose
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
            0.20 + 0.76 * light + 0.12 * (high(c) - low(c)) / 255.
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
        if (u - 0.5).abs() > 0.10 && (v - 0.5).abs() > 0.10 {
            let dx = (0.5 - u).signum() * self.inset * 0.72;
            let dy = (0.5 - v).signum() * self.inset * 0.72;
            for _ in 0..36 {
                if self.source.pixel(u - dx, v - dy).alpha() > 242 {
                    break;
                }
                u += 0.005 * dx.signum();
                v += 0.005 * dy.signum();
            }
        }
        self.source.sample(u, v).0
    }

    fn disc(&self, x: f32, y: f32, bg: Rgb) -> Rgb {
        let u = (x - 0.5) / self.scale;
        let v = (y - 0.5) / self.scale;
        if u * u + v * v > self.radius * self.radius {
            // Carry an arm that crosses the old circle out to the edge.
            if self.radius > 0.48 && v.abs() < 0.4 && !self.flat {
                let end = (self.radius * self.radius - v * v).sqrt() * u.signum();
                let c = self.source.sample(0.5 + end, 0.5 + v).0;
                if difference(c, bg) > 60. { c } else { bg }
            } else {
                bg
            }
        } else {
            self.source.sample(0.5 + u, 0.5 + v).0
        }
    }

    fn pale(&self, c: Rgb, bg: Rgb, y: f32) -> (Rgb, f32, f32) {
        let base = luma(bg);
        let mut color = c;
        // A light glyph on colour. The darkest channel gives the most
        // separation, even on a bright blue plate.
        let strength = ((low(c) - low(bg) - 5.) / (244. - low(bg)).max(25.)).clamp(0., 1.);
        let shaped = self.source.shape == Shape::Plate && !self.flat && luma(self.ground) > 55.;
        let a = if shaped {
            // A coloured highlight on the ground is still saturated.
            // A pale sign loses chroma even where its lower half is in shade.
            let achromatic = 1. - (high(c) - low(c)) / (high(bg) - low(bg)).max(25.);
            let separation = (0.6 * strength + 0.4 * achromatic).min(1.5 * strength);
            ((separation - 0.18) * 5.).clamp(0., 1.)
        } else {
            (strength * 1.2).min(1.)
        };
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
        let tone = if shaped {
            a * (0.62 + 0.38 * strength)
        } else {
            strength
        };
        if self.source.shape == Shape::Disc && self.flat {
            let ink = mix([255.; 3], bg, 0.21 * y * y);
            color = mix(bg, ink, strength);
        }
        (color, a, tone)
    }

    pub fn at(&self, x: f32, row: &Row) -> Sample {
        let y = row.y;
        let bg = mix(row.background, row.right, (x - 0.105) / 0.79);
        let c = match self.source.shape {
            Shape::Loose => return self.loose(x, y),
            Shape::Plate => self.square(x, y),
            Shape::Disc => self.disc(x, y, bg),
        };
        let light = luma(c);
        let base = luma(bg);
        let delta = difference(c, bg);
        if self.picture {
            let tone = ((light - 40.) / 185.).clamp(0., 1.);
            return Sample {
                color: c,
                dark: mix([49. - 29. * y; 3], c, tone.sqrt()),
                mono: tone,
                alpha: 1.,
            };
        }
        let mut color = c;
        let (alpha, mono) = if self.pale_sign && low(self.ground) < 150. {
            let (lit, a, tone) = self.pale(c, bg, y);
            color = lit;
            (a, tone)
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
        let dark = if luma(self.ground) < 72. && high(self.ground) < 135. {
            color
        } else if self.black_sign {
            mix([49. - 29. * y; 3], [240.; 3], alpha)
        } else {
            let plate = [49. - 29. * y; 3];
            let ink = if self.pale_sign {
                mix([245.; 3], c, (3. * alpha - 2.).max(0.))
            } else {
                c
            };
            mix(plate, ink, alpha)
        };
        Sample {
            color,
            dark,
            mono,
            alpha,
        }
    }
}
