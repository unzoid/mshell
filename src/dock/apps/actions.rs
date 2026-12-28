//! What the Dock does to apps and their windows. Every call returns at once and does its work on a
//! thread of its own.

use std::path::PathBuf;
use std::process::Command;

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Shell::SHEmptyRecycleBinW;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GetForegroundWindow, HWND_TOP, IsHungAppWindow, IsIconic, IsWindow,
    IsWindowVisible, SW_FORCEMINIMIZE, SW_RESTORE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SetForegroundWindow, SetWindowPos, ShowWindow, ShowWindowAsync,
};
use windows::core::{BOOL, PCWSTR};

use super::identity::raise_plan;
use super::win::{is_exe, process_exe, window_class, window_pid};
use super::{App, Launch, Running};
use crate::spotlight::win_ops;

pub(crate) fn spawn(name: &str, work: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name(name.into()).spawn(work);
}

/// Starts the app, or switches to it when it is one of those that run only once.
pub fn open(app: &App) {
    let app = app.clone();
    spawn("dock-open", move || open_now(&app));
}

/// Starts the app again so that it opens another window where it can. Apps that are one window only
/// come forward instead.
pub fn open_new_window(app: &App) {
    let app = app.clone();
    spawn("dock-open-new", move || {
        if let Some(program) = direct_exe(&app)
            && Command::new(&program).spawn().is_ok()
        {
            return;
        }
        open_now(&app);
    });
}

/// Brings every window of the app to the front in the order it had; the one used last gets the
/// focus. When all of them are minimised only the one used last is restored.
pub fn bring_forward(running: &Running) {
    let windows: Vec<(isize, bool)> = running
        .windows
        .iter()
        .map(|w| (w.hwnd, w.minimised))
        .collect();
    let Some(plan) = raise_plan(&windows) else {
        return;
    };
    spawn("dock-bring", move || {
        for hwnd in &plan.restore {
            let _ = unsafe { ShowWindowAsync(HWND(*hwnd as *mut _), SW_RESTORE) };
        }
        for hwnd in &plan.raise {
            raise(*hwnd);
        }
        activate(plan.focus);
    });
}

/// Restores one window, if it is minimised, and gives it the focus.
pub fn show(hwnd: isize) {
    spawn("dock-show", move || activate(hwnd));
}

/// Restores all of these windows. The first one gets the focus.
pub fn show_all(windows: Vec<isize>) {
    spawn("dock-show-all", move || {
        for hwnd in windows.into_iter().rev() {
            activate(hwnd);
        }
    });
}

/// Minimises every window of the app.
pub fn hide(running: &Running) {
    let windows: Vec<isize> = running.windows.iter().map(|w| w.hwnd).collect();
    spawn("dock-hide", move || {
        for hwnd in windows {
            let window = HWND(hwnd as *mut _);
            unsafe {
                if IsWindow(Some(window)).as_bool()
                    && IsWindowVisible(window).as_bool()
                    && !IsIconic(window).as_bool()
                {
                    // SW_FORCEMINIMIZE is the one meant for another thread's window and skips the
                    // shell's minimise animation.
                    let _ = ShowWindow(window, SW_FORCEMINIMIZE);
                }
            }
        }
    });
}

/// Asks every window of the app to close, as the close button does.
pub fn quit(running: &Running) {
    let windows: Vec<isize> = running.windows.iter().map(|w| w.hwnd).collect();
    spawn("dock-quit", move || {
        for hwnd in windows {
            let _ = win_ops::close_window(hwnd);
        }
    });
}

/// Ends the processes of the app's windows at once, without asking them to close.
pub fn force_quit(running: &Running) {
    let windows: Vec<isize> = running.windows.iter().map(|w| w.hwnd).collect();
    spawn("dock-force-quit", move || {
        let mut pids: Vec<u32> = Vec::new();
        for hwnd in windows {
            let pid = owner_pid(hwnd);
            if pid != 0 && !pids.contains(&pid) {
                pids.push(pid);
            }
        }
        for pid in pids {
            let _ = win_ops::terminate_process(pid);
        }
    });
}

/// Shows the app's program in File Explorer.
pub fn reveal(app: &App) {
    let app = app.clone();
    spawn("dock-reveal", move || {
        let program = app
            .program
            .clone()
            .filter(|p| p.exists())
            .or_else(|| match &app.launch {
                Launch::Path(path) if path.exists() => Some(path.clone()),
                _ => None,
            });
        if let Some(path) = program {
            let _ = win_ops::reveal_in_explorer(&path.to_string_lossy());
        }
    });
}

/// Opens the Recycle Bin in File Explorer.
pub fn open_bin() {
    spawn("dock-bin", || {
        let _ = win_ops::open_path("shell:RecycleBinFolder");
    });
}

/// Empties the Recycle Bin once the user agrees, which Windows asks for itself.
pub fn empty_bin() {
    spawn("dock-empty-bin", || {
        let _ = unsafe { SHEmptyRecycleBinW(None, PCWSTR::null(), 0) };
    });
}

/// Moves files and folders to the Recycle Bin.
pub fn bin_files(paths: &[PathBuf]) {
    let paths = paths.to_vec();
    spawn("dock-bin-files", move || {
        for path in paths {
            let _ = win_ops::trash_file(&path);
        }
    });
}

/// Opens files with the app, as when they are dropped on its icon.
pub fn open_with(app: &App, paths: &[PathBuf]) {
    if paths.is_empty() {
        return;
    }
    let app = app.clone();
    let paths = paths.to_vec();
    spawn("dock-open-with", move || {
        if let Some(program) = direct_exe(&app)
            && Command::new(&program).args(&paths).spawn().is_ok()
        {
            return;
        }
        open_now(&app);
    });
}

