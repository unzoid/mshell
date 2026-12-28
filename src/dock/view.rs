//! Draws the Dock. What is in it, and where the pointer is, it is told by [`super::Dock`].
use super::{
    geometry::{self, Lens, Metrics, Row},
    glass::{self, Bubble, Platter, Tail},
    motion::{self, Hops, Way},
};
use crate::overlay::StageBelow;
use gpui::{Context, IntoElement, Render, SharedString, Styled as _, Window, canvas};
use std::{rc::Rc, time::Instant};
use tiny_skia::Pixmap;
use uiui::text::{Alignment, Paragraph, TextStyle};
use uiui_render::{
    color::{Color, rgba},
    geometry::{Rect, point, rect},
    layer::{CompositingMode, Contents, CornerCurve, ImageData, Layer, Shadow, ShadowPlacement},
};

/// From the bottom of the glass to the end of the screen.
pub const BELOW: f64 = 5.;
/// A name has this much room above the Dock.
const LABEL_HIGH: f64 = 26.;
const LABEL_PAD: f64 = 14.;
const LABEL_TEXT: f64 = 13.57;
/// Between the tip of a tail and what it points to.
pub const TIP: f64 = 3.;
const LABEL_TAIL: Tail = Tail {
    high: 6.,
    tip: 2.6,
    soft: 14.,
};

/// The same picture twice: as large as it is at rest, and for when it is magnified. The first is
/// drawn pixel for pixel.
pub struct Art {
    pub small: Rc<ImageData>,
    pub large: Option<Rc<ImageData>>,
}

impl Art {
    pub fn new(small: &Pixmap, large: Option<&Pixmap>) -> Rc<Self> {
        Rc::new(Self {
            small: image(small),
            large: large.map(image),
        })
    }

    fn at(&self, scale: f64) -> &Rc<ImageData> {
        match &self.large {
            Some(large) if scale > 1.001 => large,
            _ => &self.small,
        }
    }
}

pub fn image(own: &Pixmap) -> Rc<ImageData> {
    let mut pixels = own.data().to_vec();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Rc::new(ImageData {
        width: own.width(),
        height: own.height(),
        pixels,
    })
}

/// What tells one thing in the Dock from all others.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    App(String),
    Line,
    Window(isize),
    Trash,
}

#[derive(Clone)]
pub enum Kind {
    /// Its art is a rounded square, or else a picture with an outline of its own.
    App {
        squared: bool,
    },
    Line,
    /// A window that was minimised, how wide and high it was, and the icon of its app. Nothing of
    /// it is there while it still is on its way.
    Window {
        size: (f64, f64),
        badge: Option<Rc<Art>>,
        flies: bool,
    },
}

impl Kind {
    fn is_squared(&self) -> bool {
        matches!(self, Self::App { squared: true })
    }
}

#[derive(Clone)]
pub struct Face {
    pub key: Key,
    pub name: SharedString,
    pub art: Option<Rc<Art>>,
    pub kind: Kind,
    /// It has a dot below it.
    pub runs: bool,
}

struct Tile {
    face: Face,
    /// 1 when it has all of its room.
    room: Way,
    leaves: bool,
    /// How far it still is from its place.
    slide: Way,
    /// How much of its dot is seen.
    dot: Way,
    hops: Option<(Hops, Instant)>,
    /// When it is on the ground again, and stays there.
    lands: Option<Instant>,
    layers: Layers,
}

struct Layers {
    all: Layer,
    art: Layer,
    shade: Layer,
    badge: Layer,
    dot: Layer,
    /// Which picture the layer has.
    drawn: Option<usize>,
}

impl Layers {
    fn new() -> Self {
        let layers = Self {
            all: Layer::new(),
            art: Layer::new(),
            shade: Layer::new(),
            badge: Layer::new(),
            dot: Layer::new(),
            drawn: None,
        };
        for own in [&layers.dot, &layers.art, &layers.shade, &layers.badge] {
            layers.all.add_sublayer(own);
        }
        layers.badge.set_hidden(true);
        layers
    }
}

struct Label {
    bubble: Bubble,
    text: Layer,
    all: Layer,
    seen: Way,
    shown: Option<(Key, SharedString)>,
    wide: f64,
}

