//! Animate DWM thumbnails on the Dock's per-monitor V2 message thread.
//! Call prepare when a window appears. On EVENT_SYSTEM_MINIMIZESTART pass
//! its last visible frame bounds to minimise. The Dock owns the event hook.
//! Call restore *before* showing the app. A reversal replaces the old callback.
mod clock;
mod guard;
mod interop;
mod overlay;
pub mod warp;
mod window;

use crate::{clock::Clock, overlay::Overlay, window::*};
use anyhow::{Result, ensure};
pub use guard::game_running;
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};
pub use warp::{Edge, Effect};
pub use window::animate;
use windows::{
    System::{DispatcherQueue, DispatcherQueueController},
    Win32::{
        Foundation::*, Graphics::DirectComposition::IDCompositionDesktopDevice, System::WinRT::*,
        UI::WindowsAndMessaging::*,
    },
};
use windows_numerics::Vector2;

type Done = Box<dyn FnOnce()>;
pub struct Genie {
    state: Rc<RefCell<State>>,
    pub edge: Edge,
    pub effect: Effect,
}

struct Runtime(Option<DispatcherQueueController>);
impl Runtime {
    fn new() -> Result<Self> {
        unsafe {
            RoInitialize(RO_INIT_SINGLETHREADED).or_else(|e| {
                if e.code() == RPC_E_CHANGED_MODE {
                    RoInitialize(RO_INIT_MULTITHREADED)
                } else {
                    Err(e)
                }
            })?;
            let mut runtime = Self(None);
            if DispatcherQueue::GetForCurrentThread().is_err() {
                runtime.0 = Some(CreateDispatcherQueueController(DispatcherQueueOptions {
                    dwSize: size_of::<DispatcherQueueOptions>() as u32,
                    threadType: DQTYPE_THREAD_CURRENT,
                    apartmentType: DQTAT_COM_NONE,
                })?);
            }
            Ok(runtime)
        }
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        if let Some(queue) = self.0.take() {
            let _ = queue.ShutdownQueueAsync();
        }
        unsafe {
            RoUninitialize();
        }
    }
}

struct State {
    clock: Clock,
    active: Vec<Flight>,
    spare: Option<Overlay>,
    prepared: Vec<Prepared>,
    dev: IDCompositionDesktopDevice,
    _runtime: Runtime,
}
/// Windows animates its windows again, except while somebody plays. Then this is left to
/// [`animate`].
impl Drop for State {
    fn drop(&mut self) {
        if !self.prepared.is_empty() && !game_running() {
            for own in &self.prepared {
                let _ = own.source.disable(false);
            }
        }
    }
}

struct Flight {
    source: Source,
    overlay: Overlay,
    window: RECT,
    tile: RECT,
    bounds: RECT,
    edge: Edge,
    motion: Motion,
    revealed: Option<Instant>,
    done: Done,
}

impl Flight {
    fn aim(&mut self, tile: RECT) {
        if tile.right <= tile.left || tile.bottom <= tile.top {
            return;
        }
        let b = self.bounds;
        let next = RECT {
            left: b.left.min(tile.left),
            top: b.top.min(tile.top),
            right: b.right.max(tile.right),
            bottom: b.bottom.max(tile.bottom),
        };
        if next != b {
            if self.overlay.host.place(next).is_err() {
                return;
            }
            self.bounds = next;
        }
        self.tile = tile;
    }
}

struct Motion {
    start: Instant,
    from: f64,
    seconds: f64,
    restore: Option<bool>,
}
impl Motion {
    fn at(&self, now: Instant) -> f64 {
        let elapsed = now.duration_since(self.start).as_secs_f64() / self.seconds;
        (self.from
            + if self.restore.is_some() {
                -elapsed
            } else {
                elapsed
            })
        .clamp(0., 1.)
    }
    fn reverse(&mut self, now: Instant, restore: Option<bool>) {
        self.from = self.at(now);
        self.start = now;
        self.restore = restore;
    }
}

impl Genie {
    pub fn new() -> Result<Self> {
        ensure!(!game_running(), "game running");
        let runtime = Runtime::new()?;
        let dev = interop::device()?;
        let spare = Some(Overlay::new(&dev)?);
        unsafe { dev.Commit()? };
        let state = Rc::new(RefCell::new(State {
            clock: Clock::new()?,
            active: vec![],
            spare,
            prepared: vec![],
            dev,
            _runtime: runtime,
        }));
        state.borrow().clock.register(&state);
        Ok(Self {
            state,
            edge: Edge::Bottom,
            effect: Effect::Genie,
        })
    }

    /// The event arrives too late to turn off a native transition already underway.
    /// Call once per tracked window, before the user can minimise it.
    pub fn prepare(&self, hwnd: HWND) -> Result<()> {
        ensure!(!game_running(), "game running");
        let source = Source::get(hwnd);
        let mut s = self.state.borrow_mut();
        if !s.prepared.iter().any(|entry| entry.source == source) {
            s.prepared.push(Prepared::new(source)?);
        }
        Ok(())
    }

    /// Stop suppressing transitions when the Dock stops tracking this window.
    pub fn forget(&self, hwnd: HWND) -> Result<()> {
        ensure!(!game_running(), "game running");
        let prepared = &mut self.state.borrow_mut().prepared;
        for own in prepared.extract_if(.., |own| own.source.hwnd == hwnd) {
            let _ = own.source.disable(false);
        }
        Ok(())
    }

