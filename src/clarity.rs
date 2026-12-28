//! How clear the glass is, from 0 for almost no blur to 1 for almost solid. macOS has the same
//! slider in System Settings, under Appearance. Only the blur changes there, never the colour.
use std::sync::atomic::{AtomicU32, Ordering};
use uiui::glass::{CaptureScale, GlassMaterial};

pub const MIDDLE: f64 = 0.5;

static LEVEL: AtomicU32 = AtomicU32::new((MIDDLE as f32).to_bits());

pub fn level() -> f64 {
    f64::from(f32::from_bits(LEVEL.load(Ordering::Relaxed)))
}

pub fn set_level(level: f64) {
    let level = if level.is_finite() { level } else { MIDDLE };
    LEVEL.store((level.clamp(0., 1.) as f32).to_bits(), Ordering::Relaxed);
}

/// `own` is the glass in the middle of the slider.
pub fn tuned(own: GlassMaterial) -> GlassMaterial {
    at(own, level())
}

fn at(own: GlassMaterial, level: f64) -> GlassMaterial {
    if level < MIDDLE {
        let clear = GlassMaterial {
            blur_radius: own.blur_radius.min(0.9),
            fill_blur_radius: own.fill_blur_radius * 0.25,
            fill_darken_opacity: own.fill_darken_opacity * 0.4,
            fill_normal_opacity: own.fill_normal_opacity * 0.2,
            ..own
        };
        return GlassMaterial::interpolated(&clear, &own, level / MIDDLE);
    }
    // Edges of what is behind it are 14 pt soft in a picture of the Mac.
    let solid = GlassMaterial {
        blur_radius: own.blur_radius.max(14.),
        blur_opacity_0: 1.,
        blur_opacity_1: 1.,
        blur_opacity_2: 1.,
        blur_opacity_3: 1.,
        fill_blur_radius: own.fill_blur_radius.max(18.),
        capture_scale: CaptureScale::Perceptual,
        ..own
    };
    let part = (level - MIDDLE) / (1. - MIDDLE);
    GlassMaterial {
        capture_scale: if part > 0.3 {
            solid.capture_scale
        } else {
            own.capture_scale
        },
        ..GlassMaterial::interpolated(&own, &solid, part)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uiui::glass::{Appearance, GlassVariant};
    use uiui_render::geometry::size;

    #[test]
    fn the_slider_changes_the_blur_and_not_the_colour() {
        for variant in [GlassVariant::Clear, GlassVariant::Regular] {
            let own = GlassMaterial::resolve(variant, size(300., 90.), Appearance::Dark, 2.);
            assert_eq!(at(own, MIDDLE), own);
            let all: Vec<_> = (0..=20).map(|i| at(own, f64::from(i) / 20.)).collect();
            for two in all.windows(2) {
                let [a, b] = [two[0].blur_radius, two[1].blur_radius];
                assert!(a <= b + 1e-9, "{a} is more than {b}");
            }
            assert!(all[0].blur_radius < 1. && all[20].blur_radius >= 14.);
            for one in all {
                let off = [
                    one.face_white - own.face_white,
                    one.face_black - own.face_black,
                    one.face_saturation - own.face_saturation,
                ];
                assert!(off.iter().all(|own| own.abs() < 1e-9), "{off:?}");
            }
        }
    }
}
