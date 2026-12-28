//! Real Windows OS & Shell operations for Spotlight (zero stubs).
//!
//! Covers:
//! - Previous foreground window capture & direct `SendInput` Ctrl+V paste
//! - UWP / Store (`shell:AppsFolder`) + Start Menu `.lnk` app discovery
//! - Open Windows enumeration (filtering `DWMWA_CLOAKED`, tool & shell windows) & control
//! - Running Processes enumeration (with memory & exe path) & safe termination
//! - Context file/app operations (open, AUMID, URL, run as admin, reveal in Explorer,
//!   open-with dialog, terminal here, `CF_HDROP` copy, Recycle Bin trash, validated rename,
//!   fast UTF-8 preview, metadata summary)
//! - System, media keys, power actions, Explorer restart, shell command runner, local IPs,
//!   clipboard DIB image writer, and RGBA PNG export to Desktop.

use std::{
    collections::{HashMap, HashSet},
    ffi::c_void,
    fs,
    io::Read,
    mem::size_of,
    net::UdpSocket,
    os::windows::{ffi::OsStrExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tiny_skia::{IntSize, Pixmap};
use windows::{
    Networking::Connectivity::NetworkInformation,
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND, LPARAM, MAX_PATH, POINT, WPARAM},
        Graphics::{
            Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
            Gdi::{BI_RGB, BITMAPINFOHEADER},
        },
        System::{
            Com::{
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree,
                CoUninitialize,
            },
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock},
            Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT},
            Power::SetSuspendState,
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Shutdown::LockWorkStation,
            Threading::{
                AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId, OpenProcess,
                PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
                QueryFullProcessImageNameW, TerminateProcess,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{
                INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
                SendInput, VIRTUAL_KEY, VK_CONTROL, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE,
                VK_MEDIA_PREV_TRACK, VK_MENU, VK_SHIFT, VK_V, VK_VOLUME_DOWN, VK_VOLUME_MUTE,
                VK_VOLUME_UP,
            },
            Shell::{
                BHID_EnumItems, DROPFILES, FILEOPERATION_FLAGS, FO_DELETE, FOF_ALLOWUNDO,
                FOF_NOERRORUI, FOF_SILENT, FOLDERID_AppsFolder, IEnumShellItems, IShellItem,
                KF_FLAG_DEFAULT, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
                SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHEmptyRecycleBinW,
                SHFILEOPSTRUCTW, SHFileOperationW, SHGetKnownFolderItem, SIGDN_FILESYSPATH,
                SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING, ShellExecuteExW, ShellExecuteW,
            },
            WindowsAndMessaging::{
                BringWindowToTop, EnumWindows, GW_HWNDNEXT, GW_OWNER, GWL_EXSTYLE, GetClassNameW,
                GetForegroundWindow, GetTopWindow, GetWindow, GetWindowLongW, GetWindowTextLengthW,
                GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
                PostMessageW, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SW_SHOWNORMAL, SetForegroundWindow,
                ShowWindow, WM_CLOSE, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
            },
        },
    },
    core::{BOOL, HSTRING, PCWSTR, PWSTR},
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Windows shell & Glass Shell window class names that should never be targeted for
/// window management, direct paste, or listed as user application windows.
const IGNORED_WINDOW_CLASSES: &[&str] = &[
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Progman",
    "WorkerW",
    "DV2ControlHost",
    "Windows.UI.Core.CoreWindow",
    "Shell_InputSwitchTopLevelWindow",
    "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "Xaml_WindowedPopupClass",
    "GlassShell.Bar",
    "GlassShell.Scene",
];

/// Critical Windows system processes that must never be terminated.
const PROTECTED_PROCESSES: &[&str] = &[
    "system",
    "system idle process",
    "registry",
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "lsass.exe",
    "lsaiso.exe",
    "svchost.exe",
    "dwm.exe",
    "fontdrvhost.exe",
    "memory compression",
    "sihost.exe",
    "ntoskrnl.exe",
    "securityhealthservice.exe",
    "msmpeng.exe",
    "glass-shell.exe",
];

// ---------------------------------------------------------------------------
// Public Types
// ---------------------------------------------------------------------------

/// An installed Windows application discovered from `shell:AppsFolder` (UWP/Store/Win32)
/// or Start Menu `.lnk` shortcuts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredApp {
    pub name: String,
    /// Launchable target: either `shell:AppsFolder\<AUMID>` or full `.lnk`/`.exe` path.
    pub launch_target: String,
    /// Present for `shell:AppsFolder` entries (AUMID or AppsFolder parsing name).
    pub aumid: Option<String>,
    /// Filesystem `.lnk` or `.exe` path when available (for Show in Explorer, Copy Path, Run as Admin).
    pub exe_or_lnk_path: Option<PathBuf>,
    /// Best identifier for `IShellItemImageFactory` icon extraction.
    pub icon_source_path: String,
    /// True if launched via `shell:AppsFolder\<AUMID>` without a direct Win32 `.exe`/`.lnk` file.
    pub is_uwp: bool,
}

/// A real visible top-level application window on the Windows desktop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenWindow {
    pub hwnd: isize,
    pub pid: u32,
    pub title: String,
    pub process_name: String,
    pub exe_path: Option<PathBuf>,
    pub is_minimized: bool,
}

/// A deduplicated running process group (aggregated across child/worker PIDs sharing the image name).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningProcess {
    pub name: String,
    pub display_name: String,
    pub pids: Vec<u32>,
    pub exe_path: Option<PathBuf>,
    pub memory_bytes: u64,
    pub window_hwnd: Option<isize>,
    pub is_protected: bool,
}

/// Metadata summary for the Spotlight File Inspector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileMetadataSummary {
    pub size_bytes: u64,
    pub size_label: String,
    pub modified_epoch_secs: Option<u64>,
    pub modified_label: String,
    pub kind_label: String,
    pub is_dir: bool,
    pub readonly: bool,
}

/// Global media & volume hardware keys synthesized via `SendInput`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaKey {
    PlayPause,
    Next,
    Prev,
    VolumeUp,
    VolumeDown,
    #[allow(dead_code)]
    Mute,
}

/// System power state actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PowerAction {
    Lock,
    Sleep,
    Restart,
    Shutdown,
}

/// Captured output from a silent shell command execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellCommandOutput {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
    pub combined: String,
}

