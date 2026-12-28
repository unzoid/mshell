use windows::Win32::{
    Foundation::{CloseHandle, ERROR_NO_MORE_FILES},
    System::Diagnostics::ToolHelp::*,
};

/// Fail closed if the process list can't be read.
pub fn game_running() -> bool {
    unsafe {
        let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return true;
        };
        let mut item = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut result = Process32FirstW(list, &mut item);
        while result.is_ok() {
            if item
                .szExeFile
                .iter()
                .zip(b"VALORANT")
                .all(|(&c, b)| c == *b as u16 || c == b.to_ascii_lowercase() as u16)
            {
                break;
            }
            result = Process32NextW(list, &mut item);
        }
        let _ = CloseHandle(list);
        !result.is_err_and(|e| e.code() == ERROR_NO_MORE_FILES.to_hresult())
    }
}
