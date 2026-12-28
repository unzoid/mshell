//! Apple macOS Tahoe Liquid Glass Inline Prompts (Rename, Create/Edit Snippet,
//! Create Quicklink, Set Quick Key), Confirmation Dialogs, and Subviews
//! (Emoji & Symbol Picker Grid, Open Windows, Running Processes, Snippets, Quicklinks).

use super::{Continuous, ROW_H, Surface, hs_hex, hs_white, title_font, ui_font};
use crate::spotlight::{
    data::{ContextActionId, ContextTarget, InputPrompt},
    emoji::EmojiEntry,
    icons::{IconBank, IconKey, SystemGlyph},
    quicklinks::Quicklink,
    snippets::Snippet,
    win_ops::{OpenWindow, RunningProcess},
};
use gpui::{
    Context, Div, FontWeight, ImageSource, InteractiveElement as _, MouseButton, ObjectFit,
    ParentElement as _, Stateful, StatefulInteractiveElement as _, Styled as _, StyledImage as _,
    div, img, px,
};

pub(super) const EMOJI_COLS: usize = 7;
pub(super) const EMOJI_ROW_H: f32 = 68.0;

#[derive(Clone, Debug)]
pub(super) struct PromptDialogState {
    pub prompt: InputPrompt,
    pub values: Vec<String>,
    pub active_field: usize,
}

impl PromptDialogState {
    pub fn new(prompt: InputPrompt) -> Self {
        let values = prompt
            .fields
            .iter()
            .map(|f| f.initial_value.clone())
            .collect();
        Self {
            prompt,
            values,
            active_field: 0,
        }
    }

    pub fn next_field(&mut self) {
        if !self.values.is_empty() {
            self.active_field = (self.active_field + 1) % self.values.len();
        }
    }

    pub fn prev_field(&mut self) {
        if !self.values.is_empty() {
            self.active_field = if self.active_field == 0 {
                self.values.len() - 1
            } else {
                self.active_field - 1
            };
        }
    }

    pub fn is_active_multiline(&self) -> bool {
        self.prompt
            .fields
            .get(self.active_field)
            .is_some_and(|f| f.multiline)
    }

    pub fn push_str(&mut self, s: &str) {
        if let Some(val) = self.values.get_mut(self.active_field)
            && val.len() < 4096
        {
            val.push_str(s);
        }
    }

    pub fn pop_char(&mut self) {
        if let Some(val) = self.values.get_mut(self.active_field) {
            val.pop();
        }
    }

    pub fn clear_active(&mut self) {
        if let Some(val) = self.values.get_mut(self.active_field) {
            val.clear();
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct ConfirmDialogState {
    pub title: String,
    pub confirm_label: String,
    pub target: ContextTarget,
    pub action_id: ContextActionId,
}

fn sheet_buttons<V: 'static>(
    label: String,
    destructive: bool,
    cx: &mut Context<V>,
    on_submit: impl Fn(&mut V, &mut gpui::Window, &mut Context<V>) + 'static,
    on_cancel: impl Fn(&mut V, &mut gpui::Window, &mut Context<V>) + 'static,
) -> Div {
    let button = || {
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .min_w(px(90.))
            .h(px(34.))
            .px(px(18.))
            .cursor_pointer()
            .text_size(px(14.))
            .font(ui_font(FontWeight::MEDIUM))
            .text_color(hs_white(1.))
    };
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_end()
        .gap(px(10.))
        .pt(px(6.))
        .child(
            button()
                .surface(Surface::new(17., hs_white(0.13)).hover(hs_white(0.2)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, win, cx| {
                        cx.stop_propagation();
                        on_cancel(this, win, cx);
                    }),
                )
                .child("Cancel"),
        )
        .child(
            button()
                .max_w(px(300.))
                .surface(Surface::new(
                    17.,
                    hs_hex(if destructive { 0xe44238 } else { 0x007aff }, 0.95),
                ))
                .hover(|s| s.opacity(0.86))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, win, cx| {
                        cx.stop_propagation();
                        on_submit(this, win, cx);
                    }),
                )
                .child(div().truncate().child(label)),
        )
}