/// Where things ended up, in points of the window.
pub struct Laid {
    pub platter: Rect,
    /// The top of the highest icon that is magnified.
    pub top: f64,
    /// The pictures of windows, and how much of each is seen.
    pub windows: Vec<(isize, Rect, f64)>,
}

pub struct DockView {
    below: Option<Rc<StageBelow>>,
    /// Something to lie on, where there is no desktop.
    pub scenery: Option<Layer>,
    metrics: Metrics,
    scale: f64,
    tiles: Vec<Tile>,
    platter: Platter,
    label: Label,
    root: Layer,
    row: Layer,
    lens: Way,
    pointer: Option<f64>,
    /// On its way to a place that isn't the pointer of the user.
    glides: Option<Way>,
    hot: Option<Key>,
    pressed: Option<Key>,
    quiet: bool,
    /// How much of the Dock is out of the screen.
    away: Way,
    /// What the pointer carries, so that only its room is left.
    carried: Option<Key>,
    laid: Row,
    /// What stays where it is while the rest makes room, and how much it does.
    fixed: Option<(Key, Way)>,
    /// Hears where everything is, with every frame.
    pub hears: Option<Hears>,
}

type Hears = Rc<dyn Fn(&Laid)>;

impl DockView {
    pub fn new(below: Option<Rc<StageBelow>>, metrics: Metrics, scale: f64) -> Self {
        let root = Layer::new();
        let platter = Platter::new(scale);
        let row = Layer::new();
        let label = Label {
            bubble: Bubble::new(scale),
            text: Layer::new(),
            all: Layer::new(),
            seen: Way::at(0.),
            shown: None,
            wide: 0.,
        };
        label.all.add_sublayer(label.bubble.layer());
        label.all.add_sublayer(&label.text);
        for own in [platter.layer(), &row, &label.all] {
            root.add_sublayer(own);
        }
        Self {
            below,
            scenery: None,
            metrics,
            scale,
            tiles: Vec::new(),
            platter,
            label,
            root,
            row,
            lens: Way::at(0.),
            pointer: None,
            glides: None,
            hot: None,
            pressed: None,
            quiet: false,
            away: Way::at(0.),
            carried: None,
            laid: Row::default(),
            fixed: None,
            hears: None,
        }
    }

    pub fn set_metrics(&mut self, metrics: Metrics, scale: f64) {
        (self.metrics, self.scale) = (metrics, scale);
    }

    /// Takes over what there is now. What is new makes room for itself, and what is gone leaves,
    /// unless there was nothing before.
    pub fn show(&mut self, faces: Vec<Face>, now: Instant) {
        let first = self.tiles.is_empty();
        let before = self.middles(now);
        let mut old = std::mem::take(&mut self.tiles);
        for face in faces {
            let known = old.iter().position(|own| own.face.key == face.key);
            if let Some(at) = known {
                // What leaves before it stays before it.
                let gone = old.drain(..at).collect::<Vec<_>>();
                let (gone, later): (Vec<_>, Vec<_>) = gone.into_iter().partition(|own| own.leaves);
                self.tiles.extend(gone);
                let mut own = old.remove(0);
                old.splice(0..0, later);
                own.take(face, now);
                self.tiles.push(own);
            } else {
                let own = Tile::new(face, !first, now);
                self.row.add_sublayer(&own.layers.all);
                self.tiles.push(own);
            }
        }
        for mut own in old {
            own.leave(now);
            self.tiles.push(own);
        }
        if first {
            return;
        }
        // What changed places with others goes to its new one from where it is.
        for (key, middle) in self.middles(now) {
            let from = before.iter().find(|own| own.0 == key).map(|own| own.1);
            let own = self.tiles.iter_mut().find(|own| own.face.key == key);
            if let (Some(from), Some(own)) = (from, own)
                && (from - middle).abs() > self.metrics.cell() / 4.
            {
                own.slide = Way::start(from - middle, 0., motion::SLIDES, now);
            }
        }
    }

    fn middles(&self, now: Instant) -> Vec<(Key, f64)> {
        let row = geometry::row(&self.widths(now), self.metrics, None);
        let at = |(own, place): (&Tile, &geometry::Place)| {
            (own.face.key.clone(), place.middle + own.slide.value(now))
        };
        self.tiles.iter().zip(&row.places).map(at).collect()
    }