// ---------------------------------------------------------------------------
// RAII helpers
// ---------------------------------------------------------------------------

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn init_sta() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        Self {
            should_uninit: hr.is_ok(),
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

/// The clipboard, open. Windows opens it for a second thread of this process as well, and what
/// one of them reads is freed when the other closes it, so only one may have it here.
pub(crate) struct ClipboardGuard {
    _alone: std::sync::MutexGuard<'static, ()>,
}

impl ClipboardGuard {
    pub(crate) fn open() -> Option<Self> {
        static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let alone = ALONE.lock().unwrap_or_else(|own| own.into_inner());
        for _ in 0..5 {
            if unsafe { OpenClipboard(None).is_ok() } {
                return Some(Self { _alone: alone });
            }
            thread::sleep(Duration::from_millis(8));
        }
        None
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn pwstr_to_string_and_free(pwstr: PWSTR) -> Option<String> {
    if pwstr.0.is_null() {
        return None;
    }
    let s = unsafe { pwstr.to_string().ok() };
    unsafe {
        CoTaskMemFree(Some(pwstr.0.cast()));
    }
    s
}

// ---------------------------------------------------------------------------
// Foreground Window Capture & Direct Paste
// ---------------------------------------------------------------------------

/// Capture the real active foreground window right before Spotlight opens.
///
/// Ignores Spotlight's own HWND, its owner/bar HWND, any window belonging to our own
/// process, and Windows shell/taskbar/desktop windows. If the foreground window is
/// currently our own shell bar (e.g. user clicked the menu bar Spotlight icon), walks
/// the top-level Z-order to recover the real application window immediately beneath.
pub fn capture_previous_foreground_window(
    spotlight_hwnd: isize,
    owner_hwnd: isize,
) -> Option<isize> {
    let my_pid = unsafe { GetCurrentProcessId() };
    let fg = unsafe { GetForegroundWindow() };
    let fg_raw = fg.0 as isize;
    if fg_raw != 0
        && fg_raw != spotlight_hwnd
        && fg_raw != owner_hwnd
        && is_eligible_user_window(fg, my_pid)
    {
        return Some(fg_raw);
    }

    // Fallback: walk Z-order from the top to find the most recently active real app window.
    unsafe {
        let mut cur = GetTopWindow(None).ok()?;
        let mut guard = 0usize;
        while !cur.0.is_null() && guard < 256 {
            guard += 1;
            let raw = cur.0 as isize;
            if raw != spotlight_hwnd
                && raw != owner_hwnd
                && is_eligible_user_window(cur, my_pid)
                && !IsIconic(cur).as_bool()
            {
                return Some(raw);
            }
            match GetWindow(cur, GW_HWNDNEXT) {
                Ok(next) if !next.0.is_null() => cur = next,
                _ => break,
            }
        }
    }
    None
}

/// Whether `hwnd` is a valid, non-shell, non-cloaked user application window (not our own process).
pub fn is_valid_target_window(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let my_pid = unsafe { GetCurrentProcessId() };
    is_eligible_user_window(HWND(hwnd as *mut _), my_pid)
}

fn is_window_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as u32,
        )
        .is_ok()
    };
    ok && cloaked != 0
}

fn window_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

fn window_title(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len + 1) as usize];
    let read = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if read <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..read as usize])
            .trim()
            .to_string()
    }
}

fn is_eligible_user_window(hwnd: HWND, my_pid: u32) -> bool {
    unsafe {
        if hwnd.0.is_null() || !IsWindow(Some(hwnd)).as_bool() || !IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == my_pid {
            return false;
        }

        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 || (ex_style & WS_EX_NOACTIVATE.0) != 0 {
            return false;
        }
        // Skip owned popups unless explicitly marked WS_EX_APPWINDOW.
        let owner = GetWindow(hwnd, GW_OWNER).ok();
        if owner.is_some_and(|o| !o.0.is_null()) && (ex_style & WS_EX_APPWINDOW.0) == 0 {
            return false;
        }
        if is_window_cloaked(hwnd) {
            return false;
        }

        let class = window_class_name(hwnd);
        if IGNORED_WINDOW_CLASSES
            .iter()
            .any(|ignored| class.eq_ignore_ascii_case(ignored))
        {
            return false;
        }

        !window_title(hwnd).is_empty()
    }
}

/// Write UTF-16 text to the Windows clipboard (`CF_UNICODETEXT`).
pub fn write_text_to_clipboard(text: &str) -> bool {
    let Some(_guard) = ClipboardGuard::open() else {
        return false;
    };
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * 2;
    unsafe {
        if EmptyClipboard().is_err() {
            return false;
        }
        let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) else {
            return false;
        };
        let dst = GlobalLock(hmem);
        if dst.is_null() {
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr() as *const c_void, dst, byte_len);
        let _ = GlobalUnlock(hmem);
        SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(hmem.0))).is_ok()
    }
}

/// Write straight-alpha top-down RGBA pixels to the Windows clipboard as a 32-bit bottom-up `CF_DIB`.
pub fn write_image_to_clipboard(width: u32, height: u32, rgba: &[u8]) -> bool {
    if width == 0 || height == 0 || rgba.len() < (width as usize) * (height as usize) * 4 {
        return false;
    }
    let Some(_guard) = ClipboardGuard::open() else {
        return false;
    };

    let header = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width as i32,
        biHeight: height as i32, // bottom-up DIB for universal Windows app compatibility
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: width.saturating_mul(height).saturating_mul(4),
        ..Default::default()
    };

    let header_bytes = size_of::<BITMAPINFOHEADER>();
    let pixel_bytes = (width as usize) * (height as usize) * 4;
    let total_bytes = header_bytes + pixel_bytes;

    unsafe {
        if EmptyClipboard().is_err() {
            return false;
        }
        let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, total_bytes) else {
            return false;
        };
        let dst = GlobalLock(hmem) as *mut u8;
        if dst.is_null() {
            return false;
        }
        std::ptr::copy_nonoverlapping(
            (&header as *const BITMAPINFOHEADER) as *const u8,
            dst,
            header_bytes,
        );
        let pix_dst = std::slice::from_raw_parts_mut(dst.add(header_bytes), pixel_bytes);
        let row_bytes = (width as usize) * 4;
        for y in 0..height as usize {
            let src_row = (height as usize - 1 - y) * row_bytes;
            let dst_row = y * row_bytes;
            for x in 0..width as usize {
                let s = src_row + x * 4;
                let d = dst_row + x * 4;
                pix_dst[d] = rgba[s + 2]; // B
                pix_dst[d + 1] = rgba[s + 1]; // G
                pix_dst[d + 2] = rgba[s]; // R
                pix_dst[d + 3] = rgba[s + 3]; // A
            }
        }
        let _ = GlobalUnlock(hmem);
        SetClipboardData(CF_DIB.0 as u32, Some(HANDLE(hmem.0))).is_ok()
    }
}

/// Write `text` to the clipboard, then after Spotlight dismisses (~45ms), restore focus to
/// `target_hwnd` (or `previous_foreground_hwnd()`) and synthesize `Ctrl+V` via `SendInput`.
pub fn paste_text_to_window(target_hwnd: Option<isize>, text: &str) -> Result<(), String> {
    if !write_text_to_clipboard(text) {
        return Err("Could not write text to clipboard".to_string());
    }
    paste_clipboard_to_window(target_hwnd)
}

