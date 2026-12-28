//! Raycast-class Windows Window Management engine.
//!
//! Operates on the real pre-Spotlight foreground `HWND` (or any explicitly
//! targeted `HWND`), accounting for:
//! - Monitor work area (`MonitorFromWindow` + `GetMonitorInfoW`)
//! - Windows 10/11 invisible DWM resize borders (`DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS)`)
//! - Maximized / minimized window restoration (`IsZoomed` / `IsIconic` -> `SW_RESTORE`) before resizing
//! - Multi-monitor relative placement & mixed-DPI re-application (`EnumDisplayMonitors`)

use std::mem::size_of;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT, WPARAM},
        Graphics::{
            Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
            Gdi::{
                EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST,
                MONITORINFO, MonitorFromWindow,
            },
        },
        UI::WindowsAndMessaging::{
            GWL_STYLE, GetWindowLongW, GetWindowRect, IsIconic, IsWindow, IsWindowVisible,
            IsZoomed, PostMessageW, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SWP_NOACTIVATE,
            SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos, ShowWindow, WM_CLOSE,
            WS_MAXIMIZEBOX, WS_THICKFRAME,
        },
    },
    core::BOOL,
};

/// Minimum visible window size (physical pixels) when shrinking with `MakeSmaller`.
const MIN_WINDOW_W: i32 = 320;
const MIN_WINDOW_H: i32 = 220;

/// Full Raycast Window Management layout & state command suite.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WindowLayout {
    // Halves
    LeftHalf,
    RightHalf,
    TopHalf,
    BottomHalf,
    // Quarters
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    // Thirds
    FirstThird,
    CenterThird,
    LastThird,
    FirstTwoThirds,
    LastTwoThirds,
    // Sizing & Placement
    Maximize,
    Restore,
    Center,
    AlmostMaximize,
    MakeLarger,
    MakeSmaller,
    // Multi-Monitor
    NextDisplay,
    PreviousDisplay,
    // Window State
    Minimize,
    Close,
}

