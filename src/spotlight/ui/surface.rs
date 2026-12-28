//! Inset fills use the same UiUi shader and point-space radii as the glass
//! around them. A GPUI div's rounded background would use circular arcs.
use super::{Hsla, hs_white};
use gpui::{HitboxBehavior, InteractiveElement, ParentElement, Styled, canvas, px};
use uiui_render::{
    color::Color,
    geometry::{Rect, rect},
    layer::{CompositingMode, CornerCurve, Layer},
};

#[derive(Clone, Copy)]
pub(super) struct Surface {
    radius: f64,
    fill: Color,
    hover: Option<Color>,
    stroke: Option<(f64, Color)>,
}

fn color(ink: Hsla) -> Color {
    let c: gpui::Rgba = ink.into();
    uiui_render::color::rgba(c.r, c.g, c.b, c.a)
}

impl Surface {
    pub fn new(radius: f64, fill: Hsla) -> Self {
        Self {
            radius,
            fill: color(fill),
            hover: None,
            stroke: None,
        }
    }

    pub fn swatch(radius: f64, [r, g, b]: [u8; 3]) -> Self {
        let rgb = u32::from_be_bytes([0, r, g, b]);
        Self::new(radius, super::hs_hex(rgb, 1.)).stroke(1., hs_white(0.35))
    }

    pub fn hover(mut self, fill: Hsla) -> Self {
        self.hover = Some(color(fill));
        self
    }

    pub fn stroke(mut self, width: f64, ink: Hsla) -> Self {
        self.stroke = Some((width, color(ink)));
        self
    }

    fn layer(self, frame: Rect, fill: Color) -> Layer {
        let radius = self.radius.min(frame.size.shorter_side() / 2.);
        let shape = |frame, radius, fill| {
            let layer = Layer::new();
            layer.set_frame(frame);
            layer.set_corner_curve(CornerCurve::Continuous);
            layer.set_corner_radius(radius);
            layer.set_background(fill);
            layer
        };
        let Some((width, ink)) = self.stroke.filter(|(_, c)| c.alpha > 0.) else {
            return shape(frame, radius, fill);
        };
        // Isolate the cutout so it never punches through the glass. The inner
        // and outer edges are concentric, including at fractional Windows DPI.
        let rim = shape(frame, radius, ink);
        let inset = width.min(radius);
        let inner = frame.outset(-inset);
        rim.set_isolates(true);
        let hole = shape(inner, radius - inset, Color::WHITE);
        hole.set_compositing_mode(CompositingMode::DestinationOut);
        rim.add_sublayer(&hole);
        rim.add_sublayer(&shape(inner, radius - inset, fill));
        rim
    }
}

pub(super) trait Continuous: Sized + Styled + ParentElement + InteractiveElement {
    fn selection(self, radius: f64, selected: bool) -> Self {
        self.surface(
            Surface::new(radius, hs_white(if selected { 0.125 } else { 0. }))
                .hover(hs_white(if selected { 0.155 } else { 0.082 })),
        )
    }

    fn surface(mut self, style: Surface) -> Self {
        if style.hover.is_some() {
            // Have GPUI invalidate on hover transitions. The canvas owns the
            // fill so keyboard selection and mouse hover share one outline.
            self = self.hover(|s| s);
        }
        self.child(
            canvas(
                move |bounds, win, _| {
                    style
                        .hover
                        .map(|_| win.insert_hitbox(bounds, HitboxBehavior::Normal))
                },
                move |bounds, hit, win, _| {
                    let fill = style
                        .hover
                        .filter(|_| hit.is_some_and(|h| h.is_hovered(win)))
                        .unwrap_or(style.fill);
                    if fill.alpha <= 0. && style.stroke.is_none() {
                        return;
                    }
                    let size = bounds.size;
                    if size.width <= px(0.) || size.height <= px(0.) {
                        return;
                    }
                    let frame = rect(
                        0.,
                        0.,
                        f32::from(size.width).into(),
                        f32::from(size.height).into(),
                    );
                    let layer = style.layer(frame, fill);
                    uiui_render::paint(&layer, bounds.origin, bounds, win);
                },
            )
            .absolute()
            .inset_0(),
        )
    }
}
impl<T: Styled + ParentElement + InteractiveElement> Continuous for T {}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn swatch_uses_the_selected_color_and_continuous_curve() {
        let swatch = Surface::swatch(8., [42, 138, 255]);
        let layer = swatch.layer(rect(0., 0., 32., 32.), swatch.fill);
        assert_eq!(layer.corner_curve(), CornerCurve::Continuous);
        assert_eq!(swatch.fill, color(super::super::hs_hex(0x2a8aff, 1.)));
    }

    #[test]
    fn answer_and_selection_use_continuous_corners_at_both_edges() {
        let surface = Surface::new(27., hs_white(0.13)).stroke(2., hs_white(0.3));
        let answer = surface.layer(rect(0., 0., 484., 64.), surface.fill);
        assert_eq!(answer.corner_curve(), CornerCurve::Continuous);
        assert_eq!(
            answer.corner_radii(),
            uiui_render::geometry::CornerRadii::all(27.)
        );
        {
            let layers = answer.sublayers();
            assert_eq!(layers.len(), 2);
            for layer in layers {
                assert_eq!(layer.corner_curve(), CornerCurve::Continuous);
                assert_eq!(
                    layer.corner_radii(),
                    uiui_render::geometry::CornerRadii::all(25.)
                );
            }
        }
        let selection = Surface::new(25., hs_white(0.125));
        let shape = selection.layer(rect(0., 0., 496., 46.), selection.fill);
        assert_eq!(shape.corner_curve(), CornerCurve::Continuous);
        assert_eq!(
            shape.corner_radii(),
            uiui_render::geometry::CornerRadii::all(23.)
        );
    }
}
