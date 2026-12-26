//! Deterministic offscreen test. The backdrop belongs to this process, so the real
//! GPUI-Glass D3D11 renderer can sample it, including the pixels outside the menu.
use crate::{
    menu::*,
    paint::{self, Fonts},
};
use anyhow::{Result, ensure};
use gpui::{AppContext as _, Context, IntoElement, Render, Styled as _, Window, canvas, px};
use std::rc::Rc;
use tiny_skia::{Pixmap, PixmapPaint, Transform};
use uiui::glass::{GlassGroup, GlassShape};
use uiui_render::{
    geometry::rect,
    layer::{Contents, ImageData, Layer},
};

/// Curves with hard edges and smooth gradients reveal both lens displacement and banding.
pub fn backdrop(width: u32, height: u32) -> Pixmap {
    let mut image = Pixmap::new(width, height).unwrap();
    for (i, p) in image
        .data_mut()
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .enumerate()
    {
        let x = (i as u32 % width) as f32 / width as f32;
        let y = (i as u32 / width) as f32 / height as f32;
        let mut color = [22., 32., 94.];
        let mut mix = |target: [f32; 3], a: f32| {
            for j in 0..3 {
                color[j] += (target[j] - color[j]) * a.clamp(0., 1.);
            }
        };
        let t = 0.54 * x + y;
        let u = x - 0.18 * t * t;
        mix([67., 161., 254.], 0.7 + y - x * 1.3);
        mix(
            [253., 148., 168.],
            (x * 3.1 + y * 0.68 - 0.27).clamp(0., 1.),
        );
        mix([255., 220., 169.], 1. - ((x - 0.5) * 4. + y * 0.59).abs());
        let a = y - 0.51 - 0.21 * (x * 6.6 - 0.7).cos() + 0.26 * x;
        if a > 0. {
            mix([239., 95., 147.], 1.);
            mix([109., 42., 163.], (a * 1.75).sqrt() + x * 0.38);
        }
        let b = y - 0.52 + 0.27 * (x * 5.2 + 1.4).sin() + 0.46 * x;
        if b > 0. {
            mix([137., 75., 255.], 1.);
            mix([38., 31., 130.], (b * 1.3).sqrt() + 0.3 * x);
            mix([250., 150., 216.], (1. - b * 8.).powi(3).max(0.) * 0.86);
        }
        let c = y - 0.91 + (x - 0.37).powi(2) * 2.8 + 0.12 * (7. * x).sin();
        if c > 0. {
            mix([36., 169., 248.], 1.);
            mix([5., 24., 109.], (c * 1.6).sqrt() + 0.18);
            mix([87., 228., 255.], (1. - c * 5.).powi(3).max(0.));
        }
        if u < 0.145 {
            mix([38., 92., 242.], 1.);
            mix([10., 14., 74.], (0.145 - u).sqrt() * 2.2);
            mix([113., 229., 255.], (1. - (0.145 - u) * 28.).powi(3).max(0.));
        }
        // Fixed, zero-mean dither at the last quantization step.
        let noise = ((i as u32).wrapping_mul(2654435761) >> 24) as f32 / 255. - 0.5;
        for j in 0..3 {
            p[j] = (color[j] + 0.5 + noise) as u8
        }
        p[3] = 255;
    }
    image
}

