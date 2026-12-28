//! The glass of the Dock: its platter, and the bubble that a name or a menu is in.
use uiui::glass::{Appearance, GlassGroup, GlassMaterial, GlassShape, GlassVariant};
use uiui_render::{
    geometry::{Affine, Rect, point, rect, size},
    layer::Layer,
};

/// The corner of the platter with tiles of 64 points.
const ROUND: f64 = 26.;

pub struct Platter {
    group: GlassGroup,
}

impl Platter {
    pub fn new(scale: f64) -> Self {
        Self {
            group: GlassGroup::new(scale),
        }
    }

    pub fn layer(&self) -> &Layer {
        self.group.layer()
    }

    pub fn set(&self, place: Rect, scale: f64) {
        let high = place.size.height;
        self.group.set_display_scale(scale);
        self.group.set_material(platter(high, scale));
        self.group
            .set_shapes([GlassShape::new(place, ROUND * high / 84.)]);
    }
}

fn platter(high: f64, scale: f64) -> GlassMaterial {
    GlassMaterial::resolve(
        GlassVariant::Regular,
        size(high * 4., high),
        Appearance::Dark,
        scale,
    )
}

/// Glass with a small tail that points down to what it belongs to.
pub struct Bubble {
    group: GlassGroup,
}

/// What a bubble looks like, in points.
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
    pub fn set(&self, place: Rect, round: f64, at: f64, tail: Tail, material: GlassMaterial, scale: f64) {
        self.group.set_display_scale(scale);
        self.group.set_material(material);
        self.group.set_smoothness(tail.soft);
        // A square on its corner. The round corner is nearer to its middle than a sharp one.
        let lost = tail.tip * (std::f64::consts::SQRT_2 - 1.);
        let reach = tail.high * 1.6;
        let side = (reach + lost) * std::f64::consts::SQRT_2;
        let middle = point(at, place.max_y() + tail.high - reach);
        let square = rect(middle.x - side / 2., middle.y - side / 2., side, side);
        self.group.set_shapes([
            GlassShape::new(place, round),
            GlassShape {
                corner_curve: uiui_render::layer::CornerCurve::Circular,
                ..GlassShape::new(square, tail.tip)
            },
        ]);
        if let Some(own) = shapes(&self.group).get(1) {
            own.set_transform(Affine::rotation(std::f64::consts::FRAC_PI_4));
        }
    }
}

/// The layers behind the shapes of a group, which can be turned as the shapes themselves can't.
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
