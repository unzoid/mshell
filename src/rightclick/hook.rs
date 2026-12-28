use super::{
    Click,
    broker::{self, Event},
    policy::{self, Gesture, Hit},
};
use std::{
    cell::{Cell, RefCell},
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    thread::{self, JoinHandle},
    time::Instant,
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{
            ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromWindow,
        },
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        System::{SystemInformation::GetWindowsDirectoryW, Threading::*},
        UI::{
            Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
            HiDpi::*,
            Input::KeyboardAndMouse::*,
            Shell::{QUNS_ACCEPTS_NOTIFICATIONS, SHQueryUserNotificationState},
            WindowsAndMessaging::*,
        },
    },
    core::PWSTR,
};

#[derive(Clone, Copy, PartialEq)]
struct Front {
    hwnd: HWND,
    pid: u32,
    desktop: bool,
    threshold: (u32, u32),
}

struct Pending {
    click: Click,
    start: Instant,
    accepted: mpsc::Receiver<()>,
}

thread_local! {
    static FRONT: Cell<Option<Front>> = const { Cell::new(None) };
    static GESTURE: RefCell<Gesture> = RefCell::default();
    static CLICKS: RefCell<Option<SyncSender<Option<Pending>>>> = const { RefCell::new(None) };
}

fn class(hwnd: HWND) -> String {
    let mut name = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut name) };
    String::from_utf16_lossy(&name[..len as usize])
}

fn pid(hwnd: HWND) -> u32 {
    let mut id = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut id));
    }
    id
}

/// Whether it runs as administrator. With User Account Control switched off everything does.
fn elevated(process: HANDLE) -> Option<bool> {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token).is_err() {
            return None;
        }
        let mut info = TOKEN_ELEVATION::default();
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some((&raw mut info).cast()),
            size_of_val(&info) as u32,
            &mut 0,
        );
        let _ = CloseHandle(token);
        ok.is_ok().then_some(info.TokenIsElevated != 0)
    }
}

/// The helper asks Explorer, and carries out what is chosen with the rights of the shell. So both
/// must have the same ones.
fn equal(process: HANDLE) -> bool {
    let own = elevated(unsafe { GetCurrentProcess() });
    own.is_some() && own == elevated(process)
}

/// Explorer itself, with the same rights as the shell.
fn explorer(id: u32) -> bool {
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) else {
            return false;
        };
        let mut path = [0u16; 512];
        let mut len = path.len() as u32;
        let ok = equal(process)
            && QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                PWSTR(path.as_mut_ptr()),
                &mut len,
            )
            .is_ok();
        let _ = CloseHandle(process);
        let mut win = [0u16; 512];
        let n = GetWindowsDirectoryW(Some(&mut win)) as usize;
        ok && n > 0
            && n < win.len()
            && String::from_utf16_lossy(&path[..len as usize]).eq_ignore_ascii_case(&format!(
                "{}\\explorer.exe",
                String::from_utf16_lossy(&win[..n])
            ))
    }
}

fn fullscreen(hwnd: HWND) -> bool {
    unsafe {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut client = RECT::default();
        let mut pos = POINT::default();
        if !GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL), &mut info).as_bool()
            || GetClientRect(hwnd, &mut client).is_err()
            || !ClientToScreen(hwnd, &mut pos).as_bool()
        {
            return true;
        }
        let screen = info.rcMonitor;
        pos.x <= screen.left
            && pos.y <= screen.top
            && pos.x + client.right >= screen.right
            && pos.y + client.bottom >= screen.bottom
    }
}

