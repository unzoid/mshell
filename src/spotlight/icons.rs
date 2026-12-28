//! Shell icons for applications and file types, real clipboard thumbnails,
//! and monochrome symbols for commands. Phosphor Core 2.1.1 artwork is
//! bundled unmodified under assets/spotlight/phosphor (MIT). Windows-specific
//! commands fall back to the installed Segoe Fluent or MDL2 glyphs.

use super::data::{AppIcon, ClipboardItem, ClipboardKind, FileEntry, FileKind};
use gpui::{BgraImage, ImageFrame, RenderImage};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, mpsc},
    time::Duration,
};
use tiny_skia::{FillRule, Paint, Path as SkPath, PathBuilder, Pixmap, Transform};
use ttf_parser::{Face, OutlineBuilder};
use windows::{
    Win32::{
        Foundation::SIZE,
        Graphics::Gdi::{
            BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC,
            GetDIBits, GetObjectW, HBITMAP, HDC, ReleaseDC,
        },
        Storage::FileSystem::{
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_FLAGS_AND_ATTRIBUTES,
        },
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        UI::{
            Controls::{IImageList, ILD_TRANSPARENT},
            Shell::{
                ExtractIconExW, IShellItemImageFactory, SHCreateItemFromParsingName, SHFILEINFOW,
                SHGFI_ICON, SHGFI_LARGEICON, SHGFI_SYSICONINDEX, SHGFI_USEFILEATTRIBUTES,
                SHGetFileInfoW, SHGetImageList, SHIL_EXTRALARGE, SIIGBF, SIIGBF_BIGGERSIZEOK,
                SIIGBF_ICONONLY,
            },
            WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO},
        },
    },
    core::{HSTRING, PCWSTR},
};

// ---------------------------------------------------------------------------
// Public native icon descriptors
// ---------------------------------------------------------------------------

/// Genuine Windows system glyphs rasterized from `Segoe Fluent Icons`
/// (with automatic fallback to `Segoe MDL2 Assets`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SystemGlyph {
    // Controls & Action Panel
    Preview,
    Search,
    Apps,
    Files,
    Actions,
    Clipboard,
    Mic,
    Ellipsis,
    Copy,
    Paste,
    OpenExternal,
    Add,
    Warning,
    Refresh,
    Pin,
    Unpin,
    Delete,
    Edit,
    Link,
    AdminShield,
    FolderOpen,

    // System, Power & Media
    Settings,
    Display,
    DarkMode,
    NightLight,
    Focus,
    Wifi,
    Bluetooth,
    Audio,
    Mute,
    VolumeUp,
    VolumeDown,
    PlayPause,
    MediaNext,
    MediaPrev,
    Lock,
    Sleep,
    Restart,
    Shutdown,
    Taskbar,
    TaskManager,
    Terminal,
    Screenshot,
    RecycleBin,

    // Window Management
    WinLeftHalf,
    WinRightHalf,
    WinTopHalf,
    WinBottomHalf,
    WinTopLeft,
    WinTopRight,
    WinBottomLeft,
    WinBottomRight,
    WinThirds,
    WinMaximize,
    WinRestore,
    WinCenter,
    WinMinimize,
    WinClose,
    WinNextDisplay,
    WinPrevDisplay,
    OpenWindows,

    // Search utilities and file types
    Calculator,
    ColorSwatch,
    Snippet,
    Quicklink,
    Emoji,
    ShellCommand,
    Processes,
    WebSearch,
    GitHub,
    Clock,
    Calendar,
    Mail,
    Messages,
    Notes,
    Music,
    Photos,
    Store,
    Browser,
    Code,
    Archive,
    Document,
    Video,
    Pdf,
    Folder,
    Generic,
}

