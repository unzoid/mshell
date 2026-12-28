//! Pictures of the widgets, without a window on the screen.
use super::*;
use crate::{dock::view::image, overlay::StaticBackdrop};
use gpui::{AppContext as _, TestAppContext, px, size};
use std::path::PathBuf;
use tiny_skia::Pixmap;

/// `GLASS_FILM` is the folder the pictures go to, `GLASS_BACK` a picture to put it over, as large
/// as they are with `GLASS_SCALE`.
#[core::prelude::rust_2024::test]
#[ignore = "requires a headless D3D11 renderer"]
fn film_widgets() {
    let own = |name: &str| std::env::var(name).ok();
    let Some(folder) = own("GLASS_FILM").map(PathBuf::from) else {
        return;
    };
    let scale: f64 = own("GLASS_SCALE").map_or(2., |own| own.parse().unwrap());
    let (wide, high) = (SIZE.0 + 2. * AROUND, SIZE.1 + 2. * AROUND);
    let pixels = |own: f64| (own * scale).round() as u32;
    let back = Pixmap::load_png(own("GLASS_BACK").unwrap()).unwrap();
    let (w, h) = (pixels(wide), pixels(high));
    let mut app = TestAppContext::builder()
        .with_text_system(gpui_platform::current_text_system())
        .with_renderer_factory(gpui_platform::current_headless_renderer)
        .build();
    let below = Rc::new(StageBelow::new());
    below.set_source(Some(Arc::new(StaticBackdrop::new(w, h, &back))));
    let scenery = Layer::new();
    let full = (
        f64::from(back.width()) / scale,
        f64::from(back.height()) / scale,
    );
    scenery.set_frame(rect(0., 0., full.0, full.1));
    scenery.set_contents(Contents::Image {
        data: image(&back),
        tint: None,
    });
    let handle = app
        .open_headless_window(size(px(wide as f32), px(high as f32)), |_, app| {
            uiui::init(app).unwrap();
            crate::spotlight::ui::register_fonts(app).unwrap();
            app.new(|_| {
                let mut own = WidgetsView::new(Some(below), scale);
                own.scenery = Some(scenery);
                own
            })
        })
        .unwrap();
    let window = app.platform().window(handle.into()).unwrap();
    window.simulate_scale_factor_change(scale as f32);
    app.run_until_parked();
    let mut weather = Forecast::sample();
    weather.place.name = "Amsterdam".into();
    (weather.temperature, weather.high, weather.low) = (9., 11., 8.);
    weather.sky = Sky::Cloudy;
    for (i, own) in weather.hours.iter_mut().enumerate() {
        let warm = if i < 4 { 9. } else { 8. };
        (own.sky, own.temperature, own.label_hour) = (Sky::Cloudy, warm, 18 + i as u8);
    }
    let mut mixed = weather.clone();
    let skies = [
        Sky::Clear,
        Sky::PartlyCloudy,
        Sky::Rain,
        Sky::Snow,
        Sky::Thunder,
        Sky::Fog,
    ];
    for (i, own) in mixed.hours.iter_mut().enumerate() {
        (own.sky, own.temperature, own.is_day) = (skies[i], i as f32 * 5. - 12., i != 1);
    }
    let base = Shown {
        time: LocalTime {
            year: 2026,
            month: 12,
            day: 28,
            hour: 17,
            minute: 40,
            second: 0,
        },
        first: FirstDay(6),
        hour24: false,
        fahrenheit: false,
        weather: Some(Arc::new(weather)),
        status: Status::Ready,
        icons: Icons::Default,
        tint: [10, 132, 255],
        level: 0.5,
    };
    let all = [
        ("default", Icons::Default, base.clone()),
        ("clear", Icons::Clear, base.clone()),
        ("tinted", Icons::Tinted, base.clone()),
        (
            "none",
            Icons::Clear,
            Shown {
                weather: None,
                status: Status::Off,
                first: FirstDay(0),
                time: LocalTime {
                    month: 8,
                    day: 31,
                    ..base.time
                },
                ..base.clone()
            },
        ),
        (
            "mixed",
            Icons::Dark,
            Shown {
                weather: Some(Arc::new(mixed)),
                hour24: true,
                ..base.clone()
            },
        ),
    ];
    for (name, icons, shown) in all {
        for level in [0., 0.5, 1.] {
            clarity::set_level(level);
            let shown = Shown {
                icons,
                level,
                ..shown.clone()
            };
            handle
                .update(&mut app, |own, _, cx| {
                    own.show(shown, scale);
                    cx.notify();
                })
                .unwrap();
            app.run_until_parked();
            let shot = crate::glass::shoot(&mut app, handle.into(), w, h).unwrap();
            let name = format!("widgets-{name}-{level}-{scale}.png");
            shot.save_png(folder.join(name)).unwrap();
        }
    }
}
