//! Films the Dock without a window: the clock is moved by hand, and every frame is read back.
//! Pictures of a desktop and of icons come from a folder that isn't part of this repository.
use super::{
    geometry::Metrics,
    view::{Art, DockView, Face, Key, Kind, image},
};
use gpui::{
    AppContext as _, Entity, TestAppContext, TestBackgroundExecutorExt as _, VisualTestContext, px,
    size,
};
use icon_looks::{Icon, Look};
use std::{
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};
use tiny_skia::Pixmap;
use uiui_render::{
    geometry::rect,
    layer::{Contents, Layer},
};

pub const REST: Metrics = Metrics {
    tile: 64.,
    large: 64.,
};

/// `GLASS_DOCK_FILM` is a folder with `icons` in it, and gets the pictures.
fn folder() -> PathBuf {
    PathBuf::from(std::env::var_os("GLASS_DOCK_FILM").expect("GLASS_DOCK_FILM is not set"))
}

pub struct Film {
    app: TestAppContext,
    pub cx: VisualTestContext,
    pub dock: Entity<DockView>,
    handle: gpui::AnyWindowHandle,
    size: (u32, u32),
    pub scale: f32,
    metrics: Metrics,
}

impl Film {
    /// Over a picture with two pixels for each point, as large as the window will be.
    pub fn new(ground: &Pixmap, metrics: Metrics) -> Self {
        let scale = std::env::var("GLASS_SCALE").map_or(2., |own| own.parse().unwrap());
        let view = (ground.width() as f32 / 2., ground.height() as f32 / 2.);
        let mut app = TestAppContext::builder()
            .with_text_system(gpui_platform::current_text_system())
            .with_renderer_factory(gpui_platform::current_headless_renderer)
            .build();
        let scenery = Layer::new();
        scenery.set_frame(rect(0., 0., view.0.into(), view.1.into()));
        scenery.set_contents(Contents::Image {
            data: image(ground),
            tint: None,
        });
        let handle = app
            .open_headless_window(size(px(view.0), px(view.1)), |_, app| {
                uiui::init(app).unwrap();
                crate::spotlight::ui::register_fonts(app).unwrap();
                app.new(|_| {
                    let mut dock = DockView::new(None, metrics, scale.into());
                    dock.scenery = Some(scenery);
                    dock
                })
            })
            .unwrap();
        let cx = VisualTestContext::from_window(handle.into(), &app);
        cx.simulate_scale_factor_change(scale);
        cx.run_until_parked_with_frame();
        let dock = handle.update(&mut app, |_, _, cx| cx.entity()).unwrap();
        Self {
            app,
            cx,
            dock,
            handle: handle.into(),
            size: ((view.0 * scale) as u32, (view.1 * scale) as u32),
            scale,
            metrics,
        }
    }

    pub fn set(&mut self, act: impl FnOnce(&mut DockView, Instant)) {
        self.dock.clone().update(&mut self.cx, |dock, cx| {
            act(dock, cx.background_executor().now());
            cx.notify();
        });
        self.cx.run_until_parked_with_frame();
    }

    pub fn pass(&mut self, millis: u64) {
        let mut left = millis;
        while left > 0 {
            let step = left.min(8);
            let time = Duration::from_millis(step);
            self.cx.executor().advance_clock(time);
            self.cx.run_until_parked_with_frame();
            left -= step;
        }
    }

    pub fn keep(&mut self, name: &str) {
        let (w, h) = self.size;
        let shot = crate::glass::shoot(&mut self.app, self.handle, w, h).unwrap();
        shot.save_png(folder().join(format!("{name}.png"))).unwrap();
    }

    pub fn art(&self, name: &str, look: Look) -> Rc<Art> {
        let source = Pixmap::load_png(folder().join(format!("icons/{name}.png"))).unwrap();
        let icon = Icon::new(&source);
        let side = |own: f64| (own * f64::from(self.scale)).round() as u32;
        let small = side(self.metrics.art()).max(1);
        let small = icon.draw(look, small).art;
        let large = icon.draw(look, side(self.metrics.large_art())).art;
        Art::new(&small, Some(&large))
    }

    pub fn app(&self, name: &str, title: &str, runs: bool, look: Look) -> Face {
        Face {
            key: Key::App(name.into()),
            name: title.to_owned().into(),
            art: Some(self.art(name, look)),
            kind: Kind::App { squared: true },
            runs,
        }
    }

    /// What the Dock in the screenshots of the Mac has in it, as far as Windows has that.
    pub fn sample(&self, look: Look) -> Vec<Face> {
        let line = Face {
            key: Key::Line,
            name: Default::default(),
            art: None,
            kind: Kind::Line,
            runs: false,
        };
        let badge = self.art("T3_Code_Nightly", look);
        vec![
            self.app("File_Explorer", "Finder", true, look),
            self.app("Helium", "Helium", true, look),
            self.app("Terminal", "Terminal", false, look),
            self.app("Discord_Phoenix", "Discord", false, look),
            self.app("T3_Code_Nightly", "T3 Code (Nightly)", true, look),
            self.app("Polarity", "Polarity", false, look),
            self.app("Spotify", "Spotify", true, look),
            self.app("Settings", "Settings", true, look),
            line,
            Face {
                key: Key::Window(1),
                name: "Window".into(),
                art: None,
                kind: Kind::Window {
                    size: (1470., 956.),
                    badge,
                },
                runs: false,
            },
            Face {
                key: Key::Trash,
                name: "Trash".into(),
                art: Some(self.art("Notepad", look)),
                kind: Kind::App { squared: false },
                runs: false,
            },
        ]
    }
}

#[test]
#[ignore = "requires a headless D3D11 renderer and GLASS_DOCK_FILM"]
fn film_dock_on_grounds() {
    for ground in ["beach", "blue", "forest", "chart"] {
        let path = folder().join(format!("grounds/{ground}.png"));
        let Ok(picture) = Pixmap::load_png(path) else {
            continue;
        };
        let mut film = Film::new(&picture, REST);
        let sample = film.sample(Look::Default);
        film.set(|dock, now| dock.show(sample, now));
        film.pass(50);
        film.keep(&format!("{ground}-rest"));
        film.set(|dock, now| {
            let place = dock.place(&Key::App("T3_Code_Nightly".into())).unwrap();
            dock.point(Some(place.0), now);
        });
        film.pass(600);
        film.keep(&format!("{ground}-label"));
    }
}