impl SystemGlyph {
    #[cfg(test)]
    pub const ALL: &'static [Self] = &[
        Self::Search,
        Self::Apps,
        Self::Files,
        Self::Actions,
        Self::Clipboard,
        Self::Mic,
        Self::Ellipsis,
        Self::Copy,
        Self::Paste,
        Self::OpenExternal,
        Self::Add,
        Self::Warning,
        Self::Refresh,
        Self::Pin,
        Self::Unpin,
        Self::Delete,
        Self::Edit,
        Self::Link,
        Self::AdminShield,
        Self::FolderOpen,
        Self::Settings,
        Self::Display,
        Self::DarkMode,
        Self::NightLight,
        Self::Focus,
        Self::Wifi,
        Self::Bluetooth,
        Self::Audio,
        Self::Mute,
        Self::VolumeUp,
        Self::VolumeDown,
        Self::PlayPause,
        Self::MediaNext,
        Self::MediaPrev,
        Self::Lock,
        Self::Sleep,
        Self::Restart,
        Self::Shutdown,
        Self::Taskbar,
        Self::TaskManager,
        Self::Terminal,
        Self::Screenshot,
        Self::RecycleBin,
        Self::WinLeftHalf,
        Self::WinRightHalf,
        Self::WinTopHalf,
        Self::WinBottomHalf,
        Self::WinTopLeft,
        Self::WinTopRight,
        Self::WinBottomLeft,
        Self::WinBottomRight,
        Self::WinThirds,
        Self::WinMaximize,
        Self::WinRestore,
        Self::WinCenter,
        Self::WinMinimize,
        Self::WinClose,
        Self::WinNextDisplay,
        Self::WinPrevDisplay,
        Self::OpenWindows,
        Self::Calculator,
        Self::ColorSwatch,
        Self::Snippet,
        Self::Quicklink,
        Self::Emoji,
        Self::ShellCommand,
        Self::Processes,
        Self::WebSearch,
        Self::GitHub,
        Self::Clock,
        Self::Calendar,
        Self::Mail,
        Self::Messages,
        Self::Notes,
        Self::Music,
        Self::Photos,
        Self::Store,
        Self::Browser,
        Self::Code,
        Self::Archive,
        Self::Document,
        Self::Video,
        Self::Pdf,
        Self::Folder,
        Self::Generic,
    ];

    /// Unicode Private Use Area codepoint in `Segoe Fluent Icons` / `Segoe MDL2 Assets`.
    pub const fn codepoint(self) -> char {
        match self {
            // Controls & Action Panel
            Self::Preview => '\u{E8A1}',
            Self::Search => '\u{E721}',
            Self::Apps => '\u{E71D}',
            Self::Files | Self::Folder | Self::FolderOpen => '\u{E8B7}',
            Self::Actions => '\u{E945}',
            Self::Clipboard | Self::Paste => '\u{E77F}',
            Self::Mic => '\u{E720}',
            Self::Ellipsis => '\u{E712}',
            Self::Copy => '\u{E8C8}',
            Self::OpenExternal => '\u{E8A7}',
            Self::Add => '\u{E710}',
            Self::Warning => '\u{E7BA}',
            Self::Refresh => '\u{E72C}',
            Self::Pin => '\u{E718}',
            Self::Unpin => '\u{E77A}',
            Self::Delete | Self::RecycleBin => '\u{E74D}',
            Self::Edit => '\u{E70F}',
            Self::Link | Self::Quicklink => '\u{E71B}',
            Self::AdminShield => '\u{E8D7}',

            // System, Power & Media
            Self::Settings => '\u{E713}',
            Self::Display | Self::WinNextDisplay | Self::WinPrevDisplay => '\u{E7F4}',
            Self::DarkMode | Self::Focus | Self::Sleep => '\u{E708}',
            Self::NightLight => '\u{E706}',
            Self::Wifi => '\u{E701}',
            Self::Bluetooth => '\u{E702}',
            Self::Audio | Self::VolumeUp | Self::VolumeDown => '\u{E767}',
            Self::Mute => '\u{E74F}',
            Self::PlayPause => '\u{E768}',
            Self::MediaNext => '\u{E893}',
            Self::MediaPrev => '\u{E892}',
            Self::Lock => '\u{E72E}',
            Self::Restart => '\u{E777}',
            Self::Shutdown => '\u{E7E8}',
            Self::Taskbar | Self::WinBottomHalf => '\u{E737}',
            Self::TaskManager => '\u{E74C}',
            Self::Terminal | Self::ShellCommand => '\u{E756}',
            Self::Screenshot => '\u{E722}',

            // Window Management
            Self::WinLeftHalf => '\u{E90C}',
            Self::WinRightHalf => '\u{E90D}',
            Self::WinTopHalf
            | Self::WinTopLeft
            | Self::WinTopRight
            | Self::WinBottomLeft
            | Self::WinBottomRight
            | Self::WinThirds => '\u{E89F}',
            Self::WinMaximize => '\u{E73F}',
            Self::WinRestore => '\u{E923}',
            Self::WinCenter => '\u{E740}',
            Self::WinMinimize => '\u{E921}',
            Self::WinClose => '\u{E8BB}',
            Self::OpenWindows => '\u{E75F}',

            // Search utilities and file types
            Self::Calculator => '\u{E8EF}',
            Self::ColorSwatch => '\u{E790}',
            Self::Snippet => '\u{E8F1}',
            Self::Emoji => '\u{E76E}',
            Self::Processes => '\u{E9D9}',
            Self::WebSearch | Self::GitHub | Self::Browser => '\u{E774}',
            Self::Clock => '\u{E823}',
            Self::Calendar => '\u{E787}',
            Self::Mail => '\u{E715}',
            Self::Messages => '\u{E8BD}',
            Self::Notes => '\u{E70B}',
            Self::Music => '\u{E8D6}',
            Self::Photos => '\u{EB9F}',
            Self::Store => '\u{E719}',
            Self::Code => '\u{E943}',
            Self::Archive => '\u{E7B8}',
            Self::Document => '\u{E8A5}',
            Self::Video => '\u{E714}',
            Self::Pdf => '\u{EA90}',
            Self::Generic => '\u{E71D}',
        }
    }

    pub const fn from_app_icon(icon: AppIcon) -> Self {
        match icon {
            AppIcon::Messages => Self::Messages,
            AppIcon::Clock => Self::Clock,
            AppIcon::Notes => Self::Notes,
            AppIcon::Mail => Self::Mail,
            AppIcon::Calendar => Self::Calendar,
            AppIcon::Display => Self::Display,
            AppIcon::Terminal => Self::Terminal,
            AppIcon::Settings => Self::Settings,
            AppIcon::Finder => Self::Folder,
            AppIcon::Calculator => Self::Calculator,
            AppIcon::DarkMode => Self::DarkMode,
            AppIcon::Screenshot => Self::Screenshot,
            AppIcon::Browser => Self::Browser,
            AppIcon::Code => Self::Code,
            AppIcon::Music => Self::Music,
            AppIcon::Photos | AppIcon::Preview => Self::Photos,
            AppIcon::Store => Self::Store,
            AppIcon::Lock => Self::Lock,
            AppIcon::TaskManager => Self::TaskManager,
            AppIcon::Taskbar => Self::Taskbar,
            AppIcon::Focus => Self::Focus,
            AppIcon::NightLight => Self::NightLight,
            AppIcon::Wifi => Self::Wifi,
            AppIcon::Bluetooth => Self::Bluetooth,
            AppIcon::Audio => Self::Audio,
            AppIcon::Archive => Self::Archive,
            AppIcon::QuickTime => Self::Video,
            AppIcon::Pages => Self::Document,
            AppIcon::Generic => Self::Generic,
        }
    }

    pub const fn from_file_kind(kind: FileKind) -> Self {
        match kind {
            FileKind::Folder => Self::Folder,
            FileKind::Pdf => Self::Pdf,
            FileKind::Image => Self::Photos,
            FileKind::Video => Self::Video,
            FileKind::Code => Self::Code,
            FileKind::Archive => Self::Archive,
            FileKind::Document | FileKind::Other => Self::Document,
        }
    }

    fn artwork(self) -> Option<&'static str> {
        use SystemGlyph::*;
        macro_rules! phosphor {
            ($name:literal) => {
                include_str!(concat!("../../assets/spotlight/phosphor/", $name, ".svg"))
            };
        }
        Some(match self {
            WinLeftHalf => phosphor!("arrow-left"),
            WinRightHalf => phosphor!("arrow-right"),
            WinTopHalf => phosphor!("arrow-up"),
            WinBottomHalf => phosphor!("arrow-down"),
            WinTopLeft => phosphor!("arrow-up-left"),
            WinTopRight => phosphor!("arrow-up-right"),
            WinBottomLeft => phosphor!("arrow-down-left"),
            WinBottomRight => phosphor!("arrow-down-right"),
            WinThirds => phosphor!("columns"),
            WinMaximize => phosphor!("arrows-out"),
            WinRestore => phosphor!("arrows-in"),
            WinCenter => phosphor!("frame-corners"),
            WinMinimize => phosphor!("minus"),
            WinClose => phosphor!("x"),
            WinNextDisplay => phosphor!("arrow-line-right"),
            WinPrevDisplay => phosphor!("arrow-line-left"),
            Apps => phosphor!("app-store-logo-bold"),
            Files | Folder | FolderOpen => phosphor!("folder"),
            Actions => phosphor!("stack-simple"),
            Clipboard => phosphor!("files"),
            Mic => phosphor!("microphone"),
            Copy => phosphor!("copy-fill"),
            Search => phosphor!("magnifying-glass"),
            WebSearch => phosphor!("globe"),
            GitHub => phosphor!("github-logo"),
            Ellipsis => phosphor!("dots-three-bold"),
            Pin => phosphor!("push-pin-fill"),
            Unpin => phosphor!("push-pin-slash"),
            OpenExternal => phosphor!("arrow-square-out"),
            Edit => phosphor!("pencil-simple"),
            Paste => phosphor!("clipboard-text"),
            Delete | RecycleBin => phosphor!("trash"),
            AdminShield => phosphor!("shield-check"),
            Warning => phosphor!("warning"),
            Add => phosphor!("plus"),
            Refresh => phosphor!("arrow-clockwise"),
            Settings => phosphor!("gear"),
            ShellCommand | Terminal => phosphor!("terminal-window"),
            Document => phosphor!("file-text"),
            Link | Quicklink => phosphor!("link"),
            Emoji => phosphor!("smiley"),
            Snippet => phosphor!("note-pencil"),
            OpenWindows => phosphor!("browsers"),
            Processes | TaskManager => phosphor!("cpu"),
            Calculator => phosphor!("calculator"),
            Clock => phosphor!("clock"),
            Generic => phosphor!("squares-four"),
            Preview => phosphor!("sidebar-simple"),
            _ => return None,
        })
    }
}

