//! GPUI renders the popup, including its continuous corners and perimeter, on
//! the user's GPU. A reusable D3D11 target avoids creating a device per menu.
use crate::{
    controls::{MAX_ROWS, Shape},
    live,
    menu::*,
    paint,
};
use anyhow::{Result, ensure};
use gpui::{AppContext as _, Context, IntoElement, Render, Styled as _, Window, canvas, px};
use std::rc::Rc;
use tiny_skia::Pixmap;
use uiui::glass::{GlassGroup, GlassMaterial, GlassShape};
use uiui_render::{
    geometry::rect,
    layer::{Contents, ImageData, Layer},
};

pub const MARGIN: f32 = 56.;
// The light stays inside the glass.
const RIM: f32 = 2.;
struct Canvas {
    base: Layer,
    // One group per material in use.
    glass: [GlassGroup; 4],
}
type Pieces = Vec<(GlassMaterial, Vec<Shape>)>;

/// A module that is held down, and how far it has lit up.
pub type Press = (usize, f32);
impl Render for Canvas {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let base = self.base.clone();
        canvas(
            |_, _, _| {},
            move |bounds, (), win, _| uiui_render::paint(&base, bounds.origin, bounds, win),
        )
        .size_full()
    }
}

pub struct Surface {
    pub image: Pixmap,
    #[allow(dead_code)]
    pub mask: Option<Pixmap>,
}

/// Pixels behind the glass. `x` and `y` place them in shell coordinates. The
/// lens repeats the outermost pixels beyond the edges.
#[derive(Clone, Copy)]
pub struct Scene<'a> {
    pub pixels: &'a Pixmap,
    pub x: i32,
    pub y: i32,
}

/// A headless window that glass is drawn in, with its size in fine pixels.
struct Target {
    handle: gpui::WindowHandle<Canvas>,
    width: u32,
    height: u32,
    // Room around the shapes in points.
    margin: f64,
}

pub struct Renderer {
    full: Target,
    // A panel on its way is drawn on its own, once for the lens and once more
    // for the light on its rim. Small targets keep that smooth.
    #[allow(dead_code)]
    moving: Target,
    #[allow(dead_code)]
    rim: Target,
    cx: gpui::TestAppContext,
    pub scale: f32,
    // Below 2x the rim is thinner than a pixel. Render at twice the density
    // and average, the way macOS drives a scaled display.
    density: u32,
    // Coverage, rim and shadow, which do not depend on the backdrop.
    cached: std::collections::VecDeque<(Menu, Pixmap)>,
    #[allow(dead_code)]
    slider: live::Host,
    #[allow(dead_code)]
    switch: live::Host,
}

impl Target {
    fn new(
        cx: &mut gpui::TestAppContext,
        width: f32,
        height: f32,
        margin: f32,
        scale: f32,
        density: u32,
    ) -> Result<Self> {
        // Integral target sizes at quarter-step Windows DPI settings.
        let fine = scale * density as f32;
        let width = ((width + margin * 2.) * scale).round() as u32 * density;
        let height = ((height + margin * 2.) * scale).round() as u32 * density;
        let (w, h) = (width as f32 / fine, height as f32 / fine);
        let base = Layer::new();
        base.set_frame(rect(0., 0., w.into(), h.into()));
        let glass = std::array::from_fn(|_| {
            let group = GlassGroup::new(fine.into());
            base.add_sublayer(group.layer());
            group
        });
        let handle = cx.open_headless_window(gpui::size(px(w), px(h)), |_, app| {
            app.new(|_| Canvas { base, glass })
        })?;
        cx.platform()
            .window(handle.into())
            .unwrap()
            .simulate_scale_factor_change(fine);
        cx.run_until_parked();
        Ok(Self {
            handle,
            width,
            height,
            margin: f64::from((margin * scale).round() / scale),
        })
    }