    fn widths(&self, now: Instant) -> Vec<f64> {
        let wide = |own: &Tile| match own.face.kind {
            Kind::Line => self.metrics.line(),
            _ => self.metrics.cell(),
        };
        let all = self.tiles.iter();
        all.map(|own| wide(own) * own.room.value(now)).collect()
    }

    /// Where the pointer is, from the middle of the Dock.
    pub fn point(&mut self, x: Option<f64>, now: Instant) {
        let to = f64::from(u8::from(x.is_some()));
        if self.lens.to() != to {
            let left = (to - self.lens.value(now)) * (self.metrics.large - self.metrics.tile);
            self.lens.go(to, motion::magnifies(left), now);
        }
        self.pointer = x.or(self.pointer);
        if x.is_some() {
            self.glides = None;
        }
        let hot = x.and_then(|x| self.at(x, now)).map(|own| own.0);
        self.hot = hot.filter(|own| *own != Key::Line);
        // A name is there at once. Between two things it is gone at once, and it only fades when
        // the pointer leaves.
        if self.hot.is_some() && !self.quiet {
            self.label.seen = Way::at(1.);
        } else if x.is_some() || self.quiet {
            self.label.seen = Way::at(0.);
        } else {
            self.label.seen.go(0., motion::NAME_LEAVES, now);
        }
    }

    /// Magnifies at `x` without a pointer there.
    pub fn show_at(&mut self, x: f64, now: Instant) {
        let mut glides = self.glides.take();
        let from = glides
            .as_ref()
            .map(|own| own.value(now))
            .or(self.pointer)
            .filter(|_| self.lens.value(now) > 0.);
        self.point(Some(x), now);
        if glides.as_ref().is_none_or(|own| own.to() != x) {
            glides = Some(Way::start(from.unwrap_or(x), x, motion::SLIDES, now));
        }
        self.glides = glides;
    }

    /// The middle of the first thing and of the last one, without magnification.
    pub fn ends(&self, now: Instant) -> (f64, f64) {
        let row = geometry::row(&self.widths(now), self.metrics, None);
        let half = self.metrics.pad() + self.metrics.cell() / 2.;
        (row.left + half, row.right - half)
    }

    /// What is at `x`, and where the middle of that is.
    pub fn at(&self, x: f64, now: Instant) -> Option<(Key, f64)> {
        let at = self.laid.at(x, &self.widths(now), self.metrics)?;
        let own = self.tiles.get(at)?;
        (!own.leaves).then(|| (own.face.key.clone(), self.laid.places[at].middle))
    }

    /// The middle of something, and how large its icon is.
    pub fn place(&self, key: &Key) -> Option<(f64, f64)> {
        let at = self.tiles.iter().position(|own| own.face.key == *key)?;
        let own = self.laid.places.get(at)?;
        Some((own.middle, self.metrics.art() * own.scale))
    }

    /// The middle of something once nothing moves any more.
    pub fn rests(&self, key: &Key, now: Instant) -> Option<f64> {
        let row = geometry::row(&self.widths(now), self.metrics, None);
        let at = self.tiles.iter().position(|own| own.face.key == *key)?;
        row.places.get(at).map(|own| own.middle)
    }

    /// The window that was here is on its way to where it was before.
    pub fn empty(&mut self, key: &Key) {
        let own = self.tiles.iter_mut().find(|own| own.face.key == *key);
        if let Some(Kind::Window { flies, .. }) = own.map(|own| &mut own.face.kind) {
            *flies = true;
        }
    }

    pub fn press(&mut self, key: Option<Key>) {
        self.pressed = key;
    }

    /// While a menu is open there are no names.
    pub fn set_quiet(&mut self, quiet: bool) {
        self.quiet = quiet;
        if quiet {
            self.label.seen = Way::at(0.);
        }
    }

    /// Out of the screen, or back.
    pub fn set_away(&mut self, away: bool, now: Instant) {
        self.away.go(f64::from(u8::from(away)), motion::HIDES, now);
    }

    /// A menu that points to `key` would else point to something else once the Dock magnifies.
    pub fn fix(&mut self, key: Option<Key>, now: Instant) {
        match (key, &mut self.fixed) {
            (Some(key), _) => self.fixed = Some((key, Way::at(1.))),
            (None, Some((_, much))) => much.go(0., motion::magnifies(self.metrics.large), now),
            (None, None) => (),
        }
    }

    pub fn carry(&mut self, key: Option<Key>) {
        self.carried = key;
    }