/// Write RGBA image to clipboard as `CF_DIB`, then focus `target_hwnd` and send `Ctrl+V`.
#[allow(dead_code)]
pub fn paste_image_to_window(
    target_hwnd: Option<isize>,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<(), String> {
    if !write_image_to_clipboard(width, height, rgba) {
        return Err("Could not write image to clipboard".to_string());
    }
    paste_clipboard_to_window(target_hwnd)
}

/// Restore/focus `target_hwnd` (falling back to `previous_foreground_hwnd()`) after a short delay
/// for Spotlight dismissal, then synthesize `Ctrl+V` via `SendInput`.
pub fn paste_clipboard_to_window(target_hwnd: Option<isize>) -> Result<(), String> {
    let resolved = target_hwnd
        .filter(|&h| h != 0 && is_valid_target_window(h))
        .or_else(super::previous_foreground_hwnd);

    thread::spawn(move || {
        // Give Spotlight time to hide and release foreground cleanly.
        thread::sleep(Duration::from_millis(48));
        if let Some(hwnd) = resolved {
            let _ = focus_window(hwnd);
            thread::sleep(Duration::from_millis(28));
        }
        send_ctrl_v();
    });

    Ok(())
}

fn send_ctrl_v() {
    let inputs = [
        // Release Alt/Shift in case the user used a modified Enter/shortcut to trigger paste.
        key_input(VK_MENU, KEYEVENTF_KEYUP),
        key_input(VK_SHIFT, KEYEVENTF_KEYUP),
        key_input(VK_CONTROL, Default::default()),
        key_input(VK_V, Default::default()),
        key_input(VK_V, KEYEVENTF_KEYUP),
        key_input(VK_CONTROL, KEYEVENTF_KEYUP),
    ];
    unsafe {
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

fn key_input(
    vk: VIRTUAL_KEY,
    flags: windows::Win32::UI::Input::KeyboardAndMouse::KEYBD_EVENT_FLAGS,
) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Encode straight-alpha RGBA pixels to a PNG file at `path`.
fn save_rgba_png_to_path(width: u32, height: u32, rgba: &[u8], path: &Path) -> Result<(), String> {
    if width == 0 || height == 0 || rgba.len() < (width as usize) * (height as usize) * 4 {
        return Err("Invalid image dimensions".to_string());
    }
    let size = IntSize::from_wh(width, height).ok_or_else(|| "Invalid PNG size".to_string())?;
    let mut premul = Vec::with_capacity((width as usize) * (height as usize) * 4);
    for px in rgba
        .as_chunks::<4>()
        .0
        .iter()
        .take((width as usize) * (height as usize))
    {
        let a = px[3] as u16;
        if a == 255 {
            premul.extend_from_slice(px);
        } else if a == 0 {
            premul.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            premul.push(((px[0] as u16 * a + 127) / 255) as u8);
            premul.push(((px[1] as u16 * a + 127) / 255) as u8);
            premul.push(((px[2] as u16 * a + 127) / 255) as u8);
            premul.push(px[3]);
        }
    }
    let pixmap =
        Pixmap::from_vec(premul, size).ok_or_else(|| "Failed to build PNG pixmap".to_string())?;
    pixmap
        .save_png(path)
        .map_err(|e| format!("Failed to save PNG: {e}"))
}

/// Encode straight-alpha RGBA pixels to PNG and save to the user's Desktop.
pub fn save_rgba_png_to_desktop(
    width: u32,
    height: u32,
    rgba: &[u8],
    stem_prefix: &str,
) -> Result<PathBuf, String> {
    let desktop =
        user_desktop_dir().ok_or_else(|| "Could not locate Desktop folder".to_string())?;
    let safe_prefix: String = stem_prefix
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let prefix = if safe_prefix.is_empty() {
        "Clipboard"
    } else {
        safe_prefix.as_str()
    };
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let mut path = desktop.join(format!("{prefix}-{ts}.png"));
    let mut counter = 1u32;
    while path.exists() && counter < 100 {
        path = desktop.join(format!("{prefix}-{ts}-{counter}.png"));
        counter += 1;
    }

    save_rgba_png_to_path(width, height, rgba, &path)?;
    Ok(path)
}

fn user_desktop_dir() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from)?;
    let onedrive_desktop = home.join("OneDrive").join("Desktop");
    if onedrive_desktop.is_dir() {
        return Some(onedrive_desktop);
    }
    let desktop = home.join("Desktop");
    if desktop.is_dir() {
        return Some(desktop);
    }
    Some(home)
}

// ---------------------------------------------------------------------------
// UWP / Store (`shell:AppsFolder`) + Start Menu Discovery
// ---------------------------------------------------------------------------

/// Enumerate all installed Windows apps from both `shell:AppsFolder` (UWP/Store/packaged/Win32)
/// and Start Menu `.lnk` shortcuts, deduplicated cleanly by normalized app name and launch target.
pub fn discover_installed_apps() -> Vec<DiscoveredApp> {
    let mut out = Vec::new();
    let mut seen_names: HashSet<String> = HashSet::new();
    let mut seen_targets: HashSet<String> = HashSet::new();

    // 1. Start Menu shortcuts first so Win32 apps retain real `.lnk` paths for Reveal / Admin / Copy Path.
    let mut start_menu_paths: HashMap<String, PathBuf> = HashMap::new();
    let mut start_menu_apps = Vec::new();
    scan_start_menu_shortcuts(&mut start_menu_apps, &mut start_menu_paths);

    // 2. Enumerate `shell:AppsFolder` via COM (`SHGetKnownFolderItem` + `BHID_EnumItems`).
    let apps_folder_items = enumerate_apps_folder(&start_menu_paths);
    for app in apps_folder_items {
        let norm = normalize_app_key(&app.name);
        let tgt = app.launch_target.to_ascii_lowercase();
        if norm.is_empty() || is_junk_app_name(&norm) {
            continue;
        }
        if seen_names.insert(norm) && seen_targets.insert(tgt) {
            out.push(app);
        }
    }

    // 3. Add any Start Menu `.lnk` shortcuts not already covered by `shell:AppsFolder`.
    for app in start_menu_apps {
        let norm = normalize_app_key(&app.name);
        let tgt = app.launch_target.to_ascii_lowercase();
        if norm.is_empty() || is_junk_app_name(&norm) {
            continue;
        }
        if seen_names.insert(norm) && seen_targets.insert(tgt) {
            out.push(app);
        }
    }

    out.sort_by_key(|a| a.name.to_ascii_lowercase());
    out
}

fn normalize_app_key(name: &str) -> String {
    name.trim()
        .to_ascii_lowercase()
        .replace('\u{00a0}', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_junk_app_name(lower_name: &str) -> bool {
    const JUNK: &[&str] = &[
        "uninstall",
        "readme",
        "read me",
        "release notes",
        "documentation",
        "manual",
        "license",
        "website",
        "help",
        "on the web",
    ];
    JUNK.iter().any(|j| lower_name.contains(j))
}

fn enumerate_apps_folder(start_menu_paths: &HashMap<String, PathBuf>) -> Vec<DiscoveredApp> {
    let _com = ComGuard::init_sta();
    let mut out = Vec::new();

    unsafe {
        let Ok(folder): windows::core::Result<IShellItem> =
            SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)
        else {
            return out;
        };
        let Ok(enum_items): windows::core::Result<IEnumShellItems> =
            folder.BindToHandler(None, &BHID_EnumItems)
        else {
            return out;
        };

        loop {
            let mut batch: [Option<IShellItem>; 16] = Default::default();
            let mut fetched = 0u32;
            let hr = enum_items.Next(&mut batch, Some(&mut fetched));
            if fetched == 0 {
                break;
            }
            for item in batch.into_iter().take(fetched as usize).flatten() {
                let Some(name) = item
                    .GetDisplayName(SIGDN_NORMALDISPLAY)
                    .ok()
                    .and_then(pwstr_to_string_and_free)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };

                let parsing = item
                    .GetDisplayName(SIGDN_PARENTRELATIVEPARSING)
                    .ok()
                    .and_then(pwstr_to_string_and_free)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());

                let fs_path = item
                    .GetDisplayName(SIGDN_FILESYSPATH)
                    .ok()
                    .and_then(pwstr_to_string_and_free)
                    .map(PathBuf::from)
                    .filter(|p| p.exists());

                let Some(aumid_or_id) = parsing else {
                    continue;
                };

                let norm = normalize_app_key(&name);
                let matched_lnk = fs_path.or_else(|| start_menu_paths.get(&norm).cloned());
                let apps_folder_uri = format!("shell:AppsFolder\\{aumid_or_id}");

                // Prefer real `.lnk`/`.exe` when we have one for Win32 context ops,
                // while keeping `shell:AppsFolder\<AUMID>` for packaged/UWP apps and icons.
                let is_uwp = matched_lnk.is_none() || aumid_or_id.contains('!');
                let launch_target = if !is_uwp {
                    matched_lnk
                        .as_ref()
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_else(|| apps_folder_uri.clone())
                } else {
                    apps_folder_uri.clone()
                };

                let icon_source_path = if is_uwp {
                    apps_folder_uri
                } else {
                    matched_lnk
                        .as_ref()
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or(apps_folder_uri)
                };

                out.push(DiscoveredApp {
                    name,
                    launch_target,
                    aumid: Some(aumid_or_id),
                    exe_or_lnk_path: matched_lnk,
                    icon_source_path,
                    is_uwp,
                });
            }
            if hr.is_err() || fetched < 16 {
                break;
            }
        }
    }

    out
}

