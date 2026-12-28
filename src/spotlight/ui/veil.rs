//! What comes and goes out of focus: it is drawn once and shown through a blur.
use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, Window, px,
};
use std::rc::Rc;
use uiui_render::{
    capture,
    color::rgba,
    filter::Filter,
    geometry::{point, rect},
    layer::{Capture, Contents, Layer},
    paint,
};

/// How far something is out of focus. At zero it is painted as if no veil was there.
pub(super) fn through(
    picture: &Rc<Capture>,
    blur: f64,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    draw: impl FnOnce(&mut Window),
) {
    if blur < 0.06 {
        return draw(window);
    }
    let scale = window.scale_factor();
    let around = px(((blur * 2.5) as f32 + 14.).ceil());
    // GPUI only knows of the part that isn't clipped. Whatever else was taken into the picture
    // would be missing where it belongs.
    let area = bounds
        .dilate(around)
        .intersect(&window.content_mask().bounds);
    let snap = |v: Pixels| px((f32::from(v) * scale).round() / scale);
    let area = Bounds::from_corners(area.origin.map(snap), area.bottom_right().map(snap));
    if area.is_empty() {
        return;
    }
    window.with_full_opacity(|window| {
        capture(picture, area, rgba(0.07, 0.07, 0.1, 1.), window, draw)
    });
    let [w, h] = [area.size.width, area.size.height].map(|v| f64::from(f32::from(v)));
    let layer = Layer::new();
    layer.set_bounds(rect(0., 0., w, h));
    layer.set_position(point(w / 2., h / 2.));
    layer.set_contents(Contents::Capture(picture.clone()));
    layer.set_filters(vec![Filter::Blur { radius: blur }]);
    paint(&layer, area.origin, window.content_mask().bounds, window);
}

pub(super) struct Veil {
    id: ElementId,
    blur: f64,
    child: AnyElement,
}

pub(super) fn veil(id: impl Into<ElementId>, blur: f64, child: impl IntoElement) -> Veil {
    Veil {
        id: id.into(),
        blur,
        child: child.into_any_element(),
    }
}

impl Element for Veil {
    type RequestLayoutState = ();
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
    }
    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let picture = window.with_element_state_mut::<Rc<Capture>, _>(id.unwrap(), |slot, _| {
            slot.get_or_insert_default().clone()
        });
        let child = &mut self.child;
        through(&picture, self.blur, bounds, window, |window| {
            child.paint(window, cx)
        });
    }
}