/// Unified native icon descriptor for Spotlight rows, tiles, previews, and actions.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum IconKey {
    /// Real Windows app / shortcut / UWP (`shell:AppsFolder\<AUMID>`, `.lnk`, `.exe`).
    AppPath {
        path: PathBuf,
        fallback: SystemGlyph,
    },
    /// Real Windows file or folder thumbnail, falling back to real shell file-type icon.
    FileThumb {
        path: Option<PathBuf>,
        ext: String,
        is_dir: bool,
    },
    /// Real Windows shell file-type icon by extension (e.g. `"pdf"`, `"rs"`) or folder.
    FileType { ext: String, is_dir: bool },
    /// Well-known Windows system app resolved via `shell:AppsFolder` / System32,
    /// falling back to a monochrome symbol until async extraction lands.
    SystemApp(AppIcon),
    /// Monochrome white `Segoe Fluent Icons` glyph (Action Panel, chips, controls).
    Glyph(SystemGlyph),
    /// Crisp rounded color swatch (Calculator color converter & Clipboard colors).
    Color([u8; 3]),
}

// ---------------------------------------------------------------------------
// Real Windows system app targets for well-known AppIcon variants
// ---------------------------------------------------------------------------

fn system_app_targets(icon: AppIcon) -> Option<&'static [&'static str]> {
    match icon {
        AppIcon::Settings | AppIcon::Display => Some(&[
            "shell:AppsFolder\\windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel",
            "C:\\Windows\\System32\\control.exe",
        ]),
        AppIcon::Screenshot => {
            Some(&["shell:AppsFolder\\Microsoft.ScreenSketch_8wekyb3d8bbwe!App"])
        }
        AppIcon::Calculator => Some(&[
            "shell:AppsFolder\\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
            "C:\\Windows\\System32\\calc.exe",
        ]),
        AppIcon::Clock => Some(&["shell:AppsFolder\\Microsoft.WindowsAlarms_8wekyb3d8bbwe!App"]),
        AppIcon::Terminal => Some(&[
            "shell:AppsFolder\\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
            "C:\\Windows\\System32\\cmd.exe",
        ]),
        AppIcon::Store => Some(&["shell:AppsFolder\\Microsoft.WindowsStore_8wekyb3d8bbwe!App"]),
        AppIcon::Photos | AppIcon::Preview => {
            Some(&["shell:AppsFolder\\Microsoft.Windows.Photos_8wekyb3d8bbwe!App"])
        }
        AppIcon::Notes => Some(&[
            "shell:AppsFolder\\Microsoft.WindowsNotepad_8wekyb3d8bbwe!App",
            "C:\\Windows\\System32\\notepad.exe",
        ]),
        AppIcon::Finder => Some(&[
            "shell:AppsFolder\\Microsoft.Windows.Explorer",
            "C:\\Windows\\explorer.exe",
        ]),
        AppIcon::TaskManager => Some(&["C:\\Windows\\System32\\taskmgr.exe"]),
        AppIcon::Browser => Some(&[
            "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
            "C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe",
        ]),
        _ => None,
    }
}

fn default_ext_for_kind(kind: FileKind) -> (&'static str, bool) {
    match kind {
        FileKind::Folder => ("", true),
        FileKind::Pdf => ("pdf", false),
        FileKind::Image => ("png", false),
        FileKind::Video => ("mp4", false),
        FileKind::Code => ("rs", false),
        FileKind::Archive => ("zip", false),
        FileKind::Document => ("txt", false),
        FileKind::Other => ("", false),
    }
}

// ---------------------------------------------------------------------------
// Bounded COM STA worker for non-blocking Windows Shell extraction
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum WorkerRequest {
    AppIcon(String),
    SystemApp(AppIcon),
    FileThumb(PathBuf),
    FileType { ext: String, is_dir: bool },
}

struct ThumbnailWorker {
    requests: mpsc::SyncSender<WorkerRequest>,
    ready: mpsc::Receiver<(WorkerRequest, Option<Pixmap>)>,
}

