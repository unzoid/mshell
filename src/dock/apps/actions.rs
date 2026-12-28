//! What the Dock does to apps and their windows. Every call returns at once and does its work on a
//! thread of its own.

use std::path::PathBuf;
use std::process::Command;

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{
    ApplicationActivationManager, IApplicationActivationManager, IShellItem, IShellItemArray,
    SHCreateItemFromParsingName, SHCreateShellItemArrayFromShellItem, SHEmptyRecycleBinW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, EnumChildWindows, EnumWindows, GW_OWNER, GWL_EXSTYLE,
    GetForegroundWindow, GetSystemMetrics, GetWindow, GetWindowLongW, GetWindowTextLengthW,
    HWND_TOP, IsHungAppWindow, IsIconic, IsWindow, IsWindowVisible, SM_CXSCREEN, SM_CYSCREEN,
    SW_FORCEMINIMIZE, SW_RESTORE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetForegroundWindow,
    SetWindowPos, ShowWindow, ShowWindowAsync, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, HSTRING, PCWSTR, w};

use super::identity::{raise_plan, read_window_id};
use super::pinned::apps_folder_arg;
use super::shortcut::read_shortcut;
use super::win::{Com, is_exe, process_exe, window_class, window_pid};
use super::{App, AppKey, Launch, Running, Window};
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

/// Ends the processes of the app's windows at once, without asking them to close. A process that
/// has windows of another app as well stays, as all web apps of a browser are in one.
pub fn force_quit(app: &AppKey, all: &[Running]) {
    let (own, others): (Vec<_>, Vec<_>) = all.iter().partition(|running| running.app.key == *app);
    let windows = |of: Vec<&Running>| -> Vec<Window> {
        let windows = of.into_iter().flat_map(|running| &running.windows);
        windows.cloned().collect()
    };
    let (own, others) = (windows(own), windows(others));
    spawn("dock-force-quit", move || {
        let _com = Com::init();
        let id = own.first().and_then(|own| window_id(own.hwnd));
        // Windows on another virtual desktop aren't in the Dock.
        let mut unseen = app_windows();
        unseen.retain(|hwnd| own.iter().all(|own| own.hwnd != *hwnd));
        let own: Vec<_> = own
            .into_iter()
            .map(|own| {
                // It may have got its id after the Dock asked for it.
                let now = window_id(own.hwnd);
                Own {
                    hwnd: own.hwnd,
                    pid: owner_pid(own.hwnd),
                    known: own.known && (now.is_none() || is_same_app(&id, &now)),
                }
            })
            .collect();
        let mut others: Vec<_> = others.iter().map(|own| owner_pid(own.hwnd)).collect();
        for hwnd in unseen {
            let pid = owner_pid(hwnd);
            let shares = own.iter().any(|own| own.pid == pid);
            if shares && !is_same_app(&id, &window_id(hwnd)) {
                others.push(pid);
            }
        }
        let (ends, closes) = ending(&own, &others);
        for pid in ends {
            let _ = win_ops::terminate_process(pid);
        }
        for hwnd in closes {
            let _ = win_ops::close_window(hwnd);
        }
    });
}

/// All windows that could be of an app, on every virtual desktop.
fn app_windows() -> Vec<isize> {
    unsafe extern "system" fn each(hwnd: HWND, all: LPARAM) -> BOOL {
        unsafe {
            let tool = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
            let owned = GetWindow(hwnd, GW_OWNER).is_ok_and(|own| !own.is_invalid());
            if IsWindowVisible(hwnd).as_bool() && GetWindowTextLengthW(hwnd) > 0 && !tool && !owned
            {
                (*(all.0 as *mut Vec<isize>)).push(hwnd.0 as isize);
            }
        }
        true.into()
    }
    let mut all = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&raw mut all as isize));
    }
    all
}

/// Nothing if it can't be read. Most windows can be read and have no id.
fn window_id(hwnd: isize) -> Option<Option<String>> {
    read_window_id(HWND(hwnd as *mut _)).ok()
}

/// Two ids that can't be read may be of two apps.
fn is_same_app(own: &Option<Option<String>>, other: &Option<Option<String>>) -> bool {
    own.is_some() && own == other
}

/// A window of the app that ends.
struct Own {
    hwnd: isize,
    pid: u32,
    /// As in [`Window`].
    known: bool,
}

