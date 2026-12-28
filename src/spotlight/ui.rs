//! GPUI interactive Spotlight + New Siri view layered directly above the 480 Hz
//! `uiui_render` Liquid Glass & Siri effect canvas.

mod action_panel;
mod chat;
mod dialogs;
mod picker;
mod preview;
mod surface;
mod text;
mod veil;
use super::cli::Choice;
use super::siri::{LOOKING_AT, loading_width, send_progress};
use crate::{
    overlay::StageBelow,
    spotlight::{
        SpotlightAnchor, SpotlightShellAction,
        data::{
            Autocomplete, ClipboardFilter, ClipboardKind, ContextAction, ContextActionId,
            ContextTarget, ExecOutcome, FileEntry, FileFilter, SearchFilter, SearchResult,
            SearchResultKind, SpotlightData, SpotlightMode, SpotlightSubview,
        },
        icons::{IconBank, IconKey, SystemGlyph},
        siri::{
            CHAT_EXPANDED_H, CHAT_EXPANDED_W, CHAT_H, CHAT_R, CHAT_W, ChatMessage, DEFAULT_PANEL_H,
            DEFAULT_PANEL_R, DEFAULT_PANEL_W, FILES_PANEL_H, FILES_PANEL_R, FILES_PANEL_W,
            LIST_PANEL_H, LIST_PANEL_R, LIST_PANEL_W, PANEL_GAP, PILL_H, PILL_R, PILL_W,
            RESULTS_PANEL_H, RESULTS_PANEL_R, RESULTS_PANEL_W, SHOW_RESULTS_H, SHOW_RESULTS_R,
            SHOW_RESULTS_W, SiriPhase, SpotlightGpuLayers, SpotlightMotion, WORKING_H, WORKING_R,
            working_text_alpha,
        },
    },
};
use action_panel::ActionPanelState;
use chat::Turn;
use dialogs::{
    ConfirmDialogState, EMOJI_COLS, EMOJI_ROW_H, PromptDialogState, render_confirm_dialog,
    render_emoji_grid, render_open_windows_list, render_processes_list, render_prompt_dialog,
    render_quicklinks_list, render_snippets_list,
};
use gpui::{
    AnyElement, AppContext as _, Context, Div, Entity, FocusHandle, Focusable, Font, FontWeight,
    Hsla, ImageSource, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, ObjectFit, ParentElement as _, Render, ScrollDelta, ScrollEvent, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription, TextRun, Window,
    canvas, div, img, px, rgba,
};
use picker::Picker;
use preview::render_preview_pane;
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use surface::{Continuous, Surface};
use text::{Answer, focus_text};
use uiui::{GlassButton, GlassButtonEvent, GlassButtonSize, GlassPanel, Symbol, glass::Appearance};
use uiui_render::geometry::rect;
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{
        HWND_NOTOPMOST, HWND_TOPMOST, SW_HIDE, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
        ShowWindow,
    },
};

const FILES_COLS: usize = 7;
const FILES_INSPECTOR_COLS: usize = 4;
const INSPECTOR_PANEL_W: f64 = 796.0;
const GRID_ROW: f32 = 128.0;
const HISTORY_PEEK: f32 = 44.0;
const ROW_H: f32 = 58.;
const APP_ROW_H: f32 = 49.;
const SUGGESTION_H: f32 = 44.;
const ANSWER_H: f64 = 226.;
const FILTER_H: f32 = 52.;

fn filter_strip<T: Copy + Eq + 'static, const N: usize>(
    options: [T; N],
    selected: T,
    label: fn(T) -> &'static str,
    cx: &mut Context<SpotlightView>,
    choose: fn(&mut SpotlightView, T),
) -> Div {
    let mut bar = div()
        .w_full()
        .h(px(FILTER_H))
        .pt(px(6.))
        .px(px(17.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(2.));
    for (i, f) in options.into_iter().enumerate() {
        let active = f == selected;
        bar = bar.child(
            div()
                .id(("filter", i))
                .flex_1()
                .min_w_0()
                .h(px(30.))
                .selection(15., active)
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.5))
                .line_height(px(18.))
                .font(ui_font(FontWeight::MEDIUM))
                .text_color(hs_white(if active { 1. } else { 0.68 }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        choose(this, f);
                        this.selected = 0;
                        this.keyboard_selection = false;
                        this.scroll_y = 0.;
                        this.force_show_results = true;
                        this.sync_targets();
                        cx.notify();
                    }),
                )
                .child(div().truncate().child(label(f))),
        );
    }
    bar
}

fn swatch(rgb: [u8; 3], size: f32) -> Div {
    div()
        .size(px(size))
        .flex_shrink_0()
        .surface(Surface::swatch(f64::from(size) / 4., rgb))
}

fn image_icon(image: Arc<gpui::RenderImage>, size: f32) -> AnyElement {
    img(ImageSource::Render(image))
        .size(px(size))
        .object_fit(ObjectFit::Contain)
        .into_any_element()
}

fn result_icon(icons: &mut IconBank, key: &IconKey, size: f32) -> AnyElement {
    match key {
        IconKey::Color(rgb) => swatch(*rgb, size).into_any_element(),
        _ => image_icon(icons.resolve_gpui(key), size),
    }
}

fn empty_list(message: &'static str) -> Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(15.))
        .text_color(hs_white(0.65))
        .child(message)
}

fn result_position(results: &[SearchResult], index: usize) -> f32 {
    let through = &results[..results.len().min(index + 1)];
    let pinned = match through.iter().position(|r| r.is_pinned) {
        Some(0) => 45.5,
        Some(_) => 38.,
        None => 0.,
    };
    let suggestions = if through.iter().any(|r| r.is_fallback) {
        38.
    } else {
        0.
    };
    results
        .iter()
        .take(index)
        .map(result_row_height)
        .sum::<f32>()
        + pinned
        + suggestions
}

fn result_row_height(row: &SearchResult) -> f32 {
    if row.is_fallback { SUGGESTION_H } else { ROW_H }
}

fn result_content_height(results: &[SearchResult]) -> f32 {
    result_position(results, results.len()) + 14.
}

fn grid_offset(row: usize) -> f32 {
    6.0 + row as f32 * GRID_ROW + if row == 0 { 0.0 } else { 42.0 }
}

fn section_title(label: &str, first: bool) -> Div {
    div()
        .h(px(if first { 45.5 } else { 38.0 }))
        .flex_shrink_0()
        .mx(px(16.0))
        .flex()
        .flex_col()
        .justify_end()
        .pb(px(4.0))
        .text_size(px(13.5))
        .line_height(px(20.0))
        .font(ui_font(FontWeight::SEMIBOLD))
        .text_color(hs_white(0.63))
        .child(label.to_owned())
}

fn hs_white(alpha: f32) -> Hsla {
    rgba(0xFFFFFF00 | ((alpha.clamp(0.0, 1.0) * 255.0).round() as u32)).into()
}

fn hs_hex(rgb: u32, alpha: f32) -> Hsla {
    rgba((rgb << 8) | ((alpha.clamp(0.0, 1.0) * 255.0).round() as u32)).into()
}

// The two optical masters are resolved once per GPUI app. No system font installation.
const QUERY_SIZE: f32 = 21.5;

/// Inter spaced like SF in Spotlight, built by `tools/fonts.py`: a text cut for
/// small sizes and a display cut from 17pt.
pub(crate) fn register_fonts(cx: &gpui::App) -> anyhow::Result<()> {
    macro_rules! face {
        ($name:literal) => {
            std::borrow::Cow::Borrowed(
                &include_bytes!(concat!("../../assets/fonts/", $name, ".ttf"))[..],
            )
        };
    }
    cx.text_system().add_fonts(vec![
        face!("GlassText-Regular"),
        face!("GlassText-Medium"),
        face!("GlassText-SemiBold"),
        face!("GlassDisplay-Light"),
        face!("GlassDisplay-Regular"),
        face!("GlassDisplay-Medium"),
        face!("GlassDisplay-SemiBold"),
        face!("GlassMenu-Regular"),
        face!("GlassMenu-SemiBold"),
    ])
}

fn ui_font(weight: FontWeight) -> Font {
    Font {
        weight,
        ..gpui::font("Glass Text")
    }
}

fn title_font(weight: FontWeight) -> Font {
    Font {
        weight,
        ..gpui::font("Glass Display")
    }
}

fn query_font() -> Font {
    title_font(FontWeight::MEDIUM)
}

const EXPAND: Symbol = Symbol::new(
    "M5.5 13v5.5H11M5.5 18.5l5-5M13 5.5h5.5V11M18.5 5.5l-5 5",
    "",
);
const COLLAPSE: Symbol = Symbol::new(
    "M5 13.5h5.5V19M10.5 13.5L5 19M13.5 5v5.5H19M13.5 10.5L19 5",
    "",
);
// Keep the controls alive through the spring animation. Each owns its glass,
// press tracking, symbol layers and accessibility label.
struct ChatControls {
    close: Entity<GlassButton>,
    expand: Entity<GlassButton>,
    add: Entity<GlassButton>,
    mic: Entity<GlassButton>,
    field: GlassPanel,
}

impl ChatControls {
    fn new(window: &Window, cx: &mut Context<SpotlightView>) -> Self {
        let mut button =
            |symbol,
             label: &'static str,
             action: fn(&mut SpotlightView, &mut Window, &mut Context<SpotlightView>)| {
                let control = cx.new(|cx| {
                    GlassButton::symbol(symbol, label, cx)
                        .size(GlassButtonSize::Medium)
                        .appearance(Appearance::Dark)
                });
                cx.subscribe_in(
                    &control,
                    window,
                    move |view, _, event: &GlassButtonEvent, win, cx| {
                        if *event == GlassButtonEvent::Pressed
                            && matches!(view.siri, SiriPhase::Chat { .. })
                        {
                            // Space and Return belong to the composer after a button click.
                            view.focus.focus(win, cx);
                            action(view, win, cx);
                            cx.notify();
                        }
                    },
                )
                .detach();
                control
            };
        Self {
            close: button(
                Symbol::XMARK,
                "Close chat",
                SpotlightView::exit_siri_to_spotlight,
            ),
            expand: button(EXPAND, "Expand chat", |view, _, cx| {
                if let SiriPhase::Chat { expanded, .. } = &mut view.siri {
                    *expanded = !*expanded;
                    view.chat_controls.set_expanded(*expanded, cx);
                    view.sync_targets();
                }
            }),
            add: button(Symbol::PLUS, "New chat", |view, _, _| view.clear_chat()),
            mic: button(Symbol::SLIDERS, "Search models", |view, win, cx| {
                if view.turn.is_some() {
                    view.stop_turn();
                } else if view.chat_input.trim().is_empty() {
                    view.open_models(None);
                } else {
                    view.send_chat_followup(win, cx);
                }
            }),
            field: GlassPanel::capsule(),
        }
    }

    fn set_expanded(&self, expanded: bool, cx: &mut Context<SpotlightView>) {
        self.expand.update(cx, |button, cx| {
            button.set_symbol(Some(if expanded { COLLAPSE } else { EXPAND }), cx);
            button.set_accessibility_label(
                if expanded {
                    "Collapse chat"
                } else {
                    "Expand chat"
                },
                cx,
            );
        });
    }
}

fn chat_button(control: &Entity<GlassButton>) -> Div {
    div()
        .size(px(36.))
        .flex_shrink_0()
        .cursor_pointer()
        .child(control.clone())
}

/// Interactive Spotlight + New Siri GPUI root view.
pub struct SpotlightView {
    hwnd: Cell<HWND>,
    scale: f32,
    anchor: SpotlightAnchor,
    below: Rc<StageBelow>,
    open_flag: Arc<AtomicBool>,
    on_visibility: Arc<dyn Fn(bool) + Send + Sync>,
    on_action: Arc<dyn Fn(SpotlightShellAction) + Send + Sync>,
    focus: FocusHandle,
    _activation_sub: Subscription,

    // Data & pre-baked crisp icon bank
    data: SpotlightData,
    icons: IconBank,

    // UI interaction state
    is_open: bool,
    opened_at: Instant,
    idle_tick_pending: bool,
    mode: SpotlightMode,
    subview: Option<SpotlightSubview>,
    query: String,
    file_filter: FileFilter,
    search_filter: SearchFilter,
    clipboard_filter: ClipboardFilter,
    force_show_results: bool,
    inspector_open: bool,
    selected: usize,
    keyboard_selection: bool,
    hover_row: Option<usize>,
    answers: Vec<Answer>,
    results_due: Option<Instant>,
    scroll_y: f32,

    // Secondary actions and inline editing
    action_panel: Option<ActionPanelState>,
    prompt_dialog: Option<PromptDialogState>,
    confirm_dialog: Option<ConfirmDialogState>,
    editing_quick_key: Option<(String, String)>, // (item_id, draft_key)
    toast: Option<(String, Instant)>,

    // New Siri state + composer input
    siri: SiriPhase,
    choice: Choice,
    picker: Option<Picker>,
    model_list: Option<(super::cli::Request, String)>,
    turn: Option<Turn>,
    send_mode: u8,
    chat_input: String,
    history_glide: Option<(Instant, f32)>,
    chat_scroll: gpui::ScrollHandle,
    /// Last scroll geometry and when it changed, so the overlay bar can fade.
    scroll_seen: ((f32, f32), Instant),
    chat_controls: ChatControls,

    // 480 Hz GPU glass/Siri layers + spring motion
    motion: SpotlightMotion,
    gpu: SpotlightGpuLayers,
}

impl Focusable for SpotlightView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SpotlightView {
    /// Lightweight placeholder created during `stage::init_stage` before `Spotlight::open` binds
    /// demo/callbacks/data.
    pub(crate) fn new_unconfigured(
        scale: f32,
        below: Rc<StageBelow>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if let Err(err) = uiui::init(cx).and_then(|()| register_fonts(cx)) {
            eprintln!("Spotlight fonts: {err}");
        }
        cx.set_global(uiui::Theme {
            appearance: Some(Appearance::Dark),
            ..Default::default()
        });
        let choice = Choice::load();
        let focus = cx.focus_handle();
        let activation_sub = cx.observe_window_activation(window, |this, win, cx| {
            if this.is_open && win.is_window_active() && matches!(this.siri, SiriPhase::Chat { .. })
            {
                this.focus.focus(win, cx);
            }
            if this.is_open
                && !win.is_window_active()
                && this.opened_at.elapsed() > Duration::from_millis(220)
            {
                this.fold(win, cx);
            }
        });

        Self {
            hwnd: Cell::new(HWND::default()),
            scale: scale.max(0.5),
            anchor: SpotlightAnchor {
                screen_x: 0,
                screen_y: 0,
                width: 16,
                height: 16,
                scale: scale.max(0.5),
                pill_top: super::MARGIN,
                source_width: PILL_W as f32,
                source_height: PILL_H as f32,
            },
            below,
            open_flag: Arc::new(AtomicBool::new(false)),
            on_visibility: Arc::new(|_| {}),
            on_action: Arc::new(|_| {}),
            focus,
            _activation_sub: activation_sub,
            data: SpotlightData::new(true),
            icons: IconBank::new(),
            is_open: false,
            opened_at: Instant::now(),
            idle_tick_pending: false,
            mode: SpotlightMode::Default,
            subview: None,
            query: String::new(),
            file_filter: FileFilter::All,
            search_filter: SearchFilter::All,
            clipboard_filter: ClipboardFilter::All,
            force_show_results: false,
            inspector_open: false,
            selected: 0,
            keyboard_selection: false,
            hover_row: None,
            answers: vec![],
            results_due: None,
            scroll_y: 0.0,
            action_panel: None,
            prompt_dialog: None,
            confirm_dialog: None,
            editing_quick_key: None,
            toast: None,
            siri: SiriPhase::Inactive,
            choice,
            model_list: None,
            picker: None,
            turn: None,
            send_mode: 0,
            chat_input: String::new(),
            history_glide: None,
            chat_scroll: gpui::ScrollHandle::new(),
            scroll_seen: ((0., 0.), Instant::now()),
            chat_controls: ChatControls::new(window, cx),
            motion: SpotlightMotion::new(),
            gpu: SpotlightGpuLayers::new(f64::from(scale.max(0.5))),
        }
    }

    pub(crate) fn configure(
        &mut self,
        hwnd: HWND,
        scale: f32,
        demo: bool,
        open_flag: Arc<AtomicBool>,
        on_visibility: Arc<dyn Fn(bool) + Send + Sync>,
        on_action: Arc<dyn Fn(SpotlightShellAction) + Send + Sync>,
    ) {
        self.hwnd.set(hwnd);
        self.scale = scale.max(0.5);
        self.open_flag = open_flag;
        self.on_visibility = on_visibility;
        self.on_action = on_action;
        self.data = SpotlightData::new(demo);
    }

    pub fn open_spotlight(
        &mut self,
        anchor: SpotlightAnchor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prepare(anchor, cx);
        self.focus.focus(window, cx);
        window.refresh();
    }

    pub(super) fn open_chat(
        &mut self,
        anchor: SpotlightAnchor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prepare(anchor, cx);
        self.start_siri(String::new(), window, cx);
    }

    fn prepare(&mut self, anchor: SpotlightAnchor, cx: &mut Context<Self>) {
        self.anchor = anchor;
        self.scale = anchor.scale.max(0.5);
        self.is_open = true;
        self.opened_at = Instant::now();
        self.mode = SpotlightMode::Default;
        self.subview = None;
        self.query.clear();
        self.file_filter = FileFilter::All;
        self.search_filter = SearchFilter::All;
        self.clipboard_filter = ClipboardFilter::All;
        self.force_show_results = false;
        self.inspector_open = false;
        self.selected = 0;
        self.keyboard_selection = false;
        self.hover_row = None;
        self.results_due = None;
        self.scroll_y = 0.0;
        self.action_panel = None;
        self.prompt_dialog = None;
        self.confirm_dialog = None;
        self.editing_quick_key = None;
        self.toast = None;
        self.reset_chat();
        self.data.on_open();
        let _ = self.data.poll_background();

        let target = self.desired_panel_geometry();
        self.motion.snap_for_open(target, 55.0);
        if !self.motion.reduced {
            self.motion.primary_w.set(anchor.source_width.into());
            self.motion.primary_h.set(anchor.source_height.into());
            self.motion
                .primary_r
                .set(f64::from(anchor.source_height) * 0.5);
            self.motion
                .set_primary_target(PILL_W, PILL_H, PILL_R, 0.31, 0.94);
        }
        cx.notify();
    }

