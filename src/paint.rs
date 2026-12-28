use crate::{clarity, menu::*};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use tiny_skia::*;
use ttf_parser::{Face, OutlineBuilder};
use uiui::glass::{Appearance, GlassMaterial, GlassVariant};
use uiui_render::geometry::size;
mod controls;
pub(crate) use controls::{drag_strip, hover, live_ink};

const PANEL_BLUR: f64 = 6.;

pub fn material(menu: Menu, scale: f32) -> GlassMaterial {
    if menu == Menu::Control {
        return clear_material(64., scale);
    }
    if menu.is_panel() {
        // The panels are the glass of the modules with more blur, so that
        // their lists stay readable. Fitted to the MacBook's Bluetooth panel.
        let mut m = tinted(menu.width().min(menu.height()), scale);
        m.blur_radius = PANEL_BLUR;
        m.blur_opacity_1 = 1.;
        m.blur_opacity_2 = 1.;
        return clarity::tuned(m);
    }
    let mut m = GlassMaterial::resolve(
        GlassVariant::Regular,
        size(menu.width().into(), menu.height().into()),
        Appearance::Dark,
        scale.into(),
    );
    m.shadow_opacity *= 1.35;
    m.shadow_offset = 9.;
    clarity::tuned(m)
}

pub fn clear_material(side: f32, scale: f32) -> GlassMaterial {
    clarity::tuned(tinted(side, scale))
}

fn tinted(side: f32, scale: f32) -> GlassMaterial {
    let mut m = GlassMaterial::resolve(
        GlassVariant::Clear,
        size(side.into(), side.into()),
        Appearance::Dark,
        scale.into(),
    );
    // Fit the dark Control Center tint separately from the lens. Nearby
    // wallpaper and tile samples give a 0.65 luma slope and 1.2 chroma.
    // Keep Clear's refraction, capture scale and lighting.
    m.blur_radius = 5.;
    m.face_black = 0.127;
    m.face_white = m.face_black + 0.65;
    m.face_saturation = 1.2;
    m
}

/// Glass lights up from within while it is held. Fitted to the Wi-Fi and
/// Bluetooth modules in the MacBook recording.
pub fn pressed_material(side: f32, scale: f32, light: f32) -> GlassMaterial {
    let mut m = clear_material(side, scale);
    let light = f64::from(light);
    m.face_white += 0.20 * light;
    m.face_saturation += 0.32 * light;
    m
}

const MAX_CACHED_GLYPHS: usize = 2048;

