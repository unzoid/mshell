use icon_looks::{Icon, Look, Shade};
use tiny_skia::{Pixmap, PremultipliedColorU8 as Pixel};

const LOOKS: [Look; 6] = [
    Look::Default,
    Look::Dark,
    Look::Clear(Shade::Dark),
    Look::Clear(Shade::Light),
    Look::Tinted(Shade::Dark, [74, 147, 245]),
    Look::Tinted(Shade::Light, [74, 147, 245]),
];

fn rgb(r: u8, g: u8, b: u8) -> Pixel {
    Pixel::from_rgba(r, g, b, 255).unwrap()
}

fn image(side: u32, f: impl Fn(i32, i32) -> Pixel) -> Pixmap {
    let mut p = Pixmap::new(side, side).unwrap();
    for (i, pixel) in p.pixels_mut().iter_mut().enumerate() {
        *pixel = f((i as u32 % side) as i32, (i as u32 / side) as i32);
    }
    p
}

fn disc() -> Pixmap {
    image(256, |x, y| {
        let (x, y) = (x - 128, y - 128);
        if x * x + y * y >= 115 * 115 {
            Pixel::TRANSPARENT
        } else if x.abs() < 70 && y.abs() < 42 && (x.abs() - 27).pow(2) + y * y > 13 * 13 {
            rgb(255, 255, 255)
        } else {
            rgb(65, 102, 233)
        }
    })
}

#[test]
fn empty_source_stays_empty() {
    let icon = Icon::new(&Pixmap::new(256, 256).unwrap());
    for look in LOOKS {
        let d = icon.draw(look, 47);
        assert!(d.art.data().iter().all(|v| *v == 0));
        assert!(!d.sees_through);
    }
}

#[test]
fn odd_and_even_sizes_are_premultiplied_and_reach_every_side() {
    let icon = Icon::new(&disc());
    for side in [24, 25, 37, 52, 103, 104, 127, 256, 319, 320] {
        for look in LOOKS {
            let d = icon.draw(look, side);
            assert_eq!(d.sees_through, !matches!(look, Look::Default | Look::Dark));
            assert_eq!((d.art.width(), d.art.height()), (side, side));
            for x in [0, side - 1] {
                for y in [0, side - 1] {
                    assert_eq!(d.art.pixel(x, y).unwrap().alpha(), 0);
                }
                assert!(d.art.pixel(x, side / 2).unwrap().alpha() > 100);
                assert!(d.art.pixel(side / 2, x).unwrap().alpha() > 100);
            }
            let mut pixels = d.art.data().as_chunks::<4>().0.iter();
            let covers = pixels.all(|&[r, g, b, a]| r.max(g).max(b) <= a);
            // Dark Clear adds light to what is behind it.
            assert_eq!(covers, look != Look::Clear(Shade::Dark));
        }
    }
}

#[test]
fn opaque_square_gets_the_finder_outline() {
    let source = image(64, |_, _| rgb(56, 131, 208));
    let p = Icon::new(&source).draw(Look::Default, 104).art;
    assert_eq!(p.pixel(52, 52), Some(rgb(56, 131, 208)));
    assert!(p.pixel(7, 7).unwrap().alpha() < 32);
    assert!(p.pixel(8, 8).unwrap().alpha() > 210);
    assert!(p.pixel(22, 0).unwrap().alpha() < 120);
    assert!(p.pixel(30, 0).unwrap().alpha() > 135);
    assert!(p.pixel(52, 0).unwrap().red() > p.pixel(52, 5).unwrap().red());
    for x in 0..104 {
        for y in 0..104 {
            let a = p.pixel(x, y).unwrap().alpha();
            assert_eq!(a, p.pixel(103 - x, y).unwrap().alpha());
            assert_eq!(a, p.pixel(y, x).unwrap().alpha());
        }
    }
}

#[test]
fn a_margin_and_baked_rim_do_not_leave_a_second_outline() {
    let backing = rgb(15, 35, 81);
    let source = image(256, |x, y| {
        let dx = ((x - 128).abs() - 52).max(0);
        let dy = ((y - 128).abs() - 52).max(0);
        let d = dx * dx + dy * dy;
        if d > 60 * 60 {
            Pixel::TRANSPARENT
        } else if d > 57 * 57 {
            rgb(255, 255, 255)
        } else {
            backing
        }
    });
    let p = Icon::new(&source).draw(Look::Default, 123).art;
    for y in 0..123 {
        for x in 0..123 {
            let c = p.pixel(x, y).unwrap();
            if c.alpha() == 255 {
                assert!(
                    c.blue() >= backing.blue() && c.red() < 125,
                    "old rim at {x},{y}: {c:?}"
                );
            }
        }
    }
}

