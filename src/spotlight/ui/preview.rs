//! Inline answers and the optional split preview.

use super::{
    ANSWER_H, ContextTarget, Continuous, PILL_H, SpotlightView, Surface, hs_hex, hs_white,
    title_font, ui_font,
};
use crate::spotlight::{
    calculator::CalcResult,
    data::{ClipboardItem, ClipboardKind, ItemPreview, PreviewKind},
    icons::{IconBank, IconKey, SystemGlyph},
};
use gpui::{
    Context, Div, Font, FontWeight, ImageSource, InteractiveElement as _, MouseButton, ObjectFit,
    ParentElement as _, Styled as _, StyledImage as _, div, img, px,
};

pub(super) const INSPECTOR_W: f32 = 286.0;

fn mono_font() -> Font {
    Font {
        weight: FontWeight::NORMAL,
        ..gpui::font("Consolas")
    }
}

impl SpotlightView {
    pub(super) fn render_answer(
        &mut self,
        calc: &CalcResult,
        google: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Div {
        let reveal =
            ((self.motion.primary_h.value - PILL_H) / (ANSWER_H - PILL_H)).clamp(0., 1.) as f32;
        let label = format!("{} =", calc.input_label.trim_end_matches('=').trim());
        let output = calc.primary_value.lines().next().unwrap_or("").to_string();
        let target = ContextTarget::Calculator(calc.clone());
        let secondary = hs_white(0.71);
        let accent = hs_hex(0xffc15c, 1.);
        let row = |id: &'static str, selected: bool| {
            div()
                .id(id)
                .w_full()
                .h(px(64.))
                .px(px(13.))
                .flex()
                .items_center()
                .gap(px(13.))
                .cursor_pointer()
                .surface(
                    Surface::new(21., hs_white(if selected { 0.14 } else { 0. }))
                        .hover(hs_white(0.19)),
                )
        };
        let badge = || {
            div()
                .size(px(39.))
                .flex_shrink_0()
                .flex()
                .justify_center()
                .items_center()
                .rounded(px(12.))
        };
        let subtitle = |text: String| {
            div()
                .truncate()
                .font(ui_font(FontWeight::MEDIUM))
                .text_size(px(12.5))
                .line_height(px(17.))
                .text_color(secondary)
                .child(text)
        };
        let mut rows = div().w_full().px(px(12.)).opacity(reveal).child(
            row("inline-answer", self.selected == 0)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, ev: &gpui::MouseDownEvent, win, cx| {
                        cx.stop_propagation();
                        this.activate_at(0, false, ev.modifiers.control, win, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, win, cx| {
                        cx.stop_propagation();
                        this.open_action_panel_for(target.clone(), win, cx);
                    }),
                )
                .child(
                    badge()
                        .bg(hs_hex(0xff9f0a, 0.22))
                        .text_size(px(23.))
                        .text_color(accent)
                        .child("="),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .truncate()
                                .font(title_font(FontWeight::SEMIBOLD))
                                .text_size(px(21.))
                                .text_color(accent)
                                .line_height(px(25.))
                                .child(output),
                        )
                        .child(subtitle(label)),
                )
                .child(subtitle("Copy  ↵".into())),
        );
        if let Some(index) = google {
            let lens = self.icons.system_glyph_gpui(SystemGlyph::WebSearch);
            rows = rows.child(
                row("answer-web", self.selected == index)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, win, cx| {
                            cx.stop_propagation();
                            this.activate_at(index, false, false, win, cx);
                        }),
                    )
                    .child(
                        badge()
                            .bg(hs_white(0.12))
                            .child(img(ImageSource::Render(lens)).size(px(19.))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .font(ui_font(FontWeight::SEMIBOLD))
                                    .text_size(px(15.))
                                    .line_height(px(20.))
                                    .text_color(hs_white(1.))
                                    .child(format!("Search the web for “{}”", self.query)),
                            )
                            .child(subtitle("Google".into())),
                    ),
            );
        }
        rows
    }
}

