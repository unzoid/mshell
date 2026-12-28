//! Reads the icons of apps and draws them in the look that was chosen, on a thread of its own.
use super::apps::{App, Launch};
use crate::spotlight::icons::extract_app_icon;
use icon_looks::{Icon, Look};
use resvg::{tiny_skia::Transform, usvg};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc::{Sender, channel},
};
use tiny_skia::{Pixmap, PremultipliedColorU8};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

/// Icons are read this large, which is enough for the largest tile.
const SOURCE: u32 = 256;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Subject {
    Finder,
    Trash { full: bool },
    App { key: String, targets: Vec<String> },
}

impl Subject {
    pub fn app(app: &App) -> Self {
        let first = match &app.launch {
            Launch::Id(id) => format!("shell:AppsFolder\\{id}"),
            Launch::Path(path) => path.to_string_lossy().into_owned(),
        };
        let program = app.program.as_ref();
        let program = program.map(|own| own.to_string_lossy().into_owned());
        Self::App {
            key: app.key.0.clone(),
            targets: std::iter::once(first).chain(program).collect(),
        }
    }
}

/// How icons are drawn: their look, and their side at rest and when they are magnified, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Style {
    pub look: Look,
    pub small: u32,
    pub large: Option<u32>,
}

pub struct Drawn {
    pub subject: Subject,
    pub style: Style,
    pub small: Pixmap,
    pub large: Option<Pixmap>,
}

pub struct Loader {
    asks: Sender<(Subject, Style)>,
    done: Arc<Mutex<Vec<Drawn>>>,
    /// Nobody waits for icons any more.
    ends: Arc<AtomicBool>,
}

impl Drop for Loader {
    fn drop(&mut self) {
        self.ends.store(true, Ordering::Release);
    }
}

impl Loader {
    /// `tell` is called from the thread when there is something to [`Loader::take`].
    pub fn new(tell: impl Fn() + Send + 'static) -> Self {
        let (asks, asked) = channel::<(Subject, Style)>();
        let done = Arc::new(Mutex::new(Vec::new()));
        let results = done.clone();
        let ends = Arc::new(AtomicBool::new(false));
        let ended = ends.clone();
        std::thread::spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            let mut waits: Vec<(Subject, Style)> = Vec::new();
            loop {
                if waits.is_empty() {
                    let Ok(first) = asked.recv() else { return };
                    waits.push(first);
                }
                // Only the last look that was asked for counts.
                for next in asked.try_iter() {
                    waits.retain(|own| own.0 != next.0);
                    waits.push(next);
                }
                let (subject, style) = waits.remove(0);
                let (small, large) = draw(&subject, style);
                if ended.load(Ordering::Acquire) {
                    return;
                }
                results.lock().unwrap().push(Drawn {
                    subject,
                    style,
                    small,
                    large,
                });
                tell();
            }
        });
        Self { asks, done, ends }
    }

    pub fn ask(&self, subject: Subject, style: Style) {
        let _ = self.asks.send((subject, style));
    }

    pub fn take(&self) -> Vec<Drawn> {
        std::mem::take(&mut self.done.lock().unwrap())
    }
}

/// An app that has no icon at all gets an empty picture.
pub fn draw(subject: &Subject, style: Style) -> (Pixmap, Option<Pixmap>) {
    let sides = |each: &dyn Fn(u32) -> Pixmap| (each(style.small), style.large.map(each));
    let icon = |source: Option<Pixmap>| {
        let source = source.unwrap_or_else(|| Pixmap::new(1, 1).unwrap());
        let icon = Icon::new(&source);
        sides(&|side| icon.draw(style.look, side).art)
    };
    match subject {
        Subject::Finder => {
            let mut own = Pixmap::new(SOURCE, SOURCE).unwrap();
            vector(include_str!("../../assets/dock/finder-plate.svg"), &mut own);
            let sign = match style.look {
                Look::Default => include_str!("../../assets/dock/finder-sign.svg"),
                _ => include_str!("../../assets/dock/finder-sign-mono.svg"),
            };
            vector(sign, &mut own);
            icon(Some(own))
        }
        Subject::Trash { full } => sides(&|side| trash(*full, style.look, side)),
        Subject::App { targets, .. } => {
            let read = |own: &String| extract_app_icon(own, SOURCE);
            icon(targets.iter().find_map(read))
        }
    }
}