impl WindowLayout {
    /// Complete ordered list of Raycast window management commands.
    pub const ALL: &'static [Self] = &[
        Self::LeftHalf,
        Self::RightHalf,
        Self::TopHalf,
        Self::BottomHalf,
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
        Self::FirstThird,
        Self::CenterThird,
        Self::LastThird,
        Self::FirstTwoThirds,
        Self::LastTwoThirds,
        Self::Maximize,
        Self::AlmostMaximize,
        Self::Center,
        Self::Restore,
        Self::MakeLarger,
        Self::MakeSmaller,
        Self::NextDisplay,
        Self::PreviousDisplay,
        Self::Minimize,
        Self::Close,
    ];

    /// Stable action identifier for persistence, frecency, and quick keys.
    pub fn id(self) -> &'static str {
        match self {
            Self::LeftHalf => "win.left_half",
            Self::RightHalf => "win.right_half",
            Self::TopHalf => "win.top_half",
            Self::BottomHalf => "win.bottom_half",
            Self::TopLeft => "win.top_left",
            Self::TopRight => "win.top_right",
            Self::BottomLeft => "win.bottom_left",
            Self::BottomRight => "win.bottom_right",
            Self::FirstThird => "win.first_third",
            Self::CenterThird => "win.center_third",
            Self::LastThird => "win.last_third",
            Self::FirstTwoThirds => "win.first_two_thirds",
            Self::LastTwoThirds => "win.last_two_thirds",
            Self::Maximize => "win.maximize",
            Self::Restore => "win.restore",
            Self::Center => "win.center",
            Self::AlmostMaximize => "win.almost_maximize",
            Self::MakeLarger => "win.make_larger",
            Self::MakeSmaller => "win.make_smaller",
            Self::NextDisplay => "win.next_display",
            Self::PreviousDisplay => "win.previous_display",
            Self::Minimize => "win.minimize",
            Self::Close => "win.close",
        }
    }

    /// Human-facing command title.
    pub fn title(self) -> &'static str {
        match self {
            Self::LeftHalf => "Left Half",
            Self::RightHalf => "Right Half",
            Self::TopHalf => "Top Half",
            Self::BottomHalf => "Bottom Half",
            Self::TopLeft => "Top Left Quarter",
            Self::TopRight => "Top Right Quarter",
            Self::BottomLeft => "Bottom Left Quarter",
            Self::BottomRight => "Bottom Right Quarter",
            Self::FirstThird => "First Third",
            Self::CenterThird => "Center Third",
            Self::LastThird => "Last Third",
            Self::FirstTwoThirds => "First Two Thirds",
            Self::LastTwoThirds => "Last Two Thirds",
            Self::Maximize => "Maximize Window",
            Self::Restore => "Restore Window",
            Self::Center => "Center Window",
            Self::AlmostMaximize => "Almost Maximize",
            Self::MakeLarger => "Make Larger",
            Self::MakeSmaller => "Make Smaller",
            Self::NextDisplay => "Next Display",
            Self::PreviousDisplay => "Previous Display",
            Self::Minimize => "Minimize Window",
            Self::Close => "Close Window",
        }
    }

    /// Concise description shown in Spotlight rows.
    pub fn subtitle(self) -> &'static str {
        match self {
            Self::LeftHalf => "Window Management · Snap active window to left 50%",
            Self::RightHalf => "Window Management · Snap active window to right 50%",
            Self::TopHalf => "Window Management · Snap active window to top 50%",
            Self::BottomHalf => "Window Management · Snap active window to bottom 50%",
            Self::TopLeft => "Window Management · Snap active window to top-left quarter",
            Self::TopRight => "Window Management · Snap active window to top-right quarter",
            Self::BottomLeft => "Window Management · Snap active window to bottom-left quarter",
            Self::BottomRight => "Window Management · Snap active window to bottom-right quarter",
            Self::FirstThird => "Window Management · Snap active window to left third",
            Self::CenterThird => "Window Management · Snap active window to center third",
            Self::LastThird => "Window Management · Snap active window to right third",
            Self::FirstTwoThirds => "Window Management · Snap active window to left two-thirds",
            Self::LastTwoThirds => "Window Management · Snap active window to right two-thirds",
            Self::Maximize => "Window Management · Maximize active window",
            Self::Restore => "Window Management · Restore active window size",
            Self::Center => "Window Management · Center active window on display",
            Self::AlmostMaximize => "Window Management · Resize to 86% centered",
            Self::MakeLarger => "Window Management · Grow active window by 10%",
            Self::MakeSmaller => "Window Management · Shrink active window by 10%",
            Self::NextDisplay => "Window Management · Move window to next monitor",
            Self::PreviousDisplay => "Window Management · Move window to previous monitor",
            Self::Minimize => "Window Management · Minimize active window",
            Self::Close => "Window Management · Close active window",
        }
    }

    /// Search keywords for fuzzy matching.
    #[allow(dead_code)]
    pub fn keywords(self) -> &'static [&'static str] {
        match self {
            Self::LeftHalf => &["window", "left", "half", "snap", "tile", "split"],
            Self::RightHalf => &["window", "right", "half", "snap", "tile", "split"],
            Self::TopHalf => &["window", "top", "half", "snap", "tile", "up"],
            Self::BottomHalf => &["window", "bottom", "half", "snap", "tile", "down"],
            Self::TopLeft => &["window", "top", "left", "quarter", "corner", "snap"],
            Self::TopRight => &["window", "top", "right", "quarter", "corner", "snap"],
            Self::BottomLeft => &["window", "bottom", "left", "quarter", "corner", "snap"],
            Self::BottomRight => &["window", "bottom", "right", "quarter", "corner", "snap"],
            Self::FirstThird => &["window", "first", "left", "third", "column", "snap"],
            Self::CenterThird => &["window", "center", "middle", "third", "column", "snap"],
            Self::LastThird => &["window", "last", "right", "third", "column", "snap"],
            Self::FirstTwoThirds => &["window", "first", "two", "thirds", "left", "wide"],
            Self::LastTwoThirds => &["window", "last", "two", "thirds", "right", "wide"],
            Self::Maximize => &["window", "maximize", "full", "fullscreen", "zoom"],
            Self::Restore => &["window", "restore", "unmaximize", "normal"],
            Self::Center => &["window", "center", "middle", "align"],
            Self::AlmostMaximize => &["window", "almost", "maximize", "large", "margin"],
            Self::MakeLarger => &["window", "larger", "bigger", "grow", "expand", "resize"],
            Self::MakeSmaller => &["window", "smaller", "shrink", "contract", "resize"],
            Self::NextDisplay => &["window", "next", "display", "monitor", "screen", "move"],
            Self::PreviousDisplay => {
                &["window", "previous", "prev", "display", "monitor", "screen"]
            }
            Self::Minimize => &["window", "minimize", "hide", "dock"],
            Self::Close => &["window", "close", "quit", "exit"],
        }
    }

    /// Short toast feedback shown after applying the layout.
    pub fn toast_label(self) -> &'static str {
        match self {
            Self::LeftHalf => "Moved to Left Half",
            Self::RightHalf => "Moved to Right Half",
            Self::TopHalf => "Moved to Top Half",
            Self::BottomHalf => "Moved to Bottom Half",
            Self::TopLeft => "Moved to Top Left",
            Self::TopRight => "Moved to Top Right",
            Self::BottomLeft => "Moved to Bottom Left",
            Self::BottomRight => "Moved to Bottom Right",
            Self::FirstThird => "Moved to First Third",
            Self::CenterThird => "Moved to Center Third",
            Self::LastThird => "Moved to Last Third",
            Self::FirstTwoThirds => "Moved to First Two Thirds",
            Self::LastTwoThirds => "Moved to Last Two Thirds",
            Self::Maximize => "Maximized Window",
            Self::Restore => "Restored Window",
            Self::Center => "Centered Window",
            Self::AlmostMaximize => "Almost Maximized",
            Self::MakeLarger => "Made Window Larger",
            Self::MakeSmaller => "Made Window Smaller",
            Self::NextDisplay => "Moved to Next Display",
            Self::PreviousDisplay => "Moved to Previous Display",
            Self::Minimize => "Minimized Window",
            Self::Close => "Closed Window",
        }
    }

    /// Whether executing this command is destructive and should prompt confirmation if desired.
    #[allow(dead_code)]
    pub fn is_destructive(self) -> bool {
        matches!(self, Self::Close)
    }
}

