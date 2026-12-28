//! Where everything in the Dock is, in points. `x` counts from the middle of the resting Dock.
//! The numbers are those of the Dock of macOS 27, which measures everything by the tiles.
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};

/// Around the picture of a tile, on every side.
const INSET: f64 = 2.;
/// How much of its picture an icon fills. The rest is the room around it.
const FILLS: f64 = 52. / 64.;

/// How large the Dock is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    /// The tile size that macOS calls `tilesize`.
    pub tile: f64,
    /// How large a tile gets below the pointer. The same as `tile` without magnification.
    pub large: f64,
}

impl Metrics {
    /// How large something is that has `own` points with tiles of 64.
    pub fn part(self, own: f64) -> f64 {
        own * self.tile / 64.
    }
    /// From the middle of an icon to that of the next one.
    pub fn cell(self) -> f64 {
        self.tile + 2. * INSET
    }
    pub fn art(self) -> f64 {
        self.tile * FILLS
    }
    /// How large an icon is that has all of its magnification.
    pub fn large_art(self) -> f64 {
        self.large.max(self.tile) * FILLS
    }
    /// Of the glass.
    pub fn high(self) -> f64 {
        self.cell() + 2. * self.pad()
    }
    /// From the bottom of the glass to that of the icons.
    pub fn under(self) -> f64 {
        (self.high() - self.art()) / 2.
    }
    /// What the line takes, on top of the cells beside it.
    pub fn line(self) -> f64 {
        self.part(30.)
    }
    pub fn line_high(self) -> f64 {
        self.high() - 2. * (self.high() / 8.).ceil()
    }
    /// Before the first cell and after the last one.
    pub fn pad(self) -> f64 {
        self.part(8.)
    }
    pub fn dot(self) -> f64 {
        if self.cell() < 33. { 3. } else { 4. }
    }
    /// The corner of the glass. A Mac has these steps too.
    pub fn round(self) -> f64 {
        let own: f64 = match self.tile as u32 {
            0..32 => 12.,
            32..48 => 15.,
            48..64 => 22.,
            64..128 => 28.,
            _ => 48.,
        };
        own.min(self.high() / 2.)
    }

    /// Smaller tiles if so many cells and lines need more than `room`.
    pub fn fit(self, cells: f64, lines: f64, room: f64) -> Self {
        let need = |own: &Self| cells * own.cell() + lines * own.line() + 2. * own.pad();
        let mut own = self;
        while need(&own) > room && own.tile > 16. {
            own.tile = (own.tile - 1.).floor();
        }
        Self {
            large: if self.large > self.tile {
                self.large
            } else {
                own.tile
            },
            ..own
        }
    }
}

/// The pointer over a Dock that magnifies.
#[derive(Clone, Copy, Debug)]
pub struct Lens {
    pub at: f64,
    /// From 0, which does nothing, to 1.
    pub strength: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub middle: f64,
    /// How many times larger it is than at rest.
    pub scale: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub places: Vec<Place>,
    /// The ends of the glass.
    pub left: f64,
    pub right: f64,
}

/// Lays out what is `widths` wide at rest.
pub fn row(widths: &[f64], metrics: Metrics, lens: Option<Lens>) -> Row {
    let pad = metrics.pad();
    let total = widths.iter().sum::<f64>();
    let to = |x: f64| lens.map_or(x, |lens| lens.moves(x, metrics));
    let mut x = -total / 2.;
    let (left, right) = (to(x) - pad, to(-x) + pad);
    let places = widths
        .iter()
        .map(|&wide| {
            let (from, until) = (to(x), to(x + wide));
            x += wide;
            // The room around the picture doesn't grow.
            let grown = until - from - wide;
            Place {
                middle: (from + until) / 2.,
                scale: 1. + grown / metrics.tile,
            }
        })
        .collect();
    Row {
        places,
        left,
        right,
    }
}

/// How many cells away from the pointer something still moves on.
const REACH: f64 = 3.;

impl Lens {
    /// Where something goes that is at `x` without a lens.
    fn moves(self, x: f64, metrics: Metrics) -> f64 {
        let cell = metrics.cell();
        let far = REACH * cell;
        let more = metrics.large - metrics.tile;
        // So much that the tile right below the pointer is as large as it was asked to be.
        let most = more / (2. * (FRAC_PI_4 * cell / far).sin());
        let part = ((x - self.at) / far).clamp(-1., 1.);
        x + self.strength * most * (FRAC_PI_2 * part).sin()
    }
}

impl Row {
    pub fn shift(&mut self, more: f64) {
        self.left += more;
        self.right += more;
        for own in &mut self.places {
            own.middle += more;
        }
    }

    /// What is at `x`.
    pub fn at(&self, x: f64, widths: &[f64], metrics: Metrics) -> Option<usize> {
        self.places.iter().zip(widths).position(|(place, wide)| {
            let half = (wide + (place.scale - 1.) * metrics.tile) / 2.;
            (place.middle - half..place.middle + half).contains(&x)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REST: Metrics = Metrics {
        tile: 64.,
        large: 64.,
    };
    const MAGNIFIES: Metrics = Metrics {
        tile: 64.,
        large: 128.,
    };

    #[test]
    fn it_is_as_wide_as_in_the_screenshot() {
        // Eight apps, the line, a window and the Trash.
        let mut widths = [68.; 11];
        widths[8] = 30.;
        let row = row(&widths, REST, None);
        assert_eq!(row.right - row.left, 726.);
        assert_eq!(row.places[0].middle - row.left, 42.);
        assert_eq!(row.places[9].middle - row.places[7].middle, 98.);
    }

    #[test]
    fn it_magnifies_as_on_a_mac() {
        // The distance of a tile from the pointer, where it goes, and how large it gets.
        for (from, to, large) in [
            (0., 0., 128.),
            (34., 64.91, 125.82),
            (68., 127.71, 119.43),
            (136., 239.43, 96.),
            (204., 325.53, 68.21),
            (238., 361.64, 64.),
        ] {
            let widths = [68.; 21];
            let lens = Some(Lens {
                at: -from,
                strength: 1.,
            });
            let own = row(&widths, MAGNIFIES, lens).places[10];
            assert!((own.middle + from - to).abs() < 0.01, "{own:?} at {from}");
            assert!((own.scale * 64. - large).abs() < 0.01, "{own:?} at {from}");
        }
    }

    #[test]
    fn what_is_below_the_pointer_stays_there() {
        let widths = [68.; 9];
        for at in [-150., 0., 33., 210.] {
            let lens = Some(Lens { at, strength: 1. });
            let row = row(&widths, MAGNIFIES, lens);
            let rest = super::row(&widths, MAGNIFIES, None);
            assert_eq!(
                row.at(at, &widths, MAGNIFIES),
                rest.at(at, &widths, MAGNIFIES)
            );
            let mut pairs = row.places.windows(2);
            assert!(pairs.all(|pair| pair[0].middle < pair[1].middle));
        }
    }

    #[test]
    fn it_shrinks_to_the_screen() {
        let small = REST.fit(40., 1., 1440.);
        let need = 40. * small.cell() + small.line() + 2. * small.pad();
        assert!(need <= 1440. && small.tile > 28., "{small:?}");
        assert_eq!(REST.fit(9., 1., 1440.), REST);
    }
}
