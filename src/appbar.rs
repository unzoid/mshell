//! Optional Explorer appbar registration. Only the strip reserves work area.
//! The drop-down is always allowed to overlap applications.
use anyhow::{Result, ensure};
use windows::Win32::{
    Foundation::*,
    UI::{Shell::*, WindowsAndMessaging::*},
};

// Keep Explorer's callbacks outside the block reserved for shell commands.
pub(crate) const NOTIFY: u32 = WM_APP + 0x100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
}

pub struct Reservation {
    hwnd: HWND,
    edge: Edge,
    bounds: Option<RECT>,
}

fn data(hwnd: HWND) -> APPBARDATA {
    APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uCallbackMessage: NOTIFY,
        uEdge: ABE_TOP,
        ..Default::default()
    }
}

impl Reservation {
    pub fn register(hwnd: HWND, edge: Edge) -> Result<Self> {
        unsafe {
            ensure!(
                SHAppBarMessage(ABM_NEW, &mut data(hwnd)) != 0,
                "Explorer could not register the menu bar"
            );
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 1);
        }
        Ok(Self {
            hwnd,
            edge,
            bounds: None,
        })
    }

    pub fn place(&mut self, height: i32) -> Result<RECT> {
        let mut d = data(self.hwnd);
        unsafe {
            d.rc.right = GetSystemMetrics(SM_CXSCREEN);
            d.rc.bottom = height;
            if self.edge == Edge::Bottom {
                d.uEdge = ABE_BOTTOM;
                d.rc.bottom = GetSystemMetrics(SM_CYSCREEN);
                d.rc.top = d.rc.bottom - height;
            }
            ensure!(
                SHAppBarMessage(ABM_QUERYPOS, &mut d) != 0,
                "appbar query failed"
            );
            match self.edge {
                Edge::Top => d.rc.bottom = d.rc.top + height,
                Edge::Bottom => d.rc.top = d.rc.bottom - height,
            }
            if self.bounds != Some(d.rc) {
                ensure!(
                    SHAppBarMessage(ABM_SETPOS, &mut d) != 0,
                    "appbar reservation failed"
                );
                self.bounds = Some(d.rc);
            }
        }
        Ok(d.rc)
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            SHAppBarMessage(ABM_REMOVE, &mut data(self.hwnd));
        }
    }
}

pub fn notify(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, resize: u32) {
    unsafe {
        if GetWindowLongPtrW(hwnd, GWLP_USERDATA) == 0 {
            return;
        }
        match msg {
            WM_ACTIVATE => {
                SHAppBarMessage(ABM_ACTIVATE, &mut data(hwnd));
            }
            WM_WINDOWPOSCHANGED => {
                SHAppBarMessage(ABM_WINDOWPOSCHANGED, &mut data(hwnd));
            }
            NOTIFY => match w.0 as u32 {
                ABN_POSCHANGED => {
                    let _ = PostMessageW(Some(hwnd), resize, WPARAM(0), LPARAM(0));
                }
                ABN_FULLSCREENAPP => {
                    let order = if l.0 != 0 { HWND_BOTTOM } else { HWND_TOPMOST };
                    let _ = SetWindowPos(
                        hwnd,
                        Some(order),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                    );
                }
                ABN_WINDOWARRANGE => {
                    let _ = ShowWindow(hwnd, if l.0 != 0 { SW_HIDE } else { SW_SHOWNOACTIVATE });
                }
                _ => {}
            },
            _ => {}
        }
    }
}
