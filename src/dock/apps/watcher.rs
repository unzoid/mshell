//! Watches the desktop on a thread of its own: collects a Snapshot when asked and at the latest
//! every two seconds, and wakes the UI window as soon as a window opens, closes, moves to the
//! front, is minimised, renamed, cloaked or shown.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::{
    SHCNE_CREATE, SHCNE_DELETE, SHCNE_MKDIR, SHCNE_RENAMEITEM, SHCNE_RMDIR, SHCNE_UPDATEDIR,
    SHCNE_UPDATEITEM, SHCNRF_InterruptLevel, SHCNRF_ShellLevel, SHChangeNotifyDeregister,
    SHChangeNotifyEntry, SHChangeNotifyRegister, SHQUERYRBINFO, SHQueryRecycleBinW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DeregisterShellHookWindow, DestroyWindow,
    DispatchMessageW, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE,
    EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, GA_ROOT, GWLP_USERDATA, GetAncestor,
    GetMessageW, GetWindowLongPtrW, KillTimer, MSG, PostMessageW, RegisterClassW,
    RegisterShellHookWindow, SetTimer, SetWindowLongPtrW, TranslateMessage, WINDOW_EX_STYLE,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP, WM_NCCREATE, WM_TIMER, WNDCLASSW,
    WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, w};

use super::identity::Gatherer;
use super::win::Com;
use super::{Bin, Snapshot};

/// How long events are gathered before a Snapshot is made, so that one action's burst of events
/// costs one Snapshot.
const BURST: Duration = Duration::from_millis(30);
/// A Snapshot is made at least this often even when no event arrives.
const PERIOD: Duration = Duration::from_secs(2);
/// The Recycle Bin is asked at most this often.
const BIN_PERIOD: Duration = Duration::from_secs(5);

const TIMER_ID: usize = 1;
const WM_APP_ASK: u32 = WM_APP + 1;
const WM_APP_STOP: u32 = WM_APP + 2;
const WM_APP_EVENT: u32 = WM_APP + 3;
const WM_BIN_CHANGED: u32 = WM_APP + 4;
const HSHELL_REDRAW: u32 = 0x0006;
const HSHELL_FLASH: u32 = 0x8006;

// The hook callback and the window procedure get no context pointer, so the thread's own hidden
// window and its pending flags live here. One Watcher per process is expected.
static HOOK_WAKE: AtomicIsize = AtomicIsize::new(0);
static HOOK_DIRTY: AtomicBool = AtomicBool::new(false);
static ASKED: AtomicBool = AtomicBool::new(false);
static STOPPED: AtomicBool = AtomicBool::new(false);
static BIN_DIRTY: AtomicBool = AtomicBool::new(false);

type AttentionCallback = Box<dyn Fn(isize) + Send>;

/// What the shell hook and the callbacks share with the UI.
struct AttentionShared {
    /// The UI window that gets the attention message.
    hwnd: isize,
    /// Zero when the UI does not want a message.
    message: AtomicU32,
    pending: Mutex<VecDeque<isize>>,
    callbacks: Mutex<Vec<AttentionCallback>>,
}

impl AttentionShared {
    fn raise(&self, target: isize) {
        if target == 0 {
            return;
        }
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if !pending.contains(&target) {
            if pending.len() >= 32 {
                pending.pop_front();
            }
            pending.push_back(target);
        }
        drop(pending);
        let message = self.message.load(Ordering::Relaxed);
        if message != 0 && self.hwnd != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(self.hwnd as *mut _)),
                    message,
                    WPARAM(target as usize),
                    LPARAM(0),
                );
            }
        }
        let callbacks = self.callbacks.lock().unwrap_or_else(|e| e.into_inner());
        for callback in callbacks.iter() {
            callback(target);
        }
    }
}

/// Keeps a Snapshot up to date on a thread of its own.
///
/// `hwnd` gets `message` with wParam zero each time the Snapshot changes. The window is never
/// touched from the watcher thread except by that message and, once [`Watcher::attention`] is set,
/// by the attention message, whose wParam is the window that asks for attention.
pub struct Watcher {
    hidden: Arc<AtomicIsize>,
    snapshot: Arc<Mutex<Option<Snapshot>>>,
    attention: Arc<AttentionShared>,
    thread: Option<JoinHandle<()>>,
}

