use super::{
    Click,
    broker::{self, Event, Helper},
    policy::{self, Gesture, Hit, Owed, Up},
};
use std::{
    cell::{Cell, RefCell},
    io,
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicU8, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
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

/// A click that Windows doesn't know of. The menu is asked for while the button is still down.
pub(super) struct Press {
    pub click: Click,
    pub start: Instant,
    state: AtomicU8,
    /// Where the button went up, which is where the menu comes.
    end: OnceLock<(i32, i32)>,
}
const HELD: u8 = 0;
const UP: u8 = 1;
const GONE: u8 = 2;
impl Press {
    pub fn held(&self) -> bool {
        self.state.load(Ordering::Acquire) == HELD
    }
    pub fn end(&self) -> (i32, i32) {
        *self.end.get().unwrap_or(&(self.click.x, self.click.y))
    }
    /// It was no click for a menu after all.
    pub fn gone(&self) -> bool {
        self.state.load(Ordering::Acquire) == GONE
    }
}

#[derive(Default)]
struct Orders {
    next: Option<Arc<Press>>,
    warm: bool,
    stop: bool,
    /// Why Windows got a click, for the log.
    passed: Option<&'static str>,
}

/// What the listener wants from the thread that has the helper. The newest click counts.
#[derive(Default)]
pub(super) struct Inbox {
    orders: Mutex<Orders>,
    bell: Condvar,
}
impl Inbox {
    fn tell(&self, act: impl FnOnce(&mut Orders)) {
        act(&mut self.orders.lock().unwrap());
        self.bell.notify_all();
    }
    fn passed(&self, why: &'static str) {
        self.tell(|own| own.passed = Some(why));
    }
    /// Whether the menu that is there now has to go.
    pub fn calls(&self) -> bool {
        let own = self.orders.lock().unwrap();
        own.stop || own.next.is_some()
    }
}

thread_local! {
    static GESTURE: Cell<Gesture> = const { Cell::new(Gesture::None) };
    static PRESS: RefCell<Option<Arc<Press>>> = const { RefCell::new(None) };
    static INBOX: RefCell<Option<Arc<Inbox>>> = const { RefCell::new(None) };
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

/// Why not to listen: never while something covers the screen, and never while the game runs.
/// `before` is what it was.
fn deaf(game: bool, before: Option<&'static str>) -> Option<&'static str> {
    const GAME: &str = "not listening: the game runs";
    if game {
        return Some(GAME);
    }
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            // There is none for a moment while it changes, which says nothing.
            return before.filter(|own| *own != GAME);
        }
        if matches!(class(hwnd).as_str(), "Progman" | "WorkerW") {
            return None;
        }
        if fullscreen(hwnd) {
            return Some("not listening: the window in front covers the screen");
        }
        (SHQueryUserNotificationState().ok() != Some(QUNS_ACCEPTS_NOTIFICATIONS))
            .then_some("not listening: Windows wants no notifications now")
    }
}

/// Another click puts the menu of Windows away, and ours comes instead.
fn cancel(gui: &GUITHREADINFO) {
    unsafe {
        for own in [gui.hwndMenuOwner, gui.hwndCapture] {
            if !own.is_invalid() {
                let _ = PostMessageW(Some(own), WM_CANCELMODE, WPARAM(0), LPARAM(0));
                return;
            }
        }
    }
}

/// The list of files at this point, and how far a click may move.
fn hit(pt: POINT) -> Option<(Click, (u32, u32))> {
    unsafe {
        let target = WindowFromPoint(pt);
        if !matches!(
            class(target).as_str(),
            "SysListView32" | "DirectUIHWND" | "SHELLDLL_DefView"
        ) {
            return None;
        }
        let root = GetAncestor(target, GA_ROOT);
        let id = pid(target);
        let desktop = match class(root).as_str() {
            "Progman" | "WorkerW" => id == pid(GetShellWindow()),
            "CabinetWClass" | "ExploreWClass" => false,
            _ => return None,
        };
        if (!desktop && fullscreen(root)) || !explorer(id) {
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
            if step > 0 || !desktop {
                if parent == root {
                    break;
                }
                parent = GetParent(parent).ok()?;
            }
            if class(parent) == "SHELLDLL_DefView" {
                let menu = (gui.flags.0 & (GUI_INMENUMODE | GUI_POPUPMENUMODE).0) != 0;
                let hit = Hit {
                    class: &class(target),
                    inside_view: within(parent, target),
                    busy: gui.flags.0 & (GUI_INMOVESIZE | GUI_SYSTEMMENUMODE).0 != 0,
                    editing: !gui.hwndCaret.is_invalid()
                        || matches!(
                            class(gui.hwndFocus).as_str(),
                            "Edit" | "RichEditD2DPT" | "RichEdit20W"
                        ),
                    captured_elsewhere: !menu
                        && !gui.hwndCapture.is_invalid()
                        && gui.hwndCapture != target,
                };
                let dpi = GetDpiForWindow(root);
                let metric = |which| GetSystemMetricsForDpi(which, dpi).max(1) as u32;
                let click = Click {
                    front: GetForegroundWindow().0 as isize,
                    root: root.0 as isize,
                    view: parent.0 as isize,
                    target: target.0 as isize,
                    pid: id,
                    desktop,
                    x: pt.x,
                    y: pt.y,
                };
                if !hit.eligible() {
                    INBOX.with_borrow(|own| {
                        if let Some(own) = own {
                            own.passed("Explorer was busy, or a name was being typed");
                        }
                    });
                    return None;
                }
                if menu {
                    cancel(&gui);
                }
                return Some((click, (metric(SM_CXDRAG), metric(SM_CYDRAG))));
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

fn settle(state: u8) {
    if let Some(own) = PRESS.take() {
        own.state.store(state, Ordering::Release);
        INBOX.with_borrow(|own| {
            if let Some(own) = own {
                own.bell.notify_all();
            }
        });
    }
}

/// Windows gets what was held back, once this one is through.
fn give_back() {
    settle(GONE);
    unsafe {
        let _ = PostThreadMessageW(GetCurrentThreadId(), GIVE, WPARAM(0), LPARAM(0));
    }
}

/// Whether to hold it back.
fn mouse(message: u32, event: &MSLLHOOKSTRUCT) -> bool {
    // Also what this gives back.
    let tried = cfg!(test) && event.dwExtraInfo == TRIED;
    if !tried && !policy::physical(event.flags, event.dwExtraInfo) {
        return false;
    }
    let mut own = GESTURE.get();
    let holds = match message {
        WM_MOUSEMOVE => {
            let held = PRESS.with_borrow(|own| own.as_ref().map(|own| own.start.elapsed()));
            if own.moved(event.pt.x, event.pt.y, held.unwrap_or_default()) {
                give_back();
                INBOX.with_borrow(|own| {
                    if let Some(own) = own {
                        own.passed("a drag");
                    }
                });
            }
            false
        }
        WM_RBUTTONDOWN => {
            let target = if modified() { None } else { hit(event.pt) };
            let holds = own.down(target);
            if holds && let Some((click, _)) = target {
                let press = Arc::new(Press {
                    click,
                    start: Instant::now(),
                    state: AtomicU8::new(HELD),
                    end: OnceLock::new(),
                });
                PRESS.set(Some(press.clone()));
                INBOX.with_borrow(|own| {
                    if let Some(own) = own {
                        own.tell(|own| own.next = Some(press));
                    }
                });
            }
            holds
        }
        WM_RBUTTONUP => match own.up() {
            Up::Pass => false,
            Up::Late => true,
            Up::Ours(_) => {
                PRESS.with_borrow(|own| {
                    if let Some(own) = own {
                        let _ = own.end.set((event.pt.x, event.pt.y));
                    }
                });
                settle(UP);
                true
            }
        },
        _ => {
            if own.give_back() {
                give_back();
            }
            false
        }
    };
    GESTURE.set(own);
    holds
}

unsafe extern "system" fn hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && mouse(w.0 as u32, unsafe { &*(l.0 as *const MSLLHOOKSTRUCT) }) {
        return LRESULT(1);
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

/// Where a point is for `SendInput`, on all screens together.
fn spot(at: i32, from: i32, all: i32) -> i32 {
    let all = i64::from(all.max(1));
    ((i64::from(at - from) * 65536 + 32768) / all) as i32
}

/// The click where it began, and the pointer back where it is, in one go.
fn press_at(click: Click, own: Owed) {
    let mut now = POINT::default();
    let (x, y, w, h) = unsafe {
        let _ = GetCursorPos(&mut now);
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    let input = |at: Option<POINT>, how| INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: at.map_or(0, |at| spot(at.x, x, w)),
                dy: at.map_or(0, |at| spot(at.y, y, h)),
                dwFlags: how,
                ..Default::default()
            },
        },
    };
    let go = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
    let mut all = vec![
        input(Some(click.point()), go),
        input(None, MOUSEEVENTF_RIGHTDOWN),
    ];
    if own == Owed::Click {
        all.push(input(None, MOUSEEVENTF_RIGHTUP));
    }
    all.push(input(Some(now), go));
    unsafe {
        SendInput(&all, size_of::<INPUT>() as i32);
    }
}

fn press() {
    let button = |how| INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: how,
                ..Default::default()
            },
        },
    };
    let all = [button(MOUSEEVENTF_RIGHTDOWN), button(MOUSEEVENTF_RIGHTUP)];
    unsafe {
        SendInput(&all, size_of::<INPUT>() as i32);
    }
}

/// The clicks of a test.
const TRIED: usize = 0x6c61_7373;
const GIVE: u32 = WM_APP + 1;
/// Whether to listen.
const LISTEN: u32 = WM_APP + 2;
const CHANGE: u32 = WM_APP + 3;

/// All mouse input waits for this thread, so it does nothing else.
fn run(inbox: Arc<Inbox>, ready: mpsc::Sender<u32>) {
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
        let mut msg = MSG::default();
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        INBOX.set(Some(inbox));
        let _ = ready.send(GetCurrentThreadId());
        let mut mouse = None;
        let end = |mouse: &mut Option<HHOOK>| {
            // Nothing is given back, as it could go to a game.
            GESTURE.set(Gesture::None);
            settle(GONE);
            if let Some(old) = mouse.take() {
                let _ = UnhookWindowsHookEx(old);
            }
        };
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            match msg.message {
                GIVE => {
                    let mut own = GESTURE.get();
                    let owed = own.owed();
                    GESTURE.set(own);
                    if let Some((click, own)) = owed {
                        press_at(click, own);
                    }
                }
                LISTEN if msg.wParam.0 == 0 => end(&mut mouse),
                LISTEN if mouse.is_none() => {
                    mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(hook), None, 0).ok();
                }
                _ => {}
            }
        }
        end(&mut mouse);
    }
}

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

