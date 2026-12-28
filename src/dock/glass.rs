//! The glass of the Dock: its platter, and the bubble that a name or a menu is in.
use super::geometry::Metrics;
use crate::clarity;
use uiui::glass::{Appearance, GlassGroup, GlassMaterial, GlassShape, GlassVariant};
use uiui_render::{
    color::{Color, ColorMatrix},
    filter::Filter,
    geometry::{Affine, Rect, point, rect, size},
    layer::{CornerCurve, Highlight, Layer, SdfEffect, SdfElementLayer, SdfLayer},
};

pub struct Platter {
    group: GlassGroup,
}

impl Platter {
    pub fn new(scale: f64) -> Self {
        let group = GlassGroup::new(scale);
        light(&group, 0.22);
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
    clarity::tuned(GlassMaterial {
        blur_radius: 2.2,
        fill_darken_opacity: 0.,
        fill_normal_opacity: 0.,
        face_white: 0.83,
        face_black: 0.049,
        face_saturation: 1.17,
        face_max_luminance: 1.,
        bleed_opacity: 0.,
        ..GlassMaterial::resolve(GlassVariant::Regular, size, Appearance::Dark, scale)
    })
}

/// How much light there is along the edge. The library's glass has 0.147.
pub fn light(group: &GlassGroup, light: f32) {
    let (luminance, chroma) = (0.912, 1.1765);
    let mut matrix = ColorMatrix::IDENTITY;
    for row in 0..3 {
        for (at, part) in [0.2126, 0.7152, 0.0722].into_iter().enumerate() {
            let own = if row == at { chroma } else { 0. };
            matrix.0[row * 5 + at] = own + (luminance - chroma) * part;
        }
        matrix.0[row * 5 + 4] = light;
    }
    // The last layer of a group is that light.
    if let Some(own) = group.layer().sublayers().last() {
        own.set_filters(vec![Filter::VibrantColorMatrix {
            matrix,
            clamp_limit: 1.,
            preserves_hue: false,
        }]);
    }
}

/// Lets a layer lighten what is below it, by `gray` of 255.
pub fn lightens(layer: &Layer, gray: f32) {
    let mut matrix = ColorMatrix::IDENTITY;
    for row in 0..3 {
        matrix.0[row * 5 + 4] = gray / 255.;
    }
    layer.set_background(Color::WHITE);
    layer.set_filters(vec![Filter::VibrantColorMatrix {
        matrix,
        clamp_limit: 1.,
        preserves_hue: false,
    }]);
}

/// Glass with a small tail that points down to what it belongs to.
pub struct Bubble {
    layer: Layer,
    group: GlassGroup,
    outline: Option<Outline>,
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
        let (layer, group) = (Layer::new(), GlassGroup::new(scale));
        layer.add_sublayer(group.layer());
        Self {
            layer,
            group,
            outline: None,
        }
    }

    /// Glass of a menu, which has a dark line around it.
    pub fn outlined(scale: f64) -> Self {
        let own = Self::new(scale);
        light(&own.group, 0.26);
        let outline = Outline::new();
        own.layer.add_sublayer(&outline.0);
        Self {
            outline: Some(outline),
            ..own
        }
    }

    pub fn layer(&self) -> &Layer {
        &self.layer
    }

    /// `place` is that without the tail, whose tip is at `at`.
    pub fn set(
        &self,
        (place, round): (Rect, f64),
        tail: Option<(f64, Tail)>,
        material: GlassMaterial,
        scale: f64,
    ) {
        self.group.set_display_scale(scale);
        self.group.set_material(material);
        let soft = tail.map_or(0., |own| own.1.soft);
        self.group.set_smoothness(soft);
        let tail = tail.map(|(at, tail)| {
            // A square on its corner. A round corner ends nearer to the middle than a sharp one.
            let lost = tail.tip * (std::f64::consts::SQRT_2 - 1.);
            let reach = tail.high * 1.6;
            let side = (reach + lost) * std::f64::consts::SQRT_2;
            let middle = point(at, place.max_y() + tail.high - reach);
            let square = rect(middle.x - side / 2., middle.y - side / 2., side, side);
            GlassShape {
                corner_curve: CornerCurve::Circular,
                ..GlassShape::new(square, tail.tip)
            }
        });
        let all: Vec<_> = std::iter::once(GlassShape::new(place, round))
            .chain(tail)
            .collect();
        if let Some(outline) = &self.outline {
            outline.set(&all, soft);
        }
        self.group.set_shapes(all);
        if let Some(own) = shapes(&self.group).get(1) {
            own.set_transform(turned());
        }
    }
}

fn turned() -> Affine {
    Affine::rotation(std::f64::consts::FRAC_PI_4)
}

/// A thin line around the shapes of a [`Bubble`].
struct Outline(SdfLayer);

impl Outline {
    const WIDE: f64 = 0.5;

    fn new() -> Self {
        let own = SdfLayer::new();
        own.set_effect(SdfEffect::KeyFillHighlight(Highlight {
            color: Color::BLACK,
            height: Self::WIDE,
            angle: 0.,
            // The same all around.
            spread: std::f64::consts::PI,
            amount: 0.75,
            curvature: 0.,
            diffuse_height_scale: 1.,
            diffuse_amount_scale: 0.,
            diffuse_spread_scale: 1.,
        }));
        Self(own)
    }

    fn set(&self, shapes: &[GlassShape], soft: f64) {
        self.0.set_smoothness(soft);
        while let Some(last) = self.0.sublayers().get(shapes.len()) {
            last.remove_from_superlayer();
        }
        while self.0.sublayers().len() < shapes.len() {
            self.0.add_sublayer(&SdfElementLayer::new());
        }
        let bounds = shapes.iter().map(|own| own.rect).reduce(Rect::union);
        let area = bounds.unwrap_or_default().outset(16.);
        self.0.set_frame(area);
        for (i, (layer, own)) in self.0.sublayers().iter().zip(shapes).enumerate() {
            let place = own.rect.outset(Self::WIDE);
            layer.set_transform(Affine::IDENTITY);
            layer.set_frame(place.offset(point(-area.origin.x, -area.origin.y)));
            let round = own.corner_radii.map(|own| own + Self::WIDE);
            layer.set_corner_radii(round);
            layer.set_corner_curve(own.corner_curve);
            if i == 1 {
                layer.set_transform(turned());
            }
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
    clarity::tuned(GlassMaterial::resolve(
        GlassVariant::Regular,
        place.size,
        Appearance::Dark,
        scale,
    ))
}
