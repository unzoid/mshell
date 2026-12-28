//! Which app a window belongs to, and the order of apps and their windows over time.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{E_FAIL, HWND, LPARAM};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GA_ROOT, GA_ROOTOWNER, GetAncestor, GetForegroundWindow, IsHungAppWindow,
};
use windows::core::BOOL;

use super::pinned::{EXPLORER_AUMID, lnk_files, taskbar_pins_dir};
use super::shortcut::{Shortcut, match_shortcut, read_shortcut, start_menu_shortcuts};
use super::win::{
    PKEY_APP_USER_MODEL_ID, file_description, is_path_key, norm_path, process_aumid, process_exe,
    window_class, window_pid,
};
use super::{App, AppKey, Bin, Launch, Running, Snapshot, Window};
use crate::spotlight::win_ops;

// ---------------------------------------------------------------------------
// Plain rules: order, grouping, what is in front
// ---------------------------------------------------------------------------

/// A window after its app is known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FoundWindow {
    pub hwnd: isize,
    pub app: App,
    pub title: String,
    pub minimised: bool,
    pub known: bool,
}

/// Keeps the order in which apps were first seen: apps that still run stay where they were, and
/// apps seen for the first time go to the end in the order of `current`.
pub(crate) fn keep_app_order(previous: &[AppKey], current: &[AppKey]) -> Vec<AppKey> {
    let mut out: Vec<AppKey> = previous
        .iter()
        .filter(|key| current.contains(key))
        .cloned()
        .collect();
    for key in current {
        if !out.contains(key) {
            out.push(key.clone());
        }
    }
    out
}

/// The counted window that is in front: the first of `chain` (the foreground window, the window
/// that owns it, its root) that is one of `counted`.
pub(crate) fn resolve_active(counted: &[isize], chain: &[isize]) -> Option<isize> {
    chain
        .iter()
        .copied()
        .find(|hwnd| *hwnd != 0 && counted.contains(hwnd))
}

/// The order in which windows were last used, most recent first. The active window moves to the
/// front, the others keep their order, and windows seen for the first time follow in Z-order with
/// the topmost first.
pub(crate) fn next_usage(
    previous: &[isize],
    active: Option<isize>,
    z_order: &[isize],
) -> Vec<isize> {
    let mut out = Vec::with_capacity(z_order.len());
    if let Some(active) = active
        && z_order.contains(&active)
    {
        out.push(active);
    }
    for &hwnd in previous {
        if z_order.contains(&hwnd) && !out.contains(&hwnd) {
            out.push(hwnd);
        }
    }
    for &hwnd in z_order {
        if !out.contains(&hwnd) {
            out.push(hwnd);
        }
    }
    out
}

/// Groups windows by app. Apps follow `app_order`; each app's windows are the one used last first.
pub(crate) fn group_windows(
    seen: &[FoundWindow],
    usage: &[isize],
    app_order: &[AppKey],
) -> Vec<Running> {
    let mut keys: Vec<AppKey> = app_order
        .iter()
        .filter(|key| seen.iter().any(|w| &w.app.key == *key))
        .cloned()
        .collect();
    for w in seen {
        if !keys.contains(&w.app.key) {
            keys.push(w.app.key.clone());
        }
    }
    keys.iter()
        .map(|key| {
            let mut windows: Vec<(usize, Window)> = seen
                .iter()
                .filter(|w| &w.app.key == key)
                .map(|w| {
                    let used = usage
                        .iter()
                        .position(|h| *h == w.hwnd)
                        .unwrap_or(usize::MAX);
                    (
                        used,
                        Window {
                            hwnd: w.hwnd,
                            title: w.title.clone(),
                            minimised: w.minimised,
                            known: w.known,
                        },
                    )
                })
                .collect();
            // Stable, so windows that were never seen before keep their Z-order.
            windows.sort_by_key(|(used, _)| *used);
            let app = seen
                .iter()
                .find(|w| &w.app.key == key)
                .map(|w| w.app.clone())
                .expect("keys come from seen");
            Running {
                app,
                windows: windows.into_iter().map(|(_, w)| w).collect(),
            }
        })
        .collect()
}

/// What bringing an app forward does. `raise` is bottom first, so the last one raised ends on top.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RaisePlan {
    pub restore: Vec<isize>,
    pub raise: Vec<isize>,
    pub focus: isize,
}

