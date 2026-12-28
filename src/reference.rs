//! Deterministic offscreen test. The backdrop belongs to this process, so the real
//! GPUI-Glass D3D11 renderer can sample it, including the pixels outside the menu.
use crate::{
    menu::*,
    paint::{self, Fonts},
};
use anyhow::{Result, ensure};
use tiny_skia::Pixmap;
/// Preview can use a local clean wallpaper sample from the reference clip.
/// This file has no Spotlight UI, dock or menu bar. Live glass always samples
/// the actual Windows desktop, and the pixel tests keep their fixed pattern.
pub fn preview_backdrop(width: u32, height: u32, scale: f32) -> Pixmap {
    let source = std::env::current_exe().ok().and_then(|exe| {
        exe.parent()?
            .ancestors()
            .take(5)
            .find_map(|dir| Pixmap::load_png(dir.join("references/local/spotlight-wall.png")).ok())
    });
    let Some(source) = source else {
        return backdrop(width, height, scale);
    };
    let mut dst = Pixmap::new(width, height).unwrap();
    let mut paint = tiny_skia::Paint::default();
    let factor = (width as f32 / source.width() as f32).max(height as f32 / source.height() as f32);
    let offset = (width as f32 - source.width() as f32 * factor) * 0.5;
    paint.shader = tiny_skia::Pattern::new(
        source.as_ref(),
        tiny_skia::SpreadMode::Pad,
        tiny_skia::FilterQuality::Bilinear,
        1.0,
        tiny_skia::Transform::from_scale(factor, factor).post_translate(offset, 0.),
    );
    dst.fill_rect(
        tiny_skia::Rect::from_xywh(0., 0., width as f32, height as f32).unwrap(),
        &paint,
        tiny_skia::Transform::identity(),
        None,
    );
    dst
}