/// Pure pixel rectangle (physical screen coordinates) used for deterministic layout math.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl PixelRect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub const fn from_xywh(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        }
    }

    pub const fn width(self) -> i32 {
        self.right - self.left
    }

    pub const fn height(self) -> i32 {
        self.bottom - self.top
    }

    fn from_win32(r: RECT) -> Self {
        Self {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }
}

/// Invisible Windows 10/11 DWM resize border insets around a window's visible frame.
/// `window_rect` is larger than `extended_frame_bounds` by these positive pixel margins.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameMargins {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl FrameMargins {
    /// Compute DWM invisible border insets from `GetWindowRect` and `DWMWA_EXTENDED_FRAME_BOUNDS`.
    pub fn from_rects(window_rect: PixelRect, extended_frame: PixelRect) -> Self {
        Self {
            left: (extended_frame.left - window_rect.left).clamp(0, 32),
            top: (extended_frame.top - window_rect.top).clamp(0, 32),
            right: (window_rect.right - extended_frame.right).clamp(0, 32),
            bottom: (window_rect.bottom - extended_frame.bottom).clamp(0, 32),
        }
    }
}

/// Expand a desired visible pixel rectangle outward to account for invisible DWM borders,
/// producing the exact `SetWindowPos` rectangle so the visible frame snaps pixel-perfectly.
pub fn expand_for_dwm_margins(visible_target: PixelRect, margins: FrameMargins) -> PixelRect {
    PixelRect {
        left: visible_target.left - margins.left,
        top: visible_target.top - margins.top,
        right: visible_target.right + margins.right,
        bottom: visible_target.bottom + margins.bottom,
    }
}