/// Tells the other thread when to listen. What this asks can take a moment.
fn look(listener: u32, inbox: Arc<Inbox>, ready: mpsc::Sender<u32>) {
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
        // A window can grow over the screen without another one coming in front.
        let timer = SetTimer(None, 0, 1000, None);
        let _ = ready.send(GetCurrentThreadId());
        let mut before = Some("not listening yet");
        let mut game = genie::game_running();
        loop {
            let now = deaf(game, before);
            if now != before {
                before = now;
                let _ =
                    PostThreadMessageW(listener, LISTEN, WPARAM(now.is_none() as usize), LPARAM(0));
                inbox.tell(|own| own.warm = now.is_none());
                if let Some(why) = now {
                    inbox.passed(why);
                }
            }
            if GetMessageW(&mut msg, None, 0, 0).0 <= 0 {
                break;
            }
            if msg.message == CHANGE {
                game = genie::game_running();
            }
        }
        let _ = KillTimer(None, timer);
        let _ = UnhookWinEvent(watch);
    }
}

/// Whether the click still is what it was, with nothing else in front.
pub(super) fn current(click: Click, allow_popup: bool) -> bool {
    unsafe {
        let front = GetForegroundWindow();
        let target = HWND(click.target as _);
        pid(target) == click.pid
            && within(HWND(click.view as _), target)
            && IsWindowVisible(target).as_bool()
            // There is none for a moment while it changes.
            && (front.is_invalid()
                // One of ours was open, and what it leaves in front is no other's doing.
                || pid(HWND(click.front as _)) == GetCurrentProcessId()
                || [click.front, click.root].contains(&(front.0 as isize))
                // The desktop has two such windows.
                || (click.desktop
                    && pid(front) == click.pid
                    && matches!(class(front).as_str(), "Progman" | "WorkerW"))
                || (allow_popup && pid(front) == GetCurrentProcessId()))
    }
}