    /// Draw glass over a full target of pixels. Shapes count from the margin.
    fn draw(
        &self,
        cx: &mut gpui::TestAppContext,
        mut pixels: Vec<u8>,
        pieces: &Pieces,
    ) -> Result<Pixmap> {
        for p in pixels.as_chunks_mut::<4>().0 {
            p.swap(0, 2)
        }
        let (width, height) = (self.width, self.height);
        let margin = self.margin;
        self.handle.update(cx, |scene, _, cx| {
            scene.base.set_contents(Contents::Image {
                data: Rc::new(ImageData {
                    width,
                    height,
                    pixels,
                }),
                tint: None,
            });
            for (i, group) in scene.glass.iter().enumerate() {
                let shapes = pieces.get(i).map_or(&[][..], |(material, shapes)| {
                    group.set_material(*material);
                    shapes
                });
                group.set_shapes(shapes.iter().map(|s| {
                    GlassShape::new(
                        rect(
                            margin + f64::from(s.x),
                            margin + f64::from(s.y),
                            s.w.into(),
                            s.h.into(),
                        ),
                        s.radius.into(),
                    )
                }));
            }
            cx.notify();
        })?;
        cx.run_until_parked();
        shoot(cx, self.handle.into(), width, height)
    }
}

impl Renderer {
    pub fn new(scale: f32) -> Result<Self> {
        let density = if scale < 2. { 2 } else { 1 };
        let mut cx = gpui::TestAppContext::builder()
            .with_text_system(gpui_platform::current_text_system())
            .with_renderer_factory(gpui_platform::current_headless_renderer)
            .build();
        let wide = Menu::Network.width();
        let tall = Menu::Control.height();
        let panel = [
            Menu::Network,
            Menu::DisplayDetail,
            Menu::Sharing,
            Menu::Bluetooth(MAX_ROWS as u8),
            Menu::Sound(MAX_ROWS as u8),
        ]
        .into_iter()
        .map(Menu::height)
        .fold(0., f32::max);
        let full = Target::new(&mut cx, wide, tall, MARGIN, scale, density)?;
        let moving = Target::new(&mut cx, wide, panel, MARGIN, scale, density)?;
        let rim = Target::new(&mut cx, wide, panel, RIM, scale, density)?;
        let slider = live::Host::new(&mut cx, live::Kind::Slider, scale, density)?;
        let switch = live::Host::new(&mut cx, live::Kind::Switch, scale, density)?;
        Ok(Self {
            slider,
            switch,
            full,
            moving,
            rim,
            cx,
            cached: Default::default(),
            scale,
            density,
        })
    }
    /// Live controls share the GPU device of the panels.
    #[allow(dead_code)]
    pub fn live<T>(
        &mut self,
        kind: live::Kind,
        act: impl FnOnce(&mut live::Host, &mut gpui::TestAppContext) -> T,
    ) -> T {
        let host = match kind {
            live::Kind::Slider => &mut self.slider,
            live::Kind::Switch => &mut self.switch,
        };
        act(host, &mut self.cx)
    }
    #[allow(dead_code)]
    pub fn live_height(&self) -> u32 {
        self.slider.height()
    }
    pub fn margin(&self) -> i32 {
        (MARGIN * self.scale).round() as i32
    }

    /// The area a panel can sample, in display pixels.
    pub fn size(&self) -> (i32, i32) {
        (
            (self.full.width / self.density) as i32,
            (self.full.height / self.density) as i32,
        )
    }

    /// Lines in the material are half a point wide, as on the 2x MacBook.
    pub fn optics(&self) -> f32 {
        self.scale.max(2.)
    }

    /// Clear's refraction profile depends on the shorter side, so tiles, the
    /// player and the edit pill need a material each. So does a pressed tile.
    fn pieces(&self, menu: Menu, press: Option<Press>) -> Pieces {
        pieces_for(menu, self.optics(), press)
    }