fn scan_start_menu_shortcuts(out: &mut Vec<DiscoveredApp>, by_name: &mut HashMap<String, PathBuf>) {
    let mut roots = Vec::new();
    if let Some(pd) = std::env::var_os("ProgramData") {
        roots.push(PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Some(ad) = std::env::var_os("APPDATA") {
        roots.push(PathBuf::from(ad).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    for root in roots {
        walk_start_menu(&root, 0, out, by_name);
    }
}

fn walk_start_menu(
    dir: &Path,
    depth: usize,
    out: &mut Vec<DiscoveredApp>,
    by_name: &mut HashMap<String, PathBuf>,
) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_start_menu(&path, depth + 1, out, by_name);
            continue;
        }
        let is_lnk = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
        if !is_lnk {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let name = stem.trim().to_string();
        let norm = normalize_app_key(&name);
        if norm.is_empty() || is_junk_app_name(&norm) {
            continue;
        }
        by_name.entry(norm).or_insert_with(|| path.clone());
        let path_str = path.to_string_lossy().into_owned();
        out.push(DiscoveredApp {
            name,
            launch_target: path_str.clone(),
            aumid: None,
            exe_or_lnk_path: Some(path),
            icon_source_path: path_str,
            is_uwp: false,
        });
    }
}

// ---------------------------------------------------------------------------
// Open Windows Switcher
// ---------------------------------------------------------------------------

/// Enumerate all visible, non-cloaked, non-shell top-level application windows.
pub fn list_open_windows() -> Vec<OpenWindow> {
    struct EnumCtx {
        my_pid: u32,
        out: Vec<OpenWindow>,
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut EnumCtx) };
        if !is_eligible_user_window(hwnd, ctx.my_pid) {
            return BOOL(1);
        }
        if let Some(info) = build_open_window(hwnd) {
            ctx.out.push(info);
        }
        BOOL(1)
    }

    let mut ctx = EnumCtx {
        my_pid: unsafe { GetCurrentProcessId() },
        out: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM((&mut ctx as *mut EnumCtx) as isize));
    }
    ctx.out
}

/// Query `OpenWindow` metadata for a specific `hwnd` if it is valid.
#[allow(dead_code)]
pub fn window_info(hwnd: isize) -> Option<OpenWindow> {
    if hwnd == 0 {
        return None;
    }
    let h = HWND(hwnd as *mut _);
    if !unsafe { IsWindow(Some(h)).as_bool() } {
        return None;
    }
    build_open_window(h)
}

fn build_open_window(hwnd: HWND) -> Option<OpenWindow> {
    let title = window_title(hwnd);
    if title.is_empty() {
        return None;
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    let exe_path = query_process_exe_path(pid);
    let process_name = exe_path
        .as_ref()
        .and_then(|p| p.file_stem())
        .and_then(|s| s.to_str())
        .map(pretty_process_name)
        .unwrap_or_else(|| "Application".to_string());
    let is_minimized = unsafe { IsIconic(hwnd).as_bool() };

    Some(OpenWindow {
        hwnd: hwnd.0 as isize,
        pid,
        title,
        process_name,
        exe_path,
        is_minimized,
    })
}

/// Restore (if minimized) and bring `hwnd` cleanly to the foreground.
pub fn focus_window(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let target = HWND(hwnd as *mut _);
    unsafe {
        if !IsWindow(Some(target)).as_bool() {
            return false;
        }
        if IsIconic(target).as_bool() {
            let _ = ShowWindow(target, SW_RESTORE);
        } else {
            let _ = ShowWindow(target, SW_SHOW);
        }

        if SetForegroundWindow(target).as_bool() {
            let _ = BringWindowToTop(target);
            return true;
        }

        // Cross-thread foreground attach fallback when Windows restricts SetForegroundWindow.
        let fg = GetForegroundWindow();
        let fg_tid = if !fg.0.is_null() {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        let my_tid = GetCurrentThreadId();
        let target_tid = GetWindowThreadProcessId(target, None);

        let attached_fg =
            fg_tid != 0 && fg_tid != my_tid && AttachThreadInput(my_tid, fg_tid, true).as_bool();
        let attached_target = target_tid != 0
            && target_tid != my_tid
            && AttachThreadInput(my_tid, target_tid, true).as_bool();

        let _ = BringWindowToTop(target);
        let ok = SetForegroundWindow(target).as_bool();

        if attached_target {
            let _ = AttachThreadInput(my_tid, target_tid, false);
        }
        if attached_fg {
            let _ = AttachThreadInput(my_tid, fg_tid, false);
        }
        ok
    }
}

/// Minimize a top-level window.
#[allow(dead_code)]
pub fn minimize_window(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let h = HWND(hwnd as *mut _);
    unsafe {
        if !IsWindow(Some(h)).as_bool() {
            return false;
        }
        let _ = ShowWindow(h, SW_MINIMIZE);
        true
    }
}

/// Request graceful window close via `WM_CLOSE`.
pub fn close_window(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let h = HWND(hwnd as *mut _);
    unsafe {
        if !IsWindow(Some(h)).as_bool() {
            return false;
        }
        PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok()
    }
}

// ---------------------------------------------------------------------------
// Running Processes
// ---------------------------------------------------------------------------

/// Enumerate running user/system processes grouped by lowercase process name,
/// with aggregated working set memory, exe path, and matching open window HWND.
pub fn list_running_processes() -> Vec<RunningProcess> {
    let my_pid = unsafe { GetCurrentProcessId() };
    let windows = list_open_windows();
    let mut pid_to_hwnd: HashMap<u32, isize> = HashMap::new();
    for w in &windows {
        pid_to_hwnd.entry(w.pid).or_insert(w.hwnd);
    }

    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return Vec::new();
    };

    let mut groups: HashMap<String, RunningProcess> = HashMap::new();

    unsafe {
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                let pid = entry.th32ProcessID;
                let nul = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..nul]);
                let lower = name.to_ascii_lowercase();

                if pid != 0 && !lower.is_empty() {
                    let is_protected = pid == my_pid || is_protected_process_name(&lower);
                    let mem = query_process_memory_bytes(pid);
                    let win_hwnd = pid_to_hwnd.get(&pid).copied();

                    let group = groups.entry(lower.clone()).or_insert_with(|| {
                        let exe_path = query_process_exe_path(pid);
                        let stem = name
                            .strip_suffix(".exe")
                            .or_else(|| name.strip_suffix(".EXE"))
                            .unwrap_or(&name);
                        RunningProcess {
                            name: name.clone(),
                            display_name: pretty_process_name(stem),
                            pids: Vec::new(),
                            exe_path,
                            memory_bytes: 0,
                            window_hwnd: None,
                            is_protected,
                        }
                    });
                    group.pids.push(pid);
                    group.memory_bytes = group.memory_bytes.saturating_add(mem);
                    if group.window_hwnd.is_none() {
                        group.window_hwnd = win_hwnd;
                    }
                    if group.exe_path.is_none() {
                        group.exe_path = query_process_exe_path(pid);
                    }
                    group.is_protected |= is_protected;
                }

                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
    }

    let mut list: Vec<RunningProcess> = groups.into_values().collect();
    // Sort windowed & higher-memory processes first for instant usefulness.
    list.sort_by(|a, b| {
        b.window_hwnd
            .is_some()
            .cmp(&a.window_hwnd.is_some())
            .then_with(|| b.memory_bytes.cmp(&a.memory_bytes))
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
    });
    list
}

