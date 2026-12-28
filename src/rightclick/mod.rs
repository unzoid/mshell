//! Explorer's classic menus. Only the helper loads shell extensions.
mod broker;
mod context;
mod hook;
mod host;
#[cfg(test)]
mod live;
mod policy;
mod shell;
mod view;
use broker::{Event, Session};
pub(crate) use broker::{helper, probe};
use hook::Listener;
pub use host::{ASKED, Clicks};
use serde::{Deserialize, Serialize};

fn testing() -> bool {
    cfg!(test) || std::env::var_os("GLASS_TEST").is_some()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Menu {
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Item {
    Line,
    Row {
        id: u32,
        label: String,
        verb: String,
        shortcut: Option<String>,
        enabled: bool,
        checked: bool,
        submenu: Option<Submenu>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Submenu {
    Lazy(u32),
    Now(Menu),
}

#[derive(Debug, Copy, Clone, PartialEq, Serialize, Deserialize)]
struct Click {
    /// The window that was in front.
    front: isize,
    root: isize,
    view: isize,
    target: isize,
    pid: u32,
    desktop: bool,
    x: i32,
    y: i32,
}

impl Click {
    fn point(self) -> windows::Win32::Foundation::POINT {
        windows::Win32::Foundation::POINT {
            x: self.x,
            y: self.y,
        }
    }
}