/// Explorer comes in front before it does something, as with a click of its own. Windows allows it
/// after a click in the menu.
pub(super) fn bring(click: Click) {
    unsafe {
        if GetForegroundWindow().0 as isize != click.root {
            let _ = SetForegroundWindow(HWND(click.root as _));
        }
    }
}

/// The menu of Windows, instead of the one that was there.
pub(super) fn native(click: Click) {
    if !current(click, true) {
        return;
    }
    bring(click);
    let hwnd = HWND(click.target as _);
    let point = (click.x as u16 as u32) | ((click.y as u16 as u32) << 16);
    let (w, l) = (WPARAM(hwnd.0 as usize), LPARAM(point as isize));
    unsafe {
        if PostMessageW(Some(hwnd), WM_CONTEXTMENU, w, l).is_err() {
            let _ = PostMessageW(Some(HWND(click.view as _)), WM_CONTEXTMENU, w, l);
        }
    }
}

/// There is no menu, so Windows gets the click after all.
pub(super) fn replay(own: &Press) {
    while own.held() && own.start.elapsed() < Duration::from_secs(10) {
        thread::sleep(Duration::from_millis(4));
    }
    let click = own.click;
    if own.held() || own.gone() || !current(click, false) {
        return;
    }
    unsafe {
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        if WindowFromPoint(click.point()).0 as isize != click.target {
            return;
        }
        let away = at != click.point();
        if away {
            let _ = SetCursorPos(click.x, click.y);
        }
        press();
        if away {
            let _ = SetCursorPos(at.x, at.y);
        }
    }
}