/// Safely terminate a single process by PID, refusing to kill critical OS processes or our own process.
pub fn terminate_process(pid: u32) -> Result<(), String> {
    if pid == 0 {
        return Err("Cannot terminate System Idle Process".to_string());
    }
    let my_pid = unsafe { GetCurrentProcessId() };
    if pid == my_pid {
        return Err("Cannot terminate Glass Shell itself".to_string());
    }
    if let Some(exe) = query_process_exe_path(pid)
        && let Some(fname) = exe.file_name().and_then(|f| f.to_str())
        && is_protected_process_name(&fname.to_ascii_lowercase())
    {
        return Err(format!(
            "Refusing to terminate protected system process ({fname})"
        ));
    }

    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, false, pid)
            .map_err(|_| format!("Access denied or process {pid} already exited"))?;
        let res = TerminateProcess(handle, 1);
        let _ = CloseHandle(handle);
        res.map_err(|e| format!("Failed to terminate process {pid}: {e}"))
    }
}

/// Terminate all PIDs in a process group, returning how many processes were terminated.
#[allow(dead_code)]
pub fn terminate_process_group(pids: &[u32]) -> Result<usize, String> {
    let mut terminated = 0usize;
    let mut last_err = None;
    for &pid in pids {
        match terminate_process(pid) {
            Ok(()) => terminated += 1,
            Err(e) => last_err = Some(e),
        }
    }
    if terminated > 0 {
        Ok(terminated)
    } else {
        Err(last_err.unwrap_or_else(|| "No processes terminated".to_string()))
    }
}

/// Returns true for critical Windows system processes that must never be terminated.
pub fn is_protected_process_name(lower_name: &str) -> bool {
    PROTECTED_PROCESSES.contains(&lower_name)
}

fn query_process_exe_path(pid: u32) -> Option<PathBuf> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; MAX_PATH as usize * 4];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if ok && len > 0 {
            Some(PathBuf::from(String::from_utf16_lossy(
                &buf[..len as usize],
            )))
        } else {
            None
        }
    }
}

fn query_process_memory_bytes(pid: u32) -> u64 {
    if pid == 0 {
        return 0;
    }
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return 0;
        };
        let mut counters = PROCESS_MEMORY_COUNTERS {
            cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        let ok = GetProcessMemoryInfo(
            handle,
            &mut counters,
            size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if ok {
            counters.WorkingSetSize as u64
        } else {
            0
        }
    }
}

fn pretty_process_name(stem: &str) -> String {
    let mut chars = stem.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {
            format!("{}{}", first.to_ascii_uppercase(), chars.as_str())
        }
        _ => stem.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Context File & App Operations
// ---------------------------------------------------------------------------

/// Launch any file, folder, `.lnk`, `.exe`, or `shell:AppsFolder\...` target via Windows Shell.
pub fn open_path(path: &str) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("Empty path".to_string());
    }
    shell_execute("open", trimmed, "")
}

/// Launch a UWP / Store / packaged app by its AUMID (`shell:AppsFolder\<aumid>`).
pub fn open_aumid(aumid: &str) -> Result<(), String> {
    shell_execute("open", &app_target(aumid)?, "")
}

/// This waits, and says whether it worked, so it is not for the thread of the windows.
pub fn open_aumid_now(aumid: &str) -> Result<(), String> {
    let target = app_target(aumid)?;
    // Whoever asks has another way, so Windows shows no message of its own.
    crate::system::beside(move || shell_execute_now("open", &target, "", SEE_MASK_FLAG_NO_UI))
}

fn app_target(aumid: &str) -> Result<String, String> {
    let trimmed = aumid.trim();
    if trimmed.is_empty() {
        return Err("Empty AUMID".to_string());
    }
    Ok(if trimmed.to_ascii_lowercase().starts_with("shell:") {
        trimmed.to_string()
    } else {
        format!("shell:AppsFolder\\{trimmed}")
    })
}

/// Open a URL in the user's default web browser.
pub fn open_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("Empty URL".to_string());
    }
    let normalized = if trimmed.contains("://") || trimmed.starts_with("mailto:") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    shell_execute("open", &normalized, "")
}

/// Launch an executable or shortcut elevated via UAC (`ShellExecuteW` `"runas"`).
pub fn run_as_admin(path: &str) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("Empty path".to_string());
    }
    shell_execute("runas", trimmed, "")
}

/// Reveal a file in File Explorer (`explorer.exe /select,"<path>"`) or open a folder directly.
pub fn reveal_in_explorer(path: &str) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("Empty path".to_string());
    }
    let p = Path::new(trimmed);
    let mut cmd = Command::new("explorer.exe");
    if p.is_dir() {
        cmd.arg(trimmed);
    } else {
        // explorer.exe parses `/select,"<path>"` cleanly via raw_arg.
        cmd.raw_arg(format!("/select,\"{trimmed}\""));
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to open Explorer: {e}"))
}

/// Show the native Windows "Open With…" dialog for `path`.
pub fn open_with_dialog(path: &str) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("Empty path".to_string());
    }
    Command::new("rundll32.exe")
        .args(["shell32.dll,OpenAs_RunDLL", trimmed])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to open Open With dialog: {e}"))
}

/// Open Windows Terminal (`wt.exe -d <dir>`) at `dir` (or parent directory if `dir` is a file),
/// falling back to `powershell.exe` if Windows Terminal is not installed.
pub fn open_terminal_at(path: &Path) -> Result<(), String> {
    let target_dir = if path.is_dir() {
        path.to_path_buf()
    } else if let Some(parent) = path.parent().filter(|p| p.is_dir()) {
        parent.to_path_buf()
    } else {
        std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\"))
    };

    if Command::new("wt.exe")
        .arg("-d")
        .arg(&target_dir)
        .spawn()
        .is_ok()
    {
        return Ok(());
    }

    Command::new("powershell.exe")
        .arg("-NoExit")
        .current_dir(&target_dir)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to open terminal: {e}"))
}

