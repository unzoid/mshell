//! Runs the whole app on a desktop that nobody sees, and uses its menu.
use super::{Event, Item, Menu, Session, Submenu};
use crate::desktop;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{LPARAM, RECT, WPARAM},
        System::{
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
            Threading::GetCurrentProcess,
        },
        UI::WindowsAndMessaging::*,
    },
    core::{HSTRING, w},
};

/// Where the listener would put what it has.
pub static EVENTS: Mutex<Option<Arc<Mutex<VecDeque<Event>>>>> = Mutex::new(None);

fn memory() -> f64 {
    let mut own = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = size_of_val(&own) as u32;
    unsafe { GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut own).cast(), size) }.unwrap();
    own.PrivateUsage as f64 / 1048576.
}

fn until<T>(what: &str, mut own: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(own) = own() {
            return own;
        }
        assert!(start.elapsed() < Duration::from_secs(8), "never: {what}");
        thread::sleep(Duration::from_millis(1));
    }
}

fn act() {
    let row = |id: u32, submenu| Item::Row {
        id,
        label: format!("Row {id}"),
        verb: String::new(),
        shortcut: None,
        enabled: true,
        checked: false,
        submenu,
    };
    let menu = Menu {
        items: (0..14)
            .map(|id| row(id, (id == 3).then_some(Submenu::Lazy(3))))
            .collect(),
    };
    let bar = until("the bar", || {
        unsafe { FindWindowW(w!("GlassShell.Bar"), None) }.ok()
    });
    let title = HSTRING::from(format!("GlassShell.Menu.{}", std::process::id()));
    let own = until("the window of the menu", || {
        unsafe { FindWindowW(None, &title) }.ok()
    });
    let events = until("the events", || EVENTS.lock().unwrap().clone());
    thread::sleep(Duration::from_millis(1500));
    println!("at rest {:.1} MB", memory());
    let post = |msg, x: i32, y: i32| unsafe {
        let at = LPARAM(((y << 16) | x) as isize);
        PostMessageW(Some(own), msg, WPARAM(0), at).unwrap();
    };
    // Where the row was the last time, to not look for it again.
    let mut found = None;
    for round in 0..25 {
        let (session, heard) = Session::heard();
        let token = session.token();
        let send = |event| {
            events.lock().unwrap().push_back(event);
            let note = WM_APP + 12;
            unsafe { PostMessageW(Some(bar), note, WPARAM(0), LPARAM(0)) }.unwrap();
        };
        let (x, y) = (900, 300);
        // As long as a quick click takes.
        send(Event::Soon { x, y });
        thread::sleep(Duration::from_millis(80));
        let start = Instant::now();
        let menu = menu.clone();
        send(Event::Show {
            session,
            x,
            y,
            menu,
        });
        until("the menu", || {
            unsafe { IsWindowVisible(own) }.as_bool().then_some(())
        });
        let shown = start.elapsed();
        thread::sleep(Duration::from_millis(150));
        let open = memory();
        let mut place = RECT::default();
        unsafe { GetWindowRect(own, &mut place) }.unwrap();
        let (x, y) = (x - place.left + 60, y - place.top);
        // Down over the rows, until the one with a menu asks for it.
        let mut at = found.unwrap_or(y);
        let mut start = Instant::now();
        let mut all = Vec::new();
        until("a row under the pointer", || {
            all.extend(heard());
            if all.iter().any(|own| own == "open 3") {
                return Some(());
            }
            if start.elapsed() > Duration::from_millis(180) {
                at += 10;
                start = Instant::now();
                post(WM_MOUSEMOVE, x, at);
            }
            None
        });
        let asked = start.elapsed();
        found = Some(at - 10);
        let items = (20..25).map(|id| row(id, None)).collect();
        let menu = Menu { items };
        send(Event::Opened { token, id: 3, menu });
        thread::sleep(Duration::from_millis(200));
        let with = memory();
        // Two rows further down.
        at += 60;
        post(WM_MOUSEMOVE, x, at);
        thread::sleep(Duration::from_millis(30));
        post(WM_LBUTTONDOWN, x, at);
        post(WM_LBUTTONUP, x, at);
        let start = Instant::now();
        let chosen = until("a choice", || {
            heard().into_iter().find(|own| own.starts_with("choose"))
        });
        let chose = start.elapsed();
        until("its end", || {
            (!unsafe { IsWindowVisible(own) }.as_bool()).then_some(())
        });
        thread::sleep(Duration::from_millis(250));
        println!(
            "{round}: shown {shown:?}, row {asked:?}, {chosen} {chose:?}, open {open:.1} MB, \
             with two {with:.1} MB, after {:.1} MB",
            memory()
        );
    }
    unsafe { PostMessageW(Some(bar), WM_CLOSE, WPARAM(0), LPARAM(0)) }.unwrap();
}

#[test]
#[ignore = "runs the app, start it on a hidden desktop with a LOCALAPPDATA of its own"]
fn the_menu_answers_the_pointer() {
    let driver = thread::spawn(|| {
        let done = std::panic::catch_unwind(act);
        if done.is_err() {
            std::process::exit(1);
        }
    });
    desktop::run(false, false, false, false, false, true).unwrap();
    driver.join().unwrap();
}
