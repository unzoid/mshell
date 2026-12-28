//! Spotlight Core Data, Search, Action Panel, Preview Inspector, Persistence,
//! Live Path Navigation, and Raycast-class Command Engine.

use super::{
    SpotlightShellAction,
    calculator::{self, CalcKind, CalcResult},
    emoji::{self, EmojiEntry},
    icons::{IconKey, SystemGlyph},
    persistence::{MAX_PERSISTED_CLIPBOARD, PersistedClipboardItem, PersistedState},
    previous_foreground_hwnd,
    quicklinks::{self, Quicklink},
    snippets::{self, Snippet},
    win_ops::{self, DiscoveredApp, MediaKey, OpenWindow, PowerAction, RunningProcess},
    window_mgmt::{self, WindowLayout},
};
use std::{
    collections::{HashSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    time::{SystemTime, UNIX_EPOCH},
};
use windows::Win32::{
    Foundation::HGLOBAL,
    Graphics::Gdi::BITMAPINFOHEADER,
    System::{
        DataExchange::{
            GetClipboardData, GetClipboardSequenceNumber, IsClipboardFormatAvailable,
            RegisterClipboardFormatW,
        },
        Memory::{GlobalLock, GlobalSize, GlobalUnlock},
        Ole::{CF_DIB, CF_UNICODETEXT},
        SystemInformation::GetLocalTime,
    },
    UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW},
};

const MAX_APPS: usize = 320;
const MAX_FILES: usize = 160;
const MAX_CLIPBOARD: usize = MAX_PERSISTED_CLIPBOARD;
const MAX_CLIPBOARD_TEXT_BYTES: usize = 16_384;
const MAX_CLIPBOARD_IMAGES: usize = 6;
const MAX_THUMB_W: u32 = 240;
const MAX_THUMB_H: u32 = 180;
const MAX_PATH_ENTRIES: usize = 64;

// ---------------------------------------------------------------------------
// Modes, Subviews & Filters
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SpotlightMode {
    Default,
    Applications,
    Files,
    Actions,
    Clipboard,
}

impl SpotlightMode {
    pub const ALL_CATEGORIES: [Self; 4] = [
        Self::Applications,
        Self::Files,
        Self::Actions,
        Self::Clipboard,
    ];

