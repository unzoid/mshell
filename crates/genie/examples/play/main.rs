//! cargo run -p genie --release --example play -- 660 540 740 620 [scale|reverse|multi]
mod chart;
mod stats;
use anyhow::{Context, Result, ensure};
use std::{
    cell::Cell,
    io::{BufRead, BufReader},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::*,
    UI::{Accessibility::*, HiDpi::*, WindowsAndMessaging::*},
};

thread_local! {
    static EVENT: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
}
unsafe extern "system" fn event(_: HWINEVENTHOOK, _: u32, h: HWND, _: i32, _: i32, _: u32, _: u32) {
    EVENT.set(h);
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

fn pump(until: impl Fn() -> bool) -> Result<()> {
    let began = Instant::now();
    while !until() {
        ensure!(began.elapsed() < Duration::from_secs(2), "it never came");
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
            MsgWaitForMultipleObjectsEx(None, 1, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
    }
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|s| s == "child") {
        return chart::run(args.len() > 1);
    }
    let sides = args.iter().take(4).map(|own| own.parse());
    let sides: Vec<i32> = sides.collect::<Result<_, _>>()?;
    let [left, top, right, bottom] = sides[..] else {
        anyhow::bail!("supply tile left top right bottom");
    };
    let tile = RECT {
        left,
        top,
        right,
        bottom,
    };
    let mode = args.get(4).map(String::as_str).unwrap_or_default();
    let mut dock = genie::Genie::new()?;
    if mode == "scale" {
        dock.effect = genie::Effect::Scale;
    }
    let mut all = vec![(spawn_chart(false)?, chart::window(), tile)];
    if mode == "multi" {
        let beside = RECT {
            left: left + 110,
            right: right + 110,
            ..tile
        };
        all.push((spawn_chart(true)?, chart::SECOND, beside));
    }
    let hook = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_MINIMIZESTART,
            EVENT_SYSTEM_MINIMIZESTART,
            None,
            Some(event),
            all[0].0.0.id(),
            0,
            WINEVENT_OUTOFCONTEXT,
        )
    };
    ensure!(!hook.is_invalid());
    for own in &all {
        dock.prepare(own.0.1)?;
    }
    std::thread::sleep(Duration::from_millis(150));
    let before = stats::Stats::get()?;
    let done = Arc::new(AtomicUsize::new(0));
    let lands = || {
        let done = done.clone();
        Box::new(move || {
            done.fetch_add(1, Ordering::SeqCst);
        })
    };
    let first = all[0].0.1;
    for own in &all {
        unsafe { ShowWindowAsync(own.0.1, SW_SHOWMINNOACTIVE).ok()? };
    }
    pump(|| EVENT.get() == first)?;
    let asked = Instant::now();
    for own in &all {
        dock.minimise(own.0.1, own.1, own.2, lands());
    }
    if mode == "reverse" {
        std::thread::sleep(Duration::from_millis(250));
    } else {
        pump(|| done.load(Ordering::SeqCst) == all.len())?;
        stats::frames("into the Dock", asked, &dock.frames());
        std::thread::sleep(Duration::from_millis(300));
        done.store(0, Ordering::SeqCst);
    }
    let asked = Instant::now();
    for own in &all {
        dock.restore(own.0.1, own.2, false, lands());
    }
    pump(|| done.load(Ordering::SeqCst) == all.len())?;
    std::thread::sleep(Duration::from_millis(250));
    stats::frames("out of it", asked, &dock.frames());
    before.report()?;
    unsafe {
        let _ = UnhookWinEvent(hook);
    }
    for ((child, hwnd), ..) in &mut all {
        ensure!(!unsafe { IsIconic(*hwnd) }.as_bool(), "it didn't come back");
        dock.forget(*hwnd)?;
        unsafe { PostMessageW(Some(*hwnd), WM_CLOSE, WPARAM(0), LPARAM(0))? };
        child.wait()?;
    }
    Ok(())
}
