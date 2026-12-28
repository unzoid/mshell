//! Runs the whole app on a desktop that nobody sees, and does to its Dock what a hand would do.
use super::*;
use crate::{desktop, guard::Turn};
use std::{
    path::Path,
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, WAIT_OBJECT_0},
        Graphics::{
            Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute},
            Gdi::HBRUSH,
        },
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, StructuredStorage::PROPVARIANT},
        System::Threading::{
            CreateProcessW, GetExitCodeProcess, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION,
            STARTUPINFOW, TerminateProcess, WaitForSingleObject,
        },
        UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow},
    },
    core::{BOOL, HSTRING, PWSTR},
};

windows::core::link!("user32.dll" "system" fn CreateDesktopW(name: PCWSTR, device: isize, mode: isize, flags: u32, access: u32, security: isize) -> isize);
windows::core::link!("user32.dll" "system" fn CloseDesktop(desktop: isize) -> i32);

pub const PROBE: u32 = WM_APP + 90;
/// Where the pointer is, which belongs to the desktop that somebody sees.
pub static POINTER: Mutex<Option<(i32, i32)>> = Mutex::new(None);

static HOLDS_IT: AtomicBool = AtomicBool::new(false);

type Act<'a> = Box<dyn FnOnce(&mut Dock) + 'a>;

pub fn run(l: LPARAM) -> LRESULT {
    let act = unsafe { &mut *(l.0 as *mut Option<Act>) };
    DOCK.with(|cell| {
        if let Ok(mut own) = cell.try_borrow_mut()
            && let (Some(own), Some(act)) = (own.as_mut(), act.take())
        {
            act(own);
        }
    });
    LRESULT(0)
}

fn input() -> Option<HWND> {
    unsafe { FindWindowW(CLASS, None) }.ok()
}

fn until<R>(what: &str, mut own: impl FnMut() -> Option<R>) -> R {
    let began = Instant::now();
    loop {
        if let Some(own) = own() {
            return own;
        }
        assert!(began.elapsed() < Duration::from_secs(12), "never: {what}");
        thread::sleep(Duration::from_millis(15));
    }
}

fn with<R>(mut act: impl FnMut(&mut Dock) -> R) -> R {
    until("the Dock answers", || {
        let mut result = None;
        let mut own: Option<Act> = Some(Box::new(|dock| result = Some(act(dock))));
        let to = LPARAM(&raw mut own as isize);
        unsafe { SendMessageW(input()?, PROBE, None, Some(to)) };
        drop(own);
        result
    })
}

fn wait(what: &str, mut own: impl FnMut(&mut Dock) -> bool) {
    until(what, || with(&mut own).then_some(()));
}

fn mouse(msg: u32, to: (i32, i32)) {
    *POINTER.lock().unwrap() = Some(to);
    match msg {
        WM_LBUTTONDOWN => HOLDS_IT.store(true, Ordering::SeqCst),
        WM_LBUTTONUP => HOLDS_IT.store(false, Ordering::SeqCst),
        _ => {}
    }
    let buttons = WPARAM(usize::from(HOLDS_IT.load(Ordering::SeqCst)));
    unsafe {
        SendMessageW(input().unwrap(), msg, Some(buttons), None);
    }
}

fn click(to: (i32, i32)) {
    mouse(WM_LBUTTONDOWN, to);
    mouse(WM_LBUTTONUP, to);
}

fn place(key: &Key) -> (i32, i32) {
    with(|dock| {
        let own = dock.view.update(|view, _, _| view.place(key));
        let (middle, _) = own.flatten()?;
        let around = dock.air.borrow().place;
        let scale = dock.screen.scale;
        let x = around.x + around.w as i32 / 2 + (middle * scale) as i32;
        Some((x, dock.screen.whole.bottom - (40. * scale) as i32))
    })
    .unwrap_or_else(|| panic!("{key:?} is not there"))
}

/// Opens a menu and gives the middle of the row that says `row`, and whether it is lit there.
fn in_menu(row: &str) -> (i32, i32) {
    let at = until(row, || {
        with(|dock| dock.menu.update(|menu, _, _| menu.finds(row)).flatten())
    });
    with(|dock| {
        let own = |v: gpui::Pixels| (f64::from(f32::from(v)) * dock.screen.scale) as i32;
        (dock.menu_at.x + own(at.x), dock.menu_at.y + own(at.y))
    })
}

