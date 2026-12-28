use super::{Click, Item, Menu, hook, shell::Native, view};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    io::{BufReader, Read, Write},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    process::{Child, Command, Stdio},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::HANDLE,
    System::{
        JobObjects::*,
        Ole::{OleInitialize, OleUninitialize},
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        Threading::CREATE_NO_WINDOW,
    },
    UI::{HiDpi::*, WindowsAndMessaging::*},
};

#[derive(Serialize, Deserialize)]
enum Request {
    Start(Click),
    Sample(String),
    Open(u32),
    Choose(u32),
    Invoke,
    Dismiss,
}

#[derive(Serialize, Deserialize)]
enum Reply {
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
    let result = serve();
    unsafe {
        OleUninitialize();
    }
    result
}

fn serve() -> Result<()> {
    write(std::io::stdout().lock(), &Reply::Idle)?;
    let first = read::<Request>(std::io::stdin().lock())?;
    let (send, recv) = mpsc::sync_channel(2);
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        while let Ok(request) = read::<Request>(&mut input) {
            if send.send(request).is_err() {
                break;
            }
        }
    });
    let temp;
    let source = match first {
        Request::Start(click) if !super::testing() => view::live(click)?,
        Request::Sample(kind) if super::testing() => {
            temp = tempfile::tempdir()?;
            view::sample(temp.path(), &kind)?
        }
        _ => anyhow::bail!("missing target"),
    };
    let (mut native, root) = Native::query(source)?;
    let mut output = std::io::stdout().lock();
    write(&mut output, &Reply::Menu(root))?;
    loop {
        // Keep the extension's STA responsive while the user reads the menu.
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        match recv.recv_timeout(Duration::from_millis(12)) {
            Ok(Request::Open(id)) => write(
                &mut output,
                &native.open(id).map_or(Reply::Unavailable, Reply::Menu),
            )?,
            Ok(Request::Choose(id)) => {
                native.choose(id, || {
                    write(&mut output, &Reply::Confirm)?;
                    ensure!(matches!(recv.recv_timeout(BRANCH)?, Request::Invoke));
                    Ok(())
                })?;
                return write(&mut output, &Reply::Done);
            }
            Err(RecvTimeoutError::Timeout) => continue,
            _ => return Ok(()),
        }
    }
}

pub(super) struct Job(OwnedHandle);
impl Job {
    pub fn new() -> Result<Self> {
        unsafe {
            let job = CreateJobObjectW(None, None)?;
            let handle = OwnedHandle::from_raw_handle(job.0);
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            // Files opened through the menu must outlive the shell.
            info.BasicLimitInformation.LimitFlags =
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                size_of_val(&info) as u32,
            )?;
            Ok(Self(handle))
        }
    }

    pub fn spawn(&self) -> Result<Helper> {
        let child = Command::new(std::env::current_exe()?)
            .arg("--rightclick-helper")
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let helper = Helper(Some(child));
        unsafe {
            AssignProcessToJobObject(
                HANDLE(self.0.as_raw_handle()),
                HANDLE(helper.0.as_ref().unwrap().as_raw_handle()),
            )?;
        }
        Ok(helper)
    }
}

pub(crate) fn probe(kind: String) -> Result<()> {
    ensure!(super::testing());
    let start = Instant::now();
    let job = Job::new()?;
    let mut helper = job.spawn()?;
    let child = helper.0.as_mut().unwrap();
    let mut input = child.stdin.take().context("stdin")?;
    let mut output = BufReader::new(child.stdout.take().context("stdout")?);
    ensure!(matches!(read::<Reply>(&mut output)?, Reply::Idle));
    let mut mem = PROCESS_MEMORY_COUNTERS_EX::default();
    unsafe {
        GetProcessMemoryInfo(
            HANDLE(child.as_raw_handle()),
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
        drop(job);
        let until = Instant::now() + Duration::from_secs(2);
        while child.try_wait()?.is_none() {
            ensure!(Instant::now() < until, "helper survived its job");
            std::thread::sleep(Duration::from_millis(10));
        }
        println!("idle helper exited on job close");
        return Ok(());
    }
    let start = Instant::now();
    write(&mut input, &Request::Sample(kind.clone()))?;
    let Reply::Menu(root) = read(&mut output)? else {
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
            write(&mut input, &Request::Open(*id))?;
            if let Reply::Menu(sub) = read(&mut output)? {
                println!("{label} {}", summary(&sub));
            }
        }
    }
    write(&mut input, &Request::Dismiss)?;
    ensure!(child.wait()?.success());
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
                checked,
                enabled,
                ..
            } => {
                format!(
                    "{}{}{}",
                    if *checked { "+" } else { "" },
                    if *enabled { "" } else { "-" },
                    label
                )
            }
        })
        .collect();
    format!("[{}]", names.join(", "))
}

const ROOT: Duration = Duration::from_millis(500);
const PRESENT: Duration = Duration::from_millis(180);
const BRANCH: Duration = Duration::from_millis(750);
const IDLE: Duration = Duration::from_secs(120);

#[derive(Debug)]
pub enum Event {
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
    send: mpsc::Sender<Signal>,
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
                .map(|own| match own {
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
            let _ = self.send.send(Signal::Shown);
        }
        ours
    }
    pub fn open(&self, id: u32) {
        let _ = self.send.send(Signal::Open(id));
    }
    pub fn choose(&self, id: u32) {
        let _ = self.send.send(Signal::Choose(id));
    }
    pub fn dismiss(&self) {
        let _ = self.send.send(Signal::Dismiss);
    }
    pub fn native(&self) {
        let _ = self.send.send(Signal::Native);
    }
}