    pub fn update_anchor(
        &mut self,
        anchor: SpotlightAnchor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.anchor = anchor;
        self.scale = anchor.scale.max(0.5);
        self.sync_targets();
        cx.notify();
        window.refresh();
    }

    pub fn close_immediately(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.is_open = false;
        self.reset_chat();
        self.subview = None;
        self.action_panel = None;
        self.prompt_dialog = None;
        self.confirm_dialog = None;
        self.editing_quick_key = None;
        self.gpu.clear();
        cx.notify();
    }

    pub fn on_clipboard_update(&mut self, cx: &mut Context<Self>) {
        if self.data.refresh_clipboard() && self.is_open {
            cx.notify();
        }
    }

    pub(super) fn fold(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.motion.reduced || !matches!(self.siri, SiriPhase::Inactive) {
            self.dismiss_from_view(window, cx);
            return;
        }
        if self.motion.closing_since.is_some() {
            return;
        }
        self.results_due = None;
        self.motion.opening_since = None;
        self.motion.closing_since = Some(Instant::now());
        let h = f64::from(self.anchor.source_height);
        self.motion
            .set_primary_target(self.anchor.source_width.into(), h, h * 0.5, 0.175, 1.);
        self.motion.set_panel_target(None);
        cx.notify();
    }

    fn dismiss_from_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_open {
            return;
        }
        self.is_open = false;
        self.reset_chat();
        self.subview = None;
        self.action_panel = None;
        self.prompt_dialog = None;
        self.confirm_dialog = None;
        self.editing_quick_key = None;
        self.gpu.clear();
        self.below.release_texture();
        let was = self.open_flag.swap(false, Ordering::AcqRel);
        let hwnd = self.hwnd.get();
        if !hwnd.0.is_null() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_NOTOPMOST),
                    -32000,
                    -32000,
                    16,
                    16,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
                // Preserve HWND_TOPMOST for Desktop if needed on next show; `show()` re-applies z.
                let _ = HWND_TOPMOST;
            }
        }
        if was {
            (self.on_visibility)(false);
        }
        cx.notify();
        window.refresh();
    }

    fn is_showing_ask_siri_pill(&self, results: &[SearchResult]) -> bool {
        matches!(self.siri, SiriPhase::Inactive)
            && self.subview.is_none()
            && self.mode == SpotlightMode::Default
            && !self.query.trim().is_empty()
            && !self.inspector_visible()
            && !self.force_show_results
            && self.data.should_show_ask_siri_pill(&self.query, results)
    }

    fn max_panel_width(&self) -> f64 {
        (self.anchor.width as f64 / f64::from(self.scale) - 32.0).max(520.0)
    }

    fn files_cols(&self) -> usize {
        if self.inspector_open && self.max_panel_width() >= 700.0 {
            FILES_INSPECTOR_COLS
        } else {
            FILES_COLS
        }
    }

    fn can_show_inspector_here(&self) -> bool {
        if self.max_panel_width() < 680.0 {
            return false;
        }
        if let Some(sv) = self.subview {
            return !matches!(sv, SpotlightSubview::EmojiPicker);
        }
        match self.mode {
            SpotlightMode::Default => !self.query.trim().is_empty(),
            SpotlightMode::Applications | SpotlightMode::Files | SpotlightMode::Clipboard => true,
            SpotlightMode::Actions => false,
        }
    }

    fn inspector_visible(&self) -> bool {
        self.inspector_open && self.can_show_inspector_here()
    }

    fn compact_answer(&self, results: &[SearchResult]) -> bool {
        !self.force_show_results
            && !self.inspector_visible()
            && self.picker.is_none()
            && self.action_panel.is_none()
            && self.prompt_dialog.is_none()
            && self.confirm_dialog.is_none()
            && results.first().is_some_and(|r| r.calc.is_some())
    }

    fn desired_panel_geometry(&self) -> Option<(f64, f64, f64)> {
        if !matches!(self.siri, SiriPhase::Inactive) {
            return None;
        }
        let max_h = self.max_panel_height();
        let max_w = self.max_panel_width();

        if self.picker.is_some() {
            return Some((LIST_PANEL_W, self.model_height(), LIST_PANEL_R));
        }
        // Each focused task occupies the same glass surface. Never cover a
        // live list with a second scrolling list or a dimmed duplicate.
        if let Some(prompt) = &self.prompt_dialog {
            let fields: f64 = prompt
                .prompt
                .fields
                .iter()
                .map(|f| if f.multiline { 112. } else { 72. })
                .sum();
            return Some((LIST_PANEL_W, (128. + fields).min(max_h), LIST_PANEL_R));
        }
        if self.confirm_dialog.is_some() {
            return Some((LIST_PANEL_W, 185_f64.min(max_h), LIST_PANEL_R));
        }
        if let Some(panel) = &self.action_panel {
            return Some((LIST_PANEL_W, panel.height().min(max_h), LIST_PANEL_R));
        }
        if self.subview.is_some() {
            let w = if self.inspector_visible() {
                INSPECTOR_PANEL_W.min(max_w)
            } else {
                LIST_PANEL_W
            };
            return Some((w, LIST_PANEL_H.min(max_h), LIST_PANEL_R));
        }
        let q = self.query.trim();
        if self.mode == SpotlightMode::Default {
            if self.results_due.is_some() {
                return None;
            }
            if q.is_empty() {
                if !self.force_show_results {
                    return None;
                }
                let n = self.data.pinned_items().len().min(3);
                let extra = if n > 0 { 44. + n as f64 * 52. } else { 0. };
                return Some((
                    DEFAULT_PANEL_W,
                    (DEFAULT_PANEL_H + extra).min(max_h),
                    DEFAULT_PANEL_R,
                ));
            }
            let results = self.data.search(q, self.search_filter);
            if self.compact_answer(&results) || self.is_showing_ask_siri_pill(&results) {
                return Some((SHOW_RESULTS_W, SHOW_RESULTS_H, SHOW_RESULTS_R));
            }
            let (w, h) = if self.inspector_visible() {
                (INSPECTOR_PANEL_W.min(max_w), LIST_PANEL_H)
            } else {
                (
                    RESULTS_PANEL_W,
                    (result_content_height(&results) + FILTER_H).clamp(146., RESULTS_PANEL_H as f32)
                        as f64,
                )
            };
            return Some((w, h.min(max_h), RESULTS_PANEL_R));
        }
        match self.mode {
            SpotlightMode::Default => {
                Some((DEFAULT_PANEL_W, DEFAULT_PANEL_H.min(max_h), DEFAULT_PANEL_R))
            }
            SpotlightMode::Applications | SpotlightMode::Actions | SpotlightMode::Clipboard => {
                let w = if self.inspector_visible() {
                    INSPECTOR_PANEL_W.min(max_w)
                } else {
                    LIST_PANEL_W
                };
                Some((w, LIST_PANEL_H.min(max_h), LIST_PANEL_R))
            }
            SpotlightMode::Files => Some((
                FILES_PANEL_W.min(max_w),
                FILES_PANEL_H.min(max_h),
                FILES_PANEL_R,
            )),
        }
    }

    fn max_panel_height(&self) -> f64 {
        let canvas_h = self.anchor.height as f64 / f64::from(self.scale);
        let available = canvas_h - f64::from(self.anchor.pill_top) - PILL_H - PANEL_GAP - 20.0;
        available.max(180.0)
    }

    fn max_chat_height(&self) -> f64 {
        let canvas_h = self.anchor.height as f64 / f64::from(self.scale);
        let available = canvas_h - f64::from(self.anchor.pill_top) - 20.0;
        available.max(320.0)
    }

    fn sync_targets(&mut self) {
        match &self.siri {
            SiriPhase::Inactive => {
                let target = self.desired_panel_geometry();
                let answer = target.is_some_and(|(w, _, _)| w == SHOW_RESULTS_W)
                    && self
                        .compact_answer(&self.data.search(self.query.trim(), self.search_filter));
                self.motion.set_primary_target(
                    PILL_W,
                    if answer { ANSWER_H } else { PILL_H },
                    PILL_R,
                    0.29,
                    0.93,
                );
                self.motion
                    .set_panel_target(if answer { None } else { target });
            }
            SiriPhase::Working { started, .. } => {
                let w = loading_width(started.elapsed().as_secs_f32(), self.motion.reduced);
                if w != PILL_W {
                    self.motion
                        .set_primary_target(w, WORKING_H, WORKING_R, 0.30, 0.80);
                }
                self.motion.set_panel_target(None);
            }
            SiriPhase::Chat { expanded, .. } => {
                let target_w = if *expanded { CHAT_EXPANDED_W } else { CHAT_W };
                let target_h =
                    if *expanded { CHAT_EXPANDED_H } else { CHAT_H }.min(self.max_chat_height());
                // Exact #53 Phase 3 spring: response 0.42s, damping 0.80 -> subtle +6pt overshoot.
                self.motion
                    .set_primary_target(target_w, target_h, CHAT_R, 0.42, 0.80);
                self.motion.set_panel_target(None);
            }
        }
    }

    fn set_mode(&mut self, mode: SpotlightMode, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_chat();
        self.mode = mode;
        self.subview = None;
        self.file_filter = FileFilter::All;
        self.search_filter = SearchFilter::All;
        self.clipboard_filter = ClipboardFilter::All;
        self.inspector_open = matches!(mode, SpotlightMode::Clipboard);
        self.query.clear();
        self.force_show_results = mode == SpotlightMode::Default;
        self.selected = 0;
        self.keyboard_selection = false;
        self.hover_row = None;
        self.results_due = None;
        self.scroll_y = 0.0;
        self.action_panel = None;
        self.prompt_dialog = None;
        self.confirm_dialog = None;
        self.editing_quick_key = None;
        self.sync_targets();
        let caret_base = if mode.has_left_icon() { 74.0 } else { 55.0 };
        self.motion.set_caret_target(caret_base, false);
        cx.notify();
        window.refresh();
    }

    fn open_subview(
        &mut self,
        subview: SpotlightSubview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reset_chat();
        self.subview = Some(subview);
        self.query.clear();
        self.selected = 0;
        self.keyboard_selection = true;
        self.hover_row = None;
        self.results_due = None;
        self.scroll_y = 0.0;
        self.action_panel = None;
        self.prompt_dialog = None;
        self.confirm_dialog = None;
        self.editing_quick_key = None;
        self.inspector_open = matches!(subview, SpotlightSubview::Snippets);
        match subview {
            SpotlightSubview::OpenWindows => self.data.refresh_open_windows(),
            SpotlightSubview::RunningProcesses => self.data.refresh_processes(),
            _ => {}
        }
        self.sync_targets();
        self.motion.set_caret_target(74.0, false);
        cx.notify();
        window.refresh();
    }

    fn exit_subview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.subview = None;
        self.query.clear();
        self.selected = 0;
        self.keyboard_selection = false;
        self.hover_row = None;
        self.scroll_y = 0.0;
        self.action_panel = None;
        self.prompt_dialog = None;
        self.confirm_dialog = None;
        self.inspector_open = matches!(self.mode, SpotlightMode::Clipboard);
        self.sync_targets();
        let caret_base = if self.mode.has_left_icon() {
            74.0
        } else {
            55.0
        };
        self.motion.set_caret_target(caret_base, false);
        cx.notify();
        window.refresh();
    }

    fn reset_chat(&mut self) {
        self.turn = None;
        self.model_list = None;
        self.picker = None;
        self.siri = SiriPhase::Inactive;
        self.history_glide = None;
        self.answers.clear();
        self.chat_input.clear();
        self.chat_scroll = gpui::ScrollHandle::new();
    }

    fn exit_siri_to_spotlight(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_chat();
        self.sync_targets();
        cx.notify();
        window.refresh();
    }

    fn current_item_count(&self) -> usize {
        let q = self.query.trim();
        if let Some(sv) = self.subview {
            return match sv {
                SpotlightSubview::EmojiPicker => self.data.emojis(q).len(),
                SpotlightSubview::OpenWindows => self.data.open_windows(q).len(),
                SpotlightSubview::RunningProcesses => self.data.running_processes(q).len(),
                SpotlightSubview::Snippets => self.data.snippets(q).len(),
                SpotlightSubview::Quicklinks => self.data.quicklinks(q).len(),
            };
        }
        match self.mode {
            SpotlightMode::Default => {
                if q.is_empty() {
                    4 + self.data.pinned_items().len().min(3)
                } else {
                    self.data.search(q, self.search_filter).len()
                }
            }
            SpotlightMode::Applications => self.data.apps(q).len(),
            SpotlightMode::Files => self.data.files(self.file_filter, q).len(),
            SpotlightMode::Actions => self.data.actions(q).len(),
            SpotlightMode::Clipboard => {
                self.data.clipboard_filtered(self.clipboard_filter, q).len()
            }
        }
    }

    fn selected_context_info(&self) -> Option<(ContextTarget, Option<String>, &'static str)> {
        let q = self.query.trim();
        if let Some(sv) = self.subview {
            return match sv {
                SpotlightSubview::EmojiPicker => {
                    let list = self.data.emojis(q);
                    list.get(self.selected).map(|e| {
                        (
                            ContextTarget::Emoji {
                                glyph: e.glyph.to_string(),
                                name: e.name.to_string(),
                            },
                            None,
                            "Paste",
                        )
                    })
                }
                SpotlightSubview::OpenWindows => {
                    let list = self.data.open_windows(q);
                    list.get(self.selected)
                        .map(|w| (ContextTarget::OpenWindow(w.hwnd), None, "Switch"))
                }
                SpotlightSubview::RunningProcesses => {
                    let list = self.data.running_processes(q);
                    list.get(self.selected).and_then(|p| {
                        p.pids
                            .first()
                            .copied()
                            .map(|pid| (ContextTarget::Process(pid), None, "Focus"))
                    })
                }
                SpotlightSubview::Snippets => {
                    let list = self.data.snippets(q);
                    list.get(self.selected).map(|s| {
                        (
                            ContextTarget::Snippet(s.id.clone()),
                            Some(s.id.clone()),
                            "Paste",
                        )
                    })
                }
                SpotlightSubview::Quicklinks => {
                    let list = self.data.quicklinks(q);
                    list.get(self.selected).map(|ql| {
                        (
                            ContextTarget::Quicklink {
                                id: ql.id.clone(),
                                url: ql.url_template.clone(),
                                custom: ql.custom,
                            },
                            Some(ql.id.clone()),
                            "Open",
                        )
                    })
                }
            };
        }

        match self.mode {
            SpotlightMode::Default => {
                if q.is_empty() {
                    if self.selected >= 4 {
                        let pinned = self.data.pinned_items();
                        pinned.get(self.selected - 4).map(|res| {
                            let target = res
                                .calc
                                .clone()
                                .map(ContextTarget::Calculator)
                                .unwrap_or_else(|| ContextTarget::SearchResult(res.kind.clone()));
                            (target, Some(res.item_id.clone()), res.primary_action_label)
                        })
                    } else {
                        None
                    }
                } else {
                    let results = self.data.search(q, self.search_filter);
                    results.get(self.selected).map(|res| {
                        let target = res
                            .calc
                            .clone()
                            .map(ContextTarget::Calculator)
                            .unwrap_or_else(|| ContextTarget::SearchResult(res.kind.clone()));
                        (target, Some(res.item_id.clone()), res.primary_action_label)
                    })
                }
            }
            SpotlightMode::Applications => {
                let apps = self.data.apps(q);
                apps.get(self.selected)
                    .map(|a| (ContextTarget::App(a.id.clone()), Some(a.id.clone()), "Open"))
            }
            SpotlightMode::Files => {
                let files = self.data.files(self.file_filter, q);
                files.get(self.selected).map(|f| {
                    let target = match &f.path {
                        Some(p) => ContextTarget::File(p.clone()),
                        None => ContextTarget::FileIndex(self.selected),
                    };
                    (target, Some(f.id.clone()), "Open")
                })
            }
            SpotlightMode::Actions => {
                let actions = self.data.actions(q);
                actions.get(self.selected).map(|a| {
                    (
                        ContextTarget::Action(a.id.clone()),
                        Some(a.id.clone()),
                        "Run",
                    )
                })
            }
            SpotlightMode::Clipboard => {
                let items = self.data.clipboard_filtered(self.clipboard_filter, q);
                items.get(self.selected).map(|c| {
                    (
                        ContextTarget::Clipboard(c.id),
                        Some(c.item_id.clone()),
                        "Paste",
                    )
                })
            }
        }
    }

    fn open_action_panel_for(
        &mut self,
        target: ContextTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut actions = self.data.context_actions(&target);
        if self.can_show_inspector_here() {
            actions.insert(
                1.min(actions.len()),
                ContextAction {
                    id: ContextActionId::TogglePreview,
                    title: if self.inspector_visible() {
                        "Hide Preview"
                    } else {
                        "Show Preview"
                    }
                    .into(),
                    icon: IconKey::Glyph(SystemGlyph::Preview),
                    shortcut: Some("Ctrl+I"),
                    destructive: false,
                    needs_confirm: false,
                    needs_input: None,
                },
            );
        }
        if actions.is_empty() {
            return;
        }
        self.editing_quick_key = None;
        self.confirm_dialog = None;
        self.prompt_dialog = None;
        self.results_due = None;
        self.action_panel = Some(ActionPanelState::open(target, actions));
        self.sync_targets();
        cx.notify();
        window.refresh();
    }

    fn toggle_action_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.action_panel.is_some() {
            self.action_panel = None;
            self.sync_targets();
            cx.notify();
            window.refresh();
            return;
        }
        if let Some((target, _, _)) = self.selected_context_info() {
            self.open_action_panel_for(target, window, cx);
        }
    }

    fn execute_action_panel_index(
        &mut self,
        act_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = &mut self.action_panel else {
            return;
        };
        let Some(act) = panel.actions.get(act_idx).cloned() else {
            return;
        };
        let target = panel.target.clone();
        self.action_panel = None;
        if act.needs_confirm {
            self.confirm_dialog = Some(ConfirmDialogState {
                title: format!("{}?", act.title),
                confirm_label: act.title,
                target,
                action_id: act.id,
            });
            self.sync_targets();
            cx.notify();
            return;
        }
        if act.id == ContextActionId::TogglePreview {
            self.inspector_open = !self.inspector_open;
            self.sync_targets();
            cx.notify();
            return;
        }
        self.sync_targets();
        self.run_context_action(target, act, window, cx);
    }

    fn run_context_action(
        &mut self,
        target: ContextTarget,
        act: ContextAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(prompt) = act.needs_input {
            self.prompt_dialog = Some(PromptDialogState::new(prompt));
            self.sync_targets();
            cx.notify();
            window.refresh();
            return;
        }
        let q = self.query.trim().to_string();
        let outcome = self.data.execute_context_action(&target, act.id, None, &q);
        self.handle_exec_outcome(outcome, window, cx);
    }

    fn submit_active_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.prompt_dialog.take() else {
            return;
        };
        self.sync_targets();
        let q = self.query.trim().to_string();
        let outcome = self
            .data
            .submit_input_prompt(&state.prompt, state.values, &q);
        self.handle_exec_outcome(outcome, window, cx);
    }

    fn handle_exec_outcome(
        &mut self,
        outcome: ExecOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            ExecOutcome::Launched => self.dismiss_from_view(window, cx),
            ExecOutcome::Shell(act) => {
                (self.on_action)(act);
                self.dismiss_from_view(window, cx);
            }
            ExecOutcome::Copied(msg) => {
                self.toast = Some((msg, Instant::now()));
                cx.notify();
                window.refresh();
            }
            ExecOutcome::Pasted(msg) => {
                self.toast = Some((msg, Instant::now()));
                self.dismiss_from_view(window, cx);
            }
            ExecOutcome::AskSiri(prompt) => {
                self.start_siri(prompt, window, cx);
            }
            ExecOutcome::Notice(msg) => {
                self.toast = Some((msg, Instant::now()));
                cx.notify();
                window.refresh();
            }
            ExecOutcome::Refresh(opt_msg) => {
                if let Some(msg) = opt_msg {
                    self.toast = Some((msg, Instant::now()));
                }
                let count = self.current_item_count();
                if count == 0 {
                    self.selected = 0;
                } else if self.selected >= count {
                    self.selected = count - 1;
                }
                self.sync_targets();
                cx.notify();
                window.refresh();
            }
            ExecOutcome::OpenMode(mode) => {
                self.set_mode(mode, window, cx);
            }
            ExecOutcome::OpenSubview(sv) => {
                self.open_subview(sv, window, cx);
            }
            ExecOutcome::SetQuery(new_q) => {
                self.subview = None;
                self.mode = SpotlightMode::Default;
                self.query = new_q;
                self.force_show_results = true;
                self.results_due = None;
                self.selected = 0;
                self.keyboard_selection = true;
                self.scroll_y = 0.0;
                self.motion.caret_last_edit = Instant::now();
                self.sync_targets();
                cx.notify();
                window.refresh();
            }
            ExecOutcome::PromptInput(prompt) => {
                self.action_panel = None;
                self.confirm_dialog = None;
                self.prompt_dialog = Some(PromptDialogState::new(prompt));
                self.sync_targets();
                cx.notify();
                window.refresh();
            }
        }
    }

    fn activate_at(
        &mut self,
        index: usize,
        shift: bool,
        ctrl: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = self.current_item_count();
        if index >= count {
            return;
        }
        self.selected = index;
        self.activate_selected(shift, ctrl, window, cx);
    }

    fn activate_selected(
        &mut self,
        shift: bool,
        ctrl: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let q = self.query.trim().to_string();
        if shift && !q.is_empty() && self.subview.is_none() {
            self.start_siri(q, window, cx);
            return;
        }

        if let Some(sv) = self.subview {
            let Some((target, _, _)) = self.selected_context_info() else {
                return;
            };
            let action_id = match (sv, ctrl) {
                (SpotlightSubview::EmojiPicker, false) => ContextActionId::PasteEmoji,
                (SpotlightSubview::EmojiPicker, true) => ContextActionId::CopyEmoji,
                (SpotlightSubview::OpenWindows, _) => ContextActionId::SwitchToWindow,
                (SpotlightSubview::RunningProcesses, _) => ContextActionId::FocusProcessWindow,
                (SpotlightSubview::Snippets, false) => ContextActionId::PasteSnippet,
                (SpotlightSubview::Snippets, true) => ContextActionId::CopySnippet,
                (SpotlightSubview::Quicklinks, false) => ContextActionId::OpenUrl,
                (SpotlightSubview::Quicklinks, true) => ContextActionId::CopyUrl,
            };
            let outcome = self
                .data
                .execute_context_action(&target, action_id, None, &q);
            self.handle_exec_outcome(outcome, window, cx);
            return;
        }

        match self.mode {
            SpotlightMode::Default => {
                if q.is_empty() {
                    if self.selected < 4 {
                        let next = match self.selected {
                            0 => SpotlightMode::Applications,
                            1 => SpotlightMode::Files,
                            2 => SpotlightMode::Actions,
                            _ => SpotlightMode::Clipboard,
                        };
                        self.set_mode(next, window, cx);
                    } else {
                        let pinned = self.data.pinned_items();
                        if let Some(res) = pinned.get(self.selected - 4) {
                            let outcome = if ctrl {
                                self.data.execute_secondary_result(res, &q)
                            } else {
                                self.data.execute_result(res, &q)
                            };
                            self.handle_exec_outcome(outcome, window, cx);
                        }
                    }
                } else {
                    let results = self.data.search(&q, self.search_filter);
                    if self.is_showing_ask_siri_pill(&results) {
                        self.start_siri(q, window, cx);
                        return;
                    }
                    if let Some(res) = results.get(self.selected) {
                        if !ctrl && self.data.result_needs_confirm(res) {
                            let target = ContextTarget::SearchResult(res.kind.clone());
                            self.confirm_dialog = Some(ConfirmDialogState {
                                title: format!("{}?", res.title),
                                confirm_label: res.title.clone(),
                                target,
                                action_id: ContextActionId::RunAction,
                            });
                            self.sync_targets();
                            cx.notify();
                            window.refresh();
                            return;
                        }
                        let outcome = if ctrl {
                            self.data.execute_secondary_result(res, &q)
                        } else {
                            self.data.execute_result(res, &q)
                        };
                        self.handle_exec_outcome(outcome, window, cx);
                    }
                }
            }
            SpotlightMode::Applications => {
                let apps = self.data.apps(&q);
                if let Some(app) = apps.get(self.selected).copied() {
                    let app_clone = app.clone();
                    let outcome = if ctrl {
                        self.data.execute_context_action(
                            &ContextTarget::App(app_clone.id.clone()),
                            ContextActionId::RevealInExplorer,
                            None,
                            &q,
                        )
                    } else {
                        self.data.execute_app(&app_clone)
                    };
                    self.handle_exec_outcome(outcome, window, cx);
                }
            }
            SpotlightMode::Files => {
                let files = self.data.files(self.file_filter, &q);
                if let Some(file) = files.get(self.selected).copied() {
                    let file_clone = file.clone();
                    let outcome = self.data.execute_file(&file_clone, ctrl);
                    self.handle_exec_outcome(outcome, window, cx);
                }
            }
            SpotlightMode::Actions => {
                let actions = self.data.actions(&q);
                if let Some(act) = actions.get(self.selected).copied() {
                    let act_clone = act.clone();
                    if act_clone.needs_confirm {
                        self.confirm_dialog = Some(ConfirmDialogState {
                            title: format!("{}?", act_clone.title),
                            confirm_label: act_clone.title.clone(),
                            target: ContextTarget::Action(act_clone.id.clone()),
                            action_id: ContextActionId::RunAction,
                        });
                        self.sync_targets();
                        cx.notify();
                        window.refresh();
                        return;
                    }
                    let outcome = self.data.execute_action(&act_clone);
                    self.handle_exec_outcome(outcome, window, cx);
                }
            }
            SpotlightMode::Clipboard => {
                let items = self.data.clipboard_filtered(self.clipboard_filter, &q);
                if let Some(item) = items.get(self.selected).copied() {
                    let id = item.id;
                    let action_id = if ctrl {
                        ContextActionId::CopyToClipboard
                    } else {
                        ContextActionId::PasteToActiveApp
                    };
                    let outcome = self.data.execute_context_action(
                        &ContextTarget::Clipboard(id),
                        action_id,
                        None,
                        &q,
                    );
                    self.handle_exec_outcome(outcome, window, cx);
                }
            }
        }
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_open {
            return;
        }
        if self.motion.closing_since.take().is_some() {
            self.motion.open_progress = 1.;
            self.sync_targets();
        }
        let ks = &event.keystroke;
        let key = ks.key.as_str();
        let ctrl = ks.modifiers.control;
        let shift = ks.modifiers.shift;
        let alt = ks.modifiers.alt;

        if self.picker.is_some() {
            self.model_key(event, cx);
            cx.notify();
            window.refresh();
            return;
        }
        if ctrl
            && key == "m"
            && self.editing_quick_key.is_none()
            && self.prompt_dialog.is_none()
            && self.action_panel.is_none()
            && self.confirm_dialog.is_none()
        {
            self.open_models(None);
            cx.notify();
            return;
        }

        // 0. Inline Prompt Dialog intercepts all keys while active
        if let Some(state) = &mut self.prompt_dialog {
            match key {
                "escape" => {
                    self.prompt_dialog = None;
                    self.sync_targets();
                }
                "tab" => {
                    if shift {
                        state.prev_field();
                    } else {
                        state.next_field();
                    }
                }
                "enter" => {
                    if shift && state.is_active_multiline() {
                        state.push_str("\n");
                    } else {
                        self.submit_active_prompt(window, cx);
                        return;
                    }
                }
                "backspace" => {
                    if ctrl {
                        state.clear_active();
                    } else {
                        state.pop_char();
                    }
                }
                "v" if ctrl && !alt => {
                    if let Some(clip) = cx.read_from_clipboard()
                        && let Some(text) = clip.text()
                    {
                        let insert = if state.is_active_multiline() {
                            text
                        } else {
                            text.replace(['\r', '\n'], " ")
                        };
                        state.push_str(&insert);
                    }
                }
                _ => {
                    if !ctrl && !alt {
                        let ch = ks
                            .key_char
                            .as_deref()
                            .or_else(|| (key == "space").then_some(" "))
                            .or_else(|| (key.len() == 1).then_some(key));
                        if let Some(s) = ch
                            && !s.chars().any(|c| c.is_control())
                        {
                            state.push_str(s);
                        }
                    }
                }
            }
            cx.notify();
            window.refresh();
            return;
        }

        // 1. Direct Destructive Confirm Dialog intercepts Enter / Esc
        if let Some(confirm) = self.confirm_dialog.take() {
            match key {
                "escape" => {
                    self.sync_targets();
                    cx.notify();
                    window.refresh();
                    return;
                }
                "enter" => {
                    self.sync_targets();
                    let q = self.query.trim().to_string();
                    let outcome = self.data.execute_context_action(
                        &confirm.target,
                        confirm.action_id,
                        None,
                        &q,
                    );
                    self.handle_exec_outcome(outcome, window, cx);
                    return;
                }
                _ => {
                    self.confirm_dialog = Some(confirm);
                    return;
                }
            }
        }

        // 2. Context Action Panel (`Ctrl+K`) intercepts keys while open
        if let Some(panel) = &mut self.action_panel {
            if ctrl && key == "i" {
                if let Some(idx) = panel
                    .actions
                    .iter()
                    .position(|a| a.id == ContextActionId::TogglePreview)
                {
                    self.execute_action_panel_index(idx, window, cx);
                }
                return;
            }
            if ctrl && key == "k" {
                self.action_panel = None;
                self.sync_targets();
                cx.notify();
                window.refresh();
                return;
            }
            match key {
                "escape" => {
                    if !panel.filter.is_empty() {
                        panel.filter.clear();
                        panel.selected = 0;
                        panel.scroll_y = 0.0;
                    } else {
                        self.action_panel = None;
                        self.sync_targets();
                    }
                }
                "up" => panel.move_selection(-1, self.motion.panel_h.target as f32),
                "down" => panel.move_selection(1, self.motion.panel_h.target as f32),
                "enter" => {
                    if let Some(act_idx) = panel.selected_action_index() {
                        self.execute_action_panel_index(act_idx, window, cx);
                        return;
                    }
                }
                "backspace" => {
                    if ctrl {
                        panel.filter.clear();
                    } else {
                        panel.filter.pop();
                    }
                    panel.selected = 0;
                    panel.scroll_y = 0.0;
                    panel.clamp_selection();
                }
                _ => {
                    if !ctrl && !alt {
                        let ch = ks
                            .key_char
                            .as_deref()
                            .or_else(|| (key == "space").then_some(" "))
                            .or_else(|| (key.len() == 1).then_some(key));
                        if let Some(s) = ch
                            && !s.chars().any(|c| c.is_control())
                        {
                            panel.filter.push_str(s);
                            panel.selected = 0;
                            panel.scroll_y = 0.0;
                            panel.clamp_selection();
                        }
                    }
                }
            }
            self.sync_targets();
            cx.notify();
            window.refresh();
            return;
        }

        // 3. Inline Quick-Key editor intercepts keys while active
        if let Some((action_id, mut draft)) = self.editing_quick_key.take() {
            match key {
                "escape" => {
                    cx.notify();
                    window.refresh();
                    return;
                }
                "enter" => {
                    let trimmed = draft.trim().to_string();
                    self.data.set_quick_key(&action_id, trimmed.clone());
                    self.toast = Some((
                        if trimmed.is_empty() {
                            "Quick key cleared".to_string()
                        } else {
                            format!("Quick key \"{trimmed}\" saved")
                        },
                        Instant::now(),
                    ));
                    cx.notify();
                    window.refresh();
                    return;
                }
                "backspace" => {
                    if draft.is_empty() {
                        self.data.set_quick_key(&action_id, String::new());
                        self.toast = Some(("Quick key cleared".to_string(), Instant::now()));
                    } else {
                        draft.pop();
                        self.editing_quick_key = Some((action_id, draft));
                    }
                    cx.notify();
                    window.refresh();
                    return;
                }
                _ => {
                    if !ctrl && !alt {
                        if let Some(ch) = &ks.key_char {
                            if !ch.chars().any(|c| c.is_control()) && draft.len() < 12 {
                                draft.push_str(ch);
                            }
                        } else if key.len() == 1 && draft.len() < 12 {
                            draft.push_str(key);
                        }
                    }
                    self.editing_quick_key = Some((action_id, draft));
                    cx.notify();
                    window.refresh();
                    return;
                }
            }
        }

        // 4. Siri Chat / Working keyboard handling
        match &self.siri {
            SiriPhase::Working { .. } => {
                if key == "escape" {
                    self.exit_siri_to_spotlight(window, cx);
                }
                return;
            }
            SiriPhase::Chat { .. } => {
                match key {
                    "escape" => {
                        if self.turn.is_some() {
                            self.stop_turn();
                        } else if !self.chat_input.is_empty() {
                            self.chat_input.clear();
                        } else {
                            self.exit_siri_to_spotlight(window, cx);
                        }
                    }
                    "enter" => {
                        self.send_chat_followup(window, cx);
                    }
                    "backspace" => {
                        if ctrl {
                            self.chat_input.clear();
                        } else {
                            self.chat_input.pop();
                        }
                        self.motion.caret_last_edit = Instant::now();
                    }
                    "v" if ctrl && !alt => {
                        if let Some(clip) = cx.read_from_clipboard()
                            && let Some(text) = clip.text()
                        {
                            let clean = text.replace(['\r', '\n'], " ");
                            self.chat_input.push_str(&clean);
                            self.motion.caret_last_edit = Instant::now();
                        }
                    }
                    _ => {
                        if !ctrl && !alt {
                            let ch = ks
                                .key_char
                                .as_deref()
                                .or_else(|| (key == "space").then_some(" "))
                                .or_else(|| (key.len() == 1).then_some(key));
                            if let Some(s) = ch
                                && !s.chars().any(|c| c.is_control())
                            {
                                self.chat_input.push_str(s);
                                self.motion.caret_last_edit = Instant::now();
                            }
                        }
                    }
                }
                if self.turn.is_none()
                    && let Some(filter) = picker::model_query(&self.chat_input).map(str::to_owned)
                {
                    self.chat_input.clear();
                    self.open_models(Some(filter));
                }
                cx.notify();
                window.refresh();
                return;
            }
            SiriPhase::Inactive => {}
        }

        // 5. Alt+1..9 instant activation of visible items 1..9
        if alt
            && !ctrl
            && key.len() == 1
            && let Some(d) = key.chars().next().and_then(|c| c.to_digit(10))
            && (1..=9).contains(&d)
        {
            self.activate_at((d - 1) as usize, false, false, window, cx);
            return;
        }

        // 6. Spotlight keyboard shortcuts (`Ctrl+K`, `Ctrl+I`, `Ctrl+P`, `Ctrl+C`, `Ctrl+Shift+C`, `F2`, `Ctrl+Del`, `Ctrl+0..4`, `Ctrl+V`)
        if ctrl && !alt {
            match key {
                "k" => {
                    self.toggle_action_panel(window, cx);
                    return;
                }
                "i" => {
                    if self.can_show_inspector_here() {
                        self.inspector_open = !self.inspector_open;
                        self.sync_targets();
                        cx.notify();
                        window.refresh();
                    }
                    return;
                }
                "p" => {
                    if let Some((target, _, _)) = self.selected_context_info() {
                        let q = self.query.trim().to_string();
                        let outcome = self.data.execute_context_action(
                            &target,
                            ContextActionId::TogglePin,
                            None,
                            &q,
                        );
                        self.handle_exec_outcome(outcome, window, cx);
                    }
                    return;
                }
                "c" => {
                    if let Some((target, _, _)) = self.selected_context_info() {
                        let acts = self.data.context_actions(&target);
                        let wanted = if shift {
                            acts.iter()
                                .find(|a| {
                                    matches!(
                                        a.id,
                                        ContextActionId::CopyPath | ContextActionId::CopyUrl
                                    )
                                })
                                .cloned()
                        } else {
                            acts.iter()
                                .find(|a| {
                                    matches!(
                                        a.id,
                                        ContextActionId::CopyToClipboard
                                            | ContextActionId::CopyFile
                                            | ContextActionId::CopyCalcVariant(0)
                                            | ContextActionId::CopySnippet
                                            | ContextActionId::CopyEmoji
                                            | ContextActionId::CopyUrl
                                            | ContextActionId::CopyPath
                                    )
                                })
                                .cloned()
                        };
                        if let Some(act) = wanted {
                            self.run_context_action(target, act, window, cx);
                            return;
                        }
                    }
                    return;
                }
                "delete" => {
                    if let Some((target, _, _)) = self.selected_context_info() {
                        let acts = self.data.context_actions(&target);
                        if let Some(act) = acts.into_iter().find(|a| a.destructive) {
                            if act.needs_confirm {
                                self.confirm_dialog = Some(ConfirmDialogState {
                                    title: format!("{}?", act.title),
                                    confirm_label: act.title,
                                    target,
                                    action_id: act.id,
                                });
                                self.sync_targets();
                                cx.notify();
                                window.refresh();
                            } else {
                                self.run_context_action(target, act, window, cx);
                            }
                            return;
                        }
                    }
                }
                "1" => {
                    self.set_mode(SpotlightMode::Applications, window, cx);
                    return;
                }
                "2" => {
                    self.set_mode(SpotlightMode::Files, window, cx);
                    return;
                }
                "3" => {
                    self.set_mode(SpotlightMode::Actions, window, cx);
                    return;
                }
                "4" => {
                    self.set_mode(SpotlightMode::Clipboard, window, cx);
                    return;
                }
                "0" => {
                    self.set_mode(SpotlightMode::Default, window, cx);
                    return;
                }
                "v" => {
                    if let Some(clip) = cx.read_from_clipboard()
                        && let Some(text) = clip.text()
                    {
                        let clean = text.replace(['\r', '\n'], " ");
                        self.query.push_str(&clean);
                        self.query_edited();
                        cx.notify();
                        window.refresh();
                    }
                    return;
                }
                _ => {}
            }
        }

        if key == "f2"
            && !ctrl
            && !alt
            && let Some((target, _, _)) = self.selected_context_info()
        {
            let acts = self.data.context_actions(&target);
            if let Some(act) = acts
                .into_iter()
                .find(|a| a.id == ContextActionId::RenameFile)
            {
                self.run_context_action(target, act, window, cx);
                return;
            }
        }

        // 7. Normal Spotlight / Subview navigation & typing
        let count = self.current_item_count();
        if matches!(key, "down" | "up" | "tab") && self.results_due.take().is_some() {
            self.sync_targets();
        }
        if matches!(key, "up" | "down")
            && self.motion.primary_h.target == ANSWER_H
            && self.subview.is_none()
            && self.mode == SpotlightMode::Default
            && let Some(idx) = self
                .data
                .search(&self.query, self.search_filter)
                .iter()
                .position(|r| r.item_id == "fallback:google")
        {
            self.selected = if self.selected == 0 { idx } else { 0 };
            self.keyboard_selection = true;
            cx.notify();
            return;
        }
        let reveal_results = matches!(key, "down" | "up")
            && count > 0
            && self.subview.is_none()
            && self.mode == SpotlightMode::Default
            && !self.force_show_results
            && (self.query.trim().is_empty()
                || self.motion.primary_h.target == ANSWER_H
                || self
                    .is_showing_ask_siri_pill(&self.data.search(&self.query, self.search_filter)));
        if reveal_results {
            self.force_show_results = true;
            self.sync_targets();
        }
        let first_navigation = reveal_results
            || (!self.keyboard_selection && self.subview.is_none() && self.query.trim().is_empty());
        if matches!(key, "up" | "down" | "left" | "right") {
            self.keyboard_selection = true;
            self.hover_row = None;
        }
        let is_grid = self.subview == Some(SpotlightSubview::EmojiPicker)
            || (self.subview.is_none() && self.mode == SpotlightMode::Files);
        let grid_cols = if self.subview == Some(SpotlightSubview::EmojiPicker) {
            EMOJI_COLS
        } else {
            self.files_cols()
        };

        match key {
            "escape" => {
                if self.mode == SpotlightMode::Default
                    && self.subview.is_none()
                    && self.force_show_results
                    && (self.query.is_empty()
                        || self
                            .data
                            .search(self.query.trim(), SearchFilter::All)
                            .first()
                            .is_some_and(|r| r.calc.is_some()))
                {
                    self.force_show_results = false;
                    self.search_filter = SearchFilter::All;
                    self.inspector_open = false;
                    self.selected = 0;
                    self.scroll_y = 0.;
                    self.keyboard_selection = false;
                    self.sync_targets();
                } else if !self.query.is_empty() {
                    self.query.clear();
                    self.search_filter = SearchFilter::All;
                    self.force_show_results = false;
                    self.selected = 0;
                    self.keyboard_selection = false;
                    self.hover_row = None;
                    self.results_due = None;
                    self.scroll_y = 0.0;
                    self.sync_targets();
                } else if self.subview.is_some() {
                    self.exit_subview(window, cx);
                    return;
                } else if self.mode != SpotlightMode::Default {
                    self.set_mode(SpotlightMode::Default, window, cx);
                    return;
                } else {
                    self.fold(window, cx);
                    return;
                }
            }
            "enter"
                if !self.force_show_results
                    && self.mode == SpotlightMode::Default
                    && self.subview.is_none()
                    && self.query.trim().is_empty() =>
            {
                self.force_show_results = true;
                self.keyboard_selection = true;
                self.sync_targets();
            }
            "enter" => {
                self.activate_selected(shift, ctrl, window, cx);
                return;
            }
            "tab" => {
                if self.subview.is_some() {
                    return;
                }
                let q = self.query.trim().to_string();
                if !q.is_empty() {
                    let results = self.data.search(&q, self.search_filter);
                    let selected_res = results.get(self.selected);
                    if let Some(completed) = self.data.tab_complete(&q, selected_res) {
                        self.query = completed;
                        self.force_show_results = true;
                        self.results_due = None;
                        self.selected = 0;
                        self.scroll_y = 0.0;
                        self.motion.caret_last_edit = Instant::now();
                        self.sync_targets();
                    } else if let Some(top) = selected_res
                        && top.tab_hint.is_some()
                    {
                        self.search_filter = match top.kind {
                            SearchResultKind::App(_) => SearchFilter::Apps,
                            SearchResultKind::File(_) => SearchFilter::Files,
                            SearchResultKind::Action(_) => SearchFilter::Actions,
                            SearchResultKind::Clipboard(_) => SearchFilter::Clipboard,
                            _ => SearchFilter::All,
                        };
                        if self.mode == SpotlightMode::Default {
                            self.force_show_results = true;
                            self.selected = 0;
                            self.sync_targets();
                        }
                    } else if self.mode == SpotlightMode::Default {
                        self.force_show_results = true;
                        self.selected = 0;
                        self.sync_targets();
                    }
                } else {
                    self.start_siri(String::new(), window, cx);
                    return;
                }
            }
            "up" => {
                if count > 0 {
                    let step = if is_grid { grid_cols } else { 1 };
                    self.selected = self.selected.saturating_sub(step);
                    self.ensure_selected_visible();
                }
            }
            "down" => {
                if count > 0 {
                    let step = if is_grid { grid_cols } else { 1 };
                    if !first_navigation {
                        self.selected = (self.selected + step).min(count - 1);
                    }
                    self.ensure_selected_visible();
                }
            }
            "left" if is_grid => {
                self.selected = self.selected.saturating_sub(1);
                self.ensure_selected_visible();
            }
            "right" if is_grid => {
                if count > 0 {
                    self.selected = (self.selected + 1).min(count - 1);
                    self.ensure_selected_visible();
                }
            }
            "backspace" => {
                if self.query.is_empty() {
                    if self.subview.is_some() {
                        self.exit_subview(window, cx);
                        return;
                    }
                    if self.mode != SpotlightMode::Default {
                        self.set_mode(SpotlightMode::Default, window, cx);
                        return;
                    }
                }
                if ctrl {
                    self.query.clear();
                } else {
                    self.query.pop();
                }
                self.query_edited();
            }
            _ => {
                if !ctrl && !alt {
                    let ch = ks
                        .key_char
                        .as_deref()
                        .or_else(|| (key == "space").then_some(" "))
                        .or_else(|| (key.len() == 1).then_some(key));
                    if let Some(s) = ch
                        && !s.chars().any(|c| c.is_control())
                    {
                        self.query.push_str(s);
                        self.query_edited();
                    }
                }
            }
        }
        cx.notify();
        window.refresh();
    }

    fn query_edited(&mut self) {
        self.force_show_results = false;
        self.selected = 0;
        self.scroll_y = 0.;
        self.keyboard_selection = false;
        self.hover_row = None;
        self.action_panel = None;
        self.motion.caret_last_edit = Instant::now();
        let root = self.mode == SpotlightMode::Default && self.subview.is_none();
        if root && let Some(filter) = picker::model_query(&self.query).map(str::to_owned) {
            self.query.clear();
            self.search_filter = SearchFilter::All;
            self.open_models(Some(filter));
            return;
        }
        if root && self.query.is_empty() {
            self.search_filter = SearchFilter::All;
            self.inspector_open = false;
        }
        let instant_mode = self.subview.is_some()
            || self.mode != SpotlightMode::Default
            || SpotlightData::is_path_query(&self.query)
            || self.query.trim_start().starts_with('>')
            || self.query.trim_start().starts_with(':')
            || self
                .data
                .search(self.query.trim(), self.search_filter)
                .first()
                .is_some_and(|r| r.calc.is_some());
        self.results_due = if !instant_mode && !self.query.trim().is_empty() {
            Some(Instant::now() + Duration::from_millis(160))
        } else {
            None
        };
        self.sync_targets();
    }

    fn ensure_selected_visible(&mut self) {
        let i = self.selected;
        if let Some(sv) = self.subview {
            let (top, row_h) = match sv {
                SpotlightSubview::EmojiPicker => {
                    (10. + (i / EMOJI_COLS) as f32 * EMOJI_ROW_H, EMOJI_ROW_H)
                }
                _ => (10. + i as f32 * ROW_H, ROW_H),
            };
            let view_h = (self.motion.panel_h.target as f32 - 36.).max(row_h);
            if i == 0 {
                self.scroll_y = 0.0;
            } else if top < self.scroll_y {
                self.scroll_y = top;
            } else if top + row_h > self.scroll_y + view_h {
                self.scroll_y = (top + row_h - view_h).max(0.0);
            }
            return;
        }
        let cols = self.files_cols();
        let (top, row_h, inset) = match self.mode {
            SpotlightMode::Default if self.query.trim().is_empty() => return,
            SpotlightMode::Default => {
                let rows = self.data.search(self.query.trim(), self.search_filter);
                (
                    result_position(&rows, i),
                    rows.get(i).map_or(ROW_H, result_row_height),
                    FILTER_H,
                )
            }
            SpotlightMode::Clipboard => (i as f32 * ROW_H, ROW_H, FILTER_H),
            SpotlightMode::Files => (grid_offset(i / cols), GRID_ROW, FILTER_H),
            SpotlightMode::Applications => (45.5 + i as f32 * APP_ROW_H, APP_ROW_H, 0.),
            SpotlightMode::Actions => {
                let actions = self.data.actions(self.query.trim());
                let sections = actions
                    .windows(2)
                    .take(i)
                    .filter(|w| w[0].section != w[1].section)
                    .count();
                (45.5 + i as f32 * ROW_H + 38. * sections as f32, ROW_H, 0.)
            }
        };
        let view_h = (self.motion.panel_h.target as f32 - inset).max(row_h);
        if i == 0 {
            self.scroll_y = 0.;
        } else if top < self.scroll_y {
            self.scroll_y = top;
        } else if top + row_h > self.scroll_y + view_h {
            self.scroll_y = (top + row_h - view_h).max(0.0);
        }
    }

    fn handle_scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.prompt_dialog.is_some() || self.confirm_dialog.is_some() {
            return;
        }
        self.history_glide = None;
        let dy: f32 = match event.delta {
            ScrollDelta::Lines(p) => -p.y * 38.0,
            ScrollDelta::Pixels(p) => -f32::from(p.y),
        };
        if self.picker.is_some() {
            self.scroll_models(dy);
            cx.notify();
            return;
        }
        if let Some(panel) = &mut self.action_panel {
            panel.scroll_y = (panel.scroll_y + dy).max(0.0);
            cx.notify();
            window.refresh();
            return;
        }
        if matches!(self.siri, SiriPhase::Chat { .. }) {
            return; // the conversation uses GPUI scrolling
        } else {
            self.scroll_y = (self.scroll_y + dy).max(0.0);
        }
        cx.notify();
        window.refresh();
    }

    fn step_frame(&mut self) -> bool {
        if !self.is_open {
            return false;
        }
        let icons_updated = self.icons.poll();
        let updated = self.data.poll_background();
        if self.results_due.is_some_and(|t| Instant::now() >= t) {
            self.results_due = None;
            self.sync_targets();
        } else if updated && self.results_due.is_none() {
            self.sync_targets();
        }

        // Expire ephemeral toast after 2.2s
        if let Some((_, at)) = &self.toast
            && at.elapsed() > Duration::from_millis(2200)
        {
            self.toast = None;
        }

        self.advance_chat();
        if let Some((started, from)) = self.history_glide
            && let SiriPhase::Chat {
                messages,
                thinking: Some(_),
                ..
            } = &self.siri
            && let Some(row) = self.chat_scroll.bounds_for_item(messages.len() - 1)
        {
            let t = crate::motion::OPEN.value(0., 1., started.elapsed());
            let target =
                (HISTORY_PEEK + f32::from(self.chat_scroll.bounds().top() - row.top())).min(0.);
            self.chat_scroll
                .set_offset(gpui::point(px(0.), px(from + (target - from) * t)));
            if t >= 1. {
                self.history_glide = None;
            }
        }
        if let SiriPhase::Working { started, .. } = &self.siri
            && self.motion.primary_w.target
                != loading_width(started.elapsed().as_secs_f32(), self.motion.reduced)
        {
            self.sync_targets();
        }
        let row = if matches!(self.siri, SiriPhase::Inactive)
            && self.subview.is_none()
            && self.mode == SpotlightMode::Default
            && self.query.is_empty()
        {
            let sel = self
                .hover_row
                .or(self.keyboard_selection.then_some(self.selected));
            sel.filter(|&r| r < 4)
        } else {
            None
        };
        self.motion.highlight(row);
        let (moving, _close_done) = self.motion.advance(&self.siri);
        let geometry = (
            f32::from(self.chat_scroll.offset().y),
            f32::from(self.chat_scroll.max_offset().y),
        );
        if geometry != self.scroll_seen.0 {
            self.scroll_seen = (geometry, Instant::now());
        }
        let bar_fading = matches!(self.siri, SiriPhase::Chat { .. })
            && (0.9..1.3).contains(&self.scroll_seen.1.elapsed().as_secs_f32());
        moving
            || bar_fading
            || icons_updated
            || updated
            || self.answers.last().is_some_and(Answer::animating)
    }

    /// Measure exact text advance using GPUI's DirectWrite text system so the glowing GPU caret
    /// aligns pixel-perfectly after the typed query.
    fn measure_text_width(&self, text: &str, font_size: f32, window: &Window) -> f64 {
        if text.is_empty() {
            return 0.0;
        }
        let run = TextRun {
            len: text.len(),
            font: if font_size == QUERY_SIZE {
                query_font()
            } else {
                ui_font(FontWeight::NORMAL)
            },
            color: hs_white(1.0),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = window.text_system().shape_line(
            SharedString::from(text.to_string()),
            px(font_size),
            &[run],
            None,
        );
        f64::from(f32::from(shaped.width))
    }

    // ─────────────────────────────────────────────────────────────────────
    // Render sub-views
    // ─────────────────────────────────────────────────────────────────────

    fn render_search_pill(
        &mut self,
        autocomplete: Option<&Autocomplete>,
        query_offset: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let has_mode_icon =
            self.picker.is_none() && (self.subview.is_some() || self.mode.has_left_icon());
        let query = self
            .picker
            .as_ref()
            .map(Picker::text)
            .unwrap_or_else(|| self.query.clone());
        let left_pad = if has_mode_icon { 34.0 } else { 22.0 };
        let show_mic = self.picker.is_none()
            && self.subview.is_none()
            && self.mode == SpotlightMode::Default
            && self.query.is_empty();
        let show_ellipsis = self.picker.is_none()
            && self.subview.is_none()
            && self.mode.has_ellipsis()
            && self.query.is_empty();

        let mut row = div()
            .w_full()
            .h(px(PILL_H as f32))
            .flex_shrink_0()
            .flex()
            .items_center()
            .pl(px(left_pad))
            .pr(px(30.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if this.action_panel.is_some() || this.confirm_dialog.is_some() {
                        this.action_panel = None;
                        this.confirm_dialog = None;
                    } else if show_mic && this.prompt_dialog.is_none() {
                        this.force_show_results = !this.force_show_results;
                    } else {
                        return;
                    }
                    this.sync_targets();
                    cx.notify();
                }),
            );

        if !has_mode_icon {
            let lens = self.icons.system_glyph_gpui(SystemGlyph::Search);
            row = row.child(
                div()
                    .flex_shrink_0()
                    .w(px(33.))
                    .child(img(ImageSource::Render(lens)).size(px(21.)).opacity(0.82)),
            );
        }

        // Mode or Subview left outline icon
        if has_mode_icon {
            let icon_img = if let Some(sv) = self.subview {
                self.icons.resolve_gpui(&sv.icon())
            } else {
                self.icons.system_glyph_gpui(self.mode.glyph())
            };
            let in_subview = self.subview.is_some();
            row = row.child(
                div()
                    .w(px(24.0))
                    .h(px(28.0))
                    .mr(px(16.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(0.60)
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, win, cx| {
                            cx.stop_propagation();
                            if in_subview {
                                this.exit_subview(win, cx);
                            } else {
                                this.set_mode(SpotlightMode::Default, win, cx);
                            }
                        }),
                    )
                    .child(
                        img(ImageSource::Render(icon_img))
                            .size(px(23.))
                            .opacity(0.8)
                            .object_fit(ObjectFit::Contain),
                    ),
            );
        }

        // Query + placeholder + inline autocomplete pill
        let mut text_group = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .overflow_hidden();

        let placeholder = if let Some(sv) = self.subview {
            sv.placeholder()
        } else {
            self.mode.placeholder()
        };

        if query.is_empty() {
            // Faint letters blurred while the pill itself fades in turn into coloured
            // blocks, so the letters come in sharp with it.
            let focus = if self.motion.reduced || self.motion.open_progress < 0.999 {
                1.
            } else {
                (self.motion.caret_last_edit.elapsed().as_secs_f32() / 0.18).min(1.)
            };
            text_group = text_group.child(
                focus_text(
                    "placeholder",
                    placeholder,
                    query_font(),
                    QUERY_SIZE,
                    30.,
                    0.52,
                    focus,
                )
                .pl(px(0.5)),
            );
        } else {
            text_group = text_group.child(
                div()
                    .text_size(px(QUERY_SIZE))
                    .line_height(px(30.0))
                    .font(query_font())
                    .text_color(hs_white(1.0))
                    .relative()
                    .left(px(-query_offset))
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .child(query.clone()),
            );
            if let Some(ac) = autocomplete.filter(|_| query_offset == 0.) {
                let is_siri = ac.is_siri;
                let available = self.motion.primary_w.value
                    - self.motion.caret_x.target
                    - if ac.top_icon.is_some() { 80. } else { 42. };
                let mut suffix = ac.suffix.trim_start().to_owned();
                if is_siri {
                    let full = format!("{suffix} {}", self.choice.provider.name());
                    if self.measure_text_width(&full, QUERY_SIZE, window) <= available {
                        suffix = full;
                    }
                    if self.measure_text_width(&suffix, QUERY_SIZE, window) > available {
                        suffix.clear();
                    }
                }
                let query_for_click = self.query.clone();
                text_group = text_group.child(
                    div()
                        .ml(px(0.5))
                        .px(px(5.0))
                        .line_height(px(30.0))
                        .surface(Surface::new(8., hs_white(if is_siri { 0. } else { 0.145 })))
                        .text_size(px(QUERY_SIZE))
                        .font(query_font())
                        .text_color(hs_white(if is_siri { 0.52 } else { 0.64 }))
                        .whitespace_nowrap()
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, win, cx| {
                                cx.stop_propagation();
                                if is_siri {
                                    this.start_siri(query_for_click.clone(), win, cx);
                                } else {
                                    this.activate_selected(false, false, win, cx);
                                }
                            }),
                        )
                        .child(focus_text(
                            "suffix",
                            suffix,
                            query_font(),
                            QUERY_SIZE,
                            30.,
                            if is_siri { 0.52 } else { 0.64 },
                            if self.motion.reduced {
                                1.
                            } else {
                                ((self.motion.caret_last_edit.elapsed().as_secs_f32()
                                    - if is_siri { 0.42 } else { 0.115 })
                                    / 0.18)
                                    .clamp(0., 1.)
                            },
                        )),
                );
            }
        }
        row = row.child(text_group);

        // Right accessory: Mic (Default empty) / Ellipsis (Files & Clipboard) / Top-hit App Icon (typing)
        if self.picker.is_some() {
            row = row.child(self.close_accessory(cx));
        } else if show_mic {
            let mic_img = self.icons.system_glyph_gpui(SystemGlyph::Mic);
            row = row.child(
                div()
                    .w(px(34.0))
                    .h(px(34.0))
                    .mr(px(0.0))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(hs_white(0.10)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, win, cx| {
                            cx.stop_propagation();
                            this.start_siri(String::new(), win, cx);
                        }),
                    )
                    .child(
                        img(ImageSource::Render(mic_img))
                            .size(px(23.0))
                            .opacity(0.53)
                            .object_fit(ObjectFit::Contain),
                    ),
            );
        } else if show_ellipsis {
            let dots_img = self.icons.system_glyph_gpui(SystemGlyph::Ellipsis);
            row = row.child(
                div()
                    .w(px(32.0))
                    .h(px(32.0))
                    .mr(px(0.0))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(hs_white(0.10)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, win, cx| {
                            cx.stop_propagation();
                            this.toggle_action_panel(win, cx);
                        }),
                    )
                    .child(
                        img(ImageSource::Render(dots_img))
                            .w(px(18.0))
                            .h(px(18.0))
                            .opacity(0.53)
                            .object_fit(ObjectFit::Contain),
                    ),
            );
        } else if self.motion.primary_h.target == ANSWER_H {
            row = row.child(
                div()
                    .id("close-answer")
                    .px(px(9.))
                    .py(px(4.))
                    .rounded(px(7.))
                    .text_size(px(12.))
                    .text_color(hs_white(0.8))
                    .bg(hs_white(0.12))
                    .hover(|s| s.bg(hs_white(0.2)))
                    .cursor_pointer()
                    .child("esc")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, win, cx| {
                            cx.stop_propagation();
                            this.query.clear();
                            this.query_edited();
                            cx.notify();
                            win.refresh();
                        }),
                    ),
            );
        } else if let Some(ac) = autocomplete {
            let accessory = if let Some(key) = &ac.top_icon_key {
                Some(result_icon(&mut self.icons, key, 32.))
            } else {
                ac.top_path
                    .as_deref()
                    .and_then(|p| self.icons.extracted_app_gpui(p))
                    .or_else(|| ac.top_icon.map(|icon| self.icons.app_gpui(icon)))
                    .map(|img| image_icon(img, 32.))
            };
            if let Some(icon) = accessory {
                row = row.child(div().size(px(32.)).mr(px(8.)).child(icon));
            }
        }

        row
    }

    fn loading_words(&self, age: f32, exit: f32) -> Div {
        let working = age < LOOKING_AT;
        let words: &[&str] = if working {
            &["Working"]
        } else {
            &["Looking", "into", "it"]
        };
        let mut line = div().flex().items_center().gap(px(4.5)).flex_shrink_0();
        for (i, &word) in words.iter().enumerate() {
            let time = if working {
                age - 0.194
            } else {
                age - LOOKING_AT - 0.118 * i as f32
            };
            let entrance = (time / if working { 0.42 } else { 0.30 }).clamp(0., 1.);
            let outgoing = if working {
                ((LOOKING_AT - age) / 0.17).min(1.)
            } else {
                1.
            };
            let focus = if self.motion.reduced {
                1.
            } else {
                entrance.min(outgoing).min(1. - exit)
            };
            let alpha = if self.motion.reduced {
                0.85
            } else {
                working_text_alpha(f64::from((age - 0.5).max(0.))) * (focus * 3.8).min(1.)
            };
            line = line.child(
                focus_text(
                    word,
                    word,
                    title_font(FontWeight::NORMAL),
                    19.,
                    26.,
                    alpha,
                    focus,
                )
                .flex_shrink_0()
                .relative()
                .left(px(5. * (1. - focus))),
            );
        }
        line
    }

    fn render_working_pill(&self, started: Instant, prompt: &str, window: &Window) -> Div {
        let age = started.elapsed().as_secs_f32();
        let base = div()
            .size_full()
            .flex()
            .items_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if age < 0.138 && !self.motion.reduced {
            let fade = (1. - age / 0.138).clamp(0., 1.);
            // Match the horizontally scrolled query, including long pastes.
            let text = prompt
                .chars()
                .rev()
                .take(110)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<String>();
            let width = self.measure_text_width(&text, QUERY_SIZE, window) as f32;
            let x = self.motion.caret_x.target as f32 - width
                + (self.motion.primary_w.value as f32 - PILL_W as f32) * 0.5;
            return base.child(
                focus_text(
                    "leaving",
                    text,
                    query_font(),
                    QUERY_SIZE,
                    30.,
                    fade,
                    fade.sqrt(),
                )
                .flex_shrink_0()
                .relative()
                .left(px(x)),
            );
        }
        base.pl(px(58.)).child(self.loading_words(age, 0.))
    }

    fn render_siri_chat(&mut self, window: &Window) -> Div {
        let SiriPhase::Chat {
            entered,
            messages,
            thinking,
            ..
        } = &self.siri
        else {
            unreachable!()
        };
        let entered = *entered;
        let thinking_age = thinking.map(|t| t.elapsed().as_secs_f32());
        let input_width = self.measure_text_width(&self.chat_input, 13.5, window) as f32;
        let since_open = entered.elapsed().as_secs_f32();
        let reveal = if self.motion.reduced {
            1.
        } else {
            ((since_open - 0.085) / 0.18).clamp(0., 1.)
        };
        let controls = &self.chat_controls;
        let caret_age = self.motion.caret_last_edit.elapsed().as_secs_f32();
        let blink = if caret_age < 0.45 {
            1.
        } else {
            (0.5 + 0.88 * ((caret_age - 0.45) * std::f32::consts::TAU / 1.12).cos()).clamp(0., 1.)
        };
        let available = (self.motion.primary_w.value as f32 - 157.).max(1.);
        let offset = (input_width - available).max(0.);

        let outgoing = messages
            .first()
            .filter(|first| first.sent_at < entered && since_open < 0.19 && !self.motion.reduced)
            .map(|first| {
                let exit = since_open / 0.19;
                div()
                    .absolute()
                    .left(px(58. + exit * 10.))
                    .top(px(13.5))
                    .opacity(1. - exit)
                    .child(
                        self.loading_words(
                            entered.duration_since(first.sent_at).as_secs_f32(),
                            exit,
                        ),
                    )
            });
        let mut flying = None;
        let composer_alpha = if self.motion.reduced {
            1.
        } else {
            thinking_age.map_or(1., |age| ((age - 0.09) / 0.13).clamp(0., 1.))
        };
        let mut msg_list = div()
            .id("siri-history")
            .flex_1()
            .min_h_0()
            .w_full()
            .px(px(30.))
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&self.chat_scroll);
        for (i, msg) in messages.iter().enumerate() {
            let age = msg.sent_at.elapsed().as_secs_f32();
            if msg.is_user {
                let initial = i == 0 && msg.sent_at < entered;
                // Turns land at 84pt; the end of the last reply stays visible above.
                let landing = if initial { 8. } else { 84. };
                let top = if initial { 8. } else { 84. - HISTORY_PEEK };
                let beneath_controls = initial && self.chat_scroll.offset().y >= px(-1.);
                let moving =
                    !self.motion.reduced && !initial && age < 0.60 && i + 1 == messages.len();
                if moving {
                    // Travel above the history clip. Retain the final row in
                    // layout so the scroll position and spinner have a real anchor.
                    let up = send_progress(age);
                    let gather = ((age - 0.035) / 0.22).clamp(0., 1.);
                    let gather = gather * gather * (3. - 2. * gather);
                    let w = self.motion.primary_w.value as f32;
                    let field = (w - 129.).max(40.);
                    let start = self.motion.primary_h.value as f32 - 50.;
                    let remaining = 1. - gather;
                    let min = field.min(302.) * remaining + 34. * gather;
                    let right = 30. + 34.5 * remaining;
                    flying = Some(
                        chat::bubble(msg.text.clone(), gather)
                            .absolute()
                            .min_w(px(min))
                            .right(px(right))
                            .top(px(start + (landing - start) * up))
                            .opacity(0.48 + 0.52 * gather),
                    );
                }
                msg_list = msg_list.child(
                    div()
                        .w_full()
                        .flex_shrink_0()
                        .flex()
                        .justify_end()
                        .pr(px(if initial { 32. } else { 0. }))
                        .pt(px(top))
                        .opacity(if moving {
                            0.
                        } else if beneath_controls && !self.motion.reduced {
                            0.48 * ((since_open - 0.135) / 0.095).clamp(0., 1.)
                        } else if beneath_controls {
                            0.48
                        } else {
                            1.
                        })
                        .child(chat::bubble(msg.text.clone(), 1.)),
                );
            } else {
                let width = (self.motion.primary_w.target as f32 - 60.).max(40.);
                let reveal_age = if self.motion.reduced {
                    f32::MAX
                } else {
                    age - if i == 1 { 0.09 } else { 0.055 }
                };
                self.answers.resize_with(messages.len(), Answer::default);
                let body = self.answers[i].render(&msg.text, width, reveal_age, window);
                msg_list = msg_list.child(div().w_full().flex_shrink_0().pt(px(39.)).child(body));
            }
        }
        if let Some(age) = thinking_age {
            let enter = if self.motion.reduced {
                1.
            } else {
                send_progress(age)
            };
            let cycle = (age - 0.94).max(0.);
            let index = (cycle / 1.8) as usize;
            let labels = ["Working", "Looking into it", "Thinking"];
            let t = (cycle - index as f32 * 1.8) / 0.36;
            let p = if self.motion.reduced {
                1.
            } else {
                let x = t.clamp(0., 1.);
                x * x * (3. - 2. * x)
            };
            let mut status = div()
                .opacity(self.turn.as_ref().map_or(1., Turn::opacity))
                .h(px(61.))
                .w_full()
                .flex_shrink_0()
                .relative()
                .top(px((1. - enter) * 44.));
            if index > 0 && p < 1. {
                status = status.child(
                    div()
                        .absolute()
                        .left(px(46.))
                        .top(px(43. - 20. * p))
                        .opacity(1. - p)
                        .child(focus_text(
                            "was",
                            labels[(index - 1) % 3],
                            ui_font(FontWeight::NORMAL),
                            16.,
                            22.,
                            0.65,
                            1. - p,
                        )),
                );
            }
            msg_list = msg_list.child(
                status.child(
                    div()
                        .absolute()
                        .left(px(46.))
                        .top(px(43. + 13. * (1. - p)))
                        .opacity(p)
                        .child(focus_text(
                            "is",
                            labels[index % 3],
                            ui_font(FontWeight::NORMAL),
                            16.,
                            22.,
                            0.65,
                            p,
                        )),
                ),
            );
        }
        // Allow a new turn to settle just below the buttons, with earlier turns
        // still accessible by scrolling back through the same view.
        // Fill only the *unused* part of the final turn. A long reply
        // should end just above the composer without a page of blank scroll.
        let mut bottom = 18.;
        if messages.len() > 2 || thinking_age.is_some() {
            let body_height = if thinking_age.is_some() {
                61.
            } else {
                self.answers.last().map_or(0., |a| a.height() + 39.)
            };
            bottom = (self.motion.primary_h.value as f32 - 174. - body_height).max(bottom);
        }
        msg_list = msg_list.child(div().h(px(bottom)).flex_shrink_0());

        let chat = div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .opacity(reveal)
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(msg_list)
            .children(
                scrollbar(
                    &self.chat_scroll,
                    (self.motion.primary_h.value as f32 - 80.).max(0.),
                )
                .map(|s| {
                    let idle = self.scroll_seen.1.elapsed().as_secs_f32();
                    s.mt(px(16.))
                        .mr(px(4.))
                        .opacity((1. - (idle - 1.) / 0.25).clamp(0., 1.))
                }),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .px(px(16.))
                    .pt(px(16.))
                    .flex()
                    .justify_between()
                    .child(chat_button(&controls.close))
                    .child(chat_button(&controls.expand)),
            )
            .child(
                div()
                    .w_full()
                    .px(px(16.))
                    .pb(px(16.))
                    .pt(px(6.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(12.5))
                    .child(chat_button(&controls.add))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h(px(36.))
                            .child(controls.field.element())
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left(px(13.))
                                    .opacity(composer_alpha)
                                    .right(px(12.))
                                    .overflow_hidden()
                                    .flex()
                                    .items_center()
                                    .child(
                                        div()
                                            .relative()
                                            .left(px(-offset))
                                            .flex_shrink_0()
                                            .text_size(px(13.5))
                                            .line_height(px(18.))
                                            .font(ui_font(FontWeight::NORMAL))
                                            .whitespace_nowrap()
                                            .text_color(if self.chat_input.is_empty() {
                                                hs_white(0.43)
                                            } else {
                                                hs_white(0.98)
                                            })
                                            .child(if self.chat_input.is_empty() {
                                                format!("Ask {}", self.choice.provider.name())
                                            } else {
                                                self.chat_input.clone()
                                            }),
                                    )
                                    .child(
                                        div()
                                            .absolute()
                                            .left(px(input_width - offset))
                                            .top(px(9.5))
                                            .w(px(1.5))
                                            .h(px(17.))
                                            .surface(Surface::new(0.75, hs_white(0.61 * blink))),
                                    ),
                            ),
                    )
                    .child(chat_button(&controls.mic)),
            )
            .children(flying);
        div().size_full().relative().children(outgoing).child(chat)
    }

    fn render_default_panel(&mut self, cx: &mut Context<Self>) -> Div {
        let pinned = self.data.pinned_items();
        let cat_h = DEFAULT_PANEL_H as f32;

        let mut categories = div()
            .w_full()
            .h(px(cat_h))
            .flex_shrink_0()
            .relative()
            .py(px(11.0))
            .px(px(10.0))
            .flex()
            .flex_col()
            .justify_between()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            });

        let a = self.motion.selection_alpha.value.clamp(0., 1.) as f32;
        if a > 0.001 {
            let h = ((cat_h - 22.) / 4.).max(1.);
            categories = categories.child(
                div()
                    .absolute()
                    .left(px(10.))
                    .right(px(10.))
                    .top(px(11. + h * self.motion.selection_y.value as f32))
                    .h(px(h))
                    .surface(Surface::new(24., hs_white(0.115 * a))),
            );
        }
        for (idx, mode) in SpotlightMode::ALL_CATEGORIES.into_iter().enumerate() {
            let icon_img = self.icons.system_glyph_gpui(mode.glyph());
            let label = mode.label();
            let shortcut = mode.shortcut_label(self.data.is_demo());
            categories = categories.child(
                div()
                    .id(("default-row", idx))
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .pl(px(22.0))
                    .pr(px(26.0))
                    .flex()
                    .items_center()
                    .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                        if *over {
                            this.hover_row = Some(idx);
                            this.keyboard_selection = false;
                            this.selected = idx;
                        } else if this.hover_row == Some(idx) {
                            this.hover_row = None;
                            this.selected = 0;
                        }
                        cx.notify();
                    }))
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.hover_row != Some(idx) {
                            this.hover_row = Some(idx);
                            this.keyboard_selection = false;
                            this.selected = idx;
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, win, cx| {
                            cx.stop_propagation();
                            this.set_mode(mode, win, cx);
                        }),
                    )
                    .child(
                        img(ImageSource::Render(icon_img))
                            .size(px(23.))
                            .opacity(0.8)
                            .object_fit(ObjectFit::Contain),
                    )
                    .child(
                        div()
                            .ml(px(25.0))
                            .flex_1()
                            .text_size(px(17.0))
                            .line_height(px(22.0))
                            .font(title_font(FontWeight::MEDIUM))
                            .text_color(hs_white(0.98))
                            .child(label),
                    )
                    .child(
                        div()
                            .text_size(px(15.0))
                            .line_height(px(22.0))
                            .font(ui_font(FontWeight::NORMAL))
                            .text_color(hs_white(0.44))
                            .child(shortcut),
                    ),
            );
        }

        let mut container = div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(categories);

        if !pinned.is_empty() {
            let pin_glyph = self.icons.resolve_gpui(&IconKey::Glyph(SystemGlyph::Pin));
            let mut pin_sec = div()
                .w_full()
                .flex_1()
                .min_h_0()
                .px(px(10.0))
                .pb(px(6.0))
                .flex()
                .flex_col()
                .child(section_title("Pinned", false));

            for (pi, res) in pinned.into_iter().take(3).enumerate() {
                let row_idx = 4 + pi;
                let is_sel = self.selected == row_idx && self.keyboard_selection;
                let pinned_icon = result_icon(&mut self.icons, &res.icon_key, 30.);
                let target = ContextTarget::SearchResult(res.kind.clone());
                let res_click = res.clone();

                pin_sec = pin_sec.child(
                    div()
                        .id(("pinned-default", pi))
                        .w_full()
                        .h(px(52.0))
                        .flex_shrink_0()
                        .pl(px(15.5))
                        .pr(px(12.0))
                        .selection(25., is_sel)
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, win, cx| {
                                cx.stop_propagation();
                                let outcome = this.data.execute_result(&res_click, "");
                                this.handle_exec_outcome(outcome, win, cx);
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, _, win, cx| {
                                cx.stop_propagation();
                                this.selected = row_idx;
                                this.keyboard_selection = true;
                                this.open_action_panel_for(target.clone(), win, cx);
                            }),
                        )
                        .child(pinned_icon)
                        .child(
                            div()
                                .ml(px(14.0))
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(px(15.5))
                                        .line_height(px(20.0))
                                        .font(title_font(FontWeight::MEDIUM))
                                        .text_color(hs_white(0.98))
                                        .truncate()
                                        .child(res.title),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.5))
                                        .line_height(px(16.0))
                                        .font(ui_font(FontWeight::NORMAL))
                                        .text_color(hs_white(0.58))
                                        .truncate()
                                        .child(res.subtitle),
                                ),
                        )
                        .child(
                            img(ImageSource::Render(pin_glyph.clone()))
                                .size(px(12.0))
                                .opacity(0.45)
                                .object_fit(ObjectFit::Contain),
                        ),
                );
            }
            container = container.child(pin_sec);
        }

        container
    }

    fn render_show_results_pill(&mut self, cx: &mut Context<Self>) -> Div {
        let badge_img = if self.motion.primary_h.target == ANSWER_H {
            let results = self.data.search(self.query.trim(), self.search_filter);
            results
                .first()
                .map(|r| result_icon(&mut self.icons, &r.icon_key, 20.))
        } else {
            None
        }
        .unwrap_or_else(|| image_icon(self.icons.system_glyph_gpui(SystemGlyph::Search), 20.));
        div()
            .size_full()
            .px(px(14.0))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, win, cx| {
                    cx.stop_propagation();
                    this.force_show_results = true;
                    this.sync_targets();
                    cx.notify();
                    win.refresh();
                }),
            )
            .child(badge_img)
            .child(
                div()
                    .whitespace_nowrap()
                    .text_size(px(13.5))
                    .font(ui_font(FontWeight::MEDIUM))
                    .text_color(hs_white(0.96))
                    .child("Show Results"),
            )
    }

    fn render_applications_panel(&mut self, cx: &mut Context<Self>) -> Div {
        let apps = self.data.apps(self.query.trim());
        let view_h = (self.motion.panel_h.value as f32).max(120.0);
        if apps.is_empty() {
            return empty_list("No applications found");
        }
        let max_scroll = (64.0 + apps.len() as f32 * APP_ROW_H - view_h).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, max_scroll);
        let mut content = div()
            .w_full()
            .px(px(10.0))
            .flex()
            .flex_col()
            .child(section_title("Applications", true));
        let mut top = 45.5 - self.scroll_y;
        for (idx, &app) in apps.iter().enumerate() {
            top += APP_ROW_H;
            if top < 0. || top > view_h + APP_ROW_H {
                content = content.child(div().flex_shrink_0().h(px(APP_ROW_H)));
                continue;
            }
            let is_sel =
                self.selected == idx && (self.keyboard_selection || !self.query.trim().is_empty());
            let icon_img = self.icons.resolve_gpui(&app.icon_key);
            let app_clone = app.clone();
            let target = ContextTarget::App(app.id.clone());
            let is_pinned = self.data.is_pinned(&app.id);

            let mut row = div()
                .id(("app-row", idx))
                .w_full()
                .h(px(APP_ROW_H))
                .flex_shrink_0()
                .pl(px(15.5))
                .pr(px(10.0))
                .selection(25., is_sel)
                .flex()
                .items_center()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, win, cx| {
                        cx.stop_propagation();
                        let outcome = this.data.execute_app(&app_clone);
                        this.handle_exec_outcome(outcome, win, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, win, cx| {
                        cx.stop_propagation();
                        this.selected = idx;
                        this.keyboard_selection = true;
                        this.open_action_panel_for(target.clone(), win, cx);
                    }),
                )
                .child(
                    div()
                        .w(px(31.))
                        .h(px(31.))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .child(
                            img(ImageSource::Render(icon_img))
                                .w(px(31.))
                                .h(px(31.))
                                .object_fit(ObjectFit::Contain),
                        ),
                )
                .child(
                    div()
                        .ml(px(16.))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(16.5))
                        .line_height(px(22.))
                        .font(title_font(FontWeight::MEDIUM))
                        .text_color(hs_white(0.98))
                        .child(app.name.clone()),
                );

            if is_pinned {
                let pin_glyph = self.icons.resolve_gpui(&IconKey::Glyph(SystemGlyph::Pin));
                row = row.child(
                    img(ImageSource::Render(pin_glyph))
                        .mr(px(6.0))
                        .size(px(12.0))
                        .opacity(0.45)
                        .object_fit(ObjectFit::Contain),
                );
            }
            if let Some(qk) = &app.quick_key {
                row = row.child(
                    div()
                        .mr(px(6.0))
                        .px(px(6.5))
                        .py(px(1.5))
                        .text_size(px(11.0))
                        .font(ui_font(FontWeight::MEDIUM))
                        .text_color(hs_white(0.78))
                        .child(qk.clone()),
                );
            } else if is_sel && let Some(hint) = &app.search_hint {
                row = row.child(render_tab_hint(hint));
            }
            content = content.child(row);
        }

        wrap_with_scrollbar(content, self.scroll_y, max_scroll, view_h)
    }

    fn render_actions_panel(&mut self, cx: &mut Context<Self>) -> Div {
        let actions = self.data.actions(self.query.trim());
        let view_h = (self.motion.panel_h.value as f32).max(120.0);
        if actions.is_empty() {
            return empty_list("No actions found");
        }
        let section_count = actions
            .windows(2)
            .filter(|pair| pair[0].section != pair[1].section)
            .count();
        let max_scroll =
            (64.0 + actions.len() as f32 * ROW_H + 38.0 * section_count as f32 - view_h).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, max_scroll);
        let mut content = div().w_full().px(px(10.0)).flex().flex_col();

        let mut top = -self.scroll_y;
        for (idx, &act) in actions.iter().enumerate() {
            if idx == 0 || actions[idx - 1].section != act.section {
                content = content.child(section_title(act.section, idx == 0));
                top += if idx == 0 { 45.5 } else { 38.0 };
            }
            top += ROW_H;
            if top < 0.0 || top > view_h + ROW_H {
                content = content.child(div().flex_shrink_0().h(px(ROW_H)));
                continue;
            }
            let is_sel =
                self.selected == idx && (self.keyboard_selection || !self.query.trim().is_empty());
            let icon_img = self.icons.resolve_gpui(&act.icon_key);
            let act_clone = act.clone();
            let act_id = act.id.clone();
            let existing_qk = act.quick_key.clone().unwrap_or_default();
            let target = ContextTarget::Action(act.id.clone());

            let is_editing = self
                .editing_quick_key
                .as_ref()
                .is_some_and(|(id, _)| id == &act.id);
            let qk_label = if is_editing {
                let draft = self
                    .editing_quick_key
                    .as_ref()
                    .map(|(_, d)| d.as_str())
                    .unwrap_or("");
                if draft.is_empty() {
                    "Type alias…".to_string()
                } else {
                    format!("{draft}│")
                }
            } else if let Some(qk) = &act.quick_key {
                qk.clone()
            } else {
                "Set Quick Key…".to_string()
            };

            let row = div()
                .id(("action-row", idx))
                .w_full()
                .h(px(ROW_H))
                .flex_shrink_0()
                .pl(px(15.5))
                .pr(px(10.0))
                .selection(25., is_sel)
                .flex()
                .items_center()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, win, cx| {
                        cx.stop_propagation();
                        if act_clone.needs_confirm {
                            this.confirm_dialog = Some(ConfirmDialogState {
                                title: format!("{}?", act_clone.title),
                                confirm_label: act_clone.title.clone(),
                                target: ContextTarget::Action(act_clone.id.clone()),
                                action_id: ContextActionId::RunAction,
                            });
                            this.sync_targets();
                            cx.notify();
                            win.refresh();
                            return;
                        }
                        let outcome = this.data.execute_action(&act_clone);
                        this.handle_exec_outcome(outcome, win, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, win, cx| {
                        cx.stop_propagation();
                        this.selected = idx;
                        this.keyboard_selection = true;
                        this.open_action_panel_for(target.clone(), win, cx);
                    }),
                )
                .child(
                    div()
                        .w(px(36.5))
                        .h(px(36.5))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(image_icon(
                            icon_img,
                            if matches!(act.icon_key, IconKey::Glyph(_)) {
                                23.
                            } else {
                                32.
                            },
                        )),
                )
                .child(
                    div()
                        .ml(px(17.0))
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(17.0))
                                .line_height(px(22.0))
                                .font(title_font(FontWeight::MEDIUM))
                                .text_color(if act.destructive {
                                    hs_hex(0xFF8080, 0.96)
                                } else {
                                    hs_white(1.0)
                                })
                                .truncate()
                                .child(act.title.clone()),
                        )
                        .children(
                            (!matches!(act.target, super::data::ActionTarget::WindowLayout(_)))
                                .then(|| {
                                    div()
                                        .text_size(px(14.0))
                                        .line_height(px(21.0))
                                        .font(ui_font(FontWeight::NORMAL))
                                        .text_color(hs_white(0.57))
                                        .truncate()
                                        .child(act.subtitle.clone())
                                }),
                        ),
                )
                .children((is_editing || act.quick_key.is_some() || is_sel).then(|| {
                    div()
                        .id(("qk-btn", idx))
                        .px(px(6.5))
                        .h(px(20.0))
                        .surface(
                            Surface::new(7., hs_white(if is_editing { 0.13 } else { 0. }))
                                .hover(hs_white(0.22)),
                        )
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(11.5))
                        .line_height(px(17.0))
                        .font(ui_font(if is_editing || act.quick_key.is_some() {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        }))
                        .text_color(hs_white(if is_editing || act.quick_key.is_some() {
                            0.94
                        } else {
                            0.44
                        }))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, win, cx| {
                                cx.stop_propagation();
                                this.selected = idx;
                                this.editing_quick_key =
                                    Some((act_id.clone(), existing_qk.clone()));
                                cx.notify();
                                win.refresh();
                            }),
                        )
                        .child(qk_label)
                }));

            content = content.child(row);
        }

        wrap_with_scrollbar(content, self.scroll_y, max_scroll, view_h)
    }

    fn render_clipboard_panel(&mut self, cx: &mut Context<Self>) -> Div {
        let items = self
            .data
            .clipboard_filtered(self.clipboard_filter, self.query.trim());
        let view_h = (self.motion.panel_h.value as f32 - FILTER_H).max(120.0);

        // Category filter chips (`All`, `Text`, `Links`, `Images`, `Colors`, `Pinned`)
        let chips = filter_strip(
            ClipboardFilter::ALL,
            self.clipboard_filter,
            ClipboardFilter::label,
            cx,
            |this, f| {
                this.clipboard_filter = f;
            },
        );

        if items.is_empty() {
            return div().size_full().flex().flex_col().child(chips).child(
                div()
                    .flex_1()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(15.))
                    .font(ui_font(FontWeight::MEDIUM))
                    .text_color(hs_white(0.58))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(if self.query.is_empty() {
                        "No clipboard items"
                    } else {
                        "No matches"
                    }),
            );
        }
        let total = items.len();
        let max_scroll = ((total as f32 * ROW_H + 18.0) - view_h).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, max_scroll);
        let copy_glyph = self.icons.system_glyph_gpui(SystemGlyph::Copy);
        let pin_glyph = self.icons.resolve_gpui(&IconKey::Glyph(SystemGlyph::Pin));

        let mut content = div()
            .w_full()
            .pt(px(2.0))
            .pb(px(14.0))
            .px(px(10.0))
            .flex()
            .flex_col();

        for (idx, item) in items.iter().enumerate() {
            let is_sel = self.selected == idx
                && (self.keyboard_selection || !self.query.trim().is_empty() || idx == 0);
            let preview_img = match item.kind {
                ClipboardKind::Color(rgb) => swatch(rgb, 32.).into_any_element(),
                _ => image_icon(self.icons.clipboard_preview_gpui(item), 32.),
            };
            let badge = item
                .source_exe
                .as_deref()
                .and_then(|p| self.icons.extracted_app_gpui(p))
                .or_else(|| (item.source_badge == "T3").then(|| self.icons.t3_badge()));
            let item_id = item.id;
            let is_pinned = item.pinned;
            let mut row = div()
                .id(("clip-row", idx))
                .w_full()
                .h(px(ROW_H))
                .flex_shrink_0()
                .pl(px(14.0))
                .pr(px(10.0))
                .selection(25., is_sel)
                .flex()
                .items_center()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, win, cx| {
                        cx.stop_propagation();
                        this.selected = idx;
                        let action_id = if ev.modifiers.control {
                            ContextActionId::CopyToClipboard
                        } else {
                            ContextActionId::PasteToActiveApp
                        };
                        let outcome = this.data.execute_context_action(
                            &ContextTarget::Clipboard(item_id),
                            action_id,
                            None,
                            "",
                        );
                        this.handle_exec_outcome(outcome, win, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, win, cx| {
                        cx.stop_propagation();
                        this.selected = idx;
                        this.keyboard_selection = true;
                        this.open_action_panel_for(ContextTarget::Clipboard(item_id), win, cx);
                    }),
                )
                .child(
                    div()
                        .relative()
                        .w(px(36.5))
                        .h(px(36.5))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(preview_img)
                        .children(badge.map(|icon| {
                            div().absolute().right_0().bottom_0().size(px(14.)).child(
                                img(ImageSource::Render(icon))
                                    .size_full()
                                    .object_fit(ObjectFit::Contain),
                            )
                        })),
                )
                .child(
                    div()
                        .ml(px(15.0))
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(16.0))
                                .line_height(px(21.0))
                                .font(title_font(FontWeight::MEDIUM))
                                .text_color(hs_white(1.0))
                                .truncate()
                                .child(item.title.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(13.5))
                                .line_height(px(19.0))
                                .font(ui_font(FontWeight::NORMAL))
                                .text_color(hs_white(0.57))
                                .truncate()
                                .child(item.subtitle.clone()),
                        ),
                );

            if is_pinned {
                row = row.child(
                    img(ImageSource::Render(pin_glyph.clone()))
                        .mr(px(6.0))
                        .size(px(12.0))
                        .opacity(0.55)
                        .object_fit(ObjectFit::Contain),
                );
            }

            // 26×26 circular glass Copy button
            row = row.child(
                div()
                    .id(("copy-btn", idx))
                    .w(px(26.5))
                    .h(px(26.5))
                    .mr(px(4.0))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(hs_white(0.135))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(hs_white(0.26)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, win, cx| {
                            cx.stop_propagation();
                            if let Some(copied) = this.data.copy_clipboard_item(item_id) {
                                this.toast = Some((format!("Copied \"{copied}\""), Instant::now()));
                                cx.notify();
                                win.refresh();
                            }
                        }),
                    )
                    .child(
                        img(ImageSource::Render(copy_glyph.clone()))
                            .w(px(13.0))
                            .h(px(13.0))
                            .object_fit(ObjectFit::Contain),
                    ),
            );

            content = content.child(row);
        }

        div().size_full().flex().flex_col().child(chips).child(
            div()
                .flex_1()
                .w_full()
                .overflow_hidden()
                .child(wrap_with_scrollbar(
                    content,
                    self.scroll_y,
                    max_scroll,
                    view_h,
                )),
        )
    }

    fn render_files_panel(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let files: Vec<FileEntry> = self
            .data
            .files(self.file_filter, self.query.trim())
            .into_iter()
            .cloned()
            .collect();
        let cols = self.files_cols();
        let indexed: Vec<_> = files.into_iter().enumerate().collect();
        let (top_items, recent_items) = indexed.split_at(indexed.len().min(cols));

        let top_rows = top_items.len().div_ceil(cols);
        let rec_rows = recent_items.len().div_ceil(cols);
        let view_h = (self.motion.panel_h.value as f32 - FILTER_H).max(120.0);
        let total_content_h = 10.0 + (top_rows + rec_rows) as f32 * GRID_ROW + 46.0;
        let max_scroll = (total_content_h - view_h).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, max_scroll);

        // Five equal filters across the grid.
        let chips = filter_strip(
            FileFilter::ALL,
            self.file_filter,
            FileFilter::label,
            cx,
            |this, f| {
                this.file_filter = f;
            },
        );

        // Scrollable file grid container
        let mut grid_body = div()
            .w_full()
            .pt(px(6.0))
            .pb(px(8.0))
            .px(px(18.0))
            .flex()
            .flex_col();

        grid_body = self.push_file_grid_rows(grid_body, top_items, cols, window, cx);

        if !recent_items.is_empty() {
            grid_body = grid_body
                .child(div().h(px(1.0)).w_full().bg(hs_white(0.18)))
                .child(
                    div()
                        .h(px(41.0))
                        .flex()
                        .items_center()
                        .text_size(px(13.0))
                        .font(ui_font(FontWeight::SEMIBOLD))
                        .text_color(hs_white(0.62))
                        .child("Recents"),
                );
            grid_body = self.push_file_grid_rows(grid_body, recent_items, cols, window, cx);
        }

        div()
            .size_full()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(chips)
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .child(wrap_with_scrollbar(
                        grid_body,
                        self.scroll_y,
                        max_scroll,
                        view_h,
                    )),
            )
    }

    fn push_file_grid_rows(
        &mut self,
        mut parent: Div,
        items: &[(usize, FileEntry)],
        cols: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let content_w = if self.inspector_visible() {
            (self.motion.panel_w.target as f32 - preview::INSPECTOR_W - 36.0).max(240.0)
        } else {
            (self.motion.panel_w.target as f32 - 36.0).max(240.0)
        };
        for chunk in items.chunks(cols) {
            let index = chunk[0].0 / cols;
            let y = grid_offset(index) - self.scroll_y;
            let mut row = div()
                .w_full()
                .h(px(GRID_ROW))
                .flex_shrink_0()
                .flex()
                .items_start();
            // Don't request thumbnails for files far outside the viewport.
            if y < -GRID_ROW || y > self.motion.panel_h.value as f32 {
                parent = parent.child(row);
                continue;
            }
            for (idx, file) in chunk {
                let idx = *idx;
                let is_sel = self.selected == idx
                    && (self.keyboard_selection || !self.query.trim().is_empty());
                let thumb = self.icons.file_thumb_gpui(file);
                let file_clone = file.clone();
                let target = match &file.path {
                    Some(p) => ContextTarget::File(p.clone()),
                    None => ContextTarget::FileIndex(idx),
                };
                let width = (content_w / cols as f32 - 14.).max(26.);
                let caption = file_caption(&file.name, width, window);
                row = row.child(
                    div()
                        .id(("file-tile", idx))
                        .flex_1()
                        .min_w_0()
                        .py(px(6.0))
                        .px(px(4.0))
                        .selection(16., is_sel)
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(9.0))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, win, cx| {
                                cx.stop_propagation();
                                this.selected = idx;
                                let outcome =
                                    this.data.execute_file(&file_clone, ev.modifiers.control);
                                this.handle_exec_outcome(outcome, win, cx);
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, _, win, cx| {
                                cx.stop_propagation();
                                this.selected = idx;
                                this.keyboard_selection = true;
                                this.open_action_panel_for(target.clone(), win, cx);
                            }),
                        )
                        .child(
                            div()
                                .relative()
                                .w(px(64.0))
                                .h(px(64.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    img(ImageSource::Render(thumb))
                                        .size(px(60.0))
                                        .object_fit(ObjectFit::Contain),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .line_clamp(2)
                                .max_h(px(40.0))
                                .overflow_hidden()
                                .text_center()
                                .text_size(px(13.0))
                                .line_height(px(19.))
                                .font(ui_font(FontWeight::MEDIUM))
                                .text_color(hs_white(0.98))
                                .child(caption),
                        ),
                );
            }
            // Pad incomplete final row so column widths remain perfectly aligned
            for _ in chunk.len()..cols {
                row = row.child(div().flex_1());
            }
            parent = parent.child(row);
        }
        parent
    }

    fn render_search_results_panel(
        &mut self,
        results: &[SearchResult],
        cx: &mut Context<Self>,
    ) -> Div {
        let view_h = (self.motion.panel_h.target as f32 - FILTER_H).max(1.);
        let max_scroll = (result_content_height(results) - view_h).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, max_scroll);

        // Top scrollable filter chip row (`All`, `Apps`, `Files`, `Actions`, `Clipboard`)
        let chips = filter_strip(
            SearchFilter::ALL,
            self.search_filter,
            SearchFilter::label,
            cx,
            |this, f| {
                this.search_filter = f;
            },
        );

        let mut list = div()
            .w_full()
            .pt(px(0.0))
            .pb(px(12.0))
            .px(px(10.0))
            .flex()
            .flex_col();

        let pin_glyph = self.icons.resolve_gpui(&IconKey::Glyph(SystemGlyph::Pin));
        let mut showed_pinned_header = false;
        let mut showed_fallback_header = false;

        for (idx, res) in results.iter().enumerate() {
            let is_sel =
                self.selected == idx && (self.keyboard_selection || !self.query.trim().is_empty());

            if res.is_pinned && !showed_pinned_header {
                showed_pinned_header = true;
                list = list.child(section_title("Pinned", idx == 0));
            }
            if res.is_fallback && !showed_fallback_header {
                showed_fallback_header = true;
                list = list.child(section_title("Search Suggestions", false));
            }

            let res_clone = res.clone();
            let target = res
                .calc
                .clone()
                .map(ContextTarget::Calculator)
                .unwrap_or_else(|| ContextTarget::SearchResult(res.kind.clone()));
            let needs_confirm = self.data.result_needs_confirm(res);

            let mut icon_slot = div()
                .size(px(36.5))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center();
            let title = match &res.kind {
                SearchResultKind::AskSiri(_) if res.is_fallback => {
                    icon_slot = icon_slot.child(
                        picker::logo(self.choice.provider)
                            .icon(18., uiui::colors::DynamicColor::LABEL),
                    );
                    format!("Ask {}", self.choice.provider.name())
                }
                SearchResultKind::Emoji { glyph, .. } => {
                    icon_slot = icon_slot.text_size(px(21.)).child(glyph.clone());
                    res.title.clone()
                }
                _ => {
                    let icon = match &res.kind {
                        SearchResultKind::File(i) => self
                            .data
                            .file(*i)
                            .map(|file| image_icon(self.icons.file_thumb_gpui(file), 32.)),
                        SearchResultKind::Clipboard(i)
                            if !matches!(res.icon_key, IconKey::Color(_)) =>
                        {
                            self.data.clipboard("").get(*i).map(|item| {
                                image_icon(self.icons.clipboard_preview_gpui(item), 32.)
                            })
                        }
                        _ => None,
                    }
                    .unwrap_or_else(|| {
                        let size = if matches!(res.icon_key, IconKey::Glyph(_)) {
                            23.
                        } else {
                            32.
                        };
                        result_icon(&mut self.icons, &res.icon_key, size)
                    });
                    icon_slot = icon_slot.child(icon);
                    res.title.clone()
                }
            };

            let mut row = div()
                .id(("res-row", idx))
                .w_full()
                .h(px(result_row_height(res)))
                .flex_shrink_0()
                .pl(px(15.5))
                .pr(px(10.0))
                .selection(25., is_sel)
                .flex()
                .items_center()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, win, cx| {
                        cx.stop_propagation();
                        this.selected = idx;
                        if needs_confirm && !ev.modifiers.control {
                            this.confirm_dialog = Some(ConfirmDialogState {
                                title: format!("{}?", res_clone.title),
                                confirm_label: res_clone.title.clone(),
                                target: ContextTarget::SearchResult(res_clone.kind.clone()),
                                action_id: ContextActionId::RunAction,
                            });
                            this.sync_targets();
                            cx.notify();
                            win.refresh();
                            return;
                        }
                        let q = this.query.trim().to_string();
                        let outcome = if ev.modifiers.control {
                            this.data.execute_secondary_result(&res_clone, &q)
                        } else {
                            this.data.execute_result(&res_clone, &q)
                        };
                        this.handle_exec_outcome(outcome, win, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, win, cx| {
                        cx.stop_propagation();
                        this.selected = idx;
                        this.keyboard_selection = true;
                        this.open_action_panel_for(target.clone(), win, cx);
                    }),
                )
                .child(icon_slot)
                .child(
                    div()
                        .ml(px(16.0))
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(16.5))
                                .line_height(px(22.0))
                                .font(title_font(FontWeight::MEDIUM))
                                .text_color(hs_white(1.0))
                                .truncate()
                                .child(title),
                        )
                        .children(
                            (!res.is_fallback
                                && !res.subtitle.is_empty()
                                && !matches!(res.kind, SearchResultKind::App(_)))
                            .then(|| {
                                div()
                                    .text_size(px(14.0))
                                    .font(ui_font(FontWeight::NORMAL))
                                    .text_color(hs_white(0.58))
                                    .truncate()
                                    .child(res.subtitle.clone())
                            }),
                        ),
                );

            if res.is_pinned {
                row = row.child(
                    img(ImageSource::Render(pin_glyph.clone()))
                        .mr(px(6.0))
                        .size(px(12.0))
                        .opacity(0.48)
                        .object_fit(ObjectFit::Contain),
                );
            }

            if is_sel && let Some(hint) = &res.tab_hint {
                row = row.child(render_tab_hint(hint));
            } else if let Some(qk) = &res.quick_key {
                row = row.child(
                    div()
                        .px(px(7.0))
                        .py(px(2.0))
                        .text_size(px(11.5))
                        .line_height(px(17.0))
                        .font(ui_font(FontWeight::NORMAL))
                        .text_color(hs_white(0.75))
                        .child(qk.clone()),
                );
            }

            list = list.child(row);
        }

        div()
            .size_full()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(chips)
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .child(if results.is_empty() {
                        empty_list("No results")
                    } else {
                        wrap_with_scrollbar(list, self.scroll_y, max_scroll, view_h)
                    }),
            )
    }

    fn render_subview_panel(&mut self, sv: SpotlightSubview, cx: &mut Context<Self>) -> Div {
        let q = self.query.trim().to_string();
        let view_h = (self.motion.panel_h.value as f32 - 36.0).max(120.0);

        let header = div()
            .w_full()
            .h(px(36.0))
            .flex_shrink_0()
            .px(px(18.0))
            .pt(px(10.0))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(13.0))
                    .font(ui_font(FontWeight::SEMIBOLD))
                    .text_color(hs_white(0.60))
                    .child(sv.title()),
            )
            .children(
                matches!(
                    sv,
                    SpotlightSubview::Snippets | SpotlightSubview::Quicklinks
                )
                .then(|| {
                    let is_snippet = sv == SpotlightSubview::Snippets;
                    div()
                        .id("subview-new-btn")
                        .size(px(27.))
                        .rounded_full()
                        .justify_center()
                        .bg(hs_white(0.12))
                        .flex()
                        .items_center()
                        .text_size(px(11.5))
                        .font(ui_font(FontWeight::MEDIUM))
                        .text_color(hs_white(0.88))
                        .cursor_pointer()
                        .hover(|s| s.bg(hs_white(0.19)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, win, cx| {
                                cx.stop_propagation();
                                let prompt = if is_snippet {
                                    this.data.snippet_prompt(None)
                                } else {
                                    this.data.quicklink_prompt()
                                };
                                this.prompt_dialog = Some(PromptDialogState::new(prompt));
                                this.sync_targets();
                                cx.notify();
                                win.refresh();
                            }),
                        )
                        .child(Symbol::PLUS.icon(13., uiui::colors::DynamicColor::LABEL))
                }),
            );

        let (body, max_scroll) = match sv {
            SpotlightSubview::EmojiPicker => {
                let emojis = self.data.emojis(&q);
                render_emoji_grid(
                    &emojis,
                    self.selected,
                    self.scroll_y,
                    view_h,
                    cx,
                    |this, idx, ctrl, win, cx| {
                        this.activate_at(idx, false, ctrl, win, cx);
                    },
                    |this, idx, win, cx| {
                        this.selected = idx;
                        this.keyboard_selection = true;
                        if let Some((target, _, _)) = this.selected_context_info() {
                            this.open_action_panel_for(target, win, cx);
                        }
                    },
                )
            }
            SpotlightSubview::OpenWindows => {
                let wins = self.data.open_windows(&q);
                render_open_windows_list(
                    &wins,
                    self.selected,
                    self.scroll_y,
                    view_h,
                    &mut self.icons,
                    cx,
                    |this, idx, win, cx| {
                        this.activate_at(idx, false, false, win, cx);
                    },
                    |this, idx, win, cx| {
                        this.selected = idx;
                        this.keyboard_selection = true;
                        if let Some((target, _, _)) = this.selected_context_info() {
                            this.open_action_panel_for(target, win, cx);
                        }
                    },
                )
            }
            SpotlightSubview::RunningProcesses => {
                let procs = self.data.running_processes(&q);
                render_processes_list(
                    &procs,
                    self.selected,
                    self.scroll_y,
                    view_h,
                    &mut self.icons,
                    cx,
                    |this, idx, win, cx| {
                        this.activate_at(idx, false, false, win, cx);
                    },
                    |this, idx, win, cx| {
                        this.selected = idx;
                        this.keyboard_selection = true;
                        if let Some((target, _, _)) = this.selected_context_info() {
                            this.open_action_panel_for(target, win, cx);
                        }
                    },
                )
            }
            SpotlightSubview::Snippets => {
                let snips = self.data.snippets(&q);
                render_snippets_list(
                    &snips,
                    self.selected,
                    self.scroll_y,
                    view_h,
                    &mut self.icons,
                    cx,
                    |this, idx, win, cx| {
                        this.activate_at(idx, false, false, win, cx);
                    },
                    |this, idx, win, cx| {
                        this.selected = idx;
                        this.keyboard_selection = true;
                        if let Some((target, _, _)) = this.selected_context_info() {
                            this.open_action_panel_for(target, win, cx);
                        }
                    },
                )
            }
            SpotlightSubview::Quicklinks => {
                let qls = self.data.quicklinks(&q);
                render_quicklinks_list(
                    &qls,
                    self.selected,
                    self.scroll_y,
                    view_h,
                    &mut self.icons,
                    cx,
                    |this, idx, win, cx| {
                        this.activate_at(idx, false, false, win, cx);
                    },
                    |this, idx, win, cx| {
                        this.selected = idx;
                        this.keyboard_selection = true;
                        if let Some((target, _, _)) = this.selected_context_info() {
                            this.open_action_panel_for(target, win, cx);
                        }
                    },
                )
            }
        };

        self.scroll_y = self.scroll_y.clamp(0.0, max_scroll);

        div()
            .size_full()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(header)
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .child(wrap_with_scrollbar(body, self.scroll_y, max_scroll, view_h)),
            )
    }

    /// An inspector shares the results surface and leaves the list interactive.
    fn wrap_expanded_panel(&mut self, main_body: Div, cx: &mut Context<Self>) -> Div {
        if !self.inspector_visible() {
            return main_body;
        }
        let ctx_info = self.selected_context_info();
        let preview_el = if self.inspector_visible()
            && let Some((target, _, _)) = &ctx_info
            && let Some(preview) = self.data.preview_for(target)
        {
            let clip_owned = preview
                .clip_id
                .and_then(|id| self.data.clipboard_by_id(id).cloned());
            Some(render_preview_pane(
                &preview,
                clip_owned.as_ref(),
                &mut self.icons,
                cx,
                |this, val, win, cx| {
                    if SpotlightData::copy_text_to_clipboard(&val) {
                        this.toast = Some((format!("Copied {val}"), Instant::now()));
                        cx.notify();
                        win.refresh();
                    }
                },
            ))
        } else {
            None
        };

        let mut split = div().size_full().flex().overflow_hidden().child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_hidden()
                .child(main_body),
        );

        if let Some(insp) = preview_el {
            split = split.child(insp);
        }

        split
    }

    fn render_task(&mut self, cx: &mut Context<Self>) -> Div {
        // Inline Prompt Dialog (Rename / Snippet / Quicklink / Quick Key)
        if let Some(prompt_state) = self.prompt_dialog.clone() {
            return render_prompt_dialog(
                &prompt_state,
                cx,
                |this, field_idx, win, cx| {
                    if let Some(st) = &mut this.prompt_dialog {
                        st.active_field = field_idx;
                    }
                    cx.notify();
                    win.refresh();
                },
                |this, win, cx| {
                    this.submit_active_prompt(win, cx);
                },
                |this, win, cx| {
                    this.prompt_dialog = None;
                    this.sync_targets();
                    cx.notify();
                    win.refresh();
                },
            );
        }

        // Direct Destructive Confirmation Dialog
        if let Some(confirm_state) = self.confirm_dialog.clone() {
            return render_confirm_dialog(
                &confirm_state,
                &mut self.icons,
                cx,
                |this, win, cx| {
                    if let Some(c) = this.confirm_dialog.take() {
                        this.sync_targets();
                        let q = this.query.trim().to_string();
                        let outcome =
                            this.data
                                .execute_context_action(&c.target, c.action_id, None, &q);
                        this.handle_exec_outcome(outcome, win, cx);
                    }
                },
                |this, win, cx| {
                    this.confirm_dialog = None;
                    this.sync_targets();
                    cx.notify();
                    win.refresh();
                },
            );
        }
        self.render_action_list(cx)
    }
}