impl ThumbnailWorker {
    fn new() -> Self {
        let (requests, rx) = mpsc::sync_channel::<WorkerRequest>(64);
        let (tx, ready) = mpsc::sync_channel(32);
        std::thread::spawn(move || {
            if unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_err() {
                return;
            }
            struct CoGuard;
            impl Drop for CoGuard {
                fn drop(&mut self) {
                    unsafe { CoUninitialize() };
                }
            }
            let _co = CoGuard;

            for req in rx {
                let image = match &req {
                    WorkerRequest::AppIcon(target) => extract_app_icon(target),
                    WorkerRequest::SystemApp(app) => system_app_targets(*app)
                        .and_then(|targets| targets.iter().find_map(|t| extract_app_icon(t))),
                    WorkerRequest::FileThumb(path) => extract_file_thumb(path),
                    WorkerRequest::FileType { ext, is_dir } => extract_file_type_icon(ext, *is_dir),
                };
                if tx.send((req, image)).is_err() {
                    break;
                }
            }
        });
        Self { requests, ready }
    }
}

// ---------------------------------------------------------------------------
// IconBank — UI-thread cache + async Windows Shell dispatch
// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct IconBank {
    system_glyphs: HashMap<SystemGlyph, Arc<RenderImage>>,
    clip_gpui: HashMap<u64, Arc<RenderImage>>,
    t3: Option<Arc<RenderImage>>,

    worker: Option<ThumbnailWorker>,
    applications: HashMap<String, Option<Arc<RenderImage>>>,
    system_apps: HashMap<AppIcon, Option<Arc<RenderImage>>>,
    files: HashMap<PathBuf, Option<Arc<RenderImage>>>,
    file_types: HashMap<(String, bool), Option<Arc<RenderImage>>>,
}

impl IconBank {
    pub fn new() -> Self {
        Self::default()
    }

    /// Drains completed async Windows Shell extractions without blocking the UI thread.
    /// Returns `true` if at least one new icon or thumbnail landed and warrants a repaint.
    pub fn poll(&mut self) -> bool {
        let Some(worker) = &self.worker else {
            return false;
        };
        let mut updated = false;
        for (req, bitmap) in worker.ready.try_iter().take(8) {
            let img = bitmap.as_ref().map(pixmap_to_gpui);
            if img.is_some() {
                updated = true;
            }
            match req {
                WorkerRequest::AppIcon(target) => {
                    self.applications.insert(target, img);
                }
                WorkerRequest::SystemApp(icon) => {
                    self.system_apps.insert(icon, img);
                }
                WorkerRequest::FileThumb(path) => {
                    self.files.insert(path, img);
                }
                WorkerRequest::FileType { ext, is_dir } => {
                    self.file_types.insert((ext, is_dir), img);
                }
            }
        }
        updated
    }

    fn request_app_icon(&mut self, target: &str) -> Option<Arc<RenderImage>> {
        if target.is_empty() {
            return None;
        }
        if let Some(cached) = self.applications.get(target) {
            return cached.clone();
        }
        if self.applications.len() >= 384 {
            return None;
        }
        let worker = self.worker.get_or_insert_with(ThumbnailWorker::new);
        let key = target.to_owned();
        if worker
            .requests
            .try_send(WorkerRequest::AppIcon(key.clone()))
            .is_ok()
        {
            self.applications.insert(key, None);
        }
        None
    }

    fn request_system_app(&mut self, icon: AppIcon) -> Option<Arc<RenderImage>> {
        system_app_targets(icon)?;
        if let Some(cached) = self.system_apps.get(&icon) {
            return cached.clone();
        }
        let worker = self.worker.get_or_insert_with(ThumbnailWorker::new);
        if worker
            .requests
            .try_send(WorkerRequest::SystemApp(icon))
            .is_ok()
        {
            self.system_apps.insert(icon, None);
        }
        None
    }

    fn request_file_thumb(&mut self, path: &Path) -> Option<Arc<RenderImage>> {
        if let Some(cached) = self.files.get(path) {
            return cached.clone();
        }
        if self.files.len() >= 160 {
            return None;
        }
        let worker = self.worker.get_or_insert_with(ThumbnailWorker::new);
        if worker
            .requests
            .try_send(WorkerRequest::FileThumb(path.to_owned()))
            .is_ok()
        {
            self.files.insert(path.to_owned(), None);
        }
        None
    }

    fn request_file_type(&mut self, ext: &str, is_dir: bool) -> Option<Arc<RenderImage>> {
        let norm_ext = if is_dir {
            String::new()
        } else {
            ext.trim_start_matches('.').to_ascii_lowercase()
        };
        let key = (norm_ext.clone(), is_dir);
        if let Some(cached) = self.file_types.get(&key) {
            return cached.clone();
        }
        if self.file_types.len() >= 96 {
            return None;
        }
        let worker = self.worker.get_or_insert_with(ThumbnailWorker::new);
        if worker
            .requests
            .try_send(WorkerRequest::FileType {
                ext: norm_ext,
                is_dir,
            })
            .is_ok()
        {
            self.file_types.insert(key, None);
        }
        None
    }

    /// Unified non-blocking icon resolver for any `IconKey`.
    pub fn resolve_gpui(&mut self, key: &IconKey) -> Arc<RenderImage> {
        match key {
            IconKey::AppPath { path, fallback } => self
                .exe_icon_gpui(path)
                .unwrap_or_else(|| self.system_glyph_gpui(*fallback)),
            IconKey::FileThumb { path, ext, is_dir } => {
                if let Some(p) = path.as_deref()
                    && let Some(thumb) = self.request_file_thumb(p)
                {
                    return thumb;
                }
                self.file_type_gpui(ext, *is_dir)
            }
            IconKey::FileType { ext, is_dir } => self.file_type_gpui(ext, *is_dir),
            IconKey::SystemApp(app) => self.app_gpui(*app),
            IconKey::Glyph(glyph) => self.system_glyph_gpui(*glyph),
            IconKey::Color(_) => self.system_glyph_gpui(SystemGlyph::ColorSwatch),
        }
    }

    pub fn system_glyph_gpui(&mut self, glyph: SystemGlyph) -> Arc<RenderImage> {
        self.system_glyphs
            .entry(glyph)
            .or_insert_with(|| pixmap_to_gpui(&render_symbol(glyph)))
            .clone()
    }

