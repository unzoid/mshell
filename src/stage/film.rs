//! Pictures of Control Center and the menus, without a window on the screen.
use super::*;
use crate::{
    menu::State,
    overlay::StaticBackdrop,
    paint::{self, Fonts},
};
use gpui::{Entity, ParentElement as _, TestAppContext, div};
use std::path::PathBuf;

struct Desktop {
    ground: Layer,
    view: Entity<GlassView>,
}

impl Render for Desktop {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let ground = self.ground.clone();
        let paints = canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                let whole = Bounds::new(Default::default(), window.viewport_size());
                uiui_render::paint(&ground, Default::default(), whole, window);
            },
        );
        div()
            .size_full()
            .child(paints.absolute().inset_0())
            .child(div().absolute().inset_0().child(self.view.clone()))
    }
}

/// `menu` over a picture, with the glass this clear. `at` is where its corner is, in points.
fn film(
    picture: &Pixmap,
    menu: Menu,
    at: (f32, f32),
    scale: f32,
    level: f64,
    inked: bool,
) -> Pixmap {
    crate::clarity::set_level(level);
    let (w, h) = (picture.width(), picture.height());
    let view = (w as f32 / scale, h as f32 / scale);
    let ground = Layer::new();
    ground.set_frame(rect(0., 0., view.0.into(), view.1.into()));
    ground.set_contents(Contents::Image {
        data: pixmap_to_image(picture),
        tint: None,
    });
    let mut app = TestAppContext::builder()
        .with_text_system(gpui_platform::current_text_system())
        .with_renderer_factory(gpui_platform::current_headless_renderer)
        .build();
    let below = Rc::new(StageBelow::new());
    below.set_source(Some(Arc::new(StaticBackdrop::new(w, h, picture))));
    let handle = app
        .open_headless_window(size(px(view.0), px(view.1)), |_, app| {
            let view = app.new(|_| {
                let mut own = GlassView::new(scale, below);
                own.finish_probe();
                own.margin = (at.0.into(), at.1.into());
                own.menu = Some(menu);
                own.apply_panel_glass(menu, None);
                if inked {
                    let state = State {
                        open: Some(menu),
                        ..Default::default()
                    };
                    own.set_ink(&paint::popup(menu, &state, &Fonts::new(), scale));
                }
                own
            });
            app.new(|_| Desktop { ground, view })
        })
        .unwrap();
    app.platform()
        .window(handle.into())
        .unwrap()
        .simulate_scale_factor_change(scale);
    app.run_until_parked();
    glass::shoot(&mut app, handle.into(), w, h).unwrap()
}

/// `GLASS_FILM` is the folder the pictures go to, `GLASS_BACK` a picture to put it over and
/// `GLASS_AT` where in it, in points of a screen with `GLASS_SCALE`.
#[test]
#[ignore = "requires a headless D3D11 renderer"]
fn film_control_center() {
    let Some(folder) = std::env::var_os("GLASS_FILM").map(PathBuf::from) else {
        return;
    };
    let own = |name: &str| std::env::var(name).ok();
    let scale: f32 = own("GLASS_SCALE").map_or(2., |own| own.parse().unwrap());
    let back = own("GLASS_BACK").map(|own| Pixmap::load_png(own).unwrap());
    let at = own("GLASS_AT").map_or((40., 40.), |own| {
        let (x, y) = own.split_once(',').unwrap();
        (x.parse().unwrap(), y.parse().unwrap())
    });
    let back = back.unwrap_or_else(|| {
        let (w, h) = (380. * scale, 620. * scale);
        crate::reference::preview_backdrop(w as u32, h as u32, scale)
    });
    for (name, level) in [("clear", 0.), ("middle", 0.5), ("solid", 1.)] {
        for (which, menu) in [("center", Menu::Control), ("apple", Menu::Apple)] {
            let shot = film(&back, menu, at, scale, level, true);
            let name = format!("{which}-{name}-{scale}.png");
            shot.save_png(folder.join(name)).unwrap();
        }
    }
}
