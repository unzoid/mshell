//! Draws the widgets. All places were measured in a recording of macOS, in points.
use super::{
    month::{self, FirstDay, LocalTime, Month},
    weather::{self, Forecast, Hour, Sky, Status},
};
use crate::{
    clarity,
    dock::{glass, settings::Icons},
    glyph::{self, Glyph},
    overlay::StageBelow,
    prefs::Prefs,
};
use gpui::{Context, FontWeight, IntoElement, Render, SharedString, Styled as _, Window, canvas};
use std::{fmt::Write as _, rc::Rc, sync::Arc};
use uiui::{
    glass::{Appearance, GlassGroup, GlassMaterial, GlassShape, GlassVariant},
    text::{Alignment, Paragraph, TextStyle},
};
use uiui_render::{
    color::{Color, rgba},
    geometry::{Rect, rect, size},
    layer::{Contents, ImageData, Layer},
};
use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_IMEASURE};

const SMALL: f64 = 164.;
const WIDE: f64 = 344.;
const GAP: f64 = 16.;
const ROUND: f64 = 25.;
/// Of all three.
pub const SIZE: (f64, f64) = (WIDE, 2. * SMALL + GAP);
/// Room for the light at their edges.
pub const AROUND: f64 = 4.;

const INK: Color = rgba(1., 1., 1., 0.85);
const DIM: Color = rgba(1., 1., 1., 0.5);

/// Everything that can be seen.
#[derive(Clone, PartialEq)]
pub struct Shown {
    pub time: LocalTime,
    pub first: FirstDay,
    pub hour24: bool,
    pub fahrenheit: bool,
    pub weather: Option<Arc<Forecast>>,
    pub status: Status,
    pub icons: Icons,
    pub tint: [u8; 3],
    pub level: f64,
}

/// Some countries use neither metres nor degrees Celsius.
fn fahrenheit() -> bool {
    let mut own = [0; 4];
    unsafe { GetLocaleInfoEx(None, LOCALE_IMEASURE, Some(&mut own)) };
    own[0] == u16::from(b'1')
}

/// The seconds aren't shown.
fn minute(own: LocalTime) -> LocalTime {
    LocalTime { second: 0, ..own }
}

impl Shown {
    pub fn now(prefs: &Prefs) -> Self {
        let weather = super::weather();
        Self {
            time: minute(month::local_now()),
            first: month::first_day(),
            hour24: month::hour24(),
            fahrenheit: fahrenheit(),
            weather: weather.latest().filter(|_| prefs.place.is_some()),
            status: weather.status(),
            icons: prefs.icons,
            tint: prefs.tint,
            level: clarity::level(),
        }
    }
}

pub struct WidgetsView {
    below: Option<Rc<StageBelow>>,
    /// Something to lie on, where there is no desktop.
    pub scenery: Option<Layer>,
    group: GlassGroup,
    root: Layer,
    ink: Layer,
    shown: Option<Shown>,
    scale: f64,
    stale: bool,
}

impl WidgetsView {
    pub fn new(below: Option<Rc<StageBelow>>, scale: f64) -> Self {
        let (root, ink, group) = (Layer::new(), Layer::new(), GlassGroup::new(scale));
        root.add_sublayer(group.layer());
        root.add_sublayer(&ink);
        Self {
            below,
            scenery: None,
            group,
            root,
            ink,
            shown: None,
            scale,
            stale: false,
        }
    }

    /// Whether anything is different now.
    pub fn show(&mut self, shown: Shown, scale: f64) -> bool {
        if self.scale == scale && self.shown.as_ref() == Some(&shown) {
            return false;
        }
        (self.scale, self.shown, self.stale) = (scale, Some(shown), true);
        true
    }

    pub fn is_of(&self, now: LocalTime) -> bool {
        self.shown
            .as_ref()
            .is_none_or(|own| own.time == minute(now))
    }

    fn draw(&mut self, window: &Window) {
        let Some(shown) = &self.shown else { return };
        let look = Look::of(shown.icons, shown.tint);
        let low = AROUND + SMALL + GAP;
        let places = [
            rect(AROUND, AROUND, WIDE, SMALL),
            rect(AROUND, low, SMALL, SMALL),
            rect(AROUND + WIDE - SMALL, low, SMALL, SMALL),
        ];
        self.group.set_display_scale(self.scale);
        self.group.set_material(look.material(self.scale));
        glass::light(&self.group, look.light);
        let shapes = places.map(|own| GlassShape::new(own, ROUND).tint(look.tint));
        self.group.set_shapes(shapes);

        self.ink.remove_from_superlayer();
        self.ink = Layer::new();
        self.root.add_sublayer(&self.ink);
        let [weather, clock, month] = places.map(|place| {
            let layer = Layer::new();
            layer.set_frame(place);
            self.ink.add_sublayer(&layer);
            Card {
                layer,
                place: Rect::from_size(place.size),
                scale: self.scale,
                window,
            }
        });
        match &shown.weather {
            Some(own) => weather.weather(own, shown),
            None => weather.no_weather(shown.status),
        }
        clock.clock(shown.time);
        month.month(shown.time, shown.first);
    }
}

