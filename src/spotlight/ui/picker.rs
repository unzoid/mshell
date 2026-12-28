//! Model search temporarily takes over Spotlight. The previous search or chat
//! stays intact while the user filters, changes reasoning or enters a custom ID.
use super::*;
use crate::spotlight::cli::{
    Catalog, Choice, FASTEST, Provider, Request, effort_name, valid_model,
};
use uiui::colors::DynamicColor;

// Monochrome 24-unit paths from @lobehub/icons-static-svg 1.107.0 (MIT).
pub(super) fn logo(provider: Provider) -> Symbol {
    Symbol::new(
        "",
        match provider {
            Provider::Codex => include_str!("../../../assets/spotlight/codex.path"),
            Provider::Claude => include_str!("../../../assets/spotlight/claude.path"),
            Provider::Antigravity => include_str!("../../../assets/spotlight/antigravity.path"),
        },
    )
}

const MODEL_H: f32 = 46.;
const INSET: f32 = 12.;

pub(super) fn model_query(text: &str) -> Option<&str> {
    let text = text.trim_start();
    let prefix = text.get(..6)?;
    let rest = &text[6..];
    (prefix.eq_ignore_ascii_case("/model")
        && (rest.is_empty() || rest.starts_with(char::is_whitespace)))
    .then_some(rest)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Pick {
    Model(Provider, String),
    Custom(Provider),
    Reasoning,
    Effort(&'static str),
    Status,
}

struct Row {
    provider: Provider,
    title: String,
    detail: String,
    action: Pick,
    checked: bool,
}

pub(super) struct Picker {
    catalogs: [Catalog; 3],
    installed: [bool; 3],
    previous: SiriPhase,
    filter: String,
    // A manually typed /model may still be the start of a path like /models.
    awaiting_separator: bool,
    page: Pick,
    selected: usize,
    offset: f32,
}

fn index(provider: Provider) -> usize {
    Provider::ALL.iter().position(|p| *p == provider).unwrap()
}

impl Picker {
    fn catalog(&self, provider: Provider) -> &Catalog {
        &self.catalogs[index(provider)]
    }

    pub(super) fn text(&self) -> String {
        match self.page {
            Pick::Custom(p) => format!("{}  {}", p.name(), self.filter),
            Pick::Reasoning => format!("Reasoning  {}", self.filter),
            _ if self.awaiting_separator => "/model".into(),
            _ => format!("/model {}", self.filter),
        }
    }

    fn rows(&self, choice: &Choice, loading: bool) -> Vec<Row> {
        let current = choice.provider;
        let catalog = self.catalog(current);
        let mut rows = vec![];
        let q = self.filter.trim();
        if let Pick::Custom(provider) = self.page {
            let valid = !q.is_empty() && valid_model(q);
            return vec![Row {
                provider,
                title: if valid {
                    format!("Use {q}")
                } else if q.is_empty() {
                    "Type a model ID".into()
                } else {
                    "Invalid model ID".into()
                },
                detail: provider.name().into(),
                action: if valid {
                    Pick::Model(provider, q.into())
                } else {
                    Pick::Status
                },
                checked: false,
            }];
        }
        if self.page == Pick::Reasoning {
            for id in std::iter::once("").chain(catalog.levels(&choice.model).iter().copied()) {
                rows.push(Row {
                    provider: current,
                    title: effort_name(id).into(),
                    detail: String::new(),
                    checked: catalog.resolve(choice).1 == id,
                    action: Pick::Effort(id),
                });
            }
        } else {
            for provider in
                std::iter::once(current).chain(Provider::ALL.into_iter().filter(|p| *p != current))
            {
                let active = provider == current;
                let catalog = self.catalog(provider);
                let name = provider.name();
                if !self.installed[index(provider)] {
                    rows.push(Row {
                        provider,
                        title: name.into(),
                        detail: "CLI not installed".into(),
                        action: Pick::Status,
                        checked: false,
                    });
                    continue;
                }
                let detail = if !active
                    && matches!(&self.previous, SiriPhase::Chat {messages, ..} if !messages.is_empty())
                {
                    format!("{name} · Clears chat")
                } else {
                    name.into()
                };
                let mut models = vec![
                    (FASTEST, "Fastest available".to_string()),
                    ("", "CLI default".to_string()),
                ];
                models.extend(catalog.0.iter().map(|m| (m.id.as_str(), m.name.clone())));
                if active
                    && choice.model != FASTEST
                    && !choice.model.is_empty()
                    && catalog.find(&choice.model).is_none()
                {
                    models.push((&choice.model, choice.model.clone()));
                }
                for (id, title) in models {
                    let checked = active
                        && (id == choice.model
                            || catalog
                                .find(id)
                                .is_some_and(|m| id != FASTEST && m.matches(&choice.model)));
                    rows.push(Row {
                        provider,
                        title,
                        detail: detail.clone(),
                        checked,
                        action: Pick::Model(provider, id.into()),
                    });
                }
                if provider == Provider::Antigravity && catalog.0.is_empty() {
                    rows.push(Row {
                        provider,
                        title: if loading {
                            "Loading models…"
                        } else {
                            "Check agy sign-in"
                        }
                        .into(),
                        detail: name.into(),
                        checked: false,
                        action: Pick::Status,
                    });
                }
                rows.push(Row {
                    provider,
                    title: "Other model…".into(),
                    detail,
                    checked: false,
                    action: Pick::Custom(provider),
                });
            }
            rows.sort_by_key(|r| (r.action == Pick::Status, !r.checked));
            if self.installed[index(current)] {
                rows.insert(
                    1,
                    Row {
                        provider: current,
                        title: "Model reasoning".into(),
                        detail: effort_name(catalog.resolve(choice).1).into(),
                        action: Pick::Reasoning,
                        checked: false,
                    },
                );
            }
        }
        let query = q.to_lowercase();
        rows.retain(|row| {
            let id = match &row.action {
                Pick::Model(_, id) => id.as_str(),
                _ => "",
            };
            let haystack = format!("{} {} {id}", row.provider.name(), row.title).to_lowercase();
            query.split_whitespace().all(|word| haystack.contains(word))
        });
        rows
    }

    fn reveal(&mut self, n: usize, available: f32) {
        self.selected = self.selected.min(n.saturating_sub(1));
        let height = available - INSET * 2.;
        let top = self.selected as f32 * MODEL_H;
        self.offset = self.offset.min(top).max(top + MODEL_H - height).max(0.);
    }
}

impl SpotlightView {
    pub(super) fn open_models(&mut self, suffix: Option<String>) {
        if self.turn.is_some() || !matches!(self.siri, SiriPhase::Inactive | SiriPhase::Chat { .. })
        {
            self.toast = Some((
                "Stop the answer before changing models".into(),
                Instant::now(),
            ));
            return;
        }
        let picker = Picker {
            catalogs: Provider::ALL.map(Catalog::for_provider),
            installed: Provider::ALL.map(Provider::available),
            previous: std::mem::replace(&mut self.siri, SiriPhase::Inactive),
            page: Pick::Status,
            awaiting_separator: suffix.as_deref() == Some(""),
            filter: suffix
                .as_deref()
                .unwrap_or_default()
                .trim_start()
                .to_owned(),
            selected: 0,
            offset: 0.,
        };
        if picker.catalog(Provider::Antigravity).0.is_empty()
            && self.model_list.is_none()
            && picker.installed[index(Provider::Antigravity)]
        {
            self.model_list = Some((Request::models(), String::new()));
        }
        self.results_due = None;
        self.hover_row = None;
        self.picker = Some(picker);
        self.motion.caret_last_edit = Instant::now();
        self.sync_targets();
    }

    pub(super) fn close_models(&mut self) {
        if let Some(p) = self.picker.take() {
            self.siri = p.previous;
            self.motion.caret_last_edit = Instant::now();
            self.sync_targets();
        }
    }

    pub(super) fn model_height(&self) -> f64 {
        let rows = self
            .picker
            .as_ref()
            .unwrap()
            .rows(&self.choice, self.model_list.is_some());
        f64::from(MODEL_H * rows.len().clamp(1, 9) as f32 + 2. * INSET).min(self.max_panel_height())
    }

    fn choose_model(&mut self, action: Pick) {
        let height = self.max_panel_height() as f32;
        let Some(picker) = &mut self.picker else {
            return;
        };
        let mut choice = self.choice.clone();
        match action {
            Pick::Status => return,
            Pick::Custom(_) | Pick::Reasoning => {
                picker.page = action;
                picker.filter.clear();
                picker.offset = 0.;
                picker.awaiting_separator = false;
                let rows = picker.rows(&self.choice, false);
                picker.selected = rows.iter().position(|row| row.checked).unwrap_or(0);
                picker.reveal(rows.len(), height);
                self.sync_targets();
                return;
            }
            Pick::Model(provider, id) => {
                if provider != choice.provider || id == FASTEST {
                    choice = Choice::fastest(provider);
                }
                choice.model = id;
                if choice.model.is_empty() {
                    choice.effort = "";
                }
            }
            Pick::Effort(e) => choice.effort = e,
        }
        let (resolved, effort) = picker.catalog(choice.provider).resolve(&choice);
        if choice.model != FASTEST {
            choice.model = resolved;
        }
        choice.effort = effort;
        self.close_models();
        if self.choice.provider != choice.provider {
            let draft = std::mem::take(&mut self.chat_input);
            self.clear_chat();
            self.chat_input = draft;
        }
        self.choice = choice;
        if self.choice.save().is_err() {
            self.toast = Some((
                "Selection saved for this session only".into(),
                Instant::now(),
            ));
        }
    }

    pub(super) fn model_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let ctrl = ks.modifiers.control;
        let available = self
            .max_panel_height()
            .min(f64::from(9. * MODEL_H + INSET * 2.)) as f32;
        let picker = self.picker.as_mut().unwrap();
        let rows = picker.rows(&self.choice, self.model_list.is_some());
        let input = match ks.key.as_str() {
            "v" if ctrl => cx
                .read_from_clipboard()
                .and_then(|clip| clip.text())
                .map(|s| s.replace(['\n', '\r'], " ")),
            key if !ctrl && !ks.modifiers.alt => ks
                .key_char
                .as_deref()
                .or_else(|| (key == "space").then_some(" "))
                .or_else(|| (key.len() == 1).then_some(key))
                .filter(|s| !s.chars().any(char::is_control))
                .map(str::to_owned),
            _ => None,
        };
        if picker.awaiting_separator {
            let resumed = match (ks.key.as_str(), input.as_deref()) {
                ("backspace", _) if !ctrl => Some("/mode".to_string()),
                (_, Some(s)) if !s.starts_with(char::is_whitespace) => Some(format!("/model{s}")),
                _ => None,
            };
            if let Some(text) = resumed {
                self.close_models();
                if matches!(self.siri, SiriPhase::Chat { .. }) {
                    self.chat_input = text;
                } else {
                    self.query = text;
                    self.query_edited();
                }
                return;
            }
        }
        match ks.key.as_str() {
            "m" if ctrl => return self.close_models(),
            "up" | "down" => {
                let delta = if ks.key == "up" { -1 } else { 1 };
                picker.selected = picker.selected.saturating_add_signed(delta);
                picker.reveal(rows.len(), available);
                return;
            }
            "enter" | "right" | "tab" => {
                if let Some(row) = rows.get(picker.selected)
                    && (ks.key == "enter"
                        || matches!(row.action, Pick::Custom(_) | Pick::Reasoning))
                {
                    self.choose_model(row.action.clone());
                }
                return;
            }
            "escape" | "left" => {
                if picker.page != Pick::Status {
                    picker.page = Pick::Status;
                    picker.filter.clear();
                } else if !picker.filter.is_empty() {
                    picker.filter.clear();
                } else {
                    return self.close_models();
                }
            }
            "backspace" if picker.filter.is_empty() => {
                if picker.page == Pick::Status {
                    return self.close_models();
                }
                picker.page = Pick::Status;
            }
            "backspace" if ctrl => picker.filter.clear(),
            "backspace" => {
                picker.filter.pop();
            }
            _ => {
                let Some(text) = input else { return };
                picker.awaiting_separator = false;
                if picker.filter.is_empty() {
                    picker.filter.push_str(text.trim_start());
                } else {
                    picker.filter.push_str(&text);
                }
            }
        }
        picker.selected = 0;
        picker.offset = 0.;
        self.motion.caret_last_edit = Instant::now();
        self.sync_targets();
    }

    pub(super) fn poll_models(&mut self) {
        let Some((request, buffer)) = &mut self.model_list else {
            return;
        };
        let Some(output) = request.poll() else { return };
        buffer.push_str(&output.text);
        if !output.done {
            return;
        }
        let catalog = Catalog::antigravity(buffer);
        self.model_list = None;
        catalog.remember();
        if let Some(picker) = &mut self.picker {
            let old = picker
                .rows(&self.choice, true)
                .get(picker.selected)
                .map(|r| r.action.clone());
            picker.catalogs[index(Provider::Antigravity)] = catalog;
            let rows = picker.rows(&self.choice, false);
            if let Some(action) = old
                && let Some(i) = rows.iter().position(|r| r.action == action)
            {
                picker.selected = i;
            }
            picker.reveal(rows.len(), self.motion.panel_h.target as f32);
            self.sync_targets();
        }
    }

    pub(super) fn scroll_models(&mut self, dy: f32) {
        if let Some(p) = &mut self.picker {
            p.offset = (p.offset + dy).max(0.);
        }
    }

    pub(super) fn render_models(&mut self, cx: &mut Context<Self>) -> Div {
        let p = self.picker.as_mut().unwrap();
        let rows = p.rows(&self.choice, self.model_list.is_some());
        if rows.is_empty() {
            return empty_list("No matching models");
        }
        let view_h = self.motion.panel_h.target as f32;
        let max = (rows.len() as f32 * MODEL_H + INSET * 2. - view_h).max(0.);
        p.offset = p.offset.clamp(0., max);
        let mut list = div().w_full().flex().flex_col().p(px(INSET));
        for (i, row) in rows.into_iter().enumerate() {
            let selected = i == p.selected;
            let enabled = row.action != Pick::Status;
            let symbol = match row.action {
                Pick::Reasoning => Some(Symbol::SLIDERS),
                Pick::Effort(_) => None,
                _ => Some(logo(row.provider)),
            };
            let accessory = if row.checked {
                Some(Symbol::CHECKMARK)
            } else if matches!(row.action, Pick::Reasoning | Pick::Custom(_)) {
                Some(Symbol::CHEVRON)
            } else {
                None
            };
            list = list.child(
                div()
                    .id(("model", i))
                    .w_full()
                    .h(px(MODEL_H))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .px(px(18.))
                    .gap(px(14.))
                    .opacity(if enabled { 1. } else { 0.52 })
                    .surface(
                        Surface::new(25., hs_white(if selected && enabled { 0.125 } else { 0. }))
                            .hover(hs_white(if enabled { 0.12 } else { 0. })),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.choose_model(row.action.clone());
                            cx.notify();
                        }),
                    )
                    .children(symbol.map(|s| s.icon(15., DynamicColor::LABEL)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(16.))
                            .font(ui_font(FontWeight::MEDIUM))
                            .text_color(hs_white(0.98))
                            .child(row.title),
                    )
                    .child(
                        div()
                            .text_size(px(13.5))
                            .text_color(hs_white(0.57))
                            .child(row.detail),
                    )
                    .child(
                        div()
                            .w(px(17.))
                            .children(accessory.map(|s| s.icon(12., DynamicColor::LABEL))),
                    ),
            );
        }
        wrap_with_scrollbar(list, p.offset, max, view_h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slash_command_respects_path_boundaries() {
        assert_eq!(model_query("/model"), Some(""));
        assert_eq!(model_query("/MODEL   opus"), Some("   opus"));
        for path in ["/models", "/model/foo", "/mode", "/模型"] {
            assert!(model_query(path).is_none());
        }
    }

    #[test]
    fn models_filter_by_provider_and_keep_custom_ids() {
        let mut p = Picker {
            catalogs: Provider::ALL.map(|_| Catalog::default()),
            installed: [true, true, false],
            previous: SiriPhase::Inactive,
            awaiting_separator: false,
            filter: String::new(),
            page: Pick::Status,
            selected: 0,
            offset: 0.,
        };
        let mut choice = Choice::fastest(Provider::Codex);
        choice.model = "vendor/model-name".into();
        let rows = p.rows(&choice, false);
        assert!(rows[0].checked);
        assert_eq!(
            rows[0].action,
            Pick::Model(Provider::Codex, choice.model.clone())
        );
        assert_eq!(rows[1].action, Pick::Reasoning);
        p.filter = "claude default".into();
        assert_eq!(
            p.rows(&choice, false)[0].action,
            Pick::Model(Provider::Claude, String::new())
        );
        p.page = Pick::Custom(Provider::Codex);
        p.filter = "-invalid".into();
        assert_eq!(p.rows(&choice, false)[0].action, Pick::Status);
        p.filter = "vendor/model".into();
        assert_eq!(
            p.rows(&choice, false)[0].action,
            Pick::Model(Provider::Codex, "vendor/model".into())
        );
    }
}