pub(super) fn render_prompt_dialog<V: 'static>(
    state: &PromptDialogState,
    cx: &mut Context<V>,
    on_focus_field: impl Fn(&mut V, usize, &mut gpui::Window, &mut Context<V>) + Clone + 'static,
    on_submit: impl Fn(&mut V, &mut gpui::Window, &mut Context<V>) + 'static,
    on_cancel: impl Fn(&mut V, &mut gpui::Window, &mut Context<V>) + 'static,
) -> Div {
    let mut fields = div()
        .id("edit-fields")
        .w_full()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(10.));
    for (idx, field) in state.prompt.fields.iter().enumerate() {
        let active = idx == state.active_field;
        let val = &state.values[idx];
        let focus = on_focus_field.clone();
        let text = if val.is_empty() {
            field.placeholder.to_string()
        } else {
            // Keep the insertion point visible for long names and multiline snippets.
            let chars = if field.multiline { 148 } else { 49 };
            let start = val
                .char_indices()
                .rev()
                .nth(chars - 1)
                .map_or(0, |(i, _)| i);
            format!(
                "{}{}{}",
                if start > 0 { "…" } else { "" },
                &val[start..],
                if active { "│" } else { "" }
            )
        };
        fields = fields.child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(
                    div()
                        .pl(px(4.))
                        .text_size(px(12.5))
                        .line_height(px(17.))
                        .font(ui_font(FontWeight::MEDIUM))
                        .text_color(hs_white(0.72))
                        .child(field.label),
                )
                .child(
                    div()
                        .id(("prompt-field", idx))
                        .h(px(if field.multiline { 76. } else { 36. }))
                        .px(px(12.))
                        .py(px(7.))
                        .surface(Surface::new(13., hs_hex(0x000000, 0.14)).stroke(
                            if active { 1.5 } else { 1. },
                            if active {
                                hs_hex(0x74baff, 0.94)
                            } else {
                                hs_white(0.12)
                            },
                        ))
                        .overflow_hidden()
                        .cursor_text()
                        .text_size(px(14.))
                        .line_height(px(19.))
                        .text_color(hs_white(if val.is_empty() { 0.52 } else { 0.98 }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, win, cx| {
                                cx.stop_propagation();
                                focus(this, idx, win, cx);
                            }),
                        )
                        .child(text),
                ),
        );
    }
    div()
        .size_full()
        .flex()
        .flex_col()
        .px(px(26.))
        .py(px(20.))
        .gap(px(10.))
        .child(
            div()
                .flex_shrink_0()
                .truncate()
                .text_size(px(18.))
                .line_height(px(23.))
                .font(title_font(FontWeight::SEMIBOLD))
                .text_color(hs_white(1.))
                .child(state.prompt.title.clone()),
        )
        .child(fields)
        .child(sheet_buttons(
            state.prompt.submit_label.into(),
            false,
            cx,
            on_submit,
            on_cancel,
        ))
}

pub(super) fn render_confirm_dialog<V: 'static>(
    state: &ConfirmDialogState,
    icons: &mut IconBank,
    cx: &mut Context<V>,
    on_confirm: impl Fn(&mut V, &mut gpui::Window, &mut Context<V>) + 'static,
    on_cancel: impl Fn(&mut V, &mut gpui::Window, &mut Context<V>) + 'static,
) -> Div {
    let icon = icons.system_glyph_gpui(SystemGlyph::Warning);
    div()
        .size_full()
        .flex()
        .flex_col()
        .justify_center()
        .items_center()
        .gap(px(14.))
        .px(px(26.))
        .child(
            img(ImageSource::Render(icon))
                .size(px(32.))
                .object_fit(ObjectFit::Contain),
        )
        .child(
            div()
                .w_full()
                .text_center()
                .truncate()
                .text_size(px(18.))
                .line_height(px(23.))
                .font(title_font(FontWeight::SEMIBOLD))
                .text_color(hs_white(1.))
                .child(state.title.clone()),
        )
        .child(sheet_buttons(
            state.confirm_label.clone(),
            true,
            cx,
            on_confirm,
            on_cancel,
        ))
}