/// Compute the target visible `PixelRect` for a single-monitor layout command.
/// Returns `None` for state/multi-monitor commands (`Restore`, `Minimize`, `Close`,
/// `NextDisplay`, `PreviousDisplay`) which are handled separately.
pub fn compute_layout_rect(
    layout: WindowLayout,
    work: PixelRect,
    current: PixelRect,
) -> Option<PixelRect> {
    let w = work.width().max(1);
    let h = work.height().max(1);
    let half_w = w / 2;
    let half_h = h / 2;
    let third_w = w / 3;
    let two_thirds_w = (w * 2) / 3;

    let rect = match layout {
        // Halves
        WindowLayout::LeftHalf => {
            PixelRect::new(work.left, work.top, work.left + half_w, work.bottom)
        }
        WindowLayout::RightHalf => {
            PixelRect::new(work.left + half_w, work.top, work.right, work.bottom)
        }
        WindowLayout::TopHalf => PixelRect::new(work.left, work.top, work.right, work.top + half_h),
        WindowLayout::BottomHalf => {
            PixelRect::new(work.left, work.top + half_h, work.right, work.bottom)
        }

        // Quarters
        WindowLayout::TopLeft => {
            PixelRect::new(work.left, work.top, work.left + half_w, work.top + half_h)
        }
        WindowLayout::TopRight => {
            PixelRect::new(work.left + half_w, work.top, work.right, work.top + half_h)
        }
        WindowLayout::BottomLeft => PixelRect::new(
            work.left,
            work.top + half_h,
            work.left + half_w,
            work.bottom,
        ),
        WindowLayout::BottomRight => PixelRect::new(
            work.left + half_w,
            work.top + half_h,
            work.right,
            work.bottom,
        ),

        // Thirds
        WindowLayout::FirstThird => {
            PixelRect::new(work.left, work.top, work.left + third_w, work.bottom)
        }
        WindowLayout::CenterThird => PixelRect::new(
            work.left + third_w,
            work.top,
            work.left + two_thirds_w,
            work.bottom,
        ),
        WindowLayout::LastThird => {
            PixelRect::new(work.left + two_thirds_w, work.top, work.right, work.bottom)
        }
        WindowLayout::FirstTwoThirds => {
            PixelRect::new(work.left, work.top, work.left + two_thirds_w, work.bottom)
        }
        WindowLayout::LastTwoThirds => {
            PixelRect::new(work.left + third_w, work.top, work.right, work.bottom)
        }

        // Sizing & Placement
        // Windows applies this one itself, preserving the restore bounds.
        WindowLayout::Maximize => work,
        WindowLayout::Center => centered(
            work,
            current.width().clamp(1, w),
            current.height().clamp(1, h),
        ),
        WindowLayout::AlmostMaximize => {
            let target_w = ((w as f64) * 0.86).round() as i32;
            let target_h = ((h as f64) * 0.86).round() as i32;
            let target_w = target_w.clamp(MIN_WINDOW_W.min(w), w);
            let target_h = target_h.clamp(MIN_WINDOW_H.min(h), h);
            let x = work.left + (w - target_w) / 2;
            let y = work.top + (h - target_h) / 2;
            PixelRect::from_xywh(x, y, target_w, target_h)
        }
        WindowLayout::MakeLarger => {
            let step_w = ((w as f64) * 0.10).round().max(40.0) as i32;
            let step_h = ((h as f64) * 0.10).round().max(30.0) as i32;
            let cur_w = current.width().max(MIN_WINDOW_W.min(w));
            let cur_h = current.height().max(MIN_WINDOW_H.min(h));
            let new_w = (cur_w + step_w).min(w);
            let new_h = (cur_h + step_h).min(h);
            let cx = current.left + cur_w / 2;
            let cy = current.top + cur_h / 2;
            let left = (cx - new_w / 2).clamp(work.left, work.right - new_w);
            let top = (cy - new_h / 2).clamp(work.top, work.bottom - new_h);
            PixelRect::from_xywh(left, top, new_w, new_h)
        }
        WindowLayout::MakeSmaller => {
            let step_w = ((w as f64) * 0.10).round().max(40.0) as i32;
            let step_h = ((h as f64) * 0.10).round().max(30.0) as i32;
            let cur_w = current.width().max(MIN_WINDOW_W.min(w));
            let cur_h = current.height().max(MIN_WINDOW_H.min(h));
            let new_w = (cur_w - step_w).max(MIN_WINDOW_W.min(w));
            let new_h = (cur_h - step_h).max(MIN_WINDOW_H.min(h));
            let cx = current.left + cur_w / 2;
            let cy = current.top + cur_h / 2;
            let left = (cx - new_w / 2).clamp(work.left, work.right - new_w);
            let top = (cy - new_h / 2).clamp(work.top, work.bottom - new_h);
            PixelRect::from_xywh(left, top, new_w, new_h)
        }

        WindowLayout::Restore
        | WindowLayout::NextDisplay
        | WindowLayout::PreviousDisplay
        | WindowLayout::Minimize
        | WindowLayout::Close => return None,
    };

    Some(rect)
}

fn centered(work: PixelRect, width: i32, height: i32) -> PixelRect {
    PixelRect::from_xywh(
        work.left + (work.width() - width) / 2,
        work.top + (work.height() - height) / 2,
        width,
        height,
    )
}