pub struct Listener {
    inbox: Arc<Inbox>,
    threads: Vec<(u32, JoinHandle<()>)>,
}
impl Listener {
    /// Start once, only on the real desktop when the setting is enabled.
    pub fn start(notify: impl Fn(Event) + Send + 'static) -> io::Result<Self> {
        if super::testing() {
            return Err(io::Error::other("not in a test"));
        }
        Self::begin(notify)
    }

    fn begin(notify: impl Fn(Event) + Send + 'static) -> io::Result<Self> {
        let mut own = Self {
            inbox: Arc::default(),
            threads: Vec::new(),
        };
        let inbox = own.inbox.clone();
        thread::Builder::new()
            .name("shell menus".into())
            .spawn(move || work(&inbox, &notify))?;
        let inbox = own.inbox.clone();
        let listener = own.thread("shell clicks", move |ready| run(inbox, ready))?;
        let inbox = own.inbox.clone();
        own.thread("shell front", move |ready| look(listener, inbox, ready))?;
        Ok(own)
    }

    fn thread(
        &mut self,
        name: &str,
        does: impl FnOnce(mpsc::Sender<u32>) + Send + 'static,
    ) -> io::Result<u32> {
        let (ready, wait) = mpsc::channel();
        let thread = thread::Builder::new()
            .name(name.into())
            .spawn(move || does(ready))?;
        let id = wait.recv().map_err(io::Error::other)?;
        self.threads.push((id, thread));
        Ok(id)
    }
}

