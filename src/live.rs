//! The Slider and the Switch of GPUI-Glass, live on the pixels of a panel.
//! Their white thumb lifts into a clear lens while it is held.
use crate::glass::{enlarge, resolve, shoot};
use anyhow::Result;
use gpui::{
    AppContext as _, Context, Entity, IntoElement, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement as _, PlatformInput, Render, Styled as _,
    TestAppContext, TestBackgroundExecutorExt as _, Window, canvas, div, point, px,
};
use std::{
    rc::Rc,
    time::{Duration, Instant},
};
use tiny_skia::Pixmap;
use uiui::{Slider, SliderStyle, Switch, colors::DynamicColor};
use uiui_render::{
    geometry::rect,
    layer::{Contents, ImageData, Layer},
};

/// The component is made for touch. At two thirds its track is the 4 pt of
/// Control Center.
const SIZE: f32 = 2. / 3.;
/// The resting thumb.
pub const THUMB: (f32, f32) = (37. * SIZE, 24. * SIZE);
/// Room for the lifted thumb beyond the ends of the track and above it.
pub const REACH: (f32, f32) = (28., 19.);
/// At six sevenths the switch is the 54 by 24 pt of macOS.
const SWITCH: f32 = 6. / 7.;
/// The longest strip.
const WIDTH: f32 = 300.;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Slider,
    Switch,
}

/// What the control shows. A switch without its device shows nothing.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Value {
    Level(f32),
    Toggle(Option<bool>),
}
impl Value {
    pub fn kind(self) -> Kind {
        match self {
            Self::Level(_) => Kind::Slider,
            Self::Toggle(_) => Kind::Switch,
        }
    }
}

#[derive(Clone)]
enum Control {
    Slider(Entity<Slider>),
    Switch(Entity<Switch>),
}

/// How much of a track is filled at a value from 0 to 1.
pub fn fill(value: f32, width: f32) -> f32 {
    let inset = THUMB.0 * (value.min(1. - value) / 0.02).min(1.);
    inset * 0.5 + value * (width - inset)
}

/// The middle of the thumb, counted from the start of the track.
pub fn center(value: f32, width: f32) -> f32 {
    THUMB.0 * 0.5 + value * (width - THUMB.0)
}

/// The value that puts the thumb under the pointer. It runs past 0 and 1.
pub fn value(x: f32, width: f32) -> f32 {
    (x - THUMB.0 * 0.5) / (width - THUMB.0)
}

/// A track within the strip that is drawn, in points.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Track {
    pub left: f32,
    pub width: f32,
    pub middle: f32,
}

struct View {
    base: Layer,
    control: Control,
    track: Track,
}
impl Render for View {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let base = self.base.clone();
        let Track {
            left,
            width,
            middle,
        } = self.track;
        // Both components have a fixed height in points of their own.
        let (size, half, control) = match &self.control {
            Control::Slider(slider) => (SIZE, 17., slider.clone().into_any_element()),
            Control::Switch(switch) => (SWITCH, 14., switch.clone().into_any_element()),
        };
        div()
            .size_full()
            .relative()
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, (), win, _| uiui_render::paint(&base, bounds.origin, bounds, win),
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .left(px(left / size))
                    .top(px(middle / size - half))
                    .w(px(width / size))
                    .child(control),
            )
    }
}

#[allow(dead_code)]
pub struct Host {
    window: gpui::WindowHandle<View>,
    control: Control,
    size: f32,
    track: Track,
    density: u32,
    width: u32,
    height: u32,
    clock: Instant,
    // Where the thumb was taken, and the pointer since then.
    grip: (f32, f32),
    pointer: f32,
    // Until then the thumb is on its way to a click elsewhere on the track.
    glides: Instant,
}

