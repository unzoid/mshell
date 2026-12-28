//! Sleep off the UI thread, but always draw and deliver completions on it.
use super::State;
use anyhow::Result;
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::{Rc, Weak},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::*, Graphics::DirectComposition::DCompositionWaitForCompositorClock,
        System::LibraryLoader::GetModuleHandleW, UI::WindowsAndMessaging::*,
    },
    core::w,
};

thread_local! {
    static CLIENTS: RefCell<HashMap<usize,Weak<RefCell<State>>>>=RefCell::default();
}
const AGAIN: usize = 1;

unsafe extern "system" fn dispatch(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_APP => {}
        WM_TIMER => unsafe {
            let _ = KillTimer(Some(h), AGAIN);
        },
        _ => return unsafe { DefWindowProcW(h, msg, w, l) },
    }
    let state = CLIENTS.with(|map| map.borrow().get(&(h.0 as usize)).and_then(Weak::upgrade));
    if let Some(state) = state {
        let Ok(mut s) = state.try_borrow_mut() else {
            // Windows hands out messages while a flight begins. Without this one nothing would move.
            unsafe { SetTimer(Some(h), AGAIN, 10, None) };
            return LRESULT(0);
        };
        let callbacks = s.tick();
        if !s.active.is_empty() {
            s.clock.request();
        }
        drop(s);
        for done in callbacks {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(done));
        }
    }
    LRESULT(0)
}

pub struct Clock {
    hwnd: HWND,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}
impl Clock {
    pub fn new() -> Result<Self> {
        let hwnd = unsafe {
            let class = w!("Glass.Genie.Clock");
            let instance = GetModuleHandleW(None)?.into();
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(dispatch),
                hInstance: instance,
                lpszClassName: class,
                ..Default::default()
            });
            CreateWindowExW(
                Default::default(),
                class,
                class,
                Default::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(instance),
                None,
            )?
        };
        let mut clock = Self {
            hwnd,
            stop: Arc::default(),
            worker: None,
        };
        let stop = clock.stop.clone();
        let id = hwnd.0 as usize;
        clock.worker = Some(thread::Builder::new().name("Genie clock".into()).spawn(
            move || {
                loop {
                    thread::park();
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    unsafe {
                        if DCompositionWaitForCompositorClock(None, 50) == u32::MAX {
                            thread::sleep(Duration::from_millis(8));
                        }
                        if !stop.load(Ordering::Acquire) {
                            let _ = PostMessageW(Some(HWND(id as _)), WM_APP, WPARAM(0), LPARAM(0));
                        }
                    }
                }
            },
        )?);
        Ok(clock)
    }
    pub fn register(&self, state: &Rc<RefCell<State>>) {
        CLIENTS.with(|map| {
            map.borrow_mut()
                .insert(self.hwnd.0 as usize, Rc::downgrade(state))
        });
    }
    pub fn request(&self) {
        self.worker.as_ref().unwrap().thread().unpark();
    }
}
impl Drop for Clock {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
        let _ = CLIENTS.try_with(|map| map.borrow_mut().remove(&(self.hwnd.0 as usize)));
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
