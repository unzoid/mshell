//! Live pictures of minimised windows. Windows draws them itself, into a window that lies right
//! behind that of the Dock, which has holes where they are seen. So the Dock never holds a copy.
use crate::{backdrop::CaptureRect, overlay};
use anyhow::Result;
use std::{cell::Cell, collections::HashMap};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Dwm::{
            DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_VISIBLE,
            DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail,
            DwmUpdateThumbnailProperties,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, LWA_ALPHA, RegisterClassW,
            SWP_NOACTIVATE, SetLayeredWindowAttributes, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
            WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
            WS_POPUP,
        },
    },
    core::{PCWSTR, w},
};

const CLASS: PCWSTR = w!("GlassShell.DockWindows");

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

struct Thumb {
    id: isize,
    size: (f64, f64),
    /// Where it is, and how much of it is seen.
    laid: Cell<(RECT, u8)>,
}

impl Drop for Thumb {
    fn drop(&mut self) {
        let _ = unsafe { DwmUnregisterThumbnail(self.id) };
    }
}

pub struct Thumbs {
    hwnd: HWND,
    all: HashMap<isize, Thumb>,
}

impl Thumbs {
    pub fn new() -> Result<Self> {
        let hwnd = unsafe {
            let instance = GetModuleHandleW(None)?.into();
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance,
                lpszClassName: CLASS,
                ..Default::default()
            });
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE
                    | WS_EX_NOREDIRECTIONBITMAP
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                CLASS,
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )?;
            SetLayeredWindowAttributes(hwnd, Default::default(), 255, LWA_ALPHA)?;
            hwnd
        };
        Ok(Self {
            hwnd,
            all: HashMap::new(),
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn put(&self, place: CaptureRect) -> Result<()> {
        overlay::put(self.hwnd, None, place, SWP_NOACTIVATE)
    }

    /// How large a window is, if there is a picture of it.
    pub fn size(&mut self, window: isize) -> Option<(f64, f64)> {
        if let Some(own) = self.all.get(&window) {
            return Some(own.size);
        }
        let (id, size) = unsafe {
            let id = DwmRegisterThumbnail(self.hwnd, HWND(window as *mut _)).ok()?;
            (id, DwmQueryThumbnailSourceSize(id))
        };
        // It is let go of again below if there is nothing to see.
        let mut own = Thumb {
            id,
            size: (0., 0.),
            laid: Cell::default(),
        };
        let size = size.ok().filter(|own| own.cx > 0 && own.cy > 0)?;
        own.size = (size.cx.into(), size.cy.into());
        let size = own.size;
        self.all.insert(window, own);
        Some(size)
    }

    /// Lets go of all others.
    pub fn keep(&mut self, windows: &[isize]) {
        self.all.retain(|own, _| windows.contains(own));
    }

    /// Lays a picture where the Dock has its hole, in pixels of the window.
    pub fn lay(&self, window: isize, hole: RECT, seen: u8) {
        let Some(own) = self.all.get(&window) else {
            return;
        };
        if own.laid.replace((hole, seen)) == (hole, seen) {
            return;
        }
        let new = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
            rcDestination: hole,
            opacity: seen,
            fVisible: (seen > 0).into(),
            ..Default::default()
        };
        let _ = unsafe { DwmUpdateThumbnailProperties(own.id, &new) };
    }
}

impl Drop for Thumbs {
    fn drop(&mut self) {
        self.all.clear();
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