    /// One piece of glass between two states of a morph, over display pixels
    /// from `region`.
    #[allow(dead_code)]
    pub fn morph(
        &mut self,
        behind: &Pixmap,
        shape: Shape,
        from: &GlassMaterial,
        to: &GlassMaterial,
        progress: f32,
    ) -> Result<Pixmap> {
        let mut material = GlassMaterial::interpolated(from, to, progress.into());
        // The targets follow the glass in steps of whole pixels.
        let left = (shape.x * self.scale).floor() as i32;
        let top = (shape.y * self.scale).floor() as i32;
        let shape = Shape {
            x: shape.x - left as f32 / self.scale,
            y: shape.y - top as f32 / self.scale,
            ..shape
        };
        let size = |t: &Target| (t.width / self.density, t.height / self.density);
        let scene = cut(behind, left, top, size(&self.moving));
        let bg_fine = enlarge(&scene, self.density);
        let mut lens = self.moving.draw(
            &mut self.cx,
            bg_fine.clone(),
            &vec![(material, vec![shape])],
        )?;
        neutralize(&mut material);
        let neutral = (material.face_black * 255.).round() as i32;
        let rim = &self.rim;
        let flat = |c: u8| [c, c, c, 255].repeat((rim.width * rim.height) as usize);
        let light = rim.draw(&mut self.cx, flat(0), &vec![(material, vec![shape])])?;
        let white = rim.draw(&mut self.cx, flat(255), &vec![(material, vec![shape])])?;
        let inset = |margin: f32| (margin * self.scale).round() as usize;
        let inset = (inset(MARGIN) - inset(RIM)) * self.density as usize;
        let stride = lens.width() as usize;
        for (((line, bg_line), light), white) in lens.data_mut().as_chunks_mut::<4>().0
            [inset * stride..]
            .chunks_exact_mut(stride)
            .zip(bg_fine.as_chunks::<4>().0[inset * stride..].chunks_exact(stride))
            .zip(
                light
                    .data()
                    .as_chunks::<4>()
                    .0
                    .chunks_exact(rim.width as usize),
            )
            .zip(
                white
                    .data()
                    .as_chunks::<4>()
                    .0
                    .chunks_exact(rim.width as usize),
            )
        {
            for (((p, bg), light), white) in line[inset..]
                .iter_mut()
                .zip(&bg_line[inset..])
                .zip(light)
                .zip(white)
            {
                let a = 255 - white[0].saturating_sub(light[0]);
                if a == 0 {
                    continue;
                }
                let extra = rim_boost(Menu::Control, light[0], a, neutral);
                for c in 0..3 {
                    let bg_part = ((bg[c] as u16 * (255 - a as u16) + 127) / 255) as u8;
                    p[c] = p[c].saturating_add(extra).min(a.saturating_add(bg_part));
                }
            }
        }
        let mut out = behind.clone();
        let lens = resolve(lens, self.density);
        crate::reference::composite(&mut out, &lens, left, top);
        Ok(out)
    }

    pub fn popup(
        &mut self,
        p: Panel,
        scene: Option<Scene>,
        press: Option<Press>,
    ) -> Result<Surface> {
        let key = p.menu;
        let mut layer = self.surface(key)?;
        let neutral = (paint::material(key, self.optics()).face_black * 255.).round() as i32;
        let mut mask = None;
        if let Some(scene) = scene {
            let source = enlarge(&self.region(scene, p), self.density);
            let pieces = self.pieces(key, press);
            let lens = self.full.draw(&mut self.cx, source.clone(), &pieces)?;
            for ((dst, src), bg) in layer
                .data_mut()
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(lens.data().as_chunks::<4>().0)
                .zip(source.as_chunks::<4>().0)
            {
                let a = dst[3];
                if a == 0 {
                    continue;
                }
                let extra = rim_boost(key, dst[0], a, neutral);
                for c in 0..3 {
                    dst[c] = src[c]
                        .saturating_add(extra)
                        .saturating_sub(((bg[c] as u16 * (255 - a as u16) + 127) / 255) as u8)
                        .min(a);
                }
            }
        } else {
            // The dark menu's middle gray is supplied by the live backdrop brush.
            // Decompose the GPUI rim relative to that luminance into source-over
            // black or white. Keep the shadow outside the shape premultiplied.
            // Use the GPU contour as the live blur mask. Discard low-alpha
            // shadow pixels so the space between modules stays transparent.
            let mut coverage = layer.clone();
            for px in coverage.data_mut().as_chunks_mut::<4>().0 {
                let a = u16::from(px[3].saturating_sub(48)) * 255 / 207;
                *px = [a as u8; 4];
            }
            let bounds = tiny_skia::IntRect::from_xywh(
                self.margin(),
                self.margin(),
                (key.width() * self.scale).round() as u32,
                (key.height() * self.scale).round() as u32,
            )
            .unwrap();
            mask = resolve(coverage, self.density).clone_rect(bounds);
            for dst in layer.data_mut().as_chunks_mut::<4>().0 {
                // Remove the flat face using premultiplied coverage. The outer
                // black stroke and partial corner pixels retain their own alpha.
                if dst[0] == 0 {
                    continue;
                }
                let base = (neutral * dst[3] as i32 + 127) / 255;
                let diff = dst[0] as i32 - base;
                if diff >= 0 {
                    let extra = rim_boost(key, dst[0], dst[3], neutral);
                    let a = (((diff + extra as i32) * 255) / (255 - neutral)).min(255) as u8;
                    *dst = [a, a, a, a];
                } else {
                    *dst = [0, 0, 0, ((-diff * 255) / neutral.max(1)).min(255) as u8];
                }
            }
        }
        Ok(Surface {
            image: resolve(layer, self.density),
            mask,
        })
    }

