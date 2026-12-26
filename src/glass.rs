//! GPUI renders the popup, including its continuous corners and perimeter, on
//! the user's GPU. A reusable D3D11 target avoids creating a device per menu.
use crate::{menu::*, paint};
use anyhow::{Result, ensure};
use gpui::{AppContext as _, Context, IntoElement, Render, Styled as _, Window, canvas, px};
use std::rc::Rc;
use tiny_skia::Pixmap;
use uiui::glass::{GlassGroup, GlassShape};
use uiui_render::{
    geometry::rect,
    layer::{Contents, ImageData, Layer},
};

pub const MARGIN: f32 = 56.;
struct Scene {
    base: Layer,
    glass: GlassGroup,
}
impl Render for Scene {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let base = self.base.clone();
        canvas(
            |_, _, _| {},
            move |bounds, (), win, _| uiui_render::paint(&base, bounds.origin, bounds, win),
        )
        .size_full()
    }
}

pub struct Renderer {
    handle: gpui::WindowHandle<Scene>,
    cx: gpui::TestAppContext,
    pub scale: f32,
    width: u32,
    height: u32,
    // These are static material overlays. The live backdrop stays in DWM.
    cached: std::collections::VecDeque<(u32, Pixmap)>,
}

impl Renderer {
    pub fn new(scale: f32) -> Result<Self> {
        // Integral target sizes at quarter-step Windows DPI settings.
        let width = (344. * scale).round() as u32;
        let height = (420. * scale).round() as u32;
        let (w, h) = (width as f32 / scale, height as f32 / scale);
        let cx = gpui::TestAppContext::builder()
            .with_text_system(gpui_platform::current_text_system())
            .with_renderer_factory(gpui_platform::current_headless_renderer)
            .build();
        let base = Layer::new();
        base.set_frame(rect(0., 0., w.into(), h.into()));
        let glass = GlassGroup::new(scale.into());
        base.add_sublayer(glass.layer());
        let handle = cx.open_headless_window(gpui::size(px(w), px(h)), |_, app| {
            app.new(|_| Scene { base, glass })
        })?;
        cx.platform()
            .window(handle.into())
            .unwrap()
            .simulate_scale_factor_change(scale);
        cx.run_until_parked();
        Ok(Self {
            handle,
            cx,
            cached: Default::default(),
            scale,
            width,
            height,
        })
    }
    pub fn margin(&self) -> i32 {
        (MARGIN * self.scale).round() as i32
    }

