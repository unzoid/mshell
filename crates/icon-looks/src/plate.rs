use crate::{Look, Shade};

/// Distances in pixels, counted inwards from the finished square.
pub(crate) struct Edge {
    pub coverage: f32,
    pub light: f32,
}

impl Edge {
    pub fn at(x: f32, y: f32, side: f32, look: Look) -> Self {
        let u = x.min(side - x);
        let v = y.min(side - y);
        let depth = depth(u, v, side);
        let coverage = (depth + 0.5).clamp(0., 1.);
        if depth > 0.044 * side + 1. || coverage == 0. {
            return Self {
                coverage,
                light: 0.,
            };
        }

        // IconKit measures the light from the centre, even on the straight edges.
        let dx = x - side * 0.5;
        let dy = y - side * 0.5;
        let vertical = dy.abs() / (dx * dx + dy * dy).sqrt().max(0.01);
        let d = depth.max(0.);
        let unit = side / 1024.;
        let sharp = (10. * unit).max(1.);
        let line = (sharp + 0.5 - d).clamp(0., 1.) * (1. - 0.75 * (d / sharp).min(1.));
        let light = match look {
            Look::Default | Look::Dark => {
                let band = (1. - d / (40. * unit)).max(0.) * vertical;
                let bias = band / (1. + 10.5 * (1. - band));
                0.22 * line * (0.25 + 0.75 * vertical) + (if dy < 0. { 0.55 } else { 0.275 }) * bias
            }
            _ => {
                let (hard, soft) = match look {
                    Look::Tinted(Shade::Dark, _) if side >= 256. => (0.6, 0.25),
                    Look::Tinted(Shade::Dark, _) => (0.7, 0.3),
                    _ => (1.25, 0.5),
                };
                let band = (1. - d / (44. * unit)).max(0.)
                    * ((vertical - std::f32::consts::FRAC_1_SQRT_2) / 0.2929).max(0.);
                hard * line * (0.20 + 0.80 * vertical) + soft * band
            }
        };
        Self { coverage, light }
    }
}

// Along the diagonal the edge is 8 px in on the 104 px Finder. The last part
// flattens out gradually, beyond the nominal 0.26 radius. Tabulate the inset
// on lines parallel to the diagonal. The slope converts it to normal distance.
fn depth(x: f32, y: f32, side: f32) -> f32 {
    const INSET: [f32; 11] = [
        8.07, 6.17, 4.52, 3.13, 2.01, 1.19, 0.68, 0.34, 0.15, 0.04, 0.,
    ];
    let step = side / 26.;
    let t = (x - y).abs() / step;
    let i = t as usize;
    if i >= INSET.len() - 1 {
        return x.min(y);
    }
    let a = INSET[i];
    let b = INSET[i + 1];
    let m = if i == 0 {
        -2.
    } else {
        (b - INSET[i - 1]) * 0.5
    };
    let n = if i + 2 == INSET.len() {
        0.
    } else {
        (INSET[i + 2] - a) * 0.5
    };
    let c = 3. * (b - a) - 2. * m - n;
    let d = 2. * (a - b) + m + n;
    let f = t - i as f32;
    let height = a + f * (m + f * (c + f * d));
    let slope = (m + f * (2. * c + 3. * f * d)) / 4.;
    (x.min(y) - height * side / 104.) / ((1. + slope).powi(2) + slope * slope).sqrt()
}
