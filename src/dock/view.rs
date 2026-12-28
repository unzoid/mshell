//! Draws the Dock. What is in it, and where the pointer is, it is told by [`super::Dock`].
use super::{
    geometry::{self, Lens, Metrics, Row},
    glass::{self, Bubble, Platter, Tail},
    motion::{self, Hops},
};
use crate::overlay::StageBelow;
use gpui::{Context, IntoElement, Render, SharedString, Styled as _, Window, canvas};
use std::{rc::Rc, time::Instant};
use tiny_skia::Pixmap;
use uiui::{
    animation::{Animated, Spring},
    text::{Alignment, Paragraph, TextStyle},
};
use uiui_render::{
    color::{Color, rgba},
    geometry::{Rect, point, rect},
    layer::{CompositingMode, Contents, CornerCurve, ImageData, Layer, Shadow, ShadowPlacement},
};

/// From the bottom of the glass to the end of the screen.
pub const BELOW: f64 = 3.;
/// A name has this much room above the Dock.
const LABEL_HIGH: f64 = 26.;
const LABEL_PAD: f64 = 14.;
const LABEL_TEXT: f64 = 13.57;
/// Between the tip of a tail and what it points to.
pub const TIP: f64 = 3.;
const LABEL_TAIL: Tail = Tail {
    high: 6.5,
    tip: 1.8,
    soft: 6.,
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
    App { squared: bool },
    Line,
    /// A window that was minimised, how wide and high it was, and the icon of its app.
    Window { size: (f64, f64), badge: Rc<Art> },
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
    room: Animated,
    /// How far it still is from its place.
    slide: Animated,
    shade: Animated,
    hops: Option<(Hops, Instant)>,
    /// It ends with the hop that it is in.
    lands: bool,
    layers: Layers,
}

struct Layers {
    all: Layer,
    art: Layer,
    shade: Layer,
    badge: Layer,
    dot: Layer,
    drawn: Option<(usize, usize)>,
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
    seen: Animated,
    shown: Option<(Key, SharedString)>,
    wide: f64,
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
    lens: Animated,
    pointer: Option<f64>,
    hot: Option<Key>,
    pressed: Option<Key>,
    quiet: bool,
    laid: Row,
    last: Option<Instant>,
}

impl DockView {
    pub fn new(below: Option<Rc<StageBelow>>, metrics: Metrics, scale: f64) -> Self {
        let root = Layer::new();
        let platter = Platter::new(scale);
        let row = Layer::new();
        let label = Label {
            bubble: Bubble::new(scale),
            text: Layer::new(),
            all: Layer::new(),
            seen: Animated::at(0.),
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
            lens: Animated::at(0.),
            pointer: None,
            hot: None,
            pressed: None,
            quiet: false,
            laid: Row::default(),
            last: None,
        }
    }

    pub fn set_metrics(&mut self, metrics: Metrics, scale: f64) {
        (self.metrics, self.scale) = (metrics, scale);
    }

    /// Takes over what there is now. What is new makes room for itself, and what is gone leaves,
    /// unless there was nothing before.
    pub fn show(&mut self, faces: Vec<Face>) {
        let first = self.tiles.is_empty();
        let before: Vec<(Key, f64)> = self.middles();
        let mut old = std::mem::take(&mut self.tiles);
        for face in faces {
            let known = old.iter().position(|own| own.face.key == face.key);
            // What left before it stays before it.
            if let Some(at) = known {
                self.tiles.extend(old.drain(..at).map(Tile::leave));
                let mut own = old.remove(0);
                own.face = face;
                own.room.target = 1.;
                own.layers.drawn = None;
                self.tiles.push(own);
            } else {
                let own = Tile {
                    face,
                    room: Animated {
                        target: 1.,
                        ..Animated::at(if first { 1. } else { 0. })
                    },
                    slide: Animated::at(0.),
                    shade: Animated::at(0.),
                    hops: None,
                    lands: false,
                    layers: Layers::new(),
                };
                self.row.add_sublayer(&own.layers.all);
                self.tiles.push(own);
            }
        }
        self.tiles.extend(old.into_iter().map(Tile::leave));
        // What changed places with others goes to its new one from where it is.
        if !first {
            for (key, middle) in self.middles() {
                let Some((_, from)) = before.iter().find(|own| own.0 == key) else {
                    continue;
                };
                let own = self.tiles.iter_mut().find(|own| own.face.key == key);
                if let Some(own) = own
                    && (from - middle).abs() > 0.01
                {
                    own.slide.value += from - middle;
                }
            }
        }
    }

    fn middles(&self) -> Vec<(Key, f64)> {
        let row = geometry::row(&self.widths(), self.metrics, None);
        let keys = self.tiles.iter().map(|own| own.face.key.clone());
        keys.zip(row.places.iter().map(|own| own.middle)).collect()
    }