fn is_minimised(own: isize) -> bool {
    unsafe { IsIconic(HWND(own as *mut _)).as_bool() }
}

fn kept(folder: &Path) -> serde_json::Value {
    let file = folder.join("Glass Shell").join("dock.json");
    let text = std::fs::read_to_string(file).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

/// Another app, which ends with the test.
struct Other(std::process::Child);

impl Other {
    fn start(shares: bool) -> Self {
        let own = Command::new(std::env::current_exe().unwrap())
            .args(["dock::live::two_windows", "--exact", "--ignored"])
            .env(SHARES, if shares { "1" } else { "0" })
            .spawn();
        Self(own.unwrap())
    }
}

/// Whether its process also has a window of another app.
const SHARES: &str = "GLASS_TEST_SHARES";

impl Drop for Other {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `older` is what another Dock has that is just ending.
fn drive(older: Turn) {
    let folder = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
    wait("the Dock is shown", |dock| dock.shown);
    assert!(with(|dock| dock.taskbar.is_none()), "no taskbar is touched");
    let mut windows = Other::start(true);
    let ours = |dock: &Dock| {
        let mut all = dock.items.iter();
        let own = all.find(|own| own.windows().iter().any(|own| own.title == "One"));
        own.filter(|own| own.windows().len() == 2).cloned()
    };
    let item = until("its app is in the Dock", || with(|dock| ours(dock)));
    let key = item.key();
    let find = |title: &str| {
        let mut all = item.windows().iter();
        all.find(|own| own.title == title).unwrap().hwnd
    };
    let (one, two) = (find("One"), find("Two"));
    println!("shown {}", with(|dock| dock.items.len()));
    assert!(with(|dock| dock.prepared.is_empty() && dock.waits.is_some()));
    drop(older);

    // A window goes into the Dock and comes back.
    let tile = Key::Window(one);
    wait("the frame is known", |dock| dock.frames.contains_key(&one));
    unsafe {
        let _ = ShowWindowAsync(HWND(one as *mut _), SW_MINIMIZE);
    }
    wait("it is on the shelf", |dock| dock.shelf.0 == [one]);
    wait("it has landed", |dock| dock.air.borrow().flights.is_empty());
    wait("it has a place", |dock| {
        dock.air.borrow().places.contains_key(&one)
    });
    println!("genie {}", with(|dock| dock.air.borrow().genie.is_some()));
    thread::sleep(Duration::from_millis(600));
    click(place(&tile));
    until("it is back", || (!is_minimised(one)).then_some(()));
    wait("the shelf is empty", |dock| {
        dock.shelf.0.is_empty() && dock.air.borrow().flights.is_empty()
    });

    // It is still minimised after all, so it stays in the Dock.
    unsafe {
        let _ = ShowWindowAsync(HWND(one as *mut _), SW_MINIMIZE);
    }
    wait("it has landed again", |dock| {
        dock.shelf.0 == [one] && dock.air.borrow().flights.is_empty()
    });
    with(|dock| {
        dock.set_minimised(one, false);
        dock.shelf.remove(one);
        dock.refresh();
        assert!(dock.shelf.0.is_empty());
        post(dock.input.0 as isize, LANDED, one as usize, 0);
    });
    wait("it is on the shelf again", |dock| dock.shelf.0 == [one]);
    thread::sleep(Duration::from_millis(600));
    click(place(&tile));
    wait("the shelf is empty again", |dock| {
        dock.shelf.0.is_empty() && dock.air.borrow().flights.is_empty()
    });

    // It wants to be looked at. Windows only tells this where Explorer runs, so the test does.
    with(|dock| dock.snapshot.active = None);
    unsafe {
        let watcher = FindWindowW(w!("GlassDockAppsWatcher"), None).unwrap();
        let (shell, flash) = (RegisterWindowMessageW(w!("SHELLHOOK")), WPARAM(0x8006));
        PostMessageW(Some(watcher), shell, flash, LPARAM(two)).unwrap();
    }
    wait("its icon hops", |dock| dock.calls.contains_key(&key));

    // Its app only brings back what is minimised when nothing else is there.
    for own in [one, two] {
        unsafe {
            let _ = ShowWindowAsync(HWND(own as *mut _), SW_MINIMIZE);
        }
    }
    wait("both are on the shelf", |dock| dock.shelf.0.len() == 2);
    wait("both have landed", |dock| {
        dock.air.borrow().flights.is_empty()
    });
    thread::sleep(Duration::from_millis(600));
    click(place(&key));
    until("one of them is back", || {
        (is_minimised(one) != is_minimised(two)).then_some(())
    });
    wait("one is on the shelf", |dock| dock.shelf.0.len() == 1);

    // A menu, and the one beside it.
    let to = place(&key);
    mouse(WM_RBUTTONDOWN, to);
    mouse(WM_RBUTTONUP, to);
    assert!(with(|dock| dock.menu_is_open()));
    let options = in_menu("Options");
    mouse(WM_MOUSEMOVE, options);
    let keep = in_menu("Keep in Dock");
    mouse(WM_MOUSEMOVE, keep);
    click(keep);
    wait("the menu is gone", |dock| !dock.menu_is_open());
    let pins = || kept(&folder)["apps"].as_array().map_or(0, Vec::len);
    until("it is pinned", || (pins() == 4).then_some(()));
    wait("the menu is hidden", |dock| unsafe {
        !IsWindowVisible(dock.menu.hwnd).as_bool()
    });

    // Windows that are hidden aren't on the shelf, and come back together.
    let to = place(&key);
    mouse(WM_RBUTTONDOWN, to);
    mouse(WM_RBUTTONUP, to);
    click(in_menu("Hide"));
    until("both are hidden", || {
        (is_minimised(one) && is_minimised(two)).then_some(())
    });
    wait("the hidden one isn't on the shelf", |dock| {
        dock.shelf.0.len() == 1 && dock.tucked.len() == 1
    });
    click(place(&key));
    until("the hidden one is back", || {
        (is_minimised(one) != is_minimised(two)).then_some(())
    });
    wait("nothing is hidden", |dock| dock.tucked.is_empty());

    // Any button only closes it outside, and nothing can be dropped there.
    let trash = place(&Key::Trash);
    let takes = |at| with(|dock| dock.dragged(drops::Told::Over(at)));
    for button in [WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_RBUTTONDOWN] {
        mouse(WM_RBUTTONDOWN, trash);
        mouse(WM_RBUTTONUP, trash);
        in_menu("Empty Trash");
        assert!(!takes(trash));
        mouse(button, (trash.0, 300));
        mouse(WM_LBUTTONUP, (trash.0, 300));
        assert!(!with(|dock| dock.menu_is_open()));
    }
    assert!(takes(trash));
    assert!(!takes((trash.0, 300)));
    with(|dock| dock.dragged(drops::Told::Left));

    // Icons can be sorted and taken out.
    let order = || with(|dock| dock.items.iter().map(Item::key).collect::<Vec<_>>());
    let before = order();
    println!("{before:?}");
    let (from, to) = (place(&before[1]), place(&before[3]));
    mouse(WM_LBUTTONDOWN, from);
    mouse(WM_MOUSEMOVE, (from.0 + 20, from.1));
    mouse(WM_MOUSEMOVE, (to.0 + 20, to.1));
    let grabs = || with(|dock| dock.air.borrow().grabs);
    assert!(grabs(), "it is let go where the Dock hears of it");
    mouse(WM_RBUTTONDOWN, (to.0 + 20, to.1));
    assert!(!with(|dock| dock.menu_is_open()), "one hand does one thing");
    thread::sleep(Duration::from_millis(500));
    mouse(WM_LBUTTONUP, (to.0 + 20, to.1));
    let after = order();
    let mut sorted = before.clone();
    let own = sorted.remove(1);
    sorted.insert(3, own);
    assert_eq!(after, sorted);
    assert!(!grabs());
    thread::sleep(Duration::from_millis(400));
    let from = place(&after[1]);
    mouse(WM_LBUTTONDOWN, from);
    mouse(WM_MOUSEMOVE, (from.0, from.1 - 60));
    mouse(WM_MOUSEMOVE, (from.0, from.1 - 400));
    mouse(WM_LBUTTONUP, (from.0, from.1 - 400));
    until("it is taken out", || (pins() == 3).then_some(()));
    assert!(!order().contains(&after[1]));
    thread::sleep(Duration::from_millis(600));

    // The button was let go where nobody told the Dock.
    let last = place(&order()[1]);
    mouse(WM_LBUTTONDOWN, last);
    mouse(WM_MOUSEMOVE, (last.0, last.1 - 400));
    assert!(grabs());
    HOLDS_IT.store(false, Ordering::SeqCst);
    mouse(WM_MOUSEMOVE, (last.0, last.1 - 390));
    assert!(!grabs());
    assert_eq!(pins(), 3);
    thread::sleep(Duration::from_millis(600));

    // The line makes it all larger.
    let from = place(&Key::Line);
    mouse(WM_LBUTTONDOWN, from);
    mouse(WM_MOUSEMOVE, (from.0, from.1 - 25));
    mouse(WM_LBUTTONUP, (from.0, from.1 - 25));
    assert_eq!(kept(&folder)["size"], 80.);
    wait("icons are drawn again", |dock| {
        let style = dock.style();
        dock.icons.values().all(|own| {
            let drawn = own.drawn.as_ref();
            own.asked == style && drawn.is_some_and(|own| own.1.width() == style.small)
        })
    });

    // The slider in the menu of the line magnifies it, and shows how much while it moves.
    let own = place(&Key::Line);
    mouse(WM_RBUTTONDOWN, own);
    mouse(WM_RBUTTONUP, own);
    mouse(WM_MOUSEMOVE, in_menu("Magnification Size"));
    let knob = in_menu("slider");
    mouse(WM_LBUTTONDOWN, knob);
    assert_eq!(with(|dock| dock.metrics.large), 104.);
    mouse(WM_MOUSEMOVE, (knob.0 + 400, knob.1 - 200));
    assert_eq!(with(|dock| dock.metrics.large), 128.);
    assert_eq!(
        kept(&folder)["magnification"],
        false,
        "it is still in the hand"
    );
    in_menu("Turn Magnification Off");
    wait("the Dock shows it", |dock| {
        let all: Vec<_> = dock.items.iter().map(Item::key).collect();
        let sizes = dock.view.update(|view, _, _| {
            let places = all.iter().filter_map(|own| view.place(own));
            places.map(|own| own.1).fold(0., f64::max)
        });
        sizes.unwrap() > dock.metrics.art() * 1.4
    });
    mouse(WM_LBUTTONUP, (knob.0 + 400, knob.1 - 200));
    assert!(with(|dock| dock.menu_is_open()));
    assert_eq!(kept(&folder)["magnified_size"], 128.);
    assert_eq!(kept(&folder)["magnification"], true);
    mouse(WM_LBUTTONDOWN, knob);
    mouse(WM_LBUTTONUP, knob);
    assert_eq!(kept(&folder)["magnified_size"], 104.);
    click(in_menu("Turn Magnification Off"));
    wait("the menu is gone", |dock| !dock.menu_is_open());
    until("it is off", || {
        (kept(&folder)["magnification"] == false).then_some(())
    });
    assert_eq!(kept(&folder)["magnified_size"], 104.);
    wait("the menu is hidden", |dock| unsafe {
        !IsWindowVisible(dock.menu.hwnd).as_bool()
    });

    // It hides, and comes when the pointer is at the edge.
    let own = place(&Key::Line);
    mouse(WM_RBUTTONDOWN, own);
    mouse(WM_RBUTTONUP, own);
    let row = in_menu("Turn Hiding On");
    mouse(WM_MOUSEMOVE, row);
    click(row);
    let high = || unsafe {
        let mut own = RECT::default();
        GetWindowRect(input()?, &mut own).ok()?;
        Some(own.bottom - own.top)
    };
    until("it hides", || (high()? <= 2).then_some(()));
    let bottom = with(|dock| dock.screen.whole.bottom);
    mouse(WM_MOUSEMOVE, (from.0, bottom - 1));
    until("it comes", || (high()? > 60).then_some(()));
    unsafe {
        PostMessageW(input(), WM_MOUSELEAVE, WPARAM(0), LPARAM(0)).unwrap();
    }
    until("it leaves", || (high()? <= 2).then_some(()));

    wait("it looks after the windows", |dock| {
        dock.prepared.contains(&one)
    });

    // Its process also has a window of another app that the Dock can't see, so it goes on.
    with(|dock| apps::force_quit(&item.app.key, &dock.snapshot.running));
    let is_there = |own: isize| unsafe { IsWindow(Some(HWND(own as *mut _))) }.as_bool();
    until("both are closed", || {
        (!is_there(one) && !is_there(two)).then_some(())
    });
    thread::sleep(Duration::from_millis(300));
    assert!(windows.0.try_wait().unwrap().is_none(), "it was ended");

    drop(windows);
    wait("they are out of the Dock", |dock| dock.shelf.0.is_empty());

    // The same when one of them turns out to be of another app after the Dock asked it.
    let mut windows = Other::start(false);
    let item = until("they are in the Dock again", || with(|dock| ours(dock)));
    let last = item.windows().iter().find(|own| own.title == "Two");
    let last = last.unwrap().hwnd;
    unsafe { SendMessageW(HWND(last as *mut _), WM_APP, None, None) };
    with(|dock| apps::force_quit(&item.app.key, &dock.snapshot.running));
    until("the other is closed", || (!is_there(last)).then_some(()));
    thread::sleep(Duration::from_millis(300));
    assert!(windows.0.try_wait().unwrap().is_none(), "it was ended");
    println!("drove it all");
}

#[test]
#[ignore = "for the test below"]
fn two_windows() {
    unsafe extern "system" fn act(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if msg == WM_APP {
            is_of_another_app(hwnd);
        }
        unsafe { DefWindowProcW(hwnd, msg, w, l) }
    }
    fn is_of_another_app(hwnd: HWND) {
        unsafe {
            let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).unwrap();
            let id = PROPVARIANT::from("GlassShell.Another");
            store.SetValue(&apps::PKEY_APP_USER_MODEL_ID, &id).unwrap();
        }
    }
    unsafe {
        let instance = GetModuleHandleW(None).unwrap().into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(act),
            hInstance: instance,
            lpszClassName: w!("GlassShell.TestWindow"),
            hbrBackground: HBRUSH(6 as _),
            ..Default::default()
        };
        assert_ne!(RegisterClassW(&class), 0);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let another = w!("Another app");
        let all = [(w!("One"), 100), (w!("Two"), 700), (another, 900)];
        let shares = std::env::var(SHARES).is_ok_and(|own| own == "1");
        for (title, x) in all.into_iter().take(if shares { 3 } else { 2 }) {
            let style = WS_OVERLAPPEDWINDOW;
            let (kind, own) = (class.lpszClassName, Some(instance));
            let none = WINDOW_EX_STYLE(0);
            let own = CreateWindowExW(
                none, kind, title, style, x, 500, 500, 400, None, None, own, None,
            );
            let own = own.unwrap();
            if title == another {
                // As if it was on another virtual desktop.
                let hides = BOOL::from(true);
                let size = size_of::<BOOL>() as u32;
                DwmSetWindowAttribute(own, DWMWA_CLOAK, (&raw const hides).cast(), size).unwrap();
                is_of_another_app(own);
            }
            let _ = ShowWindow(own, SW_SHOWNOACTIVATE);
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    }
}

/// For somebody who looks: a name, a menu, a window that goes into the Dock, and the other looks.
fn pose() {
    wait("the Dock is shown", |dock| dock.shown);
    let _windows = Other::start(false);
    let one = until("its app is in the Dock", || {
        with(|dock| {
            let mut all = dock.items.iter().flat_map(Item::windows);
            let one = all.find(|own| own.title == "One")?.hwnd;
            dock.frames.contains_key(&one).then_some(one)
        })
    });
    thread::sleep(Duration::from_millis(600));
    let say = |what: &str| println!("{what}");
    say("name");
    let key = with(|dock| dock.items[1].key());
    mouse(WM_MOUSEMOVE, place(&key));
    thread::sleep(Duration::from_millis(500));
    say("menu");
    mouse(WM_RBUTTONDOWN, place(&key));
    mouse(WM_RBUTTONUP, place(&key));
    mouse(WM_MOUSEMOVE, in_menu("Options"));
    thread::sleep(Duration::from_millis(700));
    click((10, 300));
    thread::sleep(Duration::from_millis(400));
    say("genie");
    unsafe {
        let _ = ShowWindowAsync(HWND(one as *mut _), SW_MINIMIZE);
    }
    thread::sleep(Duration::from_millis(1100));
    for icons in [Icons::Tinted, Icons::Clear] {
        say("look");
        with(|dock| {
            dock.settings.icons = icons;
            dock.refresh();
        });
        thread::sleep(Duration::from_millis(700));
    }
    say("end");
}

#[test]
#[ignore = "shows the Dock on the desktop for some seconds"]
fn poses() {
    work(pose);
}

#[test]
#[ignore = "for the test below"]
fn child() {
    let older = Turn::now(Turn::WINDOWS).unwrap();
    work(|| drive(older));
}

fn work(act: impl FnOnce() + Send + std::panic::UnwindSafe + 'static) {
    let driver = thread::spawn(move || {
        let done = std::panic::catch_unwind(act);
        unsafe {
            let bar = FindWindowW(w!("GlassShell.Bar"), None).unwrap();
            PostMessageW(Some(bar), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
        }
        done
    });
    desktop::run(false, false, false, false, false, true).unwrap();
    driver.join().unwrap().unwrap();
    assert!(input().is_none(), "its windows are gone");
}

#[test]
#[ignore = "runs the app on a hidden desktop for some seconds"]
fn a_hand_works_the_dock() {
    let folder = tempfile::tempdir().unwrap();
    let own = folder.path().join("Glass Shell");
    std::fs::create_dir(&own).unwrap();
    let app = |name: &str| {
        let path = format!(r"C:\Windows\System32\{name}.exe");
        serde_json::json!({
            "key": path.to_lowercase(), "name": name, "path": path, "program": path,
        })
    };
    let settings = serde_json::json!({
        "hide_windows_taskbar": false,
        "apps": [app("notepad"), app("mspaint"), app("charmap")],
    });
    std::fs::write(own.join("dock.json"), settings.to_string()).unwrap();
    let log = std::env::current_dir()
        .unwrap()
        .join("target/dock-live.txt");
    let command = format!(
        r#"cmd /c ""{}" dock::live::child --exact --ignored --nocapture > "{}" 2>&1""#,
        std::env::current_exe().unwrap().display(),
        log.display(),
    );
    let mut command: Vec<u16> = command.encode_utf16().chain([0]).collect();
    let mut code = u32::MAX;
    unsafe {
        std::env::set_var("LOCALAPPDATA", folder.path());
        let name = HSTRING::from("GlassDockTest");
        let desktop = CreateDesktopW(PCWSTR(name.as_ptr()), 0, 0, 0, 0x1000_0000, 0);
        assert_ne!(desktop, 0);
        let start = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(name.as_ptr().cast_mut()),
            ..Default::default()
        };
        let mut process = PROCESS_INFORMATION::default();
        let line = Some(PWSTR(command.as_mut_ptr()));
        let how = PROCESS_CREATION_FLAGS(0x0800_0000);
        CreateProcessW(
            None,
            line,
            None,
            None,
            false,
            how,
            None,
            None,
            &start,
            &mut process,
        )
        .unwrap();
        if WaitForSingleObject(process.hProcess, 90_000) == WAIT_OBJECT_0 {
            GetExitCodeProcess(process.hProcess, &mut code).unwrap();
        } else {
            let _ = TerminateProcess(process.hProcess, 1);
        }
        let _ = CloseHandle(process.hProcess);
        let _ = CloseHandle(process.hThread);
        CloseDesktop(desktop);
    }
    let log = std::fs::read_to_string(log).unwrap_or_default();
    println!("{log}");
    assert_eq!(code, 0, "{log}");
}