fn allows_layout(layout: WindowLayout, style: u32) -> bool {
    match layout {
        WindowLayout::LeftHalf | WindowLayout::RightHalf => style & WS_THICKFRAME.0 != 0,
        WindowLayout::Maximize => style & WS_MAXIMIZEBOX.0 != 0 && style & WS_THICKFRAME.0 != 0,
        _ => true,
    }
}

/// Compute the destination visible rectangle when moving a window from `src_work` to `dst_work`,
/// preserving its relative position and proportional size (clamped cleanly inside `dst_work`).
pub fn compute_move_display_rect(
    current_visible: PixelRect,
    src_work: PixelRect,
    dst_work: PixelRect,
) -> PixelRect {
    let sw = src_work.width().max(1) as f64;
    let sh = src_work.height().max(1) as f64;
    let dw = dst_work.width().max(1) as f64;
    let dh = dst_work.height().max(1) as f64;

    let rel_x = ((current_visible.left - src_work.left) as f64 / sw).clamp(0.0, 1.0);
    let rel_y = ((current_visible.top - src_work.top) as f64 / sh).clamp(0.0, 1.0);
    let rel_w = (current_visible.width().max(1) as f64 / sw).clamp(0.1, 1.0);
    let rel_h = (current_visible.height().max(1) as f64 / sh).clamp(0.1, 1.0);

    let new_w = (rel_w * dw)
        .round()
        .clamp(MIN_WINDOW_W.min(dst_work.width()) as f64, dw) as i32;
    let new_h = (rel_h * dh)
        .round()
        .clamp(MIN_WINDOW_H.min(dst_work.height()) as f64, dh) as i32;

    let max_x = (dst_work.right - new_w).max(dst_work.left);
    let max_y = (dst_work.bottom - new_h).max(dst_work.top);
    let new_x = (dst_work.left + (rel_x * dw).round() as i32).clamp(dst_work.left, max_x);
    let new_y = (dst_work.top + (rel_y * dh).round() as i32).clamp(dst_work.top, max_y);

    PixelRect::from_xywh(new_x, new_y, new_w, new_h)
}

/// Whether `hwnd` is a valid, visible, manageable top-level window.
pub fn is_manageable_window(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let h = HWND(hwnd as *mut _);
    unsafe {
        IsWindow(Some(h)).as_bool()
            && IsWindowVisible(h).as_bool()
            && super::win_ops::is_valid_target_window(hwnd)
    }
}

/// Apply `layout` to the previously active foreground window captured before Spotlight opened
/// (falling back to the top-most eligible non-shell application window if needed).
pub fn apply_layout_to_previous(layout: WindowLayout) -> Result<String, String> {
    let target = super::previous_foreground_hwnd()
        .filter(|&h| is_manageable_window(h))
        .or_else(|| {
            super::win_ops::list_open_windows()
                .into_iter()
                .find(|w| !w.is_minimized && is_manageable_window(w.hwnd))
                .map(|w| w.hwnd)
        })
        .ok_or_else(|| "No active application window to manage".to_string())?;
    apply_layout(target, layout)
}

/// Apply `layout` to a specific `target_hwnd`.
pub fn apply_layout(target_hwnd: isize, layout: WindowLayout) -> Result<String, String> {
    if target_hwnd == 0 {
        return Err("No target window".to_string());
    }
    let hwnd = HWND(target_hwnd as *mut _);
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return Err("Target window is no longer open".to_string());
        }
        if !IsWindowVisible(hwnd).as_bool() && !matches!(layout, WindowLayout::Restore) {
            return Err("Target window is not visible".to_string());
        }

        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        if !allows_layout(layout, style) {
            return Err("This window can’t be resized.".to_string());
        }
        match layout {
            WindowLayout::Minimize => {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
                return Ok(layout.toast_label().to_string());
            }
            WindowLayout::Close => {
                PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0))
                    .map_err(|e| format!("Failed to close window: {e}"))?;
                return Ok(layout.toast_label().to_string());
            }
            WindowLayout::Maximize => {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = ShowWindow(hwnd, SW_MAXIMIZE);
                return Ok(layout.toast_label().to_string());
            }
            WindowLayout::Restore => {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                return Ok(layout.toast_label().to_string());
            }
            WindowLayout::NextDisplay | WindowLayout::PreviousDisplay => {
                let forward = matches!(layout, WindowLayout::NextDisplay);
                return move_to_adjacent_display(hwnd, forward)
                    .map(|()| layout.toast_label().to_string());
            }
            _ => {}
        }

        // The restore bounds can be on a different monitor.
        let work =
            monitor_work_area(hwnd).ok_or_else(|| "Could not query monitor info".to_string())?;
        if IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }

        let (current_visible, margins) = read_window_visible_and_margins(hwnd)?;
        if layout == WindowLayout::Center && style & WS_THICKFRAME.0 == 0 {
            let frame = centered(work, current_visible.width(), current_visible.height());
            let outer = expand_for_dwm_margins(frame, margins);
            SetWindowPos(
                hwnd,
                None,
                outer.left,
                outer.top,
                0,
                0,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOSIZE,
            )
            .map_err(|e| format!("Failed to center window: {e}"))?;
            return Ok(layout.toast_label().to_string());
        }
        let Some(target_visible) = compute_layout_rect(layout, work, current_visible) else {
            return Err("Unsupported layout".to_string());
        };
        let target_outer = expand_for_dwm_margins(target_visible, margins);
        apply_outer_rect(hwnd, target_outer)?;
        Ok(layout.toast_label().to_string())
    }
}