/// How the glass changes what is behind it.
struct Look {
    black: f64,
    white: f64,
    colors: f64,
    tint: Color,
    light: f32,
}

impl Look {
    /// Fitted to the pixels on both sides of the edges in the recording.
    fn of(icons: Icons, [r, g, b]: [u8; 3]) -> Self {
        let dark = Self {
            black: 0.018,
            white: 0.24,
            colors: 0.75,
            tint: Color::CLEAR,
            light: 0.1,
        };
        let clear = Self {
            black: 0.115,
            white: 0.64,
            colors: 1.15,
            light: 0.24,
            ..dark
        };
        let part = |own: u8| f32::from(own) / 255.;
        match icons {
            Icons::Default | Icons::Dark => dark,
            Icons::Clear => clear,
            Icons::Tinted => Self {
                black: 0.09,
                white: 0.58,
                colors: 0.55,
                tint: rgba(part(r), part(g), part(b), 0.07),
                ..clear
            },
        }
    }

    fn material(&self, scale: f64) -> GlassMaterial {
        let size = size(WIDE, SMALL);
        clarity::tuned(GlassMaterial {
            blur_radius: 5.,
            fill_darken_opacity: 0.,
            fill_normal_opacity: 0.,
            face_white: self.white,
            face_black: self.black,
            face_saturation: self.colors,
            face_max_luminance: 1.,
            bleed_opacity: 0.,
            shadow_opacity: 0.,
            ..GlassMaterial::resolve(GlassVariant::Regular, size, Appearance::Dark, scale)
        })
    }
}

#[derive(Clone, Copy)]
struct Font {
    name: &'static str,
    size: f64,
    weight: FontWeight,
    color: Color,
}

const fn text(size: f64, weight: FontWeight, color: Color) -> Font {
    Font {
        name: "Glass Text",
        size,
        weight,
        color,
    }
}

const BOLD: FontWeight = FontWeight::SEMIBOLD;
const MEDIUM: FontWeight = FontWeight::MEDIUM;

/// One widget, whose places begin at its corner.
struct Card<'a> {
    layer: Layer,
    place: Rect,
    scale: f64,
    window: &'a Window,
}

