//! The icon that is dragged out of the Dock, in a small window that follows the pointer.
use crate::{backdrop::CaptureRect, composition::Display, overlay};
use anyhow::Result;
use tiny_skia::Pixmap;
use windows::{
    Win32::{
        Foundation::HWND,
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SW_SHOWNA, SWP_NOACTIVATE, ShowWindow, WS_EX_LAYERED,
            WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
            WS_EX_TRANSPARENT, WS_POPUP,
        },
    },
    core::{PCWSTR, w},
};

pub struct Carried {
    hwnd: HWND,
    side: u32,
    _display: Display,
}

impl Carried {
    pub fn new(art: &Pixmap, owner: HWND) -> Result<Self> {
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE
                    | WS_EX_NOREDIRECTIONBITMAP
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                w!("Static"),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                Some(owner),
                None,
                Some(GetModuleHandleW(None)?.into()),
                None,
            )?
        };
        let side = art.width();
        let own = Display::new(hwnd).and_then(|display| {
            display.size(side as i32, side as i32)?;
            display.layer(0, 0, art, None)?;
            Ok(display)
        });
        match own {
            Ok(display) => Ok(Self {
                hwnd,
                side,
                _display: display,
            }),
            Err(error) => {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                Err(error.into())
            }
        }
    }

    /// Its middle goes there.
    pub fn follow(&self, x: i32, y: i32) {
        let half = (self.side / 2) as i32;
        let place = CaptureRect {
            x: x - half,
            y: y - half,
            w: self.side,
            h: self.side,
        };
        let _ = overlay::put(self.hwnd, None, place, SWP_NOACTIVATE);
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNA);
        }
    }
}

impl Drop for Carried {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
