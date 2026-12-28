//! What is in the Dock, and in which order.
use super::{
    apps::{App, AppKey, Launch, Running, Snapshot, Window},
    view::Key,
};

const FINDER: &str = "microsoft.windows.explorer";

/// One app in the Dock.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub app: App,
    /// It stays when the app is closed.
    pub pinned: bool,
    pub running: Option<Running>,
}

impl Item {
    pub fn key(&self) -> Key {
        Key::App(self.app.key.0.clone())
    }

    /// The Finder is always there, always runs and always comes first.
    pub fn is_finder(&self) -> bool {
        self.app.key.0 == FINDER
    }

    pub fn windows(&self) -> &[Window] {
        self.running.as_ref().map_or(&[], |own| &own.windows)
    }

    pub fn runs(&self) -> bool {
        self.is_finder() || self.running.is_some()
    }
}

fn finder() -> App {
    App {
        key: AppKey(FINDER.into()),
        name: "Finder".into(),
        launch: Launch::Id("Microsoft.Windows.Explorer".into()),
        program: Some(r"C:\Windows\explorer.exe".into()),
    }
}

/// The apps from left to right: the Finder, those the user keeps, and what else runs. `starts` are
/// those that were asked to and have no window yet.
pub fn items(pins: &[App], now: &Snapshot, starts: &[App]) -> Vec<Item> {
    let mut all: Vec<Item> = Vec::new();
    let runs = |key: &AppKey| now.running.iter().find(|own| own.app.key == *key).cloned();
    let known = std::iter::once((finder(), true))
        .chain(pins.iter().map(|own| (own.clone(), true)))
        .chain(now.running.iter().map(|own| (own.app.clone(), false)))
        .chain(starts.iter().map(|own| (own.clone(), false)));
    for (app, pinned) in known {
        if all.iter().all(|own| own.app.key != app.key) {
            let running = runs(&app.key);
            all.push(Item {
                app,
                pinned,
                running,
            });
        }
    }
    all
}

/// Windows that are minimised, in the order in which that happened.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shelf(pub Vec<isize>);

impl Shelf {
    /// Returns whether something has changed.
    pub fn follow(&mut self, now: &Snapshot) -> bool {
        let before = self.0.clone();
        let down = || {
            let all = now.running.iter().flat_map(|own| &own.windows);
            all.filter(|own| own.minimised).map(|own| own.hwnd)
        };
        self.0.retain(|own| down().any(|hwnd| hwnd == *own));
        for hwnd in down() {
            self.add(hwnd);
        }
        self.0 != before
    }

    pub fn add(&mut self, hwnd: isize) {
        if !self.0.contains(&hwnd) {
            self.0.push(hwnd);
        }
    }

    pub fn remove(&mut self, hwnd: isize) {
        self.0.retain(|own| *own != hwnd);
    }
}

/// Puts a pin somewhere else, or adds it. `before` is the app that comes after it.
pub fn pin(pins: &mut Vec<App>, app: &App, before: Option<&AppKey>) {
    if app.key.0 == FINDER {
        return;
    }
    let own = match pins.iter().position(|own| own.key == app.key) {
        Some(at) => pins.remove(at),
        None => app.clone(),
    };
    let at = before.and_then(|before| pins.iter().position(|own| own.key == *before));
    pins.insert(at.unwrap_or(pins.len()), own);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(key: &str) -> App {
        App {
            key: AppKey(key.into()),
            name: key.to_uppercase(),
            launch: Launch::Id(key.into()),
            program: None,
        }
    }

    fn runs(key: &str, windows: &[(isize, bool)]) -> Running {
        let window = |&(hwnd, minimised): &(isize, bool)| Window {
            hwnd,
            title: String::new(),
            minimised,
            known: true,
        };
        Running {
            app: app(key),
            windows: windows.iter().map(window).collect(),
        }
    }

    fn keys(all: &[Item]) -> Vec<&str> {
        all.iter().map(|own| own.app.key.0.as_str()).collect()
    }

    #[test]
    fn pins_come_before_what_else_runs() {
        let now = Snapshot {
            running: vec![runs("b", &[(1, false)]), runs("x", &[(2, false)])],
            ..Default::default()
        };
        let all = items(&[app("a"), app("b")], &now, &[app("a"), app("n")]);
        assert_eq!(keys(&all), [FINDER, "a", "b", "x", "n"]);
        let runs: Vec<_> = all.iter().map(Item::runs).collect();
        assert_eq!(runs, [true, false, true, true, false]);
        assert_eq!(all[2].windows().len(), 1);
    }

    #[test]
    fn explorer_is_the_finder() {
        let now = Snapshot {
            running: vec![runs(FINDER, &[(1, false)])],
            ..Default::default()
        };
        let all = items(&[app(FINDER)], &now, &[]);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].app.name, "Finder");
        assert_eq!(all[0].windows().len(), 1);
    }

    #[test]
    fn windows_line_up_as_they_are_minimised() {
        let mut shelf = Shelf::default();
        let now = |down: &[(isize, bool)]| Snapshot {
            running: vec![runs("a", down)],
            ..Default::default()
        };
        assert!(shelf.follow(&now(&[(1, false), (2, true)])));
        assert!(shelf.follow(&now(&[(1, true), (2, true)])));
        assert_eq!(shelf.0, [2, 1]);
        assert!(!shelf.follow(&now(&[(2, true), (1, true)])));
        assert!(shelf.follow(&now(&[(2, false), (1, true)])));
        assert_eq!(shelf.0, [1]);
    }

    #[test]
    fn a_pin_goes_where_it_is_dropped() {
        let mut pins = vec![app("a"), app("b"), app("c")];
        let keys = |pins: &[App]| pins.iter().map(|own| own.key.0.clone()).collect::<Vec<_>>();
        pin(&mut pins, &app("c"), Some(&app("a").key));
        assert_eq!(keys(&pins), ["c", "a", "b"]);
        pin(&mut pins, &app("c"), None);
        assert_eq!(keys(&pins), ["a", "b", "c"]);
        pin(&mut pins, &app("new"), Some(&app("b").key));
        assert_eq!(keys(&pins), ["a", "new", "b", "c"]);
        pin(&mut pins, &app(FINDER), None);
        assert_eq!(pins.len(), 4);
    }
}