fn vector(source: &str, onto: &mut Pixmap) {
    let tree = usvg::Tree::from_str(source, &Default::default(), &Default::default());
    let tree = tree.expect("a bundled picture");
    let scale = onto.width() as f32 / tree.size().width();
    resvg::render(
        &tree,
        Transform::from_scale(scale, scale),
        &mut onto.as_mut(),
    );
}

fn trash(full: bool, look: Look, side: u32) -> Pixmap {
    let gray = matches!(look, Look::Clear(_) | Look::Tinted(..));
    let mut own = Pixmap::new(side, side).unwrap();
    vector(
        match (full, gray) {
            (false, false) => include_str!("../../assets/dock/trash-empty.svg"),
            (true, false) => include_str!("../../assets/dock/trash-full.svg"),
            (false, true) => include_str!("../../assets/dock/trash-empty-mono.svg"),
            (true, true) => include_str!("../../assets/dock/trash-full-mono.svg"),
        },
        &mut own,
    );
    for (at, pixel) in own.pixels_mut().iter_mut().enumerate() {
        let down = (at as u32 / side) as f32 / side as f32;
        *pixel = lit(*pixel, light(down, gray));
        if let Look::Tinted(_, tint) = look {
            // The can is gray at its bottom, and only what is in it is tinted.
            let much = if down < 0.17 {
                0.5
            } else {
                0.62 - 0.52 * ((down - 0.25) / 0.5).clamp(0., 1.)
            };
            *pixel = tinted(*pixel, tint, much);
        }
    }
    own
}

/// How light the Trash is at each height, as read from screenshots: gray paper is no pure white, and
/// the can lets more or less light through than it was drawn with.
fn light(down: f32, gray: bool) -> f32 {
    let all = if gray {
        [
            (0., 0.88),
            (0.3, 0.9),
            (0.5, 1.14),
            (0.72, 1.14),
            (1., 0.85),
        ]
    } else {
        [(0., 1.), (0.18, 1.), (0.26, 0.89), (0.55, 0.94), (1., 1.)]
    };
    let after = all.iter().position(|own| own.0 >= down).unwrap_or(4).max(1);
    let ((from, a), (to, b)) = (all[after - 1], all[after]);
    a + (b - a) * (down - from) / (to - from)
}

fn lit(own: PremultipliedColorU8, much: f32) -> PremultipliedColorU8 {
    let [r, g, b] = [own.red(), own.green(), own.blue()]
        .map(|part| ((f32::from(part) * much).round() as u8).min(own.alpha()));
    PremultipliedColorU8::from_rgba(r, g, b, own.alpha()).unwrap_or(own)
}

/// Gives a gray `much` of a tint that is as bright. White stays white.
fn tinted(own: PremultipliedColorU8, tint: [u8; 3], much: f32) -> PremultipliedColorU8 {
    let alpha = f32::from(own.alpha());
    let gray = f32::from(own.green());
    let much = much * ((alpha - gray) / alpha.max(1.) / 0.3).clamp(0., 1.);
    let [r, g, b] = tint.map(f32::from);
    let bright = (0.2126 * r + 0.7152 * g + 0.0722 * b).max(1.);
    let [r, g, b] = [r, g, b].map(|tint| {
        let own = gray * (1. + (tint / bright - 1.) * much);
        own.round().clamp(0., alpha) as u8
    });
    PremultipliedColorU8::from_rgba(r, g, b, own.alpha()).unwrap_or(own)
}

#[cfg(test)]
mod tests {
    use super::*;
    use icon_looks::Shade;

    #[test]
    fn the_trash_takes_the_tint() {
        let style = |look| Style {
            look,
            small: 52,
            large: Some(104),
        };
        let sum = |own: &Pixmap| {
            own.pixels().iter().fold([0_u64; 3], |all, own| {
                let own = [own.red(), own.green(), own.blue()].map(u64::from);
                [0, 1, 2].map(|i| all[i] + own[i])
            })
        };
        let subject = Subject::Trash { full: true };
        let (clear, _) = draw(&subject, style(Look::Clear(Shade::Dark)));
        let [r, _, b] = sum(&clear);
        assert!(r.abs_diff(b) < r / 50, "gray: {r} {b}");
        let (blue, large) = draw(&subject, style(Look::Tinted(Shade::Dark, [74, 147, 245])));
        let [r, g, b] = sum(&blue);
        assert!(r < g && g < b, "blue: {r} {g} {b}");
        assert_eq!(large.unwrap().width(), 104);
    }
}
