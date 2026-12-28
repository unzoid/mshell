//! What the Dock knows of apps: which ones run, their windows, those the user keeps, and the bin.
//! Everything that asks Windows or the disk happens on a thread of its own.
//!
//! The UI holds a [`Watcher`] made with its window and a message of its choice, and calls
//! [`Watcher::take`] when that message arrives. [`pinned`] lists the taskbar pins. The free
//! functions act on apps, windows and the bin: each returns at once and works on a thread.
use std::path::PathBuf;

mod actions;
mod favorites;
mod identity;
mod pinned;
mod shortcut;
mod watcher;
mod win;

#[cfg(test)]
mod tests;

pub use actions::{
    bin_files, bring_forward, empty_bin, force_quit, hide, open, open_bin, open_new_window,
    open_with, quit, reveal, show, show_all,
};
pub use pinned::{opens_at_login, pinned, set_opens_at_login};
pub use watcher::Watcher;
#[cfg(test)]
pub(crate) use win::PKEY_APP_USER_MODEL_ID;
pub use win::process_exe;

/// The same app always has the same key: its app user model id, or else the path of its program,
/// in lower case.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AppKey(pub String);

/// How an app is started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Launch {
    /// One from `shell:AppsFolder`.
    Id(String),
    /// A program or a shortcut to it.
    Path(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub key: AppKey,
    /// As the Start menu calls it.
    pub name: String,
    pub launch: Launch,
    /// Where its program is, to show it in Explorer and to read its icon.
    pub program: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    pub hwnd: isize,
    pub title: String,
    pub minimised: bool,
    /// The window itself was asked for its app. One that hangs can't be, and then its process says
    /// it, which can have windows of several apps.
    pub known: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    pub app: App,
    /// The one used last comes first.
    pub windows: Vec<Window>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bin {
    pub items: u64,
    pub bytes: u64,
}

/// How things are right now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// In the order in which they were started.
    pub running: Vec<Running>,
    /// The one in front.
    pub active: Option<AppKey>,
    pub bin: Bin,
}