/// Plans `bring_forward`. `windows` are the app's windows, the one used last first. When every
/// window is minimised only the one used last is restored; otherwise those that are not minimised
/// come forward in the order they had, and the one used last gets the focus.
pub(crate) fn raise_plan(windows: &[(isize, bool)]) -> Option<RaisePlan> {
    let &(first, _) = windows.first()?;
    if windows.iter().all(|(_, minimised)| *minimised) {
        return Some(RaisePlan {
            restore: vec![first],
            raise: Vec::new(),
            focus: first,
        });
    }
    let seen = windows.iter().filter(|(_, minimised)| !minimised);
    let mut raise: Vec<_> = seen.map(|(hwnd, _)| *hwnd).collect();
    let focus = raise[0];
    raise.reverse();
    Some(RaisePlan {
        restore: Vec::new(),
        raise,
        focus,
    })
}

// ---------------------------------------------------------------------------
// Reading the desktop
// ---------------------------------------------------------------------------

struct ProcEntry {
    exe: Option<PathBuf>,
    app: App,
}

/// Collects snapshots on one thread and remembers what it learned about processes and windows.
pub(crate) struct Gatherer {
    /// The app of each window that could be asked for it.
    windows: HashMap<isize, App>,
    /// What a process is when its windows carry no app id of their own.
    procs: HashMap<u32, ProcEntry>,
    shortcuts: Option<Vec<Shortcut>>,
    apps_folder: Option<HashMap<String, String>>,
    descriptions: HashMap<PathBuf, Option<String>>,
    /// Windows by the time they were last used, most recent first.
    usage: Vec<isize>,
    /// Apps in the order they were first seen.
    app_order: Vec<AppKey>,
}

impl Gatherer {
    pub(crate) fn new() -> Self {
        Self {
            windows: HashMap::new(),
            procs: HashMap::new(),
            shortcuts: None,
            apps_folder: None,
            descriptions: HashMap::new(),
            usage: Vec::new(),
            app_order: Vec::new(),
        }
    }

    /// Reads the windows that count, the app of each, and what is in front.
    pub(crate) fn gather(&mut self, bin: Bin) -> Snapshot {
        let open = win_ops::list_open_windows();
        let z_order: Vec<isize> = open.iter().map(|w| w.hwnd).collect();
        let mut seen = Vec::with_capacity(open.len());
        for win in &open {
            let (app, known) = match self.windows.get(&win.hwnd) {
                Some(app) => (app.clone(), true),
                None => {
                    let own = self.identify(win.hwnd, win.pid, win.exe_path.as_deref());
                    if own.1 {
                        self.windows.insert(win.hwnd, own.0.clone());
                    }
                    own
                }
            };
            seen.push(FoundWindow {
                hwnd: win.hwnd,
                app,
                title: win.title.clone(),
                minimised: win.is_minimized,
                known,
            });
        }
        self.windows.retain(|hwnd, _| z_order.contains(hwnd));
        self.procs
            .retain(|pid, _| open.iter().any(|w| w.pid == *pid));

        let active_hwnd = foreground_window(&z_order);
        self.usage = next_usage(&self.usage, active_hwnd, &z_order);
        let mut current: Vec<AppKey> = Vec::new();
        for w in &seen {
            if !current.contains(&w.app.key) {
                current.push(w.app.key.clone());
            }
        }
        self.app_order = keep_app_order(&self.app_order, &current);
        let active = active_hwnd.and_then(|hwnd| {
            seen.iter()
                .find(|w| w.hwnd == hwnd)
                .map(|w| w.app.key.clone())
        });
        Snapshot {
            running: group_windows(&seen, &self.usage, &self.app_order),
            active,
            bin,
        }
    }

    /// How a program resolves when no window of it is open, so that a quiet desktop can still be
    /// checked. Uses the same steps as a window without an app id of its own.
    #[cfg(test)]
    pub(crate) fn identify_exe(&mut self, exe: &Path) -> App {
        self.build_process_app(0, Some(exe))
    }

    /// The app of a window, and whether the window itself could be asked.
    fn identify(&mut self, hwnd: isize, pid: u32, exe: Option<&Path>) -> (App, bool) {
        let window = HWND(hwnd as *mut _);
        // 1. The id the window carries itself. Browsers give every installed web app its own.
        let id = read_window_id(window);
        if let Ok(Some(id)) = &id {
            return (self.app_from_aumid(id, exe), true);
        }
        // 2. A packaged app shown through ApplicationFrameHost: the app is the process inside it.
        let framed = exe.is_some_and(is_frame_host)
            || window_class(window).eq_ignore_ascii_case("ApplicationFrameWindow");
        if framed && let Some((id, inner)) = inner_packaged_app(window) {
            return (self.app_from_aumid(&id, inner.as_deref()), true);
        }
        (self.process_app(pid, exe), id.is_ok())
    }