/// Copy a file or folder path to the Windows clipboard as `CF_HDROP` so it can be pasted
/// directly into File Explorer, email clients, chat apps, etc.
pub fn copy_file_to_clipboard(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err("File no longer exists".to_string());
    }
    let abs = fs::canonicalize(path)
        .map(|p| {
            let s = p.to_string_lossy();
            s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
        })
        .unwrap_or_else(|_| path.to_string_lossy().into_owned());

    let wide: Vec<u16> = abs.encode_utf16().chain([0u16, 0u16]).collect();
    let header_size = size_of::<DROPFILES>();
    let total_bytes = header_size + wide.len() * 2;

    let Some(_guard) = ClipboardGuard::open() else {
        return Err("Clipboard is busy".to_string());
    };

    let dropfiles = DROPFILES {
        pFiles: header_size as u32,
        pt: POINT { x: 0, y: 0 },
        fNC: BOOL(0),
        fWide: BOOL(1),
    };

    unsafe {
        if EmptyClipboard().is_err() {
            return Err("Failed to clear clipboard".to_string());
        }
        let hmem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, total_bytes)
            .map_err(|e| format!("GlobalAlloc failed: {e}"))?;
        let dst = GlobalLock(hmem) as *mut u8;
        if dst.is_null() {
            return Err("GlobalLock failed".to_string());
        }
        std::ptr::copy_nonoverlapping(
            (&dropfiles as *const DROPFILES) as *const u8,
            dst,
            header_size,
        );
        std::ptr::copy_nonoverlapping(
            wide.as_ptr() as *const u8,
            dst.add(header_size),
            wide.len() * 2,
        );
        let _ = GlobalUnlock(hmem);
        SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(hmem.0)))
            .map(|_| ())
            .map_err(|e| format!("Failed to copy file to clipboard: {e}"))
    }
}

/// Move a file or folder to the Windows Recycle Bin.
pub fn trash_file(path: &Path) -> Result<(), String> {
    let path = path.to_owned();
    crate::system::beside(move || trash_file_now(&path))
}

fn trash_file_now(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err("File no longer exists".to_string());
    }
    recycle(
        &[path.to_path_buf()],
        HWND::default(),
        FOF_SILENT | FOF_NOERRORUI,
    )
}

/// Move files and folders to the Windows Recycle Bin (`SHFileOperationW` `FO_DELETE` + `FOF_ALLOWUNDO`).
/// Some places have none, and then Windows asks before it deletes for good. `FOF_NOCONFIRMATION`
/// would take that question away, also with `FOF_WANTNUKEWARNING`.
pub fn recycle(paths: &[PathBuf], owner: HWND, how: FILEOPERATION_FLAGS) -> Result<(), String> {
    let mut wide: Vec<u16> = Vec::new();
    for path in paths {
        wide.extend(path.as_os_str().encode_wide().chain([0]));
    }
    wide.push(0);
    let how = how | FOF_ALLOWUNDO;
    let mut op = SHFILEOPSTRUCTW {
        hwnd: owner,
        wFunc: FO_DELETE,
        pFrom: PCWSTR(wide.as_mut_ptr()),
        pTo: PCWSTR::null(),
        fFlags: how.0 as u16,
        fAnyOperationsAborted: BOOL(0),
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: PCWSTR::null(),
    };
    let code = unsafe { SHFileOperationW(&mut op) };
    if code == 0 && !op.fAnyOperationsAborted.as_bool() {
        Ok(())
    } else {
        Err(format!("Could not move to Recycle Bin (code {code})"))
    }
}

/// Validate a filename for same-directory rename on Windows (no path traversal, no illegal chars,
/// no reserved DOS device names).
pub fn validate_windows_filename(new_name: &str) -> Result<String, String> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return Err("Filename cannot be empty".to_string());
    }
    if trimmed == "." || trimmed == ".." {
        return Err("Invalid filename".to_string());
    }
    if trimmed.ends_with('.') || trimmed.ends_with(' ') {
        return Err("Filename cannot end with a dot or space".to_string());
    }
    const ILLEGAL: &[char] = &['\\', '/', ':', '*', '?', '"', '<', '>', '|'];
    if trimmed
        .chars()
        .any(|c| c.is_control() || ILLEGAL.contains(&c))
    {
        return Err("Filename contains invalid characters".to_string());
    }
    let stem = trimmed
        .split('.')
        .next()
        .unwrap_or(trimmed)
        .to_ascii_uppercase();
    const RESERVED: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if RESERVED.contains(&stem.as_str()) {
        return Err(format!("'{trimmed}' is a reserved Windows device name"));
    }
    Ok(trimmed.to_string())
}

/// Safely rename a file or folder within its current parent directory.
pub fn rename_file(path: &Path, new_name: &str) -> Result<PathBuf, String> {
    if !path.exists() {
        return Err("File no longer exists".to_string());
    }
    let clean = validate_windows_filename(new_name)?;
    let parent = path
        .parent()
        .ok_or_else(|| "Cannot determine parent directory".to_string())?;
    let target = parent.join(&clean);
    if target == path {
        return Ok(target);
    }
    if target.exists() {
        return Err(format!("'{clean}' already exists"));
    }
    fs::rename(path, &target).map_err(|e| format!("Rename failed: {e}"))?;
    Ok(target)
}

/// Read up to `max_bytes` of a UTF-8/text file for the Spotlight inline file inspector.
/// Returns `None` for directories, unreadable files, or binary files (containing NUL bytes).
pub fn read_file_text_preview(path: &Path, max_bytes: usize) -> Option<String> {
    if max_bytes == 0 || !path.is_file() {
        return None;
    }
    let mut file = fs::File::open(path).ok()?;
    let cap = max_bytes.min(64 * 1024);
    let mut buf = vec![0u8; cap];
    let n = file.read(&mut buf).ok()?;
    if n == 0 {
        return Some(String::new());
    }
    buf.truncate(n);

    // Quick binary check: reject files containing NUL bytes in the sampled prefix.
    if buf.contains(&0) {
        return None;
    }

    let text = String::from_utf8_lossy(&buf).into_owned();
    // Reject mostly non-printable control payloads.
    let non_printable = text
        .chars()
        .filter(|&c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        .count();
    if non_printable * 16 > text.chars().count().max(1) {
        return None;
    }
    Some(text)
}

/// Compute human-readable file/folder metadata for the inline inspector.
pub fn file_metadata_summary(path: &Path) -> Option<FileMetadataSummary> {
    let meta = fs::metadata(path).ok()?;
    let is_dir = meta.is_dir();
    let size_bytes = if is_dir { 0 } else { meta.len() };
    let size_label = if is_dir {
        "Folder".to_string()
    } else {
        format_bytes(size_bytes)
    };
    let modified_sys = meta.modified().ok();
    let modified_epoch_secs = modified_sys
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
    let modified_label = modified_sys
        .map(format_relative_modified)
        .unwrap_or_else(|| "Unknown".to_string());
    let kind_label = describe_file_kind(path, is_dir);
    let readonly = meta.permissions().readonly();

    Some(FileMetadataSummary {
        size_bytes,
        size_label,
        modified_epoch_secs,
        modified_label,
        kind_label,
        is_dir,
        readonly,
    })
}

/// Human-readable byte size formatting (e.g. `1.4 MB`).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn format_relative_modified(time: SystemTime) -> String {
    let Ok(age) = SystemTime::now().duration_since(time) else {
        return "Just now".to_string();
    };
    let secs = age.as_secs();
    if secs < 60 {
        "Just now".to_string()
    } else if secs < 3600 {
        format!("{} min ago", secs / 60)
    } else if secs < 86_400 {
        let h = secs / 3600;
        if h == 1 {
            "1 hour ago".to_string()
        } else {
            format!("{h} hours ago")
        }
    } else if secs < 86_400 * 7 {
        let d = secs / 86_400;
        if d == 1 {
            "Yesterday".to_string()
        } else {
            format!("{d} days ago")
        }
    } else if secs < 86_400 * 30 {
        let w = secs / (86_400 * 7);
        if w == 1 {
            "1 week ago".to_string()
        } else {
            format!("{w} weeks ago")
        }
    } else {
        let m = secs / (86_400 * 30);
        if m == 1 {
            "1 month ago".to_string()
        } else {
            format!("{m} months ago")
        }
    }
}

