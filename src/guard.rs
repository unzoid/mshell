//! A second process of ours waits for the end of the first one. However that ends, Windows gets
//! back what the Dock took the place of.
use crate::taskbar;
use std::{
    collections::HashSet,
    io::{self, BufRead as _, BufReader, Write as _},
    os::windows::process::CommandExt as _,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    time::Duration,
};
use windows::Win32::{
    Foundation::HWND,
    System::Threading::{CREATE_NO_WINDOW, DETACHED_PROCESS},
};

const READY: &str = "waits";
/// The second process says that it is there within this time, or it isn't trusted.
const PATIENCE: Duration = Duration::from_secs(5);

/// The second process also finishes what could not be given back at a normal end, and then ends too.
pub struct Guard {
    /// Windows closes this when we end, which is what the second process waits for.
    hears: ChildStdin,
}

impl Guard {
    pub fn new() -> io::Result<Self> {
        Self::start().map(|own| own.0)
    }

    fn start() -> io::Result<(Self, Child)> {
        #[cfg(not(test))]
        let how = ["--guard"];
        #[cfg(test)]
        let how = [
            "guard::tests::stands_in",
            "--exact",
            "--ignored",
            "--nocapture",
        ];
        let mut process = Command::new(std::env::current_exe()?)
            .args(how)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags((DETACHED_PROCESS | CREATE_NO_WINDOW).0)
            .spawn()?;
        let none = || io::Error::other("nobody waits to bring it back");
        let mut hears = process.stdin.take().ok_or_else(none)?;
        let says = process.stdout.take().ok_or_else(none)?;
        let (tell, told) = mpsc::channel();
        std::thread::spawn(move || {
            let mut lines = BufReader::new(says).lines().map_while(Result::ok);
            let _ = tell.send(lines.any(|line| line.ends_with(READY)));
        });
        if told.recv_timeout(PATIENCE) != Ok(true) {
            let _ = process.kill();
            return Err(none());
        }
        writeln!(hears, "process {}", std::process::id())?;
        Ok((Self { hears }, process))
    }

    /// Windows no longer animates this window, until we end.
    pub fn remember(&mut self, window: isize) -> io::Result<()> {
        writeln!(self.hears, "window {window}")
    }

    pub fn forget(&mut self, window: isize) {
        let _ = writeln!(self.hears, "forget {window}");
    }
}

/// What has to be given back, and by whom it was taken.
#[derive(Default)]
struct Taken {
    process: u32,
    windows: HashSet<isize>,
}

impl Taken {
    fn hear(&mut self, line: &str) {
        let Some((what, own)) = line.split_once(' ') else {
            return;
        };
        match (what, own.parse::<isize>()) {
            ("process", Ok(own)) => self.process = own as u32,
            ("window", Ok(own)) => {
                self.windows.insert(own);
            }
            ("forget", Ok(own)) => {
                self.windows.remove(&own);
            }
            _ => {}
        }
    }
}

/// What the second process does.
pub fn wait() -> io::Result<()> {
    println!("{READY}");
    io::stdout().flush()?;
    let mut taken = Taken::default();
    for line in io::stdin().lines().map_while(Result::ok) {
        taken.hear(&line);
    }
    // Explorer may just be starting again. The note stays if it never does.
    for _ in 0..600 {
        if taskbar::bring_back(taken.process) {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    // Nothing is done to windows while somebody plays.
    while !taken.windows.is_empty() && genie::game_running() {
        std::thread::sleep(Duration::from_secs(10));
    }
    for own in taken.windows {
        genie::animate(HWND(own as *mut _));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "is the second process of other tests"]
    fn stands_in() {
        wait().unwrap();
    }

    #[test]
    fn the_second_process_ends_with_the_first() {
        let (mut own, mut process) = Guard::start().unwrap();
        own.remember(1).unwrap();
        own.forget(1);
        assert!(process.try_wait().unwrap().is_none());
        // Windows does the same when the first one is killed.
        drop(own);
        process.wait().unwrap();
    }

    #[test]
    fn only_what_is_still_taken_goes_back() {
        let mut taken = Taken::default();
        for line in ["process 7", "window 1", "window 2", "forget 1", "what", ""] {
            taken.hear(line);
        }
        assert_eq!((taken.process, taken.windows), (7, HashSet::from([2])));
    }
}
