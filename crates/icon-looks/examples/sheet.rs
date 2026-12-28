//! cargo run -p icon-looks --release --example sheet -- 104 ../ref sheet.png Helium Steam
//! With no names, use every PNG in ref/app-icons. Rows are Default, Dark, Clear Dark,
//! Tinted Dark, Clear Light and Tinted Light. The second grid shows the same pixels at 4x.
use icon_looks::{Icon, Look, Shade};
use std::{
    env,
    error::Error,
    fs,
    path::{Path, PathBuf},
};
use tiny_skia::{Color, Pixmap};

const BLUE: [u8; 3] = [74, 147, 245];
const LOOKS: [Look; 6] = [
    Look::Default,
    Look::Dark,
    Look::Clear(Shade::Dark),
    Look::Tinted(Shade::Dark, BLUE),
    Look::Clear(Shade::Light),
    Look::Tinted(Shade::Light, BLUE),
];

struct Glass {
    beach: Pixmap,
    forest: Pixmap,
}

impl Glass {
    fn new(dir: &Path) -> Result<Self, Box<dyn Error>> {
        Ok(Self {
            beach: Pixmap::load_png(dir.join("dock-default-on-beach@2x.png"))?,
            forest: Pixmap::load_png(dir.join("dock-clear-dark@2x.png"))?,
        })
    }

    // Blur two unobstructed strips above and below the icons. Reuse them
    // under each row so the old signs can't show through the new ones.
    fn strip(&self, forest: bool, width: u32) -> Vec<[[f32; 3]; 2]> {
        let (image, left, top) = if forest {
            (&self.forest, 124, 151)
        } else {
            (&self.beach, 280, 277)
        };
        (0..width)
            .map(|x| {
                let u = left + 900 * x / width;
                [top, top + 135].map(|v| {
                    let mut sum = [0.; 3];
                    for j in v - 5..=v + 5 {
                        for i in u - 12..=u + 12 {
                            let p = image.pixel(i, j).unwrap();
                            for (s, c) in sum.iter_mut().zip([p.red(), p.green(), p.blue()]) {
                                *s += c as f32 / 275.;
                            }
                        }
                    }
                    sum
                })
            })
            .collect()
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args().skip(1);
    let side: u32 = args.next().ok_or("missing icon size")?.parse()?;
    let dir = PathBuf::from(args.next().ok_or("missing reference directory")?);
    let output = args.next().ok_or("missing output PNG")?;
    let icons = dir.join("app-icons");
    let mut inputs: Vec<_> = args
        .map(|s| icons.join(format!("{}.png", s.trim_end_matches(".png"))))
        .collect();
    if inputs.is_empty() {
        for entry in fs::read_dir(icons)? {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "png") {
                inputs.push(path)
            }
        }
        inputs.sort_by_key(|p| p.to_string_lossy().to_lowercase());
    }
    let glass = Glass::new(&dir)?;
    let count = inputs.len() as u32;
    let cols = count.clamp(1, if count > 50 { 15 } else { 5 });
    let pad = (side * 3 / 20).max(2);
    let cell = side + 2 * pad;
    let width = cols * cell;
    let height = count.div_ceil(cols) * cell * LOOKS.len() as u32;
    let beach = glass.strip(false, width);
    let forest = glass.strip(true, width);
    let mut grid = Pixmap::new(width, height).ok_or("invalid sheet dimensions")?;
    grid.fill(Color::from_rgba8(35, 35, 35, 255));
    for (i, path) in inputs.iter().enumerate() {
        let icon = Icon::new(&Pixmap::load_png(path)?);
        let x0 = (i as u32 % cols) * cell;
        for (row, look) in LOOKS.into_iter().enumerate() {
            let y0 = (i as u32 / cols * LOOKS.len() as u32 + row as u32) * cell;
            let drawn = icon.draw(look, side);
            let strip = if matches!(row, 1..=3) {
                &forest
            } else {
                &beach
            };
            for y in 0..cell {
                for x in 0..cell {
                    let [top, bottom] = strip[(x0 + x) as usize];
                    let t = y as f32 / cell as f32;
                    let p = if (pad..pad + side).contains(&x) && (pad..pad + side).contains(&y) {
                        drawn.art.pixel(x - pad, y - pad).unwrap()
                    } else {
                        tiny_skia::PremultipliedColorU8::TRANSPARENT
                    };
                    let a = p.alpha() as f32 / 255.;
                    let offset = 4 * ((y0 + y) * width + x0 + x) as usize;
                    for (k, c) in [p.red(), p.green(), p.blue()].into_iter().enumerate() {
                        let mut b = top[k] + t * (bottom[k] - top[k]);
                        if drawn.sees_through && a > 0. {
                            b = 0.72 * b + 0.14 * (top[k] + bottom[k]);
                        }
                        grid.data_mut()[offset + k] = (c as f32 + b * (1. - a) + 0.5) as u8;
                    }
                }
            }
        }
    }
    // Three pairs of looks side by side at 1x. Below that, the same six
    // rows in reading order, enlarged by nearest neighbour.
    let small_height = height / 3;
    let mut out = Pixmap::new(width * 4, height * 4 + small_height).ok_or("sheet too large")?;
    out.fill(Color::from_rgba8(35, 35, 35, 255));
    for (y, row) in grid.pixels().chunks_exact(width as usize).enumerate() {
        let stride = width as usize * 4;
        let band = y / (cell as usize * 2);
        let x0 = width as usize / 2 + (band % 3) * width as usize;
        let y0 = (band / 3) * cell as usize * 2 + y % (cell as usize * 2);
        let pos = y0 * stride + x0;
        out.pixels_mut()[pos..pos + width as usize].copy_from_slice(row);
        for j in 0..4 {
            let start = (small_height as usize + 4 * y + j) * stride;
            for (dst, p) in out.pixels_mut()[start..start + stride]
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(row)
            {
                dst.fill(*p);
            }
        }
    }
    out.save_png(output)?;
    Ok(())
}
