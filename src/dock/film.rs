//! Films the Dock without a window: the clock is moved by hand, and every frame is read back.
//! Pictures of a desktop and of icons come from a folder that isn't part of this repository.
use super::{
    apps::{App, AppKey, Launch},
    geometry::Metrics,
    icons::{self, Style, Subject},
    menu::MenuView,
    menus,
    model::Item,
    settings::{Settings, TINTS},
    view::{self, Art, DockView, Face, Key, Kind, image},
};
use gpui::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    TestAppContext, TestBackgroundExecutorExt as _, VisualTestContext, Window, div, point, px,
    size,
};
use icon_looks::{Icon, Look, Shade};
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

struct Both {
    dock: Entity<DockView>,
    menu: Entity<MenuView>,
}

impl Render for Both {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let over = div().absolute().inset_0().child(self.menu.clone());
        div().size_full().child(self.dock.clone()).child(over)
    }
}

pub struct Film {
    app: TestAppContext,
    pub cx: VisualTestContext,
    pub dock: Entity<DockView>,
    menu: Entity<MenuView>,
    handle: gpui::AnyWindowHandle,
    size: (u32, u32),
    pub scale: f32,
    metrics: Metrics,
}

impl Film {
    /// Over a picture with two pixels for each point, as large as the window will be.
    pub fn new(ground: &Pixmap, metrics: Metrics) -> Self {
        let scale = std::env::var("GLASS_SCALE").map_or(2., |own| own.parse().unwrap());
        if let Ok(own) = std::env::var("GLASS_LEVEL") {
            crate::clarity::set_level(own.parse().unwrap());
        }
        let view = (ground.width() as f32 / 2., ground.height() as f32 / 2.);
        let pixels = |own: f32| (own * scale).round() as u32;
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
                let dock = app.new(|_| {
                    let mut dock = DockView::new(None, metrics, scale.into());
                    dock.scenery = Some(scenery);
                    dock
                });
                let menu = app.new(|_| MenuView::new(None, |_| ()));
                app.new(|_| Both { dock, menu })
            })
            .unwrap();
        let cx = VisualTestContext::from_window(handle.into(), &app);
        cx.simulate_scale_factor_change(scale);
        cx.run_until_parked_with_frame();
        let (dock, menu) = handle
            .update(&mut app, |own, _, _| (own.dock.clone(), own.menu.clone()))
            .unwrap();
        Self {
            app,
            cx,
            dock,
            menu,
            handle: handle.into(),
            size: (pixels(view.0), pixels(view.1)),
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

    /// Opens the menu of an app that doesn't run, as [`super::Dock`] does.
    fn unfold(&mut self, key: &str) {
        let key = Key::App(key.into());
        let item = Item {
            app: App {
                key: AppKey("app".into()),
                name: "App".into(),
                launch: Launch::Id("app".into()),
                program: None,
            },
            pinned: true,
            running: None,
        };
        let menu = menus::of_app(&item, false, false);
        let mut middle = 0.;
        self.set(|dock, now| {
            middle = dock.place(&key).unwrap().0;
            dock.set_quiet(true);
            dock.press(Some(key));
            dock.point(Some(middle), now);
        });
        let up = view::BELOW + self.metrics.high() + view::TIP;
        self.menu
            .clone()
            .update_in(&mut self.cx, |own, window, cx| {
                let room = window.viewport_size();
                let tip = point(
                    room.width / 2. + px(middle as f32),
                    room.height - px(up as f32),
                );
                own.present(&menu, tip, window);
                cx.notify();
            });
        self.cx.run_until_parked_with_frame();
    }

    fn menus(&mut self, act: impl FnOnce(&mut MenuView, &mut Window, &mut Context<MenuView>)) {
        let own = self.menu.clone();
        own.update_in(&mut self.cx, |own, window, cx| {
            act(own, window, cx);
            cx.notify();
        });
        self.pass(400);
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
        let side = |own: f64| (own * f64::from(self.scale)).round() as u32;
        let bundled = match name {
            "Finder" => Some(Subject::Finder),
            "Trash" => Some(Subject::Trash { full: true }),
            _ => None,
        };
        if let Some(subject) = bundled {
            let style = Style {
                look,
                small: side(self.metrics.art()),
                large: Some(side(self.metrics.large_art())),
            };
            let (small, large) = icons::draw(&subject, style);
            return Art::new(&small, large.as_ref());
        }
        let source = Pixmap::load_png(folder().join(format!("icons/{name}.png"))).unwrap();
        let icon = Icon::new(&source);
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
            self.app("Finder", "Finder", true, look),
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
                    badge: Some(badge),
                    flies: false,
                },
                runs: false,
            },
            Face {
                key: Key::Trash,
                name: "Trash".into(),
                art: Some(self.art("Trash", look)),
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

#[test]
#[ignore = "requires a headless D3D11 renderer and GLASS_DOCK_FILM"]
fn film_dock_menu() {
    let picture = Pixmap::load_png(folder().join("grounds/forest.png")).unwrap();
    let mut film = Film::new(&picture, REST);
    let sample = film.sample(Look::Default);
    film.set(|dock, now| dock.show(sample, now));
    film.unfold("Terminal");
    film.pass(400);
    film.keep("forest-menu");
}

#[test]
#[ignore = "requires a headless D3D11 renderer and GLASS_DOCK_FILM"]
fn film_dock_looks() {
    let looks = [
        ("tinted", Look::Tinted(Shade::Dark, TINTS[0].1)),
        ("clear", Look::Clear(Shade::Dark)),
        ("dark", Look::Dark),
    ];
    for (name, look) in looks {
        let path = folder().join(format!("grounds/{name}.png"));
        let Ok(picture) = Pixmap::load_png(path) else {
            continue;
        };
        let mut film = Film::new(&picture, REST);
        let sample = film.sample(look);
        film.set(|dock, now| dock.show(sample, now));
        film.pass(50);
        film.keep(name);
        film.set(|dock, _| dock.press(Some(Key::App("Discord_Phoenix".into()))));
        film.pass(50);
        film.keep(&format!("{name}-pressed"));
    }
}

#[test]
#[ignore = "requires a headless D3D11 renderer and GLASS_DOCK_FILM"]
fn film_dock_magnifies() {
    let picture = Pixmap::load_png(folder().join("grounds/blue.png")).unwrap();
    let mut film = Film::new(
        &picture,
        Metrics {
            tile: 56.,
            large: 112.,
        },
    );
    let sample = film.sample(Look::Default);
    film.set(|dock, now| dock.show(sample, now));
    film.set(|dock, now| {
        let place = dock.place(&Key::App("Discord_Phoenix".into())).unwrap();
        dock.point(Some(place.0 + 12.), now);
    });
    film.pass(800);
    film.keep("magnified");
}

#[test]
#[ignore = "requires a headless D3D11 renderer and GLASS_DOCK_FILM"]
fn film_dock_slider() {
    let picture = Pixmap::load_png(folder().join("grounds/forest.png")).unwrap();
    // It has to be as high as the menu.
    let mut high = Pixmap::new(picture.width(), 800).unwrap();
    let below = 800 - picture.height() as i32;
    for y in [below - picture.height() as i32, below] {
        let how = tiny_skia::PixmapPaint::default();
        high.draw_pixmap(0, y, picture.as_ref(), &how, Default::default(), None);
    }
    let picture = high;
    let mut settings = Settings::default();
    settings.magnify(0.6);
    let mut film = Film::new(&picture, settings.metrics());
    let sample = film.sample(Look::Default);
    film.set(|dock, now| dock.show(sample, now));
    let mut middle = 0.;
    film.set(|dock, now| {
        middle = dock.place(&Key::Line).unwrap().0;
        dock.set_quiet(true);
        dock.fix(Some(Key::Line), now);
        dock.press(Some(Key::Line));
        dock.show_at(middle - 27. - 2.5 * settings.metrics().cell(), now);
    });
    let up = view::BELOW + film.metrics.high() + view::TIP;
    let tip_x = middle as f32;
    film.menus(|own, window, _| {
        let room = window.viewport_size();
        let tip = point(room.width / 2. + px(tip_x), room.height - px(up as f32));
        own.present(&menus::of_dock(&settings), tip, window);
    });
    film.menus(|own, window, cx| {
        own.point(own.finds("Magnification Size").unwrap(), window, cx);
    });
    film.keep("slider");
}