struct Scene {
    base: Layer,
    _glass: GlassGroup,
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

fn composite(dst: &mut Pixmap, src: &Pixmap, x: i32, y: i32) {
    dst.draw_pixmap(
        x,
        y,
        src.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
}

fn render(width: u32, height: u32, scale: f32, fonts: &Fonts, macbook: bool) -> Result<Pixmap> {
    let state = State {
        open: Some(Menu::Apple),
        selected: Some(2),
        macbook,
        ..Default::default()
    };
    let layout = Layout::new(&state, fonts, width as f32 / scale);
    let p = layout.panel.unwrap();
    let image = backdrop(width, height);
    // The full-resolution bar is a sibling of the glass, just as on the desktop.
    // Keep its glyphs out of the texture filtering and color conversion below.
    let bar = paint::bar(width, scale, &layout, &state, "Sat  9:41 AM", fonts);
    let mut clean = image
        .clone_rect(tiny_skia::IntRect::from_xywh(0, 0, width, bar.height()).unwrap())
        .unwrap();
    composite(&mut clean, &bar, 0, 0);
    let mut pixels = image.take();
    for px in pixels.as_chunks_mut::<4>().0 {
        px.swap(0, 2)
    }
    let (w, h) = (width as f32 / scale, height as f32 / scale);
    let base = Layer::new();
    base.set_frame(rect(0., 0., w.into(), h.into()));
    base.set_contents(Contents::Image {
        data: Rc::new(ImageData {
            width,
            height,
            pixels,
        }),
        tint: None,
    });
    let group = GlassGroup::new(scale.into());
    group.set_material(paint::material(p.height, scale));
    group.set_shapes([GlassShape::new(
        rect(p.x.into(), p.y.into(), POPUP_WIDTH.into(), p.height.into()),
        RADIUS.into(),
    )]);
    base.add_sublayer(group.layer());
    let mut cx = gpui::TestAppContext::builder()
        .with_text_system(gpui_platform::current_text_system())
        .with_renderer_factory(gpui_platform::current_headless_renderer)
        .build();
    let handle = cx.open_headless_window(gpui::size(px(w), px(h)), |_, app| {
        app.new(|_| Scene {
            base,
            _glass: group,
        })
    })?;
    cx.platform()
        .window(handle.into())
        .unwrap()
        .simulate_scale_factor_change(scale);
    cx.run_until_parked();
    let shot = cx.capture_screenshot(handle.into())?;
    ensure!(
        shot.pixels().len() == (width * height) as usize,
        "unexpected GPUI target size"
    );
    let mut image = Pixmap::new(width, height).unwrap();
    for (pixel, &[b, g, r, a]) in image
        .data_mut()
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(shot.pixels())
    {
        pixel.copy_from_slice(&[r, g, b, a]);
    }
    composite(&mut image, &clean, 0, 0);
    let popup = paint::popup(Menu::Apple, &state, fonts, scale, false);
    composite(
        &mut image,
        &popup,
        (p.x * scale).round() as i32,
        (p.y * scale).round() as i32,
    );
    Ok(image)
}

pub fn export() -> Result<()> {
    let fonts = Fonts::new();
    println!(
        "Inter widths in pt | File {:.2} | File Bold {:.2} | Edit View Window Help {:.2}",
        fonts.width("File", false),
        fonts.width("File", true),
        fonts.width("Edit View Window Help", false)
    );
    std::fs::create_dir_all("captures")?;
    for (width, height, scale, mac, name) in [
        (1400, 500, 1.25, false, "desktop"),
        (2940, 800, 2., true, "macbook"),
    ] {
        let image = render(width, height, scale, &fonts, mac)?;
        image.save_png(format!("captures/{name}.png"))?;
        let bar = image
            .clone_rect(
                tiny_skia::IntRect::from_xywh(0, 0, width, if mac { 66 } else { 30 }).unwrap(),
            )
            .unwrap();
        bar.save_png(format!("captures/{name}-bar.png"))?;
        let state = State {
            macbook: mac,
            ..Default::default()
        };
        let layout = Layout::new(&state, &fonts, width as f32 / scale);
        let idle = paint::bar(width, scale, &layout, &state, "Sat  9:41 AM", &fonts);
        let mut scene = backdrop(width, height);
        composite(&mut scene, &idle, 0, 0);
        scene
            .clone_rect(tiny_skia::IntRect::from_xywh(0, 0, width, idle.height()).unwrap())
            .unwrap()
            .save_png(format!("captures/{name}-idle.png"))?;
    }
    Ok(())
}

struct Diff {
    changed: usize,
    mean: f64,
    peak: u8,
    heat: Pixmap,
}

fn difference(a: &Pixmap, b: &Pixmap) -> Result<Diff> {
    ensure!(
        a.width() == b.width() && a.height() == b.height(),
        "different sizes ({}x{} and {}x{}), compare at the same backing scale and crop",
        a.width(),
        a.height(),
        b.width(),
        b.height()
    );
    let mut heat = Pixmap::new(a.width(), a.height()).unwrap();
    let (mut changed, mut total, mut peak) = (0, 0u64, 0);
    for ((a, b), out) in a
        .pixels()
        .iter()
        .zip(b.pixels())
        .zip(heat.data_mut().as_chunks_mut::<4>().0)
    {
        let d = [
            a.red().abs_diff(b.red()),
            a.green().abs_diff(b.green()),
            a.blue().abs_diff(b.blue()),
            a.alpha().abs_diff(b.alpha()),
        ];
        total += d.iter().map(|&v| u64::from(v)).sum::<u64>();
        let m = *d.iter().max().unwrap();
        peak = peak.max(m);
        changed += usize::from(m != 0);
        *out = [m.saturating_mul(4), m, 0, 255];
    }
    Ok(Diff {
        changed,
        mean: total as f64 / a.data().len() as f64,
        peak,
        heat,
    })
}

pub fn compare(reference: &str, candidate: &str) -> Result<()> {
    let a = Pixmap::load_png(reference)?;
    let b = Pixmap::load_png(candidate)?;
    let result = difference(&a, &b)?;
    std::fs::create_dir_all("captures")?;
    let path = std::path::Path::new("captures/difference.png");
    if path.exists() {
        let output = path.canonicalize()?;
        ensure!(
            output != std::fs::canonicalize(reference)?
                && output != std::fs::canonicalize(candidate)?,
            "difference output would overwrite the input"
        );
    }
    result.heat.save_png(path)?;
    println!(
        "{} of {} pixels changed | mean absolute RGBA error {:.4}/255 | max {}/255 | {}",
        result.changed,
        a.pixels().len(),
        result.mean,
        result.peak,
        path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compares_exact_pixels_without_resampling() {
        let a = Pixmap::new(2, 1).unwrap();
        let mut b = a.clone();
        assert_eq!(difference(&a, &b).unwrap().changed, 0);
        b.data_mut()[3] = 24;
        let d = difference(&a, &b).unwrap();
        assert_eq!((d.changed, d.mean, d.peak), (1, 3., 24));
        assert!(difference(&a, &Pixmap::new(1, 2).unwrap()).is_err());
    }
}