    pub fn hop(&mut self, key: &Key, hops: Option<Hops>, now: Instant) {
        if let Some(own) = self.tiles.iter_mut().find(|own| own.face.key == *key) {
            match (hops, own.hops) {
                (Some(hops), Some((before, _))) if hops == before => own.lands = None,
                (Some(hops), _) => (own.hops, own.lands) = (Some((hops, now)), None),
                (None, Some((hops, since))) => {
                    own.lands = Some(since + hops.lands(now.saturating_duration_since(since)));
                }
                (None, None) => (),
            }
        }
    }

    /// Lets go of what has left, and returns whether something is still on its way.
    fn step(&mut self, now: Instant) -> bool {
        if self
            .fixed
            .as_ref()
            .is_some_and(|own| own.1.value(now) <= 0.)
        {
            self.fixed = None;
        }
        let fixed = self.fixed.as_ref().is_some_and(|own| own.1.moves(now));
        let glides = self.glides.as_ref().is_some_and(|own| own.moves(now));
        let mut moves = glides
            || fixed
            || self.lens.moves(now)
            || self.label.seen.moves(now)
            || self.away.moves(now);
        self.tiles.retain_mut(|own| {
            if own.lands.is_some_and(|lands| now >= lands) {
                (own.hops, own.lands) = (None, None);
            }
            let on_its_way = own.room.moves(now);
            moves |= on_its_way || own.slide.moves(now) || own.dot.moves(now) || own.hops.is_some();
            let gone = own.leaves && !on_its_way;
            if gone {
                own.layers.all.remove_from_superlayer();
            }
            !gone
        });
        moves
    }

    /// `view` is the size of the window.
    fn lay(&mut self, now: Instant, view: (f64, f64), window: &mut Window) {
        let widths = self.widths(now);
        let strength = self.lens.value(now);
        let magnifies = self.metrics.large > self.metrics.tile;
        let lens = self
            .glides
            .as_ref()
            .map(|own| own.value(now))
            .or(self.pointer)
            .filter(|_| magnifies && strength > 0.)
            .map(|at| Lens { at, strength });
        self.laid = geometry::row(&widths, self.metrics, lens);
        if let Some((key, much)) = &self.fixed
            && let Some(at) = self.tiles.iter().position(|own| own.face.key == *key)
        {
            let rests = geometry::row(&widths, self.metrics, None).places[at].middle;
            let more = (rests - self.laid.places[at].middle) * much.value(now);
            self.laid.shift(more);
        }
        let high = self.metrics.high();
        let away = self.away.value(now) * (high + BELOW);
        let (middle, bottom) = (view.0 / 2., view.1 - BELOW + away);
        let whole = |v: f64| (v * self.scale).round() / self.scale;
        let (left, right) = (
            whole(middle + self.laid.left),
            whole(middle + self.laid.right),
        );
        let place = rect(left, whole(bottom - high), right - left, whole(high));
        self.platter.set(place, self.metrics, self.scale);
        let on = On {
            middle,
            platter: place,
            metrics: self.metrics,
            scale: self.scale,
            now,
        };
        let mut windows = Vec::new();
        for (own, at) in self.tiles.iter_mut().zip(&self.laid.places) {
            let pressed = self.pressed.as_ref() == Some(&own.face.key);
            let carried = self.carried.as_ref() == Some(&own.face.key);
            own.layers.all.set_hidden(carried);
            windows.extend(own.lay(*at, pressed, &on));
        }
        self.lay_label(middle, place, now, window);
        if let Some(hears) = &self.hears {
            let all = self.laid.places.iter().map(|own| own.scale);
            let icon = self.metrics.under() + self.metrics.art() * all.fold(1., f64::max);
            hears(&Laid {
                platter: place,
                top: place.min_y().min(place.max_y() - icon),
                windows,
            });
        }
    }

