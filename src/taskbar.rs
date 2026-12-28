//! The taskbar of Windows goes out of the way while the Dock takes its place.
use crate::{dock::process_exe, guard::Guard};
use std::path::PathBuf;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT},
        UI::{
            Shell::{ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage},
            WindowsAndMessaging::{
                FindWindowExW, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible, SW_HIDE,
                SW_SHOWNA, ShowWindowAsync,
            },
        },
    },
    core::{PCWSTR, w},
};

/// Other programs have windows of this class as well.
fn is_explorers(own: HWND) -> bool {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(own, Some(&mut process)) };
    process_exe(process).is_some_and(|own| {
        let name = own.file_name();
        name.is_some_and(|name| name.eq_ignore_ascii_case("explorer.exe"))
    })
}

fn of_class(class: PCWSTR) -> Vec<HWND> {
    let mut all = Vec::new();
    let mut last = None;
    while let Ok(own) = unsafe { FindWindowExW(None, last, class, PCWSTR::null()) } {
        all.push(own);
        last = Some(own);
    }
    all
}

/// The taskbar on the main screen.
fn main() -> Option<HWND> {
    of_class(w!("Shell_TrayWnd"))
        .into_iter()
        .find(|own| is_explorers(*own))
}

fn all() -> Vec<HWND> {
    let mut all: Vec<_> = main().into_iter().collect();
    all.extend(of_class(w!("Shell_SecondaryTrayWnd")));
    all
}

fn data() -> APPBARDATA {
    APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: main().unwrap_or_default(),
        ..Default::default()
    }
}

fn is_hiding_itself() -> bool {
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data()) as u32 & ABS_AUTOHIDE != 0 }
}

/// One that hides itself takes no room from the windows of other apps.
fn hide_itself(on: bool) {
    let mut data = data();
    data.lParam = LPARAM(if on { ABS_AUTOHIDE as isize } else { 0 });
    unsafe {
        SHAppBarMessage(ABM_SETSTATE, &mut data);
    }
}

/// How the taskbar was before is kept in a file, so a crash of everything at once doesn't lose it.
mod note {
    use super::PathBuf;

    fn file() -> Option<PathBuf> {
        let folder = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Glass Shell");
        Some(folder.join("taskbar.txt"))
    }

    pub fn read() -> Option<bool> {
        match std::fs::read_to_string(file()?).ok()?.trim() {
            "stayed" => Some(true),
            "hid" => Some(false),
            _ => None,
        }
    }

    pub fn write(stayed: bool) {
        if let Some(file) = file() {
            let _ = file.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(file, if stayed { "stayed" } else { "hid" });
        }
    }

    pub fn forget() {
        if let Some(file) = file() {
            let _ = std::fs::remove_file(file);
        }
    }
}

fn show(stayed: bool) {
    if stayed {
        hide_itself(false);
    }
    for own in all() {
        unsafe {
            let _ = ShowWindowAsync(own, SW_SHOWNA);
        }
    }
    note::forget();
}

/// The upper edge of a taskbar that is at the bottom of the main screen and stays there.
pub fn top() -> Option<i32> {
    let own = main().filter(|own| unsafe { IsWindowVisible(*own).as_bool() })?;
    let mut at = RECT::default();
    unsafe { GetWindowRect(own, &mut at).ok()? };
    let wide = at.right - at.left > at.bottom - at.top;
    (wide && at.top > 0 && !is_hiding_itself()).then_some(at.top)
}

/// Undoes what a process did that ended without doing so itself.
pub fn bring_back() {
    if let Some(stayed) = note::read() {
        show(stayed);
    }
}

/// As long as this is kept, the taskbar of Windows is not there.
pub struct Hidden {
    /// It was always there before.
    stayed: bool,
}

impl Hidden {
    /// Nothing is hidden before somebody waits to bring it back.
    pub fn new(_: &Guard) -> Self {
        // What was noted is from before somebody hid it, which never was undone.
        let stayed = note::read().unwrap_or_else(|| !is_hiding_itself());
        note::write(stayed);
        let own = Self { stayed };
        own.keep();
        own
    }

    /// Explorer shows it again now and then, and makes a new one when it is started again.
    pub fn keep(&self) {
        for own in all() {
            unsafe {
                if IsWindowVisible(own).as_bool() {
                    if self.stayed && !is_hiding_itself() {
                        hide_itself(true);
                    }
                    let _ = ShowWindowAsync(own, SW_HIDE);
                }
            }
        }
    }
}

impl Drop for Hidden {
    fn drop(&mut self) {
        show(self.stayed);
    }
}
