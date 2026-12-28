//! cargo run -p genie --release --example play -- 660 540 740 620 [scale|left|right|reverse|bench|compare|multi|aim|live]
mod chart;
mod compare;
mod record;
mod stats;
use anyhow::{Context, Result, ensure};
use stats::qpc;
use std::{
    cell::Cell,
    io::{BufRead, BufReader},
    process::{Command, Stdio},
    rc::Rc,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Dwm::*,
        UI::{Accessibility::*, HiDpi::*, WindowsAndMessaging::*},
    },
    core::w,
};

thread_local! {
    static EVENT: Cell<(HWND, i64)> = const { Cell::new((HWND(std::ptr::null_mut()), 0)) };
}
unsafe extern "system" fn event(_: HWINEVENTHOOK, _: u32, h: HWND, _: i32, _: i32, _: u32, _: u32) {
    EVENT.set((h, qpc()));
}

fn spawn_chart(second: bool) -> Result<(std::process::Child, HWND)> {
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg("child");
    if second {
        cmd.arg("second");
    }
    let mut child = cmd.stdout(Stdio::piped()).spawn()?;
    let id = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .next()
        .context("chart unavailable")??
        .parse::<usize>()?;
    let hwnd = HWND(id as _);
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    ensure!(pid == child.id());
    Ok((child, hwnd))
}

