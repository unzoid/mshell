//! The menus of the Dock, as macOS has them: they are there at once and point to what they belong
//! to, what is below the pointer is lit without any delay, what was chosen blinks, and then all of
//! it fades. The window lets the mouse through, so [`super::Dock`] tells where that is.
use super::glass::{Bubble, Tail};
use crate::overlay::StageBelow;
use gpui::{
    Bounds, Context, Hsla, IntoElement, ParentElement as _, Pixels, Point, Render, SharedString,
    Styled as _, Window, canvas, div, point, prelude::FluentBuilder as _, px, size,
};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};
use uiui::{
    Menu, MenuItem, Symbol,
    glass::{Appearance, GlassMaterial, GlassVariant},
};
use uiui_render::geometry::{Rect, Size, rect, size as points};

const ROW: f32 = 24.;
const LINE: f32 = 11.;
/// The letters of the font are higher than those of a Mac, so 13 points there are this here.
const TEXT: f32 = 12.8;
const FONT: &str = "Glass Menu";
/// Between the edge and what is lit, and between that and its text.
const INSET: f32 = 5.;
const INDENT: f32 = 11.;
const CHECK: f32 = 15.;
/// What a row needs for the arrow to the menu beside it.
const ARROW: f32 = 32.;
const ROUND: f32 = 11.5;
/// Where the tail is, from the left edge.
pub const LEAD: f32 = 27.;
const LEAST: f32 = 60.;
/// The titles of windows are cut off here.
const MOST: f32 = 300.;
pub const TAIL: Tail = Tail {
    high: 9.5,
    tip: 4.5,
    soft: 16.,
};
/// The shadow reaches this far.
pub const AROUND: f32 = 44.;

const BLINK: Duration = Duration::from_millis(55);
const FADE: Duration = Duration::from_millis(150);
/// A menu beside a row waits for the pointer to stay there.
const STAYS: Duration = Duration::from_millis(110);

#[derive(Clone, Debug, PartialEq)]
pub enum Told {
    Chose(SharedString),
    /// Nothing of it is seen any more.
    Gone,
}

#[derive(Clone, Debug)]
enum Row {
    Line,
    Item(Box<MenuItem>),
}

impl Row {
    fn high(&self) -> f32 {
        match self {
            Self::Line => LINE,
            Self::Item(_) => ROW,
        }
    }
}

/// One menu, and where it is.
struct Level {
    rows: Vec<Row>,
    place: Bounds<Pixels>,
    checks: bool,
    hot: Option<usize>,
}

impl Level {
    fn new(menu: &Menu, window: &Window) -> Self {
        let mut rows: Vec<Row> = Vec::new();
        for section in menu.sections.iter().filter(|own| !own.items.is_empty()) {
            if !rows.is_empty() {
                rows.push(Row::Line);
            }
            let items = section.items.iter().cloned();
            rows.extend(items.map(|own| Row::Item(Box::new(own))));
        }
        let items = || {
            rows.iter().filter_map(|own| match own {
                Row::Item(item) => Some(&**item),
                Row::Line => None,
            })
        };
        let checks = items().any(|own| own.checked);
        let long = |own: &MenuItem| {
            let arrow = if own.submenu.is_some() { ARROW } else { 0. };
            width(&own.title, window).ceil().min(MOST) + arrow
        };
        let wide = items().map(long).fold(LEAST, f32::max);
        let edges = 2. * (INSET + INDENT) + if checks { CHECK } else { 0. };
        let high: f32 = rows.iter().map(Row::high).sum();
        let size = size(px((wide + edges).ceil()), px(high + 2. * INSET));
        Self {
            place: Bounds::new(Point::default(), size),
            rows,
            checks,
            hot: None,
        }
    }

    /// The top of a row, counted from that of the menu.
    fn top(&self, at: usize) -> f32 {
        INSET + self.rows[..at].iter().map(Row::high).sum::<f32>()
    }

    /// The row at a place of the window that something can be done with.
    fn row(&self, at: Point<Pixels>) -> Option<usize> {
        if !self.place.contains(&at) {
            return None;
        }
        let y = f32::from(at.y - self.place.top());
        let own = (0..self.rows.len())
            .find(|own| (self.top(*own)..self.top(*own) + self.rows[*own].high()).contains(&y))?;
        self.item(own).filter(|item| item.enabled).map(|_| own)
    }