    pub fn placeholder(self) -> &'static str {
        match self {
            Self::Default => "Search or Ask",
            Self::Applications => "Applications",
            Self::Files => "Files",
            Self::Actions => "Actions",
            Self::Clipboard => "Clipboard",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Search",
            Self::Applications => "Applications",
            Self::Files => "Files",
            Self::Actions => "Actions",
            Self::Clipboard => "Clipboard",
        }
    }

    pub fn shortcut_label(self, demo: bool) -> &'static str {
        if demo {
            return match self {
                Self::Default => "",
                Self::Applications => "⌘ 1",
                Self::Files => "⌘ 2",
                Self::Actions => "⌘ 3",
                Self::Clipboard => "⌘ 4",
            };
        }
        match self {
            Self::Default => "",
            Self::Applications => "Ctrl+1",
            Self::Files => "Ctrl+2",
            Self::Actions => "Ctrl+3",
            Self::Clipboard => "Ctrl+4",
        }
    }

    pub fn has_left_icon(self) -> bool {
        !matches!(self, Self::Default)
    }

    pub fn has_ellipsis(self) -> bool {
        matches!(self, Self::Files | Self::Clipboard)
    }

    pub fn glyph(self) -> SystemGlyph {
        match self {
            Self::Default => SystemGlyph::Search,
            Self::Applications => SystemGlyph::Apps,
            Self::Files => SystemGlyph::Files,
            Self::Actions => SystemGlyph::Actions,
            Self::Clipboard => SystemGlyph::Clipboard,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SpotlightSubview {
    EmojiPicker,
    OpenWindows,
    RunningProcesses,
    Snippets,
    Quicklinks,
}

impl SpotlightSubview {
    pub fn title(self) -> &'static str {
        match self {
            Self::EmojiPicker => "Emoji & Symbols",
            Self::OpenWindows => "Open Windows",
            Self::RunningProcesses => "Running Processes",
            Self::Snippets => "Snippets",
            Self::Quicklinks => "Quicklinks",
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            Self::EmojiPicker => "Search emojis & symbols…",
            Self::OpenWindows => "Switch to window…",
            Self::RunningProcesses => "Filter running processes…",
            Self::Snippets => "Search snippets…",
            Self::Quicklinks => "Search quicklinks…",
        }
    }

    pub fn icon(self) -> IconKey {
        IconKey::Glyph(match self {
            Self::EmojiPicker => SystemGlyph::Emoji,
            Self::OpenWindows => SystemGlyph::OpenWindows,
            Self::RunningProcesses => SystemGlyph::Processes,
            Self::Snippets => SystemGlyph::Snippet,
            Self::Quicklinks => SystemGlyph::Quicklink,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AppIcon {
    Messages,
    Clock,
    Notes,
    Mail,
    Calendar,
    Display,
    Terminal,
    Settings,
    Finder,
    Calculator,
    DarkMode,
    Screenshot,
    Browser,
    Code,
    Music,
    Photos,
    Store,
    Lock,
    TaskManager,
    Taskbar,
    Focus,
    NightLight,
    Wifi,
    Bluetooth,
    Audio,
    Archive,
    Preview,
    QuickTime,
    Pages,
    Generic,
}

impl AppIcon {
    pub fn to_system_glyph(self) -> SystemGlyph {
        match self {
            Self::Messages => SystemGlyph::Messages,
            Self::Clock => SystemGlyph::Clock,
            Self::Notes => SystemGlyph::Notes,
            Self::Mail => SystemGlyph::Mail,
            Self::Calendar => SystemGlyph::Calendar,
            Self::Display => SystemGlyph::Display,
            Self::Terminal => SystemGlyph::Terminal,
            Self::Settings => SystemGlyph::Settings,
            Self::Finder => SystemGlyph::Folder,
            Self::Calculator => SystemGlyph::Calculator,
            Self::DarkMode => SystemGlyph::DarkMode,
            Self::Screenshot => SystemGlyph::Screenshot,
            Self::Browser => SystemGlyph::Browser,
            Self::Code => SystemGlyph::Code,
            Self::Music => SystemGlyph::Music,
            Self::Photos => SystemGlyph::Photos,
            Self::Store => SystemGlyph::Store,
            Self::Lock => SystemGlyph::Lock,
            Self::TaskManager => SystemGlyph::TaskManager,
            Self::Taskbar => SystemGlyph::Taskbar,
            Self::Focus => SystemGlyph::Focus,
            Self::NightLight => SystemGlyph::NightLight,
            Self::Wifi => SystemGlyph::Wifi,
            Self::Bluetooth => SystemGlyph::Bluetooth,
            Self::Audio => SystemGlyph::Audio,
            Self::Archive => SystemGlyph::Archive,
            Self::Preview => SystemGlyph::Pdf,
            Self::QuickTime => SystemGlyph::Video,
            Self::Pages => SystemGlyph::Document,
            Self::Generic => SystemGlyph::Generic,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileFilter {
    All,
    Documents,
    Pdf,
    Images,
    Videos,
}

impl FileFilter {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Documents,
        Self::Pdf,
        Self::Images,
        Self::Videos,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All Files",
            Self::Documents => "Documents",
            Self::Pdf => "PDF",
            Self::Images => "Images",
            Self::Videos => "Videos",
        }
    }

    pub fn matches(self, kind: FileKind) -> bool {
        match self {
            Self::All => true,
            Self::Documents => matches!(kind, FileKind::Document | FileKind::Code),
            Self::Pdf => kind == FileKind::Pdf,
            Self::Images => kind == FileKind::Image,
            Self::Videos => kind == FileKind::Video,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileKind {
    Document,
    Pdf,
    Image,
    Video,
    Code,
    Archive,
    Folder,
    Other,
}

impl FileKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Document => "Document",
            Self::Pdf => "PDF Document",
            Self::Image => "Image",
            Self::Video => "Video",
            Self::Code => "Source Code",
            Self::Archive => "Archive",
            Self::Folder => "Folder",
            Self::Other => "File",
        }
    }

    pub fn is_text_like(self, ext: &str) -> bool {
        matches!(self, Self::Code)
            || matches!(
                ext.to_ascii_lowercase().as_str(),
                "txt"
                    | "md"
                    | "log"
                    | "json"
                    | "toml"
                    | "yaml"
                    | "yml"
                    | "xml"
                    | "csv"
                    | "ini"
                    | "cfg"
                    | "env"
                    | "sh"
                    | "ps1"
                    | "bat"
                    | "cmd"
                    | "sql"
                    | "c"
                    | "h"
                    | "cpp"
                    | "hpp"
                    | "go"
                    | "java"
                    | "kt"
                    | "swift"
                    | "rb"
                    | "php"
            )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SearchFilter {
    All,
    Apps,
    Files,
    Actions,
    Clipboard,
}

impl SearchFilter {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Apps,
        Self::Files,
        Self::Actions,
        Self::Clipboard,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Apps => "Apps",
            Self::Files => "Files",
            Self::Actions => "Actions",
            Self::Clipboard => "Clipboard",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClipboardFilter {
    All,
    Text,
    Links,
    Images,
    Colors,
    Pinned,
}

impl ClipboardFilter {
    pub const ALL: [Self; 6] = [
        Self::All,
        Self::Text,
        Self::Links,
        Self::Images,
        Self::Colors,
        Self::Pinned,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Text => "Text",
            Self::Links => "Links",
            Self::Images => "Images",
            Self::Colors => "Colors",
            Self::Pinned => "Pinned",
        }
    }

    pub fn matches(self, item: &ClipboardItem) -> bool {
        match self {
            Self::All => true,
            Self::Text => matches!(item.kind, ClipboardKind::Text),
            Self::Links => matches!(item.kind, ClipboardKind::Url),
            Self::Images => matches!(item.kind, ClipboardKind::Image { .. }),
            Self::Colors => matches!(item.kind, ClipboardKind::Color(_)),
            Self::Pinned => item.pinned,
        }
    }
}

// ---------------------------------------------------------------------------
// Core Item Entries
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    pub subtitle: String,
    pub category: String,
    pub path: Option<PathBuf>,
    pub launch_target: String,
    pub aumid: Option<String>,
    pub icon: AppIcon,
    pub icon_key: IconKey,
    pub search_hint: Option<String>,
    pub quick_key: Option<String>,
}

/// Legacy compatibility enum (unused; never loads macOS PNGs).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[allow(dead_code)]
pub enum SamplePreview {
    Recording,
    Movie,
    Document,
    Mobile,
    Phone,
    Clip,
    Page,
    Log,
    Chart,
    Report,
}

#[derive(Clone, Debug)]
pub struct FileEntry {
    pub id: String,
    pub name: String,
    pub ext: String,
    pub parent_label: String,
    pub modified_label: String,
    pub path: Option<PathBuf>,
    pub kind: FileKind,
    pub badge: AppIcon,
    pub icon_key: IconKey,
    #[allow(dead_code)]
    pub preview: Option<SamplePreview>,
}

#[derive(Clone, Debug)]
pub struct PathEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    #[allow(dead_code)]
    pub ext: String,
    #[allow(dead_code)]
    pub kind: FileKind,
    pub size_label: String,
    pub icon_key: IconKey,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionTarget {
    Shell(SpotlightShellAction),
    WindowLayout(WindowLayout),
    Media(MediaKey),
    Power(PowerAction),
    Uri(&'static str),
    Command(&'static str, &'static str),
    EmptyRecycleBin,
    RestartExplorer,
    OpenSubview(SpotlightSubview),
    PromptNewSnippet,
    PromptNewQuicklink,
    ClearUnpinnedClipboard,
    RefreshIndexes,
}

#[derive(Clone, Debug)]
pub struct ActionEntry {
    pub id: String,
    pub section: &'static str,
    pub title: String,
    pub subtitle: String,
    pub keywords: String,
    pub icon: AppIcon,
    pub icon_key: IconKey,
    pub quick_key: Option<String>,
    pub target: ActionTarget,
    pub destructive: bool,
    pub needs_confirm: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardKind {
    Text,
    Image { width: u32, height: u32 },
    Color([u8; 3]),
    Url,
}

#[derive(Clone, Debug)]
pub struct ClipboardItem {
    pub id: u64,
    pub item_id: String,
    pub title: String,
    pub subtitle: String,
    pub kind: ClipboardKind,
    pub source_app: String,
    pub source_badge: String,
    pub source_exe: Option<PathBuf>,
    pub timestamp_label: String,
    pub copy_text: String,
    pub preview_rgba: Option<(u32, u32, Vec<u8>)>,
    pub pinned: bool,
}

// ---------------------------------------------------------------------------
// Search Results, Context Action Panel, Inline Prompts & Preview Inspector
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchResultKind {
    Calculator {
        expr: String,
        value: String,
    },
    App(usize),
    File(usize),
    PathEntry(PathBuf),
    Action(usize),
    Clipboard(usize),
    OpenWindow(isize),
    #[allow(dead_code)]
    Process(u32),
    Snippet(String),
    Quicklink {
        id: String,
        url: String,
        custom: bool,
    },
    DirectUrl(String),
    Emoji {
        glyph: String,
        name: String,
    },
    ShellCommand(String),
    FallbackSearch {
        url: String,
    },
    AskSiri(String),
}

#[derive(Clone, Debug)]
pub struct SearchResult {
    pub item_id: String,
    pub kind: SearchResultKind,
    pub title: String,
    pub subtitle: String,
    pub icon: AppIcon,
    pub icon_key: IconKey,
    pub path: Option<PathBuf>,
    pub score: i32,
    pub tab_hint: Option<String>,
    pub quick_key: Option<String>,
    pub is_pinned: bool,
    pub is_fallback: bool,
    pub calc: Option<CalcResult>,
    pub primary_action_label: &'static str,
}

#[derive(Clone, Debug)]
pub struct Autocomplete {
    pub suffix: String,
    pub is_siri: bool,
    pub top_icon: Option<AppIcon>,
    pub top_icon_key: Option<IconKey>,
    pub top_path: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContextTarget {
    SearchResult(SearchResultKind),
    App(String),
    File(PathBuf),
    FileIndex(usize),
    Action(String),
    Clipboard(u64),
    OpenWindow(isize),
    #[allow(dead_code)]
    Process(u32),
    Snippet(String),
    Quicklink {
        id: String,
        url: String,
        custom: bool,
    },
    Emoji {
        glyph: String,
        name: String,
    },
    Calculator(CalcResult),
    ShellCommand(String),
    DirectUrl(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContextActionId {
    TogglePreview,
    Open,
    RunAsAdmin,
    RevealInExplorer,
    OpenWith,
    OpenTerminalHere,
    CopyPath,
    CopyFile,
    CopyFileContents,
    RenameFile,
    MoveToRecycleBin,
    TogglePin,
    SetQuickKey,
    PasteToActiveApp,
    CopyToClipboard,
    PastePlainText,
    OpenUrl,
    CopyColorHex,
    CopyColorRgb,
    CopyColorHsl,
    SaveImageToDesktop,
    DeleteClipboardItem,
    ClearUnpinnedClipboard,
    CopyCalcVariant(usize),
    PasteCalcResult,
    RegenerateCalc,
    SwitchToWindow,
    WindowLayout(WindowLayout),
    CloseWindow,
    FocusProcessWindow,
    EndProcess,
    PasteSnippet,
    CopySnippet,
    NewSnippet,
    EditSnippet,
    DeleteSnippet,
    CopyUrl,
    NewQuicklink,
    DeleteQuicklink,
    PasteEmoji,
    CopyEmoji,
    RunInTerminal,
    RunAndCopyOutput,
    RunAction,
    BrowseFolder,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputFieldSpec {
    pub label: &'static str,
    pub placeholder: &'static str,
    pub initial_value: String,
    pub multiline: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputPrompt {
    pub title: String,
    pub submit_label: &'static str,
    pub action_id: ContextActionId,
    pub target: Option<ContextTarget>,
    pub fields: Vec<InputFieldSpec>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextAction {
    pub id: ContextActionId,
    pub title: String,
    pub shortcut: Option<&'static str>,
    pub icon: IconKey,
    pub destructive: bool,
    pub needs_confirm: bool,
    pub needs_input: Option<InputPrompt>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewKind {
    File,
    Clipboard,
    Snippet,
    App,
    Window,
    Process,
    Quicklink,
    Calculator,
    #[allow(dead_code)]
    Generic,
}

#[derive(Clone, Debug)]
pub struct ItemPreview {
    pub title: String,
    pub subtitle: String,
    pub kind: PreviewKind,
    pub icon_key: IconKey,
    pub metadata: Vec<(&'static str, String)>,
    pub text_body: Option<String>,
    pub is_code: bool,
    pub color_rgb: Option<[u8; 3]>,
    pub color_chips: Vec<(&'static str, String)>,
    pub clip_id: Option<u64>,
    #[allow(dead_code)]
    pub file_path: Option<PathBuf>,
    pub is_pinned: bool,
    pub placeholders: Vec<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecOutcome {
    Launched,
    Shell(SpotlightShellAction),
    Copied(String),
    Pasted(String),
    AskSiri(String),
    Notice(String),
    Refresh(Option<String>),
    #[allow(dead_code)]
    OpenMode(SpotlightMode),
    OpenSubview(SpotlightSubview),
    SetQuery(String),
    PromptInput(InputPrompt),
}

// ---------------------------------------------------------------------------
// Background Scan Snapshots
// ---------------------------------------------------------------------------

struct ScanSnapshot {
    apps: Vec<AppEntry>,
    files: Vec<FileEntry>,
    local_ips: Vec<String>,
    open_windows: Vec<OpenWindow>,
    processes: Vec<RunningProcess>,
}

struct LiveSnapshot {
    open_windows: Vec<OpenWindow>,
    processes: Vec<RunningProcess>,
}

// ---------------------------------------------------------------------------
// SpotlightData Engine
// ---------------------------------------------------------------------------

pub struct SpotlightData {
    demo: bool,
    apps: Vec<AppEntry>,
    files: Vec<FileEntry>,
    actions: Vec<ActionEntry>,
    clipboard: VecDeque<ClipboardItem>,
    open_windows: Vec<OpenWindow>,
    processes: Vec<RunningProcess>,
    snippets: Vec<Snippet>,
    quicklinks: Vec<Quicklink>,
    local_ips: Vec<String>,
    state: PersistedState,
    state_path: Option<PathBuf>,
    session_seed: u64,
    next_clip_id: u64,
    last_clip_seq: u32,
    scan_rx: Option<Receiver<ScanSnapshot>>,
    live_rx: Option<Receiver<LiveSnapshot>>,
}

impl SpotlightData {
    pub fn new(demo: bool) -> Self {
        let state_path = if demo {
            None
        } else {
            PersistedState::default_path()
        };
        let state = if demo {
            PersistedState::default()
        } else {
            PersistedState::load_default()
        };
        Self::with_state(demo, state, state_path)
    }

    #[cfg(test)]
    pub fn new_with_state_path(demo: bool, path: PathBuf) -> Self {
        let state = PersistedState::load_from(&path).unwrap_or_default();
        Self::with_state(demo, state, Some(path))
    }

    fn with_state(demo: bool, mut state: PersistedState, state_path: Option<PathBuf>) -> Self {
        let apps = if demo { sample_apps() } else { Vec::new() };
        let files = if demo { sample_files() } else { Vec::new() };
        let mut actions = default_actions();
        for act in &mut actions {
            if let Some(qk) = state.quick_keys.get(&act.id) {
                act.quick_key = Some(qk.clone());
            }
        }

        let snippets = match &state.snippets {
            Some(saved) => saved.clone(),
            None => snippets::default_snippets(),
        };

        let mut quicklinks = quicklinks::builtin_quicklinks();
        quicklinks.extend(state.custom_quicklinks.iter().cloned());

        let (clipboard, next_clip_id) = if demo {
            (sample_clipboard(), 10)
        } else {
            let mut dq = VecDeque::new();
            let mut max_id = 1u64;
            for saved in &state.clipboard {
                max_id = max_id.max(saved.id.saturating_add(1));
                let kind = match saved.kind_tag.as_str() {
                    "url" => ClipboardKind::Url,
                    "color" => ClipboardKind::Color(saved.color_rgb.unwrap_or([128, 128, 128])),
                    _ => ClipboardKind::Text,
                };
                let kind_label = match kind {
                    ClipboardKind::Url => "Link",
                    ClipboardKind::Color(_) => "Color",
                    _ => "Text",
                };
                dq.push_back(ClipboardItem {
                    id: saved.id,
                    item_id: format!("clip:{}", saved.id),
                    title: saved.title.clone(),
                    subtitle: format!("{kind_label} · {}", saved.timestamp_label),
                    kind,
                    source_app: saved.source_app.clone(),
                    source_badge: saved.source_badge.clone(),
                    source_exe: None,
                    timestamp_label: saved.timestamp_label.clone(),
                    copy_text: saved.copy_text.clone(),
                    preview_rgba: None,
                    pinned: saved.pinned,
                });
            }
            // Ensure pinned items float cleanly if loaded.
            if state.snippets.is_none() {
                state.snippets = Some(snippets.clone());
            }
            // The clipboard lives in `dq`; the saved copy is only rebuilt when writing.
            state.clipboard = Vec::new();
            (dq, max_id)
        };

        let scan_rx = if demo { None } else { Some(spawn_full_scan()) };

        let mut this = Self {
            demo,
            apps,
            files,
            actions,
            clipboard,
            open_windows: Vec::new(),
            processes: Vec::new(),
            snippets,
            quicklinks,
            local_ips: Vec::new(),
            state,
            state_path,
            session_seed: calculator::fresh_entropy_seed(),
            next_clip_id,
            last_clip_seq: 0,
            scan_rx,
            live_rx: None,
        };
        if !demo {
            this.refresh_clipboard();
        }
        this
    }

    /// Called each time Spotlight opens: rotates utility entropy seed and refreshes
    /// clipboard + live open windows / running processes off the UI thread.
    pub fn on_open(&mut self) {
        self.session_seed = calculator::fresh_entropy_seed();
        if !self.demo {
            self.refresh_clipboard();
            self.trigger_live_refresh();
        }
    }

    pub fn trigger_live_refresh(&mut self) {
        if self.demo {
            return;
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let open_windows = win_ops::list_open_windows();
            let processes = win_ops::list_running_processes();
            let _ = tx.send(LiveSnapshot {
                open_windows,
                processes,
            });
        });
        self.live_rx = Some(rx);
    }

    pub fn refresh_open_windows(&mut self) {
        if !self.demo {
            self.open_windows = win_ops::list_open_windows();
        }
    }

    pub fn refresh_processes(&mut self) {
        if !self.demo {
            self.processes = win_ops::list_running_processes();
        }
    }

    pub fn trigger_full_rescan(&mut self) {
        if !self.demo {
            self.scan_rx = Some(spawn_full_scan());
        }
    }

    /// Non-blocking poll for background Windows app/file/window/process scans.
    pub fn poll_background(&mut self) -> bool {
        let mut changed = false;

        if let Some(rx) = &self.scan_rx {
            match rx.try_recv() {
                Ok(mut snap) => {
                    if !snap.apps.is_empty() {
                        for app in &mut snap.apps {
                            if let Some(qk) = self.state.quick_keys.get(&app.id) {
                                app.quick_key = Some(qk.clone());
                            }
                        }
                        self.apps = snap.apps;
                    }
                    if !snap.files.is_empty() {
                        self.files = snap.files;
                    }
                    if !snap.local_ips.is_empty() {
                        self.local_ips = snap.local_ips;
                    }
                    self.open_windows = snap.open_windows;
                    self.processes = snap.processes;
                    self.scan_rx = None;
                    changed = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.scan_rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }

        if let Some(rx) = &self.live_rx {
            match rx.try_recv() {
                Ok(snap) => {
                    self.open_windows = snap.open_windows;
                    self.processes = snap.processes;
                    self.live_rx = None;
                    changed = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.live_rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }

        changed
    }

    fn persist(&mut self) {
        if self.demo {
            return;
        }
        let Some(path) = self.state_path.clone() else {
            return;
        };
        self.sync_clipboard_to_state();
        self.state.snippets = Some(self.snippets.clone());
        self.state.custom_quicklinks = self
            .quicklinks
            .iter()
            .filter(|q| q.custom)
            .cloned()
            .collect();
        let _ = self.state.save_to(&path);
        self.state.clipboard = Vec::new();
    }

    fn sync_clipboard_to_state(&mut self) {
        self.state.clipboard = self
            .clipboard
            .iter()
            .filter(|c| !c.copy_text.is_empty())
            .take(MAX_PERSISTED_CLIPBOARD)
            .map(|c| {
                let (kind_tag, color_rgb) = match c.kind {
                    ClipboardKind::Url => ("url".into(), None),
                    ClipboardKind::Color(rgb) => ("color".into(), Some(rgb)),
                    _ => ("text".into(), None),
                };
                PersistedClipboardItem {
                    id: c.id,
                    title: c.title.clone(),
                    kind_tag,
                    color_rgb,
                    copy_text: c.copy_text.clone(),
                    source_app: c.source_app.clone(),
                    source_badge: c.source_badge.clone(),
                    timestamp_label: c.timestamp_label.clone(),
                    pinned: c.pinned,
                }
            })
            .collect();
    }

    // -----------------------------------------------------------------------
    // Clipboard Management
    // -----------------------------------------------------------------------

    /// Reads the live Windows clipboard if its sequence number changed.
    /// Deduplicates existing text entries and bumps them to the top (preserving pin state).
    pub fn refresh_clipboard(&mut self) -> bool {
        if self.demo {
            return false;
        }
        let seq = unsafe { GetClipboardSequenceNumber() };
        if seq == 0 || seq == self.last_clip_seq {
            return false;
        }
        self.last_clip_seq = seq;

        let Some(mut entry) = capture_from_system_clipboard(self.next_clip_id) else {
            return false;
        };

        // Dedupe & bump existing text/URL/color entry to top while preserving pin flag.
        if !entry.copy_text.is_empty()
            && let Some(pos) = self
                .clipboard
                .iter()
                .position(|c| c.kind == entry.kind && c.copy_text == entry.copy_text)
        {
            if let Some(existing) = self.clipboard.remove(pos) {
                entry.id = existing.id;
                entry.item_id = existing.item_id;
                entry.pinned = existing.pinned;
            }
        } else {
            if let Some(front) = self.clipboard.front()
                && front.kind == entry.kind
                && front.copy_text == entry.copy_text
                && front.title == entry.title
            {
                return false;
            }
            self.next_clip_id += 1;
        }

        self.clipboard.push_front(entry);
        self.trim_clipboard_cap();
        self.trim_clipboard_image_budget();
        self.persist();
        true
    }

    fn trim_clipboard_cap(&mut self) {
        while self.clipboard.len() > MAX_CLIPBOARD {
            // Evict oldest unpinned item first so pinned items are preserved.
            if let Some(pos) = self.clipboard.iter().rposition(|c| !c.pinned) {
                self.clipboard.remove(pos);
            } else {
                self.clipboard.pop_back();
            }
        }
    }

    fn trim_clipboard_image_budget(&mut self) {
        let mut kept = 0usize;
        for item in &mut self.clipboard {
            if item.preview_rgba.is_some() {
                kept += 1;
                if kept > MAX_CLIPBOARD_IMAGES {
                    item.preview_rgba = None;
                }
            }
        }
    }

    pub fn clipboard(&self, query: &str) -> Vec<&ClipboardItem> {
        self.clipboard_filtered(ClipboardFilter::All, query)
    }

    pub fn clipboard_filtered(&self, filter: ClipboardFilter, query: &str) -> Vec<&ClipboardItem> {
        let q = query.trim();
        let filtered = self.clipboard.iter().filter(|item| filter.matches(item));
        if q.is_empty() {
            let mut items: Vec<&ClipboardItem> = filtered.collect();
            // Pinned items float cleanly to the top while preserving recency within groups.
            items.sort_by_key(|c| !c.pinned);
            return items;
        }
        let mut scored: Vec<(i32, &ClipboardItem)> = filtered
            .filter_map(|item| {
                let s = fuzzy_score(q, &item.title)
                    .or_else(|| fuzzy_score(q, &item.copy_text).map(|v| v - 30))
                    .or_else(|| fuzzy_score(q, &item.source_app).map(|v| v - 80))?;
                let pin_bonus = if item.pinned { 120 } else { 0 };
                Some((s + pin_bonus, item))
            })
            .collect();
        scored.sort_by_key(|a| std::cmp::Reverse(a.0));
        scored.into_iter().map(|(_, c)| c).collect()
    }

    pub fn clipboard_by_id(&self, id: u64) -> Option<&ClipboardItem> {
        self.clipboard.iter().find(|c| c.id == id)
    }

    pub fn copy_clipboard_item(&self, id: u64) -> Option<String> {
        let item = self.clipboard.iter().find(|c| c.id == id)?;
        if !self.demo {
            if !item.copy_text.is_empty() {
                let _ = Self::copy_text_to_clipboard(&item.copy_text);
            } else if let Some((w, h, ref rgba)) = item.preview_rgba {
                let _ = win_ops::write_image_to_clipboard(w, h, rgba);
            }
        }
        Some(item.title.clone())
    }

    pub fn toggle_clipboard_pin(&mut self, id: u64) -> Option<bool> {
        let item = self.clipboard.iter_mut().find(|c| c.id == id)?;
        item.pinned = !item.pinned;
        let pinned = item.pinned;
        self.persist();
        Some(pinned)
    }

    pub fn delete_clipboard_item(&mut self, id: u64) -> bool {
        if let Some(pos) = self.clipboard.iter().position(|c| c.id == id) {
            self.clipboard.remove(pos);
            self.persist();
            true
        } else {
            false
        }
    }

    pub fn clear_unpinned_clipboard(&mut self) -> usize {
        let before = self.clipboard.len();
        self.clipboard.retain(|c| c.pinned);
        let removed = before.saturating_sub(self.clipboard.len());
        self.persist();
        removed
    }

    pub fn copy_text_to_clipboard(text: &str) -> bool {
        win_ops::write_text_to_clipboard(text)
    }

    fn latest_clipboard_text(&self) -> Option<&str> {
        self.clipboard
            .iter()
            .find(|c| !c.copy_text.is_empty())
            .map(|c| c.copy_text.as_str())
    }

    // -----------------------------------------------------------------------
    // Pins, Quick Keys, Snippets & Quicklinks CRUD
    // -----------------------------------------------------------------------

    pub fn is_demo(&self) -> bool {
        self.demo
    }

    pub fn is_pinned(&self, item_id: &str) -> bool {
        if let Some(clip_id) = item_id
            .strip_prefix("clip:")
            .and_then(|s| s.parse::<u64>().ok())
        {
            return self.clipboard_by_id(clip_id).is_some_and(|c| c.pinned);
        }
        self.state.is_pinned(item_id)
    }

    pub fn toggle_pin(&mut self, item_id: &str) -> bool {
        if let Some(clip_id) = item_id
            .strip_prefix("clip:")
            .and_then(|s| s.parse::<u64>().ok())
        {
            return self.toggle_clipboard_pin(clip_id).unwrap_or(false);
        }
        let now_pinned = self.state.toggle_pin(item_id);
        self.persist();
        now_pinned
    }

    pub fn set_quick_key(&mut self, item_id: &str, key: String) {
        let trimmed = key.trim().to_string();
        if trimmed.is_empty() {
            self.state.quick_keys.remove(item_id);
        } else {
            self.state
                .quick_keys
                .insert(item_id.to_string(), trimmed.clone());
        }
        if let Some(act) = self.actions.iter_mut().find(|a| a.id == item_id) {
            act.quick_key = (!trimmed.is_empty()).then_some(trimmed.clone());
        }
        if let Some(app) = self.apps.iter_mut().find(|a| a.id == item_id) {
            app.quick_key = (!trimmed.is_empty()).then_some(trimmed);
        }
        self.persist();
    }

    #[allow(dead_code)]
    pub fn quick_key_for(&self, item_id: &str) -> Option<&str> {
        self.state.quick_keys.get(item_id).map(String::as_str)
    }

    pub fn create_snippet(&mut self, title: String, keyword: String, content: String) -> Snippet {
        let id = format!(
            "snip:user:{}",
            calculator::unix_now_secs() ^ calculator::fresh_entropy_seed()
        );
        let snip = Snippet {
            id,
            title: title.trim().to_string(),
            keyword: keyword.trim().to_string(),
            content,
        };
        self.snippets.push(snip.clone());
        self.persist();
        snip
    }

    pub fn update_snippet(
        &mut self,
        id: &str,
        title: String,
        keyword: String,
        content: String,
    ) -> bool {
        let Some(s) = self.snippets.iter_mut().find(|s| s.id == id) else {
            return false;
        };
        s.title = title.trim().to_string();
        s.keyword = keyword.trim().to_string();
        s.content = content;
        self.persist();
        true
    }

    pub fn delete_snippet(&mut self, id: &str) -> bool {
        let before = self.snippets.len();
        self.snippets.retain(|s| s.id != id);
        let removed = self.snippets.len() < before;
        if removed {
            self.state.pinned.retain(|p| p != id);
            self.persist();
        }
        removed
    }

    pub fn create_quicklink(
        &mut self,
        name: String,
        keyword: String,
        url_template: String,
    ) -> Quicklink {
        let mut url = url_template.trim().to_string();
        if !url.contains("://") && !url.is_empty() {
            url = format!("https://{url}");
        }
        let id = format!(
            "ql:user:{}",
            calculator::unix_now_secs() ^ calculator::fresh_entropy_seed()
        );
        let ql = Quicklink {
            id,
            name: name.trim().to_string(),
            keyword: keyword.trim().to_string(),
            url_template: url,
            custom: true,
        };
        self.quicklinks.push(ql.clone());
        self.persist();
        ql
    }

    pub fn delete_quicklink(&mut self, id: &str) -> bool {
        let before = self.quicklinks.len();
        self.quicklinks.retain(|q| !(q.id == id && q.custom));
        let removed = self.quicklinks.len() < before;
        if removed {
            self.state.pinned.retain(|p| p != id);
            self.persist();
        }
        removed
    }

    // -----------------------------------------------------------------------
    // Browsing Lists (Apps, Files, Actions, Windows, Processes, Snippets, etc.)
    // -----------------------------------------------------------------------

    pub fn apps(&self, query: &str) -> Vec<&AppEntry> {
        let q = query.trim();
        let now = calculator::unix_now_secs();
        if q.is_empty() {
            let mut list: Vec<&AppEntry> = self.apps.iter().collect();
            list.sort_by(|a, b| {
                self.is_pinned(&b.id)
                    .cmp(&self.is_pinned(&a.id))
                    .then_with(|| {
                        self.state
                            .frecency_bonus(&b.id, "", now)
                            .cmp(&self.state.frecency_bonus(&a.id, "", now))
                    })
                    .then_with(|| a.name.cmp(&b.name))
            });
            return list;
        }
        let mut scored: Vec<(i32, &AppEntry)> = self
            .apps
            .iter()
            .filter_map(|app| {
                let qk_bonus = app.quick_key.as_deref().and_then(|k| quick_key_score(k, q));
                let s = qk_bonus
                    .or_else(|| fuzzy_score(q, &app.name))
                    .or_else(|| fuzzy_score(q, &app.category).map(|v| v - 80))?;
                let boost = self.state.frecency_bonus(&app.id, q, now)
                    + if self.is_pinned(&app.id) { 90 } else { 0 };
                Some((s + boost, app))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
        scored.into_iter().map(|(_, a)| a).collect()
    }

    #[allow(dead_code)]
    pub fn app(&self, index: usize) -> Option<&AppEntry> {
        self.apps.get(index)
    }

    #[allow(dead_code)]
    pub fn action(&self, index: usize) -> Option<&ActionEntry> {
        self.actions.get(index)
    }

    pub fn result_needs_confirm(&self, res: &SearchResult) -> bool {
        match &res.kind {
            SearchResultKind::Action(i) => self.actions.get(*i).is_some_and(|a| a.needs_confirm),
            _ => false,
        }
    }

    pub fn file(&self, index: usize) -> Option<&FileEntry> {
        self.files.get(index)
    }

    pub fn files(&self, filter: FileFilter, query: &str) -> Vec<&FileEntry> {
        let q = query.trim();
        let now = calculator::unix_now_secs();
        if q.is_empty() {
            return self
                .files
                .iter()
                .filter(|f| filter.matches(f.kind))
                .collect();
        }
        let mut scored: Vec<(i32, &FileEntry)> = self
            .files
            .iter()
            .filter(|f| filter.matches(f.kind))
            .filter_map(|file| {
                let s = fuzzy_score(q, &file.name)
                    .or_else(|| fuzzy_score(q, &file.ext).map(|v| v - 40))
                    .or_else(|| fuzzy_score(q, &file.parent_label).map(|v| v - 90))?;
                let boost = self.state.frecency_bonus(&file.id, q, now)
                    + if self.is_pinned(&file.id) { 90 } else { 0 };
                Some((s + boost, file))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
        scored.into_iter().map(|(_, f)| f).collect()
    }

    pub fn actions(&self, query: &str) -> Vec<&ActionEntry> {
        let q = query.trim();
        let now = calculator::unix_now_secs();
        if q.is_empty() {
            return self.actions.iter().collect();
        }
        let mut scored: Vec<(i32, &ActionEntry)> = self
            .actions
            .iter()
            .filter_map(|act| {
                let qk_bonus = act.quick_key.as_deref().and_then(|k| quick_key_score(k, q));
                let s = qk_bonus
                    .or_else(|| fuzzy_score(q, &act.title))
                    .or_else(|| fuzzy_score(q, &act.keywords).map(|v| v - 20))
                    .or_else(|| fuzzy_score(q, &act.subtitle).map(|v| v - 60))?;
                let boost = self.state.frecency_bonus(&act.id, q, now)
                    + if self.is_pinned(&act.id) { 90 } else { 0 };
                Some((s + boost, act))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.cmp(&b.1.title)));
        scored.into_iter().map(|(_, a)| a).collect()
    }

    pub fn open_windows(&self, query: &str) -> Vec<&OpenWindow> {
        let q = query.trim();
        if q.is_empty() {
            return self.open_windows.iter().collect();
        }
        let mut scored: Vec<(i32, &OpenWindow)> = self
            .open_windows
            .iter()
            .filter_map(|w| {
                let s = fuzzy_score(q, &w.title)
                    .or_else(|| fuzzy_score(q, &w.process_name).map(|v| v - 20))?;
                Some((s, w))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.cmp(&b.1.title)));
        scored.into_iter().map(|(_, w)| w).collect()
    }

    pub fn running_processes(&self, query: &str) -> Vec<&RunningProcess> {
        let q = query.trim();
        if q.is_empty() {
            return self.processes.iter().collect();
        }
        let mut scored: Vec<(i32, &RunningProcess)> = self
            .processes
            .iter()
            .filter_map(|p| {
                let s = fuzzy_score(q, &p.display_name)
                    .or_else(|| fuzzy_score(q, &p.name).map(|v| v - 10))?;
                Some((s, p))
            })
            .collect();
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.memory_bytes.cmp(&a.1.memory_bytes))
        });
        scored.into_iter().map(|(_, p)| p).collect()
    }

    pub fn snippets(&self, query: &str) -> Vec<&Snippet> {
        snippets::search_snippets(&self.snippets, query)
            .into_iter()
            .map(|(_, _, s)| s)
            .collect()
    }

    pub fn quicklinks(&self, query: &str) -> Vec<&Quicklink> {
        quicklinks::search_quicklinks(&self.quicklinks, query)
            .into_iter()
            .map(|(_, _, ql)| ql)
            .collect()
    }

    pub fn emojis(&self, query: &str) -> Vec<&'static EmojiEntry> {
        emoji::search_emojis(query, &self.state.recent_emojis)
    }

    /// Returns pinned items as `SearchResult` rows for the Default view & pinned section.
    pub fn pinned_items(&self) -> Vec<SearchResult> {
        let mut out = Vec::new();
        for id in &self.state.pinned {
            if let Some((i, app)) = self.apps.iter().enumerate().find(|(_, a)| &a.id == id) {
                out.push(SearchResult {
                    item_id: app.id.clone(),
                    kind: SearchResultKind::App(i),
                    title: app.name.clone(),
                    subtitle: app.subtitle.clone(),
                    icon: app.icon,
                    icon_key: app.icon_key.clone(),
                    path: app.path.clone(),
                    score: 1000,
                    tab_hint: app.search_hint.clone(),
                    quick_key: app.quick_key.clone(),
                    is_pinned: true,
                    is_fallback: false,
                    calc: None,
                    primary_action_label: "Open",
                });
            } else if let Some((i, act)) =
                self.actions.iter().enumerate().find(|(_, a)| &a.id == id)
            {
                out.push(SearchResult {
                    item_id: act.id.clone(),
                    kind: SearchResultKind::Action(i),
                    title: act.title.clone(),
                    subtitle: act.subtitle.clone(),
                    icon: act.icon,
                    icon_key: act.icon_key.clone(),
                    path: None,
                    score: 1000,
                    tab_hint: None,
                    quick_key: act.quick_key.clone(),
                    is_pinned: true,
                    is_fallback: false,
                    calc: None,
                    primary_action_label: "Run",
                });
            } else if let Some((i, file)) = self.files.iter().enumerate().find(|(_, f)| &f.id == id)
            {
                out.push(SearchResult {
                    item_id: file.id.clone(),
                    kind: SearchResultKind::File(i),
                    title: file.name.clone(),
                    subtitle: format!("{} · {}", file.parent_label, file.modified_label),
                    icon: file.badge,
                    icon_key: file.icon_key.clone(),
                    path: file.path.clone(),
                    score: 1000,
                    tab_hint: None,
                    quick_key: None,
                    is_pinned: true,
                    is_fallback: false,
                    calc: None,
                    primary_action_label: "Open",
                });
            } else if let Some(snip) = self.snippets.iter().find(|s| &s.id == id) {
                out.push(SearchResult {
                    item_id: snip.id.clone(),
                    kind: SearchResultKind::Snippet(snip.id.clone()),
                    title: snip.title.clone(),
                    subtitle: format!("Snippet · {}", snip.keyword),
                    icon: AppIcon::Notes,
                    icon_key: IconKey::Glyph(SystemGlyph::Snippet),
                    path: None,
                    score: 1000,
                    tab_hint: None,
                    quick_key: (!snip.keyword.is_empty()).then(|| snip.keyword.clone()),
                    is_pinned: true,
                    is_fallback: false,
                    calc: None,
                    primary_action_label: "Paste",
                });
            } else if let Some(ql) = self.quicklinks.iter().find(|q| &q.id == id) {
                let url = quicklinks::resolve_url(&ql.url_template, "");
                out.push(SearchResult {
                    item_id: ql.id.clone(),
                    kind: SearchResultKind::Quicklink {
                        id: ql.id.clone(),
                        url,
                        custom: ql.custom,
                    },
                    title: ql.name.clone(),
                    subtitle: format!("Quicklink · {}", ql.keyword),
                    icon: AppIcon::Browser,
                    icon_key: IconKey::Glyph(SystemGlyph::Quicklink),
                    path: None,
                    score: 1000,
                    tab_hint: None,
                    quick_key: (!ql.keyword.is_empty()).then(|| ql.keyword.clone()),
                    is_pinned: true,
                    is_fallback: false,
                    calc: None,
                    primary_action_label: "Open",
                });
            }
        }
        out
    }

    // -----------------------------------------------------------------------
    // Live Filesystem Path Navigation (`C:\`, `D:\`, `~\`, `/`)
    // -----------------------------------------------------------------------

    pub fn is_path_query(query: &str) -> bool {
        let q = query.trim();
        let bytes = q.as_bytes();
        (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/'))
            || q.starts_with("~\\")
            || q.starts_with("~/")
            || q == "~"
            || q.starts_with('/')
    }

    pub fn path_entries(&self, query: &str) -> Option<Vec<PathEntry>> {
        if !Self::is_path_query(query) {
            return None;
        }
        let expanded = expand_user_path(query.trim());
        let (dir, prefix) = split_dir_and_prefix(&expanded);
        let entries = fs::read_dir(&dir).ok()?;

        let mut list = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_string)
            else {
                continue;
            };
            if !prefix.is_empty() && fuzzy_score(&prefix, &name).is_none() {
                continue;
            }
            let meta = entry.metadata().ok();
            let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
            let ext = if is_dir {
                String::new()
            } else {
                path.extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase()
            };
            let (kind, _) = classify_file(&ext, is_dir);
            let size_label = if is_dir {
                "Folder".into()
            } else {
                meta.map(|m| format_bytes(m.len())).unwrap_or_default()
            };
            let icon_key = IconKey::FileThumb {
                path: Some(path.clone()),
                ext: ext.clone(),
                is_dir,
            };
            list.push(PathEntry {
                name,
                path,
                is_dir,
                ext: ext.to_ascii_uppercase(),
                kind,
                size_label,
                icon_key,
            });
            if list.len() >= MAX_PATH_ENTRIES * 2 {
                break;
            }
        }
        list.sort_by(|a, b| {
            let score_a = if prefix.is_empty() {
                0
            } else {
                fuzzy_score(&prefix, &a.name).unwrap_or(0)
            };
            let score_b = if prefix.is_empty() {
                0
            } else {
                fuzzy_score(&prefix, &b.name).unwrap_or(0)
            };
            score_b
                .cmp(&score_a)
                .then_with(|| b.is_dir.cmp(&a.is_dir))
                .then_with(|| {
                    a.name
                        .to_ascii_lowercase()
                        .cmp(&b.name.to_ascii_lowercase())
                })
        });
        list.truncate(MAX_PATH_ENTRIES);
        Some(list)
    }

    // -----------------------------------------------------------------------
    // Unified Search Engine
    // -----------------------------------------------------------------------

    pub fn search(&self, query: &str, filter: SearchFilter) -> Vec<SearchResult> {
        let q = query.trim();
        if q.is_empty() {
            return Vec::new();
        }
        let now = calculator::unix_now_secs();

        // 1. Live Filesystem Path Navigation (`C:\`, `D:\`, `~\`, `/`)
        if filter == SearchFilter::All
            && let Some(entries) = self.path_entries(q)
        {
            return entries
                .into_iter()
                .enumerate()
                .map(|(idx, e)| {
                    let subtitle = if e.is_dir {
                        format!("Folder · {}", e.path.display())
                    } else {
                        format!("{} · {}", e.size_label, e.path.display())
                    };
                    SearchResult {
                        item_id: format!("path:{}", e.path.to_string_lossy().to_ascii_lowercase()),
                        kind: SearchResultKind::PathEntry(e.path.clone()),
                        title: e.name,
                        subtitle,
                        icon: if e.is_dir {
                            AppIcon::Finder
                        } else {
                            AppIcon::Preview
                        },
                        icon_key: e.icon_key,
                        path: Some(e.path),
                        score: 2000 - idx as i32,
                        tab_hint: e.is_dir.then(|| "Tab to enter".into()),
                        quick_key: None,
                        is_pinned: false,
                        is_fallback: false,
                        calc: None,
                        primary_action_label: if e.is_dir { "Browse" } else { "Open" },
                    }
                })
                .collect();
        }

        // 2. Shell Command Mode (`> <cmd>`)
        if filter == SearchFilter::All
            && let Some(cmd) = q.strip_prefix('>')
        {
            let cmd = cmd.trim();
            if !cmd.is_empty() {
                return vec![SearchResult {
                    item_id: format!("shell:{cmd}"),
                    kind: SearchResultKind::ShellCommand(cmd.to_string()),
                    title: format!("Run `{cmd}`"),
                    subtitle: "Shell Command · Enter: Terminal · Ctrl+Enter: Run & Copy Output"
                        .into(),
                    icon: AppIcon::Terminal,
                    icon_key: IconKey::Glyph(SystemGlyph::ShellCommand),
                    path: None,
                    score: 2500,
                    tab_hint: None,
                    quick_key: None,
                    is_pinned: false,
                    is_fallback: false,
                    calc: None,
                    primary_action_label: "Run",
                }];
            }
        }

        // 3. Inline Emoji Search (`emoji <q>` or `:<q>`)
        if filter == SearchFilter::All
            && let Some(emoji_q) = emoji::parse_emoji_query(q)
        {
            return self
                .emojis(emoji_q)
                .into_iter()
                .take(24)
                .enumerate()
                .map(|(i, e)| SearchResult {
                    item_id: format!("emoji:{}", e.glyph),
                    kind: SearchResultKind::Emoji {
                        glyph: e.glyph.to_string(),
                        name: e.name.to_string(),
                    },
                    title: format!("{}  {}", e.glyph, e.name),
                    subtitle: format!("{} · Enter to paste · Ctrl+C to copy", e.category),
                    icon: AppIcon::Generic,
                    icon_key: IconKey::Glyph(SystemGlyph::Emoji),
                    path: None,
                    score: 2000 - i as i32,
                    tab_hint: None,
                    quick_key: None,
                    is_pinned: false,
                    is_fallback: false,
                    calc: None,
                    primary_action_label: "Paste",
                })
                .collect();
        }

        let mut out = Vec::new();

        // 4. Calculator, Unit/Date/Timezone/Color Converters & Instant Utilities
        if filter == SearchFilter::All
            && let Some(calc) = calculator::evaluate(
                q,
                self.latest_clipboard_text(),
                &self.local_ips,
                self.session_seed,
            )
        {
            let icon_key = match (calc.color_rgb, calc.kind) {
                (Some(rgb), _) => IconKey::Color(rgb),
                (_, CalcKind::DateTime | CalcKind::Timezone | CalcKind::Timestamp) => {
                    IconKey::SystemApp(AppIcon::Clock)
                }
                (_, CalcKind::Utility) => IconKey::Glyph(SystemGlyph::Actions),
                _ => IconKey::SystemApp(AppIcon::Calculator),
            };
            out.push(SearchResult {
                item_id: format!("calc:{q}"),
                kind: SearchResultKind::Calculator {
                    expr: q.to_string(),
                    value: calc.primary_value.clone(),
                },
                title: calc.primary_value.clone(),
                subtitle: calc.secondary_label.clone(),
                icon: AppIcon::Calculator,
                icon_key,
                path: None,
                score: 2300,
                tab_hint: None,
                quick_key: None,
                is_pinned: false,
                is_fallback: false,
                calc: Some(calc),
                primary_action_label: "Copy",
            });
        }

        // 5. Web Search Bangs (`g ...`, `gh ...`, custom quicklink keywords)
        if filter == SearchFilter::All
            && let Some((ql, query_part, url)) = quicklinks::match_bang(&self.quicklinks, q)
        {
            let title = if query_part.is_empty() {
                format!("Open {}", ql.name)
            } else {
                format!("{}: {query_part}", ql.name)
            };
            out.push(SearchResult {
                item_id: ql.id.clone(),
                kind: SearchResultKind::Quicklink {
                    id: ql.id.clone(),
                    url: url.clone(),
                    custom: ql.custom,
                },
                title,
                subtitle: url,
                icon: AppIcon::Browser,
                icon_key: IconKey::Glyph(SystemGlyph::Quicklink),
                path: None,
                score: 2250,
                tab_hint: None,
                quick_key: Some(ql.keyword.clone()),
                is_pinned: self.is_pinned(&ql.id),
                is_fallback: false,
                calc: None,
                primary_action_label: "Open",
            });
        }

        // 6. Direct URL detection (`https://...`, `github.com/foo`, `localhost:3000`)
        if filter == SearchFilter::All
            && let Some(url) = quicklinks::detect_direct_url(q)
        {
            out.push(SearchResult {
                item_id: format!("url:{url}"),
                kind: SearchResultKind::DirectUrl(url.clone()),
                title: format!("Open {url}"),
                subtitle: "Open URL in default browser".into(),
                icon: AppIcon::Browser,
                icon_key: IconKey::Glyph(SystemGlyph::WebSearch),
                path: None,
                score: 2200,
                tab_hint: None,
                quick_key: None,
                is_pinned: false,
                is_fallback: false,
                calc: None,
                primary_action_label: "Open",
            });
        }

        // 7. Applications
        if matches!(filter, SearchFilter::All | SearchFilter::Apps) {
            let mut app_hits: Vec<SearchResult> = self
                .apps
                .iter()
                .enumerate()
                .filter_map(|(i, app)| {
                    let qk = app.quick_key.as_deref().and_then(|k| quick_key_score(k, q));
                    let s = qk.or_else(|| fuzzy_score(q, &app.name))?;
                    let pinned = self.is_pinned(&app.id);
                    let boost =
                        self.state.frecency_bonus(&app.id, q, now) + if pinned { 110 } else { 0 };
                    Some(SearchResult {
                        item_id: app.id.clone(),
                        kind: SearchResultKind::App(i),
                        title: app.name.clone(),
                        subtitle: app.subtitle.clone(),
                        icon: app.icon,
                        icon_key: app.icon_key.clone(),
                        path: app.path.clone(),
                        score: s + 80 + boost,
                        tab_hint: app.search_hint.clone(),
                        quick_key: app.quick_key.clone(),
                        is_pinned: pinned,
                        is_fallback: false,
                        calc: None,
                        primary_action_label: "Open",
                    })
                })
                .collect();
            app_hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));
            app_hits.truncate(if filter == SearchFilter::All { 5 } else { 18 });
            out.extend(app_hits);
        }

        // 8. Open Windows (in All)
        if filter == SearchFilter::All && !self.open_windows.is_empty() {
            let mut win_hits: Vec<SearchResult> = self
                .open_windows
                .iter()
                .filter_map(|w| {
                    let s = fuzzy_score(q, &w.title)
                        .or_else(|| fuzzy_score(q, &w.process_name).map(|v| v - 30))?;
                    let icon_key = match &w.exe_path {
                        Some(p) => IconKey::AppPath {
                            path: p.clone(),
                            fallback: SystemGlyph::OpenWindows,
                        },
                        None => IconKey::Glyph(SystemGlyph::OpenWindows),
                    };
                    Some(SearchResult {
                        item_id: format!("win:{}", w.hwnd),
                        kind: SearchResultKind::OpenWindow(w.hwnd),
                        title: w.title.clone(),
                        subtitle: format!("Open Window · {}", w.process_name),
                        icon: AppIcon::Generic,
                        icon_key,
                        path: w.exe_path.clone(),
                        score: s + 55,
                        tab_hint: None,
                        quick_key: None,
                        is_pinned: false,
                        is_fallback: false,
                        calc: None,
                        primary_action_label: "Switch",
                    })
                })
                .collect();
            win_hits.sort_by_key(|a| std::cmp::Reverse(a.score));
            win_hits.truncate(3);
            out.extend(win_hits);
        }

        // 9. Actions (Window Management, System, Media, Power, Utilities)
        if matches!(filter, SearchFilter::All | SearchFilter::Actions) {
            let mut action_hits: Vec<SearchResult> = self
                .actions
                .iter()
                .enumerate()
                .filter_map(|(i, act)| {
                    let qk = act.quick_key.as_deref().and_then(|k| quick_key_score(k, q));
                    let s = qk
                        .or_else(|| fuzzy_score(q, &act.title))
                        .or_else(|| fuzzy_score(q, &act.keywords).map(|v| v - 25))
                        .or_else(|| fuzzy_score(q, &act.subtitle).map(|v| v - 60))?;
                    let pinned = self.is_pinned(&act.id);
                    let boost =
                        self.state.frecency_bonus(&act.id, q, now) + if pinned { 100 } else { 0 };
                    Some(SearchResult {
                        item_id: act.id.clone(),
                        kind: SearchResultKind::Action(i),
                        title: act.title.clone(),
                        subtitle: if act.subtitle.starts_with(act.section) {
                            act.subtitle.clone()
                        } else {
                            format!("{} · {}", act.section, act.subtitle)
                        },
                        icon: act.icon,
                        icon_key: act.icon_key.clone(),
                        path: None,
                        score: s + 45 + boost,
                        tab_hint: None,
                        quick_key: act.quick_key.clone(),
                        is_pinned: pinned,
                        is_fallback: false,
                        calc: None,
                        primary_action_label: "Run",
                    })
                })
                .collect();
            action_hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));
            action_hits.truncate(if filter == SearchFilter::All { 5 } else { 20 });
            out.extend(action_hits);
        }

        // 10. Snippets (in All)
        if filter == SearchFilter::All {
            let mut snip_hits: Vec<SearchResult> = snippets::search_snippets(&self.snippets, q)
                .into_iter()
                .take(3)
                .map(|(s, _, snip)| {
                    let pinned = self.is_pinned(&snip.id);
                    let preview_line = snip.content.lines().next().unwrap_or("").trim();
                    SearchResult {
                        item_id: snip.id.clone(),
                        kind: SearchResultKind::Snippet(snip.id.clone()),
                        title: snip.title.clone(),
                        subtitle: if snip.keyword.is_empty() {
                            format!("Snippet · {preview_line}")
                        } else {
                            format!("Snippet · {} · {preview_line}", snip.keyword)
                        },
                        icon: AppIcon::Notes,
                        icon_key: IconKey::Glyph(SystemGlyph::Snippet),
                        path: None,
                        score: s + 35 + if pinned { 90 } else { 0 },
                        tab_hint: None,
                        quick_key: (!snip.keyword.is_empty()).then(|| snip.keyword.clone()),
                        is_pinned: pinned,
                        is_fallback: false,
                        calc: None,
                        primary_action_label: "Paste",
                    }
                })
                .collect();
            out.append(&mut snip_hits);
        }

        // 11. Quicklinks (by name/keyword when not already matched as a bang)
        if filter == SearchFilter::All {
            for (s, _, ql) in quicklinks::search_quicklinks(&self.quicklinks, q)
                .into_iter()
                .take(2)
            {
                if out.iter().any(|r| r.item_id == ql.id) {
                    continue;
                }
                let url = quicklinks::resolve_url(&ql.url_template, "");
                let pinned = self.is_pinned(&ql.id);
                out.push(SearchResult {
                    item_id: ql.id.clone(),
                    kind: SearchResultKind::Quicklink {
                        id: ql.id.clone(),
                        url,
                        custom: ql.custom,
                    },
                    title: ql.name.clone(),
                    subtitle: format!("Quicklink · Type `{} <query>`", ql.keyword),
                    icon: AppIcon::Browser,
                    icon_key: IconKey::Glyph(SystemGlyph::Quicklink),
                    path: None,
                    score: s + 25 + if pinned { 90 } else { 0 },
                    tab_hint: ql
                        .url_template
                        .contains("{query}")
                        .then(|| format!("Tab: {} ", ql.keyword)),
                    quick_key: (!ql.keyword.is_empty()).then(|| ql.keyword.clone()),
                    is_pinned: pinned,
                    is_fallback: false,
                    calc: None,
                    primary_action_label: "Open",
                });
            }
        }

        // 12. Files
        if matches!(filter, SearchFilter::All | SearchFilter::Files) {
            let mut file_hits: Vec<SearchResult> = self
                .files
                .iter()
                .enumerate()
                .filter_map(|(i, file)| {
                    let s = fuzzy_score(q, &file.name)?;
                    let pinned = self.is_pinned(&file.id);
                    let boost =
                        self.state.frecency_bonus(&file.id, q, now) + if pinned { 90 } else { 0 };
                    Some(SearchResult {
                        item_id: file.id.clone(),
                        kind: SearchResultKind::File(i),
                        title: file.name.clone(),
                        subtitle: format!("{} · {}", file.parent_label, file.modified_label),
                        icon: file.badge,
                        icon_key: file.icon_key.clone(),
                        path: file.path.clone(),
                        score: s + 20 + boost,
                        tab_hint: None,
                        quick_key: None,
                        is_pinned: pinned,
                        is_fallback: false,
                        calc: None,
                        primary_action_label: "Open",
                    })
                })
                .collect();
            file_hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));
            file_hits.dedup_by(|a, b| a.title == b.title && a.path == b.path);
            file_hits.truncate(if filter == SearchFilter::All { 4 } else { 18 });
            out.extend(file_hits);
        }

        // 13. Clipboard
        if matches!(filter, SearchFilter::All | SearchFilter::Clipboard) {
            let mut clip_hits: Vec<SearchResult> = self
                .clipboard
                .iter()
                .enumerate()
                .filter_map(|(i, item)| {
                    let s = fuzzy_score(q, &item.title)
                        .or_else(|| fuzzy_score(q, &item.copy_text).map(|v| v - 40))?;
                    let icon_key = match item.kind {
                        ClipboardKind::Color(rgb) => IconKey::Color(rgb),
                        ClipboardKind::Url => IconKey::Glyph(SystemGlyph::Link),
                        ClipboardKind::Image { .. } => IconKey::Glyph(SystemGlyph::Photos),
                        ClipboardKind::Text => IconKey::Glyph(SystemGlyph::Clipboard),
                    };
                    Some(SearchResult {
                        item_id: item.item_id.clone(),
                        kind: SearchResultKind::Clipboard(i),
                        title: item.title.clone(),
                        subtitle: item.subtitle.clone(),
                        icon: AppIcon::Notes,
                        icon_key,
                        path: None,
                        score: s + 10 + if item.pinned { 80 } else { 0 },
                        tab_hint: None,
                        quick_key: None,
                        is_pinned: item.pinned,
                        is_fallback: false,
                        calc: None,
                        primary_action_label: "Paste",
                    })
                })
                .collect();
            clip_hits.sort_by_key(|a| std::cmp::Reverse(a.score));
            clip_hits.truncate(if filter == SearchFilter::All { 3 } else { 12 });
            out.extend(clip_hits);
        }

        out.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));

        // 14. Fallback Web Search & Ask Siri rows cleanly separated at the bottom.
        if filter == SearchFilter::All && q.len() >= 2 {
            for (idx, fb) in quicklinks::fallback_searches(q).into_iter().enumerate() {
                let kind = if fb.is_siri {
                    SearchResultKind::AskSiri(q.to_string())
                } else {
                    SearchResultKind::FallbackSearch {
                        url: fb.url.unwrap_or_default(),
                    }
                };
                out.push(SearchResult {
                    item_id: fb.id.to_string(),
                    kind,
                    title: fb.title,
                    subtitle: fb.subtitle,
                    icon: AppIcon::Browser,
                    icon_key: IconKey::Glyph(match fb.id {
                        "fallback:github" => SystemGlyph::GitHub,
                        "fallback:siri" => SystemGlyph::Search,
                        _ => SystemGlyph::WebSearch,
                    }),
                    path: None,
                    score: -100 - idx as i32,
                    tab_hint: None,
                    quick_key: None,
                    is_pinned: false,
                    is_fallback: true,
                    calc: None,
                    primary_action_label: if fb.is_siri { "Ask" } else { "Search" },
                });
            }
        }

        out
    }

    /// Computes inline autocomplete badge (`" Store — Open"` / `" — Ask"`)
    /// and optional top-hit right icon inside the Search Pill.
    pub fn autocomplete(&self, query: &str, results: &[SearchResult]) -> Option<Autocomplete> {
        let q = query.trim();
        if q.is_empty() {
            return None;
        }
        if !self.should_show_ask_siri_pill(q, results) {
            let top = results.iter().find(|r| !r.is_fallback)?;
            match &top.kind {
                SearchResultKind::Calculator { value, .. } => {
                    let short: String = value
                        .lines()
                        .next()
                        .unwrap_or(value)
                        .chars()
                        .take(36)
                        .collect();
                    return Some(Autocomplete {
                        suffix: format!(" = {short}"),
                        is_siri: false,
                        top_icon: Some(AppIcon::Calculator),
                        top_icon_key: Some(top.icon_key.clone()),
                        top_path: None,
                    });
                }
                SearchResultKind::App(_) => {
                    let suffix = completion(&top.title, q, "Open");
                    return Some(Autocomplete {
                        suffix,
                        is_siri: false,
                        top_icon: Some(top.icon),
                        top_icon_key: Some(top.icon_key.clone()),
                        top_path: top.path.clone(),
                    });
                }
                SearchResultKind::Action(_) => {
                    let suffix = completion(&top.title, q, top.primary_action_label);
                    return Some(Autocomplete {
                        suffix,
                        is_siri: false,
                        top_icon: Some(top.icon),
                        top_icon_key: Some(top.icon_key.clone()),
                        top_path: None,
                    });
                }
                SearchResultKind::File(_) | SearchResultKind::PathEntry(_) => {
                    return Some(Autocomplete {
                        suffix: format!(" — {}", top.primary_action_label),
                        is_siri: false,
                        top_icon: Some(top.icon),
                        top_icon_key: Some(top.icon_key.clone()),
                        top_path: top.path.clone(),
                    });
                }
                SearchResultKind::Clipboard(_)
                | SearchResultKind::Snippet(_)
                | SearchResultKind::Emoji { .. } => {
                    return Some(Autocomplete {
                        suffix: " — Paste".into(),
                        is_siri: false,
                        top_icon: None,
                        top_icon_key: Some(top.icon_key.clone()),
                        top_path: None,
                    });
                }
                SearchResultKind::OpenWindow(_) => {
                    return Some(Autocomplete {
                        suffix: " — Switch".into(),
                        is_siri: false,
                        top_icon: None,
                        top_icon_key: Some(top.icon_key.clone()),
                        top_path: top.path.clone(),
                    });
                }
                SearchResultKind::Quicklink { .. } | SearchResultKind::DirectUrl(_) => {
                    return Some(Autocomplete {
                        suffix: " — Open".into(),
                        is_siri: false,
                        top_icon: None,
                        top_icon_key: Some(top.icon_key.clone()),
                        top_path: None,
                    });
                }
                SearchResultKind::ShellCommand(_) => {
                    return Some(Autocomplete {
                        suffix: " — Run in Terminal".into(),
                        is_siri: false,
                        top_icon: Some(AppIcon::Terminal),
                        top_icon_key: Some(top.icon_key.clone()),
                        top_path: None,
                    });
                }
                SearchResultKind::Process(_)
                | SearchResultKind::FallbackSearch { .. }
                | SearchResultKind::AskSiri(_) => {}
            }
        }
        Some(Autocomplete {
            suffix: " — Ask".to_string(),
            is_siri: true,
            top_icon: None,
            top_icon_key: None,
            top_path: None,
        })
    }

    /// True when typing a natural-language / unknown query that shows the
    /// floating `Show Results` pill instead of an immediate full results list.
    pub fn should_show_ask_siri_pill(&self, query: &str, results: &[SearchResult]) -> bool {
        let q = query.trim();
        if q.len() < 2 {
            return false;
        }
        if Self::is_path_query(q) || q.starts_with('>') || emoji::parse_emoji_query(q).is_some() {
            return false;
        }
        let Some(top) = results.iter().find(|r| !r.is_fallback) else {
            return true;
        };
        if matches!(
            top.kind,
            SearchResultKind::Calculator { .. }
                | SearchResultKind::PathEntry(_)
                | SearchResultKind::ShellCommand(_)
                | SearchResultKind::DirectUrl(_)
                | SearchResultKind::Quicklink { .. }
                | SearchResultKind::Emoji { .. }
        ) {
            return false;
        }
        if top.score >= 600 || starts_with_ignore_ascii_case(&top.title, q) {
            return false;
        }
        q.contains('?') || q.split_whitespace().count() >= 3 || top.score < 420
    }

    /// Tab completion for live filesystem paths, quicklink bangs, and top result titles.
    pub fn tab_complete(&self, query: &str, selected: Option<&SearchResult>) -> Option<String> {
        let q = query.trim();
        if let Some(sel) = selected {
            match &sel.kind {
                SearchResultKind::PathEntry(p) => {
                    let mut s = p.to_string_lossy().to_string();
                    if p.is_dir() && !s.ends_with('\\') {
                        s.push('\\');
                    }
                    return Some(s);
                }
                SearchResultKind::Quicklink { id, .. } => {
                    if let Some(ql) = self.quicklinks.iter().find(|x| &x.id == id)
                        && !ql.keyword.is_empty()
                        && ql.url_template.contains("{query}")
                        && !q
                            .to_ascii_lowercase()
                            .starts_with(&format!("{} ", ql.keyword.to_ascii_lowercase()))
                    {
                        return Some(format!("{} ", ql.keyword));
                    }
                }
                SearchResultKind::App(_) | SearchResultKind::Action(_)
                    if starts_with_ignore_ascii_case(&sel.title, q)
                        && sel.title.len() > q.len() =>
                {
                    return Some(sel.title.clone());
                }
                _ => {}
            }
        }
        None
    }

    // -----------------------------------------------------------------------
    // Context Action Panel Model
    // -----------------------------------------------------------------------

    pub fn context_actions(&self, target: &ContextTarget) -> Vec<ContextAction> {
        let glyph = |g: SystemGlyph| IconKey::Glyph(g);
        let target = self.normalize_target(target);

        match target {
            ContextTarget::App(ref id) => {
                let Some(app) = self.apps.iter().find(|a| &a.id == id) else {
                    return Vec::new();
                };
                let pinned = self.is_pinned(&app.id);
                let mut acts = vec![action_item(
                    ContextActionId::Open,
                    "Open",
                    Some("↵"),
                    glyph(SystemGlyph::OpenExternal),
                    false,
                    false,
                    None,
                )];
                if app.path.is_some() || app.aumid.is_none() {
                    acts.push(action_item(
                        ContextActionId::RunAsAdmin,
                        "Run as Administrator",
                        Some("Ctrl+Shift+↵"),
                        glyph(SystemGlyph::AdminShield),
                        false,
                        false,
                        None,
                    ));
                }
                if app.path.is_some() {
                    acts.push(action_item(
                        ContextActionId::RevealInExplorer,
                        "Show in Explorer",
                        Some("Ctrl+Shift+O"),
                        glyph(SystemGlyph::FolderOpen),
                        false,
                        false,
                        None,
                    ));
                    acts.push(action_item(
                        ContextActionId::OpenTerminalHere,
                        "Open Terminal Here",
                        None,
                        glyph(SystemGlyph::Terminal),
                        false,
                        false,
                        None,
                    ));
                }
                acts.push(action_item(
                    ContextActionId::CopyPath,
                    "Copy Path",
                    Some("Ctrl+Shift+C"),
                    glyph(SystemGlyph::Copy),
                    false,
                    false,
                    None,
                ));
                acts.push(action_item(
                    ContextActionId::TogglePin,
                    if pinned { "Unpin" } else { "Pin to Top" },
                    Some("Ctrl+P"),
                    glyph(if pinned {
                        SystemGlyph::Unpin
                    } else {
                        SystemGlyph::Pin
                    }),
                    false,
                    false,
                    None,
                ));
                acts.push(action_item(
                    ContextActionId::SetQuickKey,
                    "Set Quick Key / Alias…",
                    None,
                    glyph(SystemGlyph::Edit),
                    false,
                    false,
                    Some(InputPrompt {
                        title: format!("Quick Key for {}", app.name),
                        submit_label: "Save Alias",
                        action_id: ContextActionId::SetQuickKey,
                        target: Some(ContextTarget::App(app.id.clone())),
                        fields: vec![InputFieldSpec {
                            label: "Quick Key (leave blank to clear)",
                            placeholder: "e.g. vs, term, calc",
                            initial_value: app.quick_key.clone().unwrap_or_default(),
                            multiline: false,
                        }],
                    }),
                ));
                acts
            }

            ContextTarget::File(ref path) => {
                let is_dir = path.is_dir();
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_string();
                let (kind, _) = classify_file(&ext.to_ascii_lowercase(), is_dir);
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("File")
                    .to_string();
                let file_id = self
                    .files
                    .iter()
                    .find(|f| f.path.as_deref() == Some(path.as_path()))
                    .map(|f| f.id.clone())
                    .unwrap_or_else(|| format!("file:{}", name.to_ascii_lowercase()));
                let pinned = self.is_pinned(&file_id);

                let mut acts = Vec::new();
                if is_dir {
                    acts.push(action_item(
                        ContextActionId::BrowseFolder,
                        "Browse in Spotlight",
                        Some("↵"),
                        glyph(SystemGlyph::FolderOpen),
                        false,
                        false,
                        None,
                    ));
                    acts.push(action_item(
                        ContextActionId::Open,
                        "Open in Explorer",
                        Some("Ctrl+↵"),
                        glyph(SystemGlyph::OpenExternal),
                        false,
                        false,
                        None,
                    ));
                } else {
                    acts.push(action_item(
                        ContextActionId::Open,
                        "Open",
                        Some("↵"),
                        glyph(SystemGlyph::OpenExternal),
                        false,
                        false,
                        None,
                    ));
                }
                acts.push(action_item(
                    ContextActionId::RevealInExplorer,
                    "Show in Explorer",
                    Some("Ctrl+Shift+O"),
                    glyph(SystemGlyph::FolderOpen),
                    false,
                    false,
                    None,
                ));
                if !is_dir {
                    acts.push(action_item(
                        ContextActionId::OpenWith,
                        "Open With…",
                        None,
                        glyph(SystemGlyph::OpenExternal),
                        false,
                        false,
                        None,
                    ));
                }
                acts.push(action_item(
                    ContextActionId::OpenTerminalHere,
                    "Open Terminal Here",
                    None,
                    glyph(SystemGlyph::Terminal),
                    false,
                    false,
                    None,
                ));
                acts.push(action_item(
                    ContextActionId::CopyFile,
                    "Copy File",
                    Some("Ctrl+C"),
                    glyph(SystemGlyph::Copy),
                    false,
                    false,
                    None,
                ));
                acts.push(action_item(
                    ContextActionId::CopyPath,
                    "Copy Path",
                    Some("Ctrl+Shift+C"),
                    glyph(SystemGlyph::Copy),
                    false,
                    false,
                    None,
                ));
                if !is_dir && kind.is_text_like(&ext) {
                    acts.push(action_item(
                        ContextActionId::CopyFileContents,
                        "Copy File Contents",
                        None,
                        glyph(SystemGlyph::Notes),
                        false,
                        false,
                        None,
                    ));
                }
                acts.push(action_item(
                    ContextActionId::RenameFile,
                    "Rename…",
                    Some("F2"),
                    glyph(SystemGlyph::Edit),
                    false,
                    false,
                    Some(InputPrompt {
                        title: format!("Rename {name}"),
                        submit_label: "Rename",
                        action_id: ContextActionId::RenameFile,
                        target: Some(ContextTarget::File(path.clone())),
                        fields: vec![InputFieldSpec {
                            label: "New name",
                            placeholder: "filename.ext",
                            initial_value: name,
                            multiline: false,
                        }],
                    }),
                ));
                acts.push(action_item(
                    ContextActionId::TogglePin,
                    if pinned { "Unpin" } else { "Pin to Top" },
                    Some("Ctrl+P"),
                    glyph(if pinned {
                        SystemGlyph::Unpin
                    } else {
                        SystemGlyph::Pin
                    }),
                    false,
                    false,
                    None,
                ));
                acts.push(action_item(
                    ContextActionId::MoveToRecycleBin,
                    "Move to Recycle Bin",
                    Some("Ctrl+Del"),
                    glyph(SystemGlyph::Delete),
                    true,
                    true,
                    None,
                ));
                acts
            }

            ContextTarget::FileIndex(idx) => {
                if let Some(file) = self.files.get(idx) {
                    if let Some(path) = &file.path {
                        return self.context_actions(&ContextTarget::File(path.clone()));
                    }
                    let pinned = self.is_pinned(&file.id);
                    return vec![
                        action_item(
                            ContextActionId::Open,
                            "Open",
                            Some("↵"),
                            glyph(SystemGlyph::OpenExternal),
                            false,
                            false,
                            None,
                        ),
                        action_item(
                            ContextActionId::TogglePin,
                            if pinned { "Unpin" } else { "Pin to Top" },
                            Some("Ctrl+P"),
                            glyph(if pinned {
                                SystemGlyph::Unpin
                            } else {
                                SystemGlyph::Pin
                            }),
                            false,
                            false,
                            None,
                        ),
                    ];
                }
                Vec::new()
            }

            ContextTarget::Clipboard(id) => {
                let Some(item) = self.clipboard_by_id(id) else {
                    return Vec::new();
                };
                let mut acts = vec![
                    action_item(
                        ContextActionId::PasteToActiveApp,
                        "Paste to Active App",
                        Some("↵"),
                        glyph(SystemGlyph::Paste),
                        false,
                        false,
                        None,
                    ),
                    action_item(
                        ContextActionId::CopyToClipboard,
                        "Copy to Clipboard",
                        Some("Ctrl+↵"),
                        glyph(SystemGlyph::Copy),
                        false,
                        false,
                        None,
                    ),
                ];
                if !item.copy_text.is_empty() {
                    acts.push(action_item(
                        ContextActionId::PastePlainText,
                        "Paste as Plain Text",
                        Some("Ctrl+Shift+↵"),
                        glyph(SystemGlyph::Paste),
                        false,
                        false,
                        None,
                    ));
                }
                match item.kind {
                    ClipboardKind::Url => {
                        acts.push(action_item(
                            ContextActionId::OpenUrl,
                            "Open URL in Browser",
                            None,
                            glyph(SystemGlyph::OpenExternal),
                            false,
                            false,
                            None,
                        ));
                    }
                    ClipboardKind::Color(_) => {
                        acts.push(action_item(
                            ContextActionId::CopyColorHex,
                            "Copy HEX",
                            None,
                            glyph(SystemGlyph::ColorSwatch),
                            false,
                            false,
                            None,
                        ));
                        acts.push(action_item(
                            ContextActionId::CopyColorRgb,
                            "Copy RGB",
                            None,
                            glyph(SystemGlyph::ColorSwatch),
                            false,
                            false,
                            None,
                        ));
                        acts.push(action_item(
                            ContextActionId::CopyColorHsl,
                            "Copy HSL",
                            None,
                            glyph(SystemGlyph::ColorSwatch),
                            false,
                            false,
                            None,
                        ));
                    }
                    ClipboardKind::Image { .. } => {
                        acts.push(action_item(
                            ContextActionId::SaveImageToDesktop,
                            "Save Image to Desktop",
                            None,
                            glyph(SystemGlyph::FolderOpen),
                            false,
                            false,
                            None,
                        ));
                    }
                    ClipboardKind::Text => {}
                }
                acts.push(action_item(
                    ContextActionId::TogglePin,
                    if item.pinned { "Unpin" } else { "Pin Item" },
                    Some("Ctrl+P"),
                    glyph(if item.pinned {
                        SystemGlyph::Unpin
                    } else {
                        SystemGlyph::Pin
                    }),
                    false,
                    false,
                    None,
                ));
                acts.push(action_item(
                    ContextActionId::DeleteClipboardItem,
                    "Delete Item",
                    Some("Del"),
                    glyph(SystemGlyph::Delete),
                    true,
                    false,
                    None,
                ));
                acts.push(action_item(
                    ContextActionId::ClearUnpinnedClipboard,
                    "Clear Unpinned History",
                    None,
                    glyph(SystemGlyph::Delete),
                    true,
                    true,
                    None,
                ));
                acts
            }

            ContextTarget::Calculator(ref calc) => {
                let mut acts = vec![
                    action_item(
                        ContextActionId::CopyCalcVariant(0),
                        calc.copy_variants
                            .first()
                            .map(|(l, _)| *l)
                            .unwrap_or("Copy Result"),
                        Some("↵"),
                        glyph(SystemGlyph::Copy),
                        false,
                        false,
                        None,
                    ),
                    action_item(
                        ContextActionId::PasteCalcResult,
                        "Paste Result to Active App",
                        Some("Ctrl+↵"),
                        glyph(SystemGlyph::Paste),
                        false,
                        false,
                        None,
                    ),
                ];
                for (idx, (label, _)) in calc.copy_variants.iter().enumerate().skip(1) {
                    acts.push(action_item(
                        ContextActionId::CopyCalcVariant(idx),
                        *label,
                        None,
                        glyph(SystemGlyph::Copy),
                        false,
                        false,
                        None,
                    ));
                }
                if calc.kind == CalcKind::Utility
                    && (calc.input_label.starts_with("UUID")
                        || calc.input_label.starts_with("Password"))
                {
                    acts.push(action_item(
                        ContextActionId::RegenerateCalc,
                        "Generate New Value",
                        Some("Ctrl+R"),
                        glyph(SystemGlyph::Refresh),
                        false,
                        false,
                        None,
                    ));
                }
                acts
            }

            ContextTarget::OpenWindow(_) => vec![
                action_item(
                    ContextActionId::SwitchToWindow,
                    "Switch to Window",
                    Some("↵"),
                    glyph(SystemGlyph::OpenWindows),
                    false,
                    false,
                    None,
                ),
                action_item(
                    ContextActionId::WindowLayout(WindowLayout::Maximize),
                    "Maximize",
                    None,
                    glyph(SystemGlyph::WinMaximize),
                    false,
                    false,
                    None,
                ),
                action_item(
                    ContextActionId::WindowLayout(WindowLayout::LeftHalf),
                    "Left Half",
                    None,
                    glyph(SystemGlyph::WinLeftHalf),
                    false,
                    false,
                    None,
                ),
                action_item(
                    ContextActionId::WindowLayout(WindowLayout::RightHalf),
                    "Right Half",
                    None,
                    glyph(SystemGlyph::WinRightHalf),
                    false,
                    false,
                    None,
                ),
                action_item(
                    ContextActionId::WindowLayout(WindowLayout::Center),
                    "Center",
                    None,
                    glyph(SystemGlyph::WinCenter),
                    false,
                    false,
                    None,
                ),
                action_item(
                    ContextActionId::WindowLayout(WindowLayout::NextDisplay),
                    "Move to Next Display",
                    None,
                    glyph(SystemGlyph::WinNextDisplay),
                    false,
                    false,
                    None,
                ),
                action_item(
                    ContextActionId::WindowLayout(WindowLayout::Minimize),
                    "Minimize",
                    None,
                    glyph(SystemGlyph::WinMinimize),
                    false,
                    false,
                    None,
                ),
                action_item(
                    ContextActionId::CloseWindow,
                    "Close Window",
                    Some("Del"),
                    glyph(SystemGlyph::WinClose),
                    true,
                    true,
                    None,
                ),
            ],

            ContextTarget::Process(pid) => {
                let proc = self.processes.iter().find(|p| p.pids.contains(&pid));
                let mut acts = Vec::new();
                if proc.is_some_and(|p| p.window_hwnd.is_some()) {
                    acts.push(action_item(
                        ContextActionId::FocusProcessWindow,
                        "Focus Window",
                        Some("↵"),
                        glyph(SystemGlyph::OpenWindows),
                        false,
                        false,
                        None,
                    ));
                }
                if proc.is_some_and(|p| p.exe_path.is_some()) {
                    acts.push(action_item(
                        ContextActionId::CopyPath,
                        "Copy Executable Path",
                        Some("Ctrl+Shift+C"),
                        glyph(SystemGlyph::Copy),
                        false,
                        false,
                        None,
                    ));
                    acts.push(action_item(
                        ContextActionId::RevealInExplorer,
                        "Show in Explorer",
                        Some("Ctrl+Shift+O"),
                        glyph(SystemGlyph::FolderOpen),
                        false,
                        false,
                        None,
                    ));
                }
                if proc.is_some_and(|p| !p.is_protected) {
                    acts.push(action_item(
                        ContextActionId::EndProcess,
                        "End Process",
                        Some("Del"),
                        glyph(SystemGlyph::Delete),
                        true,
                        true,
                        None,
                    ));
                }
                acts
            }

            ContextTarget::Snippet(ref id) => {
                let Some(snip) = self.snippets.iter().find(|s| &s.id == id) else {
                    return Vec::new();
                };
                let pinned = self.is_pinned(&snip.id);
                vec![
                    action_item(
                        ContextActionId::PasteSnippet,
                        "Paste Snippet",
                        Some("↵"),
                        glyph(SystemGlyph::Paste),
                        false,
                        false,
                        None,
                    ),
                    action_item(
                        ContextActionId::CopySnippet,
                        "Copy Snippet",
                        Some("Ctrl+↵"),
                        glyph(SystemGlyph::Copy),
                        false,
                        false,
                        None,
                    ),
                    action_item(
                        ContextActionId::EditSnippet,
                        "Edit Snippet…",
                        None,
                        glyph(SystemGlyph::Edit),
                        false,
                        false,
                        Some(self.snippet_prompt(Some(snip))),
                    ),
                    action_item(
                        ContextActionId::TogglePin,
                        if pinned { "Unpin" } else { "Pin to Top" },
                        Some("Ctrl+P"),
                        glyph(if pinned {
                            SystemGlyph::Unpin
                        } else {
                            SystemGlyph::Pin
                        }),
                        false,
                        false,
                        None,
                    ),
                    action_item(
                        ContextActionId::NewSnippet,
                        "Create New Snippet…",
                        None,
                        glyph(SystemGlyph::Add),
                        false,
                        false,
                        Some(self.snippet_prompt(None)),
                    ),
                    action_item(
                        ContextActionId::DeleteSnippet,
                        "Delete Snippet",
                        Some("Del"),
                        glyph(SystemGlyph::Delete),
                        true,
                        true,
                        None,
                    ),
                ]
            }

            ContextTarget::Quicklink { ref id, custom, .. } => {
                let pinned = self.is_pinned(id);
                let mut acts = vec![
                    action_item(
                        ContextActionId::Open,
                        "Open in Browser",
                        Some("↵"),
                        glyph(SystemGlyph::OpenExternal),
                        false,
                        false,
                        None,
                    ),
                    action_item(
                        ContextActionId::CopyUrl,
                        "Copy URL",
                        Some("Ctrl+C"),
                        glyph(SystemGlyph::Copy),
                        false,
                        false,
                        None,
                    ),
                    action_item(
                        ContextActionId::TogglePin,
                        if pinned { "Unpin" } else { "Pin to Top" },
                        Some("Ctrl+P"),
                        glyph(if pinned {
                            SystemGlyph::Unpin
                        } else {
                            SystemGlyph::Pin
                        }),
                        false,
                        false,
                        None,
                    ),
                    action_item(
                        ContextActionId::NewQuicklink,
                        "Create Custom Quicklink…",
                        None,
                        glyph(SystemGlyph::Add),
                        false,
                        false,
                        Some(self.quicklink_prompt()),
                    ),
                ];
                if custom {
                    acts.push(action_item(
                        ContextActionId::DeleteQuicklink,
                        "Delete Custom Quicklink",
                        Some("Del"),
                        glyph(SystemGlyph::Delete),
                        true,
                        true,
                        None,
                    ));
                }
                acts
            }

            ContextTarget::DirectUrl(_) => vec![
                action_item(
                    ContextActionId::Open,
                    "Open in Browser",
                    Some("↵"),
                    glyph(SystemGlyph::OpenExternal),
                    false,
                    false,
                    None,
                ),
                action_item(
                    ContextActionId::CopyUrl,
                    "Copy URL",
                    Some("Ctrl+C"),
                    glyph(SystemGlyph::Copy),
                    false,
                    false,
                    None,
                ),
            ],

            ContextTarget::Emoji { .. } => vec![
                action_item(
                    ContextActionId::PasteEmoji,
                    "Paste Emoji",
                    Some("↵"),
                    glyph(SystemGlyph::Paste),
                    false,
                    false,
                    None,
                ),
                action_item(
                    ContextActionId::CopyEmoji,
                    "Copy Emoji",
                    Some("Ctrl+C"),
                    glyph(SystemGlyph::Copy),
                    false,
                    false,
                    None,
                ),
            ],

            ContextTarget::ShellCommand(_) => vec![
                action_item(
                    ContextActionId::RunInTerminal,
                    "Run in Terminal",
                    Some("↵"),
                    glyph(SystemGlyph::Terminal),
                    false,
                    false,
                    None,
                ),
                action_item(
                    ContextActionId::RunAndCopyOutput,
                    "Run & Copy Output",
                    Some("Ctrl+↵"),
                    glyph(SystemGlyph::Copy),
                    false,
                    false,
                    None,
                ),
            ],

            ContextTarget::Action(ref id) => {
                let Some(act) = self.actions.iter().find(|a| &a.id == id) else {
                    return Vec::new();
                };
                let pinned = self.is_pinned(&act.id);
                vec![
                    action_item(
                        ContextActionId::RunAction,
                        &act.title,
                        Some("↵"),
                        glyph(SystemGlyph::Actions),
                        act.destructive,
                        act.needs_confirm,
                        None,
                    ),
                    action_item(
                        ContextActionId::TogglePin,
                        if pinned { "Unpin" } else { "Pin to Top" },
                        Some("Ctrl+P"),
                        glyph(if pinned {
                            SystemGlyph::Unpin
                        } else {
                            SystemGlyph::Pin
                        }),
                        false,
                        false,
                        None,
                    ),
                    action_item(
                        ContextActionId::SetQuickKey,
                        "Set Quick Key / Alias…",
                        None,
                        glyph(SystemGlyph::Edit),
                        false,
                        false,
                        Some(InputPrompt {
                            title: format!("Quick Key for {}", act.title),
                            submit_label: "Save Alias",
                            action_id: ContextActionId::SetQuickKey,
                            target: Some(ContextTarget::Action(act.id.clone())),
                            fields: vec![InputFieldSpec {
                                label: "Quick Key (leave blank to clear)",
                                placeholder: "e.g. dm, lh, rh",
                                initial_value: act.quick_key.clone().unwrap_or_default(),
                                multiline: false,
                            }],
                        }),
                    ),
                ]
            }

            ContextTarget::SearchResult(_) => Vec::new(),
        }
    }

    fn normalize_target(&self, target: &ContextTarget) -> ContextTarget {
        match target {
            ContextTarget::SearchResult(kind) => match kind {
                SearchResultKind::App(i) => self
                    .apps
                    .get(*i)
                    .map(|a| ContextTarget::App(a.id.clone()))
                    .unwrap_or_else(|| target.clone()),
                SearchResultKind::File(i) => self
                    .files
                    .get(*i)
                    .and_then(|f| f.path.clone())
                    .map(ContextTarget::File)
                    .unwrap_or(ContextTarget::FileIndex(*i)),
                SearchResultKind::PathEntry(p) => ContextTarget::File(p.clone()),
                SearchResultKind::Action(i) => self
                    .actions
                    .get(*i)
                    .map(|a| ContextTarget::Action(a.id.clone()))
                    .unwrap_or_else(|| target.clone()),
                SearchResultKind::Clipboard(i) => self
                    .clipboard
                    .get(*i)
                    .map(|c| ContextTarget::Clipboard(c.id))
                    .unwrap_or_else(|| target.clone()),
                SearchResultKind::OpenWindow(hwnd) => ContextTarget::OpenWindow(*hwnd),
                SearchResultKind::Process(pid) => ContextTarget::Process(*pid),
                SearchResultKind::Snippet(id) => ContextTarget::Snippet(id.clone()),
                SearchResultKind::Quicklink { id, url, custom } => ContextTarget::Quicklink {
                    id: id.clone(),
                    url: url.clone(),
                    custom: *custom,
                },
                SearchResultKind::DirectUrl(url) | SearchResultKind::FallbackSearch { url } => {
                    ContextTarget::DirectUrl(url.clone())
                }
                SearchResultKind::Emoji { glyph, name } => ContextTarget::Emoji {
                    glyph: glyph.clone(),
                    name: name.clone(),
                },
                SearchResultKind::ShellCommand(cmd) => ContextTarget::ShellCommand(cmd.clone()),
                SearchResultKind::Calculator { expr, value } => {
                    if let Some(c) = calculator::evaluate(
                        expr,
                        self.latest_clipboard_text(),
                        &self.local_ips,
                        self.session_seed,
                    ) {
                        ContextTarget::Calculator(c)
                    } else {
                        ContextTarget::Calculator(CalcResult {
                            input_label: expr.clone(),
                            primary_value: value.clone(),
                            secondary_label: "Calculator".into(),
                            kind: CalcKind::Math,
                            color_rgb: None,
                            copy_variants: vec![
                                ("Copy Result", value.clone()),
                                ("Copy Expression & Result", format!("{expr} = {value}")),
                            ],
                        })
                    }
                }
                SearchResultKind::AskSiri(_) => target.clone(),
            },
            other => other.clone(),
        }
    }

    pub fn snippet_prompt(&self, existing: Option<&Snippet>) -> InputPrompt {
        InputPrompt {
            title: if existing.is_some() {
                "Edit Snippet".into()
            } else {
                "New Snippet".into()
            },
            submit_label: if existing.is_some() {
                "Save Snippet"
            } else {
                "Create Snippet"
            },
            action_id: if existing.is_some() {
                ContextActionId::EditSnippet
            } else {
                ContextActionId::NewSnippet
            },
            target: existing.map(|s| ContextTarget::Snippet(s.id.clone())),
            fields: vec![
                InputFieldSpec {
                    label: "Title",
                    placeholder: "e.g. Email Signature",
                    initial_value: existing.map(|s| s.title.clone()).unwrap_or_default(),
                    multiline: false,
                },
                InputFieldSpec {
                    label: "Keyword",
                    placeholder: "e.g. !sig",
                    initial_value: existing.map(|s| s.keyword.clone()).unwrap_or_default(),
                    multiline: false,
                },
                InputFieldSpec {
                    label: "Content ({date}, {time}, {datetime}, {clipboard}, {uuid})",
                    placeholder: "Snippet text…",
                    initial_value: existing.map(|s| s.content.clone()).unwrap_or_default(),
                    multiline: true,
                },
            ],
        }
    }

    pub fn quicklink_prompt(&self) -> InputPrompt {
        InputPrompt {
            title: "New Custom Quicklink".into(),
            submit_label: "Create Quicklink",
            action_id: ContextActionId::NewQuicklink,
            target: None,
            fields: vec![
                InputFieldSpec {
                    label: "Name",
                    placeholder: "e.g. Rust Docs",
                    initial_value: String::new(),
                    multiline: false,
                },
                InputFieldSpec {
                    label: "Keyword",
                    placeholder: "e.g. rdocs",
                    initial_value: String::new(),
                    multiline: false,
                },
                InputFieldSpec {
                    label: "URL Template (optional {query})",
                    placeholder: "https://docs.rs/releases/search?query={query}",
                    initial_value: String::new(),
                    multiline: false,
                },
            ],
        }
    }

    // -----------------------------------------------------------------------
    // Execution Engine (Primary, Secondary Ctrl+Enter, Context Actions & Forms)
    // -----------------------------------------------------------------------

    fn record_frecency(&mut self, item_id: &str, query: &str) {
        if self.demo || item_id.is_empty() {
            return;
        }
        let now = calculator::unix_now_secs();
        self.state.record_use(item_id, query, now);
        self.persist();
    }

    pub fn execute_result(&mut self, result: &SearchResult, query: &str) -> ExecOutcome {
        if !result.is_fallback {
            self.record_frecency(&result.item_id, query);
        }
        match &result.kind {
            SearchResultKind::Calculator { value, .. } => {
                if !self.demo {
                    let _ = Self::copy_text_to_clipboard(value);
                }
                ExecOutcome::Copied(value.clone())
            }
            SearchResultKind::App(i) => {
                if let Some(app) = self.apps.get(*i).cloned() {
                    self.execute_app(&app)
                } else {
                    ExecOutcome::Launched
                }
            }
            SearchResultKind::File(i) => {
                if let Some(file) = self.files.get(*i).cloned() {
                    self.execute_file(&file, false)
                } else {
                    ExecOutcome::Launched
                }
            }
            SearchResultKind::PathEntry(p) => {
                if p.is_dir() {
                    let mut s = p.to_string_lossy().to_string();
                    if !s.ends_with('\\') {
                        s.push('\\');
                    }
                    ExecOutcome::SetQuery(s)
                } else {
                    if !self.demo {
                        let _ = win_ops::open_path(&p.to_string_lossy());
                    }
                    ExecOutcome::Launched
                }
            }
            SearchResultKind::Action(i) => {
                if let Some(act) = self.actions.get(*i).cloned() {
                    self.execute_action(&act)
                } else {
                    ExecOutcome::Launched
                }
            }
            SearchResultKind::Clipboard(i) => {
                if let Some(id) = self.clipboard.get(*i).map(|c| c.id) {
                    self.execute_context_action(
                        &ContextTarget::Clipboard(id),
                        ContextActionId::PasteToActiveApp,
                        None,
                        query,
                    )
                } else {
                    ExecOutcome::Notice("Clipboard item unavailable".into())
                }
            }
            SearchResultKind::OpenWindow(hwnd) => self.execute_context_action(
                &ContextTarget::OpenWindow(*hwnd),
                ContextActionId::SwitchToWindow,
                None,
                query,
            ),
            SearchResultKind::Process(pid) => self.execute_context_action(
                &ContextTarget::Process(*pid),
                ContextActionId::FocusProcessWindow,
                None,
                query,
            ),
            SearchResultKind::Snippet(id) => self.execute_context_action(
                &ContextTarget::Snippet(id.clone()),
                ContextActionId::PasteSnippet,
                None,
                query,
            ),
            SearchResultKind::Quicklink { url, .. }
            | SearchResultKind::DirectUrl(url)
            | SearchResultKind::FallbackSearch { url } => {
                if self.demo {
                    ExecOutcome::Notice(format!("Opened {url}"))
                } else {
                    let _ = win_ops::open_url(url);
                    ExecOutcome::Launched
                }
            }
            SearchResultKind::Emoji { glyph, name } => self.execute_context_action(
                &ContextTarget::Emoji {
                    glyph: glyph.clone(),
                    name: name.clone(),
                },
                ContextActionId::PasteEmoji,
                None,
                query,
            ),
            SearchResultKind::ShellCommand(cmd) => self.execute_context_action(
                &ContextTarget::ShellCommand(cmd.clone()),
                ContextActionId::RunInTerminal,
                None,
                query,
            ),
            SearchResultKind::AskSiri(prompt) => ExecOutcome::AskSiri(prompt.clone()),
        }
    }

    /// Smart secondary action bound to `Ctrl+Enter`.
    pub fn execute_secondary_result(&mut self, result: &SearchResult, query: &str) -> ExecOutcome {
        let target = if let Some(calc) = &result.calc {
            ContextTarget::Calculator(calc.clone())
        } else {
            ContextTarget::SearchResult(result.kind.clone())
        };
        let action_id = match &result.kind {
            SearchResultKind::Calculator { .. } => ContextActionId::PasteCalcResult,
            SearchResultKind::Clipboard(_) => ContextActionId::CopyToClipboard,
            SearchResultKind::Snippet(_) => ContextActionId::CopySnippet,
            SearchResultKind::Emoji { .. } => ContextActionId::CopyEmoji,
            SearchResultKind::ShellCommand(_) => ContextActionId::RunAndCopyOutput,
            SearchResultKind::PathEntry(p) if p.is_dir() => ContextActionId::Open,
            SearchResultKind::File(_) | SearchResultKind::PathEntry(_) => {
                ContextActionId::RevealInExplorer
            }
            SearchResultKind::App(_) => ContextActionId::RevealInExplorer,
            SearchResultKind::Quicklink { .. } | SearchResultKind::DirectUrl(_) => {
                ContextActionId::CopyUrl
            }
            _ => return self.execute_result(result, query),
        };
        self.execute_context_action(&target, action_id, None, query)
    }

    pub fn submit_input_prompt(
        &mut self,
        prompt: &InputPrompt,
        values: Vec<String>,
        query: &str,
    ) -> ExecOutcome {
        if let Some(target) = &prompt.target {
            self.execute_context_action(target, prompt.action_id, Some(values), query)
        } else {
            match prompt.action_id {
                ContextActionId::NewSnippet => {
                    let title = values.first().cloned().unwrap_or_default();
                    let keyword = values.get(1).cloned().unwrap_or_default();
                    let content = values.get(2).cloned().unwrap_or_default();
                    if title.trim().is_empty() || content.is_empty() {
                        return ExecOutcome::Notice(
                            "Snippet title and content are required".into(),
                        );
                    }
                    let s = self.create_snippet(title, keyword, content);
                    ExecOutcome::Refresh(Some(format!("Created snippet \"{}\"", s.title)))
                }
                ContextActionId::NewQuicklink => {
                    let name = values.first().cloned().unwrap_or_default();
                    let keyword = values.get(1).cloned().unwrap_or_default();
                    let url = values.get(2).cloned().unwrap_or_default();
                    if name.trim().is_empty() || url.trim().is_empty() {
                        return ExecOutcome::Notice("Quicklink name and URL are required".into());
                    }
                    let q = self.create_quicklink(name, keyword, url);
                    ExecOutcome::Refresh(Some(format!("Created quicklink \"{}\"", q.name)))
                }
                _ => ExecOutcome::Refresh(None),
            }
        }
    }

    pub fn execute_context_action(
        &mut self,
        target: &ContextTarget,
        action_id: ContextActionId,
        input: Option<Vec<String>>,
        query: &str,
    ) -> ExecOutcome {
        let target = self.normalize_target(target);
        match (target, action_id) {
            // --- Apps ---
            (ContextTarget::App(id), ContextActionId::Open) => {
                self.record_frecency(&id, query);
                if let Some(app) = self.apps.iter().find(|a| a.id == id).cloned() {
                    self.execute_app(&app)
                } else {
                    ExecOutcome::Launched
                }
            }
            (ContextTarget::App(id), ContextActionId::RunAsAdmin) => {
                if let Some(app) = self.apps.iter().find(|a| a.id == id).cloned() {
                    if self.demo {
                        return ExecOutcome::Notice(format!("Run {} as Admin", app.name));
                    }
                    let p = app
                        .path
                        .as_ref()
                        .map(|p| p.to_string_lossy().to_string())
                        .unwrap_or_else(|| app.launch_target.clone());
                    let _ = win_ops::run_as_admin(&p);
                }
                ExecOutcome::Launched
            }
            (ContextTarget::App(id), ContextActionId::RevealInExplorer) => {
                if let Some(p) = self
                    .apps
                    .iter()
                    .find(|a| a.id == id)
                    .and_then(|a| a.path.clone())
                {
                    if !self.demo {
                        let _ = win_ops::reveal_in_explorer(&p.to_string_lossy());
                    }
                    return ExecOutcome::Launched;
                }
                ExecOutcome::Notice("No filesystem path for this app".into())
            }
            (ContextTarget::App(id), ContextActionId::OpenTerminalHere) => {
                if let Some(p) = self
                    .apps
                    .iter()
                    .find(|a| a.id == id)
                    .and_then(|a| a.path.clone())
                {
                    let dir = p.parent().unwrap_or(p.as_path());
                    if !self.demo {
                        let _ = win_ops::open_terminal_at(dir);
                    }
                    return ExecOutcome::Launched;
                }
                ExecOutcome::Notice("No folder path for this app".into())
            }
            (ContextTarget::App(id), ContextActionId::CopyPath) => {
                if let Some(app) = self.apps.iter().find(|a| a.id == id) {
                    let s = app
                        .path
                        .as_ref()
                        .map(|p| p.to_string_lossy().to_string())
                        .unwrap_or_else(|| app.launch_target.clone());
                    if !self.demo {
                        let _ = Self::copy_text_to_clipboard(&s);
                    }
                    return ExecOutcome::Copied(s);
                }
                ExecOutcome::Notice("Path unavailable".into())
            }
            (ContextTarget::App(id), ContextActionId::TogglePin) => {
                let pinned = self.toggle_pin(&id);
                ExecOutcome::Refresh(Some(if pinned { "Pinned" } else { "Unpinned" }.into()))
            }
            (ContextTarget::App(id), ContextActionId::SetQuickKey) => {
                let key = input.and_then(|v| v.into_iter().next()).unwrap_or_default();
                let cleared = key.trim().is_empty();
                self.set_quick_key(&id, key);
                ExecOutcome::Refresh(Some(if cleared {
                    "Cleared quick key".into()
                } else {
                    "Saved quick key".into()
                }))
            }

            // --- Files & Folders ---
            (ContextTarget::File(path), ContextActionId::BrowseFolder) => {
                let mut s = path.to_string_lossy().to_string();
                if !s.ends_with('\\') {
                    s.push('\\');
                }
                ExecOutcome::SetQuery(s)
            }
            (ContextTarget::File(path), ContextActionId::Open) => {
                if !self.demo {
                    let _ = win_ops::open_path(&path.to_string_lossy());
                }
                ExecOutcome::Launched
            }
            (ContextTarget::File(path), ContextActionId::RevealInExplorer) => {
                if !self.demo {
                    let _ = win_ops::reveal_in_explorer(&path.to_string_lossy());
                }
                ExecOutcome::Launched
            }
            (ContextTarget::File(path), ContextActionId::OpenWith) => {
                if !self.demo {
                    let _ = win_ops::open_with_dialog(&path.to_string_lossy());
                }
                ExecOutcome::Launched
            }
            (ContextTarget::File(path), ContextActionId::OpenTerminalHere) => {
                let dir = if path.is_dir() {
                    path.as_path()
                } else {
                    path.parent().unwrap_or(path.as_path())
                };
                if !self.demo {
                    let _ = win_ops::open_terminal_at(dir);
                }
                ExecOutcome::Launched
            }
            (ContextTarget::File(path), ContextActionId::CopyFile) => {
                if !self.demo {
                    let _ = win_ops::copy_file_to_clipboard(&path);
                }
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("File")
                    .to_string();
                ExecOutcome::Copied(format!("File: {name}"))
            }
            (ContextTarget::File(path), ContextActionId::CopyPath) => {
                let s = path.to_string_lossy().to_string();
                if !self.demo {
                    let _ = Self::copy_text_to_clipboard(&s);
                }
                ExecOutcome::Copied(s)
            }
            (ContextTarget::File(path), ContextActionId::CopyFileContents) => {
                if let Some(text) = win_ops::read_file_text_preview(&path, 256 * 1024) {
                    if !self.demo {
                        let _ = Self::copy_text_to_clipboard(&text);
                    }
                    ExecOutcome::Copied("File contents".into())
                } else {
                    ExecOutcome::Notice("Could not read file as UTF-8 text".into())
                }
            }
            (ContextTarget::File(path), ContextActionId::RenameFile) => {
                let new_name = input.and_then(|v| v.into_iter().next()).unwrap_or_default();
                if new_name.trim().is_empty() {
                    return ExecOutcome::Notice("Filename cannot be empty".into());
                }
                if self.demo {
                    return ExecOutcome::Refresh(Some(format!("Renamed to {new_name}")));
                }
                match win_ops::rename_file(&path, new_name.trim()) {
                    Ok(new_path) => {
                        if let Some(f) = self
                            .files
                            .iter_mut()
                            .find(|f| f.path.as_deref() == Some(path.as_path()))
                        {
                            f.name = new_name.trim().to_string();
                            f.path = Some(new_path);
                        }
                        ExecOutcome::Refresh(Some(format!("Renamed to {}", new_name.trim())))
                    }
                    Err(e) => ExecOutcome::Notice(format!("Rename failed: {e}")),
                }
            }
            (ContextTarget::File(path), ContextActionId::MoveToRecycleBin) => {
                if self.demo {
                    return ExecOutcome::Refresh(Some("Moved to Recycle Bin".into()));
                }
                match win_ops::trash_file(&path) {
                    Ok(()) => {
                        self.files
                            .retain(|f| f.path.as_deref() != Some(path.as_path()));
                        ExecOutcome::Refresh(Some("Moved to Recycle Bin".into()))
                    }
                    Err(e) => ExecOutcome::Notice(format!("Delete failed: {e}")),
                }
            }
            (ContextTarget::File(path), ContextActionId::TogglePin) => {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let id = self
                    .files
                    .iter()
                    .find(|f| f.path.as_deref() == Some(path.as_path()))
                    .map(|f| f.id.clone())
                    .unwrap_or_else(|| format!("file:{name}"));
                let pinned = self.toggle_pin(&id);
                ExecOutcome::Refresh(Some(if pinned { "Pinned" } else { "Unpinned" }.into()))
            }
            (ContextTarget::FileIndex(idx), action) => {
                if let Some(file) = self.files.get(idx).cloned() {
                    match action {
                        ContextActionId::Open => self.execute_file(&file, false),
                        ContextActionId::TogglePin => {
                            let pinned = self.toggle_pin(&file.id);
                            ExecOutcome::Refresh(Some(
                                if pinned { "Pinned" } else { "Unpinned" }.into(),
                            ))
                        }
                        _ => ExecOutcome::Notice("Unavailable in preview mode".into()),
                    }
                } else {
                    ExecOutcome::Refresh(None)
                }
            }

            // --- Clipboard ---
            (ContextTarget::Clipboard(id), ContextActionId::PasteToActiveApp)
            | (ContextTarget::Clipboard(id), ContextActionId::PastePlainText) => {
                let Some(item) = self.clipboard_by_id(id).cloned() else {
                    return ExecOutcome::Notice("Clipboard item not found".into());
                };
                if self.demo {
                    return ExecOutcome::Pasted(item.title);
                }
                let target_hwnd = previous_foreground_hwnd();
                if !item.copy_text.is_empty() {
                    let _ = win_ops::paste_text_to_window(target_hwnd, &item.copy_text);
                } else if let Some((w, h, rgba)) = item.preview_rgba {
                    let _ = win_ops::paste_image_to_window(target_hwnd, w, h, &rgba);
                } else {
                    let _ = win_ops::paste_clipboard_to_window(target_hwnd);
                }
                ExecOutcome::Pasted(item.title)
            }
            (ContextTarget::Clipboard(id), ContextActionId::CopyToClipboard) => {
                if let Some(title) = self.copy_clipboard_item(id) {
                    ExecOutcome::Copied(title)
                } else {
                    ExecOutcome::Notice("Clipboard item not found".into())
                }
            }
            (ContextTarget::Clipboard(id), ContextActionId::OpenUrl) => {
                if let Some(item) = self.clipboard_by_id(id) {
                    let url = item.copy_text.trim().to_string();
                    if !self.demo {
                        let _ = win_ops::open_url(&url);
                    }
                    return ExecOutcome::Launched;
                }
                ExecOutcome::Notice("URL unavailable".into())
            }
            (ContextTarget::Clipboard(id), ContextActionId::CopyColorHex)
            | (ContextTarget::Clipboard(id), ContextActionId::CopyColorRgb)
            | (ContextTarget::Clipboard(id), ContextActionId::CopyColorHsl) => {
                if let Some(ClipboardKind::Color(rgb)) = self.clipboard_by_id(id).map(|c| c.kind) {
                    let p = calculator::format_color_preview(rgb);
                    let val = match action_id {
                        ContextActionId::CopyColorHex => p.hex,
                        ContextActionId::CopyColorRgb => p.rgb_str,
                        _ => p.hsl_str,
                    };
                    if !self.demo {
                        let _ = Self::copy_text_to_clipboard(&val);
                    }
                    return ExecOutcome::Copied(val);
                }
                ExecOutcome::Notice("Not a color item".into())
            }
            (ContextTarget::Clipboard(id), ContextActionId::SaveImageToDesktop) => {
                if let Some((w, h, rgba)) = self
                    .clipboard_by_id(id)
                    .and_then(|c| c.preview_rgba.clone())
                {
                    if self.demo {
                        return ExecOutcome::Notice("Saved image to Desktop".into());
                    }
                    match win_ops::save_rgba_png_to_desktop(w, h, &rgba, "spotlight_clipboard") {
                        Ok(p) => ExecOutcome::Notice(format!("Saved to {}", p.display())),
                        Err(e) => ExecOutcome::Notice(format!("Save failed: {e}")),
                    }
                } else {
                    ExecOutcome::Notice("Image pixels unavailable".into())
                }
            }
            (ContextTarget::Clipboard(id), ContextActionId::TogglePin) => {
                let pinned = self.toggle_clipboard_pin(id).unwrap_or(false);
                ExecOutcome::Refresh(Some(if pinned { "Pinned" } else { "Unpinned" }.into()))
            }
            (ContextTarget::Clipboard(id), ContextActionId::DeleteClipboardItem) => {
                self.delete_clipboard_item(id);
                ExecOutcome::Refresh(Some("Deleted clipboard item".into()))
            }
            (ContextTarget::Clipboard(_), ContextActionId::ClearUnpinnedClipboard) => {
                let n = self.clear_unpinned_clipboard();
                ExecOutcome::Refresh(Some(format!("Cleared {n} unpinned items")))
            }

            // --- Calculator ---
            (ContextTarget::Calculator(calc), ContextActionId::CopyCalcVariant(idx)) => {
                let val = calc
                    .copy_variants
                    .get(idx)
                    .map(|(_, v)| v.clone())
                    .unwrap_or(calc.primary_value);
                if !self.demo {
                    let _ = Self::copy_text_to_clipboard(&val);
                }
                ExecOutcome::Copied(val)
            }
            (ContextTarget::Calculator(calc), ContextActionId::PasteCalcResult) => {
                if !self.demo {
                    let _ = win_ops::paste_text_to_window(
                        previous_foreground_hwnd(),
                        &calc.primary_value,
                    );
                }
                ExecOutcome::Pasted(calc.primary_value)
            }
            (ContextTarget::Calculator(_), ContextActionId::RegenerateCalc) => {
                self.session_seed = calculator::fresh_entropy_seed();
                ExecOutcome::Refresh(Some("Regenerated".into()))
            }

            // --- Open Windows ---
            (ContextTarget::OpenWindow(hwnd), ContextActionId::SwitchToWindow) => {
                if !self.demo {
                    let _ = win_ops::focus_window(hwnd);
                }
                ExecOutcome::Launched
            }
            (ContextTarget::OpenWindow(hwnd), ContextActionId::WindowLayout(layout)) => {
                if self.demo {
                    return ExecOutcome::Notice(layout.toast_label().into());
                }
                match window_mgmt::apply_layout(hwnd, layout) {
                    Ok(msg) => ExecOutcome::Notice(msg),
                    Err(err) => ExecOutcome::Notice(err),
                }
            }
            (ContextTarget::OpenWindow(hwnd), ContextActionId::CloseWindow) => {
                if !self.demo {
                    let _ = win_ops::close_window(hwnd);
                    self.open_windows.retain(|w| w.hwnd != hwnd);
                }
                ExecOutcome::Refresh(Some("Closed window".into()))
            }

            // --- Running Processes ---
            (ContextTarget::Process(pid), ContextActionId::FocusProcessWindow) => {
                if let Some(hwnd) = self
                    .processes
                    .iter()
                    .find(|p| p.pids.contains(&pid))
                    .and_then(|p| p.window_hwnd)
                {
                    if !self.demo {
                        let _ = win_ops::focus_window(hwnd);
                    }
                    return ExecOutcome::Launched;
                }
                ExecOutcome::Notice("Process has no visible window".into())
            }
            (ContextTarget::Process(pid), ContextActionId::CopyPath) => {
                if let Some(p) = self
                    .processes
                    .iter()
                    .find(|p| p.pids.contains(&pid))
                    .and_then(|p| p.exe_path.clone())
                {
                    let s = p.to_string_lossy().to_string();
                    if !self.demo {
                        let _ = Self::copy_text_to_clipboard(&s);
                    }
                    return ExecOutcome::Copied(s);
                }
                ExecOutcome::Notice("Process path unavailable".into())
            }
            (ContextTarget::Process(pid), ContextActionId::RevealInExplorer) => {
                if let Some(p) = self
                    .processes
                    .iter()
                    .find(|p| p.pids.contains(&pid))
                    .and_then(|p| p.exe_path.clone())
                {
                    if !self.demo {
                        let _ = win_ops::reveal_in_explorer(&p.to_string_lossy());
                    }
                    return ExecOutcome::Launched;
                }
                ExecOutcome::Notice("Process path unavailable".into())
            }
            (ContextTarget::Process(pid), ContextActionId::EndProcess) => {
                if self.demo {
                    return ExecOutcome::Refresh(Some("Ended process".into()));
                }
                let pids = self
                    .processes
                    .iter()
                    .find(|p| p.pids.contains(&pid))
                    .map(|p| p.pids.clone())
                    .unwrap_or_else(|| vec![pid]);
                match win_ops::terminate_process_group(&pids) {
                    Ok(n) => {
                        self.processes.retain(|p| !p.pids.contains(&pid));
                        ExecOutcome::Refresh(Some(format!("Terminated {n} process(es)")))
                    }
                    Err(e) => ExecOutcome::Notice(format!("Failed: {e}")),
                }
            }

            // --- Snippets ---
            (ContextTarget::Snippet(id), ContextActionId::PasteSnippet) => {
                self.record_frecency(&id, query);
                let Some(snip) = self.snippets.iter().find(|s| s.id == id).cloned() else {
                    return ExecOutcome::Notice("Snippet not found".into());
                };
                let expanded =
                    snippets::expand_snippet(&snip.content, self.latest_clipboard_text());
                if !self.demo {
                    let _ = win_ops::paste_text_to_window(previous_foreground_hwnd(), &expanded);
                }
                ExecOutcome::Pasted(snip.title)
            }
            (ContextTarget::Snippet(id), ContextActionId::CopySnippet) => {
                self.record_frecency(&id, query);
                let Some(snip) = self.snippets.iter().find(|s| s.id == id).cloned() else {
                    return ExecOutcome::Notice("Snippet not found".into());
                };
                let expanded =
                    snippets::expand_snippet(&snip.content, self.latest_clipboard_text());
                if !self.demo {
                    let _ = Self::copy_text_to_clipboard(&expanded);
                }
                ExecOutcome::Copied(snip.title)
            }
            (ContextTarget::Snippet(id), ContextActionId::EditSnippet) => {
                if let Some(vals) = input {
                    let title = vals.first().cloned().unwrap_or_default();
                    let keyword = vals.get(1).cloned().unwrap_or_default();
                    let content = vals.get(2).cloned().unwrap_or_default();
                    if self.update_snippet(&id, title, keyword, content) {
                        ExecOutcome::Refresh(Some("Updated snippet".into()))
                    } else {
                        ExecOutcome::Notice("Snippet not found".into())
                    }
                } else if let Some(snip) = self.snippets.iter().find(|s| s.id == id) {
                    ExecOutcome::PromptInput(self.snippet_prompt(Some(snip)))
                } else {
                    ExecOutcome::Refresh(None)
                }
            }
            (ContextTarget::Snippet(_), ContextActionId::NewSnippet) => {
                if let Some(vals) = input {
                    let prompt = self.snippet_prompt(None);
                    self.submit_input_prompt(&prompt, vals, query)
                } else {
                    ExecOutcome::PromptInput(self.snippet_prompt(None))
                }
            }
            (ContextTarget::Snippet(id), ContextActionId::DeleteSnippet) => {
                self.delete_snippet(&id);
                ExecOutcome::Refresh(Some("Deleted snippet".into()))
            }
            (ContextTarget::Snippet(id), ContextActionId::TogglePin) => {
                let pinned = self.toggle_pin(&id);
                ExecOutcome::Refresh(Some(if pinned { "Pinned" } else { "Unpinned" }.into()))
            }

            // --- Quicklinks & Direct URLs ---
            (ContextTarget::Quicklink { id, url, .. }, ContextActionId::Open) => {
                self.record_frecency(&id, query);
                if !self.demo {
                    let _ = win_ops::open_url(&url);
                }
                ExecOutcome::Launched
            }
            (ContextTarget::Quicklink { url, .. }, ContextActionId::CopyUrl)
            | (ContextTarget::DirectUrl(url), ContextActionId::CopyUrl) => {
                if !self.demo {
                    let _ = Self::copy_text_to_clipboard(&url);
                }
                ExecOutcome::Copied(url)
            }
            (ContextTarget::DirectUrl(url), ContextActionId::Open) => {
                if !self.demo {
                    let _ = win_ops::open_url(&url);
                }
                ExecOutcome::Launched
            }
            (ContextTarget::Quicklink { id, .. }, ContextActionId::TogglePin) => {
                let pinned = self.toggle_pin(&id);
                ExecOutcome::Refresh(Some(if pinned { "Pinned" } else { "Unpinned" }.into()))
            }
            (ContextTarget::Quicklink { .. }, ContextActionId::NewQuicklink) => {
                if let Some(vals) = input {
                    let prompt = self.quicklink_prompt();
                    self.submit_input_prompt(&prompt, vals, query)
                } else {
                    ExecOutcome::PromptInput(self.quicklink_prompt())
                }
            }
            (ContextTarget::Quicklink { id, .. }, ContextActionId::DeleteQuicklink) => {
                if self.delete_quicklink(&id) {
                    ExecOutcome::Refresh(Some("Deleted quicklink".into()))
                } else {
                    ExecOutcome::Notice("Built-in quicklinks cannot be deleted".into())
                }
            }

            // --- Emoji ---
            (ContextTarget::Emoji { glyph, .. }, ContextActionId::PasteEmoji) => {
                self.state.record_recent_emoji(&glyph);
                self.persist();
                if !self.demo {
                    let _ = win_ops::paste_text_to_window(previous_foreground_hwnd(), &glyph);
                }
                ExecOutcome::Pasted(glyph)
            }
            (ContextTarget::Emoji { glyph, .. }, ContextActionId::CopyEmoji) => {
                self.state.record_recent_emoji(&glyph);
                self.persist();
                if !self.demo {
                    let _ = Self::copy_text_to_clipboard(&glyph);
                }
                ExecOutcome::Copied(glyph)
            }

            // --- Shell Commands ---
            (ContextTarget::ShellCommand(cmd), ContextActionId::RunInTerminal) => {
                if !self.demo {
                    let _ = win_ops::run_shell_command(&cmd, true);
                }
                ExecOutcome::Launched
            }
            (ContextTarget::ShellCommand(cmd), ContextActionId::RunAndCopyOutput) => {
                if self.demo {
                    return ExecOutcome::Copied(format!("Output of `{cmd}`"));
                }
                match win_ops::run_shell_command(&cmd, false) {
                    Ok(Some(out)) => {
                        let text = if out.combined.is_empty() {
                            format!("(exit code {})", out.exit_code)
                        } else {
                            out.combined
                        };
                        let _ = Self::copy_text_to_clipboard(&text);
                        let first = text.lines().next().unwrap_or(&text);
                        ExecOutcome::Copied(first.chars().take(48).collect())
                    }
                    Ok(None) => ExecOutcome::Notice("Command finished".into()),
                    Err(e) => ExecOutcome::Notice(format!("Command failed: {e}")),
                }
            }

            // --- Actions ---
            (ContextTarget::Action(id), ContextActionId::RunAction) => {
                self.record_frecency(&id, query);
                if let Some(act) = self.actions.iter().find(|a| a.id == id).cloned() {
                    self.execute_action(&act)
                } else {
                    ExecOutcome::Launched
                }
            }
            (ContextTarget::Action(id), ContextActionId::TogglePin) => {
                let pinned = self.toggle_pin(&id);
                ExecOutcome::Refresh(Some(if pinned { "Pinned" } else { "Unpinned" }.into()))
            }
            (ContextTarget::Action(id), ContextActionId::SetQuickKey) => {
                let key = input.and_then(|v| v.into_iter().next()).unwrap_or_default();
                let cleared = key.trim().is_empty();
                self.set_quick_key(&id, key);
                ExecOutcome::Refresh(Some(if cleared {
                    "Cleared quick key".into()
                } else {
                    "Saved quick key".into()
                }))
            }
            _ => ExecOutcome::Refresh(None),
        }
    }

    pub fn execute_app(&self, app: &AppEntry) -> ExecOutcome {
        if self.demo {
            return ExecOutcome::Notice(format!("Opened {}", app.name));
        }
        if let Some(aumid) = &app.aumid {
            let _ = win_ops::open_aumid(aumid);
            return ExecOutcome::Launched;
        }
        if let Some(path) = &app.path {
            let _ = win_ops::open_path(&path.to_string_lossy());
            return ExecOutcome::Launched;
        }
        if !app.launch_target.is_empty() {
            let _ = win_ops::open_path(&app.launch_target);
            return ExecOutcome::Launched;
        }
        let target = match app.icon {
            AppIcon::Settings => "ms-settings:",
            AppIcon::Store => "ms-windows-store:",
            AppIcon::Calculator => "calc.exe",
            AppIcon::Terminal => "wt.exe",
            AppIcon::Notes => "notepad.exe",
            AppIcon::Finder => "explorer.exe",
            AppIcon::Clock => "ms-clock:",
            AppIcon::Photos => "ms-photos:",
            AppIcon::Browser => "https://www.google.com",
            AppIcon::TaskManager => "taskmgr.exe",
            _ => return ExecOutcome::Notice(format!("Opened {}", app.name)),
        };
        let _ = win_ops::open_path(target);
        ExecOutcome::Launched
    }

    pub fn execute_file(&self, file: &FileEntry, reveal_in_folder: bool) -> ExecOutcome {
        if self.demo {
            return ExecOutcome::Notice(format!("Opened {}", file.name));
        }
        if let Some(path) = &file.path {
            let p = path.to_string_lossy();
            if reveal_in_folder {
                let _ = win_ops::reveal_in_explorer(&p);
            } else {
                let _ = win_ops::open_path(&p);
            }
        }
        ExecOutcome::Launched
    }

    pub fn execute_action(&mut self, action: &ActionEntry) -> ExecOutcome {
        match action.target {
            ActionTarget::Shell(cmd) => ExecOutcome::Shell(cmd),
            ActionTarget::WindowLayout(layout) => {
                if self.demo {
                    ExecOutcome::Notice(layout.toast_label().into())
                } else {
                    match window_mgmt::apply_layout_to_previous(layout) {
                        Ok(msg) => ExecOutcome::Notice(msg),
                        Err(err) => ExecOutcome::Notice(err),
                    }
                }
            }
            ActionTarget::Media(key) => {
                if self.demo {
                    ExecOutcome::Notice(action.title.clone())
                } else {
                    let _ = win_ops::media_key(key);
                    ExecOutcome::Notice(action.title.clone())
                }
            }
            ActionTarget::Power(power) => {
                if self.demo {
                    ExecOutcome::Notice(format!("{} (preview)", action.title))
                } else {
                    let _ = win_ops::power_action(power);
                    ExecOutcome::Launched
                }
            }
            ActionTarget::Uri(uri) => {
                if self.demo {
                    ExecOutcome::Notice(action.title.clone())
                } else {
                    let _ = win_ops::open_url(uri);
                    ExecOutcome::Launched
                }
            }
            ActionTarget::Command(exe, args) => {
                if self.demo {
                    ExecOutcome::Notice(action.title.clone())
                } else if args.is_empty() {
                    let _ = win_ops::open_path(exe);
                    ExecOutcome::Launched
                } else {
                    let _ = win_ops::run_shell_command(&format!("{exe} {args}"), false);
                    ExecOutcome::Launched
                }
            }
            ActionTarget::EmptyRecycleBin => {
                if self.demo {
                    ExecOutcome::Notice("Emptied Recycle Bin".into())
                } else {
                    match win_ops::empty_recycle_bin() {
                        Ok(()) => ExecOutcome::Notice("Emptied Recycle Bin".into()),
                        Err(e) => ExecOutcome::Notice(format!("Recycle Bin: {e}")),
                    }
                }
            }
            ActionTarget::RestartExplorer => {
                if self.demo {
                    ExecOutcome::Notice("Restarted Explorer".into())
                } else {
                    let _ = win_ops::restart_explorer();
                    ExecOutcome::Notice("Restarting Windows Explorer…".into())
                }
            }
            ActionTarget::OpenSubview(sub) => {
                if matches!(
                    sub,
                    SpotlightSubview::OpenWindows | SpotlightSubview::RunningProcesses
                ) {
                    self.trigger_live_refresh();
                }
                ExecOutcome::OpenSubview(sub)
            }
            ActionTarget::PromptNewSnippet => ExecOutcome::PromptInput(self.snippet_prompt(None)),
            ActionTarget::PromptNewQuicklink => ExecOutcome::PromptInput(self.quicklink_prompt()),
            ActionTarget::ClearUnpinnedClipboard => {
                let n = self.clear_unpinned_clipboard();
                ExecOutcome::Refresh(Some(format!("Cleared {n} unpinned items")))
            }
            ActionTarget::RefreshIndexes => {
                self.trigger_full_rescan();
                ExecOutcome::Refresh(Some("Refreshing apps & files…".into()))
            }
        }
    }

    // -----------------------------------------------------------------------
    // Preview / Inspector Data (`ItemPreview`)
    // -----------------------------------------------------------------------

    #[allow(dead_code)]
    pub fn preview_for_search_result(&self, res: &SearchResult) -> Option<ItemPreview> {
        if let Some(calc) = &res.calc {
            return self.preview_for(&ContextTarget::Calculator(calc.clone()));
        }
        self.preview_for(&ContextTarget::SearchResult(res.kind.clone()))
    }

    pub fn preview_for_file(&self, file: &FileEntry) -> ItemPreview {
        if let Some(path) = &file.path {
            return self.build_path_preview(path, &file.id);
        }
        ItemPreview {
            title: file.name.clone(),
            subtitle: format!("{} · {}", file.parent_label, file.modified_label),
            kind: PreviewKind::File,
            icon_key: file.icon_key.clone(),
            metadata: vec![
                ("Kind", file.kind.label().into()),
                ("Location", file.parent_label.clone()),
                ("Modified", file.modified_label.clone()),
            ],
            text_body: None,
            is_code: file.kind == FileKind::Code,
            color_rgb: None,
            color_chips: Vec::new(),
            clip_id: None,
            file_path: None,
            is_pinned: self.is_pinned(&file.id),
            placeholders: Vec::new(),
        }
    }

    pub fn preview_for_clipboard(&self, item: &ClipboardItem) -> ItemPreview {
        let mut metadata = vec![
            ("Source", item.source_app.clone()),
            ("Copied", item.timestamp_label.clone()),
        ];
        let (icon_key, color_rgb, color_chips, text_body) = match item.kind {
            ClipboardKind::Color(rgb) => {
                let p = calculator::format_color_preview(rgb);
                metadata.push(("Type", "Color".into()));
                (
                    IconKey::Color(rgb),
                    Some(rgb),
                    vec![("HEX", p.hex), ("RGB", p.rgb_str), ("HSL", p.hsl_str)],
                    None,
                )
            }
            ClipboardKind::Image { width, height } => {
                metadata.push(("Type", "Image".into()));
                metadata.push(("Dimensions", format!("{width} × {height} px")));
                (IconKey::Glyph(SystemGlyph::Photos), None, Vec::new(), None)
            }
            ClipboardKind::Url => {
                metadata.push(("Type", "Link".into()));
                metadata.push((
                    "Length",
                    format!("{} chars", item.copy_text.chars().count()),
                ));
                (
                    IconKey::Glyph(SystemGlyph::Link),
                    None,
                    Vec::new(),
                    Some(item.copy_text.clone()),
                )
            }
            ClipboardKind::Text => {
                let lines = item.copy_text.lines().count().max(1);
                let chars = item.copy_text.chars().count();
                metadata.push(("Type", "Text".into()));
                metadata.push(("Size", format!("{chars} chars · {lines} lines")));
                (
                    IconKey::Glyph(SystemGlyph::Clipboard),
                    None,
                    Vec::new(),
                    Some(item.copy_text.clone()),
                )
            }
        };

        ItemPreview {
            title: item.title.clone(),
            subtitle: item.subtitle.clone(),
            kind: PreviewKind::Clipboard,
            icon_key,
            metadata,
            text_body,
            is_code: false,
            color_rgb,
            color_chips,
            clip_id: Some(item.id),
            file_path: None,
            is_pinned: item.pinned,
            placeholders: Vec::new(),
        }
    }

    pub fn preview_for(&self, target: &ContextTarget) -> Option<ItemPreview> {
        let target = self.normalize_target(target);
        match target {
            ContextTarget::File(path) => {
                let id = self
                    .files
                    .iter()
                    .find(|f| f.path.as_deref() == Some(path.as_path()))
                    .map(|f| f.id.clone())
                    .unwrap_or_default();
                Some(self.build_path_preview(&path, &id))
            }
            ContextTarget::FileIndex(idx) => self.files.get(idx).map(|f| self.preview_for_file(f)),
            ContextTarget::Clipboard(id) => self
                .clipboard_by_id(id)
                .map(|c| self.preview_for_clipboard(c)),
            ContextTarget::Snippet(id) => {
                let snip = self.snippets.iter().find(|s| s.id == id)?;
                let ph = snippets::placeholders_in(&snip.content);
                let mut meta = Vec::new();
                if !snip.keyword.is_empty() {
                    meta.push(("Keyword", snip.keyword.clone()));
                }
                meta.push(("Length", format!("{} chars", snip.content.chars().count())));
                Some(ItemPreview {
                    title: snip.title.clone(),
                    subtitle: "Snippet".into(),
                    kind: PreviewKind::Snippet,
                    icon_key: IconKey::Glyph(SystemGlyph::Snippet),
                    metadata: meta,
                    text_body: Some(snip.content.clone()),
                    is_code: false,
                    color_rgb: None,
                    color_chips: Vec::new(),
                    clip_id: None,
                    file_path: None,
                    is_pinned: self.is_pinned(&snip.id),
                    placeholders: ph,
                })
            }
            ContextTarget::App(id) => {
                let app = self.apps.iter().find(|a| a.id == id)?;
                let mut meta = vec![("Category", app.category.clone())];
                if let Some(qk) = &app.quick_key {
                    meta.push(("Quick Key", qk.clone()));
                }
                if let Some(p) = &app.path {
                    meta.push(("Path", p.to_string_lossy().to_string()));
                } else if let Some(aumid) = &app.aumid {
                    meta.push(("App ID", aumid.clone()));
                }
                Some(ItemPreview {
                    title: app.name.clone(),
                    subtitle: app.subtitle.clone(),
                    kind: PreviewKind::App,
                    icon_key: app.icon_key.clone(),
                    metadata: meta,
                    text_body: None,
                    is_code: false,
                    color_rgb: None,
                    color_chips: Vec::new(),
                    clip_id: None,
                    file_path: app.path.clone(),
                    is_pinned: self.is_pinned(&app.id),
                    placeholders: Vec::new(),
                })
            }
            ContextTarget::OpenWindow(hwnd) => {
                let w = self.open_windows.iter().find(|w| w.hwnd == hwnd)?;
                let mut meta = vec![
                    ("Process", w.process_name.clone()),
                    ("PID", w.pid.to_string()),
                    (
                        "State",
                        if w.is_minimized {
                            "Minimized"
                        } else {
                            "Visible"
                        }
                        .into(),
                    ),
                ];
                if let Some(p) = &w.exe_path {
                    meta.push(("Executable", p.to_string_lossy().to_string()));
                }
                let icon_key = match &w.exe_path {
                    Some(p) => IconKey::AppPath {
                        path: p.clone(),
                        fallback: SystemGlyph::OpenWindows,
                    },
                    None => IconKey::Glyph(SystemGlyph::OpenWindows),
                };
                Some(ItemPreview {
                    title: w.title.clone(),
                    subtitle: w.process_name.clone(),
                    kind: PreviewKind::Window,
                    icon_key,
                    metadata: meta,
                    text_body: None,
                    is_code: false,
                    color_rgb: None,
                    color_chips: Vec::new(),
                    clip_id: None,
                    file_path: w.exe_path.clone(),
                    is_pinned: false,
                    placeholders: Vec::new(),
                })
            }
            ContextTarget::Process(pid) => {
                let p = self.processes.iter().find(|p| p.pids.contains(&pid))?;
                let mut meta = vec![
                    ("Process", p.name.clone()),
                    ("Instances", p.pids.len().to_string()),
                    ("Memory", format_bytes(p.memory_bytes)),
                ];
                if let Some(path) = &p.exe_path {
                    meta.push(("Path", path.to_string_lossy().to_string()));
                }
                let icon_key = match &p.exe_path {
                    Some(path) => IconKey::AppPath {
                        path: path.clone(),
                        fallback: SystemGlyph::Processes,
                    },
                    None => IconKey::Glyph(SystemGlyph::Processes),
                };
                Some(ItemPreview {
                    title: p.display_name.clone(),
                    subtitle: format!("{} · {}", p.name, format_bytes(p.memory_bytes)),
                    kind: PreviewKind::Process,
                    icon_key,
                    metadata: meta,
                    text_body: None,
                    is_code: false,
                    color_rgb: None,
                    color_chips: Vec::new(),
                    clip_id: None,
                    file_path: p.exe_path.clone(),
                    is_pinned: false,
                    placeholders: Vec::new(),
                })
            }
            ContextTarget::Quicklink { id, url, custom } => {
                let ql = self.quicklinks.iter().find(|q| q.id == id);
                let title = ql
                    .map(|q| q.name.clone())
                    .unwrap_or_else(|| "Quicklink".into());
                let mut meta = vec![
                    ("URL", url.clone()),
                    ("Type", if custom { "Custom" } else { "Built-in" }.into()),
                ];
                if let Some(q) = ql
                    && !q.keyword.is_empty()
                {
                    meta.push(("Bang", q.keyword.clone()));
                }
                Some(ItemPreview {
                    title,
                    subtitle: url,
                    kind: PreviewKind::Quicklink,
                    icon_key: IconKey::Glyph(SystemGlyph::Quicklink),
                    metadata: meta,
                    text_body: None,
                    is_code: false,
                    color_rgb: None,
                    color_chips: Vec::new(),
                    clip_id: None,
                    file_path: None,
                    is_pinned: self.is_pinned(&id),
                    placeholders: Vec::new(),
                })
            }
            ContextTarget::Calculator(calc) => {
                let color_chips = if let Some(rgb) = calc.color_rgb {
                    let p = calculator::format_color_preview(rgb);
                    vec![("HEX", p.hex), ("RGB", p.rgb_str), ("HSL", p.hsl_str)]
                } else {
                    Vec::new()
                };
                let icon_key = match calc.color_rgb {
                    Some(rgb) => IconKey::Color(rgb),
                    None => IconKey::SystemApp(AppIcon::Calculator),
                };
                Some(ItemPreview {
                    title: calc.primary_value.clone(),
                    subtitle: calc.secondary_label.clone(),
                    kind: PreviewKind::Calculator,
                    icon_key,
                    metadata: vec![
                        ("Input", calc.input_label.clone()),
                        ("Category", calc.kind.label().into()),
                    ],
                    text_body: (calc.primary_value.lines().count() > 1)
                        .then_some(calc.primary_value),
                    is_code: calc.input_label.contains("JSON"),
                    color_rgb: calc.color_rgb,
                    color_chips,
                    clip_id: None,
                    file_path: None,
                    is_pinned: false,
                    placeholders: Vec::new(),
                })
            }
            _ => None,
        }
    }

    fn build_path_preview(&self, path: &Path, item_id: &str) -> ItemPreview {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("File")
            .to_string();
        let is_dir = path.is_dir();
        let ext = if is_dir {
            String::new()
        } else {
            path.extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase()
        };
        let (kind, _) = classify_file(&ext, is_dir);
        let mut metadata = vec![("Kind", kind.label().into())];
        if let Some(meta) = win_ops::file_metadata_summary(path) {
            if !meta.is_dir {
                metadata.push(("Size", meta.size_label));
            }
            metadata.push(("Modified", meta.modified_label));
        }
        metadata.push(("Path", path.to_string_lossy().to_string()));

        let is_code = kind == FileKind::Code;
        let text_body = if !is_dir && kind.is_text_like(&ext) {
            win_ops::read_file_text_preview(path, 6144)
        } else {
            None
        };

        ItemPreview {
            title: name,
            subtitle: path
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default(),
            kind: PreviewKind::File,
            icon_key: IconKey::FileThumb {
                path: Some(path.to_path_buf()),
                ext,
                is_dir,
            },
            metadata,
            text_body,
            is_code,
            color_rgb: None,
            color_chips: Vec::new(),
            clip_id: None,
            file_path: Some(path.to_path_buf()),
            is_pinned: !item_id.is_empty() && self.is_pinned(item_id),
            placeholders: Vec::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Helpers, Scoring, Scanning & Actions Catalog
// ---------------------------------------------------------------------------

fn action_item(
    id: ContextActionId,
    title: impl Into<String>,
    shortcut: Option<&'static str>,
    icon: IconKey,
    destructive: bool,
    needs_confirm: bool,
    needs_input: Option<InputPrompt>,
) -> ContextAction {
    ContextAction {
        id,
        title: title.into(),
        shortcut,
        icon,
        destructive,
        needs_confirm,
        needs_input,
    }
}

fn quick_key_score(quick_key: &str, query: &str) -> Option<i32> {
    if quick_key.eq_ignore_ascii_case(query) {
        Some(1600)
    } else if starts_with_ignore_ascii_case(quick_key, query) && query.len() >= 2 {
        Some(900)
    } else {
        None
    }
}

/// What follows the typed text: the rest of the title and what Return does. A
/// title that starts differently is named in full, as "ter — Open" says nothing.
fn completion(title: &str, query: &str, action: &str) -> String {
    let tail = prefix_remainder(title, query);
    if tail.is_empty() && !title.eq_ignore_ascii_case(query) {
        format!(" — {title}")
    } else {
        format!("{tail} — {action}")
    }
}

fn prefix_remainder<'a>(candidate: &'a str, query: &str) -> &'a str {
    let mut c_chars = candidate.char_indices();
    for qch in query.chars() {
        let Some((_, cch)) = c_chars.next() else {
            return "";
        };
        if !cch.eq_ignore_ascii_case(&qch) {
            return "";
        }
    }
    match c_chars.next() {
        Some((idx, _)) => &candidate[idx..],
        None => "",
    }
}

/// Zero-allocation case-insensitive fuzzy substring scorer.
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let q = query.trim();
    if q.is_empty() || candidate.is_empty() {
        return None;
    }
    if candidate.eq_ignore_ascii_case(q) {
        return Some(1000);
    }
    if starts_with_ignore_ascii_case(candidate, q) {
        let len_bonus = (60 - (candidate.len().saturating_sub(q.len())) as i32).max(0);
        return Some(600 + len_bonus);
    }
    if let Some(pos) = find_ignore_ascii_case(candidate, q) {
        let prev = candidate[..pos].chars().next_back();
        let word_boundary = prev.is_none_or(|c| matches!(c, ' ' | '-' | '_' | '.' | '/' | '\\'));
        let base = if word_boundary { 400 } else { 250 };
        return Some(base + (40 - pos as i32).max(0));
    }

    let mut q_iter = q.chars().map(|c| c.to_ascii_lowercase());
    let mut need = q_iter.next()?;
    let mut score = 80i32;
    let mut prev_match: Option<usize> = None;
    let mut prev_char: Option<char> = None;

    for (idx, ch) in candidate.chars().enumerate() {
        let lower = ch.to_ascii_lowercase();
        if lower == need {
            if let Some(pm) = prev_match {
                if idx == pm + 1 {
                    score += 22;
                } else {
                    score -= ((idx - pm) as i32).min(8);
                }
            } else if idx == 0 {
                score += 25;
            }
            if prev_char.is_some_and(|p| {
                matches!(p, ' ' | '-' | '_' | '.') || (p.is_lowercase() && ch.is_uppercase())
            }) {
                score += 18;
            }
            prev_match = Some(idx);
            match q_iter.next() {
                Some(next) => need = next,
                None => return Some(score.clamp(40, 240)),
            }
        }
        prev_char = Some(ch);
    }
    None
}

fn starts_with_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    let mut h = haystack.chars();
    for n in needle.chars() {
        let Some(hc) = h.next() else {
            return false;
        };
        if !hc.eq_ignore_ascii_case(&n) {
            return false;
        }
    }
    true
}

fn find_ignore_ascii_case(haystack: &str, needle: &str) -> Option<usize> {
    if needle.len() > haystack.len() {
        return None;
    }
    for (byte_idx, _) in haystack.char_indices() {
        if starts_with_ignore_ascii_case(&haystack[byte_idx..], needle) {
            return Some(byte_idx);
        }
    }
    None
}

/// Re-exported backwards-compatible math evaluator.
#[allow(dead_code)]
pub fn eval_math(input: &str) -> Option<String> {
    calculator::eval_math(input)
}

fn expand_user_path(q: &str) -> PathBuf {
    if q == "~" || q.starts_with("~\\") || q.starts_with("~/") {
        let home = std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\".into());
        let tail = q
            .trim_start_matches('~')
            .trim_start_matches(['\\', '/'])
            .replace('/', "\\");
        if tail.is_empty() {
            PathBuf::from(home)
        } else {
            PathBuf::from(home).join(tail)
        }
    } else if let Some(rest) = q.strip_prefix('/') {
        PathBuf::from(format!("C:\\{}", rest.replace('/', "\\")))
    } else {
        PathBuf::from(q.replace('/', "\\"))
    }
}

fn split_dir_and_prefix(path: &Path) -> (PathBuf, String) {
    let s = path.to_string_lossy();
    if s.ends_with('\\') || path.is_dir() {
        return (path.to_path_buf(), String::new());
    }
    let dir = path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("C:\\"));
    let prefix = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();
    (dir, prefix)
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn spawn_full_scan() -> Receiver<ScanSnapshot> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let discovered = win_ops::discover_installed_apps();
        let apps = discovered_to_app_entries(discovered);
        let files = scan_recent_and_user_files();
        let local_ips = win_ops::local_ip_addresses();
        let open_windows = win_ops::list_open_windows();
        let processes = win_ops::list_running_processes();
        let _ = tx.send(ScanSnapshot {
            apps,
            files,
            local_ips,
            open_windows,
            processes,
        });
    });
    rx
}

fn discovered_to_app_entries(discovered: Vec<DiscoveredApp>) -> Vec<AppEntry> {
    let mut out: Vec<AppEntry> = discovered
        .into_iter()
        .take(MAX_APPS)
        .map(|d| {
            let lower = d.name.to_ascii_lowercase();
            let (category, icon, hint) = classify_app(&lower);
            let icon_key = if !d.icon_source_path.is_empty() {
                IconKey::AppPath {
                    path: PathBuf::from(&d.icon_source_path),
                    fallback: icon.to_system_glyph(),
                }
            } else {
                IconKey::SystemApp(icon)
            };
            AppEntry {
                id: format!("app:{lower}"),
                name: d.name,
                subtitle: if d.is_uwp {
                    "Windows App".into()
                } else {
                    "Application".into()
                },
                category: category.to_string(),
                path: d.exe_or_lnk_path,
                launch_target: d.launch_target,
                aumid: d.aumid,
                icon,
                icon_key,
                search_hint: hint.map(str::to_string),
                quick_key: None,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
    });
    out
}

fn classify_app(lower: &str) -> (&'static str, AppIcon, Option<&'static str>) {
    if lower.contains("terminal")
        || lower.contains("powershell")
        || lower.contains("command prompt")
        || lower.contains("git bash")
    {
        ("Developer Tools", AppIcon::Terminal, None)
    } else if lower.contains("visual studio")
        || lower.contains("code")
        || lower.contains("cursor")
        || lower.contains("intellij")
    {
        ("Developer Tools", AppIcon::Code, Some("Search Code"))
    } else if lower.contains("chrome")
        || lower.contains("edge")
        || lower.contains("firefox")
        || lower.contains("brave")
        || lower.contains("arc")
    {
        ("Internet", AppIcon::Browser, Some("Search Web"))
    } else if lower.contains("store") {
        ("Applications", AppIcon::Store, Some("Search Store"))
    } else if lower.contains("settings") || lower.contains("control panel") {
        ("Utilities", AppIcon::Settings, Some("Search Settings"))
    } else if lower.contains("note") || lower.contains("obsidian") || lower.contains("notion") {
        ("Productivity", AppIcon::Notes, None)
    } else if lower.contains("mail") || lower.contains("outlook") || lower.contains("thunderbird") {
        ("Communication", AppIcon::Mail, None)
    } else if lower.contains("discord")
        || lower.contains("slack")
        || lower.contains("teams")
        || lower.contains("whatsapp")
        || lower.contains("telegram")
    {
        ("Social", AppIcon::Messages, None)
    } else if lower.contains("spotify") || lower.contains("music") || lower.contains("itunes") {
        ("Entertainment", AppIcon::Music, None)
    } else if lower.contains("photo")
        || lower.contains("paint")
        || lower.contains("figma")
        || lower.contains("photoshop")
    {
        ("Creativity", AppIcon::Photos, None)
    } else if lower.contains("calc") {
        ("Utilities", AppIcon::Calculator, None)
    } else if lower.contains("clock") || lower.contains("alarm") {
        ("Utilities", AppIcon::Clock, None)
    } else if lower.contains("snip") || lower.contains("screen") {
        ("Utilities", AppIcon::Screenshot, None)
    } else if lower.contains("task manager") {
        ("Utilities", AppIcon::TaskManager, None)
    } else if lower.contains("explorer") {
        ("Utilities", AppIcon::Finder, None)
    } else if lower.contains("calendar") {
        ("Productivity", AppIcon::Calendar, None)
    } else {
        ("Applications", AppIcon::Generic, None)
    }
}

fn scan_recent_and_user_files() -> Vec<FileEntry> {
    let mut raw: Vec<(SystemTime, FileEntry)> = Vec::new();
    let mut seen = HashSet::new();

    if let Ok(ad) = std::env::var("APPDATA") {
        let recent = PathBuf::from(ad).join(r"Microsoft\Windows\Recent");
        collect_dir_files(&recent, "Recent", true, &mut seen, &mut raw);
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let base = PathBuf::from(profile);
        collect_dir_files(&base.join("Desktop"), "Desktop", false, &mut seen, &mut raw);
        collect_dir_files(
            &base.join("Downloads"),
            "Downloads",
            false,
            &mut seen,
            &mut raw,
        );
        collect_dir_files(
            &base.join("Documents"),
            "Documents",
            false,
            &mut seen,
            &mut raw,
        );
    }

    raw.sort_by_key(|a| std::cmp::Reverse(a.0));
    raw.truncate(MAX_FILES);
    raw.into_iter().map(|(_, f)| f).collect()
}

fn collect_dir_files(
    dir: &Path,
    parent_label: &str,
    strip_lnk: bool,
    seen: &mut HashSet<String>,
    out: &mut Vec<(SystemTime, FileEntry)>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let is_dir = meta.is_dir();
        let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if fname.starts_with('.') || fname.eq_ignore_ascii_case("desktop.ini") {
            continue;
        }
        let display_name = if strip_lnk {
            let Some(stripped) = fname
                .strip_suffix(".lnk")
                .or_else(|| fname.strip_suffix(".LNK"))
            else {
                continue;
            };
            stripped.to_string()
        } else {
            fname.to_string()
        };
        let key = display_name.to_ascii_lowercase();
        if !seen.insert(key.clone()) {
            continue;
        }
        let ext = if is_dir {
            String::new()
        } else {
            Path::new(&display_name)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase()
        };
        let folder_like = is_dir || (strip_lnk && ext.is_empty());
        let (kind, badge) = classify_file(&ext, folder_like);
        let modified = meta.modified().unwrap_or(UNIX_EPOCH);
        let icon_key = IconKey::FileThumb {
            path: Some(path.clone()),
            ext: ext.clone(),
            is_dir: folder_like,
        };
        out.push((
            modified,
            FileEntry {
                id: format!("file:{key}"),
                name: display_name,
                ext: ext.to_ascii_uppercase(),
                parent_label: parent_label.to_string(),
                modified_label: relative_time_label(modified),
                path: Some(path),
                kind,
                badge,
                icon_key,
                preview: None,
            },
        ));
    }
}

fn classify_file(ext: &str, is_dir: bool) -> (FileKind, AppIcon) {
    if is_dir {
        return (FileKind::Folder, AppIcon::Finder);
    }
    match ext {
        "pdf" => (FileKind::Pdf, AppIcon::Preview),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "heic" | "svg" => {
            (FileKind::Image, AppIcon::Preview)
        }
        "mp4" | "mov" | "mkv" | "webm" | "avi" => (FileKind::Video, AppIcon::QuickTime),
        "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "json" | "toml" | "html" | "css" | "wgsl" => {
            (FileKind::Code, AppIcon::Code)
        }
        "zip" | "7z" | "rar" | "tar" | "gz" => (FileKind::Archive, AppIcon::Archive),
        "doc" | "docx" | "txt" | "md" | "rtf" | "pages" | "pptx" | "xlsx" | "csv" => {
            (FileKind::Document, AppIcon::Pages)
        }
        _ => (FileKind::Other, AppIcon::Preview),
    }
}

fn relative_time_label(time: SystemTime) -> String {
    let Ok(age) = SystemTime::now().duration_since(time) else {
        return "Just now".into();
    };
    let secs = age.as_secs();
    if secs < 90 {
        "Just now".into()
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else if secs < 86_400 {
        format!("Today, {}h ago", secs / 3600)
    } else if secs < 172_800 {
        "Yesterday".into()
    } else {
        format!("{}d ago", secs / 86_400)
    }
}

// ---------------------------------------------------------------------------
// Live Windows Clipboard Capture
// ---------------------------------------------------------------------------

fn foreground_source_info() -> (String, String, Option<PathBuf>) {
    let hwnd = unsafe { GetForegroundWindow() };
    if !hwnd.0.is_null()
        && let Some(info) = win_ops::window_info(hwnd.0 as isize)
    {
        let app = if !info.process_name.is_empty() {
            info.process_name
        } else {
            "Windows".into()
        };
        let badge: String = app
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(2)
            .collect::<String>()
            .to_ascii_uppercase();
        return (
            app,
            if badge.is_empty() { "W".into() } else { badge },
            info.exe_path,
        );
    }

    let mut buf = [0u16; 128];
    let len = unsafe {
        if hwnd.0.is_null() {
            0
        } else {
            GetWindowTextW(hwnd, &mut buf) as usize
        }
    };
    let title = String::from_utf16_lossy(&buf[..len.min(buf.len())]);
    let app = title
        .rsplit(" - ")
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Windows")
        .to_string();
    let badge: String = app
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(2)
        .collect::<String>()
        .to_ascii_uppercase();
    (app, if badge.is_empty() { "W".into() } else { badge }, None)
}

fn current_clock_short() -> String {
    let t = unsafe { GetLocalTime() };
    let h = (t.wHour + 11) % 12 + 1;
    let suffix = if t.wHour < 12 { "AM" } else { "PM" };
    format!("{h}:{:02} {suffix}", t.wMinute)
}

/// Password managers ask that nobody keeps what they copy, in one of these two ways.
fn is_private_copy() -> bool {
    let format = |name| unsafe { RegisterClipboardFormatW(name) };
    let hides = format(windows::core::w!(
        "ExcludeClipboardContentFromMonitorProcessing"
    ));
    if unsafe { IsClipboardFormatAvailable(hides) }.is_ok() {
        return true;
    }
    let allows = format(windows::core::w!("CanIncludeInClipboardHistory"));
    unsafe {
        GetClipboardData(allows).is_ok_and(|own| {
            let memory = HGLOBAL(own.0);
            let says = GlobalLock(memory) as *const u32;
            let no = !says.is_null() && GlobalSize(memory) >= 4 && says.read_unaligned() == 0;
            let _ = GlobalUnlock(memory);
            no
        })
    }
}

fn capture_from_system_clipboard(id: u64) -> Option<ClipboardItem> {
    let _guard = win_ops::ClipboardGuard::open()?;
    if is_private_copy() {
        return None;
    }
    let (source_app, source_badge, source_exe) = foreground_source_info();
    let now_str = current_clock_short();

    // 1. Unicode text
    if let Ok(handle) = unsafe { GetClipboardData(CF_UNICODETEXT.0 as u32) } {
        let hglobal = HGLOBAL(handle.0);
        let ptr = unsafe { GlobalLock(hglobal) };
        if !ptr.is_null() {
            let max_u16 = unsafe { GlobalSize(hglobal) } / 2;
            let slice = unsafe { std::slice::from_raw_parts(ptr as *const u16, max_u16) };
            let text = decode_clipboard_text(slice);
            unsafe {
                let _ = GlobalUnlock(hglobal);
            }
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                let first_line = trimmed
                    .lines()
                    .next()
                    .unwrap_or(trimmed)
                    .chars()
                    .take(64)
                    .collect::<String>();
                let (kind, kind_label) =
                    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                        (ClipboardKind::Url, "Link")
                    } else if let Some(color) = calculator::parse_color(trimmed) {
                        (ClipboardKind::Color(color.rgb), "Color")
                    } else {
                        (ClipboardKind::Text, "Text")
                    };
                return Some(ClipboardItem {
                    id,
                    item_id: format!("clip:{id}"),
                    title: first_line,
                    subtitle: format!("{kind_label} · Copied {now_str}"),
                    kind,
                    source_app,
                    source_badge,
                    source_exe,
                    timestamp_label: now_str,
                    copy_text: text,
                    preview_rgba: None,
                    pinned: false,
                });
            }
        }
    }

    // 2. CF_DIB bitmap image
    if let Ok(handle) = unsafe { GetClipboardData(CF_DIB.0 as u32) } {
        let hglobal = HGLOBAL(handle.0);
        let ptr = unsafe { GlobalLock(hglobal) };
        if !ptr.is_null() {
            let size = unsafe { GlobalSize(hglobal) };
            let decoded = if size >= size_of::<BITMAPINFOHEADER>() {
                let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, size) };
                decode_dib_thumbnail(bytes)
            } else {
                None
            };
            unsafe {
                let _ = GlobalUnlock(hglobal);
            }
            if let Some((w, h, tw, th, rgba)) = decoded {
                return Some(ClipboardItem {
                    id,
                    item_id: format!("clip:{id}"),
                    title: format!("Image {w}×{h}"),
                    subtitle: format!("Image ({w}×{h}) · Copied {now_str}"),
                    kind: ClipboardKind::Image {
                        width: w,
                        height: h,
                    },
                    source_app,
                    source_badge,
                    source_exe,
                    timestamp_label: now_str,
                    copy_text: String::new(),
                    preview_rgba: Some((tw, th, rgba)),
                    pinned: false,
                });
            }
        }
    }

    None
}

/// Decodes a clipboard `CF_UNICODETEXT` buffer, reading no further than the stored limit
/// so a huge copy never lands in the heap.
fn decode_clipboard_text(units: &[u16]) -> String {
    let head = &units[..units.len().min(MAX_CLIPBOARD_TEXT_BYTES + 2)];
    let nul = head.iter().position(|&c| c == 0).unwrap_or(head.len());
    let mut text = String::from_utf16_lossy(&head[..nul]);
    if text.len() > MAX_CLIPBOARD_TEXT_BYTES {
        let mut end = MAX_CLIPBOARD_TEXT_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

fn decode_dib_thumbnail(bytes: &[u8]) -> Option<(u32, u32, u32, u32, Vec<u8>)> {
    if bytes.len() < size_of::<BITMAPINFOHEADER>() {
        return None;
    }
    let header = unsafe { std::ptr::read_unaligned(bytes.as_ptr() as *const BITMAPINFOHEADER) };
    let bpp = header.biBitCount;
    if header.biCompression != 0 || (bpp != 24 && bpp != 32) {
        return None;
    }
    let w = header.biWidth.unsigned_abs();
    let h = header.biHeight.unsigned_abs();
    if w == 0 || h == 0 || w > 16384 || h > 16384 {
        return None;
    }
    let top_down = header.biHeight < 0;
    let offset = header.biSize as usize;
    let bpp_bytes = (bpp / 8) as usize;
    let stride = (w as usize * bpp_bytes).div_ceil(4) * 4;
    if bytes.len() < offset + stride * h as usize {
        return None;
    }
    let pixels = &bytes[offset..];

    let scale = (MAX_THUMB_W as f32 / w as f32)
        .min(MAX_THUMB_H as f32 / h as f32)
        .min(1.0);
    let tw = ((w as f32 * scale).round() as u32).max(1);
    let th = ((h as f32 * scale).round() as u32).max(1);
    let mut out = vec![0u8; (tw * th * 4) as usize];

    for ty in 0..th {
        let sy = ((ty as u64 * h as u64) / th as u64) as usize;
        let row = if top_down { sy } else { h as usize - 1 - sy };
        let row_off = row * stride;
        for tx in 0..tw {
            let sx = ((tx as u64 * w as u64) / tw as u64) as usize;
            let src = row_off + sx * bpp_bytes;
            let dst = ((ty * tw + tx) * 4) as usize;
            out[dst] = pixels[src + 2];
            out[dst + 1] = pixels[src + 1];
            out[dst + 2] = pixels[src];
            out[dst + 3] = 255;
        }
    }
    Some((w, h, tw, th, out))
}

// ---------------------------------------------------------------------------
// Real Windows Actions Catalog (ZERO DemoToast stubs!)
// ---------------------------------------------------------------------------

fn window_layout_glyph(layout: WindowLayout) -> SystemGlyph {
    match layout {
        WindowLayout::LeftHalf => SystemGlyph::WinLeftHalf,
        WindowLayout::RightHalf => SystemGlyph::WinRightHalf,
        WindowLayout::TopHalf => SystemGlyph::WinTopHalf,
        WindowLayout::BottomHalf => SystemGlyph::WinBottomHalf,
        WindowLayout::TopLeft => SystemGlyph::WinTopLeft,
        WindowLayout::TopRight => SystemGlyph::WinTopRight,
        WindowLayout::BottomLeft => SystemGlyph::WinBottomLeft,
        WindowLayout::BottomRight => SystemGlyph::WinBottomRight,
        WindowLayout::FirstThird
        | WindowLayout::CenterThird
        | WindowLayout::LastThird
        | WindowLayout::FirstTwoThirds
        | WindowLayout::LastTwoThirds => SystemGlyph::WinThirds,
        WindowLayout::Maximize | WindowLayout::AlmostMaximize | WindowLayout::MakeLarger => {
            SystemGlyph::WinMaximize
        }
        WindowLayout::Restore | WindowLayout::MakeSmaller => SystemGlyph::WinRestore,
        WindowLayout::Center => SystemGlyph::WinCenter,
        WindowLayout::NextDisplay => SystemGlyph::WinNextDisplay,
        WindowLayout::PreviousDisplay => SystemGlyph::WinPrevDisplay,
        WindowLayout::Minimize => SystemGlyph::WinMinimize,
        WindowLayout::Close => SystemGlyph::WinClose,
    }
}

fn default_actions() -> Vec<ActionEntry> {
    let mut actions = Vec::new();

    // 1. Window Management (Full Raycast Suite)
    for &layout in WindowLayout::ALL {
        let destructive = matches!(layout, WindowLayout::Close);
        actions.push(ActionEntry {
            id: layout.id().into(),
            section: "Window Management",
            title: layout.title().into(),
            subtitle: layout.subtitle().into(),
            keywords: layout.keywords().join(" "),
            icon: AppIcon::Display,
            icon_key: IconKey::Glyph(window_layout_glyph(layout)),
            quick_key: None,
            target: ActionTarget::WindowLayout(layout),
            destructive,
            needs_confirm: destructive,
        });
    }

    // 2. System, Display & Shell Toggles
    type FixedActionRow = (
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        AppIcon,
        IconKey,
        ActionTarget,
        bool,
    );
    let fixed: &[FixedActionRow] = &[
        (
            "act:display",
            "System & Display",
            "Display Settings",
            "Windows Settings",
            "monitor resolution scale refresh hdr",
            AppIcon::Display,
            IconKey::SystemApp(AppIcon::Display),
            ActionTarget::Uri("ms-settings:display"),
            false,
        ),
        (
            "act:dark",
            "System & Display",
            "Toggle Dark Mode",
            "Appearance",
            "theme light dark appearance",
            AppIcon::DarkMode,
            IconKey::Glyph(SystemGlyph::DarkMode),
            ActionTarget::Shell(SpotlightShellAction::ToggleDarkMode),
            false,
        ),
        (
            "act:snip",
            "System & Display",
            "Take Screenshot",
            "Snipping Tool",
            "capture screen snip clip",
            AppIcon::Screenshot,
            IconKey::SystemApp(AppIcon::Screenshot),
            ActionTarget::Uri("ms-screenclip:"),
            false,
        ),
        (
            "act:taskbar",
            "System & Display",
            "Toggle Taskbar Auto-Hide",
            "Windows Shell",
            "taskbar dock hide show",
            AppIcon::Taskbar,
            IconKey::Glyph(SystemGlyph::Taskbar),
            ActionTarget::Shell(SpotlightShellAction::ToggleTaskbarAutoHide),
            false,
        ),
        (
            "act:dnd",
            "System & Display",
            "Toggle Do Not Disturb",
            "Focus",
            "dnd notifications focus quiet",
            AppIcon::Focus,
            IconKey::Glyph(SystemGlyph::Focus),
            ActionTarget::Shell(SpotlightShellAction::ToggleFocus),
            false,
        ),
        (
            "act:night",
            "System & Display",
            "Toggle Night Light",
            "Display",
            "blue light warm night shift",
            AppIcon::NightLight,
            IconKey::Glyph(SystemGlyph::NightLight),
            ActionTarget::Shell(SpotlightShellAction::ToggleNightLight),
            false,
        ),
        (
            "act:wifi",
            "System & Display",
            "Toggle Wi-Fi",
            "Network",
            "wireless internet network",
            AppIcon::Wifi,
            IconKey::Glyph(SystemGlyph::Wifi),
            ActionTarget::Shell(SpotlightShellAction::ToggleWifi),
            false,
        ),
        (
            "act:bt",
            "System & Display",
            "Toggle Bluetooth",
            "Devices",
            "wireless headphones bt",
            AppIcon::Bluetooth,
            IconKey::Glyph(SystemGlyph::Bluetooth),
            ActionTarget::Shell(SpotlightShellAction::ToggleBluetooth),
            false,
        ),
        (
            "act:mute",
            "Media & Audio",
            "Mute / Unmute Audio",
            "Sound",
            "volume sound silent speaker",
            AppIcon::Audio,
            IconKey::Glyph(SystemGlyph::Mute),
            ActionTarget::Shell(SpotlightShellAction::ToggleMute),
            false,
        ),
        (
            "act:vol_up",
            "Media & Audio",
            "Volume Up",
            "Sound",
            "louder audio sound increase",
            AppIcon::Audio,
            IconKey::Glyph(SystemGlyph::VolumeUp),
            ActionTarget::Media(MediaKey::VolumeUp),
            false,
        ),
        (
            "act:vol_down",
            "Media & Audio",
            "Volume Down",
            "Sound",
            "quieter audio sound decrease",
            AppIcon::Audio,
            IconKey::Glyph(SystemGlyph::VolumeDown),
            ActionTarget::Media(MediaKey::VolumeDown),
            false,
        ),
        (
            "act:media_play",
            "Media & Audio",
            "Play / Pause Media",
            "Media Controls",
            "music spotify youtube pause play",
            AppIcon::Music,
            IconKey::Glyph(SystemGlyph::PlayPause),
            ActionTarget::Media(MediaKey::PlayPause),
            false,
        ),
        (
            "act:media_next",
            "Media & Audio",
            "Next Track",
            "Media Controls",
            "skip music song forward",
            AppIcon::Music,
            IconKey::Glyph(SystemGlyph::MediaNext),
            ActionTarget::Media(MediaKey::Next),
            false,
        ),
        (
            "act:media_prev",
            "Media & Audio",
            "Previous Track",
            "Media Controls",
            "back music song rewind",
            AppIcon::Music,
            IconKey::Glyph(SystemGlyph::MediaPrev),
            ActionTarget::Media(MediaKey::Prev),
            false,
        ),
        // 3. Raycast Utilities & Subviews
        (
            "act:emoji",
            "Utilities",
            "Emoji & Symbols Picker",
            "Insert emoji or symbol",
            "emoji emoticon symbol icon glyph",
            AppIcon::Generic,
            IconKey::Glyph(SystemGlyph::Emoji),
            ActionTarget::OpenSubview(SpotlightSubview::EmojiPicker),
            false,
        ),
        (
            "act:open_windows",
            "Utilities",
            "Switch Open Windows",
            "Active desktop windows",
            "window switcher focus tab",
            AppIcon::Display,
            IconKey::Glyph(SystemGlyph::OpenWindows),
            ActionTarget::OpenSubview(SpotlightSubview::OpenWindows),
            false,
        ),
        (
            "act:processes",
            "Utilities",
            "Running Processes",
            "Inspect or end processes",
            "kill task pid cpu memory process",
            AppIcon::TaskManager,
            IconKey::Glyph(SystemGlyph::Processes),
            ActionTarget::OpenSubview(SpotlightSubview::RunningProcesses),
            false,
        ),
        (
            "act:snippets",
            "Utilities",
            "Search Snippets",
            "Text templates & dynamic expansions",
            "snippet template expand paste",
            AppIcon::Notes,
            IconKey::Glyph(SystemGlyph::Snippet),
            ActionTarget::OpenSubview(SpotlightSubview::Snippets),
            false,
        ),
        (
            "act:quicklinks",
            "Utilities",
            "Browse Quicklinks",
            "Web search bangs & bookmarks",
            "quicklink url bang bookmark web",
            AppIcon::Browser,
            IconKey::Glyph(SystemGlyph::Quicklink),
            ActionTarget::OpenSubview(SpotlightSubview::Quicklinks),
            false,
        ),
        (
            "act:new_snippet",
            "Utilities",
            "Create New Snippet",
            "Save reusable text template",
            "add snippet template create",
            AppIcon::Notes,
            IconKey::Glyph(SystemGlyph::Add),
            ActionTarget::PromptNewSnippet,
            false,
        ),
        (
            "act:new_quicklink",
            "Utilities",
            "Create New Quicklink",
            "Save custom web search or URL",
            "add quicklink bookmark url create",
            AppIcon::Browser,
            IconKey::Glyph(SystemGlyph::Link),
            ActionTarget::PromptNewQuicklink,
            false,
        ),
        (
            "act:clear_clip",
            "Utilities",
            "Clear Unpinned Clipboard",
            "Clipboard History",
            "wipe clear history clipboard",
            AppIcon::Notes,
            IconKey::Glyph(SystemGlyph::Delete),
            ActionTarget::ClearUnpinnedClipboard,
            true,
        ),
        (
            "act:refresh",
            "Utilities",
            "Refresh Apps & Files",
            "Rescan installed apps and recent files",
            "reload index rescan",
            AppIcon::Finder,
            IconKey::Glyph(SystemGlyph::Refresh),
            ActionTarget::RefreshIndexes,
            false,
        ),
        // 4. Quick Launch & System Tools
        (
            "act:settings",
            "System & Power",
            "Open System Settings",
            "Windows Settings",
            "preferences control panel settings",
            AppIcon::Settings,
            IconKey::SystemApp(AppIcon::Settings),
            ActionTarget::Uri("ms-settings:"),
            false,
        ),
        (
            "act:term",
            "System & Power",
            "Open Terminal",
            "Windows Terminal",
            "shell powershell cmd console",
            AppIcon::Terminal,
            IconKey::SystemApp(AppIcon::Terminal),
            ActionTarget::Command("wt.exe", ""),
            false,
        ),
        (
            "act:taskmgr",
            "System & Power",
            "Open Task Manager",
            "System Monitor",
            "performance cpu gpu memory",
            AppIcon::TaskManager,
            IconKey::SystemApp(AppIcon::TaskManager),
            ActionTarget::Command("taskmgr.exe", ""),
            false,
        ),
        (
            "act:note",
            "System & Power",
            "Create Note",
            "Notepad",
            "text scratchpad notepad",
            AppIcon::Notes,
            IconKey::SystemApp(AppIcon::Notes),
            ActionTarget::Command("notepad.exe", ""),
            false,
        ),
        (
            "act:timer",
            "System & Power",
            "Start Timer",
            "Windows Clock",
            "alarm stopwatch clock",
            AppIcon::Clock,
            IconKey::SystemApp(AppIcon::Clock),
            ActionTarget::Uri("ms-clock:"),
            false,
        ),
        (
            "act:mail",
            "System & Power",
            "Send Email",
            "Default Mail Client",
            "compose email mailto",
            AppIcon::Mail,
            IconKey::Glyph(SystemGlyph::Mail),
            ActionTarget::Uri("mailto:"),
            false,
        ),
        (
            "act:empty_bin",
            "System & Power",
            "Empty Recycle Bin",
            "Permanently delete trashed items",
            "trash bin garbage cleanup",
            AppIcon::Archive,
            IconKey::Glyph(SystemGlyph::RecycleBin),
            ActionTarget::EmptyRecycleBin,
            true,
        ),
        (
            "act:restart_explorer",
            "System & Power",
            "Restart Windows Explorer",
            "Restart taskbar & desktop shell",
            "explorer shell restart refresh",
            AppIcon::Finder,
            IconKey::Glyph(SystemGlyph::Refresh),
            ActionTarget::RestartExplorer,
            true,
        ),
        (
            "act:lock",
            "System & Power",
            "Lock Screen",
            "Session",
            "lock workstation sign out",
            AppIcon::Lock,
            IconKey::Glyph(SystemGlyph::Lock),
            ActionTarget::Power(PowerAction::Lock),
            false,
        ),
        (
            "act:sleep",
            "System & Power",
            "Sleep",
            "Power",
            "suspend standby sleep",
            AppIcon::Clock,
            IconKey::Glyph(SystemGlyph::Sleep),
            ActionTarget::Power(PowerAction::Sleep),
            false,
        ),
        (
            "act:restart",
            "System & Power",
            "Restart PC",
            "Power",
            "reboot restart computer",
            AppIcon::Settings,
            IconKey::Glyph(SystemGlyph::Restart),
            ActionTarget::Power(PowerAction::Restart),
            true,
        ),
        (
            "act:shutdown",
            "System & Power",
            "Shut Down PC",
            "Power",
            "power off shutdown turn off",
            AppIcon::Lock,
            IconKey::Glyph(SystemGlyph::Shutdown),
            ActionTarget::Power(PowerAction::Shutdown),
            true,
        ),
    ];

    for &(id, section, title, subtitle, keywords, icon, ref icon_key, target, destructive) in fixed
    {
        actions.push(ActionEntry {
            id: id.into(),
            section,
            title: title.into(),
            subtitle: subtitle.into(),
            keywords: keywords.into(),
            icon,
            icon_key: icon_key.clone(),
            quick_key: None,
            target,
            destructive,
            needs_confirm: destructive,
        });
    }

    actions
}

// ---------------------------------------------------------------------------
// Curated Preview (--demo) Fixtures (using native Windows icon keys only)
// ---------------------------------------------------------------------------

fn sample_apps() -> Vec<AppEntry> {
    let rows = [
        (
            "Microsoft Store",
            "Windows App · Applications",
            "Suggestions",
            AppIcon::Store,
            Some("Search Store"),
        ),
        (
            "Settings",
            "Windows App · Utilities",
            "Suggestions",
            AppIcon::Settings,
            Some("Search Settings"),
        ),
        (
            "Windows Terminal",
            "Application · Developer Tools",
            "Suggestions",
            AppIcon::Terminal,
            None,
        ),
        (
            "Visual Studio Code",
            "Application · Developer Tools",
            "Suggestions",
            AppIcon::Code,
            Some("Search Code"),
        ),
        (
            "Microsoft Edge",
            "Application · Internet",
            "Suggestions",
            AppIcon::Browser,
            Some("Search Web"),
        ),
        (
            "Notepad",
            "Windows App · Productivity",
            "Productivity",
            AppIcon::Notes,
            None,
        ),
        (
            "Clock",
            "Windows App · Utilities",
            "Utilities",
            AppIcon::Clock,
            None,
        ),
        (
            "Calculator",
            "Windows App · Utilities",
            "Utilities",
            AppIcon::Calculator,
            None,
        ),
        (
            "File Explorer",
            "Application · Utilities",
            "Utilities",
            AppIcon::Finder,
            None,
        ),
        (
            "Photos",
            "Windows App · Creativity",
            "Creativity",
            AppIcon::Photos,
            None,
        ),
        (
            "Snipping Tool",
            "Windows App · Utilities",
            "Utilities",
            AppIcon::Screenshot,
            None,
        ),
        (
            "Task Manager",
            "Application · Utilities",
            "Utilities",
            AppIcon::TaskManager,
            None,
        ),
    ];
    rows.into_iter()
        .map(|(name, subtitle, category, icon, hint)| AppEntry {
            id: format!("sample:{}", name.to_ascii_lowercase()),
            name: name.into(),
            subtitle: subtitle.into(),
            category: category.into(),
            path: None,
            launch_target: String::new(),
            aumid: None,
            icon,
            icon_key: IconKey::SystemApp(icon),
            search_hint: hint.map(str::to_string),
            quick_key: None,
        })
        .collect()
}

fn sample_files() -> Vec<FileEntry> {
    let samples = [
        ("ScreenRecording_12-22-2026.mp4", "Documents"),
        ("Project_Architecture.pdf", "Documents"),
        ("Release_Notes.md", "Documents"),
        ("index.ts", "Documents"),
        ("Cargo.toml", "Documents"),
        ("Design_Preview.png", "Recent"),
        ("Quarterly_Report.docx", "Recent"),
        ("build.log", "Recent"),
    ];
    samples
        .into_iter()
        .enumerate()
        .map(|(i, (name, parent))| {
            let ext = name
                .rsplit_once('.')
                .map(|(_, e)| e)
                .unwrap_or("")
                .to_ascii_lowercase();
            let (kind, badge) = classify_file(&ext, false);
            FileEntry {
                id: format!("sample-file-{i}"),
                name: name.into(),
                ext: ext.to_uppercase(),
                parent_label: parent.into(),
                modified_label: "Today".into(),
                path: None,
                kind,
                badge,
                icon_key: IconKey::FileType { ext, is_dir: false },
                preview: None,
            }
        })
        .collect()
}

fn sample_clipboard() -> VecDeque<ClipboardItem> {
    VecDeque::from([
        ClipboardItem {
            id: 1,
            item_id: "clip:1".into(),
            title: "https://github.com/unzoid/GPUI-Glass".into(),
            subtitle: "Link · Copied 6:46 PM".into(),
            kind: ClipboardKind::Url,
            source_app: "Windows Terminal".into(),
            source_badge: "WT".into(),
            source_exe: None,
            timestamp_label: "6:46 PM".into(),
            copy_text: "https://github.com/unzoid/GPUI-Glass".into(),
            preview_rgba: None,
            pinned: true,
        },
        ClipboardItem {
            id: 2,
            item_id: "clip:2".into(),
            title: "#0A84FF".into(),
            subtitle: "Color · Copied 6:44 PM".into(),
            kind: ClipboardKind::Color([10, 132, 255]),
            source_app: "Visual Studio Code".into(),
            source_badge: "VS".into(),
            source_exe: None,
            timestamp_label: "6:44 PM".into(),
            copy_text: "#0A84FF".into(),
            preview_rgba: None,
            pinned: false,
        },
        ClipboardItem {
            id: 3,
            item_id: "clip:3".into(),
            title: "cargo test --bins".into(),
            subtitle: "Text · Copied 6:42 PM".into(),
            kind: ClipboardKind::Text,
            source_app: "Windows Terminal".into(),
            source_badge: "WT".into(),
            source_exe: None,
            timestamp_label: "6:42 PM".into(),
            copy_text: "cargo test --bins".into(),
            preview_rgba: None,
            pinned: false,
        },
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_text_decode_stops_at_the_stored_limit() {
        let long: Vec<u16> = "a"
            .repeat(MAX_CLIPBOARD_TEXT_BYTES * 4)
            .encode_utf16()
            .collect();
        assert_eq!(decode_clipboard_text(&long).len(), MAX_CLIPBOARD_TEXT_BYTES);

        let mut terminated = vec![b'o' as u16, b'k' as u16, 0];
        terminated.extend(std::iter::repeat_n(
            b'x' as u16,
            MAX_CLIPBOARD_TEXT_BYTES + 10,
        ));
        assert_eq!(decode_clipboard_text(&terminated), "ok");

        // A surrogate pair across the byte limit must decode like the full text then truncate.
        let mut edge: Vec<u16> =
            std::iter::repeat_n(b'a' as u16, MAX_CLIPBOARD_TEXT_BYTES - 1).collect();
        edge.extend("🚀b".encode_utf16());
        let mut expected = String::from_utf16_lossy(&edge);
        let mut end = MAX_CLIPBOARD_TEXT_BYTES;
        while !expected.is_char_boundary(end) {
            end -= 1;
        }
        expected.truncate(end);
        assert_eq!(decode_clipboard_text(&edge), expected);
    }

    #[test]
    fn clipboard_state_keeps_one_copy_and_still_saves() {
        let dir = tempfile::tempdir().unwrap();
        let state_file = dir.path().join("spotlight_state.json");
        let mut state = PersistedState::default();
        state.clipboard.push(PersistedClipboardItem {
            id: 5,
            title: "Saved clip".into(),
            kind_tag: "text".into(),
            color_rgb: None,
            copy_text: "saved clip body".into(),
            source_app: "App".into(),
            source_badge: "AP".into(),
            timestamp_label: "1:00 PM".into(),
            pinned: true,
        });
        state.save_to(&state_file).unwrap();

        let mut data = SpotlightData::new_with_state_path(false, state_file.clone());
        assert!(data.state.clipboard.is_empty());
        assert_eq!(
            data.clipboard_by_id(5).map(|c| c.copy_text.as_str()),
            Some("saved clip body")
        );

        data.toggle_pin("act:dark");
        assert!(data.state.clipboard.is_empty());
        let saved = PersistedState::load_from(&state_file).unwrap();
        assert!(
            saved
                .clipboard
                .iter()
                .any(|c| c.id == 5 && c.copy_text == "saved clip body")
        );
    }

    #[test]
    fn math_parser_evaluates_expressions_and_ignores_plain_numbers() {
        assert_eq!(eval_math("2+2").as_deref(), Some("4"));
        assert_eq!(eval_math("1920/16*9").as_deref(), Some("1080"));
        assert_eq!(eval_math("(12 + 8) * 3 / 4").as_deref(), Some("15"));
        assert_eq!(eval_math("2^10").as_deref(), Some("1024"));
        assert_eq!(eval_math("-5 + 12.5").as_deref(), Some("7.5"));
        assert_eq!(eval_math("pi * 2").as_deref(), Some("6.283185"));
        assert_eq!(eval_math("2026"), None);
        assert_eq!(eval_math("10 / 0"), None);
        assert_eq!(eval_math("hello + world"), None);
    }

    #[test]
    fn fuzzy_scoring_ranks_exact_prefix_word_and_subsequence() {
        let exact = fuzzy_score("notes", "Notes").unwrap();
        let prefix = fuzzy_score("not", "Notes").unwrap();
        let word = fuzzy_score("code", "Visual Studio Code").unwrap();
        let subseq = fuzzy_score("vsc", "Visual Studio Code").unwrap();
        assert!(exact > prefix);
        assert!(prefix > word);
        assert!(word > subseq);
        assert!(fuzzy_score("zzz", "Notes").is_none());
    }

    #[test]
    fn no_demo_toast_or_macos_sample_stubs_in_actions() {
        let actions = default_actions();
        assert!(actions.iter().any(|a| a.section == "Window Management"));
        assert!(
            actions
                .iter()
                .any(|a| a.id == "act:empty_bin" && a.destructive && a.needs_confirm)
        );
        assert!(actions.iter().any(|a| a.id == "act:emoji"));
        assert!(!actions.iter().any(|a| a.section == "BetterDisplay"));
    }

    #[test]
    fn quick_keys_and_pins_promote_matching_items_and_persist() {
        let dir = tempfile::tempdir().unwrap();
        let state_file = dir.path().join("spotlight_state.json");

        {
            let mut data = SpotlightData::new_with_state_path(false, state_file.clone());
            data.set_quick_key("act:dark", "dm".into());
            assert!(data.toggle_pin("act:dark"));
            let results = data.search("dm", SearchFilter::All);
            assert_eq!(results[0].title, "Toggle Dark Mode");
            assert_eq!(results[0].quick_key.as_deref(), Some("dm"));
            assert!(results[0].is_pinned);
        }

        // Reload from disk and verify persistence.
        let reloaded = SpotlightData::new_with_state_path(false, state_file);
        assert_eq!(reloaded.quick_key_for("act:dark"), Some("dm"));
        assert!(reloaded.is_pinned("act:dark"));
        assert!(
            reloaded
                .pinned_items()
                .iter()
                .any(|p| p.item_id == "act:dark")
        );
    }

    #[test]
    fn search_supports_bangs_urls_shell_emoji_and_fallbacks() {
        let data = SpotlightData::new(true);

        let bang = data.search("gh gpui", SearchFilter::All);
        assert!(matches!(bang[0].kind, SearchResultKind::Quicklink { .. }));
        assert!(!data.should_show_ask_siri_pill("gh gpui", &bang));

        let url = data.search("github.com/rust-lang", SearchFilter::All);
        assert!(matches!(url[0].kind, SearchResultKind::DirectUrl(_)));

        let sh = data.search("> echo hello", SearchFilter::All);
        assert!(matches!(sh[0].kind, SearchResultKind::ShellCommand(_)));

        let em = data.search(":rocket", SearchFilter::All);
        assert!(matches!(em[0].kind, SearchResultKind::Emoji { .. }));

        let unknown = data.search("quantum entanglement explanation", SearchFilter::All);
        assert!(unknown.iter().all(|r| r.is_fallback));
        assert!(data.should_show_ask_siri_pill("quantum entanglement explanation", &unknown));
        assert!(
            data.autocomplete("quantum entanglement explanation", &unknown)
                .unwrap()
                .is_siri
        );
    }

    #[test]
    fn context_actions_and_previews_cover_all_item_types() {
        let mut data = SpotlightData::new(true);

        let clip_actions = data.context_actions(&ContextTarget::Clipboard(2));
        assert!(
            clip_actions
                .iter()
                .any(|a| a.id == ContextActionId::PasteToActiveApp)
        );
        assert!(
            clip_actions
                .iter()
                .any(|a| a.id == ContextActionId::CopyColorHex)
        );
        let clip_prev = data.preview_for(&ContextTarget::Clipboard(2)).unwrap();
        assert_eq!(clip_prev.color_rgb, Some([10, 132, 255]));

        let snip = data.create_snippet("Hello".into(), "!hi".into(), "Hi {date}".into());
        let snip_actions = data.context_actions(&ContextTarget::Snippet(snip.id.clone()));
        assert!(
            snip_actions
                .iter()
                .any(|a| a.id == ContextActionId::PasteSnippet)
        );
        assert!(
            snip_actions
                .iter()
                .any(|a| a.id == ContextActionId::DeleteSnippet && a.needs_confirm)
        );
        let snip_prev = data
            .preview_for(&ContextTarget::Snippet(snip.id.clone()))
            .unwrap();
        assert_eq!(snip_prev.placeholders, vec!["{date}"]);
    }

    #[test]
    fn live_path_navigation_lists_real_directory() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("alpha.txt"), "hello").unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();

        let data = SpotlightData::new(true);
        let q = format!("{}\\", dir.path().display());
        let hits = data.search(&q, SearchFilter::All);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].title, "sub");
        assert_eq!(hits[1].title, "alpha.txt");
    }

    #[test]
    fn clipboard_filters_and_clear_unpinned_work() {
        let mut data = SpotlightData::new(true);
        assert_eq!(
            data.clipboard_filtered(ClipboardFilter::Pinned, "").len(),
            1
        );
        assert_eq!(
            data.clipboard_filtered(ClipboardFilter::Colors, "").len(),
            1
        );
        assert_eq!(data.clipboard_filtered(ClipboardFilter::Links, "").len(), 1);

        let removed = data.clear_unpinned_clipboard();
        assert_eq!(removed, 2);
        assert_eq!(data.clipboard("").len(), 1);
    }

    #[test]
    fn a_completion_names_what_opens() {
        assert_eq!(completion("Terminal", "ter", "Open"), "minal — Open");
        assert_eq!(completion("Terminal", "terminal", "Open"), " — Open");
        assert_eq!(
            completion("Windows Terminal", "ter", "Open"),
            " — Windows Terminal"
        );
    }
}
