//! What the menus of the Dock say, and what each row of them does.
use super::menu::SLIDER;
use super::{
    model::Item,
    settings::{Icons, Settings, TINTS},
};
use uiui::{Menu, MenuItem, MenuSection};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Open,
    NewWindow,
    Show(isize),
    Close,
    Hide,
    Quit,
    ForceQuit,
    Pin,
    Login,
    Reveal,
    Empty,
    Hiding,
    Magnification(bool),
    Genie(bool),
    Look(usize),
    Tint(usize),
    Taskbar,
    Appearance,
}

/// Rows only carry text, so an act goes through it and back.
impl Act {
    fn id(self) -> String {
        match self {
            Self::Open => "open".into(),
            Self::NewWindow => "new".into(),
            Self::Show(hwnd) => format!("show:{hwnd}"),
            Self::Close => "close".into(),
            Self::Hide => "hide".into(),
            Self::Quit => "quit".into(),
            Self::ForceQuit => "force".into(),
            Self::Pin => "pin".into(),
            Self::Login => "login".into(),
            Self::Reveal => "reveal".into(),
            Self::Empty => "empty".into(),
            Self::Hiding => "hiding".into(),
            Self::Magnification(on) => format!("magnification:{}", u8::from(on)),
            Self::Genie(on) => format!("genie:{}", u8::from(on)),
            Self::Look(at) => format!("look:{at}"),
            Self::Tint(at) => format!("tint:{at}"),
            Self::Taskbar => "taskbar".into(),
            Self::Appearance => "appearance".into(),
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        let (name, value) = id.split_once(':').unwrap_or((id, "0"));
        let value: isize = value.parse().ok()?;
        Some(match name {
            "open" => Self::Open,
            "new" => Self::NewWindow,
            "show" => Self::Show(value),
            "close" => Self::Close,
            "hide" => Self::Hide,
            "quit" => Self::Quit,
            "force" => Self::ForceQuit,
            "pin" => Self::Pin,
            "login" => Self::Login,
            "reveal" => Self::Reveal,
            "empty" => Self::Empty,
            "hiding" => Self::Hiding,
            "magnification" => Self::Magnification(value == 1),
            "genie" => Self::Genie(value == 1),
            "look" => Self::Look(value as usize),
            "tint" => Self::Tint(value as usize),
            "taskbar" => Self::Taskbar,
            "appearance" => Self::Appearance,
            _ => return None,
        })
    }
}

fn row(act: Act, title: impl Into<String>) -> MenuItem {
    MenuItem::new(act.id(), title.into())
}

fn below(title: &'static str, rows: impl IntoIterator<Item = MenuItem>) -> MenuItem {
    MenuItem::new(title, title).submenu(Menu::new().section(MenuSection::new(rows)))
}

/// `force` is while the Alt key is down.
pub fn of_app(item: &Item, login: bool, force: bool) -> Menu {
    let windows = item.windows().iter().map(|own| {
        let title = if own.title.is_empty() {
            &item.app.name
        } else {
            &own.title
        };
        row(Act::Show(own.hwnd), title)
    });
    let menu = Menu::new().section(MenuSection::new(windows));
    if item.is_finder() {
        let new = row(Act::NewWindow, "New Finder Window");
        let hide = row(Act::Hide, "Hide");
        let last = (!item.windows().is_empty()).then_some(hide);
        return menu
            .section(MenuSection::new([new]))
            .section(MenuSection::new(last));
    }
    let options = below(
        "Options",
        [
            row(Act::Pin, "Keep in Dock").checked(item.pinned),
            row(Act::Login, "Open at Login").checked(login),
            row(Act::Reveal, "Show in Finder"),
        ],
    );
    if item.running.is_none() {
        return menu
            .section(MenuSection::new([options]))
            .section(MenuSection::new([row(Act::Open, "Open")]));
    }
    let end = if force {
        row(Act::ForceQuit, "Force Quit")
    } else {
        row(Act::Quit, "Quit")
    };
    menu.section(MenuSection::new([row(Act::NewWindow, "New Window")]))
        .section(MenuSection::new([options]))
        .section(MenuSection::new([row(Act::Hide, "Hide"), end]))
}

pub fn of_window() -> Menu {
    Menu::new().section(MenuSection::new([
        row(Act::Open, "Open"),
        row(Act::Close, "Close"),
    ]))
}

pub fn of_trash(full: bool) -> Menu {
    let empty = row(Act::Empty, "Empty Trash");
    Menu::new()
        .section(MenuSection::new([row(Act::Open, "Open")]))
        .section(MenuSection::new([if full {
            empty
        } else {
            empty.disabled()
        }]))
}

/// That of the line, which is about the Dock itself.
pub fn of_dock(own: &Settings) -> Menu {
    let turn = |on: bool, what: &str| format!("Turn {what} {}", if on { "Off" } else { "On" });
    let looks = Icons::ALL
        .iter()
        .enumerate()
        .map(|(at, (icons, name))| row(Act::Look(at), *name).checked(own.icons == *icons));
    let tints = TINTS
        .iter()
        .enumerate()
        .map(|(at, (name, tint))| row(Act::Tint(at), *name).checked(own.tint == *tint));
    let effects = [
        row(Act::Genie(true), "Genie Effect").checked(own.genie),
        row(Act::Genie(false), "Scale Effect").checked(!own.genie),
    ];
    let size = MenuItem::new(format!("{SLIDER}{}", own.magnified()), "Size");
    let mut icons = vec![below("Icon Style", looks)];
    if own.icons == Icons::Tinted {
        icons.push(below("Tint Color", tints));
    }
    Menu::new()
        .section(MenuSection::new([
            row(Act::Hiding, turn(own.hides, "Hiding")),
            row(
                Act::Magnification(!own.magnifies),
                turn(own.magnifies, "Magnification"),
            ),
            below("Magnification Size", [size]),
            below("Minimize Using", effects),
        ]))
        .section(MenuSection::new(icons))
        .section(MenuSection::new([
            row(
                Act::Taskbar,
                if own.replaces {
                    "Show Windows Taskbar"
                } else {
                    "Hide Windows Taskbar"
                },
            ),
            row(Act::Appearance, "Appearance…"),
        ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_does_something() {
        let settings = Settings {
            icons: Icons::Tinted,
            ..Settings::default()
        };
        let mut seen = 0;
        for menu in [of_dock(&settings), of_window(), of_trash(true)] {
            for item in menu.sections.iter().flat_map(|own| &own.items) {
                let inner = item.submenu.iter().flat_map(|own| &own.sections);
                let inner: Vec<_> = inner.flat_map(|own| &own.items).collect();
                for item in if inner.iter().any(|own| own.id.starts_with(SLIDER)) {
                    continue;
                } else if inner.is_empty() {
                    vec![item]
                } else {
                    inner
                } {
                    let act = Act::from_id(&item.id).unwrap_or_else(|| panic!("{}", item.id));
                    assert_eq!(act.id(), item.id.as_ref());
                    seen += 1;
                }
            }
        }
        assert_eq!(seen, 6 + 4 + 8 + 4);
        assert_eq!(Act::from_id("show:-12"), Some(Act::Show(-12)));
        assert_eq!(Act::from_id("Options"), None);
    }
}
