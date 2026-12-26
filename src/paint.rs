use crate::menu::*;
use std::borrow::Cow;
use tiny_skia::*;
use ttf_parser::{Face, OutlineBuilder};
use uiui::glass::{Appearance, GlassMaterial, GlassVariant};
use uiui_render::geometry::size;

pub fn material(h: f32, scale: f32) -> GlassMaterial {
    GlassMaterial::resolve(
        GlassVariant::Regular,
        size(POPUP_WIDTH.into(), h.into()),
        Appearance::Dark,
        scale.into(),
    )
}

pub struct Fonts {
    faces: [Face<'static>; 2],
    factor: [f32; 2],
}
impl Fonts {
    pub fn new() -> Self {
        let fonts = uiui::inter_fonts();
        let faces = [0, 3].map(|i| {
            let Cow::Borrowed(data) = fonts[i] else {
                unreachable!("GPUI-Glass embeds Inter")
            };
            Face::parse(data, 0).expect("bundled Inter")
        });
        let mut f = Self {
            faces,
            factor: [1., 1.],
        };
        f.factor = [
            139.65 / f.width("Edit View Window Help", false),
            22.84 / f.width("File", true),
        ];
        f
    }
    fn metrics(&self, bold: bool) -> (&Face<'static>, f32, f32) {
        let face = &self.faces[bold as usize];
        let sy = 13. / face.units_per_em() as f32;
        (face, sy * self.factor[bold as usize], sy)
    }
    pub fn width(&self, label: &str, bold: bool) -> f32 {
        let (face, sx, _) = self.metrics(bold);
        label
            .chars()
            .filter_map(|ch| face.glyph_hor_advance(face.glyph_index(ch)?))
            .map(|w| w as f32 * sx)
            .sum()
    }
    fn outline(&self, label: &str, bold: bool, x: f32, baseline: f32) -> Path {
        let (face, sx, sy) = self.metrics(bold);
        let mut pen = Pen {
            path: PathBuilder::new(),
            x,
            y: baseline,
            sx,
            sy,
        };
        for ch in label.chars() {
            if let Some(id) = face.glyph_index(ch) {
                face.outline_glyph(id, &mut pen);
                pen.x += face.glyph_hor_advance(id).unwrap_or_default() as f32 * sx;
            }
        }
        pen.path.finish().unwrap()
    }
}

struct Pen {
    path: PathBuilder,
    x: f32,
    y: f32,
    sx: f32,
    sy: f32,
}
impl OutlineBuilder for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.path
            .move_to(self.x + x * self.sx, self.y - y * self.sy)
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.path
            .line_to(self.x + x * self.sx, self.y - y * self.sy)
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.path.quad_to(
            self.x + a * self.sx,
            self.y - b * self.sy,
            self.x + x * self.sx,
            self.y - y * self.sy,
        )
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.path.cubic_to(
            self.x + a * self.sx,
            self.y - b * self.sy,
            self.x + c * self.sx,
            self.y - d * self.sy,
            self.x + x * self.sx,
            self.y - y * self.sy,
        )
    }
    fn close(&mut self) {
        self.path.close()
    }
}