impl Watcher {
    pub fn new(hwnd: HWND, message: u32) -> Self {
        let ui = hwnd.0 as isize;
        let hidden = Arc::new(AtomicIsize::new(0));
        let snapshot = Arc::new(Mutex::new(None));
        let attention = Arc::new(AttentionShared {
            hwnd: ui,
            message: AtomicU32::new(0),
            pending: Mutex::new(VecDeque::new()),
            callbacks: Mutex::new(Vec::new()),
        });
        let (ready_tx, ready_rx) = mpsc::channel::<isize>();
        let thread = {
            let snapshot = snapshot.clone();
            let attention = attention.clone();
            std::thread::Builder::new()
                .name("dock-apps".into())
                .spawn(move || run_thread(ui, message, snapshot, attention, ready_tx))
                .ok()
        };
        let first = if thread.is_some() {
            ready_rx.recv_timeout(Duration::from_secs(5)).unwrap_or(0)
        } else {
            0
        };
        hidden.store(first, Ordering::Release);
        Self {
            hidden,
            snapshot,
            attention,
            thread,
        }
    }

    /// Asks for a fresh Snapshot now.
    pub fn ask(&self) {
        let hidden = self.hidden.load(Ordering::Acquire);
        if hidden != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(hidden as *mut _)),
                    WM_APP_ASK,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    /// The latest Snapshot that was not taken yet.
    pub fn take(&self) -> Option<Snapshot> {
        self.snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    /// Makes a window that asks for attention post `message` to the window given to [`Watcher::new`],
    /// with the window that asks as wParam. Zero turns the message off; callbacks still run.
    ///
    /// The shell hook that feeds this is registered on the watcher's own hidden window, so the UI
    /// window needs no shell hook of its own and no window procedure of ours.
    pub fn attention(&self, message: u32) {
        self.attention.message.store(message, Ordering::Relaxed);
    }

    /// Calls `callback` with the window that asks for attention. It runs on the watcher thread, so
    /// keep it short and do not call back into the Watcher from it.
    pub fn on_attention(&self, callback: impl Fn(isize) + Send + 'static) {
        self.attention
            .callbacks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Box::new(callback));
    }

    /// The oldest window that asked for attention since the last call.
    pub fn take_attention(&self) -> Option<isize> {
        self.attention
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        STOPPED.store(true, Ordering::SeqCst);
        let hidden = self.hidden.load(Ordering::Acquire);
        if hidden != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(hidden as *mut _)),
                    WM_APP_STOP,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run_thread(
    ui: isize,
    message: u32,
    snapshot: Arc<Mutex<Option<Snapshot>>>,
    attention: Arc<AttentionShared>,
    ready: Sender<isize>,
) {
    let _com = Com::init();
    HOOK_DIRTY.store(false, Ordering::SeqCst);
    ASKED.store(false, Ordering::SeqCst);
    STOPPED.store(false, Ordering::SeqCst);
    BIN_DIRTY.store(false, Ordering::SeqCst);
    HOOK_WAKE.store(0, Ordering::SeqCst);

    let Some(window) = create_hidden(&attention) else {
        let _ = ready.send(0);
        return;
    };
    HOOK_WAKE.store(window.0 as isize, Ordering::SeqCst);
    let hooks = install_hooks();
    let shell_hook = unsafe { RegisterShellHookWindow(window).as_bool() };
    let notify = register_shell_notify(window);
    let _ = ready.send(window.0 as isize);

    let mut gatherer = Gatherer::new();
    let mut bin = read_bin();
    let mut last: Option<Snapshot> = None;
    let mut dirty_since: Option<Instant> = None;
    let mut next_period = Instant::now();
    let mut next_bin = Instant::now() + BIN_PERIOD;
    let mut force = true;
    let mut armed: Option<Instant> = None;

    loop {
        if HOOK_DIRTY.swap(false, Ordering::SeqCst) && dirty_since.is_none() {
            dirty_since = Some(Instant::now());
        }
        if ASKED.swap(false, Ordering::SeqCst) {
            force = true;
        }
        if STOPPED.load(Ordering::SeqCst) {
            break;
        }

        let now = Instant::now();
        if BIN_DIRTY.swap(false, Ordering::SeqCst) || now >= next_bin {
            bin = read_bin();
            next_bin = now + BIN_PERIOD;
        }
        let burst_due = dirty_since.is_some_and(|start| now >= start + BURST);
        if force || now >= next_period || burst_due {
            force = false;
            dirty_since = None;
            next_period = now + PERIOD;
            let fresh = gatherer.gather(bin);
            if last.as_ref() != Some(&fresh) {
                *snapshot.lock().unwrap_or_else(|e| e.into_inner()) = Some(fresh.clone());
                if ui != 0 && message != 0 {
                    unsafe {
                        let _ =
                            PostMessageW(Some(HWND(ui as *mut _)), message, WPARAM(0), LPARAM(0));
                    }
                }
                last = Some(fresh);
            }
            continue;
        }

        let mut wake = next_period.min(next_bin);
        if let Some(start) = dirty_since {
            wake = wake.min(start + BURST);
        }
        if armed != Some(wake) {
            let delay = wake
                .saturating_duration_since(Instant::now())
                .as_millis()
                .clamp(1, 60_000) as u32;
            unsafe {
                SetTimer(Some(window), TIMER_ID, delay, None);
            }
            armed = Some(wake);
        }
        let mut msg = MSG::default();
        if unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 <= 0 {
            break;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if msg.message == WM_TIMER {
            armed = None;
        }
    }

    unsafe {
        if notify != 0 {
            let _ = SHChangeNotifyDeregister(notify);
        }
        if shell_hook {
            let _ = DeregisterShellHookWindow(window);
        }
        for hook in hooks {
            if !hook.is_invalid() {
                let _ = UnhookWinEvent(hook);
            }
        }
        let _ = KillTimer(Some(window), TIMER_ID);
        let _ = DestroyWindow(window);
    }
    HOOK_WAKE.store(0, Ordering::SeqCst);
}

fn create_hidden(attention: &Arc<AttentionShared>) -> Option<HWND> {
    let instance = unsafe { GetModuleHandleW(None).ok()? };
    let class = w!("GlassDockAppsWatcher");
    let window_class = WNDCLASSW {
        lpfnWndProc: Some(wndproc),
        hInstance: HINSTANCE(instance.0),
        lpszClassName: class,
        ..Default::default()
    };
    unsafe {
        // A second watcher finds the class already registered, which is fine.
        RegisterClassW(&window_class);
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(HINSTANCE(instance.0)),
            Some(Arc::as_ptr(attention) as *const c_void),
        )
        .ok()
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_NCCREATE => {
            let create = lparam.0 as *const CREATESTRUCTW;
            if !create.is_null() {
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*create).lpCreateParams as isize);
                }
            }
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        WM_APP_ASK => ASKED.store(true, Ordering::SeqCst),
        WM_APP_STOP => STOPPED.store(true, Ordering::SeqCst),
        WM_APP_EVENT | WM_TIMER => {}
        WM_BIN_CHANGED => BIN_DIRTY.store(true, Ordering::SeqCst),
        HSHELL_FLASH => raise_attention(hwnd, wparam.0 as isize),
        HSHELL_REDRAW if lparam.0 != 0 => raise_attention(hwnd, wparam.0 as isize),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
    LRESULT(0)
}