#[derive(Clone, Copy, Debug)]
struct MonitorEntry {
    hmon: isize,
    work: PixelRect,
}

unsafe fn enumerate_monitors() -> Vec<MonitorEntry> {
    unsafe extern "system" fn callback(
        hmon: HMONITOR,
        _hdc: HDC,
        _clip: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let out = unsafe { &mut *(lparam.0 as *mut Vec<MonitorEntry>) };
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(hmon, &mut mi).as_bool() } {
            out.push(MonitorEntry {
                hmon: hmon.0 as isize,
                work: PixelRect::from_win32(mi.rcWork),
            });
        }
        BOOL(1)
    }

    let mut monitors: Vec<MonitorEntry> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(callback),
            LPARAM((&mut monitors as *mut Vec<MonitorEntry>) as isize),
        );
    }
    monitors.sort_by_key(|m| (m.work.left, m.work.top));
    monitors
}

unsafe fn move_to_adjacent_display(hwnd: HWND, forward: bool) -> Result<(), String> {
    let monitors = unsafe { enumerate_monitors() };
    if monitors.len() < 2 {
        return Err("Only one display connected".to_string());
    }

    let was_maximized = unsafe { IsZoomed(hwnd).as_bool() };
    if unsafe { IsIconic(hwnd).as_bool() } || was_maximized {
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
    }

    let cur_hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) }.0 as isize;
    let cur_idx = monitors
        .iter()
        .position(|m| m.hmon == cur_hmon)
        .unwrap_or(0);
    let next_idx = if forward {
        (cur_idx + 1) % monitors.len()
    } else {
        (cur_idx + monitors.len() - 1) % monitors.len()
    };

    let src_work = monitors[cur_idx].work;
    let dst_work = monitors[next_idx].work;

    let (current_visible, margins) = unsafe { read_window_visible_and_margins(hwnd)? };
    let target_visible = compute_move_display_rect(current_visible, src_work, dst_work);
    let target_outer = expand_for_dwm_margins(target_visible, margins);
    unsafe {
        apply_outer_rect(hwnd, target_outer)?;
        // Re-apply once with updated DWM margins in case target monitor has a different DPI scale.
        if let Ok((_, new_margins)) = read_window_visible_and_margins(hwnd) {
            let refined = expand_for_dwm_margins(target_visible, new_margins);
            let _ = apply_outer_rect(hwnd, refined);
        }
        if was_maximized {
            let _ = ShowWindow(hwnd, SW_MAXIMIZE);
        }
    }
    Ok(())
}

unsafe fn monitor_work_area(hwnd: HWND) -> Option<PixelRect> {
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(hmon, &mut mi).as_bool() } {
        Some(PixelRect::from_win32(mi.rcWork))
    } else {
        None
    }
}

unsafe fn read_window_visible_and_margins(hwnd: HWND) -> Result<(PixelRect, FrameMargins), String> {
    let mut wr = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut wr) }
        .map_err(|e| format!("Failed to read window bounds: {e}"))?;
    let window_rect = PixelRect::from_win32(wr);

    let mut ext = RECT::default();
    let dwm_ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut ext as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
        .is_ok()
    };

    if dwm_ok {
        let extended = PixelRect::from_win32(ext);
        let margins = FrameMargins::from_rects(window_rect, extended);
        Ok((extended, margins))
    } else {
        Ok((window_rect, FrameMargins::default()))
    }
}

