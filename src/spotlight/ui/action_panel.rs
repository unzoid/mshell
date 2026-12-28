//! Filterable secondary actions presented on Spotlight's own results glass.
use super::*;
const ACTION_ROW_H: f32 = 41.;
const HEADER: f32 = 53.;
const BOTTOM: f32 = 12.;

#[derive(Clone, Debug)]
pub(super) struct ActionPanelState {
    pub target: ContextTarget,
    pub actions: Vec<ContextAction>,
    pub filter: String,
    pub selected: usize,
    pub scroll_y: f32,
}

impl ActionPanelState {
    pub fn open(target: ContextTarget, actions: Vec<ContextAction>) -> Self {
        Self {
            target,
            actions,
            filter: String::new(),
            selected: 0,
            scroll_y: 0.0,
        }
    }

    pub fn filtered_indices(&self) -> Vec<usize> {
        let q = self.filter.trim().to_ascii_lowercase();
        if q.is_empty() {
            return (0..self.actions.len()).collect();
        }
        self.actions
            .iter()
            .enumerate()
            .filter_map(|(i, a)| {
                let title_l = a.title.to_ascii_lowercase();
                if title_l.contains(&q) || subseq_match(&q, &title_l) {
                    Some(i)
                } else {
                    None
                }
            })
            .collect()
    }

    pub fn clamp_selection(&mut self) {
        let len = self.filtered_indices().len();
        if len == 0 {
            self.selected = 0;
        } else if self.selected >= len {
            self.selected = len - 1;
        }
    }

    pub fn move_selection(&mut self, delta: isize, height: f32) {
        let len = self.filtered_indices().len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        let next = (self.selected as isize + delta).clamp(0, (len - 1) as isize) as usize;
        self.selected = next;
        let top = next as f32 * ACTION_ROW_H;
        let view_h = (height - HEADER - BOTTOM).max(ACTION_ROW_H);
        if top < self.scroll_y {
            self.scroll_y = top;
        } else if top + ACTION_ROW_H > self.scroll_y + view_h {
            self.scroll_y = (top + ACTION_ROW_H - view_h).max(0.0);
        }
    }

    pub fn selected_action_index(&self) -> Option<usize> {
        let indices = self.filtered_indices();
        indices.get(self.selected).copied()
    }

    pub fn height(&self) -> f64 {
        f64::from(
            HEADER + BOTTOM + ACTION_ROW_H * self.filtered_indices().len().clamp(1, 10) as f32,
        )
    }
}

fn subseq_match(needle: &str, haystack: &str) -> bool {
    let mut chars = needle.chars();
    let Some(mut cur) = chars.next() else {
        return true;
    };
    for h in haystack.chars() {
        if h == cur {
            match chars.next() {
                Some(next) => cur = next,
                None => return true,
            }
        }
    }
    false
}
impl SpotlightView {
    pub(super) fn close_accessory(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex_shrink_0()
            .size(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(hs_white(0.10))
            .cursor_pointer()
            .hover(|s| s.bg(hs_white(0.2)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    if this.picker.is_some() {
                        this.close_models();
                    } else {
                        this.action_panel = None;
                        this.sync_targets();
                    }
                    cx.notify();
                }),
            )
            .child(Symbol::XMARK.icon(11., uiui::colors::DynamicColor::LABEL))
    }

    pub(super) fn render_action_list(&mut self, cx: &mut Context<Self>) -> Div {
        let close = self.close_accessory(cx);
        let state = self.action_panel.as_mut().unwrap();
        let indices = state.filtered_indices();
        let height = (self.motion.panel_h.target as f32 - HEADER - BOTTOM).max(ACTION_ROW_H);
        let max = (indices.len() as f32 * ACTION_ROW_H - height).max(0.);
        state.scroll_y = state.scroll_y.clamp(0., max);
        let mut list = div().w_full().px(px(11.)).flex().flex_col();
        for (i, &idx) in indices.iter().enumerate() {
            let item = &state.actions[idx];
            let selected = state.selected == i;
            let icon = self.icons.resolve_gpui(&item.icon);
            let color = if item.destructive {
                hs_hex(0xff8279, 1.)
            } else {
                hs_white(0.98)
            };
            list = list.child(
                div()
                    .id(("ctx-act", idx))
                    .flex_shrink_0()
                    .w_full()
                    .h(px(ACTION_ROW_H))
                    .px(px(17.))
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .selection(22., selected)
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, win, cx| {
                            cx.stop_propagation();
                            this.execute_action_panel_index(idx, win, cx);
                        }),
                    )
                    .child(
                        img(ImageSource::Render(icon))
                            .size(px(20.))
                            .opacity(0.82)
                            .object_fit(ObjectFit::Contain),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(15.5))
                            .font(ui_font(FontWeight::NORMAL))
                            .text_color(color)
                            .child(item.title.clone()),
                    )
                    .children(item.shortcut.map(|key| {
                        div().text_size(px(13.)).text_color(hs_white(0.53)).child(
                            key.replace("Ctrl+", "⌃")
                                .replace("Shift+", "⇧")
                                .replace("Alt+", "⌥"),
                        )
                    })),
            );
        }
        let empty = state.filter.is_empty();
        let header = div()
            .h(px(HEADER))
            .flex_shrink_0()
            .flex()
            .items_center()
            .pl(px(28.))
            .pr(px(19.))
            .gap(px(12.))
            .child(Symbol::MAGNIFYING_GLASS.icon(14., uiui::colors::DynamicColor::SECONDARY_LABEL))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(15.5))
                    .text_color(hs_white(if empty { 0.6 } else { 1. }))
                    .child(if empty {
                        "Search Actions".into()
                    } else {
                        state.filter.clone()
                    }),
            )
            .child(close);
        div()
            .size_full()
            .flex()
            .flex_col()
            .pb(px(BOTTOM))
            .child(header)
            .child(if indices.is_empty() {
                empty_list("No matching actions")
            } else {
                wrap_with_scrollbar(list, state.scroll_y, max, height)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_action(id: ContextActionId, title: &str, destructive: bool) -> ContextAction {
        ContextAction {
            id,
            title: title.to_string(),
            shortcut: Some("Ctrl+Shift+C"),
            icon: IconKey::Glyph(SystemGlyph::Copy),
            destructive,
            needs_confirm: destructive,
            needs_input: None,
        }
    }

    #[test]
    fn action_panel_filter_and_navigation() {
        let mut st = ActionPanelState::open(
            ContextTarget::App("app:test".into()),
            vec![
                dummy_action(ContextActionId::Open, "Open", false),
                dummy_action(ContextActionId::CopyPath, "Copy Path", false),
                dummy_action(
                    ContextActionId::MoveToRecycleBin,
                    "Move to Recycle Bin",
                    true,
                ),
            ],
        );
        assert_eq!(st.filtered_indices(), vec![0, 1, 2]);
        st.move_selection(2, 300.);
        assert_eq!(st.selected_action_index(), Some(2));
        st.filter = "path".to_string();
        st.clamp_selection();
        assert_eq!(st.filtered_indices(), vec![1]);
        assert_eq!(st.selected_action_index(), Some(1));
        st.filter = "mrcb".to_string(); // subsequence match for Move to Recycle Bin
        st.clamp_selection();
        assert_eq!(st.filtered_indices(), vec![2]);
    }
}