/// Split Preview / Inspector Pane rendered on the right side of expanded Spotlight panels.
pub(super) fn render_preview_pane<V: 'static>(
    preview: &ItemPreview,
    clip_item: Option<&ClipboardItem>,
    icons: &mut IconBank,
    cx: &mut Context<V>,
    on_copy_chip: impl Fn(&mut V, String, &mut gpui::Window, &mut Context<V>) + Clone + 'static,
) -> Div {
    let mut pane = div()
        .w(px(INSPECTOR_W))
        .h_full()
        .flex_shrink_0()
        .border_l_1()
        .border_color(hs_white(0.09))
        .px(px(20.0))
        .py(px(24.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        });

    // 1. Visual Hero (Color Swatch / Real Clipboard Image / Shell Thumbnail or Icon + Title)
    if let Some(rgb) = preview.color_rgb {
        pane = pane.child(div().w_full().h(px(88.)).surface(Surface::swatch(14., rgb)));
    } else if let Some(clip) = clip_item
        && matches!(clip.kind, ClipboardKind::Image { .. })
    {
        let img_render = icons.clipboard_preview_gpui(clip);
        pane = pane.child(
            div()
                .w_full()
                .h(px(136.0))
                .surface(Surface::new(14.0, hs_white(0.055)).stroke(1., hs_white(0.10)))
                .p(px(6.0))
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .child(
                    img(ImageSource::Render(img_render))
                        .max_w_full()
                        .max_h(px(124.0))
                        .object_fit(ObjectFit::Contain),
                ),
        );
    } else if preview.kind == PreviewKind::File {
        let thumb = icons.resolve_gpui(&preview.icon_key);
        pane = pane.child(
            div()
                .w_full()
                .py(px(8.0))
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .size(px(52.0))
                        .flex_shrink_0()
                        .surface(Surface::new(12.0, hs_white(0.05)).stroke(1., hs_white(0.10)))
                        .flex()
                        .items_center()
                        .justify_center()
                        .overflow_hidden()
                        .child(
                            img(ImageSource::Render(thumb))
                                .size(px(44.0))
                                .object_fit(ObjectFit::Contain),
                        ),
                )
                .child(render_preview_header_text(preview, icons)),
        );
    } else {
        let icon = icons.resolve_gpui(&preview.icon_key);
        pane = pane.child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .size(px(36.0))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            img(ImageSource::Render(icon))
                                .size(px(36.0))
                                .object_fit(ObjectFit::Contain),
                        ),
                )
                .child(render_preview_header_text(preview, icons)),
        );
    }

    // Color chips (HEX / RGB / HSL)
    if !preview.color_chips.is_empty() {
        let mut chips = div().w_full().flex().flex_col().gap(px(5.0));
        for (idx, (label, val)) in preview.color_chips.iter().enumerate() {
            let val_copy = val.clone();
            let cb = on_copy_chip.clone();
            chips = chips.child(
                div()
                    .id(("prev-color-chip", idx))
                    .w_full()
                    .h(px(26.0))
                    .px(px(9.0))
                    .surface(
                        Surface::new(8.0, hs_white(0.065))
                            .stroke(1., hs_white(0.09))
                            .hover(hs_white(0.14)),
                    )
                    .flex()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, win, cx| {
                            cx.stop_propagation();
                            cb(this, val_copy.clone(), win, cx);
                        }),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font(ui_font(FontWeight::SEMIBOLD))
                            .text_color(hs_white(0.48))
                            .child(*label),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font(mono_font())
                            .text_color(hs_white(0.92))
                            .child(val.clone()),
                    ),
            );
        }
        pane = pane.child(chips);
    }

    // 2. Text / Code / Snippet Preview Body
    if let Some(body) = &preview.text_body
        && !body.trim().is_empty()
    {
        let trimmed: String = body.chars().take(1200).collect();
        let mut body_box = div()
            .w_full()
            .flex_1()
            .min_h(px(64.0))
            .p(px(10.0))
            .surface(
                Surface::new(
                    12.0,
                    hs_hex(0x000000, if preview.is_code { 0.19 } else { 0.10 }),
                )
                .stroke(1., hs_white(0.09)),
            )
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(6.0));

        if preview.is_code {
            body_box = body_box.child(
                div()
                    .w_full()
                    .text_size(px(12.0))
                    .line_height(px(16.0))
                    .font(mono_font())
                    .text_color(hs_white(0.84))
                    .child(trimmed),
            );
        } else {
            body_box = body_box.child(
                div()
                    .w_full()
                    .text_size(px(12.5))
                    .line_height(px(18.0))
                    .font(ui_font(FontWeight::NORMAL))
                    .text_color(hs_white(0.88))
                    .child(trimmed),
            );
        }

        // Dynamic snippet placeholder highlight chips (`{date}`, `{clipboard}`, etc.)
        if !preview.placeholders.is_empty() {
            let mut ph_row = div()
                .w_full()
                .pt(px(6.0))
                .border_t_1()
                .border_color(hs_white(0.08))
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(5.0));
            for ph in &preview.placeholders {
                ph_row = ph_row.child(
                    div()
                        .px(px(6.5))
                        .py(px(2.0))
                        .surface(Surface::new(6.0, hs_white(0.09)).stroke(1., hs_white(0.09)))
                        .text_size(px(11.5))
                        .font(mono_font())
                        .text_color(hs_white(0.87))
                        .child(*ph),
                );
            }
            body_box = body_box.child(ph_row);
        }

        pane = pane.child(body_box);
    } else {
        // Spacer so metadata table anchors cleanly toward bottom when there is no text body
        pane = pane.child(div().flex_1());
    }

    // 3. Structured Metadata Key-Value Rows
    if !preview.metadata.is_empty() {
        let mut meta = div()
            .w_full()
            .flex_shrink_0()
            .pt(px(8.0))
            .border_t_1()
            .border_color(hs_white(0.09))
            .flex()
            .flex_col()
            .gap(px(5.0));

        for (label, value) in preview.metadata.iter().take(6) {
            meta = meta.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.5))
                            .font(ui_font(FontWeight::NORMAL))
                            .text_color(hs_white(0.58))
                            .child(*label),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_size(px(11.5))
                            .font(ui_font(FontWeight::MEDIUM))
                            .text_color(hs_white(0.84))
                            .truncate()
                            .child(value.clone()),
                    ),
            );
        }
        pane = pane.child(meta);
    }

    pane
}

