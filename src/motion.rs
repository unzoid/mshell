//! Sampled from the supplied 60 Hz CleanShot. Only the compositor interpolates
//! between these frames. Opening a menu never starts a CPU repaint loop.
use windows::{
    Foundation::TimeSpan,
    UI::Composition::{Compositor, ScalarKeyFrameAnimation},
    Win32::UI::WindowsAndMessaging::*,
    core::{BOOL, Result},
};

pub fn enabled() -> bool {
    let mut enabled = BOOL::default();
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(std::ptr::from_mut(&mut enabled).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
            && enabled.as_bool()
    }
}

#[derive(Clone, Copy)]
pub struct Curve(&'static [f32]);

// Percent of the transition completed, one sample every 1/60 s. The two
// Control Center openings at 4.83 and 6.08 s have the same opacity envelope.
pub const OPEN: Curve = Curve(&[
    0., 0.06, 0.15, 0.27, 0.40, 0.52, 0.61, 0.68, 0.79, 0.83, 0.85, 0.89, 0.92, 0.95, 0.965, 0.977,
    0.985, 0.993, 1.,
]);
pub const CLOSE: Curve = Curve(&[
    0., 0.14, 0.33, 0.50, 0.64, 0.75, 0.82, 0.875, 0.913, 0.942, 0.961, 0.974, 0.982, 0.989, 0.995,
    1.,
]);
pub const MENU_CLOSE: Curve = Curve(&[
    0., 0.15, 0.306, 0.47, 0.61, 0.72, 0.805, 0.87, 0.92, 0.955, 0.98, 1.,
]);
// Position of the expanding top edge relative to the original Display tile.
pub const EXPAND: Curve = Curve(&[
    0., 0.03, 0.14, 0.30, 0.47, 0.61, 0.725, 0.816, 0.885, 0.93, 0.958, 0.977, 0.989, 0.995, 0.998,
    1.,
]);
pub const COLLAPSE: Curve = Curve(&[
    0., 0.06, 0.226, 0.423, 0.61, 0.744, 0.85, 0.91, 0.95, 0.976, 0.99, 1.,
]);
// The pointer enters the Display header at 1.67 s. The thumb and disclosure
// arrow fade in together. The track does not change thickness on hover.
pub const HOVER: Curve = Curve(&[
    0., 0.03, 0.09, 0.18, 0.30, 0.43, 0.57, 0.70, 0.81, 0.90, 0.96, 0.99, 1.,
]);

impl Curve {
    pub fn millis(self) -> u32 {
        ((self.0.len() - 1) as u32 * 1000).div_ceil(60)
    }
    pub fn value(self, from: f32, to: f32, elapsed: std::time::Duration) -> f32 {
        let frame = elapsed.as_secs_f32() * 60.;
        let i = frame as usize;
        if i >= self.0.len() - 1 {
            return to;
        }
        let t = self.0[i] + (self.0[i + 1] - self.0[i]) * frame.fract();
        from + (to - from) * t
    }
    #[allow(dead_code)]
    pub fn animation(self, c: &Compositor, from: f32, to: f32) -> Result<ScalarKeyFrameAnimation> {
        let anim = c.CreateScalarKeyFrameAnimation()?;
        let linear = c.CreateLinearEasingFunction()?;
        for (i, &t) in self.0.iter().enumerate() {
            anim.InsertKeyFrameWithEasingFunction(
                i as f32 / (self.0.len() - 1) as f32,
                from + (to - from) * t,
                &linear,
            )?;
        }
        anim.SetDuration(TimeSpan {
            Duration: i64::from(self.millis()) * 10_000,
        })?;
        Ok(anim)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn curves_finish_and_can_reverse_at_the_current_opacity() {
        for curve in [OPEN, CLOSE, MENU_CLOSE, EXPAND, COLLAPSE, HOVER] {
            assert!(curve.0.windows(2).all(|pair| pair[0] <= pair[1]));
            assert_eq!(curve.0[0], 0.);
            assert_eq!(curve.0.last(), Some(&1.));
            assert_eq!(
                curve.value(0., 1., Duration::from_millis(curve.millis().into())),
                1.
            );
        }
        let opacity = OPEN.value(0., 1., Duration::from_millis(100));
        assert!((opacity - 0.61).abs() < 0.001);
        assert_eq!(CLOSE.value(opacity, 0., Duration::ZERO), opacity);
        assert!(CLOSE.value(opacity, 0., Duration::from_millis(100)) < 0.12);
    }
}
