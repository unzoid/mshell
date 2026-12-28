//! The thread that draws the windows that fly.
use crate::{
    Done, Effect, game_running, interop,
    overlay::{Host, Overlay},
    paint::Painter,
    warp::{Shape, shape},
    window::{Source, local},
};
use anyhow::{Context, Result, ensure};
use std::{
    sync::{Mutex, mpsc},
    time::{Duration, Instant},
};
use windows::{
    System::{DispatcherQueue, DispatcherQueueController},
    Win32::{
        Foundation::*,
        Graphics::DirectComposition::{
            DCompositionWaitForCompositorClock, IDCompositionDesktopDevice,
        },
        System::{Threading::*, WinRT::*},
        UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
    },
};

/// So many windows can fly at once. More of them go without.
const HOSTS: usize = 4;
/// Windows has a picture of a window sooner than this, or never.
const PATIENCE: Duration = Duration::from_millis(250);
/// The Dock shows its own picture by then.
const LANDS: Duration = Duration::from_millis(60);
/// Some apps are empty for a moment when they come back. Their picture stays that long in front.
const COVERS: Duration = Duration::from_millis(120);
const FADES: Duration = Duration::from_millis(80);
/// A slot may move so far sideways before the overlay has to grow.
const ROOM: i32 = 300;

pub struct Start {
    pub source: Source,
    pub window: RECT,
    pub tile: RECT,
    pub effect: Effect,
    /// Whether the window gets the focus, if it comes back.
    pub restore: Option<bool>,
    pub done: Done,
}

impl Start {
    /// Without a flight.
    pub fn skip(self, blocked: bool) {
        if !blocked && let Some(activate) = self.restore {
            self.source.reveal(activate);
        }
        (self.done)();
    }
}