    /// The part of the scene that the target covers for this panel, in display
    /// pixels, including samples beyond the menu edges.
    pub fn region(&self, scene: Scene, panel: Panel) -> Pixmap {
        let left = (panel.x * self.scale).round() as i32 - self.margin() - scene.x;
        let top = (panel.y * self.scale).round() as i32 - self.margin() - scene.y;
        let (width, height) = self.size();
        cut(scene.pixels, left, top, (width as u32, height as u32))
    }

    /// Separate the GPUI coverage, highlights and shadows from the unknown
    /// desktop. In premultiplied space black = foreground, white = foreground
    /// + (1 - alpha). The desktop itself stays inside Windows Composition.
    fn surface(&mut self, menu: Menu) -> Result<Pixmap> {
        if let Some((_, image)) = self.cached.iter().find(|(k, _)| *k == menu) {
            return Ok(image.clone());
        }
        let flat = |c: u8| [c, c, c, 255].repeat((self.full.width * self.full.height) as usize);
        let (dark, light) = (flat(0), flat(255));
        let mut pieces = self.pieces(menu, None);
        for (material, _) in &mut pieces {
            neutralize(material);
        }
        let mut layer = self.full.draw(&mut self.cx, dark, &pieces)?;
        let white = self.full.draw(&mut self.cx, light, &pieces)?;
        for (p, q) in layer
            .data_mut()
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(white.pixels())
        {
            let a = 255 - q.red().saturating_sub(p[0]);
            *p = [p[0].min(a), p[1].min(a), p[2].min(a), a];
        }
        if self.cached.len() == 6 {
            self.cached.pop_front();
        }
        self.cached.push_back((menu, layer.clone()));
        Ok(layer)
    }
}

/// Part of an image. Its outermost pixels repeat beyond its edges.
fn cut(source: &Pixmap, left: i32, top: i32, size: (u32, u32)) -> Pixmap {
    let src = source.data().as_chunks::<4>().0;
    let (w, h) = (source.width() as i32, source.height() as i32);
    let (width, height) = (size.0 as i32, size.1 as i32);
    let mut out = Pixmap::new(width as u32, height as u32).unwrap();
    // Repeat the outermost pixels where the target leaves the scene.
    let inside = left.clamp(0, w - 1)..(left + width).clamp(1, w);
    for (y, row) in out
        .data_mut()
        .chunks_exact_mut(width as usize * 4)
        .enumerate()
    {
        let from = (y as i32 + top).clamp(0, h - 1) as usize * w as usize;
        let line = &src[from..from + w as usize];
        let row = row.as_chunks_mut::<4>().0;
        let start = (inside.start - left).clamp(0, width - 1) as usize;
        let n = inside.len().min(row.len() - start);
        row[..start].fill(line[inside.start as usize]);
        row[start..start + n]
            .copy_from_slice(&line[inside.start as usize..inside.start as usize + n]);
        row[start + n..].fill(line[inside.end as usize - 1]);
    }
    out
}

/// Leave only what the glass adds of its own: its flat face, light and shadow.
fn neutralize(material: &mut GlassMaterial) {
    material.face_white = material.face_black;
    material.face_saturation = 0.;
    material.bleed_opacity = 0.;
    material.outer_refraction_opacity = 0.;
}