#[test]
fn disc_fills_the_corner_and_the_eyes_show_glass() {
    let icon = Icon::new(&disc());
    let p = icon.draw(Look::Default, 104).art;
    assert_eq!(p.pixel(13, 13), Some(rgb(65, 102, 233)));
    for look in [LOOKS[2], LOOKS[4]] {
        let p = icon.draw(look, 104).art;
        let eye = p.pixel(37, 52).unwrap();
        let sign = p.pixel(52, 52).unwrap();
        assert!((120..=165).contains(&eye.alpha()));
        assert!(sign.blue() > eye.blue() + 140);
        // A clear sign takes on the colour of what is behind it, and a tinted one covers it.
        assert_eq!(sign.alpha() > eye.alpha(), look != LOOKS[2]);
    }
}

#[test]
fn translucent_windows_frame_is_not_part_of_the_icon() {
    let p = image(256, |x, y| {
        if (110..146).contains(&x) && (114..142).contains(&y) {
            rgb(245, 91, 16)
        } else if !(3..253).contains(&x) || !(3..253).contains(&y) {
            Pixel::from_rgba(70, 70, 70, 77).unwrap()
        } else {
            Pixel::TRANSPARENT
        }
    });
    let art = Icon::new(&p).draw(Look::Default, 100).art;
    assert_eq!(art.pixel(22, 50), Some(rgb(245, 91, 16)));
    assert!(art.pixel(8, 50).unwrap().blue() > 220);
}

#[test]
fn dark_reverses_black_ink() {
    let p = image(128, |x, y| {
        if (x - 64).abs() < 28 && (y - 64).abs() < 24 {
            rgb(5, 5, 5)
        } else {
            rgb(32, 215, 100)
        }
    });
    let art = Icon::new(&p).draw(Look::Dark, 100).art;
    assert!(art.pixel(50, 50).unwrap().red() > 210);
    assert!(art.pixel(20, 50).unwrap().green() < 50);
}

#[test]
fn very_round_plate_carries_colour_through_its_old_corner() {
    let source = image(256, |x, y| {
        let dx = ((x - 128).abs() - 18).max(0);
        let dy = ((y - 128).abs() - 18).max(0);
        if dx * dx + dy * dy > 110 * 110 {
            Pixel::TRANSPARENT
        } else {
            rgb(16, 54, 164)
        }
    });
    let p = Icon::new(&source).draw(Look::Default, 104).art;
    assert!(p.pixel(10, 10).unwrap().red() < 50);
    assert_eq!(p.pixel(14, 14), Some(rgb(16, 54, 164)));
}

#[test]
fn even_a_black_tint_retains_the_sign() {
    let p = Icon::new(&disc())
        .draw(Look::Tinted(Shade::Dark, [0; 3]), 101)
        .art;
    assert!(p.pixel(50, 50).unwrap().red() > p.pixel(50, 20).unwrap().red() + 65);
}

#[test]
#[ignore = "run in release, optionally with ICON_SAMPLES pointing at a directory of input PNGs"]
fn speed() {
    use std::{
        hint::black_box,
        time::{Duration, Instant},
    };
    let mut sources = Vec::new();
    if let Some(dir) = std::env::var_os("ICON_SAMPLES") {
        for f in std::fs::read_dir(dir).unwrap() {
            let path = f.unwrap().path();
            if path.extension().is_some_and(|s| s == "png") {
                sources.push(Pixmap::load_png(path).unwrap());
            }
        }
    }
    if sources.is_empty() {
        sources.resize(100, disc())
    }
    let mut timings = [
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    ];
    for p in &sources {
        let start = Instant::now();
        let icon = black_box(Icon::new(black_box(p)));
        timings[0].push(start.elapsed());
        for (i, look) in LOOKS.iter().enumerate() {
            let start = Instant::now();
            black_box(icon.draw(*look, 128));
            timings[1 + i].push(start.elapsed());
        }
    }
    for (i, times) in timings.iter_mut().enumerate() {
        times.sort();
        let n = times.len();
        let mean = times.iter().sum::<Duration>() / n as u32;
        let label = if i == 0 {
            "new".to_owned()
        } else {
            format!("{:?}", LOOKS[i - 1])
        };
        println!(
            "{label}, n={n}, mean {mean:?}, median {:?}, p95 {:?}, max {:?}",
            times[n / 2],
            times[n * 95 / 100],
            times[n - 1]
        );
        assert!(mean < Duration::from_millis(if i == 0 { 30 } else { 4 }));
    }
}
