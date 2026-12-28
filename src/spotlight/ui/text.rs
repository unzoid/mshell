//! Use the same glyph atlas throughout the focus transition. Only brief,
//! defocused labels need multiple samples, never the whole window.
use super::{hs_white, title_font, ui_font};
use crate::spotlight::siri::{reply_delay, reply_progress};
use gpui::{
    Div, Font, FontWeight, ParentElement as _, SharedString, Styled as _, TextAlign, TextRun,
    Window, canvas, div, point, px,
};
use std::{
    ops::Range,
    rc::Rc,
    time::{Duration, Instant},
};

fn run(len: usize, font: Font, alpha: f32) -> TextRun {
    TextRun {
        len,
        font,
        color: gpui::hsla(0., 0., 1., alpha.clamp(0., 1.)),
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

pub(super) fn focus_text(
    label: impl Into<SharedString>,
    font: Font,
    size: f32,
    height: f32,
    alpha: f32,
    focus: f32,
) -> Div {
    let text = label.into();
    let base = div()
        .text_size(px(size))
        .line_height(px(height))
        .font(font.clone())
        .whitespace_nowrap();
    if focus >= 0.995 || alpha < 0.005 {
        return base.text_color(hs_white(alpha)).child(text);
    }
    // Sample a Gaussian disc over *one* DirectWrite layout. Opposite pairs
    // keep the centroid stationary as the radius shrinks. No render targets
    // or per-frame glyph textures, including during repeated searches.
    base.relative()
        .text_color(hs_white(0.))
        .child(text.clone())
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), win, cx| {
                    let sigma = (1. - focus).powf(1.45) * size * 0.28;
                    let pairs = if sigma > 1.8 {
                        22
                    } else if sigma > 0.65 {
                        12
                    } else {
                        6
                    };
                    let opacity = alpha * (0.66 + 0.34 * focus);
                    let ink = sample_alpha(opacity, pairs);
                    let line = win.text_system().shape_line(
                        text.clone(),
                        px(size),
                        &[run(text.len(), font.clone(), ink)],
                        None,
                    );
                    let mut draw = |x, y| {
                        let _ = line.paint(
                            bounds.origin + point(px(x), px(y)),
                            px(height),
                            TextAlign::Left,
                            None,
                            win,
                            cx,
                        );
                    };
                    blur_samples(sigma, pairs, &mut draw);
                },
            )
            .absolute()
            .inset_0(),
        )
}

fn sample_alpha(alpha: f32, pairs: usize) -> f32 {
    if pairs == 0 {
        return alpha;
    }
    1. - (1. - alpha.min(0.99)).powf(1. / (2 * pairs + 1) as f32)
}

fn blur_samples(sigma: f32, pairs: usize, mut draw: impl FnMut(f32, f32)) {
    draw(0., 0.);
    for n in 1..=pairs {
        let q = n as f32 / (pairs as f32 + 0.5);
        let r = sigma * (-2. * (1. - q).ln()).sqrt();
        let (s, c) = (n as f32 * 2.3999631).sin_cos();
        draw(c * r, s * r);
        draw(-c * r, -s * r);
    }
}

/// A continuous front of ink for both final-only and token-streaming CLIs.
/// Each piece retains its own clock when a chunk extends an existing line.
#[derive(Clone, Copy)]
struct Ink {
    end: usize,
    at: f32,
}

fn ink_times(text: &str, old: Option<&Row>, arrival: f32, age: f32) -> Vec<Ink> {
    let mut ink = Vec::new();
    let mut start = 0;
    if let Some(old) = old {
        for &piece in &old.ink {
            if text.get(start..piece.end) != old.text.get(start..piece.end) {
                break;
            }
            start = piece.end;
            ink.push(piece);
        }
    }
    let base = ink.last().map_or(arrival, |previous| previous.at.max(age));
    let mut end = start;
    for word in text[start..].split_inclusive(char::is_whitespace) {
        let delay = 0.077 * (end - start) as f32 / (text.len() - start) as f32;
        end += word.len();
        ink.push(Ink {
            end,
            at: base + delay,
        });
    }
    ink
}

struct Row {
    text: SharedString,
    top: f32,
    height: f32,
    size: f32,
    weight: FontWeight,
    left: f32,
    arrival: f32,
    ink: Vec<Ink>,
    bold: Vec<Range<usize>>,
    bullet: bool,
}

const BULLET_INDENT: f32 = 22.;

/// Strip inline markers and return the byte ranges they made bold. A marker
/// that has not closed yet (still streaming) stays bold to the end.
fn inline_marks(line: &str) -> (String, Vec<Range<usize>>) {
    let mut text = String::new();
    let mut bold = Vec::new();
    for (i, part) in line.split("**").enumerate() {
        let start = text.len();
        text.extend(part.chars().filter(|&c| c != '`'));
        if i % 2 == 1 && text.len() > start {
            bold.push(start..text.len());
        }
    }
    (text, bold)
}