    /// The app of a process from what the process itself is, without the window's own id.
    fn process_app(&mut self, pid: u32, exe: Option<&Path>) -> App {
        let exe_buf = exe.map(Path::to_path_buf);
        if let Some(entry) = self.procs.get(&pid)
            && entry.exe == exe_buf
        {
            return entry.app.clone();
        }
        let app = self.build_process_app(pid, exe);
        self.procs.insert(
            pid,
            ProcEntry {
                exe: exe_buf,
                app: app.clone(),
            },
        );
        app
    }

    fn build_process_app(&mut self, pid: u32, exe: Option<&Path>) -> App {
        // 3. The packaged id of the process.
        if let Some(id) = process_aumid(pid) {
            return self.app_from_aumid(&id, exe);
        }
        let Some(exe) = exe else {
            return App {
                key: AppKey(format!("pid:{pid}")),
                name: "Application".into(),
                launch: Launch::Path(PathBuf::new()),
                program: None,
            };
        };
        // File Explorer has one well-known id, however a folder window was opened.
        if exe
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("explorer.exe"))
        {
            return self.app_from_aumid(EXPLORER_AUMID, Some(exe));
        }
        // 4. A Start menu or taskbar shortcut that starts this program.
        if let Some(shortcut) = match_shortcut(self.shortcuts(), exe).cloned() {
            return match shortcut.aumid {
                Some(id) => self.app_from_aumid(&id, Some(exe)),
                None => App {
                    key: AppKey(norm_path(exe)),
                    name: shortcut.name,
                    launch: Launch::Path(exe.to_path_buf()),
                    program: Some(exe.to_path_buf()),
                },
            };
        }
        // 5. The program itself.
        App {
            key: AppKey(norm_path(exe)),
            name: self.program_name(exe),
            launch: Launch::Path(exe.to_path_buf()),
            program: Some(exe.to_path_buf()),
        }
    }

    fn app_from_aumid(&mut self, id: &str, exe: Option<&Path>) -> App {
        let id = id.trim();
        let name = self.name_for_aumid(id, exe);
        let program = exe.map(Path::to_path_buf);
        if is_path_key(id) {
            return App {
                key: AppKey(id.to_ascii_lowercase()),
                name,
                launch: Launch::Path(PathBuf::from(id)),
                program,
            };
        }
        App {
            key: AppKey(id.to_ascii_lowercase()),
            name,
            launch: Launch::Id(id.to_string()),
            program,
        }
    }

    /// As the Start menu or `shell:AppsFolder` calls an app id, else as the program describes itself.
    fn name_for_aumid(&mut self, id: &str, exe: Option<&Path>) -> String {
        let lower = id.to_ascii_lowercase();
        let from_folder = self.apps_folder().get(&lower).cloned();
        if let Some(name) = from_folder {
            return name;
        }
        let from_shortcut = self
            .shortcuts()
            .iter()
            .find(|s| {
                s.aumid
                    .as_deref()
                    .is_some_and(|a| a.eq_ignore_ascii_case(id))
            })
            .map(|s| s.name.trim().to_string())
            .filter(|name| !name.is_empty());
        if let Some(name) = from_shortcut {
            return name;
        }
        match exe {
            Some(exe) => self.program_name(exe),
            None => id.to_string(),
        }
    }

    /// The description of a program from its version information, else its file name.
    fn program_name(&mut self, exe: &Path) -> String {
        if let Some(desc) = self.describe(exe) {
            return desc;
        }
        exe.file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| exe.to_string_lossy().into_owned())
    }

    fn describe(&mut self, exe: &Path) -> Option<String> {
        if let Some(found) = self.descriptions.get(exe) {
            return found.clone();
        }
        let found = file_description(exe);
        self.descriptions.insert(exe.to_path_buf(), found.clone());
        found
    }

    /// Shortcuts of the Start menu and of the taskbar pins, read the first time they are needed.
    fn shortcuts(&mut self) -> &[Shortcut] {
        if self.shortcuts.is_none() {
            let mut all = start_menu_shortcuts();
            if let Some(dir) = taskbar_pins_dir() {
                for path in lnk_files(&dir) {
                    all.push(read_shortcut(&path));
                }
            }
            self.shortcuts = Some(all);
        }
        self.shortcuts.as_deref().unwrap_or(&[])
    }

    /// Names of `shell:AppsFolder` by app id, read the first time they are needed.
    fn apps_folder(&mut self) -> &HashMap<String, String> {
        self.apps_folder.get_or_insert_with(|| {
            let mut names = HashMap::new();
            for app in win_ops::discover_installed_apps() {
                if let Some(id) = app.aumid {
                    names.entry(id.to_ascii_lowercase()).or_insert(app.name);
                }
            }
            names
        })
    }
}