enum Signal {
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

pub(super) struct Helper(Option<Child>);
impl Helper {
    pub fn alive(&mut self) -> bool {
        self.0
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(None)))
    }
}
impl Drop for Helper {
    fn drop(&mut self) {
        if let Some(child) = self.0.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[derive(Debug, PartialEq)]
enum End {
    Native,
    Close,
}

fn expired(visible: bool, waiting: bool) -> End {
    if visible && !waiting {
        End::Close
    } else {
        End::Native
    }
}

pub(super) fn serve_click(
    helper: Helper,
    click: Click,
    start: Instant,
    stop: &AtomicBool,
    notify: &impl Fn(Event),
) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let token = NEXT.fetch_add(1, Ordering::Relaxed);
    let mut offered = false;
    let end = drive(helper, click, start, stop, token, |event| {
        if matches!(event, Event::Show { .. }) {
            offered = true
        }
        notify(event);
    });
    if offered {
        notify(Event::Closed { token });
    }
    if !matches!(end, Ok(End::Close)) {
        hook::native(click);
    }
}

fn drive(
    mut helper: Helper,
    click: Click,
    start: Instant,
    stop: &AtomicBool,
    token: u64,
    mut notify: impl FnMut(Event),
) -> Result<End> {
    let child = helper.0.as_mut().unwrap();
    let mut input = child.stdin.take().context("stdin")?;
    let mut output = BufReader::new(child.stdout.take().context("stdout")?);
    let (send, recv) = mpsc::channel();
    let reader = send.clone();
    std::thread::Builder::new()
        .name("shell replies".into())
        .spawn(move || {
            while let Ok(reply) = read::<Reply>(&mut output) {
                let signal = match reply {
                    Reply::Idle => continue,
                    Reply::Menu(menu) => Signal::Ready(menu),
                    Reply::Confirm => Signal::Confirm,
                    Reply::Done => Signal::Done,
                    Reply::Unavailable => break,
                };
                if reader.send(signal).is_err() {
                    return;
                }
            }
            let _ = reader.send(Signal::Failed);
        })?;
    write(&mut input, &Request::Start(click))?;
    let mut limit = start + ROOT;
    let mut offered = false;
    let decided = Decided(Arc::default());
    let mut visible = false;
    let mut pending = None;
    let mut next = None;
    let mut choosing = false;
    let mut invoked = false;
    loop {
        if stop.load(Ordering::Acquire) || !hook::current(click, offered) {
            return Ok(if visible || decided.ours() {
                End::Close
            } else {
                End::Native
            });
        }
        let left = limit.saturating_duration_since(Instant::now());
        if left.is_zero() {
            if offered && !visible && !decided.too_late() {
                visible = true;
                limit = Instant::now() + IDLE;
                continue;
            }
            return Ok(expired(
                visible,
                !invoked && (pending.is_some() || choosing),
            ));
        }
        let signal = match recv.recv_timeout(left.min(Duration::from_millis(50))) {
            Ok(signal) => signal,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(_) => return Ok(End::Native),
        };
        if !hook::current(click, offered) || stop.load(Ordering::Acquire) {
            return Ok(if visible || decided.ours() {
                End::Close
            } else {
                End::Native
            });
        }
        match signal {
            Signal::Failed | Signal::Native => return Ok(End::Native),
            Signal::Done if invoked => return Ok(End::Close),
            Signal::Confirm if choosing && !invoked => {
                // The helper checked the selection and can now own dialogs for as long
                // as the command takes. Never replay a verb after this point.
                write(&mut input, &Request::Invoke)?;
                helper.0.take();
                // Catch an immediate error or crash. A longer call may own a modal dialog.
                invoked = true;
                limit = Instant::now() + BRANCH;
            }
            _ if choosing => continue,
            Signal::Ready(menu) if !offered => {
                offered = true;
                limit = Instant::now() + PRESENT;
                notify(Event::Show {
                    session: Session {
                        token,
                        send: send.clone(),
                        decided: decided.0.clone(),
                    },
                    x: click.x,
                    y: click.y,
                    menu,
                });
            }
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
                write(&mut input, &Request::Choose(id))?;
                choosing = true;
                limit = Instant::now() + BRANCH;
                next = None;
            }
            Signal::Dismiss => {
                let _ = write(&mut input, &Request::Dismiss);
                for _ in 0..10 {
                    if !helper.alive() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                return Ok(End::Close);
            }
            _ => {}
        }
        if pending.is_none()
            && let Some(id) = next.take()
        {
            write(&mut input, &Request::Open(id))?;
            pending = Some(id);
            limit = Instant::now() + BRANCH;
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
            End::Native,
            "no root or UI acknowledgement"
        );
        assert_eq!(expired(true, true), End::Native, "hung extension");
        assert_eq!(expired(true, false), End::Close, "idle popup");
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
        assert!(matches!(rx.recv(), Ok(Signal::Shown)));
        assert!(matches!(rx.recv(), Ok(Signal::Open(11))));
        assert!(matches!(rx.recv(), Ok(Signal::Choose(12))));
        drop(rx);
        session.dismiss();
    }
}