fn raise_attention(hwnd: HWND, target: isize) {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const AttentionShared;
    if !ptr.is_null() && target != 0 {
        unsafe { (*ptr).raise(target) };
    }
}

fn install_hooks() -> Vec<HWINEVENTHOOK> {
    let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
    let ranges = [
        (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
        (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
        (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
        (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
        (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
    ];
    ranges
        .iter()
        .filter_map(|&(low, high)| {
            let hook = unsafe { SetWinEventHook(low, high, None, Some(win_event), 0, 0, flags) };
            (!hook.is_invalid()).then_some(hook)
        })
        .collect()
}

unsafe extern "system" fn win_event(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if id_object != 0 || id_child != 0 || hwnd.0.is_null() {
        return;
    }
    // Only top-level windows matter. A window being destroyed may no longer answer for its root.
    let top_level = event == EVENT_OBJECT_DESTROY || unsafe { GetAncestor(hwnd, GA_ROOT) } == hwnd;
    if !top_level {
        return;
    }
    if !HOOK_DIRTY.swap(true, Ordering::SeqCst) {
        let wake = HOOK_WAKE.load(Ordering::SeqCst);
        if wake != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(wake as *mut _)),
                    WM_APP_EVENT,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
}

fn register_shell_notify(window: HWND) -> u32 {
    let entry = SHChangeNotifyEntry {
        pidl: std::ptr::null_mut(),
        fRecursive: BOOL(0),
    };
    let events = SHCNE_CREATE.0
        | SHCNE_DELETE.0
        | SHCNE_RENAMEITEM.0
        | SHCNE_MKDIR.0
        | SHCNE_RMDIR.0
        | SHCNE_UPDATEDIR.0
        | SHCNE_UPDATEITEM.0;
    unsafe {
        SHChangeNotifyRegister(
            window,
            SHCNRF_ShellLevel | SHCNRF_InterruptLevel,
            events as i32,
            WM_BIN_CHANGED,
            1,
            &entry,
        )
    }
}

fn read_bin() -> Bin {
    let mut info = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    match unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info) } {
        Ok(()) => Bin {
            items: info.i64NumItems.max(0) as u64,
            bytes: info.i64Size.max(0) as u64,
        },
        Err(_) => Bin::default(),
    }
}
