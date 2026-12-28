//! Small Win32 helpers shared by the app code: text, COM, processes and version information.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{CloseHandle, HWND, MAX_PATH, PROPERTYKEY};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowThreadProcessId};
use windows::core::{GUID, PCWSTR, PWSTR};

/// `PKEY_AppUserModel_ID` (`{9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3}, 5`).
pub(crate) const PKEY_APP_USER_MODEL_ID: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
    pid: 5,
};

pub(crate) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Text up to the first zero unit.
pub(crate) fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&u| u == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Keeps COM alive on the calling thread while it is held.
pub(crate) struct Com {
    uninit: bool,
}

impl Com {
    /// S_OK and S_FALSE both need CoUninitialize. RPC_E_CHANGED_MODE means the thread already runs
    /// in another apartment and must be left alone.
    pub(crate) fn init() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self { uninit: hr.is_ok() }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.uninit {
            unsafe { CoUninitialize() };
        }
    }
}

/// The program behind a process, if it can be read.
pub(crate) fn process_exe(pid: u32) -> Option<PathBuf> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; MAX_PATH as usize * 4];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        (ok && len > 0).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
    }
}

/// The app user model id the process carries. Packaged apps always have one; other programs only
/// when they set it themselves.
pub(crate) fn process_aumid(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let status = GetApplicationUserModelId(handle, &mut len, Some(PWSTR(buf.as_mut_ptr())));
        let _ = CloseHandle(handle);
        if status.0 != 0 {
            return None;
        }
        let text = from_wide(&buf);
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    }
}

pub(crate) fn window_class(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

pub(crate) fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

/// The description of a program from its version information, as Explorer shows it.
pub(crate) fn file_description(exe: &Path) -> Option<String> {
    let path = wide(&exe.to_string_lossy());
    unsafe {
        let mut handle = 0u32;
        let size = GetFileVersionInfoSizeW(PCWSTR(path.as_ptr()), Some(&mut handle));
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(
            PCWSTR(path.as_ptr()),
            Some(0),
            size,
            data.as_mut_ptr().cast(),
        )
        .ok()?;

        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        let translations = wide(r"\VarFileInfo\Translation");
        if !VerQueryValueW(
            data.as_ptr().cast(),
            PCWSTR(translations.as_ptr()),
            &mut ptr,
            &mut len,
        )
        .as_bool()
            || len < 4
            || ptr.is_null()
        {
            return None;
        }
        let pair = ptr as *const u16;
        let (lang, codepage) = (*pair, *pair.add(1));
        let query = wide(&format!(
            r"\StringFileInfo\{lang:04x}{codepage:04x}\FileDescription"
        ));
        if !VerQueryValueW(
            data.as_ptr().cast(),
            PCWSTR(query.as_ptr()),
            &mut ptr,
            &mut len,
        )
        .as_bool()
            || ptr.is_null()
            || len == 0
        {
            return None;
        }
        let units = std::slice::from_raw_parts(ptr as *const u16, len as usize);
        let text = from_wide(units);
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    }
}

/// Replaces `%VAR%` in a path the way the shell does for shortcut targets.
pub(crate) fn expand_env(text: &str) -> String {
    if !text.contains('%') {
        return text.to_string();
    }
    let source = wide(text);
    let mut buf = vec![0u16; 512];
    let needed = unsafe { ExpandEnvironmentStringsW(PCWSTR(source.as_ptr()), Some(&mut buf)) };
    if needed as usize > buf.len() {
        buf.resize(needed as usize, 0);
        unsafe { ExpandEnvironmentStringsW(PCWSTR(source.as_ptr()), Some(&mut buf)) };
    }
    if needed == 0 {
        return text.to_string();
    }
    from_wide(&buf)
}

/// A path in a form that compares equal for the same file: resolved where possible, in lower case.
pub(crate) fn norm_path(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = resolved.to_string_lossy().replace('/', "\\");
    text.trim_start_matches(r"\\?\").to_ascii_lowercase()
}

pub(crate) fn is_exe(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
}

/// Whether the app key is a program path rather than an app user model id.
pub(crate) fn is_path_key(key: &str) -> bool {
    key.contains('\\') || key.contains('/')
}

#[cfg(test)]
mod tests {
    use super::is_path_key;

    #[test]
    fn tells_paths_from_app_ids() {
        assert!(is_path_key(r"c:\windows\explorer.exe"));
        assert!(!is_path_key("helium.xewnb4qjrgg232sxv4zfolqymq"));
        assert!(!is_path_key("com.discord.libdiscord"));
    }
}
