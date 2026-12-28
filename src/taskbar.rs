//! The taskbar of Windows goes out of the way while the Dock takes its place.
use crate::{dock::process_exe, guard::Guard};
use std::{io, time::Duration};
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
    use std::{io, path::PathBuf};

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Note {
        /// The taskbar was always there before.
        pub stayed: bool,
        /// The process that hid it last.
        pub owner: u32,
    }

    fn file() -> io::Result<PathBuf> {
        let folder = std::env::var_os("LOCALAPPDATA").ok_or(io::ErrorKind::NotFound)?;
        Ok(PathBuf::from(folder)
            .join("Glass Shell")
            .join("taskbar.txt"))
    }

    pub fn read() -> Option<Note> {
        let text = std::fs::read_to_string(file().ok()?).ok()?;
        let mut words = text.split_whitespace();
        let stayed = match words.next()? {
            "stayed" => true,
            "hid" => false,
            _ => return None,
        };
        let owner = words.next().and_then(|own| own.parse().ok()).unwrap_or(0);
        Some(Note { stayed, owner })
    }

    pub fn write(stayed: bool) -> io::Result<()> {
        let file = file()?;
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let owner = std::process::id();
        let new = file.with_extension(format!("{owner}.txt"));
        let word = if stayed { "stayed" } else { "hid" };
        std::fs::write(&new, format!("{word} {owner}"))?;
        std::fs::rename(new, file)
    }

    pub fn forget() {
        if let Ok(file) = file() {
            let _ = std::fs::remove_file(file);
        }
    }
}

/// Returns whether the taskbar is as it was. While Explorer starts again there is none.
fn show(stayed: bool) -> bool {
    let Some(main) = main() else { return false };
    if stayed && is_hiding_itself() {
        hide_itself(false);
    }
    for own in all() {
        unsafe {
            let _ = ShowWindowAsync(own, SW_SHOWNA);
        }
    }
    let shown = || unsafe { IsWindowVisible(main) }.as_bool() && !(stayed && is_hiding_itself());
    let done = (0..20).any(|_| {
        shown() || {
            std::thread::sleep(Duration::from_millis(10));
            false
        }
    });
    if done {
        note::forget();
    }
    done
}

/// The upper edge of a taskbar that is at the bottom of the main screen and stays there.
pub fn top() -> Option<i32> {
    let own = main().filter(|own| unsafe { IsWindowVisible(*own).as_bool() })?;
    let mut at = RECT::default();
    unsafe { GetWindowRect(own, &mut at).ok()? };
    let wide = at.right - at.left > at.bottom - at.top;
    (wide && at.top > 0 && !is_hiding_itself()).then_some(at.top)
}

/// Undoes what a process did that ended without doing so itself. Returns whether nothing of that
/// is left.
pub fn bring_back(process: u32) -> bool {
    let own = note::read().filter(|own| own.owner == process);
    own.is_none_or(|own| show(own.stayed))
}

/// As long as this is kept, the taskbar of Windows is not there.
pub struct Hidden {
    /// It was always there before.
    stayed: bool,
}

impl Hidden {
    /// Nothing is hidden before somebody waits to bring it back, and knows how it was.
    pub fn new(_: &Guard) -> io::Result<Self> {
        // What was noted is from before somebody hid it, which never was undone.
        let stayed = note::read().map_or_else(|| !is_hiding_itself(), |own| own.stayed);
        note::write(stayed)?;
        let own = Self { stayed };
        own.keep();
        Ok(own)
    }

    /// Explorer shows it again now and then, and makes a new one when it is started again. So does
    /// another one of us that ends.
    pub fn keep(&self) {
        let mut seen = all();
        seen.retain(|own| unsafe { IsWindowVisible(*own).as_bool() });
        if seen.is_empty() || note::write(self.stayed).is_err() {
            return;
        }
        if self.stayed && !is_hiding_itself() {
            hide_itself(true);
        }
        for own in seen {
            unsafe {
                let _ = ShowWindowAsync(own, SW_HIDE);
            }
        }
    }
}

/// If the taskbar can't be shown now, the note stays for the [`Guard`].
impl Drop for Hidden {
    fn drop(&mut self) {
        // Another one of us may have hidden it after this one did.
        if note::read().is_none_or(|own| own.owner == std::process::id()) {
            show(self.stayed);
        }
    }
}