unsafe fn apply_outer_rect(hwnd: HWND, rect: PixelRect) -> Result<(), String> {
    unsafe {
        SetWindowPos(
            hwnd,
            None,
            rect.left,
            rect.top,
            rect.width().max(64),
            rect.height().max(64),
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        )
        .map_err(|e| format!("Failed to position window: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: PixelRect = PixelRect::new(0, 40, 1920, 1080); // 1920x1040 work area (40px top bar)
    const CUR: PixelRect = PixelRect::from_xywh(200, 150, 900, 600);

    #[test]
    fn halves_tile_work_area_pixel_perfectly() {
        let left = compute_layout_rect(WindowLayout::LeftHalf, WORK, CUR).unwrap();
        let right = compute_layout_rect(WindowLayout::RightHalf, WORK, CUR).unwrap();
        assert_eq!(left, PixelRect::new(0, 40, 960, 1080));
        assert_eq!(right, PixelRect::new(960, 40, 1920, 1080));
        assert_eq!(left.right, right.left);

        let top = compute_layout_rect(WindowLayout::TopHalf, WORK, CUR).unwrap();
        let bottom = compute_layout_rect(WindowLayout::BottomHalf, WORK, CUR).unwrap();
        assert_eq!(top, PixelRect::new(0, 40, 1920, 560));
        assert_eq!(bottom, PixelRect::new(0, 560, 1920, 1080));
        assert_eq!(top.bottom, bottom.top);
    }

    #[test]
    fn command_center_uses_the_targets_work_area_and_invisible_borders() {
        let margins = FrameMargins {
            left: 7,
            top: 1,
            right: 8,
            bottom: 6,
        };
        for (x, y) in [(-1921, -240), (0, 40), (2560, 300)] {
            let work = PixelRect::from_xywh(x, y, 1921, 1040);
            let outer = |layout| {
                let frame = compute_layout_rect(layout, work, CUR).unwrap();
                expand_for_dwm_margins(frame, margins)
            };
            assert_eq!(
                outer(WindowLayout::LeftHalf),
                PixelRect::new(x - 7, y - 1, x + 968, y + 1046)
            );
            assert_eq!(
                outer(WindowLayout::RightHalf),
                PixelRect::new(x + 953, y - 1, x + 1929, y + 1046)
            );
            assert_eq!(
                outer(WindowLayout::Maximize),
                PixelRect::new(x - 7, y - 1, x + 1929, y + 1046)
            );
            assert_eq!(
                outer(WindowLayout::Center),
                PixelRect::new(x + 503, y + 219, x + 1418, y + 826)
            );
        }
    }

    #[test]
    fn fixed_windows_can_move_without_resizing() {
        for layout in [
            WindowLayout::LeftHalf,
            WindowLayout::RightHalf,
            WindowLayout::Maximize,
        ] {
            assert!(!allows_layout(layout, 0));
            assert!(allows_layout(layout, WS_THICKFRAME.0 | WS_MAXIMIZEBOX.0));
        }
        assert!(allows_layout(WindowLayout::Center, 0));
        assert_eq!(
            centered(WORK, 180, 90),
            PixelRect::from_xywh(870, 515, 180, 90)
        );
    }

    #[test]
    fn quarters_tile_work_area_without_gaps_or_overlap() {
        let tl = compute_layout_rect(WindowLayout::TopLeft, WORK, CUR).unwrap();
        let tr = compute_layout_rect(WindowLayout::TopRight, WORK, CUR).unwrap();
        let bl = compute_layout_rect(WindowLayout::BottomLeft, WORK, CUR).unwrap();
        let br = compute_layout_rect(WindowLayout::BottomRight, WORK, CUR).unwrap();

        assert_eq!(tl, PixelRect::new(0, 40, 960, 560));
        assert_eq!(tr, PixelRect::new(960, 40, 1920, 560));
        assert_eq!(bl, PixelRect::new(0, 560, 960, 1080));
        assert_eq!(br, PixelRect::new(960, 560, 1920, 1080));
    }

    #[test]
    fn thirds_and_two_thirds_cover_full_width() {
        let t1 = compute_layout_rect(WindowLayout::FirstThird, WORK, CUR).unwrap();
        let t2 = compute_layout_rect(WindowLayout::CenterThird, WORK, CUR).unwrap();
        let t3 = compute_layout_rect(WindowLayout::LastThird, WORK, CUR).unwrap();
        assert_eq!(t1.left, 0);
        assert_eq!(t1.right, t2.left);
        assert_eq!(t2.right, t3.left);
        assert_eq!(t3.right, 1920);

        let f23 = compute_layout_rect(WindowLayout::FirstTwoThirds, WORK, CUR).unwrap();
        let l23 = compute_layout_rect(WindowLayout::LastTwoThirds, WORK, CUR).unwrap();
        assert_eq!(f23, PixelRect::new(0, 40, 1280, 1080));
        assert_eq!(l23, PixelRect::new(640, 40, 1920, 1080));
    }

    #[test]
    fn sizing_and_center_respect_bounds_and_min_size() {
        let centered = compute_layout_rect(WindowLayout::Center, WORK, CUR).unwrap();
        assert_eq!(centered.width(), CUR.width());
        assert_eq!(centered.height(), CUR.height());
        assert_eq!(centered.left, (1920 - 900) / 2);
        assert_eq!(centered.top, 40 + (1040 - 600) / 2);

        let almost = compute_layout_rect(WindowLayout::AlmostMaximize, WORK, CUR).unwrap();
        assert!((almost.width() as f64 / 1920.0 - 0.86).abs() < 0.01);
        assert!((almost.height() as f64 / 1040.0 - 0.86).abs() < 0.01);

        let larger = compute_layout_rect(WindowLayout::MakeLarger, WORK, CUR).unwrap();
        assert!(larger.width() > CUR.width());
        assert!(larger.height() > CUR.height());
        assert!(larger.left >= WORK.left && larger.right <= WORK.right);

        let tiny = PixelRect::from_xywh(100, 100, 340, 240);
        let smaller = compute_layout_rect(WindowLayout::MakeSmaller, WORK, tiny).unwrap();
        assert!(smaller.width() >= MIN_WINDOW_W);
        assert!(smaller.height() >= MIN_WINDOW_H);
    }

    #[test]
    fn dwm_margins_expand_outer_rect_accurately() {
        let win_rect = PixelRect::new(93, 100, 1007, 707);
        let ext_rect = PixelRect::new(100, 100, 1000, 700);
        let margins = FrameMargins::from_rects(win_rect, ext_rect);
        assert_eq!(
            margins,
            FrameMargins {
                left: 7,
                top: 0,
                right: 7,
                bottom: 7
            }
        );

        let left_half = compute_layout_rect(WindowLayout::LeftHalf, WORK, CUR).unwrap();
        let outer = expand_for_dwm_margins(left_half, margins);
        assert_eq!(outer, PixelRect::new(-7, 40, 967, 1087));
    }

    #[test]
    fn move_display_preserves_relative_position_and_scale() {
        let src = PixelRect::new(0, 0, 1920, 1080);
        let dst = PixelRect::new(1920, 0, 1920 + 2560, 1440);
        // Right half on 1080p monitor -> right half on 1440p monitor!
        let cur = PixelRect::new(960, 0, 1920, 1080);
        let moved = compute_move_display_rect(cur, src, dst);
        assert_eq!(moved, PixelRect::new(1920 + 1280, 0, 1920 + 2560, 1440));
    }

    #[test]
    fn move_display_clamps_oversized_window_into_smaller_monitor() {
        let src = PixelRect::new(0, 0, 3840, 2160);
        let dst = PixelRect::new(3840, 0, 3840 + 1280, 720);
        let cur = PixelRect::new(3000, 1500, 3840, 2160);
        let moved = compute_move_display_rect(cur, src, dst);
        assert!(moved.left >= dst.left);
        assert!(moved.top >= dst.top);
        assert!(moved.right <= dst.right);
        assert!(moved.bottom <= dst.bottom);
        assert!(moved.width() >= MIN_WINDOW_W);
        assert!(moved.height() >= MIN_WINDOW_H);
    }

    #[test]
    fn all_layouts_have_unique_ids() {
        let mut ids = std::collections::HashSet::new();
        for layout in WindowLayout::ALL {
            assert!(ids.insert(layout.id()), "duplicate id {}", layout.id());
            assert!(!layout.title().is_empty());
            assert!(!layout.subtitle().is_empty());
            assert!(!layout.toast_label().is_empty());
        }
    }
}
