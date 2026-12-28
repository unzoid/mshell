use crate::warp::Rect;
use anyhow::{Result, ensure};
use windows::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*},
    UI::WindowsAndMessaging::*,
};
use windows::core::BOOL;

pub fn animations() -> bool {
    let mut enabled = 0i32;
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut enabled).cast()),
            Default::default(),
        )
        .is_ok()
            && enabled != 0
    }
}

/// Lets Windows animate every window again, for a process that ended while it had some
/// [prepared](crate::Genie::prepare).
pub fn animate_all() {
    unsafe extern "system" fn each(hwnd: HWND, _: LPARAM) -> BOOL {
        if unsafe { IsWindowVisible(hwnd).as_bool() && GetWindowTextLengthW(hwnd) > 0 } {
            let _ = Source::get(hwnd).disable(false);
        }
        true.into()
    }
    if !crate::game_running() {
        unsafe {
            let _ = EnumWindows(Some(each), LPARAM(0));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Source {
    pub hwnd: HWND,
    pid: u32,
    thread: u32,
}
impl Source {
    pub fn get(hwnd: HWND) -> Self {
        let mut pid = 0;
        let thread = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        Self { hwnd, pid, thread }
    }
    pub fn alive(self) -> bool {
        self.thread != 0 && self == Self::get(self.hwnd)
    }
    pub fn disable(self, disabled: bool) -> Result<()> {
        ensure!(self.alive());
        let value = i32::from(disabled);
        unsafe {
            DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                (&raw const value).cast(),
                4,
            )?;
        }
        Ok(())
    }
    pub fn reveal(self, activate: bool) {
        if self.alive() {
            unsafe {
                let _ = ShowWindowAsync(
                    self.hwnd,
                    if activate {
                        SW_RESTORE
                    } else {
                        SW_SHOWNOACTIVATE
                    },
                );
                if activate {
                    let _ = SetForegroundWindow(self.hwnd);
                }
            }
        }
    }
}

pub struct Prepared {
    pub source: Source,
    pub insets: RECT,
}
impl Drop for Prepared {
    fn drop(&mut self) {
        let _ = self.source.disable(false);
    }
}
impl Prepared {
    pub fn new(source: Source) -> Result<Self> {
        // WINDOWPLACEMENT includes the invisible resizing border. The thumbnail doesn't.
        let mut outer = RECT::default();
        let mut visible = RECT::default();
        let h = source.hwnd;
        let mut insets = RECT::default();
        unsafe {
            if !IsIconic(h).as_bool()
                && !IsZoomed(h).as_bool()
                && GetWindowRect(h, &mut outer).is_ok()
                && DwmGetWindowAttribute(
                    h,
                    DWMWA_EXTENDED_FRAME_BOUNDS,
                    (&raw mut visible).cast(),
                    size_of::<RECT>() as u32,
                )
                .is_ok()
                && visible.right > visible.left
                && visible.bottom > visible.top
            {
                insets = RECT {
                    left: visible.left - outer.left,
                    top: visible.top - outer.top,
                    right: visible.right - outer.right,
                    bottom: visible.bottom - outer.bottom,
                };
            }
        }
        source.disable(true)?;
        Ok(Self { source, insets })
    }
}
pub fn placement(h: HWND, insets: RECT) -> Result<RECT> {
    unsafe {
        let mut p = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        GetWindowPlacement(h, &mut p)?;
        let monitor = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
        let mut m = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(monitor, &mut m).ok()?;
        let tool = GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
        let mut normal = p.rcNormalPosition;
        normal.left += insets.left;
        normal.right += insets.right;
        normal.top += insets.top;
        normal.bottom += insets.bottom;
        Ok(screen(
            normal,
            m.rcMonitor,
            m.rcWork,
            tool,
            p.flags.contains(WPF_RESTORETOMAXIMIZED) || p.showCmd == SW_SHOWMAXIMIZED.0 as u32,
        ))
    }
}
fn screen(mut r: RECT, monitor: RECT, work: RECT, tool: bool, max: bool) -> RECT {
    if max {
        return work;
    }
    if !tool {
        let dx = work.left - monitor.left;
        let dy = work.top - monitor.top;
        r.left += dx;
        r.right += dx;
        r.top += dy;
        r.bottom += dy;
    }
    r
}

pub fn local(r: RECT, bounds: RECT) -> Rect {
    Rect {
        left: (r.left - bounds.left) as _,
        top: (r.top - bounds.top) as _,
        right: (r.right - bounds.left) as _,
        bottom: (r.bottom - bounds.top) as _,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn placement_is_in_workspace_coordinates_except_for_tools() {
        let m = RECT {
            left: -1600,
            top: -900,
            right: 0,
            bottom: 0,
        };
        let work = RECT {
            left: -1540,
            top: -875,
            ..m
        };
        let r = RECT {
            left: -1500,
            top: -700,
            right: -400,
            bottom: -200,
        };
        assert_eq!(screen(r, m, work, true, false), r);
        assert_eq!(screen(r, m, work, false, true), work);
        assert_eq!(
            screen(r, m, work, false, false),
            RECT {
                left: -1440,
                top: -675,
                right: -340,
                bottom: -175
            }
        );
    }
}