/// Group shapes by resolved `GlassMaterial` for `menu` at optical scale `optics`.
pub fn pieces_for(
    menu: Menu,
    optics: f32,
    press: Option<Press>,
) -> Vec<(GlassMaterial, Vec<Shape>)> {
    if menu != Menu::Control {
        return vec![(paint::material(menu, optics), menu.shapes())];
    }
    let mut pieces: Vec<(GlassMaterial, Vec<Shape>)> = Vec::new();
    for (i, shape) in menu.shapes().into_iter().enumerate() {
        let light = press.map_or(0., |(tile, light)| if tile == i { light } else { 0. });
        let material = paint::pressed_material(shape.w.min(shape.h), optics, light);
        match pieces.iter_mut().find(|(m, _)| *m == material) {
            Some((_, shapes)) => shapes.push(shape),
            None => pieces.push((material, vec![shape])),
        }
    }
    pieces
}

/// Read a finished frame back.
pub fn shoot(
    cx: &mut gpui::TestAppContext,
    window: gpui::AnyWindowHandle,
    width: u32,
    height: u32,
) -> Result<Pixmap> {
    let shot = cx.capture_screenshot(window)?;
    ensure!(
        shot.pixels().len() == (width * height) as usize,
        "unexpected GPUI target size"
    );
    let mut out = Pixmap::new(width, height).unwrap();
    for (p, &[b, g, r, a]) in out
        .data_mut()
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(shot.pixels())
    {
        *p = [r, g, b, a];
    }
    Ok(out)
}

/// Average the premultiplied samples of each display pixel.
pub fn resolve(fine: Pixmap, density: u32) -> Pixmap {
    if density == 1 {
        return fine;
    }
    let mut out = Pixmap::new(fine.width() / 2, fine.height() / 2).unwrap();
    let stride = fine.width() as usize * 4;
    for (row, pair) in out
        .data_mut()
        .chunks_exact_mut(stride / 2)
        .zip(fine.data().chunks_exact(stride * 2))
    {
        let (top, bottom) = pair.split_at(stride);
        for ((dst, a), b) in row
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(top.as_chunks::<8>().0)
            .zip(bottom.as_chunks::<8>().0)
        {
            for c in 0..4 {
                let sum = a[c] as u16 + a[c + 4] as u16 + b[c] as u16 + b[c + 4] as u16;
                dst[c] = ((sum + 2) / 4) as u8;
            }
        }
    }
    out
}

/// Repeat display pixels for a target of twice the density.
pub fn enlarge(region: &Pixmap, density: u32) -> Vec<u8> {
    if density == 1 {
        return region.data().to_vec();
    }
    let stride = region.width() as usize * 8;
    let mut pixels = vec![0; stride * region.height() as usize * 2];
    for (pair, line) in pixels
        .chunks_exact_mut(stride * 2)
        .zip(region.data().chunks_exact(stride / 2))
    {
        let (top, bottom) = pair.split_at_mut(stride);
        for (two, px) in top
            .as_chunks_mut::<8>()
            .0
            .iter_mut()
            .zip(line.as_chunks::<4>().0)
        {
            two[..4].copy_from_slice(px);
            two[4..].copy_from_slice(px);
        }
        bottom.copy_from_slice(top);
    }
    pixels
}

