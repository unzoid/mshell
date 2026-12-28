//! Instant hover, a short blink on selection, then a fade.
use gpui::{
    App, Bounds, Context, Div, Edges, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point,
    Render, SharedString, Styled as _, Window, canvas, div, point, prelude::FluentBuilder as _, px,
    size,
};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};
use uiui::{
    Menu, MenuItem, Symbol,
    glass::{Appearance, GlassGroup, GlassMaterial, GlassShape, GlassVariant},
};
use uiui_render::{
    color::{Color, ColorMatrix, rgba},
    filter::Filter,
    geometry::{point as upoint, rect},
    layer::{Highlight, Layer, SdfEffect, SdfElementLayer, SdfLayer},
};

const REGULAR: FontWeight = FontWeight::NORMAL;

const ROW: f32 = 24.;
/// The field of the first row, and the room below it.
const LEAD: f32 = 28.;
const AFTER: f32 = 5.;
/// The two rows around a line are this much further apart.
const LINE: f32 = 11.;
/// The letters of Inter are higher than those of a Mac, so 13 points there are this here.
const TEXT: f32 = 12.6;
const FONT: &str = "Glass Menu";
/// Between the edge and what is lit, and between that and its text.
const INSET: f32 = 5.;
const INDENT: f32 = 11.;
/// The end of a row has a little more room than its beginning.
const END: f32 = 11.;
const CHECK: f32 = 15.;
const SYMBOL: f32 = 24.;
const SIGN: f32 = 15.;
/// What a row needs for the arrow to the menu beside it.
const ARROW: f32 = 30.;
const ROUND: f32 = 11.5;
const LEAST: f32 = 60.;

const BLINK: Duration = Duration::from_millis(55);
const FADE: f32 = 0.15;
/// A menu beside a row waits for the pointer to stay there.
const STAYS: Duration = Duration::from_millis(110);
/// A right button that is held longer than this chooses where it is let go.
const HOLDS: Duration = Duration::from_millis(280);

/// A row leads to a menu that nobody has made yet. See [`ContextMenu::fill`].
pub struct Wants(pub SharedString);

impl gpui::EventEmitter<Wants> for ContextMenu {}

type Act = Rc<dyn Fn(&str, &mut App)>;

#[derive(Clone, Debug)]
enum Row {
    Line,
    /// The first of all, on a field of its own.
    Lead(MenuItem),
    Item(MenuItem),
}

impl Row {
    fn high(&self) -> f32 {
        match self {
            Self::Line => LINE,
            Self::Lead(_) => LEAD + AFTER,
            Self::Item(_) => ROW,
        }
    }
    fn item(&self) -> Option<&MenuItem> {
        match self {
            Self::Lead(item) | Self::Item(item) => Some(item),
            _ => None,
        }
    }
}

fn rows(menu: &Menu) -> Vec<Row> {
    let mut all = Vec::new();
    for section in menu.sections.iter().filter(|own| !own.items.is_empty()) {
        if !all.is_empty() {
            all.push(Row::Line);
        }
        all.extend(section.items.iter().cloned().map(Row::Item));
    }
    all
}

/// One menu, and where it is.
struct Level {
    rows: Vec<Row>,
    place: Bounds<Pixels>,
    checks: bool,
    hot: Option<usize>,
}

