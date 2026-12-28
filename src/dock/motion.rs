//! How things move in the Dock. The numbers are those of the Dock of macOS 27.
use std::{
    f64::consts::PI,
    time::{Duration, Instant},
};

/// The curve that all of it moves with: half a turn of a cosine.
pub fn ease(part: f64) -> f64 {
    (1. - (PI * part.clamp(0., 1.)).cos()) / 2.
}

/// The way of something thrown up, from 0 over 1 and back.
fn throw(part: f64) -> f64 {
    if (0.0..=1.0).contains(&part) {
        4. * part * (1. - part)
    } else {
        0.
    }
}

pub const COMES: Duration = Duration::from_millis(350);
pub const LEAVES: Duration = Duration::from_millis(500);
/// To another place in the row.
pub const SLIDES: Duration = Duration::from_millis(270);
/// A name is there at once, and fades when the pointer leaves the Dock.
pub const NAME_LEAVES: Duration = Duration::from_millis(300);
/// The dot of an app that has started.
pub const DOT: Duration = Duration::from_millis(500);

/// The whole Dock leaves the screen or comes back. This one was not measured.
pub const HIDES: Duration = Duration::from_millis(300);

/// How dark an icon gets below a finger, which it does at once.
pub const PRESSED: f64 = 0.53;

/// How long magnification takes while tiles still have so many points to grow.
pub fn magnifies(points: f64) -> Duration {
    Duration::from_millis((1. + 42. * (1. + points.abs() / 2.).ln()) as u64)
}

/// A value on its way. It may be sent elsewhere at any time.
#[derive(Clone, Copy, Debug)]
pub struct Way {
    from: f64,
    to: f64,
    since: Option<Instant>,
    lasts: Duration,
}

impl Way {
    pub fn at(value: f64) -> Self {
        Self {
            from: value,
            to: value,
            since: None,
            lasts: Duration::ZERO,
        }
    }

    pub fn to(&self) -> f64 {
        self.to
    }

    pub fn value(&self, now: Instant) -> f64 {
        let Some(since) = self.since else {
            return self.to;
        };
        let gone = now.saturating_duration_since(since);
        if gone >= self.lasts {
            return self.to;
        }
        self.from + (self.to - self.from) * ease(gone.as_secs_f64() / self.lasts.as_secs_f64())
    }

    pub fn moves(&self, now: Instant) -> bool {
        self.since
            .is_some_and(|since| now.saturating_duration_since(since) < self.lasts)
    }

    pub fn go(&mut self, to: f64, lasts: Duration, now: Instant) {
        if self.to != to {
            *self = Self {
                from: self.value(now),
                to,
                since: Some(now),
                lasts,
            };
        }
    }

    /// Begins at `from`, wherever it was.
    pub fn start(from: f64, to: f64, lasts: Duration, now: Instant) -> Self {
        Self {
            from,
            to,
            since: Some(now),
            lasts,
        }
    }
}

/// Why an icon hops.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hops {
    /// Its app starts.
    Starts,
    /// Its app wants to be looked at.
    Calls,
}

const HOP: f64 = 0.7;
/// The three hops of an app that calls: when, how long, and how high in points.
const CALLS: [(f64, f64, f64); 3] = [
    (0., 0.5, 69.),
    (0.5, 0.326, 34.5),
    (0.826, 0.212, 17.25),
];
const CALL: f64 = 2.;

impl Hops {
    /// How high an icon is above its place, with tiles of `tile` points of which it has `scale`.
    pub fn high(self, time: Duration, tile: f64, scale: f64) -> f64 {
        let time = time.as_secs_f64();
        match self {
            Self::Starts => {
                let most = 6. + 0.2 * ((tile + 4.) * scale - 8.);
                most * throw(time % HOP / HOP)
            }
            Self::Calls => {
                let time = time % CALL;
                let each = CALLS.map(|(from, lasts, high)| high * throw((time - from) / lasts));
                each.into_iter().fold(0., f64::max) * tile / 64.
            }
        }
    }

    /// How long it takes from `time` until it is on the ground again, and stays there if told to.
    pub fn lands(self, time: Duration) -> Duration {
        let whole = match self {
            Self::Starts => HOP,
            Self::Calls => CALL,
        };
        let time = time.as_secs_f64();
        Duration::from_secs_f64((time / whole).ceil() * whole)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn high(own: Hops, millis: u64) -> f64 {
        own.high(Duration::from_millis(millis), 64., 1.)
    }

    #[test]
    fn it_hops_as_high_as_on_a_mac() {
        assert!((high(Hops::Starts, 350) - 18.).abs() < 1e-9);
        assert_eq!(high(Hops::Starts, 700), 0.);
        assert!((high(Hops::Starts, 750) - high(Hops::Starts, 50)).abs() < 1e-9);
        assert!((high(Hops::Calls, 250) - 69.).abs() < 1e-9);
        assert!((high(Hops::Calls, 663) - 34.5).abs() < 0.01);
        assert_eq!(high(Hops::Calls, 1500), 0., "and then it rests");
    }

    #[test]
    fn it_only_stops_on_the_ground() {
        let end = Hops::Starts.lands(Duration::from_millis(4000));
        assert_eq!(end, Duration::from_millis(4200));
    }

    #[test]
    fn a_way_can_be_turned_around() {
        let now = Instant::now();
        let mut way = Way::at(0.);
        way.go(1., Duration::from_millis(100), now);
        let half = now + Duration::from_millis(50);
        assert!((way.value(half) - 0.5).abs() < 1e-9);
        way.go(0., Duration::from_millis(100), half);
        assert!((way.value(half) - 0.5).abs() < 1e-9, "without a jump");
        assert_eq!(way.value(half + Duration::from_millis(100)), 0.);
        assert!(!way.moves(half + Duration::from_millis(100)));
    }

    #[test]
    fn magnification_takes_as_long_as_on_a_mac() {
        assert_eq!(magnifies(64.).as_millis(), 147);
    }
}