#[allow(dead_code)]
impl Host {
    pub fn new(cx: &mut TestAppContext, kind: Kind, scale: f32, density: u32) -> Result<Self> {
        let size = match kind {
            Kind::Slider => SIZE,
            Kind::Switch => SWITCH,
        };
        let width = (WIDTH * scale).round() as u32 * density;
        let height = (REACH.1 * 2. * scale).round() as u32 * density;
        let fine = scale * density as f32 * size;
        let (w, h) = (width as f32 / fine, height as f32 / fine);
        let control = cx.update(|app| match kind {
            Kind::Slider => Control::Slider(app.new(|cx| {
                let mut slider = Slider::new(0., cx);
                slider.set_minimum_track_tint(Some(DynamicColor::WHITE), cx);
                slider.set_maximum_track_tint(Some(DynamicColor::WHITE.with_alpha(45. / 255.)), cx);
                slider
            })),
            Kind::Switch => Control::Switch(app.new(|cx| {
                let mut switch = Switch::new(false, cx);
                switch.set_on_tint(uiui_render::color::Color::hex(0x007aff), cx);
                switch
            })),
        });
        let view = control.clone();
        let window = cx.open_headless_window(gpui::size(px(w), px(h)), |_, app| {
            let base = Layer::new();
            base.set_frame(rect(0., 0., w.into(), h.into()));
            app.new(|_| View {
                base,
                control: view,
                track: Track::default(),
            })
        })?;
        cx.platform()
            .window(window.into())
            .unwrap()
            .simulate_scale_factor_change(fine);
        cx.run_until_parked();
        Ok(Self {
            window,
            control,
            size,
            track: Track::default(),
            density,
            width,
            height,
            clock: Instant::now(),
            grip: (0., 0.),
            pointer: 0.,
            glides: Instant::now(),
        })
    }

    /// The height of the strip in display pixels.
    pub fn height(&self) -> u32 {
        self.height / self.density
    }

    pub fn place(&mut self, cx: &mut TestAppContext, track: Track, value: Value) -> Result<()> {
        self.track = track;
        self.window.update(cx, |view, _, cx| {
            view.track = track;
            cx.notify();
        })?;
        // Drop a touch or a lifted thumb that was left behind.
        match &self.control {
            Control::Slider(slider) => slider.update(cx, |slider, cx| {
                slider.set_enabled(false, cx);
                slider.set_enabled(true, cx);
                slider.set_style(SliderStyle::Thumbless, cx);
                slider.set_style(SliderStyle::Default, cx);
            }),
            Control::Switch(switch) => {
                switch.update(cx, |switch, cx| switch.set_enabled(false, cx));
                // It has no jump of its own, so let its springs run out unseen.
                for _ in 0..8 {
                    self.refresh(cx)?;
                    cx.executor().advance_clock(Duration::from_millis(250));
                }
            }
        }
        self.set(cx, value, false);
        Ok(())
    }

    pub fn set(&mut self, cx: &mut TestAppContext, value: Value, animate: bool) {
        match (&self.control, value) {
            (Control::Slider(slider), Value::Level(value)) => slider.update(cx, |slider, cx| {
                // Levels are whole percents, the thumb is not.
                if !animate || (slider.value() as f32 - value).abs() > 0.0051 {
                    slider.set_value(value.into(), animate, cx)
                }
            }),
            (Control::Switch(switch), Value::Toggle(on)) => switch.update(cx, |switch, cx| {
                if switch.is_enabled() != on.is_some() {
                    switch.set_enabled(on.is_some(), cx);
                }
                switch.set_on(on == Some(true), animate, cx);
            }),
            _ => {}
        }
    }

    pub fn is_on(&self, cx: &mut TestAppContext) -> bool {
        match &self.control {
            Control::Switch(switch) => switch.read_with(cx, |switch, _| switch.is_on()),
            Control::Slider(_) => false,
        }
    }

    /// Show the control as it is at this moment.
    fn refresh(&self, cx: &mut TestAppContext) -> Result<()> {
        self.window.update(cx, |_, _, cx| cx.notify())?;
        match &self.control {
            Control::Slider(slider) => slider.update(cx, |_, cx| cx.notify()),
            Control::Switch(switch) => switch.update(cx, |_, cx| cx.notify()),
        }
        cx.run_until_parked();
        Ok(())
    }

    fn send(&self, cx: &mut TestAppContext, event: PlatformInput) -> Result<()> {
        cx.update_window(self.window.into(), |_, window, app| {
            window.dispatch_event(event, app);
        })?;
        cx.run_until_parked();
        Ok(())
    }

    fn pointer(&self) -> gpui::Point<gpui::Pixels> {
        point(
            px(self.pointer / self.size),
            px(self.track.middle / self.size),
        )
    }

    fn hover(&self, cx: &mut TestAppContext) -> Result<()> {
        self.send(
            cx,
            PlatformInput::MouseMove(MouseMoveEvent {
                position: self.pointer(),
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::default(),
            }),
        )
    }

