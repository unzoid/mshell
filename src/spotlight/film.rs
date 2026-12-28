//! Pictures of Spotlight over a made-up desktop, without a window on the screen.
use super::{overlay_bounds, ui::SpotlightView};
use crate::{
    glass::shoot,
    overlay::{StageBelow, StaticBackdrop},
};
use gpui::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    TestAppContext, VisualTestContext, Window, canvas, div, px, size,
};
use std::{path::PathBuf, rc::Rc, sync::Arc, time::Duration};
use uiui_render::{
    geometry::rect,
    layer::{Contents, ImageData, Layer},
};

struct Desktop {
    ground: Layer,
    spotlight: Entity<SpotlightView>,
}

impl Render for Desktop {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let ground = self.ground.clone();
        let paints = canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                let whole = gpui::Bounds::new(Default::default(), window.viewport_size());
                uiui_render::paint(&ground, Default::default(), whole, window);
            },
        );
        div()
            .size_full()
            .child(paints.absolute().inset_0())
            .child(div().absolute().inset_0().child(self.spotlight.clone()))
    }
}

/// `GLASS_FILM` is the folder the pictures go to, `GLASS_SCALE` the scale of the screen.
#[test]
#[ignore = "requires a headless D3D11 renderer"]
fn film_spotlight() {
    let Some(folder) = std::env::var_os("GLASS_FILM").map(PathBuf::from) else {
        return;
    };
    let scale: f32 = std::env::var("GLASS_SCALE").map_or(2., |own| own.parse().unwrap());
    let anchor = overlay_bounds(0, 0, (1470. * scale) as i32, (956. * scale) as i32, scale);
    let (w, h) = (anchor.width as u32, anchor.height as u32);
    let view = (w as f32 / scale, h as f32 / scale);
    let picture = crate::reference::preview_backdrop(w, h, scale);
    let mut bgra = picture.data().to_vec();
    for own in bgra.as_chunks_mut::<4>().0 {
        own.swap(0, 2);
    }
    let ground = Layer::new();
    ground.set_frame(rect(0., 0., view.0.into(), view.1.into()));
    ground.set_contents(Contents::Image {
        data: Rc::new(ImageData {
            width: w,
            height: h,
            pixels: bgra,
        }),
        tint: None,
    });

    let mut app = TestAppContext::builder()
        .with_text_system(gpui_platform::current_text_system())
        .with_renderer_factory(gpui_platform::current_headless_renderer)
        .build();
    let below = Rc::new(StageBelow::new());
    below.set_source(Some(Arc::new(StaticBackdrop::new(w, h, &picture))));
    let handle = app
        .open_headless_window(size(px(view.0), px(view.1)), |window, app| {
            let spotlight = app.new(|cx| SpotlightView::new_unconfigured(scale, below, window, cx));
            app.new(|_| Desktop { ground, spotlight })
        })
        .unwrap();
    let mut cx = VisualTestContext::from_window(handle.into(), &app);
    cx.simulate_scale_factor_change(scale);
    cx.run_until_parked_with_frame();
    let spotlight = handle
        .update(&mut app, |own, _, _| own.spotlight.clone())
        .unwrap();
    cx.update(|window, cx| {
        spotlight.update(cx, |own, cx| own.open_spotlight(anchor, window, cx));
    });

    // Spotlight reads the real clock.
    let wait = |app: &mut TestAppContext, frames: u32| {
        for _ in 0..frames {
            std::thread::sleep(Duration::from_millis(8));
            handle.update(app, |_, window, _| window.refresh()).unwrap();
            cx.run_until_parked_with_frame();
        }
    };
    let keep = |app: &mut TestAppContext, name: &str| {
        let shot = shoot(app, handle.into(), w, h).unwrap();
        shot.save_png(folder.join(format!("spotlight-{name}.png")))
            .unwrap();
    };
    for at in 0..4 {
        wait(&mut app, 1);
        keep(&mut app, &format!("comes-{at}"));
    }
    wait(&mut app, 60);
    keep(&mut app, "open");
    for (text, name) in [
        ("ter", "found"),
        ("18% of 240", "answer"),
        ("10 f", "degrees"),
    ] {
        app.simulate_input(handle.into(), text);
        wait(&mut app, 80);
        keep(&mut app, name);
        for _ in text.chars() {
            app.simulate_keystrokes(handle.into(), "backspace");
        }
    }
    app.simulate_keystrokes(handle.into(), "escape");
    for at in 0..3 {
        wait(&mut app, 4);
        keep(&mut app, &format!("goes-{at}"));
    }
}