impl Card<'_> {
    fn paragraph(&self, words: &str, font: Font, lines: usize, width: f64) -> Paragraph {
        let style = TextStyle::new(font.size, font.size * 1.3).weight(font.weight);
        let words: SharedString = words.to_owned().into();
        Paragraph::with_font(
            &words,
            gpui::font(font.name),
            style,
            width,
            lines,
            self.window,
        )
    }

    fn put(&self, own: &Paragraph, x: f64, baseline: f64, width: f64, how: Alignment, ink: Color) {
        let layer = Layer::new();
        layer.set_frame(self.place);
        layer.set_contents(Contents::Text {
            glyphs: own.glyphs(x, baseline, width, how).into(),
            color: ink,
            fineness: 1,
        });
        self.layer.add_sublayer(&layer);
    }

    /// One line, from or around or up to `x`.
    fn say(&self, words: &str, font: Font, (x, baseline): (f64, f64), how: Alignment) {
        let own = self.paragraph(words, font, 1, WIDE);
        let x = match how {
            Alignment::Leading => x,
            Alignment::Center => x - own.width() / 2.,
            Alignment::Trailing => x - own.width(),
        };
        self.put(
            &own,
            x,
            baseline,
            own.width(),
            Alignment::Leading,
            font.color,
        );
    }

    /// `middle` is that of the number, and the sign hangs beside it.
    fn degrees(&self, words: &str, font: Font, middle: f64, baseline: f64) {
        let number = self.paragraph(words.trim_end_matches('°'), font, 1, WIDE);
        let x = middle - number.width() / 2.;
        self.say(words, font, (x, baseline), Alignment::Leading);
    }

    fn symbol(&self, own: Glyph, middle: (f64, f64), side: f64) {
        let layer = Layer::new();
        layer.set_frame(rect(middle.0 - side / 2., middle.1 - side / 2., side, side));
        glyph::set(&layer, own, 1.8, side, INK, self.scale);
        self.layer.add_sublayer(&layer);
    }

    fn weather(&self, own: &Forecast, shown: &Shown) {
        let right = WIDE - 19.;
        let degrees = |own| weather::degrees(own, shown.fahrenheit);
        let title = text(15.2, BOLD, INK);
        let small = text(13.3, MEDIUM, INK);
        let sky = own.sky.title(own.is_day);
        let words = self.paragraph(sky, small, 1, 180.);
        let city = self.paragraph(&own.place.name, title, 1, right - 60.);
        self.put(&city, 18., 29., WIDE, Alignment::Leading, INK);
        let large = Font {
            name: "Glass Display",
            ..text(45., FontWeight::LIGHT, INK)
        };
        self.say(
            &degrees(own.temperature),
            large,
            (17.2, 71.4),
            Alignment::Leading,
        );
        self.symbol(sign(own.sky, own.is_day), (right - 9., 25.), 24.);
        let x = right - words.width();
        self.put(&words, x, 51.3, words.width(), Alignment::Leading, INK);
        let range = format!("H:{} L:{}", degrees(own.high), degrees(own.low));
        self.say(&range, small, (right, 71.), Alignment::Trailing);
        self.hours(&own.hours, right, shown);
    }

    /// There is as much room between any two of them.
    fn hours(&self, hours: &[Hour], right: f64, shown: &Shown) {
        let font = text(11.3, BOLD, DIM);
        let label = |own: &Hour| {
            let words = weather::hour_label(own.label_hour, shown.hour24);
            // A thin space, as on the Mac.
            let words = words
                .replace("AM", "\u{2009}AM")
                .replace("PM", "\u{2009}PM");
            self.paragraph(&words, font, 1, WIDE)
        };
        let labels: Vec<_> = hours.iter().map(label).collect();
        // A picture is wider than the hour on a clock of 24.
        let wide = |own: &Paragraph| own.width().max(20.);
        let all: f64 = labels.iter().map(wide).sum();
        let gap = (right - 18. - all) / (hours.len().max(2) - 1) as f64;
        let mut x = 18.;
        for (hour, words) in hours.iter().zip(&labels) {
            let wide = wide(words);
            let middle = x + wide / 2.;
            self.put(words, x, 95.4, wide, Alignment::Center, DIM);
            self.symbol(sign(hour.sky, hour.is_day), (middle, 114.4), 25.5);
            let warm = weather::degrees(hour.temperature, shown.fahrenheit);
            self.degrees(&warm, text(13.2, BOLD, INK), middle, 146.7);
            x += wide + gap;
        }
    }

    fn no_weather(&self, status: Status) {
        let words = match status {
            Status::Off => "Choose a city in Finder > Appearance…",
            Status::Loading => "Loading…",
            Status::Ready | Status::Offline => "No connection",
        };
        self.say(
            "Weather",
            text(15.2, BOLD, INK),
            (18., 29.),
            Alignment::Leading,
        );
        self.symbol(glyph::CLOUD_SUN, (WIDE / 2., 78.), 44.);
        self.say(
            words,
            text(12., MEDIUM, DIM),
            (WIDE / 2., 128.),
            Alignment::Center,
        );
    }

    fn clock(&self, time: LocalTime) {
        let side = (SMALL * self.scale).round() as u32;
        let layer = Layer::new();
        layer.set_frame(self.place);
        if let Some(data) = face(time, side) {
            layer.set_contents(Contents::Image {
                data: Rc::new(data),
                tint: None,
            });
        }
        for hour in 1..=12 {
            let (x, y) = around(f64::from(hour) * 30., 50.6);
            // A digit is 0.727 of the size high.
            let baseline = y + 15.4 * 0.727 / 2.;
            let font = text(15.4, MEDIUM, INK);
            self.say(&hour.to_string(), font, (x, baseline), Alignment::Center);
        }
        self.layer.add_sublayer(&layer);
    }

    fn month(&self, time: LocalTime, first: FirstDay) {
        let own = Month::new(time.year, time.month, first);
        let middle = |column: usize| 81. + 19.7 * (column as f64 - 3.);
        let font = text(9.9, MEDIUM, INK);
        let title = text(9.9, MEDIUM, rgba(1., 1., 1., 0.75));
        self.say(own.title, title, (17.7, 29.4), Alignment::Leading);
        let ink = |column: usize| match own.weekend[column] {
            true => Font { color: DIM, ..font },
            false => font,
        };
        for (column, day) in own.weekdays.iter().enumerate() {
            self.say(day, ink(column), (middle(column), 48.2), Alignment::Center);
        }
        let step = 74.4 / (own.weeks.len().max(5) - 1) as f64;
        for (row, week) in own.weeks.iter().enumerate() {
            let baseline = 67.4 + step * row as f64;
            for (column, day) in week.iter().enumerate() {
                let Some(day) = day else { continue };
                let (x, mut font) = (middle(column), ink(column));
                if *day == time.day {
                    let round = Layer::new();
                    let radius = 9.1_f64.min(step * 0.55);
                    let y = baseline - 9.9 * 0.727 / 2.;
                    round.set_frame(rect(x - radius, y - radius, 2. * radius, 2. * radius));
                    round.set_corner_radius(radius);
                    round.set_background(INK);
                    self.layer.add_sublayer(&round);
                    (font.color, font.weight) = (rgba(0., 0., 0., 0.85), BOLD);
                }
                self.say(&day.to_string(), font, (x, baseline), Alignment::Center);
            }
        }
    }
}

