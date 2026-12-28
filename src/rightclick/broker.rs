use super::{
    Click, Item, Menu,
    hook::{self, Inbox, Press},
    shell::Native,
    view,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    io::{BufReader, Read, Write},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicI32, AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{
        HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, HWND, LPARAM, SetHandleInformation, WPARAM,
    },
    System::{
        Console::{GetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
        JobObjects::*,
        Ole::{OleInitialize, OleUninitialize},
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        Threading::{CREATE_NO_WINDOW, GetCurrentThreadId},
    },
    UI::{
        HiDpi::*,
        Shell::{SHCreateThreadRef, SHSetInstanceExplorer, SHSetThreadRef},
        WindowsAndMessaging::*,
    },
};

#[derive(Serialize, Deserialize)]
enum Request {
    /// The number is that of the click, and comes back with all that belongs to it.
    Start(u64, Click),
    Sample(String),
    Open(u32),
    Choose(u32),
    Invoke,
    Dismiss,
}

#[derive(Serialize, Deserialize)]
enum Reply {
    /// Ready for the next click.
    Idle,
    Menu(Menu),
    Unavailable,
    Confirm,
    Done,
}

fn write(mut pipe: impl Write, value: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    pipe.write_all(&(bytes.len() as u32).to_le_bytes())?;
    pipe.write_all(&bytes)?;
    pipe.flush()?;
    Ok(())
}

fn read<T: DeserializeOwned>(mut pipe: impl Read) -> Result<T> {
    let mut size = [0; 4];
    pipe.read_exact(&mut size)?;
    let len = u32::from_le_bytes(size) as usize;
    ensure!(len <= 4 * 1024 * 1024, "oversized menu");
    let mut bytes = vec![0; len];
    pipe.read_exact(&mut bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub(crate) fn helper() -> Result<()> {
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        OleInitialize(None)?;
    }
    // What a command starts must not have these, or the shell would wait for its end.
    for own in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE] {
        unsafe {
            if let Ok(own) = GetStdHandle(own) {
                let _ = SetHandleInformation(own, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
            }
        }
    }
    let held = hold();
    let result = serve();
    if let (Ok(Some(before)), Ok(())) = (&result, held) {
        wait(*before);
    }
    unsafe {
        OleUninitialize();
    }
    result.map(|_| ())
}

/// Properties and copying go on in threads of the Shell after the command returned. Some hold on to
/// this for as long as they need the process, but Properties doesn't, and its window only comes
/// later. So the process also stays while it has a window, and some time after that.
///
/// The Shell counts here until the process ends, so it never goes away.
static HOLDS: AtomicI32 = AtomicI32::new(0);

/// Once in a process.
fn hold() -> Result<()> {
    let mut own = None;
    unsafe {
        SHCreateThreadRef(HOLDS.as_ptr(), &mut own)?;
        let own = own.context("no reference")?;
        SHSetInstanceExplorer(&own);
        SHSetThreadRef(&own)?;
        // A thread of the Shell can still ask for it after the command, so it stays set.
        std::mem::forget(own);
    }
    Ok(())
}

/// Until as many hold on as before the command.
fn wait(before: i32) {
    let mut last = Instant::now();
    loop {
        if HOLDS.load(Ordering::Acquire) > before || window().is_some() {
            last = Instant::now();
        } else if last.elapsed() >= REST {
            return;
        }
        unsafe {
            MsgWaitForMultipleObjectsEx(None, 250, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
        pump();
    }
}

/// How long nothing has to happen before a helper that did its work ends.
const REST: Duration = Duration::from_secs(10);

/// One that this process shows to be used. Windows itself adds some that only show a state, and
/// those never go.
fn window() -> Option<HWND> {
    let mut last = None;
    while let Ok(own) = unsafe { FindWindowExW(None, last, None, None) } {
        let mut id = 0;
        unsafe {
            GetWindowThreadProcessId(own, Some(&mut id));
            let ex = WINDOW_EX_STYLE(GetWindowLongW(own, GWL_EXSTYLE) as u32);
            if id == std::process::id()
                && IsWindowVisible(own).as_bool()
                && (ex & (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT)).0 == 0
            {
                return Some(own);
            }
        }
        last = Some(own);
    }
    None
}

fn pump() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// The next one, or nothing when the shell is gone. The extensions get their messages meanwhile.
fn next(recv: &mpsc::Receiver<Request>) -> Option<Request> {
    loop {
        pump();
        match recv.try_recv() {
            Ok(own) => return Some(own),
            Err(mpsc::TryRecvError::Disconnected) => return None,
            Err(mpsc::TryRecvError::Empty) => unsafe {
                MsgWaitForMultipleObjectsEx(None, 1000, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            },
        }
    }
}

/// Answers one click after the other, until a command is carried out. Then this is how many held
/// on before it.
fn serve() -> Result<Option<i32>> {
    let (send, recv) = mpsc::sync_channel(2);
    let main = unsafe { GetCurrentThreadId() };
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        while let Ok(request) = read::<Request>(&mut input) {
            if send.send(request).is_err() {
                break;
            }
            let _ = unsafe { PostThreadMessageW(main, WM_NULL, WPARAM(0), LPARAM(0)) };
        }
        drop(send);
        let _ = unsafe { PostThreadMessageW(main, WM_NULL, WPARAM(0), LPARAM(0)) };
    });
    let mut output = std::io::stdout().lock();
    let mut early = None;
    if !super::testing() {
        // The first menu loads all extensions, which takes ten times as long as the next one.
        for kind in ["desktop", "file", "folder"] {
            early = recv.try_recv().ok();
            if early.is_some() {
                break;
            }
            if let Ok(folder) = tempfile::tempdir()
                && let Err(err) = view::sample(folder.path(), kind).and_then(Native::query)
            {
                eprintln!("{kind}: {err}");
            }
        }
    }
    let mut click = 0;
    write(&mut output, &(click, Reply::Idle))?;
    loop {
        let Some(request) = early.take().or_else(|| next(&recv)) else {
            return Ok(None);
        };
        let temp;
        let source = match request {
            Request::Start(own, at) if !super::testing() => {
                click = own;
                view::live(at)
            }
            Request::Sample(kind) if super::testing() => {
                temp = tempfile::tempdir()?;
                view::sample(temp.path(), &kind)
            }
            Request::Dismiss => {
                write(&mut output, &(click, Reply::Idle))?;
                continue;
            }
            // What came too late for a menu that is gone.
            _ => continue,
        };
        let (mut native, root) = match source.and_then(Native::query) {
            Ok(own) => own,
            Err(err) => {
                eprintln!("No menu: {err}");
                write(&mut output, &(click, Reply::Unavailable))?;
                continue;
            }
        };
        write(&mut output, &(click, Reply::Menu(root)))?;
        loop {
            match next(&recv) {
                Some(Request::Open(id)) => {
                    let own = native.open(id).map_or_else(
                        |err| {
                            note(&format!("a submenu stays empty: {err}"));
                            Reply::Unavailable
                        },
                        Reply::Menu,
                    );
                    write(&mut output, &(click, own))?;
                }
                Some(Request::Choose(id)) => {
                    let mut before = None;
                    let done = native.choose(id, || {
                        write(&mut output, &(click, Reply::Confirm))?;
                        ensure!(matches!(recv.recv_timeout(BRANCH)?, Request::Invoke));
                        before = Some(HOLDS.load(Ordering::Acquire));
                        Ok(())
                    });
                    if before.is_some() {
                        // The shell may have stopped listening by now.
                        let own = done.map_or(Reply::Unavailable, |()| Reply::Done);
                        let _ = write(&mut output, &(click, own));
                        return Ok(before);
                    }
                    write(&mut output, &(click, Reply::Unavailable))?;
                }
                Some(Request::Dismiss) => {
                    drop(native);
                    write(&mut output, &(click, Reply::Idle))?;
                    break;
                }
                Some(_) => {}
                None => return Ok(None),
            }
        }
    }
}

/// Ends a helper with the shell, also when that crashes.
struct Job(OwnedHandle);
impl Job {
    fn new() -> Result<Self> {
        unsafe {
            let job = CreateJobObjectW(None, None)?;
            let handle = OwnedHandle::from_raw_handle(job.0);
            let job = Self(handle);
            // Files opened through the menu must outlive the shell.
            job.set(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK)?;
            Ok(job)
        }
    }

    fn set(&self, limits: JOB_OBJECT_LIMIT) -> Result<()> {
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = limits;
        unsafe {
            SetInformationJobObject(
                HANDLE(self.0.as_raw_handle()),
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                size_of_val(&info) as u32,
            )?;
        }
        Ok(())
    }
}

pub(crate) fn probe(kind: String) -> Result<()> {
    ensure!(super::testing());
    let start = Instant::now();
    let mut helper = Helper::spawn()?;
    let next = |helper: &Helper| -> Result<Signal> {
        Ok(helper.recv.recv_timeout(Duration::from_secs(10))?.1)
    };
    ensure!(matches!(next(&helper)?, Signal::Idle));
    let mut mem = PROCESS_MEMORY_COUNTERS_EX::default();
    unsafe {
        GetProcessMemoryInfo(
            HANDLE(helper.child.as_ref().unwrap().as_raw_handle()),
            (&raw mut mem).cast(),
            size_of_val(&mem) as u32,
        )?;
    }
    println!(
        "idle helper after {:?}: private {} bytes, working set {} bytes",
        start.elapsed(),
        mem.PrivateUsage,
        mem.WorkingSetSize
    );
    if kind == "idle" {
        helper.job.take();
        let until = Instant::now() + Duration::from_secs(2);
        while helper.alive() {
            ensure!(Instant::now() < until, "helper survived its job");
            std::thread::sleep(Duration::from_millis(10));
        }
        println!("idle helper exited on job close");
        return Ok(());
    }
    let mut last = 0;
    for _ in 0..2 {
        let start = Instant::now();
        write(&mut helper.input, &Request::Sample(kind.clone()))?;
        let Signal::Ready(root) = next(&helper)? else {
            anyhow::bail!("missing root")
        };
        println!(
            "{kind} root {:?} (Windows labels in order) {}",
            start.elapsed(),
            summary(&root)
        );
        for item in &root.items {
            if let Item::Row {
                id,
                label,
                verb,
                submenu: Some(_),
                ..
            } = item
                && matches!(verb.as_str(), "arrange" | "view" | "groupby" | "New")
            {
                write(&mut helper.input, &Request::Open(*id))?;
                if let Signal::Ready(sub) = next(&helper)? {
                    println!("{label} {}", summary(&sub));
                }
            }
        }
        write(&mut helper.input, &Request::Dismiss)?;
        ensure!(matches!(next(&helper)?, Signal::Idle), "not ready again");
        last += 1;
    }
    println!("{last} menus from one helper");
    Ok(())
}

fn summary(menu: &Menu) -> String {
    let names: Vec<_> = menu
        .items
        .iter()
        .map(|item| match item {
            Item::Line => "|".to_owned(),
            Item::Row {
                label,
                verb,
                checked,
                enabled,
                ..
            } => {
                format!(
                    "{}{}{} ({verb})",
                    if *checked { "+" } else { "" },
                    if *enabled { "" } else { "-" },
                    label
                )
            }
        })
        .collect();
    format!("[{}]", names.join(", "))
}

/// Long enough for a helper that has just been started. A menu that is late is still better than
/// another one than the time before.
const ROOT: Duration = Duration::from_millis(2500);
const PRESENT: Duration = Duration::from_millis(1500);
const BRANCH: Duration = Duration::from_millis(750);
/// Until the helper says that it can do what was chosen. It may still be busy with a submenu.
const CHOICE: Duration = Duration::from_secs(3);
const IDLE: Duration = Duration::from_secs(120);

#[derive(Debug)]
pub enum Event {
    /// The button is down there, so there may be a menu in a moment.
    Soon {
        x: i32,
        y: i32,
    },
    Show {
        session: Session,
        x: i32,
        y: i32,
        menu: Menu,
    },
    Opened {
        token: u64,
        id: u32,
        menu: Menu,
    },
    Closed {
        token: u64,
    },
}

#[derive(Clone, Debug)]
pub struct Session {
    token: u64,
    send: mpsc::Sender<(u64, Signal)>,
    /// Decided once, by whoever is first: this menu is shown, or that of Windows.
    decided: Arc<OnceLock<Shown>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    Ours,
    Windows,
}

/// Once the helper is gone nobody can claim its menu any more.
struct Decided(Arc<OnceLock<Shown>>);
impl Decided {
    fn ours(&self) -> bool {
        self.0.get() == Some(&Shown::Ours)
    }
    fn too_late(&self) -> bool {
        *self.0.get_or_init(|| Shown::Windows) == Shown::Windows
    }
}
impl Drop for Decided {
    fn drop(&mut self) {
        self.too_late();
    }
}

impl Session {
    /// One without a helper, and what it was told.
    #[cfg(test)]
    pub(super) fn heard() -> (Self, impl Fn() -> Vec<String>) {
        let (send, recv) = mpsc::channel();
        let heard = move || {
            recv.try_iter()
                .map(|(_, own)| match own {
                    Signal::Open(id) => format!("open {id}"),
                    Signal::Choose(id) => format!("choose {id}"),
                    Signal::Dismiss => "dismiss".into(),
                    Signal::Native => "native".into(),
                    _ => "other".into(),
                })
                .collect()
        };
        let decided = Arc::default();
        (
            Self {
                token: 7,
                send,
                decided,
            },
            heard,
        )
    }

    pub fn token(&self) -> u64 {
        self.token
    }
    /// Asked right before the popup is displayed. Too late means that Windows shows its own.
    pub fn claims(&self) -> bool {
        let ours = *self.decided.get_or_init(|| Shown::Ours) == Shown::Ours;
        if ours {
            let _ = self.send.send((self.token, Signal::Shown));
        }
        ours
    }
    pub fn open(&self, id: u32) {
        let _ = self.send.send((self.token, Signal::Open(id)));
    }
    pub fn choose(&self, id: u32) {
        let _ = self.send.send((self.token, Signal::Choose(id)));
    }
    pub fn dismiss(&self) {
        let _ = self.send.send((self.token, Signal::Dismiss));
    }
    pub fn native(&self) {
        let _ = self.send.send((self.token, Signal::Native));
    }
}

enum Signal {
    Idle,
    Ready(Menu),
    Confirm,
    Done,
    Failed,
    Shown,
    Open(u32),
    Choose(u32),
    Dismiss,
    Native,
}

pub(super) struct Helper {
    child: Option<Child>,
    job: Option<Job>,
    input: ChildStdin,
    /// What the helper says, and the menu.
    send: mpsc::Sender<(u64, Signal)>,
    recv: mpsc::Receiver<(u64, Signal)>,
}
impl Helper {
    pub fn spawn() -> Result<Self> {
        let job = Job::new()?;
        #[cfg(not(test))]
        let program = std::env::current_exe()?;
        #[cfg(test)]
        let program = std::env::var_os("GLASS_HELPER").context("GLASS_HELPER")?;
        let mut child = Command::new(program)
            .arg("--rightclick-helper")
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let process = HANDLE(child.as_raw_handle());
        let input = child.stdin.take().context("stdin")?;
        let mut output = BufReader::new(child.stdout.take().context("stdout")?);
        let (send, recv) = mpsc::channel();
        let reader = send.clone();
        let helper = Self {
            input,
            send,
            recv,
            child: Some(child),
            job: Some(job),
        };
        unsafe {
            AssignProcessToJobObject(
                HANDLE(helper.job.as_ref().unwrap().0.as_raw_handle()),
                process,
            )?;
        }
        std::thread::Builder::new()
            .name("shell replies".into())
            .spawn(move || {
                while let Ok((click, reply)) = read::<(u64, Reply)>(&mut output) {
                    let last = matches!(reply, Reply::Done);
                    let signal = match reply {
                        Reply::Idle => Signal::Idle,
                        Reply::Menu(menu) => Signal::Ready(menu),
                        Reply::Confirm => Signal::Confirm,
                        Reply::Done => Signal::Done,
                        Reply::Unavailable => Signal::Failed,
                    };
                    // After a command the helper may stay for as long as a window of it is open.
                    if reader.send((click, signal)).is_err() || last {
                        return;
                    }
                }
            })?;
        Ok(helper)
    }

    /// Puts the menu away. Whether it is ready for the next click.
    fn rest(&mut self, click: u64) -> bool {
        if self.child.is_none() || write(&mut self.input, &Request::Dismiss).is_err() {
            return false;
        }
        let until = Instant::now() + Duration::from_secs(1);
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.recv.recv_timeout(left) {
                Ok((own, Signal::Idle)) if own == click => return true,
                Ok(_) => {}
                Err(_) => return false,
            }
        }
    }

    /// From now on it ends by itself. It may be copying files or have a window open, also when the
    /// shell is gone.
    fn free(&mut self) {
        if let Some(job) = self.job.take()
            && let Err(err) = job.set(JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK)
        {
            eprintln!("A command of Explorer ends with the shell: {err}");
            // Its handle stays open for as long as the shell runs.
            std::mem::forget(job);
        }
        self.child.take();
    }

    pub fn alive(&mut self) -> bool {
        self.child
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(None)))
    }
}
impl Drop for Helper {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[derive(Debug, PartialEq)]
enum End {
    /// Windows gets the click.
    Replay,
    /// Our menu was there, and that of Windows takes its place.
    Native,
    Close,
}

fn expired(visible: bool, waiting: bool) -> End {
    match (visible, waiting) {
        (false, _) => End::Replay,
        (true, true) => End::Native,
        (true, false) => End::Close,
    }
}

/// Writes down why the menu of Windows came. Nothing of what was clicked is in it.
pub(super) fn note(why: &str) {
    let write = || -> Option<()> {
        let folder =
            std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Glass Shell");
        let file = folder.join("menu.log");
        let long = std::fs::metadata(&file).is_ok_and(|own| own.len() > 64 * 1024);
        let mut log = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(!long)
            .truncate(long)
            .open(file)
            .ok()?;
        let now = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let (h, m, s, ms) = (now.wHour, now.wMinute, now.wSecond, now.wMilliseconds);
        writeln!(log, "{h:02}:{m:02}:{s:02}.{ms:03} {why}").ok()
    };
    if !super::testing() {
        write();
    }
}

/// Gives the helper back if it can take the next click.
pub(super) fn serve_click(
    mut helper: Helper,
    press: &Press,
    inbox: &Inbox,
    notify: &impl Fn(Event),
) -> Option<Helper> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let token = NEXT.fetch_add(1, Ordering::Relaxed);
    let offered = std::cell::Cell::new(false);
    let run = |helper: &mut Helper| {
        drive(helper, press, inbox, token, |event| {
            if matches!(event, Event::Show { .. }) {
                offered.set(true)
            }
            notify(event);
        })
    };
    let mut end = run(&mut helper);
    // It may have ended since the last click. Another one gets the same click.
    if end.is_err()
        && !offered.get()
        && let Ok(own) = Helper::spawn()
    {
        helper = own;
        end = run(&mut helper);
    }
    let offered = offered.get();
    if offered {
        notify(Event::Closed { token });
    }
    match end {
        Ok(End::Close) => {}
        Ok(End::Native) => {
            note("asked for, or a command failed");
            hook::native(press.click);
        }
        Ok(End::Replay) | Err(_) => {
            let after = press.start.elapsed().as_millis();
            let why = end.err().map_or(String::new(), |err| format!(": {err}"));
            note(&format!(
                "no menu {after} ms after the press, offered {offered}{why}"
            ));
            hook::replay(press);
        }
    }
    helper.rest(token).then_some(helper)
}

