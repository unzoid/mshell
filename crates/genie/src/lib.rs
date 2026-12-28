//! Windows fly into the Dock and out of it. Everything is drawn by a thread of its own, so nothing
//! that the Dock does can hold it up.
//! Call prepare when a window appears. On EVENT_SYSTEM_MINIMIZESTART pass its last visible frame
//! bounds to minimise. The Dock owns the event hook. Call restore *before* showing the app. A
//! reversal replaces the old callback.
mod flight;
mod guard;
mod interop;
mod overlay;
mod paint;
pub mod warp;
mod window;

use crate::{
    flight::{Order, Start},
    window::*,
};
use anyhow::{Context, Result, ensure};
pub use guard::game_running;
use std::{
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
    time::Instant,
};
pub use warp::Effect;
pub use window::animate;
use windows::Win32::{
    Foundation::*,
    UI::WindowsAndMessaging::{PostThreadMessageW, WM_APP},
};

/// Called by the thread that draws.
pub type Done = Box<dyn FnOnce() + Send>;

pub struct Genie {
    pub effect: Effect,
    prepared: Vec<Prepared>,
    orders: mpsc::Sender<Order>,
    worker: Option<JoinHandle<()>>,
    id: u32,
    hosts: Vec<isize>,
    frames: Arc<Mutex<Vec<Instant>>>,
}

impl Genie {
    pub fn new() -> Result<Self> {
        ensure!(!game_running(), "game running");
        let (orders, inbox) = mpsc::channel();
        let (tell, told) = mpsc::channel();
        let frames = Arc::default();
        let seen = Arc::clone(&frames);
        let worker = thread::Builder::new()
            .name("genie".into())
            .spawn(move || flight::run(&inbox, &tell, &seen))?;
        let (id, hosts) = told.recv().context("the genie ended")??;
        Ok(Self {
            effect: Effect::Genie,
            prepared: Vec::new(),
            orders,
            worker: Some(worker),
            id,
            hosts,
            frames,
        })
    }

    /// Disable native transitions before the app begins minimising.
    pub fn prepare(&mut self, hwnd: HWND) -> Result<()> {
        ensure!(!game_running(), "game running");
        let source = Source::get(hwnd);
        if !self.prepared.iter().any(|own| own.source == source) {
            self.prepared.push(Prepared::new(source)?);
        }
        Ok(())
    }

    /// Stop suppressing transitions when the Dock stops tracking this window.
    pub fn forget(&mut self, hwnd: HWND) -> Result<()> {
        ensure!(!game_running(), "game running");
        for own in self.prepared.extract_if(.., |own| own.source.hwnd == hwnd) {
            let _ = own.source.disable(false);
        }
        Ok(())
    }

    /// The windows that this draws in.
    pub fn windows(&self) -> Vec<HWND> {
        self.hosts.iter().map(|own| HWND(*own as *mut _)).collect()
    }

    /// When the pictures of the last flight were drawn.
    pub fn frames(&self) -> Vec<Instant> {
        self.frames.lock().unwrap().clone()
    }

    fn order(&self, order: Order) -> Result<(), Order> {
        self.orders.send(order).map_err(|own| own.0)?;
        unsafe {
            let _ = PostThreadMessageW(self.id, WM_APP, WPARAM(0), LPARAM(0));
        }
        Ok(())
    }

    /// Follow the opening slot. The rectangle is the picture inside the slot.
    pub fn aim(&self, hwnd: HWND, tile: RECT) {
        let _ = self.order(Order::Aim(hwnd.0 as isize, tile));
    }

    /// The app is already minimising. Supply its last visible frame in screen pixels.
    pub fn minimise(&self, hwnd: HWND, window: RECT, tile: RECT, done: Done) {
        self.begin(hwnd, Some(window), tile, None, done);
    }

    /// The real window stays minimised until the overlay reaches its full size.
    pub fn restore(&self, hwnd: HWND, tile: RECT, activate: bool, done: Done) {
        self.begin(hwnd, None, tile, Some(activate), done);
    }

    fn begin(
        &self,
        hwnd: HWND,
        window: Option<RECT>,
        tile: RECT,
        restore: Option<bool>,
        done: Done,
    ) {
        let source = Source::get(hwnd);
        let blocked = game_running();
        let window = window.or_else(|| {
            let known = self.prepared.iter().find(|own| own.source == source);
            placement(hwnd, known.map(|own| own.insets).unwrap_or_default()).ok()
        });
        let start = Start {
            source,
            window: window.unwrap_or_default(),
            tile,
            effect: self.effect,
            restore,
            done,
        };
        if blocked || !source.alive() || !animations() {
            start.skip(blocked);
        } else if let Err(Order::Start(start)) = self.order(Order::Start(start)) {
            start.skip(false);
        }
    }
}

/// Windows animates its windows again, except while somebody plays. Then this is left to
/// [`animate`].
impl Drop for Genie {
    fn drop(&mut self) {
        let _ = self.order(Order::End);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        if !self.prepared.is_empty() && !game_running() {
            for own in &self.prepared {
                let _ = own.source.disable(false);
            }
        }
    }
}