    fn lay_label(&mut self, middle: f64, platter: Rect, now: Instant, window: &mut Window) {
        let label = &mut self.label;
        let seen = label.seen.value(now);
        label.all.set_hidden(seen <= 0.);
        label.all.set_opacity(seen);
        if let Some(hot) = &self.hot
            && let Some(own) = self.tiles.iter().find(|own| own.face.key == *hot)
            && label.shown.as_ref() != Some(&(hot.clone(), own.face.name.clone()))
        {
            let style = TextStyle {
                tracking: 0.0215,
                ..TextStyle::new(LABEL_TEXT, 18.)
            };
            let font = gpui::font("Glass Text");
            let text = Paragraph::with_font(&own.face.name, font, style, 600., 1, window);
            label.wide = text.width();
            // The capitals are in the middle, which is what a Mac does.
            let baseline = LABEL_HIGH / 2. + LABEL_TEXT * 0.727 / 2.;
            let glyphs = text.glyphs(0., baseline, label.wide, Alignment::Leading);
            label.text.set_contents(Contents::Text {
                glyphs: glyphs.into(),
                color: rgba(1., 1., 1., 0.92),
                fineness: 1,
            });
            label.shown = Some((hot.clone(), own.face.name.clone()));
        }
        let Some((key, _)) = &label.shown else { return };
        let Some(at) = self.tiles.iter().position(|own| own.face.key == *key) else {
            return;
        };
        let own = self.laid.places[at];
        let x = middle + own.middle;
        let over = (own.scale - 1.) * self.metrics.art();
        let wide = label.wide + 2. * LABEL_PAD;
        let top = platter.min_y() - over - TIP - LABEL_TAIL.high - LABEL_HIGH;
        let on = |v: f64| (v * self.scale).round() / self.scale;
        let place = rect(on(x - wide / 2.), on(top), wide, LABEL_HIGH);
        let material = glass::label(place, self.scale);
        label.bubble.set(
            (place, LABEL_HIGH / 2.),
            Some((x, LABEL_TAIL)),
            material,
            self.scale,
        );
        let text = rect(
            place.min_x() + LABEL_PAD,
            place.min_y(),
            label.wide,
            LABEL_HIGH,
        );
        label.text.set_frame(text);
    }
}

/// What a tile is laid out on.
struct On {
    /// The middle of the Dock in the window.
    middle: f64,
    platter: Rect,
    metrics: Metrics,
    scale: f64,
    now: Instant,
}

impl On {
    /// The nearest place that begins with a pixel.
    fn pixel(&self, own: f64) -> f64 {
        (own * self.scale).round() / self.scale
    }
}

impl Tile {
    fn new(face: Face, comes: bool, now: Instant) -> Self {
        let is_app = matches!(face.kind, Kind::App { .. });
        let room = match comes {
            // A window comes with an animation of its own, and only has to get room.
            true if is_app => Way::start(0.1, 1., motion::COMES, now),
            true => Way::start(0., 1., motion::LEAVES, now),
            false => Way::at(1.),
        };
        let runs = f64::from(u8::from(face.runs));
        Self {
            face,
            room,
            leaves: false,
            slide: Way::at(0.),
            dot: Way::at(runs),
            hops: None,
            lands: None,
            layers: Layers::new(),
        }
    }

    fn take(&mut self, face: Face, now: Instant) {
        if self.leaves {
            self.leaves = false;
            self.room.go(1., motion::COMES, now);
        }
        if face.runs != self.face.runs {
            match face.runs {
                true => self.dot.go(1., motion::DOT, now),
                false => self.dot = Way::at(0.),
            }
        }
        self.face = face;
        self.layers.drawn = None;
    }

    fn leave(&mut self, now: Instant) {
        if !self.leaves {
            self.leaves = true;
            self.room.go(0., motion::LEAVES, now);
        }
    }