impl Level {
    fn new(menu: &Menu, lead: Option<MenuItem>, window: &Window) -> Self {
        let mut rows = rows(menu);
        rows.splice(0..0, lead.map(Row::Lead));
        let long = |what: &SharedString, side: f32, weight| {
            let run = gpui::TextRun {
                len: what.len(),
                font: gpui::Font {
                    weight,
                    ..gpui::font(FONT)
                },
                color: gpui::white(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window
                .text_system()
                .shape_line(what.clone(), px(side), &[run], None);
            f32::from(line.width)
        };
        let checks = rows.iter().filter_map(Row::item).any(|own| own.checked);
        let mut wide = LEAST;
        for row in &rows {
            wide = wide.max(match row {
                Row::Line => 0.,
                Row::Lead(own) | Row::Item(own) => {
                    let end = own.subtitle.as_ref();
                    long(&own.title, TEXT, REGULAR)
                        + end.map_or(0., |own| 24. + long(own, TEXT, REGULAR))
                        + if own.submenu.is_some() { ARROW } else { 0. }
                        + if own.symbol.is_some() { SYMBOL } else { 0. }
                }
            });
        }
        let edges = 2. * INSET + INDENT + END + if checks { CHECK } else { 0. };
        let high: f32 = rows.iter().map(Row::high).sum();
        Self {
            place: Bounds::new(
                Point::default(),
                size(px((wide + edges).ceil()), px(high + 2. * INSET)),
            ),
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
        self.rows.get(at)?.item()
    }
}

/// Where a menu of this size goes. `safe` is what it may cover.
fn rest(own: gpui::Size<Pixels>, at: Point<Pixels>, safe: Bounds<Pixels>) -> Point<Pixels> {
    let into = |x: Pixels, y: Pixels| {
        point(
            x.min(safe.right() - own.width).max(safe.left()),
            y.min(safe.bottom() - own.height).max(safe.top()),
        )
    };

    // It opens to the other side where it has no room, so the pointer is never on a row
    // that nobody looked at.
    let x = if at.x + own.width > safe.right() {
        at.x - own.width
    } else {
        at.x
    };
    let y = if at.y + own.height > safe.bottom() && at.y - own.height >= safe.top() {
        at.y - own.height
    } else {
        at.y
    };
    into(x, y)
}

fn clear_rim_matrix() -> ColorMatrix {
    const BIAS: f32 = 0.45;
    ColorMatrix([
        1.0, 0.0, 0.0, 0.0, BIAS, 0.0, 1.0, 0.0, 0.0, BIAS, 0.0, 0.0, 1.0, 0.0, BIAS, 0.0, 0.0,
        0.0, 1.0, 0.0,
    ])
}

fn clear_rim_highlight(spread: f64, height: f64, amount: f64) -> Highlight {
    Highlight {
        color: Color::WHITE,
        height,
        angle: 0.0,
        spread,
        amount,
        curvature: 0.75,
        diffuse_height_scale: 1.0,
        diffuse_amount_scale: 0.01,
        diffuse_spread_scale: 0.65,
    }
}

/// Sharp top/bottom specular rim overlay paired with a `GlassGroup` for Clear
/// panels. Uses `uiui_render`'s fused `only_light` + `VibrantColorMatrix`
/// single-pass shader.
struct ClearRim {
    field: SdfLayer,
    element: SdfElementLayer,
    height: f64,
    amount: f64,
}

impl ClearRim {
    fn with(height: f64, amount: f64) -> Self {
        let field = SdfLayer::new();
        field.set_anchor_point(upoint(0.0, 0.0));
        field.set_frame(rect(0.0, 0.0, 0.0, 0.0));
        field.set_filters(vec![Filter::VibrantColorMatrix {
            matrix: clear_rim_matrix(),
            clamp_limit: 1.0,
            preserves_hue: false,
        }]);
        field.set_hidden(true);
        let element = SdfElementLayer::new();
        field.add_sublayer(&element);
        Self {
            field,
            element,
            height,
            amount,
        }
    }

    fn layer(&self) -> &Layer {
        &self.field
    }

    fn set_one(&mut self, material: GlassMaterial, shape: GlassShape) {
        if shape.rect.is_empty() {
            self.field.set_hidden(true);
            return;
        }
        self.field.set_hidden(false);
        self.field
            .set_effect(SdfEffect::KeyFillHighlight(clear_rim_highlight(
                material.highlight_spread,
                self.height,
                self.amount,
            )));
        let most = shape.rect.size.shorter_side() / 2.0;
        self.element.set_frame(shape.rect);
        self.element
            .set_corner_radii(shape.corner_radii.map(|r| r.clamp(0.0, most)));
        self.element.set_corner_curve(shape.corner_curve);
        self.element.set_ovalization(material.ovalization);
    }
}

fn white(alpha: f32) -> Hsla {
    gpui::white().opacity(alpha)
}

fn glyph(symbol: Symbol, side: f32, color: Hsla, bold: bool) -> gpui::Canvas<()> {
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let color = gpui::Rgba::from(color);
            let color = uiui_render::color::rgba(color.r, color.g, color.b, color.a);
            // The square of a symbol is as large as text of 17 points is in 24.
            let letters = f64::from(side) * 17. / 24.;
            let scale = window.scale_factor().into();
            let layer = if bold {
                symbol.mark(letters, color, scale)
            } else {
                symbol.line(letters, color, scale)
            };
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

fn text(what: impl Into<SharedString>, side: f32, weight: FontWeight, alpha: f32) -> Div {
    div()
        .text_size(px(side))
        .line_height(px((side * 1.3).round()))
        .font_weight(weight)
        .text_color(white(alpha))
        .whitespace_nowrap()
        .child(what.into())
}

enum Stage {
    Open,
    /// Something was chosen, and blinks.
    Chosen(Instant, SharedString),
    Goes(Instant),
}

struct Glass {
    group: GlassGroup,
    /// The brightest half point of the edge, which the library has a little darker.
    rim: ClearRim,
    /// Instead of the glass where nothing is known of what is behind it.
    ground: Layer,
}

impl Glass {
    fn new() -> Self {
        let ground = Layer::new();
        ground.set_corner_curve(uiui_render::layer::CornerCurve::Continuous);
        ground.set_background(rgba(0.165, 0.165, 0.17, 0.98));
        Self {
            group: GlassGroup::new(1.),
            rim: ClearRim::with(0.5, 0.045),
            ground,
        }
    }

    fn paint(&mut self, place: Bounds<Pixels>, seen: f64, solid: bool, window: &mut Window) {
        let v = |v: Pixels| f64::from(f32::from(v));
        let place = rect(
            v(place.left()),
            v(place.top()),
            v(place.size.width),
            v(place.size.height),
        );
        let shape = GlassShape::new(place, ROUND.into());
        let material = material(place.size, window.scale_factor());
        self.group.set_display_scale(window.scale_factor().into());
        self.group.set_material(material);
        self.group.set_shapes([shape]);
        self.rim.set_one(material, shape);
        self.ground.set_frame(place);
        self.ground.set_corner_radius(ROUND.into());
        let whole = Bounds::new(Point::default(), window.viewport_size());
        self.ground.set_hidden(!solid);
        for layer in [self.group.layer(), &self.ground, self.rim.layer()] {
            layer.set_opacity(seen);
            uiui_render::paint(layer, Point::default(), whole, window);
        }
    }
}

/// The dark glass of the library is that of a menu of macOS. Its shadow is a little deeper there,
/// and a small menu has the same glass as a large one.
fn material(size: uiui_render::geometry::Size, scale: f32) -> GlassMaterial {
    let size = uiui_render::geometry::size(size.width.max(160.), size.height.max(160.));
    crate::clarity::tuned(GlassMaterial {
        shadow_opacity: 0.78,
        shadow_radius: 21.,
        shadow_offset: 10.,
        ..GlassMaterial::resolve(GlassVariant::Regular, size, Appearance::Dark, scale.into())
    })
}

pub struct ContextMenu {
    levels: Vec<Level>,
    glass: Vec<Rc<RefCell<Glass>>>,
    /// See [`ContextMenu::set_lead`].
    lead: Option<MenuItem>,
    act: Option<Act>,
    stage: Stage,
    since: Instant,
    /// The row whose menu opens in a moment.
    waits: Option<gpui::Task<()>>,
    safe: Edges<Pixels>,
    solid: bool,
}

impl ContextMenu {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Self {
            levels: Vec::new(),
            glass: Vec::new(),
            lead: None,
            act: None,
            stage: Stage::Open,
            since: Instant::now(),
            waits: None,
            safe: Edges::all(px(8.)),
            solid: false,
        }
    }

    pub fn is_open(&self) -> bool {
        !self.levels.is_empty() && matches!(self.stage, Stage::Open | Stage::Chosen(..))
    }

    /// Something of it is seen.
    pub fn is_seen(&self) -> bool {
        !self.levels.is_empty()
    }

    #[cfg(test)]
    pub fn hull(&self) -> Option<Bounds<Pixels>> {
        self.levels
            .iter()
            .map(|own| own.place)
            .reduce(|a, b| a.union(&b))
    }

    fn area(&self, window: &Window) -> Bounds<Pixels> {
        let view = window.viewport_size();
        Bounds::from_corners(
            point(self.safe.left, self.safe.top),
            point(view.width - self.safe.right, view.height - self.safe.bottom),
        )
    }

    pub fn present(
        &mut self,
        menu: &Menu,
        at: Point<Pixels>,
        act: impl Fn(&str, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut own = Level::new(menu, self.lead.clone(), window);
        own.place.origin = rest(own.place.size, at, self.area(window));
        self.levels = vec![own];
        self.act = Some(Rc::new(act));
        self.stage = Stage::Open;
        self.since = cx.background_executor().now();
        self.waits = None;
        cx.notify();
    }

    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        // What was chosen is carried out.
        if self.is_open() && matches!(self.stage, Stage::Open) {
            self.leave(cx.background_executor().now(), cx);
        }
    }

    fn leave(&mut self, now: Instant, cx: &mut Context<Self>) {
        self.stage = Stage::Goes(now);
        self.waits = None;
        cx.notify();
    }

    fn choose(&mut self, level: usize, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.levels[level]
            .item(row)
            .filter(|own| own.enabled)
            .cloned()
        else {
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
    fn unfold(&mut self, level: usize, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.levels.truncate(level + 1);
        self.waits = None;
        let safe = self.area(window);
        let from = &self.levels[level];
        let Some(menu) = from.item(row).and_then(|own| own.submenu.clone()) else {
            return cx.notify();
        };
        if menu.sections.is_empty() {
            let id = from.item(row).map(|own| own.id.clone()).unwrap_or_default();
            cx.emit(Wants(id));
            return cx.notify();
        }
        let mut own = Level::new(&menu, None, window);
        let (side, over) = (own.place.size, px(INSET - 1.));
        let right = from.place.right() - over;
        let x = if right + side.width <= safe.right() {
            right
        } else {
            (from.place.left() - side.width + over).max(safe.left())
        };
        let y = from.place.top() + px(from.top(row) - INSET);
        own.place.origin = point(x, y.min(safe.bottom() - side.height).max(safe.top()));
        self.levels.push(own);
        cx.notify();
    }

    /// Gives a row the menu it asked for, which opens if the pointer still is on that row.
    pub fn fill(&mut self, id: &str, menu: Menu, window: &mut Window, cx: &mut Context<Self>) {
        let menu = Rc::new(menu);
        let mut place = None;
        for (level, own) in self.levels.iter_mut().enumerate() {
            for (row, what) in own.rows.iter_mut().enumerate() {
                if let Row::Item(item) = what
                    && item.id == id
                {
                    item.submenu = Some(menu.clone());
                    place = Some((level, row));
                }
            }
        }
        if let Some((level, row)) = place
            && self.levels[level].hot == Some(row)
            && self.is_open()
            && !menu.sections.is_empty()
        {
            self.unfold(level, row, window, cx);
        }
    }

    /// There is no room for all of it, or for a menu beside it.
    pub fn is_cut(&self, window: &Window) -> bool {
        let room = self.area(window).size;
        self.levels.iter().any(|own| {
            let own = own.place.size;
            own.width > room.width || own.height > room.height
        })
    }

    /// The first row of the next menu, always lit, as "Ask Siri" is on a Mac.
    pub fn set_lead(&mut self, lead: Option<MenuItem>) {
        self.lead = lead;
    }

    /// It lies on something that its glass can't show.
    pub fn set_solid(&mut self, solid: bool) {
        self.solid = solid;
    }

    fn at(&self, at: Point<Pixels>) -> Option<(usize, Option<usize>)> {
        let level = self
            .levels
            .iter()
            .rposition(|own| own.place.contains(&at))?;
        Some((level, self.levels[level].row(at)))
    }

    fn moved(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.stage, Stage::Open) {
            return;
        }
        let Some((level, row)) = self.at(at) else {
            // What leads to an open menu stays lit while the pointer is elsewhere.
            if let Some(last) = self.levels.last_mut()
                && last.hot.take().is_some()
            {
                self.waits = None;
                cx.notify();
            }
            return;
        };
        if self.levels[level].hot == row {
            return;
        }
        self.levels[level].hot = row;
        // On its way to the menu beside it the pointer crosses other rows.
        self.waits = Some(cx.spawn_in(window, async move |own, cx| {
            cx.background_executor().timer(STAYS).await;
            let _ = own.update_in(cx, |own, window, cx| match row {
                Some(row)
                    if own
                        .levels
                        .get(level)
                        .is_some_and(|own| own.hot == Some(row)) =>
                {
                    own.unfold(level, row, window, cx)
                }
                _ => (),
            });
        }));
        cx.notify();
    }

    fn released(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.stage, Stage::Open) {
            return;
        }
        // The click that opened it is let go at once. One that is held goes to a row and ends there.
        let held = cx.background_executor().now().duration_since(self.since);
        if event.button == MouseButton::Right && held < HOLDS {
            return;
        }
        if let Some((level, Some(row))) = self.at(event.position) {
            self.choose(level, row, window, cx);
        }
    }

    fn row(&self, level: usize, at: usize, lit: bool) -> gpui::Div {
        let own = &self.levels[level];
        let place = div().absolute().left_0().w_full().top(px(own.top(at)));
        let edge = INSET + INDENT;
        match &own.rows[at] {
            Row::Line => place.h(px(LINE)).child(
                div()
                    .absolute()
                    .left(px(edge))
                    .right(px(edge))
                    .top(px(LINE / 2. - 1.))
                    .h(px(1.))
                    .bg(white(0.14)),
            ),
            Row::Lead(item) | Row::Item(item) => {
                let leads = matches!(own.rows[at], Row::Lead(_));
                let lit = lit && item.enabled;
                let first = if !item.enabled {
                    white(0.25)
                } else {
                    white(if lit || leads { 1. } else { 0.85 })
                };
                let second = white(if lit { 0.8 } else { 0.45 });
                let word = |what: SharedString, own| text(what, TEXT, REGULAR, 1.).text_color(own);
                let end = item.subtitle.clone();
                let row = div()
                    .mx(px(INSET))
                    .h(px(if leads { LEAD } else { ROW }))
                    .pl(px(INDENT))
                    .pr(px(END))
                    .rounded(px(ROUND - INSET))
                    .flex()
                    .items_center()
                    .when(leads, |d| d.bg(white(0.14)))
                    .when(lit, |d| d.bg(gpui::rgb(0x0a84ff)))
                    .when(own.checks, |d| {
                        d.child(div().w(px(CHECK)).flex_none().when(item.checked, |d| {
                            d.child(glyph(Symbol::CHECKMARK, 11., first, true))
                        }))
                    })
                    .when_some(item.symbol, |d, symbol| {
                        let symbol = glyph(symbol, SIGN, first, false);
                        // It hangs a little higher than the words.
                        let place = div().relative().top(px(-0.35)).w(px(SYMBOL));
                        d.child(place.flex_none().child(symbol))
                    })
                    .child(word(item.title.clone(), first))
                    .child(div().flex_1())
                    .when_some(end, |d, end| d.child(word(end, second)))
                    .when(item.submenu.is_some(), |d| {
                        d.child(glyph(
                            Symbol::new("M9.4 5.6l6.4 6.4-6.4 6.4", ""),
                            15.,
                            first,
                            true,
                        ))
                    });
                place.child(row)
            }
        }
    }
}

impl Render for ContextMenu {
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
                    let id = id.clone();
                    if let Some(act) = self.act.take() {
                        cx.defer(move |cx| act(&id, cx));
                    }
                    self.leave(now, cx);
                }
                window.request_animation_frame();
            }
            Stage::Goes(at) => {
                let part = now.saturating_duration_since(*at).as_secs_f32() / FADE;
                seen = (1. - part).max(0.);
                // The frame after the last one tells whoever shows the menu that it is gone.
                window.request_animation_frame();
                if part >= 1. || !crate::motion::enabled() {
                    self.levels.clear();
                    self.stage = Stage::Open;
                }
            }
        }
        if self.levels.is_empty() {
            return div();
        }
        let open = matches!(self.stage, Stage::Open);
        while self.glass.len() < self.levels.len() {
            self.glass.push(Rc::new(RefCell::new(Glass::new())));
        }
        let last = self.levels.len() - 1;
        let mut all = div().absolute().inset_0().font_family(FONT);
        if open {
            all = all
                .occlude()
                .on_mouse_move(cx.listener(|own, event: &MouseMoveEvent, window, cx| {
                    own.moved(event.position, window, cx)
                }))
                .on_any_mouse_down(cx.listener(|own, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if own.at(event.position).is_none() {
                        own.dismiss(cx);
                    }
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(Self::released))
                .on_mouse_up(MouseButton::Right, cx.listener(Self::released));
        }
        for (i, own) in self.levels.iter().enumerate() {
            let (glass, place, solid) = (self.glass[i].clone(), own.place, self.solid);
            let lens = canvas(
                |_, _, _| {},
                move |_, (), window, _| glass.borrow_mut().paint(place, seen.into(), solid, window),
            );
            let lit = |row: usize| own.hot == Some(row) && !(dark && i == last);
            all = all.child(lens.absolute().inset_0()).child(
                div()
                    .absolute()
                    .left(place.left())
                    .top(place.top())
                    .w(place.size.width)
                    .h(place.size.height)
                    .opacity(seen)
                    .children((0..own.rows.len()).map(|row| self.row(i, row, lit(row)))),
            );
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uiui::MenuSection;

    fn level() -> Level {
        let menu = Menu::new()
            .section(MenuSection::new([
                MenuItem::new("open", "Open"),
                MenuItem::new("gone", "Gone").disabled(),
            ]))
            .section(MenuSection::new([MenuItem::new("trash", "Move to Trash")]));
        let rows = rows(&menu);
        let high: f32 = rows.iter().map(Row::high).sum();
        Level {
            rows,
            place: Bounds::new(point(px(100.), px(50.)), size(px(160.), px(high + 10.))),
            checks: false,
            hot: None,
        }
    }

    #[test]
    fn rows_are_as_far_apart_as_on_a_mac() {
        let own = level();
        assert_eq!(own.top(1) - own.top(0), 24.);
        assert_eq!(own.top(3) - own.top(1), 35., "a line takes 11 points");
        assert_eq!(f32::from(own.place.size.height), 3. * 24. + 11. + 10.);
    }

    #[test]
    fn only_what_can_be_done_is_found() {
        let own = level();
        let at = |y: f32| point(px(150.), px(50. + y));
        assert_eq!(own.row(at(17.)), Some(0));
        assert_eq!(own.row(at(41.)), None, "it is disabled");
        assert_eq!(own.row(at(58.)), None, "a line");
        assert_eq!(own.row(at(75.)), Some(3));
        assert_eq!(own.row(point(px(20.), px(60.))), None);
    }

    #[test]
    fn it_stays_on_the_screen() {
        let safe = Bounds::new(point(px(8.), px(8.)), size(px(800.), px(500.)));
        let own = size(px(200.), px(300.));
        let to = |x: f32, y: f32| rest(own, point(px(x), px(y)), safe);
        assert_eq!(to(50., 60.), point(px(50.), px(60.)));
        assert_eq!(to(700., 60.), point(px(500.), px(60.)), "to the left");
        assert_eq!(to(50., 450.), point(px(50.), px(150.)), "upwards");
        assert_eq!(to(50., 250.), point(px(50.), px(208.)), "as far as it goes");
    }
}