#[derive(Clone, Copy)]
enum Verb {
    Move(f32, f32),
    Line(f32, f32),
    Quad(f32, f32, f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
    Close,
}

struct CachedGlyph {
    verbs: Vec<Verb>,
    width_advance: f32,
    outline_advance: f32,
    has_bbox: bool,
}

pub struct Fonts {
    ink: Option<crate::ink::Ink>,
    faces: [Face<'static>; 3],
    factor: [f32; 2],
    glyphs: RefCell<HashMap<(bool, char), CachedGlyph>>,
}
impl Fonts {
    pub fn new() -> Self {
        let fonts = uiui::inter_fonts();
        let faces = [0, 3, 1].map(|i| {
            let Cow::Borrowed(data) = fonts[i] else {
                unreachable!("GPUI-Glass embeds Inter")
            };
            Face::parse(data, 0).expect("bundled Inter")
        });
        let mut f = Self {
            ink: crate::ink::Ink::load(),
            faces,
            factor: [1., 1.],
            glyphs: RefCell::new(HashMap::new()),
        };
        f.factor = [
            139.65 / f.width("Edit View Window Help", false),
            22.84 / f.width("File", true),
        ];
        // Clear entries measured before factor calibration.
        f.glyphs.get_mut().clear();
        f
    }
    fn metrics(&self, bold: bool) -> (&Face<'static>, f32, f32) {
        let face = &self.faces[bold as usize];
        let sy = 13. / face.units_per_em() as f32;
        (face, sy * self.factor[bold as usize], sy)
    }
    fn build_glyph(&self, bold: bool, ch: char) -> CachedGlyph {
        let face = if bold { &self.faces[1] } else { &self.faces[2] };
        // Preserve the measured advances when using a slightly heavier outline.
        let (metrics, sx, sy) = self.metrics(bold);
        let width_advance = metrics
            .glyph_index(ch)
            .and_then(|id| metrics.glyph_hor_advance(id))
            .map_or(0., |w| w as f32 * sx);
        let mut pen = Recorder {
            verbs: Vec::new(),
            sx,
            sy,
        };
        let outline_advance =
            if let Some(id) = face.glyph_index(ch).or_else(|| face.glyph_index('?')) {
                face.outline_glyph(id, &mut pen);
                metrics
                    .glyph_index(ch)
                    .or_else(|| metrics.glyph_index('?'))
                    .and_then(|id| metrics.glyph_hor_advance(id))
                    .unwrap_or_default() as f32
                    * sx
            } else {
                0.
            };
        let has_bbox = self.faces[0]
            .glyph_index(ch)
            .and_then(|id| self.faces[0].glyph_bounding_box(id))
            .is_some();
        CachedGlyph {
            verbs: pen.verbs,
            width_advance,
            outline_advance,
            has_bbox,
        }
    }
    pub fn width(&self, label: &str, bold: bool) -> f32 {
        let mut cache = self.glyphs.borrow_mut();
        let mut total = 0.0f32;
        for ch in label.chars() {
            if let Some(g) = cache.get(&(bold, ch)) {
                total += g.width_advance;
            } else {
                let g = self.build_glyph(bold, ch);
                total += g.width_advance;
                if cache.len() < MAX_CACHED_GLYPHS {
                    cache.insert((bold, ch), g);
                }
            }
        }
        total
    }
    fn has_glyph(&self, ch: char) -> bool {
        let mut cache = self.glyphs.borrow_mut();
        if let Some(g) = cache.get(&(false, ch)) {
            return g.has_bbox;
        }
        let g = self.build_glyph(false, ch);
        let ok = g.has_bbox;
        if cache.len() < MAX_CACHED_GLYPHS {
            cache.insert((false, ch), g);
        }
        ok
    }
    fn outline(&self, label: &str, bold: bool, mut x: f32, baseline: f32) -> Path {
        let mut cache = self.glyphs.borrow_mut();
        let mut path = PathBuilder::new();
        let push = |path: &mut PathBuilder, g: &CachedGlyph, x: f32, y: f32| {
            for &verb in &g.verbs {
                match verb {
                    Verb::Move(dx, dy) => path.move_to(x + dx, y + dy),
                    Verb::Line(dx, dy) => path.line_to(x + dx, y + dy),
                    Verb::Quad(ax, ay, dx, dy) => path.quad_to(x + ax, y + ay, x + dx, y + dy),
                    Verb::Cubic(ax, ay, bx, by, dx, dy) => {
                        path.cubic_to(x + ax, y + ay, x + bx, y + by, x + dx, y + dy)
                    }
                    Verb::Close => path.close(),
                }
            }
        };
        for ch in label.chars() {
            if let Some(g) = cache.get(&(bold, ch)) {
                push(&mut path, g, x, baseline);
                x += g.outline_advance;
            } else {
                let g = self.build_glyph(bold, ch);
                push(&mut path, &g, x, baseline);
                x += g.outline_advance;
                if cache.len() < MAX_CACHED_GLYPHS {
                    cache.insert((bold, ch), g);
                }
            }
        }
        path.finish().unwrap()
    }
}

struct Recorder {
    verbs: Vec<Verb>,
    sx: f32,
    sy: f32,
}
impl OutlineBuilder for Recorder {
    fn move_to(&mut self, x: f32, y: f32) {
        self.verbs.push(Verb::Move(x * self.sx, -y * self.sy));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.verbs.push(Verb::Line(x * self.sx, -y * self.sy));
    }
    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        self.verbs.push(Verb::Quad(
            a * self.sx,
            -b * self.sy,
            x * self.sx,
            -y * self.sy,
        ));
    }
    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        self.verbs.push(Verb::Cubic(
            a * self.sx,
            -b * self.sy,
            c * self.sx,
            -d * self.sy,
            x * self.sx,
            -y * self.sy,
        ));
    }
    fn close(&mut self) {
        self.verbs.push(Verb::Close);
    }
}

