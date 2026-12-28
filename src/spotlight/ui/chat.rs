use super::*;
use crate::spotlight::cli::{Choice, Request};

pub(super) struct Turn {
    request: Request,
    buffer: String,
    done: bool,
    failed: bool,
    first: Option<Instant>,
}

impl Turn {
    fn new(choice: Choice, history: &[ChatMessage], question: &str) -> Self {
        Self {
            request: Request::ask(choice, history, question),
            buffer: String::new(),
            done: false,
            failed: false,
            first: None,
        }
    }

    pub(super) fn opacity(&self) -> f32 {
        self.first
            .map_or(1., |t| 1. - (t.elapsed().as_secs_f32() / 0.16).min(1.))
    }
}

// A single contour keeps the tail tangent to the pill, even on a fractional
// display scale. Two translucent layers would leave a bright triangular seam.
pub(super) fn bubble(text: String, tail: f32) -> Div {
    div()
        .relative()
        .min_w(px(34.))
        .max_w(px(302.))
        .px(px(12.))
        .py(px(6.))
        .text_size(px(13.5))
        .line_height(px(20.))
        .font(ui_font(FontWeight::NORMAL))
        .text_color(hs_white(0.90))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), win, _| {
                    let at = |x, y| bounds.origin + gpui::point(px(x), px(y));
                    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                    let r = 16_f32.min(w * 0.5).min(h * 0.5);
                    let k = r * 0.552285;
                    let mut path = gpui::PathBuilder::fill();
                    path.move_to(at(r, 0.));
                    path.line_to(at(w - r, 0.));
                    path.cubic_bezier_to(at(w, r), at(w - r + k, 0.), at(w, r - k));
                    path.line_to(at(w, h - r));
                    // Follow the lower-right arc to its tangent, roll inward, and
                    // trace the underside of the tip back onto the horizontal edge.
                    path.cubic_bezier_to(at(w - 6.5, h - 3.), at(w, h - 10.6), at(w - 2.6, h - 6.));
                    path.cubic_bezier_to(
                        at(w - 12. + 5. * tail, h + 5.4 * tail),
                        at(w - 8.5, h - 1.5),
                        at(w - 10. + 1.2 * tail, h - 0.7 + 3.4 * tail),
                    );
                    path.cubic_bezier_to(
                        at(w - 18., h),
                        at(w - 13. + 4. * tail, h + 5.4 * tail),
                        at(w - 15., h),
                    );
                    path.line_to(at(r, h));
                    path.cubic_bezier_to(at(0., h - r), at(r - k, h), at(0., h - r + k));
                    path.line_to(at(0., r));
                    path.cubic_bezier_to(at(r, 0.), at(0., r - k), at(r - k, 0.));
                    path.close();
                    if let Ok(path) = path.build() {
                        win.paint_path(path, hs_white(0.077));
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
        .child(text)
}

impl SpotlightView {
    pub(super) fn clear_chat(&mut self) {
        self.turn = None;
        self.chat_input.clear();
        self.answers.clear();
        self.history_glide = None;
        self.chat_scroll = gpui::ScrollHandle::new();
        if let SiriPhase::Chat {
            messages, thinking, ..
        } = &mut self.siri
        {
            messages.clear();
            *thinking = None;
        }
        self.motion.caret_last_edit = Instant::now();
    }

    pub(super) fn start_siri(
        &mut self,
        prompt: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_chat();
        self.chat_controls.set_expanded(false, cx);
        self.results_due = None;
        self.editing_quick_key = None;
        self.hover_row = None;
        let now = Instant::now();
        let prompt = prompt.trim();
        if prompt.is_empty() {
            // Opening the composer must never submit a made-up question.
            self.siri = SiriPhase::Chat {
                entered: now,
                messages: vec![],
                thinking: None,
                expanded: false,
            };
        } else {
            self.turn = Some(Turn::new(self.choice.clone(), &[], prompt));
            self.siri = SiriPhase::Working {
                started: now,
                prompt: prompt.to_owned(),
            };
        }
        self.sync_targets();
        cx.notify();
        window.refresh();
    }

    pub(super) fn send_chat_followup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(filter) = picker::model_query(&self.chat_input).map(str::to_owned) {
            if self.turn.is_none() {
                self.chat_input.clear();
                self.open_models(Some(filter));
            }
            return;
        }
        let text = self.chat_input.trim();
        if text.is_empty() || self.turn.is_some() {
            return;
        }
        if let SiriPhase::Chat {
            messages, thinking, ..
        } = &mut self.siri
        {
            self.turn = Some(Turn::new(self.choice.clone(), messages, text));
            let now = Instant::now();
            messages.push(ChatMessage {
                is_user: true,
                text: text.into(),
                sent_at: now,
                failed: false,
            });
            *thinking = Some(now);
            self.chat_input.clear();
            if self.motion.reduced {
                self.chat_scroll.scroll_to_top_of_item(messages.len() - 1);
            } else {
                self.history_glide = Some((now, f32::from(self.chat_scroll.offset().y)));
            }
            self.motion.caret_last_edit = now;
            cx.notify();
            window.refresh();
        }
    }

    pub(super) fn stop_turn(&mut self) {
        self.history_glide = None;
        self.turn = None;
        if let SiriPhase::Chat {
            messages, thinking, ..
        } = &mut self.siri
        {
            if thinking.take().is_some() {
                if let Some(msg) = messages.pop()
                    && self.chat_input.is_empty()
                {
                    self.chat_input = msg.text;
                }
            } else if let Some(msg) = messages.last_mut() {
                msg.failed = true;
            }
        }
    }

    pub(super) fn advance_chat(&mut self) {
        let Some(turn) = &mut self.turn else {
            return;
        };
        let now = Instant::now();
        if let Some(output) = turn.request.poll() {
            turn.buffer.push_str(&output.text);
            if let Some(error) = output.error {
                if !turn.buffer.is_empty()
                    || matches!(self.siri, SiriPhase::Chat { thinking: None, .. })
                {
                    turn.buffer.push_str("\n\n");
                }
                turn.buffer.push_str(&error);
                turn.failed = true;
            }
            turn.done = output.done;
            if !turn.buffer.is_empty() {
                turn.first.get_or_insert(now);
            }
        }
        let Some(first) = turn.first else {
            return;
        };
        match &mut self.siri {
            SiriPhase::Working { started, prompt } => {
                if !self.motion.reduced && started.elapsed().as_secs_f32() < 0.55 {
                    return;
                }
                self.siri = SiriPhase::Chat {
                    entered: now,
                    messages: vec![
                        ChatMessage {
                            is_user: true,
                            text: std::mem::take(prompt),
                            sent_at: *started,
                            failed: false,
                        },
                        ChatMessage {
                            is_user: false,
                            text: std::mem::take(&mut turn.buffer),
                            sent_at: now,
                            failed: turn.failed,
                        },
                    ],
                    thinking: None,
                    expanded: false,
                };
                if turn.done {
                    self.turn = None;
                }
                self.sync_targets();
                return;
            }
            SiriPhase::Chat {
                messages, thinking, ..
            } => {
                if let Some(started) = thinking {
                    if !self.motion.reduced
                        && (started.elapsed().as_secs_f32() < 0.60
                            || first.elapsed().as_secs_f32() < 0.16)
                    {
                        return;
                    }
                    self.history_glide = None;
                    *thinking = None;
                    messages.push(ChatMessage {
                        is_user: false,
                        text: String::new(),
                        sent_at: now,
                        failed: false,
                    });
                }
                if let Some(msg) = messages.last_mut() {
                    msg.text.push_str(&turn.buffer);
                    msg.failed = turn.failed;
                    turn.buffer.clear();
                }
            }
            SiriPhase::Inactive => {}
        }
        if turn.done {
            self.turn = None;
        }
    }

    pub(super) fn update_send_button(&mut self, cx: &mut Context<Self>) {
        let mode = if self.turn.is_some() {
            2
        } else if self.chat_input.trim().is_empty() {
            0
        } else {
            1
        };
        if mode == self.send_mode {
            return;
        }
        self.send_mode = mode;
        let (symbol, label) = match mode {
            2 => (
                Symbol::new(
                    "",
                    "M6 5h12a1 1 0 0 1 1 1v12a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1z",
                ),
                "Stop answer",
            ),
            1 => (Symbol::new("M12 19V5M5 12l7-7 7 7", ""), "Send message"),
            _ => (Symbol::SLIDERS, "Search models"),
        };
        self.chat_controls.mic.update(cx, |button, cx| {
            button.set_symbol(Some(symbol), cx);
            button.set_accessibility_label(label, cx);
        });
    }
}