fn sign(sky: Sky, day: bool) -> Glyph {
    match sky {
        Sky::Clear if day => glyph::SUN,
        Sky::Clear => glyph::MOON,
        Sky::PartlyCloudy if day => glyph::CLOUD_SUN,
        Sky::PartlyCloudy => glyph::CLOUD_MOON,
        Sky::Cloudy => glyph::CLOUD,
        Sky::Fog => glyph::FOG,
        Sky::Drizzle => glyph::DRIZZLE,
        Sky::Rain => glyph::RAIN,
        Sky::Snow => glyph::SNOW,
        Sky::Thunder => glyph::STORM,
    }
}

/// So far from the middle of the clock, at an angle from its top.
fn around(angle: f64, far: f64) -> (f64, f64) {
    let (x, y) = angle.to_radians().sin_cos();
    (SMALL / 2. + x * far, SMALL / 2. - y * far)
}

/// The lines around the clock and its hands.
fn face(time: LocalTime, side: u32) -> Option<ImageData> {
    let mut svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{SMALL}" height="{SMALL}" stroke="#fff" fill="none">"##
    );
    let mut line = |angle: f64, (from, to): (f64, f64), wide: f64, how: &str| {
        let ((a, b), (c, d)) = (around(angle, from), around(angle, to));
        let _ = write!(
            svg,
            r#"<path d="M{a} {b}L{c} {d}" stroke-width="{wide}" {how}/>"#
        );
    };
    for minute in 0..60 {
        let (wide, how) = match minute % 5 {
            0 => (1.6, r#"stroke-opacity="0.85""#),
            _ => (1.1, r#"stroke-opacity="0.28""#),
        };
        line(f64::from(minute) * 6., (62., 67.), wide, how);
    }
    let (hour, minute) = month::hand_angles(time.hour, time.minute);
    svg.push_str(r#"<g opacity="0.86" stroke-linecap="round">"#);
    for (angle, far) in [(hour, 39.4), (minute, 64.)] {
        for (from, to, wide) in [(4.2, 10., 2.2), (11., far - 2.6, 5.2)] {
            let ((a, b), (c, d)) = (around(angle.into(), from), around(angle.into(), to));
            let _ = write!(svg, r#"<path d="M{a} {b}L{c} {d}" stroke-width="{wide}"/>"#);
        }
    }
    let middle = SMALL / 2.;
    let _ = write!(
        svg,
        r#"<circle cx="{middle}" cy="{middle}" r="2.7" stroke-width="2.3"/></g></svg>"#
    );
    let tree = resvg::usvg::Tree::from_str(&svg, &Default::default(), &Default::default()).ok()?;
    let mut onto = tiny_skia::Pixmap::new(side, side)?;
    let scale = side as f32 / SMALL as f32;
    let how = tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, how, &mut onto.as_mut());
    // White has the same bytes in any order.
    Some(ImageData {
        width: side,
        height: side,
        pixels: onto.take(),
    })
}

impl Render for WidgetsView {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.stale) {
            self.draw(window);
        }
        let (root, below) = (self.root.clone(), self.below.clone());
        let scenery = self.scenery.clone();
        canvas(
            |_, _, _| {},
            move |bounds, (), window, _| {
                if let Some(below) = below {
                    uiui_render::set_below(Some(below), window);
                }
                if let Some(scenery) = scenery {
                    uiui_render::paint(&scenery, bounds.origin, bounds, window);
                }
                uiui_render::paint(&root, bounds.origin, bounds, window);
            },
        )
        .size_full()
    }
}

#[cfg(test)]
mod film;