    /// The windows that this draws in. There can be more of them after each start.
    pub fn windows(&self) -> Vec<HWND> {
        let s = self.state.borrow();
        let active = s.active.iter().map(|own| &own.overlay);
        active.chain(&s.spare).map(|own| own.host.0).collect()
    }

    /// Follow the opening slot. The rectangle is the picture inside the slot.
    pub fn aim(&self, hwnd: HWND, tile: RECT) {
        if let Some(a) = self
            .state
            .borrow_mut()
            .active
            .iter_mut()
            .find(|a| a.source.hwnd == hwnd)
        {
            a.aim(tile);
        }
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
        let now = Instant::now();
        let source = Source::get(hwnd);
        let blocked = game_running();
        let enabled = !blocked && source.alive() && animations();
        let mut s = self.state.borrow_mut();
        if let Some(i) = s.active.iter().position(|a| a.source == source) {
            if enabled {
                let a = &mut s.active[i];
                a.aim(tile);
                a.motion.reverse(now, restore);
                a.revealed = None;
                a.done = done;
                return;
            }
            s.active.swap_remove(i);
        }
        let window = window.or_else(|| {
            let frame = s
                .prepared
                .iter()
                .find(|entry| entry.source == source)
                .map(|p| p.insets)
                .unwrap_or_default();
            placement(hwnd, frame).ok()
        });
        if enabled
            && let Some(w) = window
            && let Ok((overlay, bounds)) =
                s.start(source, w, tile, self.edge, self.effect, restore.is_some())
        {
            let motion = Motion {
                start: now,
                seconds: self.effect.seconds(),
                from: if restore.is_some() { 1. } else { 0. },
                restore,
            };
            s.active.push(Flight {
                source,
                overlay,
                window: w,
                tile,
                bounds,
                edge: self.edge,
                motion,
                revealed: None,
                done,
            });
            if s.active.len() == 1 {
                s.clock.request();
            }
            return;
        }
        drop(s);
        if !blocked && let Some(activate) = restore {
            source.reveal(activate);
        }
        done();
    }
}

impl State {
    fn start(
        &mut self,
        source: Source,
        w: RECT,
        t: RECT,
        edge: Edge,
        effect: Effect,
        restore: bool,
    ) -> Result<(Overlay, RECT)> {
        ensure!(w.right > w.left && w.bottom > w.top && t.right > t.left && t.bottom > t.top);
        let bounds = RECT {
            left: w.left.min(t.left),
            top: w.top.min(t.top),
            right: w.right.max(t.right),
            bottom: w.bottom.max(t.bottom),
        };
        let window = local(w, bounds);
        let tile = local(t, bounds);
        let mut overlay = match self.spare.take() {
            Some(o) => o,
            None => Overlay::new(&self.dev)?,
        };
        let size = Vector2 {
            X: (w.right - w.left) as _,
            Y: (w.bottom - w.top) as _,
        };
        overlay.bind(&self.dev, source.hwnd, size, edge, effect)?;
        overlay.draw(if restore { 1. } else { 0. }, window, tile, edge)?;
        unsafe {
            self.dev.Commit()?;
        }
        overlay.host.place(bounds)?;
        Ok((overlay, bounds))
    }

    fn tick(&mut self) -> Vec<Done> {
        let now = Instant::now();
        let mut callbacks = vec![];
        let mut i = 0;
        while i < self.active.len() {
            let a = &mut self.active[i];
            let t = a.motion.at(now);
            let mut finish = !a.source.alive()
                || a.overlay
                    .draw(
                        t,
                        local(a.window, a.bounds),
                        local(a.tile, a.bounds),
                        a.edge,
                    )
                    .is_err();
            if let Some(activate) = a.motion.restore {
                if let Some(shown) = a.revealed {
                    let age = now.duration_since(shown);
                    finish |= age > Duration::from_millis(250)
                        || (age >= Duration::from_millis(16)
                            && !unsafe { IsIconic(a.source.hwnd) }.as_bool());
                } else if finish || t == 0. {
                    if game_running() {
                        finish = true;
                    } else {
                        // During SW_RESTORE the live thumbnail can briefly show the iconic caption.
                        a.overlay.freeze();
                        a.source.reveal(activate);
                        a.revealed = Some(now);
                    }
                }
            } else {
                finish |= t == 1.;
            }
            if finish {
                let mut a = self.active.swap_remove(i);
                a.overlay.clear();
                self.spare = Some(a.overlay);
                callbacks.push(a.done);
            } else {
                i += 1;
            }
        }
        unsafe {
            let _ = self.dev.Commit();
        }
        callbacks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reversals_keep_position_and_speed() {
        let start = Instant::now();
        let mut m = Motion {
            start,
            seconds: Effect::Genie.seconds(),
            from: 0.,
            restore: None,
        };
        let at = |ms| start + Duration::from_millis(ms);
        m.reverse(at(250), Some(false));
        assert_eq!(m.at(at(250)), 0.5);
        assert_eq!(m.at(at(375)), 0.25);
        m.reverse(at(375), None);
        assert_eq!(m.at(at(375)), 0.25);
        assert_eq!(m.at(at(750)), 1.);
    }
}
