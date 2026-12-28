//! How a window bends on its way to the Dock below it. All coordinates are physical pixels.
use std::f64::consts::PI;

pub const GENIE_SECONDS: f64 = 0.5;
pub const SCALE_SECONDS: f64 = 0.2;
const QUANTUM_MS: f64 = 50.;
const BEND_POINTS: f64 = 16.;
const SLIDE_POINTS: f64 = 2.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Effect {
    #[default]
    Genie,
    Scale,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}
pub fn ease(t: f64) -> f64 {
    (1. - (PI * t.clamp(0., 1.)).cos()) / 2.
}

impl Effect {
    pub fn seconds(self) -> f64 {
        match self {
            Self::Genie => GENIE_SECONDS,
            Self::Scale => SCALE_SECONDS,
        }
    }
}

struct Funnel {
    top: f64,
    bottom: f64,
    dl: f64,
    dr: f64,
}
fn funnel(p: f64, w: Rect, t: Rect, point: f64) -> Funnel {
    let distance = t.top - w.top;
    let height = w.bottom - w.top;
    let a = t.left - w.left;
    let b = t.right - w.right;
    let steps = |length: f64| QUANTUM_MS * (length / point).ln_1p().floor();
    let bend_time = steps((a.abs() + b.abs()) / BEND_POINTS);
    let slide_time = steps(distance / SLIDE_POINTS);
    let contact = slide_time
        * (1. - 2. * (distance - height) / distance)
            .clamp(-1., 1.)
            .acos()
        / PI;
    let delay = (bend_time - contact).max(0.);
    let clock = p * (slide_time + delay);
    let phase = |time: f64, duration: f64| {
        if duration == 0. {
            ease(p)
        } else {
            ease(time / duration)
        }
    };
    let bend = phase(clock, bend_time.max(contact));
    let slide = phase(clock - delay, slide_time);
    let top = w.top + distance * slide;
    Funnel {
        top,
        bottom: (top + height).min(t.bottom),
        dl: a * bend,
        dr: b * bend,
    }
}

/// Rows of the window stay straight. Their ends lie on two curves.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Shape {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
    /// How far the ends go at the lower end of the curves.
    pub dl: f32,
    pub dr: f32,
    /// Where the curves begin, how long they are, and from where on they are straight.
    pub from: f32,
    pub long: f32,
    pub until: f32,
}

impl Shape {
    /// The ends of a row. The shader does the same.
    #[cfg(test)]
    fn ends(&self, y: f64) -> (f64, f64) {
        let k = if y < f64::from(self.until) {
            ease((y - f64::from(self.from)) / f64::from(self.long))
        } else {
            1.
        };
        (
            f64::from(self.left) + f64::from(self.dl) * k,
            f64::from(self.right) + f64::from(self.dr) * k,
        )
    }
}

/// `point` is how many pixels a point has, which the durations were measured in.
pub fn shape(progress: f64, window: Rect, tile: Rect, effect: Effect, point: f64) -> Shape {
    let p = progress.clamp(0., 1.);
    let d = tile.top - window.top;
    // There is no funnel when the Dock lies behind the window.
    if effect == Effect::Genie && d > 0. && p > 0. && p < 1. {
        let f = funnel(p, window, tile, point);
        return Shape {
            top: f.top as f32,
            bottom: f.bottom as f32,
            left: window.left as f32,
            right: window.right as f32,
            dl: f.dl as f32,
            dr: f.dr as f32,
            from: window.top as f32,
            long: ((d / point).round().max(1.) * point) as f32,
            until: tile.top as f32,
        };
    }
    let t = ease(p);
    Shape {
        top: mix(window.top, tile.top, t) as f32,
        bottom: mix(window.bottom, tile.bottom, t) as f32,
        left: mix(window.left, tile.left, t) as f32,
        right: mix(window.right, tile.right, t) as f32,
        dl: 0.,
        dr: 0.,
        from: 0.,
        long: 1.,
        until: f32::MIN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const W: Rect = Rect {
        left: 285.,
        top: 178.,
        right: 1185.,
        bottom: 778.,
    };
    const T: Rect = Rect {
        left: 966.,
        top: 883.75,
        right: 1034.,
        bottom: 930.25,
    };

    #[test]
    fn it_begins_as_the_window_and_ends_as_the_tile() {
        for effect in [Effect::Genie, Effect::Scale] {
            for (t, r) in [(-0.2, W), (0., W), (1., T), (1.2, T)] {
                let s = shape(t, W, T, effect, 1.);
                assert_eq!(f64::from(s.top), r.top);
                assert_eq!(f64::from(s.bottom), r.bottom);
                assert_eq!(s.ends(s.bottom.into()), (r.left, r.right));
            }
        }
    }

    #[test]
    fn measured_mac_frames() {
        for (ms, expected) in [
            (227.27, [219.64, 819.64, 678.21, -167.14]),
            (363.64, [673.71, 930.25, 690.63, -160.63]),
        ] {
            let p = ms / 500.;
            let width = 68. * ease(p) * 120. / 128. - 4.;
            let t = Rect {
                left: 1000. - width / 2.,
                right: 1000. + width / 2.,
                ..T
            };
            let f = funnel(p, W, t, 1.);
            for (actual, reference) in [f.top, f.bottom, f.dl, f.dr].into_iter().zip(expected) {
                assert!((actual - reference).abs() < 0.01, "{actual} vs {reference}");
            }
            let s = shape(p, W, t, Effect::Genie, 1.);
            let y = f64::from(s.top);
            let left = W.left + f.dl * ease((y - W.top) / 706.);
            assert!((s.ends(y).0 - left).abs() < 0.001);
        }
    }

    #[test]
    fn a_window_over_the_dock_still_has_a_shape() {
        for d in [0., 1., 200., 511.] {
            let t = Rect {
                top: W.top + d,
                bottom: W.top + d + 48.,
                ..W
            };
            let s = shape(0.65, W, t, Effect::Genie, 1.);
            assert!(s.top < s.bottom && s.ends(s.top.into()).0.is_finite());
        }
    }
}