fn open_now(app: &App) {
    match &app.launch {
        Launch::Id(id) => {
            // An app id that `shell:AppsFolder` does not know still has its program to fall back on.
            if win_ops::open_aumid(id).is_err()
                && let Some(program) = app.program.as_ref().filter(|p| is_exe(p))
            {
                let _ = win_ops::open_path(&program.to_string_lossy());
            }
        }
        Launch::Path(path) if !path.as_os_str().is_empty() => {
            let _ = win_ops::open_path(&path.to_string_lossy());
        }
        Launch::Path(_) => {}
    }
}

/// The program to start directly to get another window. Packaged apps cannot be started that way,
/// and for apps that keep to one window starting the program again only switches to it.
fn direct_exe(app: &App) -> Option<PathBuf> {
    match &app.launch {
        Launch::Path(path) if is_exe(path) => Some(path.clone()),
        Launch::Id(id) if id.contains('!') => None,
        _ => app.program.clone().filter(|p| is_exe(p)),
    }
}

fn raise(hwnd: isize) {
    let window = HWND(hwnd as *mut _);
    unsafe {
        let _ = SetWindowPos(
            window,
            Some(HWND_TOP),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// Brings one window to the front, restoring it first if it is minimised. A frozen window is left
/// alone rather than waited on.
fn activate(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let target = HWND(hwnd as *mut _);
    unsafe {
        if !IsWindow(Some(target)).as_bool() {
            return;
        }
        if IsIconic(target).as_bool() {
            let _ = ShowWindowAsync(target, SW_RESTORE);
        }
        if SetForegroundWindow(target).as_bool() {
            return;
        }
        let foreground = GetForegroundWindow();
        let foreground_hung = !foreground.0.is_null() && IsHungAppWindow(foreground).as_bool();
        if IsHungAppWindow(target).as_bool() || foreground_hung {
            return;
        }
    }
    let _ = win_ops::focus_window(hwnd);
}

/// The process to end for a window. For a packaged app shown in an ApplicationFrameHost frame that
/// is the app inside, never the shared frame host.
fn owner_pid(hwnd: isize) -> u32 {
    let window = HWND(hwnd as *mut _);
    let pid = window_pid(window);
    let framed = window_class(window).eq_ignore_ascii_case("ApplicationFrameWindow")
        || process_exe(pid).is_some_and(|p| {
            p.file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("ApplicationFrameHost.exe"))
        });
    if !framed {
        return pid;
    }
    struct Inner {
        frame: u32,
        core: u32,
        other: u32,
    }
    unsafe extern "system" fn visit(child: HWND, lparam: LPARAM) -> BOOL {
        let inner = unsafe { &mut *(lparam.0 as *mut Inner) };
        if inner.core != 0 {
            return BOOL(0);
        }
        let child_pid = window_pid(child);
        if child_pid == 0 || child_pid == inner.frame {
            return BOOL(1);
        }
        if window_class(child).eq_ignore_ascii_case("Windows.UI.Core.CoreWindow") {
            inner.core = child_pid;
            return BOOL(0);
        }
        if inner.other == 0 {
            inner.other = child_pid;
        }
        BOOL(1)
    }
    let mut inner = Inner {
        frame: pid,
        core: 0,
        other: 0,
    };
    unsafe {
        let _ = EnumChildWindows(
            Some(window),
            Some(visit),
            LPARAM((&mut inner as *mut Inner) as isize),
        );
    }
    if inner.core != 0 {
        inner.core
    } else if inner.other != 0 {
        inner.other
    } else {
        pid
    }
}

#[cfg(test)]
mod tests {
    use super::direct_exe;
    use crate::dock::apps::{App, AppKey, Launch};
    use std::path::PathBuf;

    fn app(key: &str, launch: Launch, program: Option<&str>) -> App {
        App {
            key: AppKey(key.into()),
            name: "App".into(),
            launch,
            program: program.map(PathBuf::from),
        }
    }

    #[test]
    fn a_new_window_starts_the_program_not_the_shortcut() {
        let pinned = app(
            "helium.abc",
            Launch::Path("C:\\Pins\\Helium.lnk".into()),
            Some(r"C:\Apps\Helium\chrome.exe"),
        );
        assert_eq!(
            direct_exe(&pinned),
            Some(PathBuf::from(r"C:\Apps\Helium\chrome.exe"))
        );
        let registered = app(
            "com.discord.libdiscord",
            Launch::Id("com.discord.libdiscord".into()),
            Some(r"C:\Apps\Discord\Discord.exe"),
        );
        assert_eq!(
            direct_exe(&registered),
            Some(PathBuf::from(r"C:\Apps\Discord\Discord.exe"))
        );
        let exe = app(
            r"c:\apps\tool\tool.exe",
            Launch::Path(r"C:\Apps\Tool\tool.exe".into()),
            None,
        );
        assert_eq!(
            direct_exe(&exe),
            Some(PathBuf::from(r"C:\Apps\Tool\tool.exe"))
        );
    }

    #[test]
    fn a_packaged_app_is_not_started_by_its_program() {
        let store = app(
            "microsoft.windowscalculator_8wekyb3d8bbwe!app",
            Launch::Id("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".into()),
            Some(r"C:\Program Files\WindowsApps\Calc\Calculator.exe"),
        );
        assert_eq!(direct_exe(&store), None);
    }
}