    /// Press at a place in the strip. A slider is taken by its thumb, which the
    /// pointer then pulls over from elsewhere on the track.
    pub fn press(&mut self, cx: &mut TestAppContext, x: f32) -> Result<()> {
        self.pointer = x;
        if let Control::Slider(slider) = &self.control {
            let at = slider.read_with(cx, |slider, _| slider.value()) as f32;
            self.set(cx, Value::Level(at), false);
            self.pointer = self.track.left + center(at, self.track.width);
            self.grip = (self.pointer, at);
            let away = (x - self.pointer).abs() > THUMB.0 * 0.5;
            self.glides = Instant::now() + Duration::from_millis(if away { 350 } else { 0 });
        }
        self.refresh(cx)?;
        self.send(
            cx,
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position: self.pointer(),
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }),
        )
    }

    /// Past its ends the track gives way like a rubber band. Between them the
    /// thumb keeps up with a mouse instead of trailing it as under a finger.
    pub fn drag(&mut self, cx: &mut TestAppContext, x: f32) -> Result<()> {
        let Control::Slider(slider) = self.control.clone() else {
            self.pointer = x;
            return self.hover(cx);
        };
        let value = value(x - self.track.left, self.track.width);
        // The component moves by the pointer's part of the whole track.
        self.pointer = self.grip.0 + (value - self.grip.1) * self.track.width;
        self.hover(cx)?;
        if (0. ..=1.).contains(&value) && Instant::now() >= self.glides {
            slider.update(cx, |slider, cx| slider.set_value(value.into(), false, cx));
        }
        Ok(())
    }

    pub fn release(&mut self, cx: &mut TestAppContext) -> Result<()> {
        // On touch a flick carries on. A level stays where the mouse let go.
        for _ in 0..2 {
            cx.executor().advance_clock(Duration::from_millis(1));
            self.hover(cx)?;
        }
        self.send(
            cx,
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position: self.pointer(),
                modifiers: Modifiers::default(),
                click_count: 1,
            }),
        )
    }

    /// Draw this moment over a strip of display pixels.
    pub fn draw(&mut self, cx: &mut TestAppContext, behind: &Pixmap) -> Result<Pixmap> {
        let elapsed = std::mem::replace(&mut self.clock, Instant::now()).elapsed();
        cx.executor()
            .advance_clock(elapsed.min(Duration::from_millis(50)));
        let (width, height) = (self.width, self.height);
        let mut strip = Pixmap::new(width / self.density, height / self.density).unwrap();
        crate::reference::composite(&mut strip, behind, 0, 0);
        let mut pixels = enlarge(&strip, self.density);
        for p in pixels.as_chunks_mut::<4>().0 {
            p.swap(0, 2)
        }
        self.window.update(cx, |view, _, cx| {
            view.base.set_contents(Contents::Image {
                data: Rc::new(ImageData {
                    width,
                    height,
                    pixels,
                }),
                tint: None,
            });
            cx.notify();
        })?;
        self.refresh(cx)?;
        let image = resolve(shoot(cx, self.window.into(), width, height)?, self.density);
        let part = tiny_skia::IntRect::from_xywh(0, 0, behind.width(), behind.height());
        Ok(part.and_then(|r| image.clone_rect(r)).unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thumb_stays_under_the_pointer() {
        for v in [0., 0.01, 0.4, 1.] {
            assert!((value(center(v, 180.), 180.) - v).abs() < 1e-5);
        }
        assert_eq!((fill(0., 180.), fill(1., 180.)), (0., 180.));
        assert!((fill(0.3, 180.) - center(0.3, 180.)).abs() < 1e-4);
    }

    #[test]
    #[ignore = "requires a Windows D3D11 renderer"]
    fn a_held_thumb_turns_into_glass() -> Result<()> {
        let mut gpu = crate::glass::Renderer::new(1.25)?;
        let strip = Track {
            left: 28.,
            width: 180.,
            middle: 19.,
        };
        let at = |value: f32| 28. + center(value, 180.);
        let mut base = Pixmap::new(295, gpu.live_height()).unwrap();
        base.fill(tiny_skia::Color::from_rgba8(30, 40, 90, 255));
        gpu.live(Kind::Slider, |slider, cx| {
            slider.place(cx, strip, Value::Level(0.5))
        })?;
        let frame = |gpu: &mut crate::glass::Renderer, wait: u64| {
            std::thread::sleep(Duration::from_millis(wait));
            gpu.live(Kind::Slider, |slider, cx| slider.draw(cx, &base))
        };
        // Above the track, 6 pt from the middle of the thumb.
        let red = |image: &Pixmap, value: f32| {
            let x = (28. + center(value, 180.)) * 1.25;
            image.pixel(x as u32, (13. * 1.25) as u32).unwrap().red()
        };
        let rest = frame(&mut gpu, 0)?;
        assert!(red(&rest, 0.5) > 240, "the resting thumb is white");
        gpu.live(Kind::Slider, |slider, cx| {
            slider.press(cx, at(0.8))?;
            slider.drag(cx, at(0.8))
        })?;
        let mut held = frame(&mut gpu, 0)?;
        for _ in 0..40 {
            held = frame(&mut gpu, 25)?;
        }
        assert!(red(&held, 0.8) < 140, "the held thumb is clear");
        // From here on it moves with the pointer.
        gpu.live(Kind::Slider, |slider, cx| slider.drag(cx, at(0.4)))?;
        let moved = frame(&mut gpu, 0)?;
        let track = |image: &Pixmap, value: f32| {
            let x = (28. + center(value, 180.)) * 1.25;
            image.pixel(x as u32, 24).unwrap().red()
        };
        assert!(track(&moved, 0.2) > 240 && track(&moved, 0.7) < 140);
        gpu.live(Kind::Slider, |slider, cx| slider.drag(cx, at(0.8)))?;
        // Taken away while held, it comes back at rest.
        gpu.live(Kind::Slider, |slider, cx| {
            slider.place(cx, strip, Value::Level(0.5))
        })?;
        assert!(red(&frame(&mut gpu, 0)?, 0.5) > 240);
        gpu.live(Kind::Slider, |slider, cx| {
            slider.press(cx, at(0.8))?;
            slider.drag(cx, at(0.8))?;
            slider.release(cx)
        })?;
        let mut rest = held;
        for _ in 0..60 {
            rest = frame(&mut gpu, 25)?;
        }
        assert!(red(&rest, 0.8) > 240, "it stays where it was let go");
        Ok(())
    }

    #[test]
    #[ignore = "requires a Windows D3D11 renderer"]
    fn a_switch_follows_its_state_and_the_pointer() -> Result<()> {
        let mut gpu = crate::glass::Renderer::new(2.)?;
        let track = Track {
            left: 14.,
            width: 54.,
            middle: 19.,
        };
        let mut base = Pixmap::new(164, gpu.live_height()).unwrap();
        base.fill(tiny_skia::Color::from_rgba8(30, 30, 30, 255));
        let frames = |gpu: &mut crate::glass::Renderer, n: u32| -> Result<Pixmap> {
            let mut image = None;
            for _ in 0..n {
                std::thread::sleep(Duration::from_millis(20));
                image = Some(gpu.live(Kind::Switch, |s, cx| s.draw(cx, &base))?);
            }
            Ok(image.unwrap())
        };
        // 11 and 43 pt into the track: under the thumb while off, and while on.
        let look = |image: &Pixmap| {
            [11., 43.].map(|x| {
                let p = image.pixel(((14. + x) * 2.) as u32, 38).unwrap();
                [p.red(), p.green(), p.blue()]
            })
        };
        const BLUE: [u8; 3] = [0, 122, 255];
        const WHITE: [u8; 3] = [255; 3];
        let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 3);
        gpu.live(Kind::Switch, |s, cx| {
            s.place(cx, track, Value::Toggle(Some(true)))
        })?;
        let [left, right] = look(&frames(&mut gpu, 1)?);
        assert!(near(left, BLUE) && near(right, WHITE), "{left:?} {right:?}");
        // Held, the thumb is glass. Letting go turns it off.
        gpu.live(Kind::Switch, |s, cx| s.press(cx, 30.))?;
        let [_, right] = look(&frames(&mut gpu, 40)?);
        assert!(!near(right, WHITE), "{right:?}");
        gpu.live(Kind::Switch, |s, cx| s.release(cx))?;
        assert!(!gpu.live(Kind::Switch, |s, cx| s.is_on(cx)));
        let [left, right] = look(&frames(&mut gpu, 70)?);
        assert!(near(left, WHITE) && right[0] < 130, "{left:?} {right:?}");
        // Windows refused, or something else turned it on.
        gpu.live(Kind::Switch, |s, cx| {
            s.set(cx, Value::Toggle(Some(true)), true)
        });
        let [left, right] = look(&frames(&mut gpu, 70)?);
        assert!(near(left, BLUE) && near(right, WHITE), "{left:?} {right:?}");
        // A panel that opens shows its state at once, whatever was there before.
        gpu.live(Kind::Switch, |s, cx| {
            s.press(cx, 30.)?;
            s.place(cx, track, Value::Toggle(Some(false)))
        })?;
        assert!(near(look(&frames(&mut gpu, 1)?)[0], WHITE));
        assert!(!gpu.live(Kind::Switch, |s, cx| s.is_on(cx)));
        Ok(())
    }
}