fn file_caption(name: &str, width: f32, window: &Window) -> String {
    let run = TextRun {
        len: name.len(),
        font: ui_font(FontWeight::MEDIUM),
        color: hs_white(1.0),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(name.to_owned().into(), px(13.5), &[run], None);
    if line.width <= px(width) {
        return name.to_owned();
    }
    let end = line.index_for_x(px(width)).unwrap_or(name.len());
    let prefix = &name[..end];
    let natural = prefix.rfind(['-', ' ', '_']).map_or(0, |i| i + 1);
    // Keep an extension with its basename and avoid leaving a single character on line two.
    let at = if natural > 0
        && (line.x_for_index(natural) >= px(width * 0.68)
            || line.width - line.x_for_index(natural) <= px(width))
    {
        natural
    } else if let Some(dot) = prefix.rfind('.')
        && line.x_for_index(dot) > px(width * 0.4)
    {
        dot
    } else if name[end..].chars().count() < 3 || name[end..].chars().nth(1) == Some('_') {
        line.index_for_x(px(width - 16.)).unwrap_or(end)
    } else {
        end
    };
    let max_x = line.x_for_index(at) + px(width);
    let first = name[..at].trim_end();
    let hyphen = if at != natural
        && at < end
        && name[at..].starts_with(char::is_alphabetic)
        && first.ends_with(char::is_alphabetic)
    {
        "-"
    } else {
        ""
    };
    if line.width > max_x {
        let until = line
            .index_for_x(max_x - px(14.))
            .unwrap_or(name.len())
            .max(at);
        format!(
            "{first}{hyphen}\n{}…",
            name[at..until].trim().trim_end_matches(['.', '_', '-'])
        )
    } else {
        format!("{first}{hyphen}\n{}", name[at..].trim())
    }
}

fn render_tab_hint(hint: &str) -> Div {
    div()
        .text_size(px(12.5))
        .text_color(hs_white(0.56))
        .child(format!("{hint}  ⇥"))
}

fn scrollbar(scroll: &gpui::ScrollHandle, height: f32) -> Option<Div> {
    let overflow = f32::from(scroll.max_offset().y);
    if overflow <= 1. || height < 20. {
        return None;
    }
    let visible = f32::from(scroll.bounds().size.height);
    let thumb = (height * visible / (visible + overflow)).clamp(20., height);
    let top = (height - thumb) * (-f32::from(scroll.offset().y) / overflow).clamp(0., 1.);
    Some(
        div()
            .absolute()
            .top(px(top))
            .right(px(1.))
            .h(px(thumb))
            .w(px(3.))
            .surface(Surface::new(1.5, hs_white(0.26))),
    )
}

fn wrap_with_scrollbar(content: Div, scroll_y: f32, max_scroll: f32, view_h: f32) -> Div {
    let mut outer = div()
        .relative()
        .size_full()
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .child(content.absolute().left_0().top(px(-scroll_y)));

    if max_scroll > 4.0 {
        let track_h = (view_h - 80.0).max(40.0);
        let thumb_h = ((view_h / (view_h + max_scroll)) * track_h).clamp(24.0, 28.0);
        let t = (scroll_y / max_scroll).clamp(0.0, 1.0);
        let thumb_y = 40.0 + t * (track_h - thumb_h);
        outer = outer.child(
            div()
                .absolute()
                .right(px(3.0))
                .top(px(thumb_y))
                .w(px(3.5))
                .h(px(thumb_h))
                .surface(Surface::new(1.75, hs_white(0.28))),
        );
    }
    outer
}

impl Render for SpotlightView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.is_open {
            return div().size_full().into_any_element();
        }

        let mut needs_next = if self.motion.closing_since.is_some() {
            if self.motion.advance(&self.siri).1 {
                self.dismiss_from_view(window, cx);
                return div().size_full().into_any_element();
            }
            true
        } else {
            self.step_frame()
        };
        self.poll_models();
        self.update_send_button(cx);
        let scale = f64::from(self.scale);
        let canvas_w = self.anchor.width as f64 / scale;
        let cx_pt = canvas_w * 0.5;

        // Compute search results + autocomplete once for this frame (fast <0.2ms).
        let q = self.query.trim().to_string();
        let search_results = if self.picker.is_none()
            && matches!(self.siri, SiriPhase::Inactive)
            && self.subview.is_none()
            && self.mode == SpotlightMode::Default
            && !q.is_empty()
        {
            self.data.search(&q, self.search_filter)
        } else {
            Vec::new()
        };
        let autocomplete = if self.motion.primary_h.target != ANSWER_H
            && self.picker.is_none()
            && matches!(self.siri, SiriPhase::Inactive)
            && self.subview.is_none()
            && self.selected == 0
            && self.mode == SpotlightMode::Default
            && !q.is_empty()
            && (self.results_due.is_none()
                || self.motion.caret_last_edit.elapsed() > Duration::from_millis(115))
        {
            self.data
                .autocomplete(&q, &search_results)
                .filter(|a| !a.is_siri || (self.results_due.is_none() && !self.force_show_results))
        } else {
            None
        };

        // Measure glowing GPU caret placement
        let pw = self.motion.primary_w.value.max(40.0);
        let ph = self.motion.primary_h.value.max(32.0);
        let primary_x = cx_pt - pw * 0.5;
        let (primary_y, panel_y) = self.anchor.positions(ph);

        let mut query_offset = 0.;
        let (caret_visible, caret_pos) = match &self.siri {
            SiriPhase::Inactive
                if self.editing_quick_key.is_none()
                    && self.action_panel.is_none()
                    && self.prompt_dialog.is_none()
                    && self.confirm_dialog.is_none() =>
            {
                let base_x = if self.picker.is_none()
                    && (self.subview.is_some() || self.mode.has_left_icon())
                {
                    74.0
                } else {
                    55.0
                };
                let shown = self.picker.as_ref().map(Picker::text);
                let adv = self.measure_text_width(
                    shown.as_deref().unwrap_or(&self.query),
                    QUERY_SIZE,
                    window,
                );
                let reserved = if self.picker.is_some()
                    || autocomplete
                        .as_ref()
                        .is_some_and(|ac| ac.top_icon_key.is_some() || ac.top_icon.is_some())
                {
                    74.
                } else {
                    38.
                };
                let target_x = (base_x + adv).min((pw - reserved).max(base_x));
                query_offset = (base_x + adv - target_x) as f32;
                needs_next |= self.motion.caret_x.target != target_x;
                self.motion.caret_x.target = target_x;
                let gx = primary_x + self.motion.caret_x.value;
                let gy = primary_y + PILL_H * 0.5;
                (true, (gx, gy, 30.0))
            }
            _ => (false, (0.0, 0.0, 0.0)),
        };

        // Mini chat thinking spinner placement
        let chat_spinner_pos = if let SiriPhase::Chat {
            messages,
            thinking: Some(th),
            ..
        } = &self.siri
        {
            let age = th.elapsed().as_secs_f32();
            let approx_y = self
                .chat_scroll
                .bounds_for_item(messages.len().saturating_sub(1))
                .map(|r| {
                    f64::from(f32::from(
                        r.origin.y + r.size.height + self.chat_scroll.offset().y,
                    )) + 54.
                })
                .unwrap_or(primary_y + 170.);
            let glide = if self.motion.reduced {
                0.
            } else {
                1. - send_progress(age)
            };
            // The dot belongs just below the travelling message. Scroll
            // geometry alone describes its destination, not its current Y.
            let y = if glide > 0. {
                let height = self
                    .chat_scroll
                    .bounds_for_item(messages.len() - 1)
                    .map_or(32., |r| {
                        (f32::from(r.size.height) - 84. + HISTORY_PEEK).max(32.)
                    });
                primary_y + 84. + f64::from(height) + 54. + f64::from(glide) * (ph - 134.)
            } else {
                approx_y
            };
            (y > primary_y + 54. && y < primary_y + ph - 64.).then_some((
                primary_x + 46.,
                y,
                f64::from(age),
                f64::from(
                    ((age - 0.19) / 0.13).clamp(0., 1.)
                        * self.turn.as_ref().map_or(1., Turn::opacity),
                ),
            ))
        } else {
            None
        };

        // Synchronize the 480 Hz `uiui_render` GPU glass + Siri layers!
        self.gpu.sync(
            canvas_w,
            primary_y,
            panel_y,
            scale,
            &self.motion,
            &self.siri,
            caret_visible && self.motion.closing_since.is_none() && ph >= PILL_H - 4.,
            caret_pos,
            chat_spinner_pos,
        );

        // Avoid continuously rebuilding the list for a resting caret. Backdrop
        // changes independently re-present the GPU scene in Spotlight::backdrop_changed.
        needs_next |= self.model_list.is_some()
            || self.results_due.is_some()
            || self.toast.is_some()
            || self.motion.caret_last_edit.elapsed().as_secs_f32() < 0.61;
        if !needs_next && !self.idle_tick_pending {
            let age = self.motion.caret_last_edit.elapsed().as_secs_f32();
            let phase = (age - 0.45) * std::f32::consts::TAU / 1.12;
            let delay = if age < 0.37 || phase.cos().abs() > 0.82 {
                64
            } else {
                16
            };
            self.idle_tick_pending = true;
            let timer = cx.background_executor().timer(Duration::from_millis(delay));
            cx.spawn(async move |view, cx| {
                timer.await;
                let _ = view.update(cx, |this, cx| {
                    this.idle_tick_pending = false;
                    if this.is_open {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        let root_layer = self.gpu.root.clone();
        let below = self.below.clone();

        // Build foreground UI over primary container
        let open_op = self.motion.open_progress.clamp(0.0, 1.0) as f32;
        // Hold text until the lens can contain the final field, avoiding reflow during expansion.
        let open_op = if self.motion.opening_since.is_some() {
            open_op * ((pw - 250.) / 240.).clamp(0., 1.) as f32
        } else {
            open_op
        };
        let primary_content: AnyElement = match &self.siri {
            SiriPhase::Inactive => {
                let mut field = div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(self.render_search_pill(
                        autocomplete.as_ref(),
                        query_offset,
                        window,
                        cx,
                    ));
                if self.compact_answer(&search_results)
                    && let Some(calc) = &search_results[0].calc
                {
                    let google = search_results
                        .iter()
                        .position(|r| r.item_id == "fallback:google");
                    field = field.child(self.render_answer(calc, google, cx));
                }
                field.into_any_element()
            }
            SiriPhase::Working { started, prompt } => self
                .render_working_pill(*started, prompt, window)
                .into_any_element(),
            SiriPhase::Chat { .. } => self.render_siri_chat(window).into_any_element(),
        };

        let mut overlay = div()
            .size_full()
            .relative()
            // The library's buttons and menus measure in the inherited font.
            .font(ui_font(FontWeight::NORMAL))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_scroll(cx.listener(Self::handle_scroll))
            // Clicking transparent desktop space outside the pill/panel dismisses Spotlight
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, win, cx| {
                    this.fold(win, cx);
                }),
            )
            // Layer 0: Native 480 Hz `uiui_render` Liquid Glass + Siri GPU canvas
            .child(
                canvas(
                    move |_, win, _| {
                        if needs_next {
                            win.request_animation_frame();
                        }
                    },
                    move |bounds, (), win, _| {
                        root_layer.set_frame(rect(
                            0.0,
                            0.0,
                            f64::from(f32::from(bounds.size.width)),
                            f64::from(f32::from(bounds.size.height)),
                        ));
                        // Re-bind thread-local `Below` for Spotlight right before painting.
                        uiui_render::set_below(Some(below.clone()), win);
                        uiui_render::paint(&root_layer, bounds.origin, bounds, win);
                    },
                )
                .size_full()
                .absolute()
                .inset_0(),
            )
            // Layer 1: Primary container interactive UI (Search Pill / Working / Siri Chat)
            .child(
                div()
                    .absolute()
                    .left(px(primary_x as f32))
                    .top(px(primary_y as f32))
                    .w(px(pw as f32))
                    .h(px(ph as f32))
                    .overflow_hidden()
                    .opacity(open_op)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(primary_content),
            );

        // Layer 2: Secondary Liquid Glass Panel UI (Default / Apps / Files / Actions / Clipboard / Results / Subviews / Show Results)
        let pop = self.motion.panel_opacity.value.clamp(0.0, 1.0) as f32;
        let spw = self.motion.panel_w.value;
        let sph = self.motion.panel_h.value;
        if matches!(self.siri, SiriPhase::Inactive)
            && self.results_due.is_none()
            && self.motion.panel_opacity.target > 0.
            && pop > 0.02
            && sph > 18.0
        {
            let spx = cx_pt - spw * 0.5;
            let spy = panel_y;

            // Keep the text and grid at their final width while the glass changes shape.
            let layout_width = self.motion.panel_w.target.max(1.0);
            let reveal = ((spw / layout_width - 0.72) / 0.27).clamp(0.0, 1.0) as f32;
            let panel_content: AnyElement = if self.picker.is_some() {
                self.render_models(cx).into_any_element()
            } else if self.prompt_dialog.is_some()
                || self.confirm_dialog.is_some()
                || self.action_panel.is_some()
            {
                self.render_task(cx).into_any_element()
            } else if let Some(sv) = self.subview {
                let body = self.render_subview_panel(sv, cx);
                self.wrap_expanded_panel(body, cx).into_any_element()
            } else if self.mode == SpotlightMode::Default {
                if q.is_empty() {
                    let body = self.render_default_panel(cx);
                    self.wrap_expanded_panel(body, cx).into_any_element()
                } else if self.compact_answer(&search_results)
                    || self.is_showing_ask_siri_pill(&search_results)
                {
                    self.render_show_results_pill(cx).into_any_element()
                } else {
                    let body = self.render_search_results_panel(&search_results, cx);
                    self.wrap_expanded_panel(body, cx).into_any_element()
                }
            } else {
                let body = match self.mode {
                    SpotlightMode::Default => self.render_default_panel(cx),
                    SpotlightMode::Applications => self.render_applications_panel(cx),
                    SpotlightMode::Files => self.render_files_panel(window, cx),
                    SpotlightMode::Actions => self.render_actions_panel(cx),
                    SpotlightMode::Clipboard => self.render_clipboard_panel(cx),
                };
                self.wrap_expanded_panel(body, cx).into_any_element()
            };

            overlay = overlay.child(
                div()
                    .absolute()
                    .left(px(spx as f32))
                    .top(px(spy as f32))
                    .w(px(spw as f32))
                    .h(px(sph as f32))
                    .overflow_hidden()
                    .opacity(open_op * pop * reveal)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .absolute()
                            .left(px(((spw - layout_width) * 0.5) as f32))
                            .top_0()
                            .w(px(layout_width as f32))
                            .h_full()
                            .child(panel_content),
                    ),
            );
        }

        // Keep feedback above the search field in every mode.
        if let Some((msg, at)) = &self.toast {
            let fade = (1.0 - (at.elapsed().as_secs_f32() - 1.5).max(0.0) / 0.5).clamp(0.0, 1.0);
            if fade > 0.01 {
                overlay = overlay.child(
                    div()
                        .absolute()
                        .left(px((cx_pt - 140.0) as f32))
                        .top(px((primary_y - 34.0).max(4.0) as f32))
                        .w(px(280.0))
                        .flex()
                        .justify_center()
                        .opacity(fade)
                        .child(
                            div()
                                .px(px(12.0))
                                .py(px(5.0))
                                .surface(
                                    Surface::new(15., hs_hex(0x141414, 0.84))
                                        .stroke(1., hs_white(0.15)),
                                )
                                .text_size(px(12.5))
                                .font(ui_font(FontWeight::MEDIUM))
                                .text_color(hs_white(0.94))
                                .max_w(px(280.))
                                .truncate()
                                .child(msg.clone()),
                        ),
                );
            }
        }

        self.icons.flush(cx);
        overlay.into_any_element()
    }
}
