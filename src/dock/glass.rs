//! The glass of the Dock: its platter, and the bubble that a name or a menu is in.
use super::geometry::Metrics;
use uiui::glass::{Appearance, GlassGroup, GlassMaterial, GlassShape, GlassVariant};
use uiui_render::{
    color::ColorMatrix,
    filter::Filter,
    geometry::{Affine, Rect, point, rect, size},
    layer::{CornerCurve, Layer},
};

pub struct Platter {
    group: GlassGroup,
}

impl Platter {
    pub fn new(scale: f64) -> Self {
        let group = GlassGroup::new(scale);
        // The last layer of a group is the light along its edge.
        if let Some(light) = group.layer().sublayers().last() {
            light.set_filters(vec![Filter::VibrantColorMatrix {
                matrix: edge(),
                clamp_limit: 1.,
                preserves_hue: false,
            }]);
        }
        Self { group }
    }

    pub fn layer(&self) -> &Layer {
        self.group.layer()
    }

    pub fn set(&self, place: Rect, metrics: Metrics, scale: f64) {
        self.group.set_display_scale(scale);
        self.group.set_material(platter(place.size.height, scale));
        self.group
            .set_shapes([GlassShape::new(place, metrics.round())]);
    }
}

/// Clearer than the glass of a menu, and darker. How it changes colours was read from a
/// screenshot, where the Dock lay on a smooth picture.
fn platter(high: f64, scale: f64) -> GlassMaterial {
    let size = size(high * 4., high);
    GlassMaterial {
        blur_radius: 2.2,
        fill_darken_opacity: 0.,
        fill_normal_opacity: 0.,
        face_white: 0.83,
        face_black: 0.049,
        face_saturation: 1.17,
        face_max_luminance: 1.,
        bleed_opacity: 0.,
        ..GlassMaterial::resolve(GlassVariant::Regular, size, Appearance::Dark, scale)
    }
}

/// The light along the edge, which is twice that of the library's glass.
fn edge() -> ColorMatrix {
    let (luminance, chroma, light) = (0.912, 1.1765, 0.25);
    let mut matrix = ColorMatrix::IDENTITY;
    for row in 0..3 {
        for (at, part) in [0.2126, 0.7152, 0.0722].into_iter().enumerate() {
            let own = if row == at { chroma } else { 0. };
            matrix.0[row * 5 + at] = own + (luminance - chroma) * part;
        }
        matrix.0[row * 5 + 4] = light;
    }
    matrix
}

/// Lets a layer lighten what is below it, by `gray` of 255.
pub fn lightens(layer: &Layer, gray: f32) {
    let mut matrix = ColorMatrix::IDENTITY;
    for row in 0..3 {
        matrix.0[row * 5 + 4] = gray / 255.;
    }
    layer.set_background(uiui_render::color::Color::WHITE);
    layer.set_filters(vec![Filter::VibrantColorMatrix {
        matrix,
        clamp_limit: 1.,
        preserves_hue: false,
    }]);
}

/// Glass with a small tail that points down to what it belongs to.
pub struct Bubble {
    group: GlassGroup,
}

/// What the tail of a bubble looks like, in points.
#[derive(Clone, Copy, Debug)]
pub struct Tail {
    /// How far it goes below the edge.
    pub high: f64,
    /// How round its tip is.
    pub tip: f64,
    /// How softly it leaves the edge.
    pub soft: f64,
}

impl Bubble {
    pub fn new(scale: f64) -> Self {
        Self {
            group: GlassGroup::new(scale),
        }
    }

    pub fn layer(&self) -> &Layer {
        self.group.layer()
    }

    /// `place` is that without the tail, whose tip is at `at`.
    pub fn set(
        &self,
        (place, round): (Rect, f64),
        (at, tail): (f64, Tail),
        material: GlassMaterial,
        scale: f64,
    ) {
        self.group.set_display_scale(scale);
        self.group.set_material(material);
        self.group.set_smoothness(tail.soft);
        // A square on its corner. A round corner ends nearer to the middle than a sharp one.
        let lost = tail.tip * (std::f64::consts::SQRT_2 - 1.);
        let reach = tail.high * 1.6;
        let side = (reach + lost) * std::f64::consts::SQRT_2;
        let middle = point(at, place.max_y() + tail.high - reach);
        let square = rect(middle.x - side / 2., middle.y - side / 2., side, side);
        self.group.set_shapes([
            GlassShape::new(place, round),
            GlassShape {
                corner_curve: CornerCurve::Circular,
                ..GlassShape::new(square, tail.tip)
            },
        ]);
        if let Some(own) = shapes(&self.group).get(1) {
            own.set_transform(Affine::rotation(std::f64::consts::FRAC_PI_4));
        }
    }
}

/// The layers of the shapes of a group. They can be turned, which the group itself has no way for.
fn shapes(group: &GlassGroup) -> Vec<Layer> {
    let first = |own: &Layer| own.sublayers().into_iter().next();
    first(group.layer())
        .and_then(|contour| first(&contour))
        .map(|all| all.sublayers())
        .unwrap_or_default()
}

/// The glass of a name.
pub fn label(place: Rect, scale: f64) -> GlassMaterial {
    GlassMaterial::resolve(GlassVariant::Regular, place.size, Appearance::Dark, scale)
}