// The Mac's Clear highlights peak brighter than the SDR preview. Recover
// the highlight from the neutral GPU pass, preserving directional falloff.
// In particular this must remain zero in the middle and between the tiles.
fn rim_boost(menu: Menu, red: u8, alpha: u8, neutral: i32) -> u8 {
    if !menu.is_panel() {
        return 0;
    }
    let light = (red as i32 - (neutral * alpha as i32 + 127) / 255).max(0);
    ((light * light + 8) / 16).min(255) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_control_center_uses_clear_optics() {
        use uiui::glass::{Appearance, GlassMaterial, GlassVariant};
        use uiui_render::geometry::size;
        for side in [24., 64., 140.] {
            let clear =
                GlassMaterial::resolve(GlassVariant::Clear, size(side, side), Appearance::Dark, 2.);
            let actual = paint::clear_material(side as f32, 2.);
            assert_eq!(actual.capture_scale, clear.capture_scale);
            assert_eq!(
                actual.inner_refraction_amount,
                clear.inner_refraction_amount
            );
            assert_eq!(
                actual.inner_refraction_height,
                clear.inner_refraction_height
            );
            assert_eq!(actual.fill_blur_radius, 0.);
            assert!(actual.blur_radius > clear.blur_radius);
        }
        let panel = paint::material(Menu::Control, 1.25);
        assert_eq!(panel, paint::clear_material(64., 1.25));
        // A panel is the same glass, only blurrier.
        let detail = paint::material(Menu::Network, 1.25);
        assert_eq!(
            (detail.face_white, detail.face_black, detail.face_saturation),
            (panel.face_white, panel.face_black, panel.face_saturation)
        );
        assert!(detail.fill_blur_radius == 0. && detail.blur_radius > panel.blur_radius);
        assert!(paint::material(Menu::Apple, 1.25).fill_blur_radius > 0.);
    }

    #[test]
    #[ignore = "requires a Windows D3D11 renderer"]
    fn popup_coverage_on_gpu() -> Result<()> {
        let mut gpu = Renderer::new(2.)?;
        let image = gpu.surface(Menu::Apple)?;
        let at = |x: i32, y: i32| {
            image
                .pixel((x + gpu.margin()) as u32, (y + gpu.margin()) as u32)
                .unwrap()
        };
        let shadow = |d| {
            [
                at(458 + d, 300).alpha(),
                at(200, -1 - d).alpha(),
                at(200, 610 + d).alpha(),
            ]
        };
        // Each triplet is side, above, below. Strike a line perpendicular
        // to each edge at 0.5 pt, 6.5 pt, ... from the AX bounds.
        let reference = [
            [30, 17, 44],
            [21, 10, 36],
            [14, 6, 27],
            [8, 3, 19],
            [4, 1, 12],
            [2, 0, 7],
        ];
        for (i, want) in reference.into_iter().enumerate() {
            let got = shadow(1 + i as i32 * 12);
            assert!(
                got.iter().zip(want).all(|(&a, b)| a.abs_diff(b) <= 3),
                "sample {i}, got {got:?}, expected {want:?}"
            );
        }
        assert_eq!(at(200, 200).alpha(), 255);
        assert!(at(0, 0).alpha() < 96);
        assert_eq!(at(200, 720).alpha(), 0);
        let p = Panel {
            x: 5.,
            y: 34.,
            menu: Menu::Apple,
        };
        let live = gpu.popup(p, None, None)?;
        assert_eq!(live.image.pixel(312, 312).unwrap().alpha(), 0);
        assert_eq!(live.image.data(), gpu.popup(p, None, None)?.image.data());
        let center = gpu.popup(
            Panel {
                menu: Menu::Control,
                ..p
            },
            None,
            None,
        )?;
        let peak = center.image.pixel(246, 112).unwrap().red();
        let shoulder = center.image.pixel(246, 115).unwrap().red();
        assert!(peak > 70 && shoulder < peak / 2);
        assert_eq!(center.image.pixel(246, 170).unwrap().alpha(), 0);
        let center = center.mask.unwrap();
        for tile in Menu::Control.shapes() {
            let (x, y) = tile.center();
            assert_eq!(
                center
                    .pixel((x * 2.) as u32, (y * 2.) as u32)
                    .unwrap()
                    .alpha(),
                255
            );
        }
        for (x, y) in [(146, 32), (70, 70), (70, 335 + 38), (270, 470)] {
            assert_eq!(
                center.pixel(x * 2, y * 2).unwrap().alpha(),
                0,
                "mask bridged gap at {x},{y}"
            );
        }
        // Horizontal insets in the 2x MacBook Display corner. Test the GPU
        // contour on both sliders, including the straight section at the side.
        for top in [304, 380] {
            for (row, want) in [
                (2, 34),
                (6, 24),
                (10, 18),
                (14, 14),
                (20, 9),
                (24, 6),
                (44, 0),
            ] {
                let inset = (0..65)
                    .find(|&x| center.pixel(x, top * 2 + row).unwrap().alpha() >= 128)
                    .unwrap();
                assert!(
                    inset.abs_diff(want) <= 2,
                    "slider at {top}, row {row}: {inset} vs {want}"
                );
            }
        }
        // A feature outside the unrefracted sample must be visible inside
        // the curved edge. The center stays uniform over the same source.
        let control = Panel {
            x: 56.,
            y: 56.,
            menu: Menu::Control,
        };
        let mut stripes = Pixmap::new(840, 1192).unwrap();
        stripes.fill(tiny_skia::Color::BLACK);
        let stride = stripes.width() as usize * 4;
        stripes.data_mut()[164 * stride..188 * stride].fill(255);
        let behind = gpu.region(
            Scene {
                pixels: &stripes,
                x: 0,
                y: 0,
            },
            control,
        );
        let pieces = gpu.pieces(control.menu, None);
        let pixels = enlarge(&behind, gpu.density);
        let lens = gpu.full.draw(&mut gpu.cx, pixels, &pieces)?;
        let at = |y: u32| lens.pixel(242, 112 + y).unwrap().red();
        let peak = (2..22).map(at).max().unwrap();
        assert!(
            peak > at(31) + 55,
            "missing refraction in Clear lens: {peak} vs {}",
            at(31)
        );
        Ok(())
    }

    /// Render the round tile over the gray of the MacBook capture.
    #[test]
    #[ignore = "requires a Windows D3D11 renderer"]
    fn rim_matches_the_macbook_at_every_scale() -> Result<()> {
        for scale in [1., 1.25, 1.5, 2.] {
            let mut gpu = Renderer::new(scale)?;
            let panel = Panel {
                x: 56.,
                y: 56.,
                menu: Menu::Control,
            };
            let mut gray = Pixmap::new(1100, 1400).unwrap();
            gray.fill(tiny_skia::Color::from_rgba8(36, 36, 36, 255));
            let scene = Scene {
                pixels: &gray,
                x: 0,
                y: 0,
            };
            gpu.popup(panel, Some(scene), None)?;
            let start = std::time::Instant::now();
            for _ in 0..20 {
                gpu.popup(panel, Some(scene), None)?;
            }
            let ms = start.elapsed().as_secs_f64() * 50.;
            let image = gpu.popup(panel, Some(scene), None)?.image;
            let tile = crate::controls::TILES[4];
            let at = |x: f32, y: f32| {
                let p = image.pixel(x as u32, y as u32).unwrap();
                p.red() as i32 + (36 * (255 - p.alpha() as i32) + 127) / 255
            };
            let pad = gpu.margin() as f32;
            let (cx, cy) = tile.center();
            let side: Vec<_> = (-3..7)
                .map(|i| at(pad + (tile.x * scale).round() + i as f32, pad + cy * scale))
                .collect();
            let top: Vec<_> = (-3..7)
                .map(|i| at(pad + cx * scale, pad + (tile.y * scale).round() + i as f32))
                .collect();
            println!("{scale}x {ms:.1} ms | side {side:?} | top {top:?}");
            // Darkest pixel of the 2x MacBook capture, area-resampled to
            // each scale. A full-pixel stroke would be near 8 everywhere.
            let want = match scale {
                2. => 8,
                1.5 => 17,
                _ => 21,
            };
            let dark = *side.iter().min().unwrap();
            assert!(dark.abs_diff(want) <= 5, "{scale}x stroke {dark}");
            assert!(
                side[5..].iter().all(|v| v.abs_diff(55) <= 2),
                "face {side:?}"
            );
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires a Windows D3D11 renderer"]
    fn a_panel_looks_the_same_when_it_stops_growing() -> Result<()> {
        for scale in [1.25, 1.5, 2.] {
            let mut gpu = Renderer::new(scale)?;
            let back = crate::reference::backdrop(900, 900, scale);
            for menu in [Menu::Network, Menu::DisplayDetail] {
                let p = Panel {
                    x: 60.,
                    y: 60.,
                    menu,
                };
                let scene = Scene {
                    pixels: &back,
                    x: 0,
                    y: 0,
                };
                let behind = gpu.region(scene, p);
                let glass = paint::material(menu, gpu.optics());
                let moving = gpu.morph(&behind, menu.shapes()[0], &glass, &glass, 1.)?;
                let mut still = behind.clone();
                let image = gpu.popup(p, Some(scene), None)?.image;
                crate::reference::composite(&mut still, &image, 0, 0);
                let gaps = moving.data().iter().zip(still.data());
                let worst = gaps.clone().map(|(a, b)| a.abs_diff(*b)).max().unwrap();
                let off = gaps.filter(|(a, b)| a.abs_diff(**b) > 3).count();
                println!("{scale} {menu:?} worst {worst}, {off} channels off by more than 3");
                // Only a few pixels on the corners differ, by less than one can see.
                assert!(worst <= 16 && off < 1000, "{menu:?} changes by {worst}");
            }
        }
        Ok(())
    }
}