    /// Real Windows Shell file-type or folder icon (async), with `Segoe Fluent Icons`
    /// fallback while extraction is in flight.
    pub fn file_type_gpui(&mut self, ext: &str, is_dir: bool) -> Arc<RenderImage> {
        if let Some(icon) = self.request_file_type(ext, is_dir) {
            return icon;
        }
        let fallback = if is_dir {
            SystemGlyph::Folder
        } else {
            match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
                "pdf" => SystemGlyph::Pdf,
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg" => {
                    SystemGlyph::Photos
                }
                "mp4" | "mov" | "mkv" | "webm" | "avi" => SystemGlyph::Video,
                "mp3" | "wav" | "flac" | "ogg" | "m4a" => SystemGlyph::Music,
                "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "go" | "c" | "cpp" | "h" | "json"
                | "toml" | "yaml" | "yml" | "html" | "css" => SystemGlyph::Code,
                "zip" | "7z" | "rar" | "tar" | "gz" => SystemGlyph::Archive,
                _ => SystemGlyph::Document,
            }
        };
        self.system_glyph_gpui(fallback)
    }

    /// Extracts a real Windows Shell icon for `.exe`, `.lnk`, or `shell:AppsFolder\<AUMID>`.
    pub fn exe_icon_gpui(&mut self, path: &Path) -> Option<Arc<RenderImage>> {
        self.request_app_icon(&path.to_string_lossy())
    }

    /// Backwards-compatible alias for [`Self::exe_icon_gpui`].
    pub fn extracted_app_gpui(&mut self, path: &Path) -> Option<Arc<RenderImage>> {
        self.exe_icon_gpui(path)
    }

    /// Genuine T3 AI provider brand badge for the Siri model picker.
    pub fn t3_badge(&mut self) -> Arc<RenderImage> {
        self.t3
            .get_or_insert_with(|| {
                let pm = Pixmap::decode_png(include_bytes!("../../assets/spotlight/t3.png"))
                    .expect("invalid t3 provider badge asset");
                pixmap_to_gpui(&pm)
            })
            .clone()
    }

    /// Resolves an `AppIcon` to its real Windows system app icon (via `shell:AppsFolder`
    /// or `System32`), or a monochrome symbol for pure commands
    /// and while async extraction is in flight.
    pub fn app_gpui(&mut self, icon: AppIcon) -> Arc<RenderImage> {
        if let Some(real) = self.request_system_app(icon) {
            return real;
        }
        self.system_glyph_gpui(SystemGlyph::from_app_icon(icon))
    }

    /// Real Windows Shell thumbnail for a file on disk, falling back to the real
    /// Windows Shell file-type/folder icon, then `Segoe Fluent Icons`.
    pub fn file_thumb_gpui(&mut self, file: &FileEntry) -> Arc<RenderImage> {
        if let Some(path) = file.path.as_deref()
            && let Some(bitmap) = self.request_file_thumb(path)
        {
            return bitmap;
        }
        let is_dir = file.kind == FileKind::Folder;
        let ext = if !file.ext.is_empty() {
            file.ext.as_str()
        } else {
            default_ext_for_kind(file.kind).0
        };
        if let Some(icon) = self.request_file_type(ext, is_dir) {
            return icon;
        }
        self.system_glyph_gpui(SystemGlyph::from_file_kind(file.kind))
    }

    /// Bitmap thumbnails and glyphs. Color swatches are rendered directly by the view.
    pub fn clipboard_preview_gpui(&mut self, item: &ClipboardItem) -> Arc<RenderImage> {
        if let Some(img) = self.clip_gpui.get(&item.id) {
            return img.clone();
        }
        let img = if let Some((w, h, rgba)) = item.preview_rgba.as_ref()
            && let Some(pm) = rgba_to_pixmap(*w, *h, rgba)
        {
            pixmap_to_gpui(&pm)
        } else {
            match item.kind {
                ClipboardKind::Color(_) => self.system_glyph_gpui(SystemGlyph::ColorSwatch),
                ClipboardKind::Url => self.system_glyph_gpui(SystemGlyph::Link),
                ClipboardKind::Image { .. } => self.system_glyph_gpui(SystemGlyph::Photos),
                ClipboardKind::Text => self.system_glyph_gpui(SystemGlyph::Document),
            }
        };
        if self.clip_gpui.len() >= 48 {
            self.clip_gpui.clear();
        }
        self.clip_gpui.insert(item.id, img.clone());
        img
    }
}

fn pixmap_to_gpui(pm: &Pixmap) -> Arc<RenderImage> {
    let mut bgra = pm.data().to_vec();
    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    let image = BgraImage::from_premultiplied_bgra(pm.width(), pm.height(), bgra)
        .expect("pixmap dimensions match buffer length");
    Arc::new(RenderImage::from_frames([ImageFrame {
        image,
        delay: Duration::ZERO,
    }]))
}

// ---------------------------------------------------------------------------
// Genuine Windows System Icon Font (`Segoe Fluent Icons` -> `Segoe MDL2 Assets`)
// ---------------------------------------------------------------------------

struct SystemIconFonts {
    fluent: Option<Vec<u8>>,
    mdl2: Option<Vec<u8>>,
}

static ICON_FONTS: OnceLock<SystemIconFonts> = OnceLock::new();

fn system_icon_fonts() -> &'static SystemIconFonts {
    ICON_FONTS.get_or_init(|| {
        let windir = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let fonts_dir = windir.join("Fonts");
        let fluent = std::fs::read(fonts_dir.join("SegoeIcons.ttf")).ok();
        let mdl2 = std::fs::read(fonts_dir.join("segmdl2.ttf")).ok();
        SystemIconFonts { fluent, mdl2 }
    })
}

struct FontPathRecorder {
    builder: PathBuilder,
}