fn drive(
    helper: &mut Helper,
    press: &Press,
    inbox: &Inbox,
    token: u64,
    mut notify: impl FnMut(Event),
) -> Result<End> {
    let click = press.click;
    write(&mut helper.input, &Request::Start(token, click))?;
    let mut limit = press.start + ROOT;
    notify(Event::Soon {
        x: click.x,
        y: click.y,
    });
    // The menu, while the button is still down.
    let mut ready = None;
    let mut offered = false;
    let decided = Decided(Arc::default());
    let mut visible = false;
    let mut pending = None;
    let mut next = None;
    let mut choosing = false;
    let mut invoked = false;
    loop {
        // Another click, or another window in front.
        if press.gone() || inbox.calls() {
            return Ok(End::Close);
        }
        if !hook::current(click, offered) {
            return Ok(if visible || decided.ours() {
                End::Close
            } else {
                End::Replay
            });
        }
        if !press.held()
            && let Some(menu) = ready.take()
        {
            offered = true;
            limit = Instant::now() + PRESENT;
            let (x, y) = press.end();
            notify(Event::Show {
                session: Session {
                    token,
                    send: helper.send.clone(),
                    decided: decided.0.clone(),
                },
                x,
                y,
                menu,
            });
        }
        let left = limit.saturating_duration_since(Instant::now());
        if left.is_zero() && ready.is_none() {
            if offered && !visible && !decided.too_late() {
                visible = true;
                limit = Instant::now() + IDLE;
                continue;
            }
            return Ok(expired(visible, !invoked && choosing));
        }
        let pause = Duration::from_millis(if ready.is_some() { 3 } else { 25 });
        let signal = match helper.recv.recv_timeout(pause) {
            Ok((own, signal)) if own == token => signal,
            // Of a menu before this one.
            Ok(_) | Err(RecvTimeoutError::Timeout) => {
                ensure!(helper.child.is_none() || helper.alive(), "the helper ended");
                continue;
            }
            Err(_) => return Ok(expired(visible, true)),
        };
        match signal {
            // The menu of Windows would come after the command.
            // One row without its submenu is no reason to take the whole menu away.
            Signal::Failed if visible && let Some(id) = pending.take() => {
                if !choosing {
                    let menu = Menu { items: Vec::new() };
                    notify(Event::Opened { token, id, menu });
                }
            }
            Signal::Failed | Signal::Native if invoked => return Ok(End::Close),
            Signal::Failed | Signal::Native => return Ok(expired(visible, true)),
            Signal::Done if invoked => return Ok(End::Close),
            Signal::Confirm if choosing && !invoked => {
                // The helper checked the selection and can now own dialogs for as long
                // as the command takes. Never replay a verb after this point.
                helper.free();
                write(&mut helper.input, &Request::Invoke)?;
                // Catch an immediate error or crash. A longer call may own a modal dialog.
                invoked = true;
                limit = Instant::now() + BRANCH;
            }
            Signal::Ready(_) if choosing => pending = None,
            _ if choosing => continue,
            Signal::Ready(menu) if !offered => ready = Some(menu),
            Signal::Shown if !visible => {
                visible = true;
                limit = Instant::now() + IDLE;
            }
            Signal::Ready(menu) => {
                let id = pending.take().context("unexpected submenu")?;
                notify(Event::Opened { token, id, menu });
                limit = Instant::now() + IDLE;
            }
            Signal::Open(id) if visible => {
                next = (pending != Some(id)).then_some(id);
            }
            Signal::Choose(id) if visible => {
                hook::bring(click);
                if let Some(child) = &helper.child {
                    let _ = unsafe { AllowSetForegroundWindow(child.id()) };
                }
                write(&mut helper.input, &Request::Choose(id))?;
                choosing = true;
                limit = Instant::now() + CHOICE;
                next = None;
            }
            Signal::Dismiss => return Ok(End::Close),
            _ => {}
        }
        if pending.is_none()
            && let Some(id) = next.take()
        {
            write(&mut helper.input, &Request::Open(id))?;
            pending = Some(id);
            limit = Instant::now() + IDLE;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timeouts_restore_windows_except_after_idle_dismissal() {
        assert_eq!(
            expired(false, false),
            End::Replay,
            "no root or UI acknowledgement"
        );
        assert_eq!(expired(true, true), End::Native, "hung extension");
        assert_eq!(expired(true, false), End::Close, "idle popup");
    }
    /// Opens the properties of a file and closes them. Only for a desktop that nobody sees.
    #[test]
    #[ignore = "opens a window, run it on a hidden desktop"]
    fn properties_keep_the_helper() -> Result<()> {
        use windows::core::PCSTR;
        unsafe { OleInitialize(None)? };
        let folder = tempfile::tempdir()?;
        let source = view::sample(folder.path(), "file")?;
        hold()?;
        let before = HOLDS.load(Ordering::Acquire);
        let info = windows::Win32::UI::Shell::CMINVOKECOMMANDINFO {
            cbSize: size_of::<windows::Win32::UI::Shell::CMINVOKECOMMANDINFO>() as u32,
            fMask: windows::Win32::UI::Shell::SEE_MASK_NOASYNC,
            lpVerb: PCSTR(c"properties".as_ptr().cast()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        let start = Instant::now();
        unsafe {
            let menu = CreatePopupMenu()?;
            source
                .context
                .QueryContextMenu(menu, 0, 1, 0x7fff, source.flags)
                .ok()?;
            source.context.InvokeCommand(&info)?;
        };
        println!("returned after {:?}", start.elapsed());
        let name = |own| {
            let (mut class, mut text) = ([0; 64], [0; 64]);
            unsafe {
                let class_len = GetClassNameW(own, &mut class) as usize;
                let text_len = GetWindowTextW(own, &mut text) as usize;
                String::from_utf16_lossy(&class[..class_len])
                    + " "
                    + &String::from_utf16_lossy(&text[..text_len])
            }
        };
        let closer = std::thread::spawn(move || {
            for _ in 0..80 {
                std::thread::sleep(Duration::from_millis(100));
                let Some(own) = window() else { continue };
                println!("{} after {:?}", name(own), start.elapsed());
                // Longer than it stays without one.
                std::thread::sleep(REST + Duration::from_secs(1));
                let still = unsafe { IsWindowVisible(own) }.as_bool();
                while let Some(own) = window() {
                    println!("closing {} after {:?}", name(own), start.elapsed());
                    let _ = unsafe {
                        PostMessageW(Some(own), WM_CLOSE, Default::default(), Default::default())
                    };
                    std::thread::sleep(Duration::from_millis(500));
                }
                return still;
            }
            false
        });
        wait(before);
        println!("let go after {:?}", start.elapsed());
        assert!(closer.is_finished(), "it did not wait for the window");
        assert!(closer.join().unwrap(), "no window stayed");
        Ok(())
    }

    #[test]
    fn plain_data_roundtrip_and_bounded_pipe() {
        fn send<T: Send>() {}
        send::<Event>();
        let menu = Menu {
            items: vec![Item::Row {
                id: 42,
                label: "&".into(),
                verb: String::new(),
                shortcut: None,
                enabled: false,
                checked: true,
                submenu: Some(super::super::Submenu::Lazy(42)),
            }],
        };
        let mut bytes = Vec::new();
        write(&mut bytes, &Reply::Menu(menu.clone())).unwrap();
        assert!(matches!(read::<Reply>(bytes.as_slice()).unwrap(),Reply::Menu(m) if m==menu));
        assert!(read::<Menu>(&u32::MAX.to_le_bytes()[..]).is_err());
        assert!(read::<Menu>(&bytes[..5]).is_err());
    }
    #[test]
    fn one_menu_or_the_other_is_shown() {
        let (send, rx) = mpsc::channel();
        let decided = Decided(Arc::default());
        let session = Session {
            token: 1,
            send,
            decided: decided.0.clone(),
        };
        assert!(decided.too_late());
        assert!(!session.claims());
        assert!(rx.try_recv().is_err());
        // The helper went away before anything was decided.
        let gone = Decided(Arc::default());
        let session = Session {
            decided: gone.0.clone(),
            ..session
        };
        drop(gone);
        assert!(!session.claims());
    }
    #[test]
    fn stale_session_does_not_control_another_helper() {
        let (send, rx) = mpsc::channel();
        let session = Session {
            token: 1,
            send,
            decided: Arc::default(),
        };
        assert!(session.claims());
        session.open(11);
        session.choose(12);
        assert!(matches!(rx.recv(), Ok((1, Signal::Shown))));
        assert!(matches!(rx.recv(), Ok((1, Signal::Open(11)))));
        assert!(matches!(rx.recv(), Ok((1, Signal::Choose(12)))));
        drop(rx);
        session.dismiss();
    }
}
