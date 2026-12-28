//! The taskbar of Windows goes out of the way while this one takes its place. A second process
//! waits for the end of this one, however it ends, and brings the taskbar back.
use crate::dock::process_exe;
use std::{
    os::windows::process::CommandExt as _,
    path::PathBuf,
    process::{Child, Command},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM},
        System::Threading::{
            CREATE_NO_WINDOW, DETACHED_PROCESS, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE,
            WaitForSingleObject,
        },
        UI::{
            Shell::{ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage},
            WindowsAndMessaging::{
                FindWindowExW, GetWindowThreadProcessId, IsWindowVisible, SW_HIDE, SW_SHOWNA,
                ShowWindowAsync,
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
    of_class(w!("Shell_TrayWnd")).into_iter().find(|own| is_explorers(*own))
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

/// As long as this is kept, the taskbar of Windows is not there.
pub struct Hidden {
    /// It was always there before.
    stayed: bool,
    guard: Child,
}

impl Hidden {
    pub fn new() -> std::io::Result<Self> {
        // What was noted is from before somebody hid it, which never was undone.
        let stayed = note::read().unwrap_or_else(|| !is_hiding_itself());
        note::write(stayed);
        // Nothing is hidden before somebody waits to bring it back.
        let guard = Command::new(std::env::current_exe()?)
            .arg("--guard")
            .arg(std::process::id().to_string())
            .arg(if stayed { "stayed" } else { "hid" })
            .creation_flags((DETACHED_PROCESS | CREATE_NO_WINDOW).0)
            .spawn()?;
        let own = Self { stayed, guard };
        own.keep();
        Ok(own)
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
        // It must not take the end of this process for a crash.
        let _ = self.guard.kill();
        let _ = self.guard.wait();
        show(self.stayed);
    }
}

/// What the second process does.
pub fn guard(process: u32, stayed: bool) {
    unsafe {
        if let Ok(own) = OpenProcess(PROCESS_SYNCHRONIZE, false, process) {
            WaitForSingleObject(own, INFINITE);
        }
    }
    show(stayed);
}