impl OutlineBuilder for FontPathRecorder {
    fn move_to(&mut self, x: f32, y: f32) {
        self.builder.move_to(x, -y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.builder.line_to(x, -y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.builder.quad_to(x1, -y1, x, -y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.builder.cubic_to(x1, -y1, x2, -y2, x, -y);
    }
    fn close(&mut self) {
        self.builder.close();
    }
}

fn outline_system_glyph(ch: char) -> Option<(SkPath, ttf_parser::Rect, f32)> {
    let fonts = system_icon_fonts();
    for bytes in [fonts.fluent.as_deref(), fonts.mdl2.as_deref()]
        .into_iter()
        .flatten()
    {
        let Ok(face) = Face::parse(bytes, 0) else {
            continue;
        };
        let Some(gid) = face.glyph_index(ch) else {
            continue;
        };
        let mut recorder = FontPathRecorder {
            builder: PathBuilder::new(),
        };
        let Some(bbox) = face.outline_glyph(gid, &mut recorder) else {
            continue;
        };
        if let Some(path) = recorder.builder.finish() {
            let upem = f32::from(face.units_per_em()).max(1.0);
            return Some((path, bbox, upem));
        }
    }
    None
}

fn fill_font_glyph(
    pm: &mut Pixmap,
    ch: char,
    canvas_w_px: f32,
    canvas_h_px: f32,
    target_em_px: f32,
    max_box_px: f32,
    rgba: [u8; 4],
) -> bool {
    let Some((path, bbox, upem)) = outline_system_glyph(ch) else {
        return false;
    };
    let bw = f32::from(bbox.width()).max(1.0);
    let bh = f32::from(bbox.height()).max(1.0);
    let em_scale = target_em_px / upem;
    let fit_scale = max_box_px / bw.max(bh);
    let s = em_scale.min(fit_scale);

    // Font coordinates were Y-flipped during outline recording (`y' = -y`), so the
    // recorded bounding box spans [x_min..x_max] × [-y_max..-y_min].
    let cx = (f32::from(bbox.x_min) + f32::from(bbox.x_max)) * 0.5;
    let cy = -(f32::from(bbox.y_min) + f32::from(bbox.y_max)) * 0.5;
    let tx = canvas_w_px * 0.5 - cx * s;
    let ty = canvas_h_px * 0.5 - cy * s;

    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    paint.set_color_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]);
    pm.fill_path(
        &path,
        &paint,
        FillRule::Winding,
        Transform::from_scale(s, s).post_translate(tx, ty),
        None,
    );
    true
}

// ---------------------------------------------------------------------------
// Surface & glyph rendering helpers (@2× crisp retina resolution)
// ---------------------------------------------------------------------------

fn render_symbol(glyph: SystemGlyph) -> Pixmap {
    if let Some(svg) = glyph.artwork() {
        let svg = svg.replace("currentColor", "#fff");
        if let Ok(tree) =
            resvg::usvg::Tree::from_str(&svg, &Default::default(), &Default::default())
        {
            let mut pm = Pixmap::new(72, 72).unwrap();
            let scale = 72.0 / tree.size().width();
            resvg::render(&tree, Transform::from_scale(scale, scale), &mut pm.as_mut());
            return pm;
        }
    }
    render_monochrome_glyph(glyph, 36, 36, 28.0)
}

/// Renders a monochrome white `Segoe Fluent Icons` glyph on a transparent canvas (`@2×`).
fn render_monochrome_glyph(
    glyph: SystemGlyph,
    width_pt: u32,
    height_pt: u32,
    glyph_pt: f32,
) -> Pixmap {
    let w_px = (width_pt * 2).max(2);
    let h_px = (height_pt * 2).max(2);
    let mut pm = Pixmap::new(w_px, h_px).unwrap();
    let max_box = (w_px.min(h_px) as f32 - 4.0).max(8.0);
    fill_font_glyph(
        &mut pm,
        glyph.codepoint(),
        w_px as f32,
        h_px as f32,
        glyph_pt * 2.0,
        max_box,
        [255, 255, 255, 255],
    );
    pm
}

/// Converts real captured clipboard RGBA pixels into a premultiplied `Pixmap`.
fn rgba_to_pixmap(w: u32, h: u32, rgba: &[u8]) -> Option<Pixmap> {
    if w == 0 || h == 0 || w > 2048 || h > 2048 {
        return None;
    }
    let expected = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    if rgba.len() < expected {
        return None;
    }
    let mut pm = Pixmap::new(w, h)?;
    for (src, dst) in rgba[..expected]
        .as_chunks::<4>()
        .0
        .iter()
        .zip(pm.data_mut().as_chunks_mut::<4>().0)
    {
        let a = src[3] as u16;
        dst[0] = ((src[0] as u16 * a) / 255) as u8;
        dst[1] = ((src[1] as u16 * a) / 255) as u8;
        dst[2] = ((src[2] as u16 * a) / 255) as u8;
        dst[3] = src[3];
    }
    Some(pm)
}

// ---------------------------------------------------------------------------
// Native Windows Shell Icon & Thumbnail Extraction
// ---------------------------------------------------------------------------

struct BmpGuard(HBITMAP);
impl Drop for BmpGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteObject(self.0.into());
            }
        }
    }
}

struct IconGuard(HICON);
impl Drop for IconGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DestroyIcon(self.0);
            }
        }
    }
}

struct DcGuard(HDC);
impl Drop for DcGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = ReleaseDC(None, self.0);
            }
        }
    }
}

fn is_shell_uri(target: &str) -> bool {
    let bytes = target.as_bytes();
    bytes.len() >= 6 && bytes[..6].eq_ignore_ascii_case(b"shell:")
}

/// Extracts a real Windows icon for `.exe`, `.lnk`, or `shell:AppsFolder\<AUMID>`.
fn extract_app_icon(target: &str) -> Option<Pixmap> {
    app_icon(target, 80)
}

/// The same, from a picture that is at least `side` pixels large if there is one.
pub(crate) fn app_icon(target: &str, side: i32) -> Option<Pixmap> {
    if let Some(pm) = shell_item_image(target, true, side) {
        return Some(pm);
    }
    if !is_shell_uri(target) {
        if let Some(pm) = shgetfileinfo_icon(target, FILE_FLAGS_AND_ATTRIBUTES(0), false) {
            return Some(pm);
        }
        if let Some(pm) = extract_icon_ex(target) {
            return Some(pm);
        }
    }
    None
}