    /// Returns where the picture of a window is, if it is one.
    fn lay(&mut self, at: geometry::Place, pressed: bool, on: &On) -> Option<(isize, Rect, f64)> {
        let (metrics, platter, now) = (on.metrics, on.platter, on.now);
        let x = on.middle + at.middle + self.slide.value(now);
        let layers = &mut self.layers;
        if let Kind::Line = self.face.kind {
            let high = metrics.line_high();
            let place = rect(
                on.pixel(x - 0.5),
                on.pixel(platter.center().y - high / 2.),
                on.pixel(1.).max(1. / on.scale),
                on.pixel(high),
            );
            glass::lightens(&layers.art, 65.);
            layers.art.set_frame(place);
            return None;
        }
        let room = self.room.value(now);
        let seen = match self.leaves {
            true => room,
            false => ((room - 0.1) / 0.9).clamp(0., 1.),
        };
        layers.art.set_opacity(seen);
        let rest = on.pixel(metrics.art());
        let side = rest * at.scale * room;
        let up = self.hops.map_or(0., |(hops, since)| {
            hops.high(now.saturating_duration_since(since), metrics.tile, room)
        });
        let floor = platter.max_y() - on.pixel(metrics.under());
        // At rest every pixel of the art has one of its own.
        let still = (side - rest).abs() < 1e-6;
        let snap = |v: f64| if still { on.pixel(v) } else { v };
        let place = rect(snap(x - side / 2.), snap(floor - side) - up, side, side);
        if let Some(art) = &self.face.art {
            let picture = art.at(at.scale);
            let id = Rc::as_ptr(picture) as usize;
            if layers.drawn != Some(id) {
                layers.drawn = Some(id);
                layers.art.set_contents(Contents::Image {
                    data: picture.clone(),
                    tint: None,
                });
                // A sign of clear glass covers nothing, so a square is shaded as a whole.
                if self.face.kind.is_squared() {
                    layers.shade.set_background(Color::BLACK);
                    layers.shade.set_corner_curve(CornerCurve::Continuous);
                } else {
                    layers.shade.set_contents(Contents::Image {
                        data: picture.clone(),
                        tint: Some(Color::BLACK),
                    });
                }
            }
            layers.art.set_frame(place);
            layers.shade.set_frame(place);
        }
        if self.face.kind.is_squared() {
            layers.art.set_corner_radius(side * ROUND);
            layers.shade.set_corner_radius(side * ROUND);
            layers.art.set_corner_curve(CornerCurve::Continuous);
            layers.art.set_shadow(shadow(at.scale));
        }
        let mut window = None;
        if let Kind::Window { size, badge, flies } = &self.face.kind {
            // What flies goes to where it will be, and not to how small it is right now.
            let part = if *flies { at.scale } else { at.scale * room };
            let fit = metrics.part(60.) * part / size.0.max(size.1).max(1.);
            let (w, h) = (size.0 * fit, size.1 * fit);
            let middle = floor - rest * at.scale / 2.;
            let place = rect(on.pixel(x - w / 2.), on.pixel(middle - h / 2.), w, h);
            layers.art.set_frame(place);
            layers.art.set_background(Color::BLACK);
            layers
                .art
                .set_compositing_mode(CompositingMode::DestinationOut);
            // It has the lower right corner of the square that the window was fitted into.
            let small = metrics.part(20.) * part;
            let corner = metrics.part(29.) * part;
            layers.badge.set_frame(rect(
                x + corner - small,
                middle + corner - small,
                small,
                small,
            ));
            layers.badge.set_corner_radius(small * ROUND);
            layers.badge.set_corner_curve(CornerCurve::Continuous);
            layers.badge.set_shadow(shadow(at.scale));
            if let Some(badge) = badge {
                layers.badge.set_contents(Contents::Image {
                    data: badge.small.clone(),
                    tint: None,
                });
            }
            layers.art.set_hidden(*flies);
            layers.badge.set_hidden(*flies);
            layers.badge.set_opacity(seen);
            if let Key::Window(hwnd) = self.face.key {
                window = Some((hwnd, place, if *flies { 0. } else { seen }));
            }
        }
        let dark = if pressed { motion::PRESSED } else { 0. };
        layers.shade.set_hidden(!pressed);
        layers.shade.set_opacity(dark);
        let dot = metrics.dot();
        let y = platter.max_y() - metrics.part(6.);
        let shown = self.dot.value(now) * seen;
        layers.dot.set_hidden(shown <= 0.);
        layers.dot.set_opacity(shown);
        glass::lightens(&layers.dot, 124.);
        layers.dot.set_corner_radius(dot / 2.);
        layers
            .dot
            .set_frame(rect(x - dot / 2., y - dot / 2., dot, dot));
        window
    }
}

/// Under an icon.
fn shadow(scale: f64) -> Shadow {
    Shadow {
        color: Color::BLACK,
        opacity: 0.2,
        radius: 2. * scale,
        offset: point(0., scale),
        placement: ShadowPlacement::Around,
    }
}

/// The corner of an icon, in parts of its side.
const ROUND: f64 = 266.24 / 1024.;

impl Render for DockView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = cx.background_executor().now();
        if self.step(now) {
            window.request_animation_frame();
        }
        let view = window.viewport_size();
        let view = (f32::from(view.width).into(), f32::from(view.height).into());
        self.lay(now, view, window);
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