/// Emoji & Symbol Picker 7-column Apple Tahoe Glass Grid.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_emoji_grid<V: 'static>(
    emojis: &[&'static EmojiEntry],
    selected: usize,
    scroll_y: f32,
    view_h: f32,
    cx: &mut Context<V>,
    on_activate: impl Fn(&mut V, usize, bool, &mut gpui::Window, &mut Context<V>) + Clone + 'static,
    on_context: impl Fn(&mut V, usize, &mut gpui::Window, &mut Context<V>) + Clone + 'static,
) -> (Div, f32) {
    if emojis.is_empty() {
        let empty = div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(15.0))
            .font(ui_font(FontWeight::MEDIUM))
            .text_color(hs_white(0.58))
            .child("No matching emojis or symbols");
        return (empty, 0.0);
    }

    let rows = emojis.len().div_ceil(EMOJI_COLS);
    let total_h = 16.0 + rows as f32 * EMOJI_ROW_H + 16.0;
    let max_scroll = (total_h - view_h).max(0.0);

    let mut grid = div().w_full().px(px(14.0)).py(px(10.0)).flex().flex_col();

    for (row_idx, chunk) in emojis.chunks(EMOJI_COLS).enumerate() {
        let y = 10.0 + row_idx as f32 * EMOJI_ROW_H - scroll_y;
        let mut row = div()
            .w_full()
            .h(px(EMOJI_ROW_H))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(4.0));

        if y < -EMOJI_ROW_H || y > view_h + EMOJI_ROW_H {
            grid = grid.child(row);
            continue;
        }

        for (col_idx, entry) in chunk.iter().enumerate() {
            let idx = row_idx * EMOJI_COLS + col_idx;
            let is_sel = idx == selected;
            let on_act = on_activate.clone();
            let on_ctx = on_context.clone();
            row = row.child(
                div()
                    .id(("emoji-tile", idx))
                    .flex_1()
                    .min_w_0()
                    .h(px(EMOJI_ROW_H - 6.0))
                    .px(px(3.0))
                    .selection(17., is_sel)
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(3.0))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, win, cx| {
                            cx.stop_propagation();
                            on_act(this, idx, ev.modifiers.control, win, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, win, cx| {
                            cx.stop_propagation();
                            on_ctx(this, idx, win, cx);
                        }),
                    )
                    .child(
                        div()
                            .text_size(px(25.0))
                            .line_height(px(30.0))
                            .child(entry.glyph),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_center()
                            .text_size(px(10.0))
                            .line_height(px(13.0))
                            .font(ui_font(FontWeight::NORMAL))
                            .text_color(hs_white(if is_sel { 0.90 } else { 0.45 }))
                            .truncate()
                            .child(entry.name),
                    ),
            );
        }
        for _ in chunk.len()..EMOJI_COLS {
            row = row.child(div().flex_1());
        }
        grid = grid.child(row);
    }

    (grid, max_scroll)
}

