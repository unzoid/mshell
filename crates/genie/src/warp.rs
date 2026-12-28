//! The long axis points towards the Dock. All coordinates are physical pixels.
pub const SECONDS: f64 = 0.50;
const BEND_END: f64 = 0.46;
const SLIDE_START: f64 = 0.40;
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
fn smooth(t: f64) -> f64 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}
fn bend(t: f64) -> f64 {
    smooth(t / BEND_END)
}
fn slide(t: f64) -> f64 {
    smooth((t - SLIDE_START) / (1. - SLIDE_START))
}

/// A band is a trapezoid. Its two rows are shared exactly with its neighbours.
pub fn warp(progress: f64, window: Rect, tile: Rect) -> impl Iterator<Item = Band> {
    let b = if tile.top > window.top {
        bend(progress)
    } else {
        smooth(progress)
    };
    let s = if tile.top > window.top {
        slide(progress)
    } else {
        b
    };
    let top = mix(window.top, tile.top, s);
    let bottom = mix(window.bottom, tile.bottom, b);
    let row = move |index: usize| {
        let v = index as f64 / BANDS as f64;
        let y = mix(top, bottom, v);
        let width = if tile.top > window.top {
            b * smooth((y - window.top) / (tile.top - window.top))
        } else {
            smooth(progress)
        };
        Row {
            y,
            left: mix(window.left, tile.left, width),
            right: mix(window.right, tile.right, width),
            v,
        }
    };
    (0..BANDS).map(move |i| Band {
        start: row(i),
        end: row(i + 1),
    })
}

pub fn scale(progress: f64, window: Rect, tile: Rect) -> Band {
    let t = smooth(progress);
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
    fn top_waits_and_bottom_stays() {
        let first = warp(0.3, W, T).next().unwrap();
        assert_eq!(first.start.y, W.top);
        assert!(warp(0.3, W, T).last().unwrap().end.left > W.left);
        let second = warp(0.7, W, T).last().unwrap();
        assert_eq!(second.end.y, T.bottom);
        assert_eq!(second.end.right, T.right);
    }
}