fn round(x: f32, y: f32, w: f32, h: f32, r: f32) -> Path {
    let (a, b) = (x + w, y + h);
    let k = r * 0.447715;
    let mut p = PathBuilder::new();
    p.move_to(x + r, y);
    p.line_to(a - r, y);
    p.cubic_to(a - k, y, a, y + k, a, y + r);
    p.line_to(a, b - r);
    p.cubic_to(a, b - k, a - k, b, a - r, b);
    p.line_to(x + r, b);
    p.cubic_to(x + k, b, x, b - k, x, b - r);
    p.line_to(x, y + r);
    p.cubic_to(x, y + k, x + k, y, x + r, y);
    p.close();
    p.finish().unwrap()
}
fn paint(c: [u8; 4]) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c[0], c[1], c[2], c[3]);
    p.anti_alias = true;
    p
}
const WHITE: [u8; 4] = [255, 255, 255, 255];
struct Canvas<'a> {
    image: Pixmap,
    scale: f32,
    fonts: &'a Fonts,
}
impl Canvas<'_> {
    fn fill(&mut self, path: &Path, color: [u8; 4]) {
        self.image.fill_path(
            path,
            &paint(color),
            FillRule::Winding,
            Transform::from_scale(self.scale, self.scale),
            None,
        );
    }
    fn line(&mut self, path: &Path, color: [u8; 4], width: f32) {
        let s = Stroke {
            width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        };
        self.image.stroke_path(
            path,
            &paint(color),
            &s,
            Transform::from_scale(self.scale, self.scale),
            None,
        );
    }
    fn text(&mut self, label: &str, bold: bool, x: f32, cy: f32) {
        let baseline = ((cy + 5.) * self.scale).round() / self.scale;
        self.fill(&self.fonts.outline(label, bold, x, baseline), WHITE);
    }
    fn icon(&mut self, menu: Menu, x: f32, y: f32) {
        let mut p = PathBuilder::new();
        match menu {
            Menu::Apple => {
                p.move_to(x + 0.1, y - 4.);
                p.cubic_to(x + 2., y - 4., x + 3.45, y - 6.1, x + 3.35, y - 8.1);
                p.cubic_to(x + 1.5, y - 7.9, x - 0.2, y - 6., x + 0.1, y - 4.);
                p.close();
                p.move_to(x, y - 3.1);
                p.cubic_to(x - 1.6, y - 3.1, x - 3.35, y - 5.3, x - 5.95, y - 2.4);
                p.cubic_to(x - 8.45, y + 0.7, x - 5.18, y + 7.7, x - 2.9, y + 7.7);
                p.cubic_to(x - 1.9, y + 7.7, x - 1., y + 7., x + 0.15, y + 7.);
                p.cubic_to(x + 1.4, y + 7., x + 2.2, y + 7.7, x + 3.1, y + 7.7);
                p.cubic_to(x + 4.4, y + 7.7, x + 5.9, y + 5.3, x + 6.6, y + 3.45);
                p.cubic_to(x + 3.8, y + 2.25, x + 3.65, y - 1.3, x + 6., y - 2.75);
                p.cubic_to(x + 4.1, y - 5., x + 2.2, y - 3.95, x, y - 3.1);
                p.close();
            }
            Menu::Search => {
                p.push_circle(x - 1., y - 1., 5.1);
                p.move_to(x + 2.7, y + 2.7);
                p.line_to(x + 6.25, y + 6.25);
                self.line(&p.finish().unwrap(), WHITE, 1.8);
                return;
            }
            Menu::Network => {
                for r in [5.8, 9.3, 12.8] {
                    let dy = y + 6. - r * 0.715;
                    p.move_to(x - r * 0.7, dy);
                    p.quad_to(x, y + 6. - r * 1.28, x + r * 0.7, dy);
                }
                self.line(&p.finish().unwrap(), WHITE, 2.);
                p = PathBuilder::new();
                p.push_circle(x, y + 4.65, 1.65);
            }
            Menu::Control => {
                let mut outer = PathBuilder::new();
                outer.push_path(&round(x - 7.5, y - 6.7, 15., 5.4, 2.7));
                outer.push_path(&round(x - 7.5, y + 1.2, 15., 5.4, 2.7));
                outer.push_circle(x - 4.65, y - 4., 1.75);
                self.image.fill_path(
                    &outer.finish().unwrap(),
                    &paint(WHITE),
                    FillRule::EvenOdd,
                    Transform::from_scale(self.scale, self.scale),
                    None,
                );
                p.push_circle(x + 4.65, y + 3.9, 1.75);
                self.image.fill_path(
                    &p.finish().unwrap(),
                    &Paint {
                        blend_mode: BlendMode::Clear,
                        ..Default::default()
                    },
                    FillRule::Winding,
                    Transform::from_scale(self.scale, self.scale),
                    None,
                );
                return;
            }
            _ => return,
        }
        self.fill(&p.finish().unwrap(), WHITE)
    }
}

pub fn bar(
    width: u32,
    scale: f32,
    layout: &Layout,
    state: &State,
    clock: &str,
    fonts: &Fonts,
) -> Pixmap {
    let height = (layout.bar * scale).round() as u32;
    let mut c = Canvas {
        image: Pixmap::new(width, height).unwrap(),
        scale,
        fonts,
    };
    c.image.fill(Color::from_rgba8(10, 12, 22, 125));
    let cy = height as f32 / scale * 0.5;
    for tab in &layout.tabs {
        if state.open == Some(tab.menu) {
            c.fill(&round(tab.x, cy - 11., tab.w, 22., 6.), [255, 255, 255, 56]);
        }
        let x = tab.x + tab.w / 2.;
        match tab.menu {
            Menu::Time => c.text(
                clock,
                false,
                tab.x + tab.w - 7. - fonts.width(clock, false),
                cy,
            ),
            Menu::Apple | Menu::Search | Menu::Network | Menu::Control => c.icon(tab.menu, x, cy),
            menu => c.text(menu.title(), menu == Menu::Finder, tab.x + 9.5, cy),
        }
    }
    c.image
}

pub fn popup(menu: Menu, state: &State, fonts: &Fonts, scale: f32, live: bool) -> Pixmap {
    let h = menu.height();
    let (w_px, h_px) = (
        (POPUP_WIDTH * scale).round() as u32,
        (h * scale).round() as u32,
    );
    let (w, h) = (w_px as f32 / scale, h_px as f32 / scale);
    let mut c = Canvas {
        image: Pixmap::new(w_px, h_px).unwrap(),
        scale,
        fonts,
    };
    if live {
        let m = material(h, scale);
        let rim = m.light_height as f32;
        let edge = round(rim * 0.5, rim * 0.5, w - rim, h - rim, RADIUS - rim * 0.5);
        c.line(&edge, [255, 255, 255, (m.light_amount * 177.) as u8], rim);
    }
    for (i, top, item) in menu.rows() {
        let cy = top + item.height() / 2.;
        if item.1 == Action::Separator {
            c.fill(
                &round(14., (cy * scale).floor() / scale, w - 28., 1. / scale, 0.3),
                [255, 255, 255, 53],
            );
            continue;
        }
        if state.selected == Some(i) {
            c.fill(
                &round(PAD, top, w - 2. * PAD, item.height(), 7.),
                [0, 122, 255, 255],
            )
        }
        if (item.1 == Action::Clock && state.seconds)
            || (item.1 == Action::Profile && state.macbook)
        {
            let mut p = PathBuilder::new();
            p.move_to(12., cy);
            p.line_to(15., cy + 3.);
            p.line_to(20., cy - 4.);
            c.line(&p.finish().unwrap(), WHITE, 1.6);
        }
        c.text(item.0, false, 26., cy);
    }
    c.image
}
