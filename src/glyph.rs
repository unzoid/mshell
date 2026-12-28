//! Symbols of one colour, drawn from paths in a square of 24.
use gpui::{Hsla, IntoElement, Rgba, Styled as _, canvas, px};
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use uiui_render::{
    color::{Color, rgba},
    geometry::rect,
    layer::{Contents, ImageData, Layer},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Glyph {
    pub lines: &'static str,
    pub fills: &'static str,
}

const fn of(lines: &'static str, fills: &'static str) -> Glyph {
    Glyph { lines, fills }
}

const CLOUD_UP: &str = "M7.2 15.2a4 4 0 0 1-.4-7.9 5.7 5.7 0 0 1 10.9 1 3.5 3.5 0 0 1-.5 6.9z";

pub const SHARE: Glyph = of(
    "M8.6 9.4H7.1a2 2 0 0 0-2 2v7.2a2 2 0 0 0 2 2h9.8a2 2 0 0 0 2-2v-7.2a2 2 0 0 0-2-2h-1.5M12 14.8V3.5M8.7 6.7L12 3.4l3.3 3.3",
    "",
);
pub const COPIES: Glyph = of(
    "M8.6 15.4H5.8a2.2 2.2 0 0 1-2.2-2.2V5.8a2.2 2.2 0 0 1 2.2-2.2h7.4a2.2 2.2 0 0 1 2.2 2.2v2.8M10.8 8.600h7.400a2.200 2.200 0 0 1 2.200 2.200v7.400a2.200 2.200 0 0 1-2.200 2.200h-7.400a2.200 2.200 0 0 1-2.200-2.200v-7.400a2.200 2.200 0 0 1 2.200-2.200z",
    "",
);
pub const LENS: Glyph = of(
    "M10.4 3.8a6.6 6.6 0 1 1 0 13.2 6.6 6.6 0 0 1 0-13.2zM15.4 15.4l5 5",
    "",
);
pub const CLOUD: Glyph = of(
    "",
    "M6.6 19.200a5 5 0 0 1-.7-9.950 6.700 6.700 0 0 1 12.700 1.250 4.400 4.400 0 0 1-.7 8.700z",
);
pub const SUN: Glyph = of(
    "M12 2.4v2M12 19.6v2M2.4 12h2M19.6 12h2M5.200 5.200l1.400 1.400M17.400 17.400l1.400 1.400M5.200 18.800l1.400-1.400M17.400 6.600l1.400-1.400",
    "M12 7.400a4.600 4.600 0 1 1 0 9.200 4.600 4.600 0 0 1 0-9.200z",
);
pub const MOON: Glyph = of(
    "",
    "M20.2 14.6A8.6 8.6 0 0 1 9.4 3.8c.2-.6-.4-1.1-.9-.8a9.6 9.6 0 1 0 12.500 12.500c.3-.5-.2-1.100-.8-.9z",
);
pub const CLOUD_SUN: Glyph = of(
    "M7.6 2.8v1.4M2.6 8h1.4M4 4.4l1 1M11.2 4.4l-1 1",
    "M7.6 5.8c1 0 1.9.6 2.3 1.4a6 6 0 0 0-3 2.8 5 5 0 0 0-1.6.4A2.500 2.500 0 0 1 7.600 5.800zM9 19.400a4 4 0 0 1-.3-8 5.400 5.400 0 0 1 10.200 1 3.500 3.500 0 0 1-.6 7z",
);
pub const CLOUD_MOON: Glyph = of(
    "",
    "M12.6 4.2c.3-.4 0-.9-.5-.8a4.700 4.700 0 0 0-5 6.400 5 5 0 0 1 1.300-.4 6.300 6.300 0 0 1 5-3.400 4 4 0 0 1-.8-1.800zM9 19.400a4 4 0 0 1-.3-8 5.400 5.400 0 0 1 10.200 1 3.500 3.500 0 0 1-.6 7z",
);
pub const RAIN: Glyph = of(
    "M8.4 17.2l-1.2 3M12.4 17.2l-1.2 3M16.4 17.2l-1.2 3",
    CLOUD_UP,
);
pub const DRIZZLE: Glyph = of(
    "M8.200 17.400l-.4 1M12.200 17.400l-.4 1M16.200 17.400l-.4 1M10 20l-.4 1M14 20l-.4 1",
    CLOUD_UP,
);
pub const SNOW: Glyph = of(
    "M8 17.600v.01M12 17.600v.01M16 17.600v.01M10 20.400v.01M14 20.400v.01",
    CLOUD_UP,
);
pub const FOG: Glyph = of("M6.600 17.600h10.800M8.600 20.400h6.800", CLOUD_UP);
pub const STORM: Glyph = of(
    "",
    "M7.2 14.2a4 4 0 0 1-.4-7.9 5.7 5.7 0 0 1 10.9 1 3.500 3.500 0 0 1-.5 6.900h-2.900l1-2.200H11l-1.600 3.600h2.400l-1.600 5 5.400-6.400h-2.100z",
);

thread_local! {
    static DRAWN: RefCell<HashMap<(Glyph, u32, u32), Rc<ImageData>>> = RefCell::default();
}

/// How it looks on `side` pixels. The colour is put on by whoever shows it.
fn drawn(own: Glyph, thick: f32, side: u32) -> Option<Rc<ImageData>> {
    let key = (own, thick.to_bits(), side);
    if let Some(done) = DRAWN.with_borrow(|all| all.get(&key).cloned()) {
        return Some(done);
    }
    let Glyph { lines, fills } = own;
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><path d="{fills}"/><path d="{lines}" fill="none" stroke="#000" stroke-width="{thick}" stroke-linecap="round" stroke-linejoin="round"/></svg>"##
    );
    let tree = resvg::usvg::Tree::from_str(&svg, &Default::default(), &Default::default()).ok()?;
    let mut onto = tiny_skia::Pixmap::new(side, side)?;
    let scale = side as f32 / 24.;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut onto.as_mut(),
    );
    let done = Rc::new(ImageData {
        width: side,
        height: side,
        pixels: onto.take(),
    });
    DRAWN.with_borrow_mut(|all| {
        // Each scale of a screen has its own.
        if all.len() > 64 {
            all.clear();
        }
        all.insert(key, done.clone());
    });
    Some(done)
}

/// `side` points wide.
pub fn set(layer: &Layer, own: Glyph, thick: f32, side: f64, color: Color, scale: f64) {
    let pixels = (side * scale).round().max(1.) as u32;
    if let Some(data) = drawn(own, thick, pixels) {
        layer.set_contents(Contents::Image {
            data,
            tint: Some(color),
        });
    }
}

pub fn glyph(own: Glyph, thick: f32, side: f32, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let Rgba { r, g, b, a } = color.into();
            let layer = Layer::new();
            let side = f64::from(side);
            layer.set_frame(rect(0., 0., side, side));
            let scale = window.scale_factor().into();
            set(&layer, own, thick, side, rgba(r, g, b, a), scale);
            uiui_render::paint(&layer, bounds.origin, bounds, window);
        },
    )
    .flex_none()
    .size(px(side))
}
