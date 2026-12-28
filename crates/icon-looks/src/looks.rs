use crate::{
    Look, Shade,
    color::{Rgb, high, mix},
    plate::Edge,
    texture::Texture,
};
use tiny_skia::Pixmap;

struct Glass {
    ground: Rgb,
    opacity: f32,
    ink: Rgb,
    kind: Kind,
}

#[derive(PartialEq)]
enum Kind {
    /// What is on it is glass that glows, and takes on the colour of what is behind it.
    Clear,
    Tinted,
    Light,
}

impl Glass {
    fn new(look: Look) -> Option<Self> {
        let (ground, opacity, ink) = match look {
            Look::Clear(Shade::Dark) => ([0.; 3], 0.54, [255.; 3]),
            Look::Tinted(Shade::Dark, tint) => {
                let ink = tint.map(f32::from);
                // Even the black end of the picker needs a visible sign.
                let lift = (120. - high(ink)).max(0.) / 255.;
                ([0.; 3], 0.54, mix(ink, [255.; 3], lift))
            }
            Look::Clear(Shade::Light) => ([127.5; 3], 0.64, [255.; 3]),
            Look::Tinted(Shade::Light, tint) => {
                // IconKit mixes nine tenths of the tint with middle grey in linear light.
                let plate = tint.map(|c| {
                    let linear = ((c as f32 / 255. + 0.055) / 1.055).powf(2.4);
                    255. * (1.055 * (0.9 * linear + 0.1 * 0.214).powf(1. / 2.4) - 0.055)
                });
                (plate, 0.82, [255.; 3])
            }
            _ => return None,
        };
        Some(Self {
            ground,
            opacity,
            ink,
            kind: match look {
                Look::Clear(Shade::Dark) => Kind::Clear,
                Look::Tinted(Shade::Dark, _) => Kind::Tinted,
                _ => Kind::Light,
            },
        })
    }

    fn pixel(&self, mono: f32, y: f32, rim: f32) -> (Rgb, f32) {
        let strength = match self.kind {
            Kind::Clear => (mono * (0.69 - 0.17 * y * y) + 0.18 * rim).min(1.),
            Kind::Tinted => {
                let plate = 0.15 * (1. - y);
                (mono * (1. - 0.20 * y * y) + plate * (1. - mono) + 0.70 * rim).min(1.12)
            }
            Kind::Light => (mono * (0.8506 * 1.087 - 0.46 * y * y) + 0.18 * rim).min(1.),
        };
        // White at alpha v over b gives v + b(1-v), exactly Screen.
        // For a colour, use the brightest channel to keep RGB premultiplied.
        let ink = self.ink.map(|c| (c * strength).min(255.));
        let a = high(ink) / 255.;
        if self.kind == Kind::Clear {
            // More light than it covers, which adds it to what is behind.
            return (ink, self.opacity * (1. - mono.min(1.)));
        }
        let behind = self.opacity * (1. - a);
        (
            std::array::from_fn(|i| ink[i] + self.ground[i] * behind),
            a + behind,
        )
    }
}

pub fn paint(texture: &Texture, look: Look, art: &mut Pixmap) {
    let side = art.width();
    let n = side as usize;
    let samples = texture.resized(n);
    let glass = Glass::new(look);
    let size = side as f32;
    for (j, row) in art
        .data_mut()
        .chunks_exact_mut(4 * side as usize)
        .enumerate()
    {
        let y = j as f32 + 0.5;
        let v = y / size;
        for (i, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = i as f32 + 0.5;
            let edge = Edge::at(x, y, size, look);
            if edge.coverage == 0. {
                continue;
            }
            let [r, g, b, dr, dg, db, mono, alpha] = samples[j * n + i];
            let top = samples[j.saturating_sub(1) * n + i][7];
            let bottom = samples[(j + 1).min(n - 1) * n + i][7];
            let glint = (alpha - top.min(bottom)).max(0.) / 255.;
            let (rgb, alpha) = if let Some(glass) = &glass {
                glass.pixel(mono / 255. + glint * 0.28, v, edge.light)
            } else {
                let c = if look == Look::Dark {
                    [dr, dg, db]
                } else {
                    [r, g, b]
                };
                let lit = (edge.light + 0.14 * glint).min(1.);
                (mix(c, [255.; 3], lit), 1.)
            };
            let a = (255. * alpha * edge.coverage + 0.5) as u8;
            let most = if look == Look::Clear(Shade::Dark) {
                255
            } else {
                a
            };
            pixel[3] = a;
            for k in 0..3 {
                pixel[k] = ((rgb[k] * edge.coverage + 0.5) as u8).min(most);
            }
        }
    }
}