fn round(x: f32, y: f32, w: f32, h: f32, r: f32) -> Path {
    let r = r.min(w * 0.5).min(h * 0.5);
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
// Fit to the coverage across the top 21 scanlines of a 2x menu selection.
// The two cubic sections meet on the diagonal with a shared tangent.
fn continuous(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Path {
    let unit = (radius / 16.).min(w.min(h) / (2. * 21.));
    let [a, b, c, d] = [21., 9.98, 7.30, 4.12].map(|v| v * unit);
    let e = 2. * d - c;
    let mut path = PathBuilder::new();
    path.move_to(x + a, y);
    for (ox, oy, dx, dy) in [
        (x + w, y, 1., 0.),
        (x + w, y + h, 0., 1.),
        (x, y + h, -1., 0.),
        (x, y, -0., -1.),
    ] {
        let at = |u: f32, v: f32| (ox - dx * u - dy * v, oy - dy * u + dx * v);
        let (sx, sy) = at(a, 0.);
        path.line_to(sx, sy);
        for [(x1, y1), (x2, y2), (x3, y3)] in [
            [at(b, 0.), at(c, e), at(d, d)],
            [at(e, c), at(0., b), at(0., a)],
        ] {
            path.cubic_to(x1, y1, x2, y2, x3, y3);
        }
    }
    path.close();
    path.finish().unwrap()
}
fn paint(c: [u8; 4]) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c[0], c[1], c[2], c[3]);
    p.anti_alias = true;
    p
}
const WHITE: [u8; 4] = [255, 255, 255, 255];
// Rasterize in coverage space, then integrate premultiplied samples once. The
// actual window and all hit testing stay at the monitor's fractional DPI.
// Bar coverage masks stay at 4x4 for exact macOS asset calibration; dynamic
// popups and slider strips use 2x2 (4x) to cut transient memory spikes by 75%.
const BAR_AA: u32 = 4;
const POPUP_AA: u32 = 2;
fn resolve(surface: Pixmap, aa: u32) -> Pixmap {
    let (w, h) = (surface.width() / aa, surface.height() / aa);
    let mut dst = Pixmap::new(w, h).unwrap();
    let stride = surface.width() as usize;
    let src = surface.data().as_chunks::<4>().0;
    if aa == 2 {
        for (row, output) in dst.data_mut().chunks_exact_mut(w as usize * 4).enumerate() {
            let r0 = row * 2 * stride;
            let r1 = r0 + stride;
            for (x, pixel) in output.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let i0 = r0 + x * 2;
                let i1 = r1 + x * 2;
                let (a, b, c, d) = (src[i0], src[i0 + 1], src[i1], src[i1 + 1]);
                *pixel = [
                    ((a[0] as u16 + b[0] as u16 + c[0] as u16 + d[0] as u16 + 2) >> 2) as u8,
                    ((a[1] as u16 + b[1] as u16 + c[1] as u16 + d[1] as u16 + 2) >> 2) as u8,
                    ((a[2] as u16 + b[2] as u16 + c[2] as u16 + d[2] as u16 + 2) >> 2) as u8,
                    ((a[3] as u16 + b[3] as u16 + c[3] as u16 + d[3] as u16 + 2) >> 2) as u8,
                ];
            }
        }
        return dst;
    }
    let n = aa as usize;
    let count = (n * n) as u16;
    let half = count / 2;
    for (row, output) in dst.data_mut().chunks_exact_mut(w as usize * 4).enumerate() {
        for (x, pixel) in output.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let mut sum = [0u16; 4];
            for sub_y in 0..n {
                let i = (row * n + sub_y) * stride + x * n;
                for sample in &src[i..i + n] {
                    for (s, &v) in sum.iter_mut().zip(sample) {
                        *s += v as u16;
                    }
                }
            }
            *pixel = sum.map(|s| ((s + half) / count) as u8);
        }
    }
    dst
}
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
    fn apple_row_icon(&mut self, row: usize, y: f32, color: [u8; 4]) {
        let x = 24.;
        let mut p = PathBuilder::new();
        match row {
            0 => {
                self.line(&round(x - 5.5, y - 3.8, 11., 7.1, 0.9), color, 1.05);
                self.fill(&round(x - 7.5, y + 3., 15., 1.4, 0.65), color);
            }
            2 => {
                for i in 0..18 {
                    let t = std::f32::consts::TAU * i as f32 / 18.;
                    let (sn, cs) = t.sin_cos();
                    p.move_to(x + 4.5 * cs, y + 4.5 * sn);
                    p.line_to(x + 5.6 * cs, y + 5.6 * sn);
                }
                p.push_circle(x, y, 4.35);
                for i in 0..3 {
                    let a = std::f32::consts::TAU * i as f32 / 3. - 0.2;
                    p.move_to(x + 1.1 * a.cos(), y + 1.1 * a.sin());
                    p.line_to(x + 4.35 * (a + 0.2).cos(), y + 4.35 * (a + 0.2).sin());
                }
                self.line(&p.finish().unwrap(), color, 0.94);
                self.fill(&PathBuilder::from_circle(x, y, 1.45).unwrap(), color);
            }
            3 => {
                for (ax, ay, bx, by) in [
                    (-1., -4.9, 4.4, 4.3),
                    (1.2, -4.9, -2.5, 1.5),
                    (-3.9, 3.8, -4.2, 4.3),
                    (-5.3, 1.5, 0.6, 1.5),
                    (3., 1.5, 5.3, 1.5),
                ] {
                    p.move_to(x + ax, y + ay);
                    p.line_to(x + bx, y + by);
                }
                self.line(&p.finish().unwrap(), color, 1.55);
            }
            _ => {}
        }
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
            Menu::Power => {
                self.line(&round(x - 11.5, y - 5.8, 21., 11.6, 3.), WHITE, 1.2);
                self.fill(&round(x + 11., y - 2., 1.4, 4., 0.7), WHITE);
                p.move_to(x + 0.8, y - 5.);
                p.line_to(x - 3.6, y + 0.5);
                p.line_to(x - 0.8, y + 0.5);
                p.line_to(x - 1.6, y + 4.8);
                p.line_to(x + 3., y - 1.);
                p.line_to(x, y - 1.);
                p.close();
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
        image: Pixmap::new(width * BAR_AA, height * BAR_AA).unwrap(),
        scale: scale * BAR_AA as f32,
        fonts,
    };
    let cy = height as f32 / scale * 0.5;
    for tab in &layout.tabs {
        if state.tab() == Some(tab.menu) || (state.spotlight_open && tab.menu == Menu::Search) {
            let width = tab.pill_width();
            c.fill(
                &round(tab.x + (tab.w - width) * 0.5, cy - 12., width, 24., 12.),
                [255, 255, 255, 38],
            );
        }
        if fonts.ink.as_ref().is_some_and(|ink| ink.has(tab.menu)) {
            continue;
        }
        let x = tab.x + tab.w / 2.;
        match tab.menu {
            Menu::Time => {
                let advance = fonts.width(clock, false);
                let width = advance.min(tab.w - 1.5);
                let path = fonts
                    .outline(clock, false, 0., cy + 4.)
                    .transform(Transform::from_row(
                        width / advance,
                        0.,
                        0.,
                        1.,
                        tab.x + tab.w - 1.5 - width,
                        0.,
                    ))
                    .unwrap();
                c.fill(&path, WHITE);
            }
            Menu::Apple | Menu::Search | Menu::Network | Menu::Control | Menu::Power => {
                c.icon(tab.menu, x, cy)
            }
            menu => c.text(
                menu.title(),
                menu == Menu::Finder,
                x - fonts.width(menu.title(), menu == Menu::Finder) * 0.5,
                cy - 0.5,
            ),
        }
    }
    let mut image = resolve(c.image, BAR_AA);
    if let Some(ink) = &fonts.ink {
        for &tab in &layout.tabs {
            ink.draw(&mut image, tab, scale)
        }
    }
    image
}

