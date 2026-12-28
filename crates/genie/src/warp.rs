//! The long axis points towards the Dock. All coordinates are physical pixels.
use std::f64::consts::PI;

pub const GENIE_SECONDS: f64 = 0.5;
pub const SCALE_SECONDS: f64 = 0.2;
const QUANTUM_MS: f64 = 50.;
const BEND_POINTS: f64 = 16.;
const SLIDE_POINTS: f64 = 2.;
pub const BANDS: usize = 96;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Edge {
    #[default]
    Bottom,
    Left,
    Right,
}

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

impl Rect {
    pub fn towards(self, edge: Edge) -> Self {
        match edge {
            Edge::Bottom => self,
            Edge::Right => Self {
                left: self.top,
                right: self.bottom,
                top: self.left,
                bottom: self.right,
            },
            Edge::Left => Self {
                left: self.top,
                right: self.bottom,
                top: -self.right,
                bottom: -self.left,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    pub y: f64,
    pub left: f64,
    pub right: f64,
    pub v: f64,
}

#[derive(Debug)]
pub struct Band {
    pub start: Row,
    pub end: Row,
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

/// A band is a trapezoid. Its two rows are shared exactly with its neighbours.
/// The reference uses points. At 96 DPI each point is one screen pixel.
pub fn warp(progress: f64, window: Rect, tile: Rect) -> impl Iterator<Item = Band> {
    warp_at_scale(progress, window, tile, 1.)
}
pub(crate) fn warp_at_scale(
    progress: f64,
    window: Rect,
    tile: Rect,
    point: f64,
) -> impl Iterator<Item = Band> {
    let p = progress.clamp(0., 1.);
    let d = tile.top - window.top;
    // There is no funnel when the Dock lies behind the window.
    let f = (d > 0. && p > 0. && p < 1.).then(|| funnel(p, window, tile, point));
    let rounded = (d / point).round().max(1.) * point;
    let row = move |index: usize| {
        let v = index as f64 / BANDS as f64;
        if let Some(f) = &f {
            let y = mix(f.top, f.bottom, v);
            let k = if y < tile.top {
                ease((y - window.top) / rounded)
            } else {
                1.
            };
            Row {
                y,
                left: window.left + f.dl * k,
                right: window.right + f.dr * k,
                v,
            }
        } else {
            let b = scale(p, window, tile);
            Row {
                y: mix(b.start.y, b.end.y, v),
                v,
                ..b.start
            }
        }
    };
    (0..BANDS).map(move |i| Band {
        start: row(i),
        end: row(i + 1),
    })
}

pub fn scale(progress: f64, window: Rect, tile: Rect) -> Band {
    let t = ease(progress);
    let row = |v| Row {
        left: mix(window.left, tile.left, t),
        right: mix(window.right, tile.right, t),
        y: mix(
            mix(window.top, tile.top, t),
            mix(window.bottom, tile.bottom, t),
            v,
        ),
        v,
    };
    Band {
        start: row(0.),
        end: row(1.),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const W: Rect = Rect {
        left: -1112.,
        top: 102.,
        right: -412.,
        bottom: 613.,
    };
    const T: Rect = Rect {
        left: -240.,
        top: 890.,
        right: -150.,
        bottom: 956.,
    };
    #[test]
    fn endpoints() {
        for (t, r) in [(-0.2, W), (0., W), (1., T), (1.2, T)] {
            let whole = scale(t, W, T);
            assert_eq!(
                whole.start,
                Row {
                    left: r.left,
                    right: r.right,
                    y: r.top,
                    v: 0.
                }
            );
            assert_eq!(
                whole.end,
                Row {
                    left: r.left,
                    right: r.right,
                    y: r.bottom,
                    v: 1.
                }
            );
            assert_eq!(warp(t, W, T).next().unwrap().start, whole.start);
            assert_eq!(warp(t, W, T).last().unwrap().end, whole.end);
        }
    }
    #[test]
    fn joined_and_ordered() {
        for edge in [Edge::Bottom, Edge::Left, Edge::Right] {
            for i in 0..=100 {
                let mut last = None;
                for Band { start, end } in warp(i as f64 / 100., W.towards(edge), T.towards(edge)) {
                    if let Some(prev) = last {
                        assert_eq!(start, prev);
                    }
                    assert!(start.v < end.v && start.y < end.y && start.left < start.right);
                    last = Some(end);
                }
            }
        }
    }
    #[test]
    fn measured_mac_frames() {
        let w = Rect {
            left: 285.,
            top: 178.,
            right: 1185.,
            bottom: 778.,
        };
        for (ms, expected) in [
            (227.27, [219.64, 819.64, 678.21, -167.14]),
            (363.64, [673.71, 930.25, 690.63, -160.63]),
        ] {
            let p = ms / 500.;
            let width = 68. * ease(p) * 120. / 128. - 4.;
            let t = Rect {
                left: 1000. - width / 2.,
                right: 1000. + width / 2.,
                top: 883.75,
                bottom: 930.25,
            };
            let f = funnel(p, w, t, 1.);
            for (actual, reference) in [f.top, f.bottom, f.dl, f.dr].into_iter().zip(expected) {
                assert!((actual - reference).abs() < 0.01, "{actual} vs {reference}");
            }
            let start = warp(p, w, t).next().unwrap().start;
            let end = warp(p, w, t).last().unwrap().end;
            assert_eq!(start.y, f.top);
            assert_eq!(end.y, f.bottom);
            assert!((end.left - w.left - f.dl * ease((end.y - w.top) / 706.)).abs() < 1e-8);
        }
    }
    #[test]
    fn overlapping_dock_and_tiny_displacements_are_finite() {
        for d in [0., 1., 200., 511.] {
            let t = Rect {
                top: W.top + d,
                bottom: W.top + d + 48.,
                ..W
            };
            for band in warp(0.65, W, t) {
                assert!(band.start.left.is_finite() && band.start.y < band.end.y);
            }
        }
    }
}