/// Cut `start..end` wherever boldness changes.
fn weights(start: usize, end: usize, bold: &[Range<usize>]) -> Vec<(usize, bool)> {
    let mut out = Vec::new();
    let mut at = start;
    for b in bold {
        let (from, to) = (b.start.max(at), b.end.min(end));
        if from >= to {
            continue;
        }
        if from > at {
            out.push((from - at, false));
        }
        out.push((to - from, true));
        at = to;
    }
    if at < end {
        out.push((end - at, false));
    }
    out
}

fn face(size: f32, weight: FontWeight) -> Font {
    if size >= 17. {
        title_font(weight)
    } else {
        ui_font(weight)
    }
}

fn weight_of(bold: bool, base: FontWeight) -> FontWeight {
    if bold { FontWeight::SEMIBOLD } else { base }
}

/// Wrap once per edit or width change. Keep line boxes fixed throughout
/// the reveal, including when a CLI adds text to the last row.
#[derive(Default)]
pub(super) struct Answer {
    width: f32,
    len: usize,
    rows: Rc<Vec<Row>>,
    last_update: Option<Instant>,
    height: f32,
}

impl Answer {
    pub(super) fn height(&self) -> f32 {
        self.height
    }
    pub(super) fn animating(&self) -> bool {
        self.last_update
            .is_some_and(|t| t.elapsed() < Duration::from_millis(750))
    }

    fn layout(&mut self, text: &str, width: f32, age: f32, window: &Window) {
        let growing =
            age != f32::MAX && self.len > 0 && self.width == width && text.len() > self.len;
        let old_count = self.rows.len();
        if growing {
            self.last_update = Some(Instant::now());
        }
        let mut rows = vec![];
        self.height = 0.;
        self.width = width;
        self.len = text.len();
        let mut code = false;
        let mut after_bullet = false;
        for paragraph in text.lines() {
            if paragraph.starts_with("```") {
                code = !code;
                continue;
            }
            if paragraph.trim().is_empty() {
                self.height += 9.;
                after_bullet = false;
                continue;
            }
            let heading = !code
                && ["# ", "## ", "### "]
                    .iter()
                    .any(|p| paragraph.starts_with(p));
            let bullet = !code && (paragraph.starts_with("- ") || paragraph.starts_with("* "));
            let (size, height, weight) = if heading {
                (21.5, 26., FontWeight::SEMIBOLD)
            } else {
                (15., 18., FontWeight::NORMAL)
            };
            let (clean, bold) = if code {
                (paragraph.to_owned(), vec![])
            } else {
                let line = if heading {
                    paragraph.trim_start_matches('#').trim_start()
                } else if bullet {
                    &paragraph[2..]
                } else {
                    paragraph
                };
                inline_marks(line)
            };
            if heading && self.height > 0. {
                self.height += 8.;
            }
            let indent = if bullet { BULLET_INDENT } else { 0. };
            if bullet && after_bullet {
                self.height += 9.;
            }
            after_bullet = bullet;
            let runs: Vec<_> = weights(0, clean.len(), &bold)
                .into_iter()
                .map(|(len, b)| run(len, face(size, weight_of(b, weight)), 1.))
                .collect();
            if let Ok(lines) = window.text_system().shape_text(
                clean.clone().into(),
                px(size),
                &runs,
                Some(px(width - indent)),
                None,
            ) {
                for line in lines {
                    // Only break at shaped cluster boundaries, including long URLs.
                    let mut breaks = line
                        .wrap_boundaries()
                        .iter()
                        .map(|b| line.unwrapped_layout.runs[b.run_ix].glyphs[b.glyph_ix].index)
                        .filter(|&i| i > 0 && clean.is_char_boundary(i))
                        .collect::<Vec<_>>();
                    breaks.sort_unstable();
                    breaks.dedup();
                    let mut start = 0;
                    for end in breaks.into_iter().chain([clean.len()]) {
                        let part = clean[start..end].trim_end();
                        let text = part.to_owned();
                        let row_bold = bold
                            .iter()
                            .map(|b| b.start.max(start)..b.end.min(start + part.len()))
                            .filter(|b| b.start < b.end)
                            .map(|b| b.start - start..b.end - start)
                            .collect();
                        let old = growing.then(|| self.rows.get(rows.len())).flatten();
                        let arrival = if growing {
                            old.map_or_else(
                                || age + reply_delay(rows.len().saturating_sub(old_count)),
                                |row| row.arrival,
                            )
                        } else {
                            reply_delay(rows.len())
                        };
                        rows.push(Row {
                            arrival,
                            ink: ink_times(&text, old, arrival, age),
                            text: text.into(),
                            top: self.height,
                            height,
                            size,
                            weight,
                            left: indent,
                            bold: row_bold,
                            bullet: bullet && start == 0,
                        });
                        self.height += height;
                        start = end;
                    }
                }
            }
            if heading {
                self.height += 6.;
            }
        }
        self.rows = Rc::new(rows);
    }

