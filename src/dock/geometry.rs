//! Where everything in the Dock is, in points. `x` counts from the middle of the resting Dock.
//! Measured on macOS 27 with tiles of 64 points. All of it grows and shrinks with the tiles.
use std::f64::consts::PI;

/// The tile size that everything was measured at.
const MEASURED: f64 = 64.;
/// From the middle of an icon to that of the next one.
const CELL: f64 = 68.;
const ART: f64 = 52.;
/// Before the first cell and after the last one.
const PAD: f64 = 8.;
const HIGH: f64 = 84.;
/// From the bottom of the glass to that of the icons.
const UNDER: f64 = 16.;
/// What the line takes, on top of the cells beside it.
const LINE: f64 = 30.;

/// How large the Dock is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    /// The tile size that macOS calls `tilesize`. Its icon is a little smaller.
    pub tile: f64,
    /// How large a tile gets below the pointer. The same as `tile` without magnification.
    pub large: f64,
}

impl Metrics {
    fn part(self) -> f64 {
        self.tile / MEASURED
    }
    pub fn cell(self) -> f64 {
        CELL * self.part()
    }
    pub fn art(self) -> f64 {
        ART * self.part()
    }
    pub fn high(self) -> f64 {
        HIGH * self.part()
    }
    pub fn under(self) -> f64 {
        UNDER * self.part()
    }
    pub fn line(self) -> f64 {
        LINE * self.part()
    }
    pub fn pad(self) -> f64 {
        PAD * self.part()
    }

    /// Smaller tiles if so many cells and lines need more than `room`.
    pub fn fit(self, cells: f64, lines: f64, room: f64) -> Self {
        let need = cells * self.cell() + lines * self.line() + 2. * self.pad();
        let part = (room / need).min(1.);
        Self {
            tile: self.tile * part,
            large: self.large.max(self.tile * part),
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
    let total = widths.iter().sum::<f64>() + 2. * pad;
    let far = REACH * metrics.cell();
    let more = (metrics.large / metrics.tile - 1.).max(0.);
    // How far something is moved away from the pointer: all that grew in between.
    let to = |x: f64| match lens {
        Some(lens) => x + more * lens.strength * grown(x - lens.at, far),
        None => x,
    };
    let mut x = -total / 2.;
    let left = to(x);
    x += pad;
    let places = widths
        .iter()
        .map(|&wide| {
            let (from, until) = (to(x), to(x + wide));
            x += wide;
            Place {
                middle: (from + until) / 2.,
                scale: if wide > 0. { (until - from) / wide } else { 1. },
            }
        })
        .collect();
    Row {
        places,
        left,
        right: to(x + pad),
    }
}

/// How many cells away from the pointer something still grows.
const REACH: f64 = 2.5;

/// The integral of the bell that magnification follows, from the pointer to `x`.
fn grown(x: f64, far: f64) -> f64 {
    let x = x.clamp(-far, far);
    // cos² of a half turn is 1 at the pointer and 0, without an edge, where it ends.
    x / 2. + far / (2. * PI) * (PI * x / far).sin()
}

impl Row {
    /// What is at `x`.
    pub fn at(&self, x: f64, widths: &[f64]) -> Option<usize> {
        self.places.iter().zip(widths).position(|(place, wide)| {
            let half = wide * place.scale / 2.;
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
    fn what_is_below_the_pointer_stays_there_and_is_as_large_as_asked() {
        let widths = [68.; 9];
        for at in [-150., 0., 33., 210.] {
            let lens = Some(Lens { at, strength: 1. });
            let row = row(&widths, MAGNIFIES, lens);
            let own = row.at(at, &widths).unwrap();
            let rest = super::row(&widths, MAGNIFIES, None);
            assert_eq!(rest.at(at, &widths), Some(own), "at {at}");
            assert!((1.85..2.).contains(&row.places[own].scale));
            assert!(row.places.windows(2).all(|pair| pair[0].middle < pair[1].middle));
        }
    }

    #[test]
    fn it_shrinks_to_the_screen() {
        let small = REST.fit(40., 1., 1440.);
        let need = 40. * small.cell() + small.line() + 2. * small.pad();
        assert!((need - 1440.).abs() < 1e-9);
        assert_eq!(REST.fit(9., 1., 1440.), REST);
    }
}
