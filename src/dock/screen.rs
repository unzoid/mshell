//! The screen that the Dock is on, and whether an app fills all of it.
use crate::backdrop::CaptureRect;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT},
        Graphics::{
            Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
            Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint},
        },
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            WindowsAndMessaging::{
                EnumWindows, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetSystemMetrics,
                GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsIconic,
                IsWindowVisible, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
                SM_YVIRTUALSCREEN, WS_CAPTION, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_MAXIMIZE,
            },
        },
    },
    core::BOOL,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub whole: RECT,
    /// The Dock stands on this, which is the edge of the screen or a taskbar.
    pub floor: i32,
    /// Pixels in a point.
    pub scale: f64,
}

impl Screen {
    pub fn main(taskbar: Option<i32>) -> Self {
        unsafe {
            let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(monitor, &mut info);
            let (mut x, mut y) = (96, 96);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y);
            Self {
                whole: info.rcMonitor,
                floor: taskbar.unwrap_or(info.rcMonitor.bottom),
                scale: f64::from(x) / 96.,
            }
        }
    }

    pub fn width(&self) -> i32 {
        self.whole.right - self.whole.left
    }

    /// The lowest `points` above the floor.
    pub fn bottom(&self, points: f64) -> CaptureRect {
        let high = (points * self.scale).round() as i32;
        CaptureRect {
            x: self.whole.left,
            y: self.floor - high,
            w: self.width() as u32,
            h: high as u32,
        }
    }
}

/// All screens together.
pub fn everything() -> CaptureRect {
    unsafe {
        CaptureRect {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            w: GetSystemMetrics(SM_CXVIRTUALSCREEN) as u32,
            h: GetSystemMetrics(SM_CYVIRTUALSCREEN) as u32,
        }
    }
}

/// What one can see of a window, without the border that only takes the mouse.
pub fn frame(hwnd: HWND) -> Option<RECT> {
    let mut own = RECT::default();
    let done = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut own).cast(),
            size_of::<RECT>() as u32,
        )
    };
    (done.is_ok() && own.right > own.left && own.bottom > own.top).then_some(own)
}

/// The first window from the front that is mostly on `screen` decides: a game, a film or a slide
/// show covers all of it. One with a title that is maximised only does so where nothing is
/// reserved.
pub fn is_filled(screen: RECT) -> bool {
    struct Look {
        screen: RECT,
        ours: u32,
        filled: bool,
    }
    unsafe extern "system" fn found(hwnd: HWND, look: LPARAM) -> BOOL {
        let look = unsafe { &mut *(look.0 as *mut Look) };
        match unsafe { fills(hwnd, look.screen, look.ours) } {
            Some(filled) => {
                look.filled = filled;
                false.into()
            }
            None => true.into(),
        }
    }
    let mut look = Look {
        screen,
        ours: std::process::id(),
        filled: false,
    };
    unsafe {
        let _ = EnumWindows(Some(found), LPARAM(&raw mut look as isize));
    }
    look.filled
}

/// `None` is for windows that say nothing about it.
unsafe fn fills(hwnd: HWND, screen: RECT, ours: u32) -> Option<bool> {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if ex & (WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT).0 != 0 {
            return None;
        }
        let mut own = RECT::default();
        GetWindowRect(hwnd, &mut own).ok()?;
        let wide = own.right.min(screen.right) - own.left.max(screen.left);
        let high = own.bottom.min(screen.bottom) - own.top.max(screen.top);
        let covers = wide == screen.right - screen.left && high == screen.bottom - screen.top;
        let lies_on = wide >= 120
            && high >= 90
            && 2 * wide >= own.right - own.left
            && 2 * high >= own.bottom - own.top;
        if !covers && !lies_on {
            return None;
        }
        let mut process = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut process));
        let mut cloaked = 0_u32;
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
        let mut name = [0; 32];
        let long = GetClassNameW(hwnd, &mut name).max(0) as usize;
        let name = String::from_utf16_lossy(&name[..long]);
        let of_windows = [
            "Progman",
            "WorkerW",
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
        ];
        if process == ours || cloaked != 0 || of_windows.contains(&name.as_str()) {
            return None;
        }
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let maximised = style & WS_CAPTION.0 == WS_CAPTION.0 && style & WS_MAXIMIZE.0 != 0;
        Some(covers && !maximised)
    }
}