fn main() -> Result<()> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
    }
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|s| s == "child") {
        return chart::run(args.len() > 1);
    }
    let [left, top, right, bottom] = args
        .iter()
        .take(4)
        .map(|s| s.parse::<i32>())
        .collect::<Result<Vec<_>, _>>()?
        .try_into()
        .map_err(|_| anyhow::anyhow!("supply tile left top right bottom"))?;
    ensure!(right > left && bottom > top);
    let tile = RECT {
        left,
        top,
        right,
        bottom,
    };
    let mode = args.get(4).map(String::as_str).unwrap_or_default();
    while genie::game_running() {
        std::thread::sleep(Duration::from_secs(2));
    }
    let mut dock = genie::Genie::new()?;
    match mode {
        "scale" => dock.effect = genie::Effect::Scale,
        "left" => dock.edge = genie::Edge::Left,
        "right" => dock.edge = genie::Edge::Right,
        _ => (),
    }
    let r = chart::WINDOW;
    let x = left.min(r.left);
    let y = top.min(r.top);
    let mut recording = if mode == "bench" {
        None
    } else {
        unsafe {
            let host = FindWindowExW(None, None, w!("Glass.Genie"), w!("Glass.Genie"))?;
            let mut pid = 0;
            GetWindowThreadProcessId(host, Some(&mut pid));
            ensure!(pid == std::process::id());
            ensure!(!genie::game_running());
            SetWindowPos(
                host,
                Some(HWND_TOPMOST),
                x,
                y,
                right.max(r.right) - x,
                bottom.max(r.bottom) - y,
                SWP_SHOWWINDOW | SWP_NOACTIVATE,
            )?;
            let session = record::Recording::new(host)?;
            if mode != "compare" {
                // WGC requires a visible window when subscribing. Exercise the normal cold show.
                DwmFlush()?;
                let _ = ShowWindow(host, SW_HIDE);
            }
            Some(session)
        }
    };
    let (mut child, h) = spawn_chart(false)?;
    let mut other = if mode == "multi" {
        Some(spawn_chart(true)?)
    } else {
        None
    };
    let second = other.as_ref().map(|(_, h)| *h);
    let other_tile = RECT {
        left: tile.left + 110,
        right: tile.right + 110,
        ..tile
    };
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        ensure!(pid == child.id());
        let hook = SetWinEventHook(
            EVENT_SYSTEM_MINIMIZESTART,
            EVENT_SYSTEM_MINIMIZESTART,
            None,
            Some(event),
            pid,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
        ensure!(!hook.is_invalid());
        dock.prepare(h)?;
        if let Some(second) = second {
            dock.prepare(second)?;
        }
        println!("DwmSetWindowAttribute succeeded, chart PID {pid}");
        DwmFlush()?;
        let initial = stats::Stats::get()?;
        let mut request = None;
        let mut marked = false;
        let mut start = None;
        let mut restore = None;
        let mut revealed = None;
        let mut stop = None;
        let count = 1 + usize::from(second.is_some());
        let done = Rc::new(Cell::new(0usize));
        let callback = || {
            let done = done.clone();
            Box::new(move || done.set(done.get() + 1))
        };
        let began = Instant::now();
        let mut times = vec![];
        while began.elapsed() < Duration::from_secs(2) {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_APP {
                    times.push(qpc());
                }
                DispatchMessageW(&msg);
            }
            if request.is_none() && began.elapsed() > Duration::from_millis(100) {
                ensure!(!genie::game_running());
                request = Some(qpc());
                if let Some(second) = second {
                    ShowWindowAsync(second, SW_SHOWMINNOACTIVE).ok()?;
                }
                ShowWindowAsync(h, SW_SHOWMINNOACTIVE).ok()?;
            }
            if start.is_none() && EVENT.get().0 == h {
                start = Some(EVENT.get().1);
                if mode == "compare" {
                    let host = FindWindowExW(None, None, w!("Glass.Genie"), w!("Glass.Genie"))?;
                    let mut owner = 0;
                    GetWindowThreadProcessId(host, Some(&mut owner));
                    ensure!(owner == std::process::id());
                    compare::run(host, h, tile, recording.as_mut().unwrap())?;
                    PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0))?;
                    let _ = UnhookWinEvent(hook);
                    child.wait()?;
                    return recording.unwrap().write();
                }
                dock.minimise(h, r, tile, callback());
                println!(
                    "event {} first commit {} iconic {}",
                    start.unwrap(),
                    qpc(),
                    IsIconic(h).as_bool()
                );
                stats::timing()?;
                if let Some(second) = second {
                    dock.minimise(second, chart::SECOND, other_tile, callback());
                }
            }
            if mode == "live" && !marked && start.is_some_and(|s| qpc() - s > 1_000_000) {
                PostMessageW(Some(h), WM_APP, WPARAM(0), LPARAM(0))?;
                marked = true;
            }
            if mode == "aim"
                && let Some(s) = start
            {
                let p = restore.map_or_else(
                    || (qpc() - s) as f64 / 5e6,
                    |r| 1. - (qpc() - r) as f64 / 5e6,
                );
                let width = ((right - left) as f64 * genie::warp::ease(p))
                    .round()
                    .max(1.) as i32;
                let x = (right + left - width) / 2;
                dock.aim(
                    h,
                    RECT {
                        left: x,
                        right: x + width,
                        ..tile
                    },
                );
            }
            if let Some(t) = start
                && restore.is_none()
                && (done.get() == count || mode == "reverse" && qpc() - t > 2_500_000)
            {
                println!("turn {}", qpc());
                done.set(0);
                restore = Some(qpc());
                dock.restore(h, tile, false, callback());
                if let Some(second) = second {
                    dock.restore(second, other_tile, false, callback());
                }
            }
            if restore.is_some() && revealed.is_none() && !IsIconic(h).as_bool() {
                revealed = Some(qpc());
                println!("IsIconic cleared {}", qpc());
            }
            if restore.is_some() && done.get() == count && stop.is_none() {
                stop = Some(qpc());
                println!("completion {}", qpc());
                stats::timing()?;
            }
            if let Some(rec) = recording.as_mut() {
                rec.sample()?;
            }
            if stop.is_some_and(|t| qpc() - t > 500_000) {
                break;
            }
            MsgWaitForMultipleObjectsEx(None, 2, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
        let _ = UnhookWinEvent(hook);
        let _ = dock.forget(h);
        if IsWindow(Some(h)).as_bool() {
            GetWindowThreadProcessId(h, Some(&mut pid));
            ensure!(pid == child.id());
            PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        }
        if let Some((child, second)) = other.as_mut() {
            GetWindowThreadProcessId(*second, Some(&mut pid));
            ensure!(pid == child.id() && !IsIconic(*second).as_bool());
            let _ = dock.forget(*second);
            PostMessageW(Some(*second), WM_CLOSE, WPARAM(0), LPARAM(0))?;
            child.wait()?;
            println!("both restore callbacks {}", done.get());
        }
        initial.report(&times)?;
        println!(
            "request {request:?} event {start:?} restore {restore:?} revealed {revealed:?} stop {stop:?}"
        );
        ensure!(stop.is_some() && revealed.is_some(), "animation timed out");
    }
    child.wait()?;
    if let Some(rec) = recording {
        rec.write()?;
    }
    Ok(())
}