/// A synthetic indigo gradient behind the Apple menu, with curved changes in
/// luminance to exercise refraction as the user tracks across the other titles.
pub fn backdrop(width: u32, height: u32, scale: f32) -> Pixmap {
    let mut image = Pixmap::new(width, height).unwrap();
    let smooth = |v: f32| {
        let t = v.clamp(0., 1.);
        t * t * (3. - 2. * t)
    };
    let edge = 1.6 / height as f32;
    for (i, p) in image
        .data_mut()
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .enumerate()
    {
        let x = (i as u32 % width) as f32 / width as f32;
        let y = (i as u32 / width) as f32 / height as f32;
        let t = (1.15 * y).min(1.);
        let middle = smooth((t - 0.1) * 2.1);
        let mut color = [
            13. + 87. * t + 7. * middle,
            6. + 58. * t + 12. * middle,
            136. + 63. * (2. * t - t * t) + 14. * smooth(y * 9.) - 18. * middle * t,
        ];
        let mut mix = |target: [f32; 3], a: f32| {
            for j in 0..3 {
                color[j] += (target[j] - color[j]) * a.clamp(0., 1.);
            }
        };
        let rise = smooth((x - 0.155) * 3.2);
        let sky = 0.36 + 0.33 * (x * 6.3 - 1.6).cos();
        mix([36., 86., 234.], rise * (0.6 + 0.4 * sky));
        mix([137., 192., 255.], rise * smooth((y + sky - 0.5) * 1.32));
        mix(
            [255., 183., 216.],
            rise * smooth(1. - ((x - 0.60) * 2.6).abs()) * smooth(y * 1.6),
        );
        // A narrow curved ridge crosses the panel so the optics are visible
        // even at the leftmost menu position.
        let u = x * width as f32 / height as f32 - 0.46 - 0.58 * (y - 0.79).powi(2);
        let shoulder = smooth(u / (0.005 + edge) + 0.5) * smooth(1. - u * 1.6);
        mix([20., 19., 125.], shoulder * 0.9);
        mix([134., 162., 255.], shoulder * 0.76 * (-u.abs() * 25.).exp());
        let far = y - 0.58 + 0.24 * (x * 7.7 + 0.4).cos() + 0.26 * x;
        let fade = smooth((x - 0.15) * 6.5);
        let blue = fade * smooth(far / (0.003 + edge) + 0.5);
        mix([111., 178., 255.], blue);
        mix([68., 57., 218.], blue * smooth(far * 1.75 + 0.12));
        mix([221., 209., 255.], blue * 0.68 * (-far.abs() * 18.).exp());
        let fold = y - 0.94 + 0.50 * (x * 5.2 - 0.78).sin() + 0.57 * x;
        let violet = fade * smooth(fold / (0.002 + edge) + 0.5);
        mix([162., 142., 255.], violet);
        mix([68., 35., 200.], violet * smooth(fold * 1.8 + 0.2));
        mix(
            [246., 217., 255.],
            violet * 0.74 * (-fold.abs() * 15.).exp(),
        );
        let front = y - 0.91 - 0.29 * (x * 5.1 - 1.73).cos() + 0.58 * x;
        let wave = fade * smooth(front / (0.002 + edge) + 0.5);
        mix([52., 165., 251.], wave);
        mix([21., 34., 168.], wave * smooth(front * 1.55 + 0.1));
        mix([12., 17., 102.], wave * smooth(front * 0.99));
        mix([134., 245., 255.], wave * 0.86 * (-front.abs() * 12.).exp());
        // A second fold behind the status area makes the difference between
        // Clear and Regular visible over both the circular and wide controls.
        // Anchor it to the right in points so that both DPI trials see the
        // same transitions. All colors and curves here are synthetic.
        let u = 1. - (1. - x) * width as f32 / (360. * scale);
        let v = y * height as f32 / (554. * scale);
        let weight = smooth(1. + u * 1.35) * smooth((x - 0.33) * 4.);
        if weight > 0. {
            let purple = smooth((v + 0.02) * 1.69);
            let mut field = [
                12. + 80. * purple,
                5. + 55. * purple,
                136. + 59. * smooth((v + 0.01) * 2.46),
            ];
            let mut tone = |rgb: [f32; 3], a: f32| {
                for (ch, target) in field.iter_mut().zip(rgb) {
                    *ch += (target - *ch) * a;
                }
            };
            let valley = v - 0.628 + 0.18 * u + 0.076 * u * u;
            tone([1., 20., 133.], smooth(0.52 + valley * 8.6));
            tone(
                [8., 53., 176.],
                0.5 * (-((valley - 0.055) * 17.).powi(2)).exp(),
            );
            let ridge = v - 1.013 + 0.436 * u + 0.064 * u * u;
            tone([88., 111., 191.], smooth(0.5 + ridge * 15.));
            tone([125., 146., 196.], smooth(0.5 + (ridge - 0.118) * 12.));
            tone(
                [188., 198., 224.],
                0.7 * (-((ridge - 0.099) * 100.).powi(2)).exp(),
            );
            mix(field, weight);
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

pub fn composite(dst: &mut Pixmap, src: &Pixmap, x: i32, y: i32) {
    blend(dst, src, x, y, 1.);
}

/// Premultiplied source-over at whole pixels. This runs several times for each
/// frame of a morph, where a general rasterizer takes too long.
pub fn blend(dst: &mut Pixmap, src: &Pixmap, x: i32, y: i32, opacity: f32) {
    let part = |at: i32, src: u32, dst: u32| {
        let start = at.clamp(0, dst as i32);
        let end = (at + src as i32).clamp(start, dst as i32);
        (
            start as usize,
            (start - at) as usize,
            (end - start) as usize,
        )
    };
    let (left, from_x, w) = part(x, src.width(), dst.width());
    let (top, from_y, h) = part(y, src.height(), dst.height());
    if w == 0 || h == 0 {
        return;
    }
    let opacity = (opacity.clamp(0., 1.) * 255.).round() as u16;
    let scale = |v: u8, by: u16| {
        let v = v as u16 * by + 128;
        ((v + (v >> 8)) >> 8) as u8
    };
    let (stride, src_stride) = (dst.width() as usize, src.width() as usize);
    let lines = dst.data_mut().as_chunks_mut::<4>().0;
    let source = src.data().as_chunks::<4>().0;
    for row in 0..h {
        let line = &mut lines[(top + row) * stride + left..][..w];
        let from = &source[(from_y + row) * src_stride + from_x..][..w];
        for (d, s) in line.iter_mut().zip(from) {
            let s = s.map(|v| scale(v, opacity));
            let rest = 255 - s[3] as u16;
            *d = std::array::from_fn(|i| s[i].saturating_add(scale(d[i], rest)));
        }
    }
}

fn render(
    width: u32,
    height: u32,
    gpu: &mut crate::glass::Renderer,
    fonts: &Fonts,
    macbook: bool,
    menu: Menu,
) -> Result<Pixmap> {
    let scale = gpu.scale;
    let mut state = State {
        open: Some(menu),
        selected: (menu == Menu::Apple).then_some(2),
        macbook,
        ..Default::default()
    };
    state.controls.sample = true;
    state.controls.status = crate::controls::Status::sample();
    let layout = Layout::new(&state, width as f32 / scale);
    let p = layout.panel.unwrap();
    let mut image = backdrop(width, height, scale);
    let base = gpu.popup(
        p,
        Some(crate::glass::Scene {
            pixels: &image,
            x: 0,
            y: 0,
        }),
        None,
    )?;
    let x = (p.x * scale).round() as i32;
    let y = (p.y * scale).round() as i32;
    composite(&mut image, &base.image, x - gpu.margin(), y - gpu.margin());
    let bar = paint::bar(width, scale, &layout, &state, "Sat Dec 26  2:47 PM", fonts);
    composite(&mut image, &bar, 0, 0);
    let popup = paint::popup(menu, &state, fonts, scale);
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
        let mut gpu = crate::glass::Renderer::new(scale)?;
        let image = render(width, height, &mut gpu, &fonts, mac, Menu::Apple)?;
        for (menu, kind) in [
            (Menu::Control, "control"),
            (Menu::Network, "wifi"),
            (Menu::DisplayDetail, "display"),
        ] {
            let h = ((menu.height() + 70.) * scale).round() as u32;
            let w = (360. * scale).round() as u32;
            render(width, h, &mut gpu, &fonts, true, menu)?
                .clone_rect(tiny_skia::IntRect::from_xywh((width - w) as i32, 0, w, h).unwrap())
                .unwrap()
                .save_png(format!("captures/{name}-{kind}.png"))?;
        }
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
        let layout = Layout::new(&state, width as f32 / scale);
        let idle = paint::bar(width, scale, &layout, &state, "Sat Dec 26  2:47 PM", &fonts);
        if mac {
            image
                .clone_rect(tiny_skia::IntRect::from_xywh(10, 68, 458, 540).unwrap())
                .unwrap()
                .save_png("captures/windows-apple-2x.png")?;
            for (name, start, w) in [("finder", 0, 800), ("status", 2344, 276)] {
                let mut ink = idle
                    .clone_rect(tiny_skia::IntRect::from_xywh(start, 0, w, 66).unwrap())
                    .unwrap();
                for p in ink.data_mut().as_chunks_mut::<4>().0 {
                    *p = [p[3], p[3], p[3], 255];
                }
                ink.save_png(format!("captures/{name}-coverage.png"))?;
            }
        }
        let mut scene = backdrop(width, height, scale);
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