/// The foreground window if it is one of `counted`, else the counted window that owns it or that it
/// belongs to. A window of our own process, the desktop or the taskbar gives `None`.
fn foreground_window(counted: &[isize]) -> Option<isize> {
    let foreground = unsafe { GetForegroundWindow() };
    if foreground.0.is_null() {
        return None;
    }
    let chain = [
        foreground.0 as isize,
        unsafe { GetAncestor(foreground, GA_ROOTOWNER) }.0 as isize,
        unsafe { GetAncestor(foreground, GA_ROOT) }.0 as isize,
    ];
    resolve_active(counted, &chain)
}

/// `System.AppUserModel.ID` that the window itself carries. A frozen window is not asked, since
/// its property store lives in its process; the process answers for it instead.
fn window_aumid(hwnd: HWND) -> Option<String> {
    read_window_id(hwnd).ok().flatten()
}

/// Tells a window without an id from one whose id can't be read.
pub(crate) fn read_window_id(hwnd: HWND) -> windows::core::Result<Option<String>> {
    if unsafe { IsHungAppWindow(hwnd).as_bool() } {
        return Err(E_FAIL.into());
    }
    let store: IPropertyStore = unsafe { SHGetPropertyStoreForWindow(hwnd)? };
    let value = unsafe { store.GetValue(&PKEY_APP_USER_MODEL_ID)? };
    let text = value.to_string();
    let text = text.trim();
    Ok((!text.is_empty()).then(|| text.to_owned()))
}

fn is_frame_host(exe: &Path) -> bool {
    exe.file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("ApplicationFrameHost.exe"))
}

/// The packaged app hosted by an ApplicationFrameHost frame: its id and the program that runs it.
fn inner_packaged_app(frame: HWND) -> Option<(String, Option<PathBuf>)> {
    struct Found {
        core: Option<(String, Option<PathBuf>)>,
        other: Option<(String, Option<PathBuf>)>,
    }
    unsafe extern "system" fn visit(child: HWND, lparam: LPARAM) -> BOOL {
        let found = unsafe { &mut *(lparam.0 as *mut Found) };
        if found.core.is_some() {
            return BOOL(0);
        }
        let pid = window_pid(child);
        let Some(id) = window_aumid(child).or_else(|| process_aumid(pid)) else {
            return BOOL(1);
        };
        let exe = process_exe(pid).filter(|p| !is_frame_host(p));
        if window_class(child).eq_ignore_ascii_case("Windows.UI.Core.CoreWindow") {
            found.core = Some((id, exe));
            return BOOL(0);
        }
        found.other.get_or_insert((id, exe));
        BOOL(1)
    }
    let mut found = Found {
        core: None,
        other: None,
    };
    unsafe {
        let _ = EnumChildWindows(
            Some(frame),
            Some(visit),
            LPARAM((&mut found as *mut Found) as isize),
        );
    }
    found.core.or(found.other)
}

#[cfg(test)]
mod tests {
    use super::{
        FoundWindow, RaisePlan, group_windows, keep_app_order, next_usage, raise_plan,
        resolve_active,
    };
    use crate::dock::apps::{App, AppKey, Launch, Window};

    fn app(key: &str, name: &str) -> App {
        App {
            key: AppKey(key.into()),
            name: name.into(),
            launch: Launch::Id(key.into()),
            program: None,
        }
    }

    fn key(key: &str) -> AppKey {
        AppKey(key.into())
    }

    fn found(hwnd: isize, key: &str, title: &str) -> FoundWindow {
        FoundWindow {
            hwnd,
            app: app(key, key),
            title: title.into(),
            minimised: false,
            known: true,
        }
    }

    #[test]
    fn apps_keep_the_place_where_they_were_first_seen() {
        let previous = vec![key("a"), key("b"), key("c")];
        let current = vec![key("c"), key("a"), key("d")];
        assert_eq!(
            keep_app_order(&previous, &current),
            vec![key("a"), key("c"), key("d")]
        );
        assert_eq!(keep_app_order(&[], &current), current);
        assert_eq!(keep_app_order(&previous, &[]), Vec::<AppKey>::new());
    }

