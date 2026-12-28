//! Exercise the real preview host. The live backdrop verifier deliberately
//! creates a second window, so it cannot detect an orphaned preview scene.
use std::{
    process::{Child, Command},
    thread::sleep,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::w,
};

struct Preview(Child);
impl Drop for Preview {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn until(mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "Preview timed out"
        );
        sleep(Duration::from_millis(12));
    }
}

#[test]
#[ignore = "opens a visible Windows preview, close existing previews first"]
fn preview_closes_with_control_center_open() {
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let find = || FindWindowW(w!("GlassShell.Preview"), w!("Glass Shell Preview"));
        assert!(find().is_err(), "close the existing preview before testing");
        let mut preview = Preview(
            Command::new(env!("CARGO_BIN_EXE_glass-shell"))
                .arg("--demo")
                .spawn()
                .unwrap(),
        );
        until(|| find().is_ok_and(|h| IsWindowVisible(h).as_bool()));
        let hwnd = find().unwrap();
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        assert_eq!(pid, preview.0.id());
        let ex = WINDOW_EX_STYLE(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32);
        assert_eq!(
            (ex & (WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW)).0,
            0
        );
        let style = WINDOW_STYLE(GetWindowLongW(hwnd, GWL_STYLE) as u32);
        assert!(style.contains(WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX));
        let mut previous = None;
        while let Ok(scene) = FindWindowExW(None, previous, w!("GlassShell.Scene"), None) {
            GetWindowThreadProcessId(scene, Some(&mut pid));
            assert_ne!(pid, preview.0.id(), "wallpaper has an independent HWND");
            previous = Some(scene);
        }
        let mut client = RECT::default();
        GetClientRect(hwnd, &mut client).unwrap();
        let scale = GetDpiForWindow(hwnd) as f32 / 96.;
        let click = |right: f32, y: f32| {
            let x = client.right - (right * scale).round() as i32;
            let lp = LPARAM((x | ((y * scale).round() as i32) << 16) as isize);
            PostMessageW(Some(hwnd), WM_LBUTTONDOWN, WPARAM(1), lp).unwrap();
            PostMessageW(Some(hwnd), WM_LBUTTONUP, WPARAM(0), lp).unwrap();
        };
        for _ in 0..4 {
            click(173., 16.);
            sleep(Duration::from_millis(75));
            click(195., 368.);
            sleep(Duration::from_millis(85));
            click(370., 120.);
            sleep(Duration::from_millis(50));
        }
        click(173., 16.);
        sleep(Duration::from_millis(100));
        assert!(preview.0.try_wait().unwrap().is_none());
        let mut current = RECT::default();
        GetClientRect(hwnd, &mut current).unwrap();
        assert_eq!(current, client, "popup resized the whole preview");
        PostMessageW(
            Some(hwnd),
            WM_SYSCOMMAND,
            WPARAM(SC_CLOSE as usize),
            LPARAM(0),
        )
        .unwrap();
        until(|| preview.0.try_wait().unwrap().is_some());
        assert!(preview.0.wait().unwrap().success());
        assert!(!IsWindow(Some(hwnd)).as_bool());
    }
}