    fn widths(&self) -> Vec<f64> {
        let wide = |own: &Tile| match own.face.kind {
            Kind::Line => self.metrics.line(),
            _ => self.metrics.cell(),
        };
        let part = |own: &Tile| own.room.value.clamp(0., 1.);
        self.tiles.iter().map(|own| wide(own) * part(own)).collect()
    }

    /// Where the pointer is, from the middle of the Dock.
    pub fn point(&mut self, x: Option<f64>) {
        if x.is_some() {
            self.pointer = x;
        }
        self.lens.target = if x.is_some() { 1. } else { 0. };
        self.hot = x.and_then(|x| self.at(x)).map(|own| own.0);
    }

    /// What is at `x`, and where the middle of that is.
    pub fn at(&self, x: f64) -> Option<(Key, f64)> {
        let at = self.laid.at(x, &self.widths())?;
        let own = &self.tiles[at];
        (!matches!(own.face.kind, Kind::Line) && own.room.target > 0.)
            .then(|| (own.face.key.clone(), self.laid.places[at].middle))
    }

    /// The middle of something, and how large its icon is.
    pub fn place(&self, key: &Key) -> Option<(f64, f64)> {
        let at = self.tiles.iter().position(|own| own.face.key == *key)?;
        let own = self.laid.places.get(at)?;
        Some((own.middle, self.metrics.art() * own.scale))
    }

    pub fn press(&mut self, key: Option<Key>) {
        self.pressed = key;
    }

    /// While a menu is open there are no names.
    pub fn set_quiet(&mut self, quiet: bool) {
        self.quiet = quiet;
    }

    pub fn hop(&mut self, key: &Key, hops: Option<Hops>, now: Instant) {
        if let Some(own) = self.tiles.iter_mut().find(|own| own.face.key == *key) {
            match hops {
                Some(hops) if own.hops.is_none_or(|before| before.0 != hops) => {
                    (own.hops, own.lands) = (Some((hops, now)), false);
                }
                Some(_) => own.lands = false,
                None => own.lands = own.hops.is_some(),
            }
        }
    }

    /// The ends of the glass, from the middle of the Dock.
    pub fn ends(&self) -> (f64, f64) {
        (self.laid.left, self.laid.right)
    }

    /// Moves everything on, and returns whether something is still on its way.
    fn step(&mut self, now: Instant) -> bool {
        let time = self
            .last
            .map_or(0., |last| now.saturating_duration_since(last).as_secs_f64())
            .min(0.05);
        let mut moves = false;
        let mut on = |own: &mut Animated, spring: Spring| {
            own.advance(spring, time);
            moves |= own.settle(1e-3, 1e-2);
        };
        on(&mut self.lens, motion::lens());
        self.label.seen.target = f64::from(u8::from(self.hot.is_some() && !self.quiet));
        on(&mut self.label.seen, motion::fade());
        for own in &mut self.tiles {
            on(&mut own.room, motion::room());
            on(&mut own.slide, motion::slide());
            let dark = self.pressed.as_ref() == Some(&own.face.key);
            own.shade.target = f64::from(u8::from(dark));
            on(&mut own.shade, motion::press());
            if let Some((_, since)) = own.hops {
                let gone = now.saturating_duration_since(since);
                if own.lands && gone.as_secs_f64() % motion::HOP.as_secs_f64() < time {
                    own.hops = None;
                }
            }
        }
        moves |= self.tiles.iter().any(|own| own.hops.is_some());
        self.tiles.retain(|own| {
            let gone = own.room.target == 0. && own.room.value < 0.004;
            if gone {
                own.layers.all.remove_from_superlayer();
            }
            !gone
        });
        self.last = moves.then_some(now);
        moves
    }

    /// `view` is the size of the window.
    fn lay(&mut self, now: Instant, view: (f64, f64), window: &mut Window) {
        let widths = self.widths();
        let magnifies = self.metrics.large > self.metrics.tile;
        let lens = self
            .pointer
            .filter(|_| magnifies && self.lens.value > 0.)
            .map(|at| Lens {
                at,
                strength: self.lens.value,
            });
        self.laid = geometry::row(&widths, self.metrics, lens);
        let (middle, bottom) = (view.0 / 2., view.1 - BELOW);
        let high = self.metrics.high();
        let whole = |v: f64| (v * self.scale).round() / self.scale;
        let (left, right) = (
            whole(middle + self.laid.left),
            whole(middle + self.laid.right),
        );
        let place = rect(left, whole(bottom - high), right - left, whole(high));
        self.platter.set(place, self.scale);
        for (own, at) in self.tiles.iter_mut().zip(&self.laid.places) {
            own.lay(*at, middle, place, self.metrics, self.scale, now);
        }
        self.lay_label(middle, place, window);
    }