    pub(super) fn render(&mut self, text: &str, width: f32, age: f32, window: &Window) -> Div {
        if width != self.width || text.len() != self.len {
            self.layout(text, width, age, window);
        }
        let rows = self.rows.clone();
        div().w_full().h(px(self.height)).relative().child(
            canvas(
                |_, _, _| (),
                move |bounds, (), win, cx| {
                    let mask = win.content_mask().bounds;
                    for r in rows.iter() {
                        let t = reply_progress(age, r.arrival);
                        let origin = bounds.origin + point(px(r.left), px(r.top + 14. * (1. - t)));
                        if origin.y > mask.bottom() {
                            break;
                        }
                        if origin.y + px(r.height) < mask.top() || t <= 0.001 {
                            continue;
                        }
                        let edge = (f32::from(origin.y - mask.top()) / 68.).clamp(0., 1.);
                        let edge = edge * edge * (3. - 2. * edge);
                        let alpha = 0.22 + 0.70 * edge;
                        // Defocus just the leading edge. Once in place, each
                        // line takes a single paint even while new tokens arrive.
                        let sigma = (1. - t * 1.65).max(0.) * 1.55;
                        let pairs = if sigma > 0.25 { 5 } else { 0 };
                        let mut runs = Vec::new();
                        let push = |runs: &mut Vec<TextRun>, start, end, alpha| {
                            for (len, b) in weights(start, end, &r.bold) {
                                runs.push(run(len, face(r.size, weight_of(b, r.weight)), alpha));
                            }
                        };
                        let mut start = 0;
                        if r.ink.last().is_some_and(|s| age < s.at + 0.25) {
                            for segment in &r.ink {
                                let a = reply_progress(age, segment.at) * alpha;
                                push(&mut runs, start, segment.end, sample_alpha(a, pairs));
                                start = segment.end;
                            }
                        } else {
                            push(&mut runs, 0, r.text.len(), alpha);
                        }
                        let line =
                            win.text_system()
                                .shape_line(r.text.clone(), px(r.size), &runs, None);
                        if r.bullet {
                            let dot = win.text_system().shape_line(
                                "•".into(),
                                px(r.size),
                                &[run("•".len(), ui_font(r.weight), alpha * t * 0.45)],
                                None,
                            );
                            let _ = dot.paint(
                                origin - point(px(BULLET_INDENT), px(0.)),
                                px(r.height),
                                TextAlign::Left,
                                None,
                                win,
                                cx,
                            );
                        }
                        blur_samples(sigma, pairs, |x, y| {
                            let _ = line.paint(
                                origin + point(px(x), px(y)),
                                px(r.height),
                                TextAlign::Left,
                                None,
                                win,
                                cx,
                            );
                        });
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn blur_preserves_position_and_coverage() {
        let mut center = (0., 0.);
        let mut a = 0.;
        let tap = sample_alpha(0.74, 22);
        blur_samples(4., 22, |x, y| {
            center.0 += x;
            center.1 += y;
            a += (1. - a) * tap;
        });
        assert_eq!(center, (0., 0.));
        assert!((a - 0.74).abs() < 0.0001);
    }

    #[test]
    fn streamed_suffix_has_its_own_clock() {
        let s = "hello 世";
        let old = Row {
            text: s.into(),
            top: 0.,
            height: 19.,
            size: 15.,
            weight: FontWeight::NORMAL,
            left: 0.,
            arrival: 0.,
            ink: ink_times(s, None, 0., 0.),
            bold: vec![],
            bullet: false,
        };
        let next = ink_times("hello 世界! more", Some(&old), 0., 1.);
        assert_eq!(next[1].at, old.ink[1].at);
        assert!(next[2].at >= 1.);
        assert!(next[3].at > next[2].at);
        assert_eq!(next[3].end, "hello 世界! more".len());
    }

    #[test]
    fn bold_markers_become_weight_even_before_they_close() {
        assert_eq!(
            inline_marks("**Calls:** make `FaceTime` **no"),
            ("Calls: make FaceTime no".into(), vec![0..6, 21..23])
        );
        let runs = weights(3, 23, &[0..6, 21..23]);
        assert_eq!(runs, [(3, true), (15, false), (2, true)]);
    }
}