fn render_preview_header_text(preview: &ItemPreview, icons: &mut IconBank) -> Div {
    let mut col = div().flex_1().min_w_0().flex().flex_col().gap(px(2.0));
    let mut title_row = div().w_full().flex().items_center().gap(px(5.0));
    title_row = title_row.child(
        div()
            .flex_1()
            .min_w_0()
            .text_size(px(14.5))
            .line_height(px(19.0))
            .font(title_font(FontWeight::SEMIBOLD))
            .text_color(hs_white(0.98))
            .truncate()
            .child(preview.title.clone()),
    );
    if preview.is_pinned {
        let pin_icon = icons.resolve_gpui(&IconKey::Glyph(SystemGlyph::Pin));
        title_row = title_row.child(
            div()
                .px(px(5.0))
                .py(px(1.5))
                .surface(Surface::new(6., hs_white(0.09)))
                .flex()
                .items_center()
                .gap(px(3.0))
                .child(
                    img(ImageSource::Render(pin_icon))
                        .size(px(10.0))
                        .object_fit(ObjectFit::Contain),
                )
                .child(
                    div()
                        .text_size(px(10.0))
                        .font(ui_font(FontWeight::MEDIUM))
                        .text_color(hs_hex(0xB9D8FF, 0.96))
                        .child("Pinned"),
                ),
        );
    }
    col = col.child(title_row);
    if !preview.subtitle.is_empty() {
        col = col.child(
            div()
                .text_size(px(12.0))
                .line_height(px(16.0))
                .font(ui_font(FontWeight::NORMAL))
                .text_color(hs_white(0.48))
                .truncate()
                .child(preview.subtitle.clone()),
        );
    }
    col
}