    fn item(&self, at: usize) -> Option<&MenuItem> {
        match self.rows.get(at)? {
            Row::Item(item) => Some(item),
            Row::Line => None,
        }
    }
}

fn width(what: &SharedString, window: &Window) -> f32 {
    let run = gpui::TextRun {
        len: what.len(),
        font: gpui::font(FONT),
        color: gpui::white(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let text = window.text_system();
    let line = text.shape_line(what.clone(), px(TEXT), &[run], None);
    line.width.into()
}

/// How much room a menu may take, with all that open beside it.
pub struct Room {
    /// Of the menu itself, without its tail.
    pub wide: f32,
    /// On each side of it.
    pub beside: f32,
    pub high: f32,
}

enum Stage {
    Open,
    /// Something was chosen, and blinks.
    Chosen(Instant, SharedString),
    Goes(Instant),
}

pub struct MenuView {
    below: Option<Rc<StageBelow>>,
    levels: Vec<Level>,
    glass: Vec<Rc<RefCell<Bubble>>>,
    /// Where the tail points to.
    tip: Point<Pixels>,
    stage: Stage,
    /// The row whose menu opens in a moment.
    waits: Option<gpui::Task<()>>,
    tells: Rc<dyn Fn(Told)>,
}

impl MenuView {
    pub fn new(below: Option<Rc<StageBelow>>, tells: impl Fn(Told) + 'static) -> Self {
        Self {
            below,
            levels: Vec::new(),
            glass: Vec::new(),
            tip: Point::default(),
            stage: Stage::Open,
            waits: None,
            tells: Rc::new(tells),
        }
    }

    pub fn room(menu: &Menu, window: &Window) -> Room {
        let own = Level::new(menu, window).place.size;
        let (mut beside, mut high) = (0_f32, f32::from(own.height));
        let items = menu.sections.iter().flat_map(|own| &own.items);
        for menu in items.filter_map(|own| own.submenu.as_ref()) {
            let own = Level::new(menu, window).place.size;
            beside = beside.max(own.width.into());
            high = high.max(own.height.into());
        }
        Room {
            wide: own.width.into(),
            beside,
            high,
        }
    }

    /// Opens above `tip`, and to the right of it as far as there is room.
    pub fn present(&mut self, menu: &Menu, tip: Point<Pixels>, window: &Window) {
        let mut own = Level::new(menu, window);
        let room = own.place.size;
        let most = window.viewport_size().width - room.width - px(8.);
        let x = (tip.x - px(LEAD)).min(most).max(px(8.));
        own.place.origin = point(x, tip.y - px(TAIL.high as f32) - room.height);
        (self.levels, self.tip) = (vec![own], tip);
        (self.stage, self.waits) = (Stage::Open, None);
    }

    pub fn is_open(&self) -> bool {
        !self.levels.is_empty() && matches!(self.stage, Stage::Open)
    }

    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.is_open() {
            self.stage = Stage::Goes(cx.background_executor().now());
            self.waits = None;
            cx.notify();
        }
    }

    /// The middle of a row, if it can be chosen now.
    #[cfg(test)]
    pub fn finds(&self, title: &str) -> Option<Point<Pixels>> {
        let levels = self.levels.iter().filter(|_| self.is_open());
        levels.rev().find_map(|own| {
            let at = (0..own.rows.len()).find(|at| {
                let item = own.item(*at);
                item.is_some_and(|item| item.title.as_ref() == title)
            })?;
            let y = own.place.top() + px(own.top(at) + ROW / 2.);
            Some(point(own.place.center().x, y))
        })
    }

    /// Whether `at` is on one of the menus.
    pub fn covers(&self, at: Point<Pixels>) -> bool {
        self.levels.iter().any(|own| own.place.contains(&at))
    }

    pub fn point(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_open() {
            return;
        }
        let Some(level) = self.levels.iter().rposition(|own| own.place.contains(&at)) else {
            // What leads to an open menu stays lit while the pointer is elsewhere.
            if let Some(last) = self.levels.last_mut()
                && last.hot.take().is_some()
            {
                self.waits = None;
                cx.notify();
            }
            return;
        };
        let row = self.levels[level].row(at);
        if self.levels[level].hot == row {
            return;
        }
        self.levels[level].hot = row;
        // On its way to the menu beside it the pointer crosses other rows.
        self.waits = Some(cx.spawn_in(window, async move |own, cx| {
            cx.background_executor().timer(STAYS).await;
            let _ = own.update_in(cx, |own, window, cx| {
                if let Some(row) = row
                    && own
                        .levels
                        .get(level)
                        .is_some_and(|own| own.hot == Some(row))
                {
                    own.unfold(level, row, window, cx);
                }
            });
        }));
        cx.notify();
    }

    /// Takes the row at a place, if there is one.
    pub fn choose(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_open() {
            return;
        }
        let Some((level, row)) = self
            .levels
            .iter()
            .enumerate()
            .rev()
            .find_map(|(level, own)| Some((level, own.row(at)?)))
        else {
            return;
        };
        let Some(item) = self.levels[level].item(row).cloned() else {
            return;
        };
        if item.submenu.is_some() {
            return self.unfold(level, row, window, cx);
        }
        self.levels[level].hot = Some(row);
        self.levels.truncate(level + 1);
        self.waits = None;
        self.stage = Stage::Chosen(cx.background_executor().now(), item.id);
        cx.notify();
    }

    /// Opens the menu of a row beside it.
    fn unfold(&mut self, level: usize, row: usize, window: &Window, cx: &mut Context<Self>) {
        self.levels.truncate(level + 1);
        self.waits = None;
        cx.notify();
        let from = &self.levels[level];
        let Some(menu) = from.item(row).and_then(|own| own.submenu.clone()) else {
            return;
        };
        let mut own = Level::new(&menu, window);
        let (side, over) = (own.place.size, px(INSET - 1.));
        let right = from.place.right() - over;
        let x = if right + side.width <= window.viewport_size().width - px(8.) {
            right
        } else {
            (from.place.left() - side.width + over).max(px(8.))
        };
        let y = from.place.top() + px(from.top(row) - INSET);
        let most = self.levels[0].place.bottom() - side.height;
        own.place.origin = point(x, y.min(most).max(px(8.)));
        self.levels.push(own);
    }

    fn row(&self, level: usize, at: usize, lit: bool) -> gpui::Div {
        let own = &self.levels[level];
        let place = div().absolute().left_0().w_full().top(px(own.top(at)));
        let item = match &own.rows[at] {
            Row::Line => {
                return place.h(px(LINE)).child(
                    div()
                        .absolute()
                        .left(px(INSET + INDENT))
                        .right(px(INSET + INDENT))
                        .top(px(LINE / 2. - 1.))
                        .h(px(1.))
                        .bg(white(0.14)),
                );
            }
            Row::Item(item) => item,
        };
        let color = white(match (item.enabled, lit) {
            (false, _) => 0.25,
            (true, false) => 0.85,
            (true, true) => 1.,
        });
        let sign = |symbol, side| mark(symbol, side, color).flex_none();
        place.child(
            div()
                .mx(px(INSET))
                .h(px(ROW))
                .px(px(INDENT))
                .rounded(px(ROUND - INSET))
                .flex()
                .items_center()
                .when(lit, |own| own.bg(gpui::rgb(0x0a84ff)))
                .when(own.checks, |own| {
                    let check = div().w(px(CHECK)).flex_none();
                    own.child(
                        check.when(item.checked, |own| own.child(sign(Symbol::CHECKMARK, 11.))),
                    )
                })
                .child(
                    div()
                        .text_size(px(TEXT))
                        .line_height(px((TEXT * 1.3).round()))
                        .text_color(color)
                        .flex_none()
                        .max_w(px(MOST))
                        .truncate()
                        .child(item.title.clone()),
                )
                .child(div().flex_1())
                .when(item.submenu.is_some(), |own| {
                    own.child(sign(Symbol::CHEVRON, 12.3).mr(px(1.)))
                }),
        )
    }
}

fn white(alpha: f32) -> Hsla {
    gpui::white().opacity(alpha)
}

fn mark(symbol: Symbol, side: f32, color: Hsla) -> gpui::Canvas<()> {
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let color = gpui::Rgba::from(color);
            let color = uiui_render::color::rgba(color.r, color.g, color.b, color.a);
            // The square of a symbol is as large as text of 17 points is in 24.
            let letters = f64::from(side) * 17. / 24.;
            let layer = symbol.mark(letters, color, window.scale_factor().into());
            let area = layer.bounds().size;
            layer.set_position(uiui_render::geometry::point(
                area.width / 2.,
                area.height / 2.,
            ));
            let half = size(px(area.width as f32 / 2.), px(area.height as f32 / 2.));
            let origin = bounds.center() - point(half.width, half.height);
            let clip = window.content_mask().bounds;
            uiui_render::paint(&layer, origin, clip, window);
        },
    )
    .size(px(side))
}