fn describe_file_kind(path: &Path, is_dir: bool) -> String {
    if is_dir {
        return "Folder".to_string();
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "rs" => "Rust Source (.rs)".into(),
        "ts" | "tsx" => "TypeScript Source".into(),
        "js" | "jsx" | "mjs" => "JavaScript Source".into(),
        "py" => "Python Script (.py)".into(),
        "json" => "JSON Document".into(),
        "toml" => "TOML Config".into(),
        "yaml" | "yml" => "YAML Config".into(),
        "md" | "markdown" => "Markdown Document".into(),
        "txt" | "log" => "Plain Text".into(),
        "pdf" => "PDF Document".into(),
        "doc" | "docx" => "Word Document".into(),
        "xls" | "xlsx" | "csv" => "Spreadsheet".into(),
        "ppt" | "pptx" => "Presentation".into(),
        "png" => "PNG Image".into(),
        "jpg" | "jpeg" => "JPEG Image".into(),
        "webp" => "WebP Image".into(),
        "gif" => "GIF Image".into(),
        "svg" => "SVG Vector".into(),
        "mp4" | "mkv" | "mov" | "webm" => "Video".into(),
        "mp3" | "wav" | "flac" | "m4a" | "ogg" => "Audio".into(),
        "zip" | "7z" | "rar" | "tar" | "gz" => "Archive".into(),
        "exe" => "Application (.exe)".into(),
        "lnk" => "Shortcut (.lnk)".into(),
        "ps1" | "bat" | "cmd" => "Shell Script".into(),
        "" => "File".into(),
        other => format!("{} File", other.to_ascii_uppercase()),
    }
}

/// Opens it on a thread of its own. The Shell runs a message loop while it opens something, and on
/// the thread of the windows that would call back into a view that is still busy with the click.
fn shell_execute(verb: &str, target: &str, params: &str) -> Result<(), String> {
    let (verb, target, params) = (verb.to_owned(), target.to_owned(), params.to_owned());
    crate::system::aside(move || {
        if let Err(err) = shell_execute_now(&verb, &target, &params, 0) {
            eprintln!("{err}");
        }
    });
    Ok(())
}

