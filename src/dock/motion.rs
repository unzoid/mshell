//! How things move in the Dock.
use std::time::Duration;
use uiui::animation::Spring;

/// An app starts, or wants to be looked at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hops {
    /// It goes on until somebody ends it.
    Starts,
    /// Higher, and with a rest after each.
    Calls,
}

/// How long one hop takes, with the rest after it.
pub const HOP: Duration = Duration::from_millis(666);

/// How high an icon is `time` after it began to hop, in parts of its own height.
pub fn hop(time: Duration) -> f64 {
    let part = time.as_secs_f64() / HOP.as_secs_f64();
    let part = part.fract();
    4. * part * (1. - part) * 0.6
}

/// Magnification comes and goes.
pub fn lens() -> Spring {
    Spring::from_response(0.28, 1.)
}

/// Room for something new, or for nothing any more.
pub fn room() -> Spring {
    Spring::from_response(0.4, 1.)
}

/// An icon goes to another place.
pub fn slide() -> Spring {
    Spring::from_response(0.35, 1.)
}

/// How fast an icon gets dark below a finger, and light again.
pub fn press() -> Spring {
    Spring::from_response(0.12, 1.)
}

/// How dark that is.
pub const PRESSED: f64 = 0.53;

pub fn fade() -> Spring {
    Spring::from_response(0.2, 1.)
}
