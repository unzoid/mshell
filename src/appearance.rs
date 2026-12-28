//! The window with how everything looks, as that of macOS: Appearance in System Settings.
use crate::{
    clarity,
    dock::{
        settings::{Icons, TINTS},
        view::image,
    },
    glyph::{self, glyph},
    prefs::{self, Prefs, Side},
    widgets::{self, weather::Place as City},
};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};
use tiny_skia::Pixmap;
use uiui::{
    SegmentedControl, Switch, TextField, TextFieldEvent, TextFieldStyle, ValueChanged,
    glass::{Appearance as Shade, GlassGroup, GlassMaterial, GlassShape, GlassVariant},
};
use uiui_render::{
    geometry::{CornerRadii, Rect as Place, rect},
    layer::{Contents, Layer},
};

const WIDE: f32 = 560.;
const HIGH: f32 = 760.;
const TITLE: f32 = 52.;
/// The picture that shows the glass, and how high the part with the photo is.
const SHOWS: (f32, f32) = (268., 180.);
const PHOTO: f32 = 69.;
const KNOB: (f32, f32) = (21., 16.);

const GROUND: u32 = 0x1d1d1d;
const CARD: u32 = 0x222222;
const BLUE: u32 = 0x1070ff;

thread_local! {
    static OPEN: Cell<Option<WindowHandle<AppearanceView>>> = const { Cell::new(None) };
    static OPENING: Cell<bool> = const { Cell::new(false) };
}