pub fn popup(menu: Menu, state: &State, fonts: &Fonts, scale: f32) -> Pixmap {
    let h = menu.height();
    let (w_px, h_px) = (
        (menu.width() * scale).round() as u32,
        (h * scale).round() as u32,
    );
    let w = w_px as f32 / scale;
    let mut c = Canvas {
        image: Pixmap::new(w_px * POPUP_AA, h_px * POPUP_AA).unwrap(),
        scale: scale * POPUP_AA as f32,
        fonts,
    };
    if menu.is_panel() {
        controls::draw(&mut c, menu, state);
        return resolve(c.image, POPUP_AA);
    }
    for (i, top, item) in menu.rows() {
        let cy = top + item.height() / 2.;
        if item.1 == Action::Separator {
            c.fill(
                &round(16.5, cy - 0.5, w - 33., 1., 0.5),
                [255, 255, 255, 36],
            );
            continue;
        }
        if state.selected == Some(i) {
            c.fill(
                &continuous(PAD, top, w - 2. * PAD, item.height(), 8.),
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
        let color = if state.selected == Some(i) {
            WHITE
        } else if !item.enabled() {
            [255, 255, 255, 64]
        } else {
            [255, 255, 255, 222]
        };
        let has_icon = menu == Menu::Apple && matches!(i, 0 | 2 | 3);
        if has_icon {
            c.apple_row_icon(i, cy, color);
        }
        let x = if has_icon {
            41.
        } else if menu == Menu::Apple {
            16.
        } else {
            25.
        };
        let path = fonts.outline(item.0, false, x, cy + 5.);
        c.fill(&path, color);
        if menu == Menu::Apple && item.1 == Action::Open("taskmgr.exe") {
            let key = "Ctrl  Shift  Esc";
            let keys = fonts.outline(key, false, w - 17. - fonts.width(key, false), cy + 5.);
            c.fill(&keys, [255, 255, 255, 110]);
        }
    }
    resolve(c.image, POPUP_AA)
}