/// Reusable Apple Tahoe row list for Open Windows, Running Processes, Snippets, and Quicklinks.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_open_windows_list<V: 'static>(
    windows: &[&OpenWindow],
    selected: usize,
    scroll_y: f32,
    view_h: f32,
    icons: &mut IconBank,
    cx: &mut Context<V>,
    on_activate: impl Fn(&mut V, usize, &mut gpui::Window, &mut Context<V>) + Clone + 'static,
    on_context: impl Fn(&mut V, usize, &mut gpui::Window, &mut Context<V>) + Clone + 'static,
) -> (Div, f32) {
    if windows.is_empty() {
        return (empty_state("No open windows"), 0.0);
    }
    let max_scroll = ((windows.len() as f32 * ROW_H + 20.0) - view_h).max(0.0);
    let mut list = div().w_full().px(px(10.0)).py(px(10.0)).flex().flex_col();

    for (idx, w) in windows.iter().enumerate() {
        let top = 10.0 + idx as f32 * ROW_H - scroll_y;
        if top < -ROW_H || top > view_h + ROW_H {
            list = list.child(div().h(px(ROW_H)).flex_shrink_0());
            continue;
        }
        let is_sel = idx == selected;
        let icon_key = match &w.exe_path {
            Some(p) => IconKey::AppPath {
                path: p.clone(),
                fallback: SystemGlyph::OpenWindows,
            },
            None => IconKey::Glyph(SystemGlyph::OpenWindows),
        };
        let icon_img = icons.resolve_gpui(&icon_key);
        let subtitle = if w.is_minimized {
            format!("{} · Minimized", w.process_name)
        } else {
            w.process_name.clone()
        };
        list = list.child(render_subview_row(
            ("win-row", idx),
            icon_img,
            w.title.clone(),
            subtitle,
            if w.is_minimized {
                Some("Min".to_string())
            } else {
                None
            },
            is_sel,
            idx,
            cx,
            on_activate.clone(),
            on_context.clone(),
        ));
    }
    (list, max_scroll)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_processes_list<V: 'static>(
    procs: &[&RunningProcess],
    selected: usize,
    scroll_y: f32,
    view_h: f32,
    icons: &mut IconBank,
    cx: &mut Context<V>,
    on_activate: impl Fn(&mut V, usize, &mut gpui::Window, &mut Context<V>) + Clone + 'static,
    on_context: impl Fn(&mut V, usize, &mut gpui::Window, &mut Context<V>) + Clone + 'static,
) -> (Div, f32) {
    if procs.is_empty() {
        return (empty_state("No matching processes"), 0.0);
    }
    let max_scroll = ((procs.len() as f32 * ROW_H + 20.0) - view_h).max(0.0);
    let mut list = div().w_full().px(px(10.0)).py(px(10.0)).flex().flex_col();

    for (idx, p) in procs.iter().enumerate() {
        let top = 10.0 + idx as f32 * ROW_H - scroll_y;
        if top < -ROW_H || top > view_h + ROW_H {
            list = list.child(div().h(px(ROW_H)).flex_shrink_0());
            continue;
        }
        let is_sel = idx == selected;
        let icon_key = match &p.exe_path {
            Some(path) => IconKey::AppPath {
                path: path.clone(),
                fallback: SystemGlyph::Processes,
            },
            None => IconKey::Glyph(SystemGlyph::Processes),
        };
        let icon_img = icons.resolve_gpui(&icon_key);
        let mem_mb = p.memory_bytes as f64 / (1024.0 * 1024.0);
        let subtitle = if p.pids.len() > 1 {
            format!("{} · {} instances", p.name, p.pids.len())
        } else {
            format!("{} · PID {}", p.name, p.pids.first().copied().unwrap_or(0))
        };
        let badge = if mem_mb >= 1.0 {
            Some(format!("{mem_mb:.0} MB"))
        } else {
            None
        };
        list = list.child(render_subview_row(
            ("proc-row", idx),
            icon_img,
            p.display_name.clone(),
            subtitle,
            badge,
            is_sel,
            idx,
            cx,
            on_activate.clone(),
            on_context.clone(),
        ));
    }
    (list, max_scroll)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_snippets_list<V: 'static>(
    snippets: &[&Snippet],
    selected: usize,
    scroll_y: f32,
    view_h: f32,
    icons: &mut IconBank,
    cx: &mut Context<V>,
    on_activate: impl Fn(&mut V, usize, &mut gpui::Window, &mut Context<V>) + Clone + 'static,
    on_context: impl Fn(&mut V, usize, &mut gpui::Window, &mut Context<V>) + Clone + 'static,
) -> (Div, f32) {
    if snippets.is_empty() {
        return (
            empty_state("No snippets — press Actions to create one"),
            0.0,
        );
    }
    let max_scroll = ((snippets.len() as f32 * ROW_H + 20.0) - view_h).max(0.0);
    let mut list = div().w_full().px(px(10.0)).py(px(10.0)).flex().flex_col();

    let icon_img = icons.resolve_gpui(&IconKey::Glyph(SystemGlyph::Snippet));
    for (idx, s) in snippets.iter().enumerate() {
        let top = 10.0 + idx as f32 * ROW_H - scroll_y;
        if top < -ROW_H || top > view_h + ROW_H {
            list = list.child(div().h(px(ROW_H)).flex_shrink_0());
            continue;
        }
        let is_sel = idx == selected;
        let preview_line = s.content.lines().next().unwrap_or("").trim().to_string();
        let badge = (!s.keyword.is_empty()).then(|| s.keyword.clone());
        list = list.child(render_subview_row(
            ("snip-row", idx),
            icon_img.clone(),
            s.title.clone(),
            preview_line,
            badge,
            is_sel,
            idx,
            cx,
            on_activate.clone(),
            on_context.clone(),
        ));
    }
    (list, max_scroll)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_quicklinks_list<V: 'static>(
    quicklinks: &[&Quicklink],
    selected: usize,
    scroll_y: f32,
    view_h: f32,
    icons: &mut IconBank,
    cx: &mut Context<V>,
    on_activate: impl Fn(&mut V, usize, &mut gpui::Window, &mut Context<V>) + Clone + 'static,
    on_context: impl Fn(&mut V, usize, &mut gpui::Window, &mut Context<V>) + Clone + 'static,
) -> (Div, f32) {
    if quicklinks.is_empty() {
        return (empty_state("No matching quicklinks"), 0.0);
    }
    let max_scroll = ((quicklinks.len() as f32 * ROW_H + 20.0) - view_h).max(0.0);
    let mut list = div().w_full().px(px(10.0)).py(px(10.0)).flex().flex_col();

    let icon_img = icons.resolve_gpui(&IconKey::Glyph(SystemGlyph::Quicklink));
    for (idx, q) in quicklinks.iter().enumerate() {
        let top = 10.0 + idx as f32 * ROW_H - scroll_y;
        if top < -ROW_H || top > view_h + ROW_H {
            list = list.child(div().h(px(ROW_H)).flex_shrink_0());
            continue;
        }
        let is_sel = idx == selected;
        let badge = (!q.keyword.is_empty()).then(|| format!("{} ", q.keyword));
        list = list.child(render_subview_row(
            ("ql-row", idx),
            icon_img.clone(),
            q.name.clone(),
            q.url_template.clone(),
            badge,
            is_sel,
            idx,
            cx,
            on_activate.clone(),
            on_context.clone(),
        ));
    }
    (list, max_scroll)
}