/// Extracts a real aspect-correct Windows Shell thumbnail (or shell icon fallback).
fn extract_file_thumb(path: &Path) -> Option<Pixmap> {
    let target = path.to_string_lossy();
    if let Some(pm) = shell_item_image(&target, false, 136) {
        return Some(pm);
    }
    let is_dir = path.is_dir();
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    extract_file_type_icon(ext, is_dir)
}

/// Extracts the genuine Windows Shell file-type icon for an extension or folder
/// without touching disk (`SHGFI_USEFILEATTRIBUTES`).
fn extract_file_type_icon(ext: &str, is_dir: bool) -> Option<Pixmap> {
    if is_dir {
        shgetfileinfo_icon("folder", FILE_ATTRIBUTE_DIRECTORY, true)
    } else {
        let clean = ext.trim_start_matches('.');
        let dummy = if clean.is_empty() {
            "file".to_owned()
        } else {
            format!("file.{clean}")
        };
        shgetfileinfo_icon(&dummy, FILE_ATTRIBUTE_NORMAL, true)
    }
}

fn shell_item_image(target: &str, icon_only: bool, side: i32) -> Option<Pixmap> {
    let parsing_name = if is_shell_uri(target) {
        HSTRING::from(target)
    } else {
        let abs = std::path::absolute(Path::new(target)).ok()?;
        HSTRING::from(abs.as_os_str())
    };
    let item: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(PCWSTR(parsing_name.as_ptr()), None).ok()? };
    let flags = if icon_only {
        SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK
    } else {
        SIIGBF(0)
    };
    let bitmap = unsafe { item.GetImage(SIZE { cx: side, cy: side }, flags).ok()? };
    let _guard = BmpGuard(bitmap);
    hbitmap_to_pixmap(bitmap)
}

fn shgetfileinfo_icon(
    name: &str,
    attrs: FILE_FLAGS_AND_ATTRIBUTES,
    use_file_attrs: bool,
) -> Option<Pixmap> {
    let wide = HSTRING::from(name);
    let base_flag = if use_file_attrs {
        SHGFI_USEFILEATTRIBUTES
    } else {
        windows::Win32::UI::Shell::SHGFI_FLAGS(0)
    };

    // First try the 48×48 extra-large system image list for crisp HiDPI rendering.
    let mut info = SHFILEINFOW::default();
    let res = unsafe {
        SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            attrs,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX | base_flag,
        )
    };
    if res != 0
        && let Ok(list) = unsafe { SHGetImageList::<IImageList>(SHIL_EXTRALARGE as i32) }
        && let Ok(hicon) = unsafe { list.GetIcon(info.iIcon, ILD_TRANSPARENT.0) }
    {
        let _guard = IconGuard(hicon);
        if let Some(pm) = hicon_to_pixmap(hicon) {
            return Some(pm);
        }
    }

    // Fallback to standard 32×32 SHGetFileInfoW icon.
    let mut info = SHFILEINFOW::default();
    let res = unsafe {
        SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            attrs,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON | base_flag,
        )
    };
    if res != 0 && !info.hIcon.is_invalid() {
        let _guard = IconGuard(info.hIcon);
        return hicon_to_pixmap(info.hIcon);
    }
    None
}

fn extract_icon_ex(path: &str) -> Option<Pixmap> {
    let abs = std::path::absolute(Path::new(path)).ok()?;
    let wide = HSTRING::from(abs.as_os_str());
    let mut large = HICON::default();
    let count = unsafe { ExtractIconExW(PCWSTR(wide.as_ptr()), 0, Some(&mut large), None, 1) };
    if count == 0 || large.is_invalid() {
        return None;
    }
    let _guard = IconGuard(large);
    hicon_to_pixmap(large)
}

fn read_dib_bgra(bitmap: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    let mut bmp = BITMAP::default();
    let got = unsafe {
        GetObjectW(
            bitmap.into(),
            size_of::<BITMAP>() as i32,
            Some((&raw mut bmp).cast()),
        )
    };
    if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 || bmp.bmWidth > 512 || bmp.bmHeight > 512
    {
        return None;
    }
    let (w, h) = (bmp.bmWidth as u32, bmp.bmHeight as u32);
    let mut bi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32), // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bgra = vec![0u8; (w * h * 4) as usize];
    let dc = DcGuard(unsafe { GetDC(None) });
    let lines = unsafe {
        GetDIBits(
            dc.0,
            bitmap,
            0,
            h,
            Some(bgra.as_mut_ptr().cast()),
            &mut bi,
            DIB_RGB_COLORS,
        )
    };
    if lines <= 0 {
        return None;
    }
    Some((w, h, bgra))
}

fn hbitmap_to_pixmap(bitmap: HBITMAP) -> Option<Pixmap> {
    let (w, h, bgra) = read_dib_bgra(bitmap)?;
    let has_alpha = bgra.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
    let has_rgb = bgra
        .as_chunks::<4>()
        .0
        .iter()
        .any(|p| p[0] != 0 || p[1] != 0 || p[2] != 0);
    if !has_alpha && !has_rgb {
        return None;
    }
    let mut pm = Pixmap::new(w, h)?;
    for (s, d) in bgra
        .as_chunks::<4>()
        .0
        .iter()
        .zip(pm.data_mut().as_chunks_mut::<4>().0.iter_mut())
    {
        let a = if has_alpha { s[3] } else { 255 };
        // Shell bitmaps are premultiplied BGRA or opaque BGRX.
        d[0] = s[2].min(a);
        d[1] = s[1].min(a);
        d[2] = s[0].min(a);
        d[3] = a;
    }
    Some(pm)
}