/// Which processes end, and which windows are only asked to close.
fn ending(own: &[Own], others: &[u32]) -> (Vec<u32>, Vec<isize>) {
    let (mut ends, mut closes) = (Vec::new(), Vec::new());
    for &Own { hwnd, pid, .. } in own {
        let mut together = own.iter().filter(|own| own.pid == pid);
        let unsure = together.clone().count() > 1 && !together.all(|own| own.known);
        if pid == 0 || unsure || others.contains(&pid) {
            closes.push(hwnd);
        } else if !ends.contains(&pid) {
            ends.push(pid);
        }
    }
    (ends, closes)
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
        in_front(|owner| {
            let _ = unsafe { SHEmptyRecycleBinW(Some(owner), PCWSTR::null(), 0) };
        });
    });
}

/// Moves files and folders to the Recycle Bin. Windows says what goes wrong, and asks before it
/// deletes what can't go there.
pub fn bin_files(paths: &[PathBuf]) {
    let paths = paths.to_vec();
    spawn("dock-bin-files", move || {
        in_front(|owner| {
            let _ = win_ops::recycle(&paths, owner, Default::default());
        });
    });
}

/// What Windows asks stays in front of all windows when it belongs to the one that `work` gets.
/// Nobody would find it behind them, as it has no button in the Dock.
fn in_front(work: impl FnOnce(HWND)) {
    let _com = Com::init();
    unsafe {
        let (x, y) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let owner = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("Static"),
            w!("Dock"),
            WS_POPUP,
            x / 2,
            y / 2,
            0,
            0,
            None,
            None,
            None,
            None,
        )
        .unwrap_or_default();
        work(owner);
        let _ = DestroyWindow(owner);
    }
}

/// Opens files with the app, as when they are dropped on its icon.
pub fn open_with(app: &App, paths: &[PathBuf]) {
    if paths.is_empty() {
        return;
    }
    let app = app.clone();
    let paths = paths.to_vec();
    spawn("dock-open-with", move || {
        if let Some(program) = direct_exe(&app) {
            let _ = Command::new(&program).args(&paths).spawn();
            return;
        }
        let _com = Com::init();
        let id = match &app.launch {
            Launch::Id(id) => Some(id.clone()),
            Launch::Path(path) => {
                let shortcut = read_shortcut(path);
                apps_folder_arg(&shortcut.args).or(shortcut.aumid)
            }
        };
        if let Some(id) = id
            && let Err(error) = open_in_package(&id, &paths)
        {
            eprintln!("{} doesn't open that: {error}", app.name);
        }
    });
}

/// Apps from the Store get files from Windows, which knows what they can open.
fn open_in_package(id: &str, paths: &[PathBuf]) -> windows::core::Result<()> {
    unsafe {
        let manager: IApplicationActivationManager =
            CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)?;
        for path in paths {
            let path = HSTRING::from(path.as_path());
            let item: IShellItem = SHCreateItemFromParsingName(&path, None)?;
            let items: IShellItemArray = SHCreateShellItemArrayFromShellItem(&item)?;
            manager.ActivateForFile(&HSTRING::from(id), &items, PCWSTR::null())?;
        }
    }
    Ok(())
}

fn open_now(app: &App) {
    match &app.launch {
        Launch::Id(id) => {
            // An app id that `shell:AppsFolder` does not know still has its program to fall back on.
            if win_ops::open_aumid_now(id).is_err()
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
/// is the app inside, or none, but never the shared frame host.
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
    } else {
        inner.other
    }
}

#[cfg(test)]
mod tests {
    use super::{Own, direct_exe, ending, is_same_app};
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

    fn of((hwnd, pid): (isize, u32)) -> Own {
        Own {
            hwnd,
            pid,
            known: true,
        }
    }

    #[test]
    fn a_process_that_another_app_needs_does_not_end() {
        // The third window has no process that is known.
        let own = [(1, 10), (2, 20), (3, 0), (4, 10)].map(of);
        assert_eq!(ending(&own, &[20, 0]), (vec![10], vec![2, 3]));
    }

    #[test]
    fn windows_that_hung_from_the_start_may_be_of_two_apps() {
        let mut own = [(1, 10), (2, 10), (3, 20)].map(of);
        assert_eq!(ending(&own, &[]), (vec![10, 20], vec![]));
        own[1].known = false;
        own[2].known = false;
        assert_eq!(ending(&own, &[]), (vec![20], vec![1, 2]));
    }

    #[test]
    fn windows_that_cannot_be_read_are_of_another_app() {
        let id = |own: &str| Some(Some(own.to_owned()));
        assert!(is_same_app(&id("mail"), &id("mail")));
        assert!(is_same_app(&Some(None), &Some(None)));
        assert!(!is_same_app(&id("mail"), &id("music")));
        assert!(!is_same_app(&id("mail"), &Some(None)));
        assert!(!is_same_app(&None, &None));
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