fn shell_execute_now(verb: &str, target: &str, params: &str, how: u32) -> Result<(), String> {
    let verb_h = HSTRING::from(verb);
    let target_h = HSTRING::from(target);
    let params_h = HSTRING::from(params);
    unsafe {
        if verb.eq_ignore_ascii_case("runas") {
            let hinst = ShellExecuteW(
                None,
                PCWSTR(verb_h.as_ptr()),
                PCWSTR(target_h.as_ptr()),
                if params.is_empty() {
                    PCWSTR::null()
                } else {
                    PCWSTR(params_h.as_ptr())
                },
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
            if (hinst.0 as isize) > 32 {
                return Ok(());
            }
            return Err(format!(
                "Elevated launch failed (code {})",
                hinst.0 as isize
            ));
        }

        let mut sei = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC | how,
            lpVerb: if verb.is_empty() {
                PCWSTR::null()
            } else {
                PCWSTR(verb_h.as_ptr())
            },
            lpFile: PCWSTR(target_h.as_ptr()),
            lpParameters: if params.is_empty() {
                PCWSTR::null()
            } else {
                PCWSTR(params_h.as_ptr())
            },
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        ShellExecuteExW(&mut sei).map_err(|e| format!("Failed to open '{target}': {e}"))
    }
}

// ---------------------------------------------------------------------------
// System, Media, Power, Explorer Restart, Shell Command & Network
// ---------------------------------------------------------------------------

/// Empty the Windows Recycle Bin silently without confirmation prompts.
pub fn empty_recycle_bin() -> Result<(), String> {
    crate::system::beside(empty_recycle_bin_now)
}

fn empty_recycle_bin_now() -> Result<(), String> {
    let res = unsafe {
        SHEmptyRecycleBinW(
            None,
            PCWSTR::null(),
            SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND,
        )
    };
    match res {
        Ok(()) => Ok(()),
        // E_UNEXPECTED (0x8000FFFF) is returned by Windows when the Recycle Bin is already empty.
        Err(e) if e.code().0 as u32 == 0x8000_FFFF => Ok(()),
        Err(e) => Err(format!("Failed to empty Recycle Bin: {e}")),
    }
}

/// Synthesize a global media or volume hardware key via `SendInput`.
pub fn media_key(key: MediaKey) -> Result<(), String> {
    let vk = match key {
        MediaKey::PlayPause => VK_MEDIA_PLAY_PAUSE,
        MediaKey::Next => VK_MEDIA_NEXT_TRACK,
        MediaKey::Prev => VK_MEDIA_PREV_TRACK,
        MediaKey::VolumeUp => VK_VOLUME_UP,
        MediaKey::VolumeDown => VK_VOLUME_DOWN,
        MediaKey::Mute => VK_VOLUME_MUTE,
    };
    let inputs = [
        key_input(vk, KEYEVENTF_EXTENDEDKEY),
        key_input(vk, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP),
    ];
    let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
    if sent == inputs.len() as u32 {
        Ok(())
    } else {
        Err("SendInput failed for media key".to_string())
    }
}

/// Trigger a real Windows power state action (`Lock`, `Sleep`, `Restart`, `Shutdown`).
pub fn power_action(action: PowerAction) -> Result<(), String> {
    match action {
        PowerAction::Lock => unsafe {
            LockWorkStation().map_err(|e| format!("Failed to lock workstation: {e}"))
        },
        PowerAction::Sleep => {
            let ok = unsafe { SetSuspendState(false, false, false) };
            if ok {
                Ok(())
            } else {
                Err("Sleep request rejected by system".to_string())
            }
        }
        PowerAction::Restart => Command::new("shutdown.exe")
            .args(["/r", "/t", "0"])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Failed to restart: {e}")),
        PowerAction::Shutdown => Command::new("shutdown.exe")
            .args(["/s", "/t", "0"])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Failed to shut down: {e}")),
    }
}

/// Restart Windows Explorer (`explorer.exe`) cleanly on a background thread.
pub fn restart_explorer() -> Result<(), String> {
    thread::spawn(|| {
        let _ = Command::new("taskkill.exe")
            .args(["/F", "/IM", "explorer.exe"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        thread::sleep(Duration::from_millis(350));
        let _ = Command::new("explorer.exe").spawn();
    });
    Ok(())
}

/// Execute a shell command either interactively in Windows Terminal (fallback PowerShell)
/// or silently capturing `stdout`/`stderr` (returning `Ok(Some(ShellCommandOutput))`).
pub fn run_shell_command(
    cmd: &str,
    open_in_terminal: bool,
) -> Result<Option<ShellCommandOutput>, String> {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return Err("Empty command".to_string());
    }

    if open_in_terminal {
        if Command::new("wt.exe")
            .args(["powershell.exe", "-NoExit", "-Command", trimmed])
            .spawn()
            .is_ok()
        {
            return Ok(None);
        }
        Command::new("powershell.exe")
            .args(["-NoExit", "-Command", trimmed])
            .spawn()
            .map(|_| None)
            .map_err(|e| format!("Failed to launch terminal command: {e}"))
    } else {
        let output = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", trimmed])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("Failed to run command: {e}"))?;

        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let exit_code = output.status.code().unwrap_or(-1);
        let combined = match (stdout.is_empty(), stderr.is_empty()) {
            (false, true) => stdout.clone(),
            (true, false) => stderr.clone(),
            (false, false) => format!("{stdout}\n{stderr}"),
            (true, true) => String::new(),
        };
        Ok(Some(ShellCommandOutput {
            stdout,
            stderr,
            exit_code,
            combined,
        }))
    }
}

/// Return the machine's local IP addresses (primary routed IPv4 first, followed by other
/// non-loopback interface addresses via WinRT `NetworkInformation::GetHostNames`).
pub fn local_ip_addresses() -> Vec<String> {
    let mut ips: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    // Fast primary routed IPv4 via OS routing table (sends zero packets).
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0")
        && sock.connect("1.1.1.1:80").is_ok()
        && let Ok(addr) = sock.local_addr()
    {
        let ip = addr.ip().to_string();
        if !ip.starts_with("127.") && seen.insert(ip.clone()) {
            ips.push(ip);
        }
    }

    // All non-loopback local addresses from Windows Networking API.
    if let Ok(names) = NetworkInformation::GetHostNames() {
        for host in names {
            if let Ok(raw) = host.CanonicalName() {
                let s = raw.to_string_lossy();
                let is_ipv4 = s
                    .parse::<std::net::Ipv4Addr>()
                    .is_ok_and(|a| !a.is_loopback() && !a.is_link_local());
                let is_ipv6 = s
                    .parse::<std::net::Ipv6Addr>()
                    .is_ok_and(|a| !a.is_loopback());
                if (is_ipv4 || is_ipv6) && seen.insert(s.clone()) {
                    ips.push(s);
                }
            }
        }
    }

    ips
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_that_is_not_there_says_so_without_a_message() {
        let start = std::time::Instant::now();
        assert!(open_aumid_now("GlassShell.Nothing.Has.This_id!App").is_err());
        assert!(start.elapsed().as_secs() < 5);
    }

    #[test]
    fn only_one_thread_has_the_clipboard() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static INSIDE: AtomicU32 = AtomicU32::new(0);
        let threads = [(); 4].map(|_| {
            thread::spawn(|| {
                for _ in 0..50 {
                    if let Some(_guard) = ClipboardGuard::open() {
                        assert_eq!(INSIDE.fetch_add(1, Ordering::SeqCst), 0);
                        thread::yield_now();
                        INSIDE.fetch_sub(1, Ordering::SeqCst);
                    }
                }
            })
        });
        for own in threads {
            own.join().unwrap();
        }
    }

    #[test]
    fn validate_filename_rejects_illegal_and_reserved_names() {
        assert!(validate_windows_filename("notes.txt").is_ok());
        assert!(validate_windows_filename("my-report (2026).pdf").is_ok());
        assert!(validate_windows_filename("").is_err());
        assert!(validate_windows_filename("   ").is_err());
        assert!(validate_windows_filename("..").is_err());
        assert!(validate_windows_filename("a/b.txt").is_err());
        assert!(validate_windows_filename(r"a\b.txt").is_err());
        assert!(validate_windows_filename("foo:bar").is_err());
        assert!(validate_windows_filename("bad?.txt").is_err());
        assert!(validate_windows_filename("trailing.").is_err());
        assert!(validate_windows_filename("CON").is_err());
        assert!(validate_windows_filename("nul.txt").is_err());
        assert!(validate_windows_filename("COM1.log").is_err());
    }

    #[test]
    fn rename_preview_and_metadata_work_on_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hello.rs");
        fs::write(&path, "fn main() {\n    println!(\"hi\");\n}\n").unwrap();

        let preview = read_file_text_preview(&path, 128).unwrap();
        assert!(preview.contains("fn main()"));

        let meta = file_metadata_summary(&path).unwrap();
        assert!(!meta.is_dir);
        assert!(meta.size_bytes > 0);
        assert_eq!(meta.kind_label, "Rust Source (.rs)");

        let renamed = rename_file(&path, "renamed.rs").unwrap();
        assert!(renamed.exists());
        assert!(!path.exists());

        // Binary files should return None from text preview.
        let bin = dir.path().join("blob.bin");
        fs::write(&bin, [0u8, 1, 2, 0, 255]).unwrap();
        assert!(read_file_text_preview(&bin, 64).is_none());
    }

    #[test]
    fn protected_process_list_blocks_critical_os_processes() {
        assert!(is_protected_process_name("csrss.exe"));
        assert!(is_protected_process_name("lsass.exe"));
        assert!(is_protected_process_name("dwm.exe"));
        assert!(is_protected_process_name("glass-shell.exe"));
        assert!(!is_protected_process_name("notepad.exe"));
        assert!(terminate_process(0).is_err());
        assert!(terminate_process(unsafe { GetCurrentProcessId() }).is_err());
    }

    #[test]
    fn format_bytes_formats_cleanly() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(3 * 1024 * 1024), "3.0 MB");
    }

    #[test]
    fn shell_command_capture_returns_stdout() {
        let out = run_shell_command("Write-Output 'spotlight-ok'", false)
            .unwrap()
            .unwrap();
        assert_eq!(out.exit_code, 0);
        assert_eq!(out.stdout, "spotlight-ok");
    }

    #[test]
    fn save_rgba_png_roundtrips_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("swatch.png");
        let rgba = [
            255u8, 0, 0, 255, // red
            0, 255, 0, 255, // green
            0, 0, 255, 128, // translucent blue
            255, 255, 255, 0, // transparent
        ];
        save_rgba_png_to_path(2, 2, &rgba, &out).unwrap();
        let loaded = Pixmap::load_png(&out).unwrap();
        assert_eq!(loaded.width(), 2);
        assert_eq!(loaded.height(), 2);
        assert_eq!(&loaded.data()[0..4], &[255, 0, 0, 255]);
        assert_eq!(&loaded.data()[4..8], &[0, 255, 0, 255]);
    }

    #[test]
    fn enumerate_apps_windows_processes_and_ips_smoke() {
        let apps = discover_installed_apps();
        assert!(!apps.is_empty(), "expected installed Windows apps");
        // Verify at least one AppsFolder / UWP entry (e.g. Settings or Calculator) is discovered.
        assert!(
            apps.iter().any(|a| a.aumid.is_some()),
            "expected shell:AppsFolder AUMID apps to be discovered"
        );

        let procs = list_running_processes();
        assert!(!procs.is_empty(), "expected running processes");

        let _windows = list_open_windows();
        let _ips = local_ip_addresses();
    }
}