/// Opens the window, or brings it to the front.
pub fn show(app: &AsyncApp) {
    if let Some(window) = OPEN.get() {
        let there = app.try_update(|cx| {
            window.update(cx, |own, window, cx| {
                own.renew(cx);
                window.activate_window();
            })
        });
        if matches!(there, Ok(Ok(()))) {
            return;
        }
    }
    if OPENING.replace(true) {
        return;
    }
    app.spawn(async move |app| {
        let bounds = app.try_update(|cx| Bounds::centered(None, size(px(WIDE), px(HIGH)), cx));
        let options = WindowOptions {
            window_bounds: bounds.ok().map(WindowBounds::Windowed),
            titlebar: Some(TitlebarOptions {
                title: Some("Appearance".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            is_resizable: false,
            ..Default::default()
        };
        let made = app.open_window(options, |window, cx| {
            cx.new(|cx| AppearanceView::new(window, cx))
        });
        match made.await {
            Ok(window) => {
                OPEN.set(Some(window));
                let _ =
                    app.try_update(|cx| window.update(cx, |_, window, _| window.activate_window()));
            }
            Err(error) => eprintln!("The Appearance window did not open: {error}"),
        }
        OPENING.set(false);
    })
    .detach();
}

/// Something was changed elsewhere.
pub fn renew(app: &AsyncApp) {
    if let Some(window) = OPEN.get() {
        let _ = app.try_update(|cx| window.update(cx, |own, _, cx| own.renew(cx)));
    }
}

pub struct AppearanceView {
    prefs: Prefs,
    focus: FocusHandle,
    switches: Vec<(Kind, Entity<Switch>)>,
    side: Entity<SegmentedControl>,
    city: Entity<TextField>,
    /// Somebody writes the name of a city.
    seeks: bool,
    shows: Rc<Shows>,
    /// Where the slider is, and whether somebody holds it.
    track: Rc<Cell<Bounds<Pixels>>>,
    held: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Widgets,
    RightClick,
}

impl Kind {
    const ALL: [Self; 2] = [Self::Widgets, Self::RightClick];

    fn of(self, own: &mut Prefs) -> &mut bool {
        match self {
            Self::Widgets => &mut own.widgets,
            Self::RightClick => &mut own.right_click,
        }
    }

    fn words(self) -> (&'static str, &'static str) {
        match self {
            Self::Widgets => ("Show Widgets", "Weather, clock and calendar on the desktop"),
            Self::RightClick => (
                "Mac Menu on Right-Click",
                "Replaces the menu of Windows on the desktop and in Explorer",
            ),
        }
    }
}

impl AppearanceView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // A window that is put away isn't drawn again, so these end a drag.
        cx.observe_window_activation(window, |own, window, _| {
            if !window.is_window_active() {
                own.let_go();
            }
        })
        .detach();
        cx.on_release(|own, _| own.let_go()).detach();
        let mut prefs = prefs::get();
        let switches = Kind::ALL.map(|kind| {
            let on = *kind.of(&mut prefs);
            let own = cx.new(|cx| {
                let mut own = Switch::new(on, cx);
                own.set_on_tint(uiui_render::color::Color::hex(BLUE), cx);
                own.set_accessibility_label(kind.words().0, cx);
                own
            });
            cx.subscribe(
                &own,
                move |own: &mut Self, _, on: &ValueChanged<bool>, cx| {
                    own.change(true, cx, |prefs| *kind.of(prefs) = on.0);
                },
            )
            .detach();
            (kind, own)
        });
        let side = cx.new(|cx| {
            let chosen = usize::from(prefs.side == Side::Right);
            SegmentedControl::new(["Left", "Right"], chosen, cx)
        });
        cx.subscribe(&side, |own, _, chosen: &ValueChanged<usize>, cx| {
            let side = [Side::Left, Side::Right][chosen.0.min(1)];
            own.change(true, cx, |prefs| prefs.side = side);
        })
        .detach();
        let city = cx.new(|cx| {
            let mut own = TextField::new("City", cx).style(TextFieldStyle::Bare);
            own.set_text(name(&prefs), cx);
            own
        });
        cx.subscribe(&city, |own, city, event: &TextFieldEvent, cx| {
            match event {
                TextFieldEvent::Changed => {
                    let words = city.read(cx).text().trim().to_owned();
                    own.seeks = !words.is_empty() && words != name(&own.prefs);
                    // Nothing to look for ends what was about to be asked.
                    widgets::weather().search(if own.seeks { &words } else { "" });
                }
                TextFieldEvent::Submitted => {
                    if let Some(first) = own.found(cx).first() {
                        own.choose(first.clone(), cx);
                    }
                }
                TextFieldEvent::Cancelled => {
                    own.seeks = false;
                    widgets::weather().search("");
                    city.update(cx, |city, cx| city.set_text(name(&own.prefs), cx));
                }
            }
            cx.notify();
        })
        .detach();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            prefs,
            focus,
            switches: switches.into(),
            side,
            city,
            seeks: false,
            shows: Rc::new(Shows::new(window.scale_factor())),
            track: Rc::default(),
            held: false,
        }
    }

    fn renew(&mut self, cx: &mut Context<Self>) {
        self.prefs = prefs::get();
        for (kind, switch) in &self.switches {
            let on = *kind.of(&mut self.prefs);
            switch.update(cx, |own, cx| {
                if own.is_on() != on {
                    own.set_on(on, true, cx);
                }
            });
        }
        let side = usize::from(self.prefs.side == Side::Right);
        self.side.update(cx, |own, cx| {
            if own.selected_index() != side {
                own.set_selected_index(side, true, cx);
            }
        });
        cx.notify();
    }

    /// The cities with the name that was written.
    fn found(&self, cx: &App) -> Vec<City> {
        let found = widgets::weather().results();
        let is_of_it = self.seeks && found.0.trim() == self.city.read(cx).text().trim();
        let all = found.1.iter().take(5).cloned();
        if is_of_it { all.collect() } else { Vec::new() }
    }

    fn choose(&mut self, city: City, cx: &mut Context<Self>) {
        self.seeks = false;
        self.city
            .update(cx, |own, cx| own.set_text(city.name.clone(), cx));
        self.change(true, cx, |own| own.place = Some(city));
    }

    fn cities(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let found = self.found(cx);
        if found.is_empty() {
            return None;
        }
        let rows = found.into_iter().enumerate().map(|(i, city)| {
            div()
                .id(("city", i))
                .flex()
                .gap(px(6.))
                .px(px(9.))
                .py(px(5.))
                .rounded(px(6.))
                .text_size(px(12.5))
                .hover(|own| own.bg(rgb(BLUE)))
                .child(city.name.clone())
                .child(
                    div()
                        .flex_1()
                        .truncate()
                        .text_color(white().opacity(0.5))
                        .child(city.region.clone()),
                )
                .on_click(cx.listener(move |own, _, _, cx| own.choose(city.clone(), cx)))
        });
        let list = div()
            .absolute()
            .right_0()
            .bottom(px(32.))
            .w(px(250.))
            .p(px(4.))
            .rounded(px(10.))
            .bg(rgb(0x2c2c2c))
            .border(px(0.5))
            .border_color(white().opacity(0.14))
            .shadow_lg()
            .occlude()
            .children(rows);
        Some(deferred(list))
    }

    /// The end of a drag, which is when the choice is kept.
    fn let_go(&mut self) {
        if std::mem::take(&mut self.held) {
            prefs::save();
        }
    }

    fn change(&mut self, keeps: bool, cx: &mut Context<Self>, how: impl FnOnce(&mut Prefs)) {
        prefs::change(how);
        self.prefs = prefs::get();
        if keeps {
            prefs::save();
        }
        cx.notify();
    }

    /// The pointer is at `x`. It stays a little at the middle, as on the Mac.
    fn slide(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let track = self.track.get();
        let room = f32::from(track.size.width) - KNOB.0;
        if room <= 0. {
            return;
        }
        let part = (f32::from(x - track.left()) - KNOB.0 / 2.) / room;
        let part = f64::from(part.clamp(0., 1.));
        let near = (part - clarity::MIDDLE).abs() < 0.02;
        let part = if near { clarity::MIDDLE } else { part };
        self.change(false, cx, |own| own.glass = part);
    }

    fn step(&mut self, by: f64, cx: &mut Context<Self>) {
        self.change(true, cx, |own| own.glass = (own.glass + by).clamp(0., 1.));
    }

    fn slider(&self, cx: &mut Context<Self>) -> Div {
        let part = self.prefs.glass as f32;
        let track = self.track.clone();
        let place = canvas(move |own, _, _| track.set(own), |_, (), _, _| {})
            .absolute()
            .inset_0();
        let at = |part: f32| relative(part);
        let tick = |part: f32| {
            div()
                .absolute()
                .top(px(17.))
                .left(at(part))
                .size(px(1.5))
                .rounded_full()
                .bg(white().opacity(0.3))
        };
        // The knob ends where the track does.
        let knob = div()
            .absolute()
            .left_0()
            .right(px(KNOB.0))
            .top(px(2.))
            .h(px(KNOB.1))
            .child(
                div()
                    .absolute()
                    .left(at(part))
                    .w(px(KNOB.0))
                    .h(px(KNOB.1))
                    .rounded_full()
                    .bg(white())
                    .shadow(vec![BoxShadow {
                        color: black().opacity(0.3),
                        offset: point(px(0.), px(0.5)),
                        blur_radius: px(2.),
                        spread_radius: px(0.),
                        inset: false,
                    }]),
            );
        let ticks = div()
            .absolute()
            .left(px(KNOB.0 / 2.))
            .right(px(KNOB.0 / 2.))
            .top_0()
            .h_full()
            .children([0., 0.5, 1.].map(tick));
        let line = |color: Hsla| {
            div()
                .absolute()
                .top(px(7.25))
                .h(px(5.5))
                .rounded_full()
                .bg(color)
        };
        let whole = div()
            .id("slider")
            .relative()
            .flex_1()
            .h(px(20.))
            .child(place)
            .child(line(white().opacity(0.1)).left_0().right_0())
            .child(line(rgb(BLUE).into()).left_0().w(at(part)))
            .child(ticks)
            .child(knob)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|own, event: &MouseDownEvent, _, cx| {
                    own.held = true;
                    own.slide(event.position.x, cx);
                }),
            );
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(sheets(false))
            .child(whole)
            .child(sheets(true))
    }

    fn looks(&self, cx: &mut Context<Self>) -> Div {
        let tint = self.prefs.tint;
        div()
            .flex()
            .gap(px(14.))
            .children(Icons::ALL.iter().enumerate().map(|(i, (icons, name))| {
                let chosen = self.prefs.icons == *icons;
                let ring: Hsla = if chosen {
                    rgb(BLUE).into()
                } else {
                    transparent_black()
                };
                let icons = *icons;
                div()
                    .id(("look", i))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(5.))
                    .child(
                        div()
                            .p(px(2.))
                            .rounded(px(12.))
                            .border(px(2.5))
                            .border_color(ring)
                            .child(small(icons, tint)),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(if chosen {
                                FontWeight::BOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(white().opacity(if chosen { 1. } else { 0.65 }))
                            .child(*name),
                    )
                    .on_click(cx.listener(move |own, _, _, cx| {
                        own.change(true, cx, |prefs| prefs.icons = icons);
                    }))
            }))
    }

    fn tints(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .gap(px(8.))
            .children(TINTS.iter().enumerate().map(|(i, (_, tint))| {
                let chosen = self.prefs.tint == *tint;
                let tint = *tint;
                div()
                    .id(("tint", i))
                    .size(px(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(color(tint))
                    .border(px(0.5))
                    .border_color(white().opacity(0.2))
                    .when(chosen, |own| {
                        own.child(div().size(px(6.)).rounded_full().bg(white()))
                    })
                    .on_click(cx.listener(move |own, _, _, cx| {
                        own.change(true, cx, |prefs| prefs.tint = tint);
                    }))
            }))
    }
}

/// Of the city of the weather.
fn name(prefs: &Prefs) -> String {
    prefs
        .place
        .as_ref()
        .map_or_else(String::new, |own| own.name.clone())
}

fn color([r, g, b]: [u8; 3]) -> Hsla {
    Rgba {
        r: f32::from(r) / 255.,
        g: f32::from(g) / 255.,
        b: f32::from(b) / 255.,
        a: 1.,
    }
    .into()
}

/// A widget and an icon with a look.
fn small(icons: Icons, tint: [u8; 3]) -> Div {
    let tint = color(tint);
    let (back, front) = match icons {
        Icons::Default => (rgb(0x2f86f6).into(), white()),
        Icons::Dark => (rgb(0x1b1b1e).into(), rgb(0x4a9bf7).into()),
        Icons::Clear => (white().opacity(0.28), white().opacity(0.95)),
        Icons::Tinted => (tint.blend(black().opacity(0.62)), tint),
    };
    let card = || {
        div()
            .absolute()
            .bg(back)
            .border(px(0.5))
            .border_color(white().opacity(0.22))
    };
    let line = |wide: f32, high: f32| div().w(px(wide)).h(px(high)).rounded_full().bg(front);
    div()
        .relative()
        .w(px(64.))
        .h(px(44.))
        .rounded(px(8.))
        .overflow_hidden()
        .bg(linear_gradient(
            160.,
            linear_color_stop(rgb(0x5d7d8f), 0.),
            linear_color_stop(rgb(0x2b3b2c), 1.),
        ))
        .child(
            card()
                .left(px(7.))
                .top(px(7.))
                .size(px(30.))
                .rounded(px(7.))
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(3.))
                .px(px(6.))
                .child(line(10., 3.))
                .child(line(18., 6.)),
        )
        .child(
            card()
                .left(px(42.))
                .top(px(22.))
                .size(px(15.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .child(line(7., 7.)),
        )
}

/// Two sheets, seen through or not.
fn sheets(solid: bool) -> Div {
    let gray = white().opacity(0.52);
    let sheet = |x: f32, y: f32, round: f32| {
        let own = div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(13.))
            .h(px(10.))
            .rounded(px(round));
        if solid {
            own.bg(rgb(0x969696)).border_1().border_color(rgb(CARD))
        } else {
            own.border_1().border_color(gray)
        }
    };
    div()
        .relative()
        .flex_none()
        .w(px(18.))
        .h(px(15.))
        .child(sheet(0., 0., 2.))
        .child(sheet(3.5, 3.5, 5.))
}

/// Glass over a picture, as a toolbar has it.
struct Shows {
    layer: Layer,
    glass: [GlassGroup; 3],
    level: Cell<f64>,
    scale: f64,
}

/// Where the glass is on the picture.
const BARS: [(f64, f64); 3] = [(13., 84.), (102., 36.), (143., 113.)];

impl Shows {
    fn new(scale: f32) -> Self {
        let layer = Layer::new();
        let (w, h) = (f64::from(SHOWS.0), f64::from(PHOTO));
        layer.set_frame(rect(0., 0., w, h));
        let fine = scale.max(1.);
        let picture = scenery(
            (SHOWS.0 * fine).round() as u32,
            (PHOTO * fine).round() as u32,
        );
        layer.set_corner_radii(CornerRadii {
            bottom_left: 0.,
            bottom_right: 0.,
            ..CornerRadii::all(16.)
        });
        layer.set_masks_to_bounds(true);
        layer.set_contents(Contents::Image {
            data: image(&picture),
            tint: None,
        });
        let glass = BARS.map(|(x, wide)| {
            let own = GlassGroup::new(scale.into());
            layer.add_sublayer(own.layer());
            own.set_shapes([GlassShape::capsule(bar(x, wide))]);
            own
        });
        Self {
            layer,
            glass,
            level: Cell::new(-1.),
            scale: scale.into(),
        }
    }

    fn set(&self, level: f64) {
        if self.level.replace(level) == level {
            return;
        }
        for (own, (x, wide)) in self.glass.iter().zip(BARS) {
            let size = bar(x, wide).size;
            own.set_material(clarity::tuned(GlassMaterial::resolve(
                GlassVariant::Regular,
                size,
                Shade::Dark,
                self.scale,
            )));
        }
    }
}

/// Trees, a path and a white roof below the sky, with enough in it to see through the glass.
fn scenery(wide: u32, high: u32) -> Pixmap {
    let mut own = Pixmap::new(wide, high).expect("a picture has a size");
    let chance = |x: i32, y: i32| {
        let n = (x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263)) as u32;
        let n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
        ((n ^ (n >> 16)) & 0xffff) as f32 / 65535.
    };
    let smooth = |part: f32| part * part * (3. - 2. * part);
    let noise = |x: f32, y: f32| {
        let (i, j) = (x.floor(), y.floor());
        let (u, v) = (smooth(x - i), smooth(y - j));
        let at = |a: i32, b: i32| chance(i as i32 + a, j as i32 + b);
        let up = at(0, 0) + (at(1, 0) - at(0, 0)) * u;
        let down = at(0, 1) + (at(1, 1) - at(0, 1)) * u;
        up + (down - up) * v
    };
    let mix = |a: [f32; 3], b: [f32; 3], part: f32| {
        let part = part.clamp(0., 1.);
        std::array::from_fn::<f32, 3, _>(|i| a[i] + (b[i] - a[i]) * part)
    };
    for (i, pixel) in own.pixels_mut().iter_mut().enumerate() {
        let x = (i as u32 % wide) as f32 / wide as f32;
        let y = (i as u32 / wide) as f32 / high as f32;
        let (u, v) = (x * 3.9, y);
        let mut c = mix([112., 158., 204.], [196., 214., 226.], y * 2.);
        // Each finer layer lies turned over the one before it, or else squares show.
        let turned = |by: f32, turn: f32| {
            let (sin, cos) = turn.sin_cos();
            noise(
                (u * cos - v * sin) * by + 40.,
                (u * sin + v * cos) * by + 40.,
            )
        };
        let rough = turned(7., 0.6) * 0.45 + turned(17., 1.7) * 0.33 + turned(39., 2.5) * 0.22;
        let roof = 0.1 + (x - 0.72).powi(2) * 1.1;
        if x > 0.42 && (roof..roof + 0.13).contains(&y) {
            c = mix([246., 247., 246.], [176., 186., 190.], (y - roof) * 8.);
        }
        let trees = 0.42 - 0.5 * (0.36 - x).max(0.) + 0.16 * noise(u * 3., 4.) + 0.05 * rough;
        if y > trees {
            c = mix([30., 48., 18.], [116., 142., 58.], rough * 1.25 - 0.12);
        }
        let hedge = 0.12 + 0.7 * x + 0.12 * rough;
        if x < 0.5 && y > hedge {
            c = mix([24., 40., 10.], [142., 164., 48.], rough * 1.3 - 0.1);
        }
        let ground = 0.74 - 0.1 * noise(u * 2., 9.);
        if y > ground && x > 0.3 {
            let path = (x - 0.5 - (y - 0.7) * 0.4).abs() < (y - 0.62) * 0.55;
            c = if path {
                mix([92., 88., 90.], [128., 122., 124.], rough)
            } else {
                mix([52., 80., 24.], [110., 138., 52.], rough)
            };
        }
        let [r, g, b] = c.map(|own| own.clamp(0., 255.) as u8);
        *pixel = tiny_skia::PremultipliedColorU8::from_rgba(r, g, b, 255).expect("it is opaque");
    }
    own
}

fn bar(x: f64, wide: f64) -> Place {
    rect(x, 8., wide, 36.)
}

fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .mx(px(20.))
        .rounded(px(12.))
        .bg(rgb(CARD))
}