#[allow(clippy::too_many_arguments)]
fn render_subview_row<V: 'static>(
    id: (&'static str, usize),
    icon_img: std::sync::Arc<gpui::RenderImage>,
    title: String,
    subtitle: String,
    badge: Option<String>,
    is_sel: bool,
    idx: usize,
    cx: &mut Context<V>,
    on_activate: impl Fn(&mut V, usize, &mut gpui::Window, &mut Context<V>) + 'static,
    on_context: impl Fn(&mut V, usize, &mut gpui::Window, &mut Context<V>) + 'static,
) -> Stateful<Div> {
    let mut row = div()
        .id(id)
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
                on_activate(this, idx, win, cx);
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, win, cx| {
                cx.stop_propagation();
                on_context(this, idx, win, cx);
            }),
        )
        .child(
            div()
                .w(px(36.5))
                .h(px(36.5))
                .flex_shrink_0()
                .overflow_hidden()
                .child(
                    img(ImageSource::Render(icon_img))
                        .w(px(36.5))
                        .h(px(36.5))
                        .object_fit(ObjectFit::Contain),
                ),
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
                        .text_size(px(16.5))
                        .line_height(px(22.0))
                        .font(title_font(FontWeight::MEDIUM))
                        .text_color(hs_white(1.0))
                        .truncate()
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(14.0))
                        .line_height(px(20.0))
                        .font(ui_font(FontWeight::NORMAL))
                        .text_color(hs_white(0.58))
                        .truncate()
                        .child(subtitle),
                ),
        );

    if let Some(b) = badge {
        row = row.child(
            div()
                .ml(px(8.0))
                .px(px(7.0))
                .py(px(2.0))
                .text_size(px(11.5))
                .font(ui_font(FontWeight::MEDIUM))
                .text_color(hs_white(0.68))
                .flex_shrink_0()
                .child(b),
        );
    }

    row
}

fn empty_state(msg: &'static str) -> Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(15.0))
        .font(ui_font(FontWeight::MEDIUM))
        .text_color(hs_white(0.58))
        .child(msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spotlight::data::InputFieldSpec;

    #[test]
    fn prompt_dialog_tabs_and_edits_fields() {
        let prompt = InputPrompt {
            title: "New Snippet".into(),
            submit_label: "Save",
            action_id: ContextActionId::NewSnippet,
            target: None,
            fields: vec![
                InputFieldSpec {
                    label: "Title",
                    placeholder: "Title",
                    initial_value: "Standup".into(),
                    multiline: false,
                },
                InputFieldSpec {
                    label: "Content",
                    placeholder: "Body",
                    initial_value: String::new(),
                    multiline: true,
                },
            ],
        };
        let mut st = PromptDialogState::new(prompt);
        assert_eq!(st.active_field, 0);
        assert!(!st.is_active_multiline());
        st.next_field();
        assert_eq!(st.active_field, 1);
        assert!(st.is_active_multiline());
        st.push_str("Hello {date}");
        assert_eq!(st.values[1], "Hello {date}");
        st.pop_char();
        assert_eq!(st.values[1], "Hello {date");
        st.prev_field();
        assert_eq!(st.active_field, 0);
        st.clear_active();
        assert!(st.values[0].is_empty());
    }
}