    fn lay_label(&mut self, middle: f64, platter: Rect, window: &mut Window) {
        let label = &mut self.label;
        label.all.set_hidden(label.seen.value <= 0.);
        label.all.set_opacity(label.seen.value.clamp(0., 1.));
        if let Some(hot) = &self.hot
            && let Some(own) = self.tiles.iter().find(|own| own.face.key == *hot)
            && label.shown.as_ref() != Some(&(hot.clone(), own.face.name.clone()))
        {
            let style = TextStyle::new(LABEL_TEXT, 18.);
            let font = gpui::font("Glass Menu");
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
        label.bubble.set(
            place,
            LABEL_HIGH / 2.,
            x,
            LABEL_TAIL,
            glass::label(place, self.scale),
            self.scale,
        );
        let text = rect(place.min_x() + LABEL_PAD, place.min_y(), label.wide, LABEL_HIGH);
        label.text.set_frame(text);
    }
}

impl Tile {
    fn leave(mut self) -> Self {
        self.room.target = 0.;
        self
    }

    fn lay(&mut self, at: geometry::Place, middle: f64, platter: Rect, metrics: Metrics, scale: f64, now: Instant) {
        let room = self.room.value.clamp(0., 1.);
        let x = middle + at.middle + self.slide.value;
        let on = |v: f64| (v * scale).round() / scale;
        let layers = &mut self.layers;
        layers.all.set_opacity(room);
        if let Kind::Line = self.face.kind {
            let part = metrics.tile / 64.;
            layers.art.set_background(LINE_COLOR);
            layers.art.set_frame(rect(
                on(x - 0.5),
                on(platter.min_y() + 11. * part),
                on(1.).max(1. / scale),
                on(platter.size.height - 22. * part),
            ));
            return;
        }
        let rest = on(metrics.art());
        let side = rest * at.scale * room;
        let up = self.hops.map_or(0., |(_, since)| {
            motion::hop(now.saturating_duration_since(since)) * rest
        });
        let floor = platter.max_y() - on(metrics.under());
        // At rest every pixel of the art has one of its own.
        let still = (side - rest).abs() < 1e-6;
        let snap = |v: f64| if still { on(v) } else { v };
        let place = rect(snap(x - side / 2.), snap(floor - side) - up, side, side);
        if let Some(art) = &self.face.art {
            let picture = art.at(at.scale);
            let ids = (Rc::as_ptr(picture) as usize, 0);
            if layers.drawn != Some(ids) {
                layers.drawn = Some(ids);
                layers.art.set_contents(Contents::Image {
                    data: picture.clone(),
                    tint: None,
                });
                layers.shade.set_contents(Contents::Image {
                    data: picture.clone(),
                    tint: Some(Color::BLACK),
                });
            }
            layers.art.set_frame(place);
            layers.shade.set_frame(place);
        }
        if let Kind::App { squared: true } = self.face.kind {
            layers.art.set_corner_radius(side * ROUND);
            layers.art.set_corner_curve(CornerCurve::Continuous);
            layers.art.set_shadow(Shadow {
                color: Color::BLACK,
                opacity: 0.2,
                radius: 2. * at.scale,
                offset: point(0., 1. * at.scale),
                placement: ShadowPlacement::Around,
            });
        }
        if let Kind::Window { size, badge } = &self.face.kind {
            let part = metrics.tile / 64.;
            let most = 60. * part * at.scale * room;
            let fit = (most / size.0).min(most / size.1);
            let (w, h) = (size.0 * fit, size.1 * fit);
            let y = floor - rest * at.scale / 2. - h / 2.;
            layers.art.set_frame(rect(on(x - w / 2.), on(y), w, h));
            layers.art.set_background(Color::BLACK);
            layers.art.set_compositing_mode(CompositingMode::DestinationOut);
            let small = 19. * part * at.scale * room;
            layers.badge.set_hidden(false);
            layers.badge.set_frame(rect(x + w / 2. - small, y + h - small + 4., small, small));
            layers.badge.set_contents(Contents::Image {
                data: badge.small.clone(),
                tint: None,
            });
        }
        layers.shade.set_opacity(self.shade.value.clamp(0., 1.) * motion::PRESSED);
        let dot = 4. * (metrics.tile / 64.).max(0.75);
        let y = platter.max_y() - 6. * metrics.tile / 64.;
        layers.dot.set_hidden(!self.face.runs);
        layers.dot.set_background(DOT_COLOR);
        layers.dot.set_corner_radius(dot / 2.);
        layers.dot.set_frame(rect(x - dot / 2., y - dot / 2., dot, dot));
    }
}

/// The corner of an icon, in parts of its side.
const ROUND: f64 = 266.24 / 1024.;
const LINE_COLOR: Color = rgba(1., 1., 1., 0.3);
const DOT_COLOR: Color = rgba(1., 1., 1., 0.8);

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