    #[test]
    fn the_active_window_is_found_through_its_owner_or_root() {
        let counted = [10, 20, 30];
        assert_eq!(resolve_active(&counted, &[20, 20, 20]), Some(20));
        assert_eq!(resolve_active(&counted, &[99, 10, 10]), Some(10));
        assert_eq!(resolve_active(&counted, &[99, 98, 30]), Some(30));
        assert_eq!(resolve_active(&counted, &[99, 0, 0]), None);
    }

    #[test]
    fn usage_puts_the_active_window_first_and_keeps_the_rest() {
        // Focus moved from 1 to 2.
        assert_eq!(next_usage(&[1, 2, 3], Some(2), &[2, 1, 3]), vec![2, 1, 3]);
        // Focus moved from 1 to 3, which had been behind 2 in Z-order as well.
        assert_eq!(next_usage(&[1, 2, 3], Some(3), &[3, 1, 2]), vec![3, 1, 2]);
        // A new window that did not take the focus goes after the known ones.
        assert_eq!(next_usage(&[1, 2], None, &[3, 2, 1]), vec![1, 2, 3]);
        // A closed window drops out; a minimised one keeps its place.
        assert_eq!(next_usage(&[2, 1, 3], None, &[1, 3]), vec![1, 3]);
        // A new window that took the focus goes first.
        assert_eq!(next_usage(&[1, 2], Some(4), &[4, 1, 2]), vec![4, 1, 2]);
    }

    #[test]
    fn windows_group_by_app_in_first_seen_order_and_last_used_first() {
        let seen = vec![
            found(1, "a", "A1"),
            found(2, "b", "B1"),
            found(3, "a", "A2"),
            found(4, "c", "C1"),
        ];
        // 3 was used last, then 1, then 2; 4 is new.
        let usage = [3, 1, 2, 4];
        let order = keep_app_order(&[key("c"), key("b")], &[key("a"), key("b"), key("c")]);
        let running = group_windows(&seen, &usage, &order);
        let keys: Vec<&str> = running.iter().map(|r| r.app.key.0.as_str()).collect();
        assert_eq!(keys, vec!["c", "b", "a"]);
        let a: Vec<(isize, &str)> = running[2]
            .windows
            .iter()
            .map(|w: &Window| (w.hwnd, w.title.as_str()))
            .collect();
        assert_eq!(a, vec![(3, "A2"), (1, "A1")]);
        assert_eq!(running[0].app.name, "c");
    }

    #[test]
    fn the_focus_never_moves_an_app() {
        let mut usage = Vec::new();
        let mut order = Vec::new();
        let mut step = |focus: isize| {
            let z: Vec<isize> = match focus {
                1 => vec![1, 2],
                _ => vec![2, 1],
            };
            let seen: Vec<FoundWindow> = z
                .iter()
                .enumerate()
                .map(|(i, &h)| found(h, if h == 1 { "a" } else { "b" }, &format!("{i}")))
                .collect();
            let active = Some(focus);
            usage = next_usage(&usage, active, &z);
            let current: Vec<AppKey> = seen.iter().map(|w| w.app.key.clone()).collect();
            order = keep_app_order(&order, &current);
            let running = group_windows(&seen, &usage, &order);
            running
                .iter()
                .map(|r| r.app.key.0.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(step(1), vec!["a", "b"]);
        assert_eq!(step(2), vec!["a", "b"]);
        assert_eq!(step(1), vec!["a", "b"]);
    }

    #[test]
    fn windows_come_forward_in_their_order_and_minimised_ones_stay() {
        let plan = raise_plan(&[(2, true), (1, false), (3, false)]).unwrap();
        assert_eq!(
            plan,
            RaisePlan {
                restore: vec![],
                raise: vec![3, 1],
                focus: 1,
            }
        );
        let single = raise_plan(&[(7, false)]).unwrap();
        assert_eq!(single.raise, vec![7]);
        assert!(single.restore.is_empty());
        assert!(raise_plan(&[]).is_none());
    }

    #[test]
    fn when_all_are_minimised_only_the_last_used_comes_back() {
        let plan = raise_plan(&[(1, true), (2, true), (3, true)]).unwrap();
        assert_eq!(
            plan,
            RaisePlan {
                restore: vec![1],
                raise: vec![],
                focus: 1,
            }
        );
    }
}