/// Has the helper, which is ready before the click.
fn work(inbox: &Inbox, notify: &impl Fn(Event)) {
    let mut helper: Option<Helper> = None;
    loop {
        let (press, warm, passed) = {
            let mut own = inbox.orders.lock().unwrap();
            if own.next.is_none() && !own.stop && own.passed.is_none() {
                own = inbox
                    .bell
                    .wait_timeout(own, Duration::from_secs(1))
                    .unwrap()
                    .0;
            }
            if own.stop {
                return;
            }
            (own.next.take(), own.warm, own.passed.take())
        };
        if let Some(why) = passed {
            broker::note(why);
        }
        if !warm && press.is_none() {
            helper = None;
            continue;
        }
        if helper.as_mut().is_none_or(|own| !own.alive()) {
            helper = Helper::spawn()
                .inspect_err(|err| broker::note(&format!("no helper: {err}")))
                .ok();
        }
        if let Some(press) = press {
            helper = match helper.take() {
                Some(own) => broker::serve_click(own, &press, inbox, notify),
                None => {
                    replay(&press);
                    None
                }
            };
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.inbox.tell(|own| own.stop = true);
        // First the one that tells the other.
        while let Some((id, thread)) = self.threads.pop() {
            unsafe {
                let _ = PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Clicks twice with the real mouse on a piece of the desktop in sight, for some two seconds.
    /// `GLASS_HELPER` is the program that has the helper.
    #[test]
    #[ignore = "takes the mouse"]
    fn windows_never_takes_the_button_for_held() {
        let menus = || unsafe {
            let own = FindWindowExW(None, None, windows::core::w!("#32768"), None);
            own.is_ok_and(|own| IsWindowVisible(own).as_bool())
        };
        let button = |how| unsafe {
            let own = INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dwFlags: how,
                        dwExtraInfo: TRIED,
                        ..Default::default()
                    },
                },
            };
            assert_eq!(SendInput(&[own], size_of::<INPUT>() as i32), 1);
        };
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let (send, events) = mpsc::channel();
        let listener = Listener::begin(move |own| {
            let _ = send.send((Instant::now(), own));
        });
        let _listener = listener.unwrap();
        // The helper loads its extensions.
        thread::sleep(Duration::from_millis(900));
        let at = crate::rightclick::view::in_sight().expect("no desktop in sight");
        let mut before = POINT::default();
        unsafe {
            GetCursorPos(&mut before).unwrap();
            SetCursorPos(at.x, at.y).unwrap();
        }
        let mut said = Vec::new();
        for round in 0..2 {
            button(MOUSEEVENTF_RIGHTDOWN);
            thread::sleep(Duration::from_millis(70));
            button(MOUSEEVENTF_RIGHTUP);
            let up = Instant::now();
            let shown = loop {
                match events.recv_timeout(Duration::from_millis(900)) {
                    Ok((when, Event::Show { session, menu, .. })) => {
                        break Some((when, session, menu));
                    }
                    Ok(_) => {}
                    Err(_) => break None,
                }
            };
            let held = unsafe { GetAsyncKeyState(VK_RBUTTON.0.into()) } < 0;
            said.push(format!(
                "{round}: button held {held}, menu of Windows {}",
                menus()
            ));
            if let Some((when, session, menu)) = shown {
                let rows = menu.items.len();
                said.push(format!(
                    "  ours after {:?}, {rows} rows",
                    when.saturating_duration_since(up)
                ));
                assert!(session.claims());
                if round == 0 {
                    session.dismiss();
                } else {
                    session.native();
                    thread::sleep(Duration::from_millis(400));
                    said.push(format!("  asked for the one of Windows: {}", menus()));
                    unsafe {
                        let own = FindWindowExW(None, None, windows::core::w!("#32768"), None);
                        if let Ok(own) = own {
                            let _ = PostMessageW(
                                Some(own),
                                WM_KEYDOWN,
                                WPARAM(VK_ESCAPE.0 as usize),
                                LPARAM(0),
                            );
                            let _ = PostMessageW(
                                Some(GetShellWindow()),
                                WM_CANCELMODE,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    }
                }
            } else {
                said.push("  ours never came".into());
            }
            thread::sleep(Duration::from_millis(150));
        }
        let _ = unsafe { SetCursorPos(before.x, before.y) };
        println!("{}", said.join("\n"));
        assert!(
            !said
                .iter()
                .any(|own| own.contains("held true") || own.contains("never"))
        );
    }

    #[test]
    fn a_drag_begins_on_the_same_pixel() {
        for (from, all) in [(0, 2560), (-1920, 4480), (0, 1366), (-1080, 5000)] {
            for at in from..from + all {
                let own = i64::from(spot(at, from, all));
                assert_eq!((own * i64::from(all)) >> 16, i64::from(at - from));
            }
        }
    }

    /// The menu is one of this test. Only for a desktop that nobody sees.
    #[test]
    #[ignore = "opens a menu, run it on a hidden desktop"]
    fn the_next_click_puts_the_menu_of_windows_away() {
        let (send, thread) = mpsc::channel();
        let menu = thread::spawn(move || unsafe {
            let class = windows::core::w!("Static");
            let style = WS_POPUP | WS_VISIBLE;
            let none = Default::default();
            let own = CreateWindowExW(
                none, class, None, style, 0, 0, 300, 300, None, None, None, None,
            );
            let own = own.unwrap();
            let menu = CreatePopupMenu().unwrap();
            AppendMenuW(menu, MF_STRING, 1, windows::core::w!("Row")).unwrap();
            send.send(GetCurrentThreadId()).unwrap();
            let _ = SetForegroundWindow(own);
            let _ = TrackPopupMenu(menu, TPM_RETURNCMD, 50, 50, None, own, None);
        });
        let thread = thread.recv().unwrap();
        let look = || {
            let mut gui = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            unsafe { GetGUIThreadInfo(thread, &mut gui) }
                .ok()
                .map(|()| gui)
        };
        let start = Instant::now();
        let gui = loop {
            assert!(start.elapsed() < Duration::from_secs(5), "no menu");
            match look() {
                Some(gui) if gui.flags.0 & GUI_INMENUMODE.0 != 0 => break gui,
                _ => thread::sleep(Duration::from_millis(5)),
            }
        };
        println!("flags {:#x}", gui.flags.0);
        thread::sleep(Duration::from_millis(200));
        let start = Instant::now();
        cancel(&gui);
        while !menu.is_finished() {
            assert!(start.elapsed() < Duration::from_secs(2), "it stayed");
            thread::sleep(Duration::from_millis(1));
        }
        println!("gone after {:?}", start.elapsed());
    }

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