    fn draw(
        &mut self,
        mut pixels: Vec<u8>,
        h: f32,
        material: uiui::glass::GlassMaterial,
    ) -> Result<Pixmap> {
        for p in pixels.as_chunks_mut::<4>().0 {
            p.swap(0, 2)
        }
        let (width, height, scale) = (self.width, self.height, self.scale);
        let margin = self.margin() as f64 / scale as f64;
        self.handle.update(&mut self.cx, |scene, _, cx| {
            scene.base.set_contents(Contents::Image {
                data: Rc::new(ImageData {
                    width,
                    height,
                    pixels,
                }),
                tint: None,
            });
            scene.glass.set_material(material);
            scene.glass.set_shapes([GlassShape::new(
                rect(margin, margin, POPUP_WIDTH.into(), h.into()),
                RADIUS.into(),
            )]);
            cx.notify();
        })?;
        self.cx.run_until_parked();
        let shot = self.cx.capture_screenshot(self.handle.into())?;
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

    pub fn popup(&mut self, p: Panel, scene: Option<&Pixmap>) -> Result<Pixmap> {
        let key = p.height.to_bits();
        if scene.is_none()
            && let Some((_, image)) = self.cached.iter().find(|(k, _)| *k == key)
        {
            return Ok(image.clone());
        }
        let mut layer = self.surface(p.height)?;
        if let Some(source) = scene {
            let lens = self.over(source, p)?;
            let x = (p.x * self.scale).round() as i32 - self.margin();
            let y = (p.y * self.scale).round() as i32 - self.margin();
            let full = source.data().as_chunks::<4>().0;
            for (i, (dst, src)) in layer
                .data_mut()
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(lens.data().as_chunks::<4>().0)
                .enumerate()
            {
                if dst[3] == 0 {
                    continue;
                }
                let u = (x + (i as u32 % self.width) as i32).clamp(0, source.width() as i32 - 1);
                let v = (y + (i as u32 / self.width) as i32).clamp(0, source.height() as i32 - 1);
                let bg = full[v as usize * source.width() as usize + u as usize];
                let a = dst[3];
                for c in 0..3 {
                    dst[c] = src[c]
                        .saturating_sub(((bg[c] as u16 * (255 - a as u16) + 127) / 255) as u8)
                        .min(a);
                }
            }
        } else {
            // The dark menu's middle gray is supplied by the live backdrop brush.
            // Decompose the GPUI rim relative to that luminance into source-over
            // black or white. Keep the shadow outside the shape premultiplied.
            let neutral = (paint::material(p.height, self.scale).face_black * 255.).round() as i32;
            for dst in layer.data_mut().as_chunks_mut::<4>().0 {
                // Remove the flat face using premultiplied coverage. The outer
                // black stroke and partial corner pixels retain their own alpha.
                if dst[0] == 0 {
                    continue;
                }
                let base = (neutral * dst[3] as i32 + 127) / 255;
                let diff = dst[0] as i32 - base;
                if diff >= 0 {
                    let a = ((diff * 255) / (255 - neutral)).min(255) as u8;
                    *dst = [a, a, a, a];
                } else {
                    *dst = [0, 0, 0, ((-diff * 255) / neutral.max(1)).min(255) as u8];
                }
            }
            if self.cached.len() == 4 {
                self.cached.pop_front();
            }
            self.cached.push_back((key, layer.clone()));
        }
        Ok(layer)
    }

    /// The demo owns the scene. The lens can read samples beyond the menu edges.
    fn over(&mut self, source: &Pixmap, panel: Panel) -> Result<Pixmap> {
        let left = (panel.x * self.scale).round() as i32 - self.margin();
        let top = (panel.y * self.scale).round() as i32 - self.margin();
        let mut pixels = Vec::with_capacity((self.width * self.height * 4) as usize);
        let src = source.data().as_chunks::<4>().0;
        for y in 0..self.height as i32 {
            let row =
                (y + top).clamp(0, source.height() as i32 - 1) as usize * source.width() as usize;
            for x in 0..self.width as i32 {
                let col = (x + left).clamp(0, source.width() as i32 - 1) as usize;
                pixels.extend_from_slice(&src[row + col]);
            }
        }
        self.draw(
            pixels,
            panel.height,
            paint::material(panel.height, self.scale),
        )
    }

    /// Separate the GPUI coverage, highlights and shadows from the unknown
    /// desktop. In premultiplied space black = foreground, white = foreground
    /// + (1 - alpha). The desktop itself stays inside Windows Composition.
    fn surface(&mut self, h: f32) -> Result<Pixmap> {
        let flat = |c: u8| [c, c, c, 255].repeat((self.width * self.height) as usize);
        let (dark, light) = (flat(0), flat(255));
        let mut m = paint::material(h, self.scale);
        m.face_white = m.face_black;
        m.face_saturation = 0.;
        m.bleed_opacity = 0.;
        m.outer_refraction_opacity = 0.;
        let mut layer = self.draw(dark, h, m)?;
        let white = self.draw(light, h, m)?;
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
        Ok(layer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires a Windows D3D11 renderer"]
    fn popup_coverage_on_gpu() -> Result<()> {
        let mut gpu = Renderer::new(2.)?;
        let image = gpu.surface(Menu::Apple.height())?;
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
            height: Menu::Apple.height(),
        };
        let live = gpu.popup(p, None)?;
        assert_eq!(live.pixel(312, 312).unwrap().alpha(), 0);
        assert_eq!(live.data(), gpu.popup(p, None)?.data());
        Ok(())
    }
}