fn separator() -> Div {
    div().mx(px(10.)).h(px(1.)).bg(white().opacity(0.045))
}

fn words(what: &'static str) -> Div {
    div().text_size(px(13.)).child(what)
}

fn heading(what: &'static str) -> Div {
    words(what)
        .mx(px(30.))
        .mt(px(18.))
        .mb(px(8.))
        .font_weight(FontWeight::BOLD)
}

impl Render for AppearanceView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.shows.set(self.prefs.glass);
        let shows = self.shows.clone();
        let photo = canvas(
            |_, _, _| {},
            move |bounds, (), window, _| {
                uiui_render::paint(&shows.layer, bounds.origin, bounds, window);
            },
        )
        .w_full()
        .h(px(PHOTO));
        let over = |x: f32, wide: f32| {
            div()
                .absolute()
                .left(px(x))
                .top(px(8.))
                .w(px(wide))
                .h(px(36.))
                .flex()
                .items_center()
                .justify_center()
        };
        let mark = || div().size(px(3.)).rounded_full().bg(white());
        let preview = div()
            .relative()
            .w(px(SHOWS.0))
            .h(px(SHOWS.1))
            .rounded(px(16.))
            .overflow_hidden()
            .bg(rgb(0x100f0d))
            .child(photo)
            .child(
                over(13., 84.)
                    .gap(px(18.))
                    .child(glyph(glyph::SHARE, 1.8, 20., white()))
                    .child(div().flex().gap(px(3.)).children([mark(), mark(), mark()])),
            )
            .child(over(102., 36.).child(glyph(glyph::COPIES, 1.8, 20., white())))
            .child(
                over(143., 113.)
                    .justify_start()
                    .gap(px(8.))
                    .pl(px(10.))
                    .text_size(px(13.))
                    .text_color(white().opacity(0.6))
                    .child(glyph(glyph::LENS, 1.8, 16., white().opacity(0.7)))
                    .child("Search"),
            )
            .child(
                div()
                    .px(px(16.))
                    .pt(px(15.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Welcome to Glass Shell"),
                    )
                    .child(
                        div()
                            .mt(px(3.))
                            .text_size(px(13.5))
                            .text_color(white().opacity(0.55))
                            .child("Everywhere on this PC"),
                    )
                    .child(
                        div()
                            .mt(px(10.))
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .child("Menus, the Dock, Spotlight, Control Center and widgets are of this glass."),
                    ),
            );
        let row = || div().flex().px(px(12.)).py(px(12.));
        let glass = card().child(
            row()
                .items_start()
                .justify_between()
                .child(words("Liquid Glass").pt(px(2.)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(preview)
                        .child(self.slider(cx)),
                ),
        );
        let theme = card()
            .child(
                row()
                    .items_start()
                    .justify_between()
                    .child(words("Icon & widget style").pt(px(2.)))
                    .child(self.looks(cx)),
            )
            .when(self.prefs.icons == Icons::Tinted, |own| {
                own.child(separator()).child(
                    row()
                        .items_center()
                        .justify_between()
                        .child(words("Icon & widget color"))
                        .child(self.tints(cx)),
                )
            });
        let mut more = card();
        for (i, (kind, switch)) in self.switches.iter().enumerate() {
            let (name, detail) = kind.words();
            if i > 0 {
                more = more.child(separator());
            }
            more = more.child(
                row()
                    .py(px(9.))
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(words(name))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(white().opacity(0.55))
                                    .child(detail),
                            ),
                    )
                    .child(switch.clone()),
            );
            if *kind == Kind::Widgets && self.prefs.widgets {
                let line = || row().py(px(7.)).items_center().justify_between();
                let city = div()
                    .relative()
                    .w(px(170.))
                    .h(px(28.))
                    .px(px(4.))
                    .flex()
                    .items_center()
                    .rounded(px(7.))
                    .bg(white().opacity(0.07))
                    .child(self.city.clone())
                    .children(self.cities(cx));
                more = more
                    .child(separator())
                    .child(
                        line()
                            .child(words("Side of the Screen"))
                            .child(div().w(px(170.)).child(self.side.clone())),
                    )
                    .child(separator())
                    .child(
                        line()
                            .child(
                                div().child(words("Weather For")).child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(white().opacity(0.55))
                                        .child("Open-Meteo gets what you type and the place"),
                                ),
                            )
                            .child(city),
                    );
            }
        }
        let light = |id: &'static str, on: u32| {
            div()
                .id(id)
                .size(px(12.))
                .rounded_full()
                .border(px(0.5))
                .border_color(black().opacity(0.2))
                .bg(rgb(on))
        };
        let title = div()
            .id("title")
            .window_control_area(WindowControlArea::Drag)
            .flex()
            .items_center()
            .h(px(TITLE))
            .pl(px(20.))
            .gap(px(8.))
            .child(
                light("close", 0xff5f57)
                    .occlude()
                    .on_click(|_, window, _| window.remove_window()),
            )
            .child(
                light("minimize", 0xfebc2e)
                    .occlude()
                    .on_click(|_, window, _| window.minimize_window()),
            )
            .child(light("zoom", 0x4a4a4a))
            .child(
                div()
                    .ml(px(16.))
                    .text_size(px(15.))
                    .font_weight(FontWeight::BOLD)
                    .child("Appearance"),
            );
        div()
            .track_focus(&self.focus)
            .size_full()
            .font(uiui::font())
            .text_color(white().opacity(0.9))
            .bg(rgb(GROUND))
            .flex()
            .flex_col()
            .child(title.flex_none())
            .child(
                // A small screen has less room than all of it.
                div()
                    .id("all")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(glass)
                    .child(heading("Theme"))
                    .child(theme)
                    .child(heading("Desktop"))
                    .child(more.mb(px(20.))),
            )
            .on_mouse_move(cx.listener(|own, event: &MouseMoveEvent, _, cx| {
                if !own.held {
                    return;
                }
                if event.pressed_button == Some(MouseButton::Left) {
                    own.slide(event.position.x, cx);
                } else {
                    own.let_go();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|own, _, _, _| own.let_go()))
            .on_key_down(cx.listener(|own, event: &KeyDownEvent, window, cx| {
                if TextField::focused(window, cx).is_some() {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "left" => own.step(-0.1, cx),
                    "right" => own.step(0.1, cx),
                    "escape" => window.remove_window(),
                    "w" if event.keystroke.modifiers.control => window.remove_window(),
                    _ => {}
                }
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// `GLASS_FILM` is the folder the pictures go to.
    #[core::prelude::rust_2024::test]
    #[ignore = "requires a headless D3D11 renderer"]
    fn film_appearance() {
        let Some(folder) = std::env::var_os("GLASS_FILM").map(PathBuf::from) else {
            return;
        };
        let scale: f32 = std::env::var("GLASS_SCALE").map_or(2., |own| own.parse().unwrap());
        let mut app = TestAppContext::builder()
            .with_text_system(gpui_platform::current_text_system())
            .with_renderer_factory(gpui_platform::current_headless_renderer)
            .build();
        let handle = app
            .open_headless_window(size(px(WIDE), px(HIGH)), |window, app| {
                uiui::init(app).unwrap();
                app.set_global(uiui::Theme {
                    appearance: Some(Shade::Dark),
                    ..Default::default()
                });
                app.new(|cx| AppearanceView::new(window, cx))
            })
            .unwrap();
        let cx = VisualTestContext::from_window(handle.into(), &app);
        cx.simulate_scale_factor_change(scale);
        cx.run_until_parked_with_frame();
        for (level, icons) in [
            (0., Icons::Default),
            (0.5, Icons::Clear),
            (1., Icons::Tinted),
        ] {
            handle
                .update(&mut app, |own, window, cx| {
                    own.shows = Rc::new(Shows::new(window.scale_factor()));
                    own.prefs.glass = level;
                    own.prefs.icons = icons;
                    clarity::set_level(level);
                    cx.notify();
                })
                .unwrap();
            cx.run_until_parked_with_frame();
            let (w, h) = ((WIDE * scale) as u32, (HIGH * scale) as u32);
            let shot = crate::glass::shoot(&mut app, handle.into(), w, h).unwrap();
            let name = format!("appearance-{level}-{scale}.png");
            shot.save_png(folder.join(name)).unwrap();
        }
    }
}
