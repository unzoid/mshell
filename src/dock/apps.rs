//! What the Dock knows of apps: which ones run, their windows, those the user keeps, and the bin.
//! Everything that asks Windows or the disk happens on a thread of its own.
use std::path::PathBuf;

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