fn front() -> Option<Front> {
    unsafe {
        let hwnd = GetForegroundWindow();
        let desktop = match class(hwnd).as_str() {
            "Progman" | "WorkerW" => true,
            "CabinetWClass" | "ExploreWClass" => false,
            _ => return None,
        };
        let id = pid(hwnd);
        let shell = !desktop || id == pid(GetShellWindow());
        let covered = (!desktop && fullscreen(hwnd))
            || SHQueryUserNotificationState().ok() != Some(QUNS_ACCEPTS_NOTIFICATIONS);
        if !policy::listen(shell, explorer(id), covered) {
            return None;
        }
        let dpi = GetDpiForWindow(hwnd);
        let metric = |which| GetSystemMetricsForDpi(which, dpi).max(1) as u32;
        Some(Front {
            hwnd,
            pid: id,
            desktop,
            threshold: (metric(SM_CXDRAG), metric(SM_CYDRAG)),
        })
    }
}

fn hit(front: Front, pt: POINT) -> Option<Click> {
    unsafe {
        if GetForegroundWindow() != front.hwnd || (!front.desktop && fullscreen(front.hwnd)) {
            return None;
        }
        let target = WindowFromPoint(pt);
        if pid(target) != front.pid {
            return None;
        }
        let root = GetAncestor(target, GA_ROOT);
        if root != front.hwnd
            && !(front.desktop && matches!(class(root).as_str(), "Progman" | "WorkerW"))
        {
            return None;
        }
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        GetGUIThreadInfo(GetWindowThreadProcessId(target, None), &mut gui).ok()?;
        let mut parent = target;
        for step in 0..8 {
            // With the icons of the desktop hidden there is no list in front of the view.
            if step > 0 || !front.desktop {
                if parent == root {
                    break;
                }
                parent = GetParent(parent).ok()?;
            }
            if class(parent) == "SHELLDLL_DefView" {
                let hit = Hit {
                    class: &class(target),
                    inside_view: within(parent, target),
                    busy: gui.flags.0
                        & (GUI_INMENUMODE
                            | GUI_INMOVESIZE
                            | GUI_POPUPMENUMODE
                            | GUI_SYSTEMMENUMODE)
                            .0
                        != 0,
                    editing: !gui.hwndCaret.is_invalid()
                        || matches!(
                            class(gui.hwndFocus).as_str(),
                            "Edit" | "RichEditD2DPT" | "RichEdit20W"
                        ),
                    captured_elsewhere: !gui.hwndCapture.is_invalid() && gui.hwndCapture != target,
                };
                return hit.eligible().then_some(Click {
                    root: front.hwnd.0 as isize,
                    view: parent.0 as isize,
                    target: target.0 as isize,
                    pid: front.pid,
                    desktop: front.desktop,
                    x: pt.x,
                    y: pt.y,
                });
            }
        }
        None
    }
}

/// The view of the desktop itself counts too.
fn within(view: HWND, target: HWND) -> bool {
    view == target || unsafe { IsChild(view, target) }.as_bool()
}

fn modified() -> bool {
    [
        VK_SHIFT,
        VK_CONTROL,
        VK_MENU,
        VK_LWIN,
        VK_RWIN,
        VK_LBUTTON,
        VK_MBUTTON,
        VK_XBUTTON1,
        VK_XBUTTON2,
    ]
    .iter()
    .any(|key| unsafe { GetAsyncKeyState(key.0.into()) } < 0)
}

fn mouse(message: u32, event: &MSLLHOOKSTRUCT) -> bool {
    let Some(front) = FRONT.get() else {
        return false;
    };
    let pt = event.pt;
    if message == WM_MOUSEMOVE {
        GESTURE.with_borrow_mut(|g| g.moved(pt.x, pt.y, front.threshold));
        return false;
    }
    if !matches!(message, WM_RBUTTONDOWN | WM_RBUTTONUP) {
        GESTURE.set(Gesture::default());
        return false;
    }
    let skip = !policy::physical(event.flags, event.dwExtraInfo) || modified();
    let target = if skip { None } else { hit(front, pt) };
    if message == WM_RBUTTONDOWN {
        GESTURE.with_borrow_mut(|g| g.down(target, skip));
        return false;
    }
    let Some(click) = GESTURE.with_borrow_mut(|g| g.up(target, skip, front.threshold)) else {
        return false;
    };
    // Never queue a second click behind a slow extension.
    let (release, accepted) = mpsc::channel();
    let pending = Pending {
        click,
        start: Instant::now(),
        accepted,
    };
    if !CLICKS.with_borrow(|tx| {
        tx.as_ref()
            .is_some_and(|tx| tx.try_send(Some(pending)).is_ok())
    }) {
        return false;
    }
    // Explorer got the down for selection and drag detection. If we can't end capture
    // on its thread, pass the matching up and cancel the reservation.
    unsafe {
        PostMessageW(
            Some(HWND(click.target as _)),
            WM_CANCELMODE,
            WPARAM(0),
            LPARAM(0),
        )
        .is_ok()
            && release.send(()).is_ok()
    }
}