/// The dark glass of the library is that of a menu of macOS. Its shadow is a little deeper there,
/// and a small menu has the same glass as a large one.
fn material(of: Size, scale: f64) -> GlassMaterial {
    let size = points(of.width.max(160.), of.height.max(160.));
    GlassMaterial {
        shadow_opacity: 0.78,
        shadow_radius: 21.,
        shadow_offset: 10.,
        ..GlassMaterial::resolve(GlassVariant::Regular, size, Appearance::Dark, scale)
    }
}

fn place(own: Bounds<Pixels>) -> Rect {
    let v = |v: Pixels| f64::from(f32::from(v));
    rect(
        v(own.left()),
        v(own.top()),
        v(own.size.width),
        v(own.size.height),
    )
}

impl Render for MenuView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = cx.background_executor().now();
        let mut seen = 1.;
        // Which half of a blink it is in.
        let mut dark = false;
        match &self.stage {
            Stage::Open => (),
            Stage::Chosen(at, id) => {
                let time = now.saturating_duration_since(*at);
                dark = time < BLINK;
                if time >= BLINK * 2 {
                    (self.tells)(Told::Chose(id.clone()));
                    self.stage = Stage::Goes(now);
                }
                window.request_animation_frame();
            }
            Stage::Goes(at) => {
                let part = now.saturating_duration_since(*at).as_secs_f32() / FADE.as_secs_f32();
                seen = (1. - part).max(0.);
                if part >= 1. {
                    self.levels.clear();
                    self.stage = Stage::Open;
                    (self.tells)(Told::Gone);
                } else {
                    window.request_animation_frame();
                }
            }
        }
        while self.glass.len() < self.levels.len() {
            let glass = Bubble::outlined(window.scale_factor().into());
            self.glass.push(Rc::new(RefCell::new(glass)));
        }
        let below = self.below.clone();
        let mut all = div().relative().size_full().font_family(FONT).child(
            canvas(
                |_, _, _| {},
                move |_, (), window, _| {
                    if let Some(below) = below {
                        uiui_render::set_below(Some(below), window);
                    }
                },
            )
            .absolute(),
        );
        let last = self.levels.len().saturating_sub(1);
        for (i, own) in self.levels.iter().enumerate() {
            let (glass, bounds) = (self.glass[i].clone(), own.place);
            let tip = (i == 0).then(|| f32::from(self.tip.x).into());
            let lens = canvas(
                |_, _, _| {},
                move |view, (), window, _| {
                    let scale = window.scale_factor().into();
                    let area = place(bounds);
                    let material = material(area.size, scale);
                    let glass = glass.borrow();
                    glass.set(
                        (area, ROUND.into()),
                        tip.map(|at| (at, TAIL)),
                        material,
                        scale,
                    );
                    glass.layer().set_opacity(seen.into());
                    uiui_render::paint(glass.layer(), view.origin, view, window);
                },
            );
            let lit = |row: usize| own.hot == Some(row) && !(dark && i == last);
            all = all.child(lens.absolute().inset_0()).child(
                div()
                    .absolute()
                    .left(bounds.left())
                    .top(bounds.top())
                    .w(bounds.size.width)
                    .h(bounds.size.height)
                    .opacity(seen)
                    .children((0..own.rows.len()).map(|row| self.row(i, row, lit(row)))),
            );
        }
        all
    }
}
