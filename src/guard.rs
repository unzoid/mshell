//! A second process of ours waits for the end of the first one. However that ends, Windows gets
//! back what the Dock took the place of.
use crate::taskbar;
use std::{
    os::windows::process::CommandExt as _,
    process::{Child, Command},
};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, DETACHED_PROCESS, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE,
    WaitForSingleObject,
};

pub struct Guard(Child);

impl Guard {
    pub fn new() -> std::io::Result<Self> {
        Command::new(std::env::current_exe()?)
            .arg("--guard")
            .arg(std::process::id().to_string())
            .creation_flags((DETACHED_PROCESS | CREATE_NO_WINDOW).0)
            .spawn()
            .map(Self)
    }
}

/// By then everything was given back already.
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What the second process does.
pub fn wait(process: u32) {
    unsafe {
        if let Ok(own) = OpenProcess(PROCESS_SYNCHRONIZE, false, process) {
            WaitForSingleObject(own, INFINITE);
        }
    }
    taskbar::bring_back();
    genie::animate_all();
}