pub enum Order {
    Start(Start),
    Aim(isize, RECT),
    End,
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
/// The queue ends with messages to its own thread.
fn drain(queue: &DispatcherQueueController) {
    let Ok(ends) = queue.ShutdownQueueAsync() else {
        return;
    };
    let since = Instant::now();
    while ends.Status().is_ok_and(|own| own.0 == 0) && since.elapsed() < Duration::from_secs(1) {
        unsafe {
            MsgWaitForMultipleObjectsEx(None, 10, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        if let Some(queue) = self.0.take() {
            drain(&queue);
        }
        unsafe {
            RoUninitialize();
        }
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

struct Flight {
    source: Source,
    overlay: Overlay,
    window: RECT,
    tile: RECT,
    effect: Effect,
    /// How many pixels a point has.
    point: f64,
    motion: Motion,
    /// It moves only once there is a picture.
    moves: bool,
    asked: Instant,
    /// The window was told to come back.
    revealed: Option<Instant>,
    /// It is where it should be.
    landed: Option<Instant>,
    done: Option<Done>,
    painted: Option<(Shape, f32)>,
}

impl Flight {
    fn turn(&mut self, start: Start, now: Instant) {
        self.motion.reverse(now, start.restore);
        (self.revealed, self.landed) = (None, None);
        self.done = Some(start.done);
        self.aim(start.tile);
    }

    fn aim(&mut self, tile: RECT) {
        if tile.right <= tile.left || tile.bottom <= tile.top {
            return;
        }
        let (b, next) = (self.overlay.bounds, around(self.overlay.bounds, tile));
        if next == b || self.overlay.grow(around(next, wide(tile))).is_ok() {
            self.tile = tile;
            self.painted = self.painted.filter(|_| next == b);
        }
    }

    fn finish(&mut self) {
        if let Some(done) = self.done.take() {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(done));
        }
    }

    /// Draws it as it is now. Returns whether it is over.
    fn go(&mut self, painter: &Painter, dev: &IDCompositionDesktopDevice) -> Result<bool> {
        ensure!(self.source.alive(), "the window is gone");
        let now = Instant::now();
        if !self.moves {
            if !self.overlay.ready(painter)? {
                ensure!(self.asked.elapsed() < PATIENCE, "there is no picture");
                return Ok(false);
            }
            (self.moves, self.motion.start) = (true, now);
        } else if self.painted.is_some() {
            self.overlay.take_over(dev);
        }
        let t = self.motion.at(now);
        let mut opacity = 1.;
        let mut over = false;
        match self.motion.restore {
            None if t == 1. => {
                self.finish();
                let landed = *self.landed.get_or_insert(now);
                over = now - landed > LANDS;
            }
            Some(activate) if t == 0. => {
                let Some(revealed) = self.revealed else {
                    ensure!(!game_running(), "game running");
                    self.source.reveal(activate);
                    self.revealed = Some(now);
                    return Ok(false);
                };
                if !unsafe { IsIconic(self.source.hwnd) }.as_bool() {
                    self.finish();
                    let age = now - *self.landed.get_or_insert(now);
                    let faded = age.saturating_sub(COVERS).as_secs_f32() / FADES.as_secs_f32();
                    opacity = (1. - faded).max(0.);
                    over = opacity == 0.;
                } else {
                    over = now - revealed > PATIENCE;
                }
            }
            _ => {}
        }
        let b = self.overlay.bounds;
        let (window, tile) = (local(self.window, b), local(self.tile, b));
        let next = (shape(t, window, tile, self.effect, self.point), opacity);
        if self.painted != Some(next) {
            self.overlay.paint(painter, next.0, next.1)?;
            self.painted = Some(next);
        }
        Ok(over)
    }
}

fn around(a: RECT, b: RECT) -> RECT {
    RECT {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }
}

fn wide(tile: RECT) -> RECT {
    RECT {
        left: tile.left - ROOM,
        right: tile.right + ROOM,
        ..tile
    }
}

struct Sky {
    flights: Vec<Flight>,
    hosts: Vec<Host>,
    painter: Painter,
    dev: IDCompositionDesktopDevice,
    _runtime: Runtime,
}

impl Sky {
    fn new() -> Result<Self> {
        let runtime = Runtime::new()?;
        let dev = interop::device()?;
        let hosts = (0..HOSTS).map(|_| Host::new(&dev));
        Ok(Self {
            flights: Vec::new(),
            hosts: hosts.collect::<Result<_>>()?,
            painter: Painter::new()?,
            dev,
            _runtime: runtime,
        })
    }

    fn start(&mut self, start: Start) {
        let now = Instant::now();
        let mut flights = self.flights.iter_mut();
        if let Some(own) = flights.find(|own| own.source == start.source) {
            return own.turn(start, now);
        }
        match self.begin(&start) {
            Ok((overlay, point)) => self.flights.push(Flight {
                source: start.source,
                overlay,
                window: start.window,
                tile: start.tile,
                effect: start.effect,
                point,
                motion: Motion {
                    start: now,
                    from: if start.restore.is_some() { 1. } else { 0. },
                    seconds: start.effect.seconds(),
                    restore: start.restore,
                },
                moves: false,
                asked: now,
                revealed: None,
                landed: None,
                done: Some(start.done),
                painted: None,
            }),
            Err(error) => {
                eprintln!("A window goes without the genie: {error:#}");
                start.skip(false);
            }
        }
    }

    fn begin(&mut self, start: &Start) -> Result<(Overlay, f64)> {
        let (w, t) = (start.window, start.tile);
        ensure!(w.right > w.left && w.bottom > w.top && t.right > t.left && t.bottom > t.top);
        let host = self.hosts.pop().context("too many windows fly")?;
        let point = f64::from(unsafe { GetDpiForWindow(start.source.hwnd) }.max(96)) / 96.;
        let overlay = Overlay::new(
            &self.dev,
            &self.painter,
            &host,
            start.source.hwnd,
            ((w.right - w.left) as u32, (w.bottom - w.top) as u32),
            if start.restore.is_some() { t } else { w },
            around(w, wide(t)),
        );
        match overlay {
            Ok(own) => Ok((own.keep(host), point)),
            Err(error) => {
                // The Dock only knows the windows that were there from the start.
                host.rest();
                let _ = unsafe { self.dev.Commit() };
                self.hosts.push(host);
                Err(error)
            }
        }
    }

    fn draw(&mut self) {
        let mut at = 0;
        while let Some(own) = self.flights.get_mut(at) {
            let over = own.go(&self.painter, &self.dev).unwrap_or_else(|error| {
                eprintln!("The genie stops: {error:#}");
                if let Some(activate) = own.motion.restore
                    && own.revealed.is_none()
                    && !game_running()
                {
                    own.source.reveal(activate);
                }
                true
            });
            if over {
                let mut own = self.flights.swap_remove(at);
                own.finish();
                self.hosts.extend(own.overlay.close());
                let _ = unsafe { self.dev.Commit() };
            } else {
                at += 1;
            }
        }
        if self.flights.is_empty() {
            self.painter.rest();
        }
    }
}

type Told = Result<(u32, Vec<isize>)>;

pub fn run(
    orders: &mpsc::Receiver<Order>,
    tell: &mpsc::Sender<Told>,
    frames: &Mutex<Vec<Instant>>,
) {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
    }
    let mut sky = match Sky::new() {
        Ok(own) => own,
        Err(error) => {
            let _ = tell.send(Err(error));
            return;
        }
    };
    let hosts = sky.hosts.iter().map(|own| own.hwnd.0 as isize).collect();
    let _ = tell.send(Ok((unsafe { GetCurrentThreadId() }, hosts)));
    loop {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
        for order in orders.try_iter() {
            match order {
                Order::Start(start) => {
                    if sky.flights.is_empty() {
                        frames.lock().unwrap().clear();
                    }
                    sky.start(start);
                }
                Order::Aim(hwnd, tile) => {
                    let mut all = sky.flights.iter_mut();
                    if let Some(own) = all.find(|own| own.source.hwnd.0 as isize == hwnd) {
                        own.aim(tile);
                    }
                }
                Order::End => return,
            }
        }
        unsafe {
            if sky.flights.is_empty() {
                MsgWaitForMultipleObjectsEx(None, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                continue;
            }
            if DCompositionWaitForCompositorClock(None, 50) == u32::MAX {
                std::thread::sleep(Duration::from_millis(4));
            }
        }
        sky.draw();
        frames.lock().unwrap().push(Instant::now());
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