/// A right click beside the window in front first brings Explorer there, and only then this listens.
/// So the button may be down by now.
fn catch_up() {
    let mut pt = POINT::default();
    let down = unsafe {
        let _ = GetCursorPos(&mut pt);
        GetAsyncKeyState(VK_RBUTTON.0.into()) < 0
    };
    if down && let Some(front) = FRONT.get() {
        let skip = modified();
        let target = if skip { None } else { hit(front, pt) };
        GESTURE.with_borrow_mut(|g| g.down(target, skip));
    }
}

unsafe extern "system" fn hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && mouse(w.0 as u32, unsafe { &*(l.0 as *const MSLLHOOKSTRUCT) }) {
        return LRESULT(1);
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

const CHANGE: u32 = WM_APP + 1;
unsafe extern "system" fn changed(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    unsafe {
        let _ = PostThreadMessageW(GetCurrentThreadId(), CHANGE, WPARAM(0), LPARAM(0));
    }
}

fn run(
    tx: SyncSender<Option<Pending>>,
    warm: Arc<AtomicBool>,
    ready: mpsc::Sender<io::Result<u32>>,
) {
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        let watch = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(changed),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
        if watch.is_invalid() {
            let _ = ready.send(Err(io::Error::last_os_error()));
            return;
        }
        CLICKS.set(Some(tx));
        let _ = ready.send(Ok(GetCurrentThreadId()));
        let mut mouse = None;
        let mut timer = 0;
        'all: loop {
            let next = front();
            if FRONT.replace(next) != next || mouse.is_none() {
                GESTURE.set(Gesture::default());
                if let Some(old) = mouse.take() {
                    let _ = UnhookWindowsHookEx(old);
                }
                if next.is_some() {
                    mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(hook), None, 0).ok();
                    catch_up();
                }
            }
            if warm.swap(mouse.is_some(), Ordering::AcqRel) != mouse.is_some() {
                CLICKS.with_borrow(|tx| {
                    if let Some(tx) = tx {
                        let _ = tx.try_send(None);
                    }
                });
            }
            // F11 can change coverage without changing foreground windows.
            if timer != 0
                && !matches!(
                    class(GetForegroundWindow()).as_str(),
                    "CabinetWClass" | "ExploreWClass"
                )
            {
                let _ = KillTimer(None, timer);
                timer = 0;
            } else if timer == 0
                && matches!(
                    class(GetForegroundWindow()).as_str(),
                    "CabinetWClass" | "ExploreWClass"
                )
            {
                timer = SetTimer(None, 0, 300, None);
            }
            loop {
                if GetMessageW(&mut msg, None, 0, 0).0 <= 0 {
                    break 'all;
                }
                // The mouse waits for this thread, so the timer only asks what is quick to answer.
                let same = msg.message == WM_TIMER
                    && FRONT.get().is_some_and(|own| {
                        own.hwnd == GetForegroundWindow() && (own.desktop || !fullscreen(own.hwnd))
                    });
                if !same {
                    break;
                }
            }
        }
        if let Some(old) = mouse {
            let _ = UnhookWindowsHookEx(old);
        }
        if timer != 0 {
            let _ = KillTimer(None, timer);
        }
        let _ = UnhookWinEvent(watch);
    }
}

