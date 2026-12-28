//! Optional local title ink measured from the user's transparent Finder layer.
//! Each label is isolated, has its own bounds and can be laid out independently.
//! No wallpaper, menu state, or Apple font file is involved.
use crate::menu::{Menu, Tab};
use tiny_skia::Pixmap;

pub struct Ink {
    labels: Vec<Label>,
}

struct Label {
    menu: Menu,
    origin: f32,
    width: usize,
    coverage: Vec<u8>,
}

impl Ink {
    pub fn load() -> Option<Self> {
        let read = |file: &str| {
            std::env::current_exe()
                .ok()
                .and_then(|exe| {
                    exe.parent()?
                        .ancestors()
                        .take(5)
                        .find_map(|dir| Pixmap::load_png(dir.join(file)).ok())
                })
                .or_else(|| Pixmap::load_png(file).ok())
        };
        let atlas = read("references/local/bar-alpha-topleft@2x.png")?;
        if atlas.width() != 800 || atlas.height() != 66 {
            return None;
        }
        let mut labels = Vec::new();
        // Source columns are inclusive, from the native bar. Offsets are measured
        // in points from the corresponding hit target's leading edge.
        use Menu::*;
        let mut slice = |atlas: &Pixmap, menu, start: usize, end: usize, origin: f32| {
            let coverage = atlas
                .pixels()
                .chunks_exact(atlas.width() as usize)
                .flat_map(|line| line[start..=end].iter().map(|p| p.red()))
                .collect();
            labels.push(Label {
                menu,
                origin,
                width: end - start + 1,
                coverage,
            });
        };
        for (menu, start, end, origin) in [
            (Apple, 41, 66, 10.5),
            (Finder, 108, 188, 11.),
            (File, 231, 270, 11.5),
            (Edit, 313, 356, 11.5),
            (View, 398, 455, 10.),
            (Go, 497, 529, 10.5),
            (Window, 571, 667, 10.5),
            (Help, 709, 762, 11.5),
        ] {
            slice(&atlas, menu, start, end, origin);
        }
        if let Some(status) = read("references/local/status-alpha-span@2x.png")
            && (status.width(), status.height()) == (276, 66)
        {
            for (menu, start, end, origin) in [
                (Network, 0, 43, 0.),
                (Power, 76, 127, 0.),
                (Search, 142, 209, 0.),
                (Control, 224, 275, 0.),
            ] {
                slice(&status, menu, start, end, origin);
            }
        }
        Some(Self { labels })
    }
    pub fn has(&self, menu: Menu) -> bool {
        self.labels.iter().any(|label| label.menu == menu)
    }

    pub fn draw(&self, dst: &mut Pixmap, tab: Tab, scale: f32) {
        let Some(label) = self.labels.iter().find(|l| l.menu == tab.menu) else {
            return;
        };
        let step = scale / 2.;
        let left = (tab.x + label.origin) * scale;
        let top = (dst.height() as f32 - 66. * step) * 0.5;
        let stride = dst.width() as usize;
        let end = ((left + label.width as f32 * step).ceil() as usize).min(stride);
        let x0 = left.floor() as usize;
        if x0 >= end {
            return;
        }
        let pixels = dst.data_mut().as_chunks_mut::<4>().0;
        // Exact area resampling, including partially covered pixels at fractional DPI.
        for (y, row) in pixels.chunks_exact_mut(stride).enumerate() {
            let v = (y as f32 - top) / step;
            for (i, pixel) in row[x0..end].iter_mut().enumerate() {
                let u = ((i + x0) as f32 - left) / step;
                let mut a = 0.;
                for sy in v.floor() as usize..((v + step.recip()).ceil() as usize).min(66) {
                    let dy = ((v + step.recip()).min(sy as f32 + 1.) - v.max(sy as f32)) * step;
                    for sx in
                        u.floor() as usize..((u + step.recip()).ceil() as usize).min(label.width)
                    {
                        let dx = ((u + step.recip()).min(sx as f32 + 1.) - u.max(sx as f32)) * step;
                        a += label.coverage[sy * label.width + sx] as f32 * dx * dy;
                    }
                }
                let a = a.round().clamp(0., 255.) as u16;
                if a > 0 {
                    *pixel = pixel.map(|value| (a + ((255 - a) * value as u16 + 127) / 255) as u8);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_local_bar_assets_from_ancestor_exe_dir() {
        let local = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("references/local/bar-alpha-topleft@2x.png");
        if !local.exists() {
            return;
        }
        // Test binaries live in target/<profile>/deps/, 3 levels below the crate
        // root, so ancestor search must locate the assets without relying on CWD.
        let ink = Ink::load().expect("expected local macOS bar assets via exe ancestors");
        for menu in [
            Menu::Apple,
            Menu::Finder,
            Menu::Network,
            Menu::Power,
            Menu::Search,
            Menu::Control,
        ] {
            assert!(ink.has(menu), "missing bar ink for {menu:?}");
        }
    }
}