fn hicon_to_pixmap(hicon: HICON) -> Option<Pixmap> {
    let mut info = ICONINFO::default();
    unsafe { GetIconInfo(hicon, &mut info).ok()? };
    let _color_guard = BmpGuard(info.hbmColor);
    let _mask_guard = BmpGuard(info.hbmMask);

    if info.hbmColor.is_invalid() {
        return None;
    }
    let (w, h, color_bgra) = read_dib_bgra(info.hbmColor)?;
    let has_alpha = color_bgra.as_chunks::<4>().0.iter().any(|p| p[3] != 0);

    let mask_bgra = if !has_alpha && !info.hbmMask.is_invalid() {
        read_dib_bgra(info.hbmMask).and_then(
            |(mw, mh, buf)| {
                if mw == w && mh == h { Some(buf) } else { None }
            },
        )
    } else {
        None
    };

    let mut pm = Pixmap::new(w, h)?;
    let mut any_visible = false;
    for (idx, (s, d)) in color_bgra
        .as_chunks::<4>()
        .0
        .iter()
        .zip(pm.data_mut().as_chunks_mut::<4>().0.iter_mut())
        .enumerate()
    {
        let a = if has_alpha {
            s[3]
        } else if let Some(mask) = &mask_bgra {
            // In Win32 icon AND masks, 0x00 means opaque and 0xFF means transparent.
            if mask[idx * 4] == 0 { 255 } else { 0 }
        } else {
            255
        };
        if a != 0 {
            any_visible = true;
        }
        // GDI 32bpp icon bitmaps store straight (unpremultiplied) BGRA.
        let a16 = a as u16;
        d[0] = ((s[2] as u16 * a16) / 255) as u8;
        d[1] = ((s[1] as u16 * a16) / 255) as u8;
        d[2] = ((s[0] as u16 * a16) / 255) as u8;
        d[3] = a;
    }
    any_visible.then_some(pm)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segoe_fluent_font_is_loaded_and_all_system_glyphs_render() {
        let fonts = system_icon_fonts();
        assert!(
            fonts.fluent.is_some() || fonts.mdl2.is_some(),
            "Expected Windows Segoe Fluent Icons or Segoe MDL2 Assets font"
        );
        for &glyph in SystemGlyph::ALL {
            let mono = render_monochrome_glyph(glyph, 24, 24, 18.0);
            assert!(
                mono.pixels().iter().any(|p| p.alpha() > 160),
                "SystemGlyph::{glyph:?} (U+{:04X}) produced no visible pixels",
                glyph.codepoint() as u32
            );
            assert!(
                mono.pixels().iter().any(|p| p.alpha() == 0),
                "SystemGlyph::{glyph:?} has no transparent background"
            );
        }
    }

    #[test]
    fn bundled_symbols_are_visible_on_transparent_backgrounds() {
        for &glyph in SystemGlyph::ALL.iter().chain(&[SystemGlyph::Preview]) {
            if let Some(svg) = glyph.artwork() {
                resvg::usvg::Tree::from_str(svg, &Default::default(), &Default::default()).unwrap();
                let art = render_symbol(glyph);
                assert!(
                    art.pixels()
                        .iter()
                        .any(|p| p.alpha() > 180 && p.red() > 180),
                    "{glyph:?}"
                );
                assert!(art.pixels().iter().any(|p| p.alpha() == 0), "{glyph:?}");
            }
        }
    }

    #[test]
    fn clipboard_rgba_renders_cleanly() {
        let rgba = [
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 128,
        ];
        let pm = rgba_to_pixmap(2, 2, &rgba).expect("clipboard rgba renders");
        assert_eq!((pm.width(), pm.height()), (2, 2));
        let p0 = pm.pixel(0, 0).unwrap();
        assert_eq!(
            (p0.red(), p0.green(), p0.blue(), p0.alpha()),
            (255, 0, 0, 255)
        );
        assert!(rgba_to_pixmap(0, 2, &rgba).is_none());
        assert!(rgba_to_pixmap(2, 2, &[0u8; 4]).is_none());
    }

    #[test]
    fn icon_bank_resolves_non_blocking_and_polls_async_updates() {
        let mut bank = IconBank::new();
        let keys = [
            IconKey::AppPath {
                path: PathBuf::from(r"C:\Windows\explorer.exe"),
                fallback: SystemGlyph::Folder,
            },
            IconKey::FileThumb {
                path: Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")),
                ext: "toml".into(),
                is_dir: false,
            },
            IconKey::FileType {
                ext: "pdf".into(),
                is_dir: false,
            },
            IconKey::SystemApp(AppIcon::Settings),
            IconKey::Glyph(SystemGlyph::WinLeftHalf),
            IconKey::Glyph(SystemGlyph::Pin),
            IconKey::Color([12, 180, 240]),
        ];
        for key in &keys {
            let _ = bank.resolve_gpui(key);
        }
        let mut landed = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(6);
        while std::time::Instant::now() < deadline {
            if bank.poll() {
                landed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            landed,
            "Expected IconBank async shell worker to deliver at least one icon"
        );
    }

    #[test]
    fn icons_source_uses_zero_macos_png_assets() {
        let src = include_str!("icons.rs");
        for forbidden in [
            "display.png",
            "messages.png",
            "calendar.png",
            "clock.png",
            "notes.png",
            "mail.png",
            "finder.png",
            "terminal.png",
            "store.png",
            "pages.png",
            "music.png",
            "preview.png",
            "quicktime.png",
            "desktop.png",
            "recording.png",
            "movie.png",
            "results.png",
        ] {
            // Only the test's own list may contain these literals; no include_bytes! may.
            assert!(
                !src.contains(&format!("assets/spotlight/{forbidden}")),
                "Disallowed macOS asset referenced: {forbidden}"
            );
        }
        assert!(src.contains("assets/spotlight/t3.png"));
    }

    #[test]
    fn shell_extracts_real_windows_uwp_exe_and_file_type_icons() {
        let worker = ThumbnailWorker::new();
        let requests = [
            WorkerRequest::AppIcon(
                "shell:AppsFolder\\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".into(),
            ),
            WorkerRequest::AppIcon(
                "shell:AppsFolder\\windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel"
                    .into(),
            ),
            WorkerRequest::AppIcon(r"C:\Windows\explorer.exe".into()),
            WorkerRequest::FileType {
                ext: "pdf".into(),
                is_dir: false,
            },
            WorkerRequest::FileType {
                ext: String::new(),
                is_dir: true,
            },
            WorkerRequest::FileThumb(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")),
        ];
        for req in requests {
            worker.requests.try_send(req.clone()).unwrap();
            let (got, pixels) = worker.ready.recv_timeout(Duration::from_secs(8)).unwrap();
            assert_eq!(got, req);
            let pm = pixels.unwrap_or_else(|| panic!("no native Windows Shell image for {got:?}"));
            assert!(
                pm.pixels().iter().any(|p| p.alpha() > 0),
                "blank Shell image for {got:?}"
            );
        }
    }
}