pub(super) fn current(click: Click, allow_popup: bool) -> bool {
    unsafe {
        let foreground = GetForegroundWindow();
        let target = HWND(click.target as _);
        pid(target) == click.pid
            && within(HWND(click.view as _), target)
            && IsWindowVisible(target).as_bool()
            && ((foreground.0 as isize == click.root && (click.desktop || !fullscreen(foreground)))
                // The desktop has two such windows, and a click can bring the other one in front.
                || (click.desktop
                    && pid(foreground) == click.pid
                    && matches!(class(foreground).as_str(), "Progman" | "WorkerW"))
                || (allow_popup && pid(foreground) == GetCurrentProcessId()))
    }
}

/// On a quick click Explorer may have got the message to end its capture before the button.
pub(super) fn let_go(click: Click) {
    unsafe {
        let target = HWND(click.target as _);
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if GetGUIThreadInfo(GetWindowThreadProcessId(target, None), &mut gui).is_ok()
            && gui.hwndCapture == target
        {
            let _ = PostMessageW(Some(target), WM_CANCELMODE, WPARAM(0), LPARAM(0));
        }
    }
}

pub(super) fn native(click: Click) {
    let_go(click);
    if !current(click, true) {
        return;
    }
    let hwnd = HWND(click.target as _);
    let point = (click.x as u16 as u32) | ((click.y as u16 as u32) << 16);
    unsafe {
        if PostMessageW(
            Some(hwnd),
            WM_CONTEXTMENU,
            WPARAM(hwnd.0 as usize),
            LPARAM(point as isize),
        )
        .is_err()
        {
            let _ = PostMessageW(
                Some(HWND(click.view as _)),
                WM_CONTEXTMENU,
                WPARAM(hwnd.0 as usize),
                LPARAM(point as isize),
            );
        }
    }
}

pub struct Listener {
    id: u32,
    thread: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
}
impl Listener {
    /// Start once, only on the real desktop when the setting is enabled.
    pub fn start(notify: impl Fn(Event) + Send + 'static) -> io::Result<Self> {
        if super::testing() {
            return Err(io::Error::other("not in a test"));
        }
        let (tx, rx) = mpsc::sync_channel::<Option<Pending>>(0);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let warm = Arc::new(AtomicBool::new(false));
        let wanted = warm.clone();
        thread::Builder::new()
            .name("shell menus".into())
            .spawn(move || {
                let mut idle = None;
                loop {
                    if !wanted.load(Ordering::Acquire) {
                        idle = None;
                    } else if idle
                        .as_mut()
                        .is_none_or(|own: &mut broker::Helper| !own.alive())
                    {
                        idle = broker::Helper::spawn().ok();
                    }
                    match rx.recv_timeout(std::time::Duration::from_secs(1)) {
                        Ok(Some(pending)) if pending.accepted.recv().is_ok() => {
                            if let Some(helper) = idle.take() {
                                broker::serve_click(
                                    helper,
                                    pending.click,
                                    pending.start,
                                    &stopped,
                                    &notify,
                                );
                            } else {
                                native(pending.click);
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        _ => {}
                    }
                }
            })?;
        let (ready, wait) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("shell clicks".into())
            .spawn(move || run(tx, warm, ready))?;
        let id = wait.recv().map_err(io::Error::other)??;
        Ok(Self {
            id,
            thread: Some(thread),
            stop,
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        unsafe {
            let _ = PostThreadMessageW(self.id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only asks, and only what the shell asks when Explorer comes in front.
    #[test]
    #[ignore = "requires the desktop of Explorer"]
    fn the_explorer_of_this_desktop_counts() {
        let shell = unsafe { GetShellWindow() };
        let start = Instant::now();
        assert!(explorer(pid(shell)));
        let state = unsafe { SHQueryUserNotificationState() };
        println!("{state:?} after {:?}", start.elapsed());
    }
}
