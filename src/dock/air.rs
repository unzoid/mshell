//! Everything on the screen that has to be where the Dock was drawn: its live pictures of windows,
//! the window that takes the mouse, the part of the desktop that is read, and windows that fly.
use super::{screen, thumbs::Thumbs, view::Laid};
use crate::{
    backdrop::{BackdropEngine, CaptureRect},
    overlay,
};
use genie::Genie;
use std::{collections::HashMap, rc::Rc};
use windows::Win32::{
    Foundation::{HWND, LPARAM, RECT, WPARAM},
    UI::WindowsAndMessaging::{PostMessageW, SWP_NOACTIVATE, SWP_NOZORDER},
};

/// A window on its way into the Dock or out of it.
pub struct Flight {
    pub down: bool,
    /// Where the window was, until there is a place in the Dock that it can go to.
    pub waits: Option<RECT>,
}

pub struct Air {
    pub thumbs: Thumbs,
    pub genie: Option<Genie>,
    pub flights: HashMap<isize, Flight>,
    /// Where each picture of a window is on the screen.
    pub places: HashMap<isize, RECT>,
    /// The window that the Dock is drawn in.
    pub place: CaptureRect,
    pub scale: f64,
    /// The mouse belongs to the Dock wherever it is.
    pub grabs: bool,
    /// Where it does otherwise.
    pub mat: CaptureRect,
    /// Nothing of the Dock is on the screen.
    pub gone: bool,
    input: HWND,
    /// The message for `input` when a window can begin to fly.
    fly: u32,
    engine: Option<Rc<BackdropEngine>>,
    strip: CaptureRect,
    mouse: CaptureRect,
}

/// Above the glass there is room for a name.
const NAMES: f64 = 46.;
/// Around it glass bends in what is beside it.
const BESIDE: f64 = 24.;

impl Air {
    pub fn new(thumbs: Thumbs, input: HWND, fly: u32, engine: Option<Rc<BackdropEngine>>) -> Self {
        Self {
            thumbs,
            genie: None,
            flights: HashMap::new(),
            places: HashMap::new(),
            place: CaptureRect::default(),
            scale: 1.,
            grabs: false,
            mat: CaptureRect::default(),
            gone: true,
            input,
            fly,
            engine,
            strip: CaptureRect::default(),
            mouse: CaptureRect::default(),
        }
    }

    /// The glass doesn't show what flies in front of it.
    pub fn keep_genie_out(&self) {
        if let (Some(genie), Some(engine)) = (&self.genie, &self.engine) {
            engine.hide_also(&genie.windows());
        }
    }

    /// Follows what was just drawn.
    pub fn hears(&mut self, laid: &Laid) {
        let pixels = |v: f64| (v * self.scale).round() as i32;
        self.places.clear();
        for (window, at, seen) in &laid.windows {
            let hole = RECT {
                left: pixels(at.min_x()),
                top: pixels(at.min_y()),
                right: pixels(at.max_x()),
                bottom: pixels(at.max_y()),
            };
            let on_screen = RECT {
                left: hole.left + self.place.x,
                top: hole.top + self.place.y,
                right: hole.right + self.place.x,
                bottom: hole.bottom + self.place.y,
            };
            self.thumbs.lay(*window, hole, (seen * 255.).round() as u8);
            self.places.insert(*window, on_screen);
            let Some(flight) = self.flights.get(window) else {
                continue;
            };
            if flight.waits.is_some() {
                unsafe {
                    let to = WPARAM(*window as usize);
                    let _ = PostMessageW(Some(self.input), self.fly, to, LPARAM(0));
                }
            } else if let Some(genie) = &self.genie {
                genie.aim(HWND(*window as *mut _), on_screen);
            }
        }
        if self.gone {
            return;
        }
        // Down to the edge of the screen, where nobody can miss it, and a little of that even
        // when the Dock is hidden.
        let (left, right) = (pixels(laid.platter.min_x()), pixels(laid.platter.max_x()));
        let below = self.place.h as i32;
        let top = pixels(laid.top).min(below - 2);
        self.mat = CaptureRect {
            x: self.place.x + left,
            y: self.place.y + top,
            w: (right - left).max(1) as u32,
            h: (below - top) as u32,
        };
        if !self.grabs {
            self.take_mouse(self.mat);
        }
        self.read(laid, below);
    }

    fn take_mouse(&mut self, mouse: CaptureRect) {
        if self.mouse != mouse {
            self.mouse = mouse;
            let _ = overlay::put(self.input, None, mouse, SWP_NOACTIVATE | SWP_NOZORDER);
        }
    }

    /// Gives the mouse to the Dock wherever it is.
    pub fn grab(&mut self) {
        self.grabs = true;
        self.take_mouse(screen::everything());
    }

    pub fn let_go(&mut self) {
        if self.grabs {
            self.grabs = false;
            self.take_mouse(self.mat);
        }
    }

    /// Reads the desktop below the Dock, in steps so that this doesn't change with every frame.
    fn read(&mut self, laid: &Laid, below: i32) {
        const STEP: i32 = 64;
        let pixels = |v: f64| (v * self.scale).round() as i32;
        let wide = self.place.w as i32;
        let left = pixels(laid.platter.min_x() - BESIDE).div_euclid(STEP) * STEP;
        let right = (pixels(laid.platter.max_x() + BESIDE).div_euclid(STEP) + 1) * STEP;
        let (left, right) = (left.clamp(0, wide), right.clamp(0, wide));
        let top = pixels(laid.top - NAMES).max(0) / STEP * STEP;
        let strip = if pixels(laid.platter.min_y()) >= below {
            CaptureRect::default()
        } else {
            CaptureRect {
                x: self.place.x + left,
                y: self.place.y + top,
                w: (right - left) as u32,
                h: (below - top) as u32,
            }
        };
        self.set_strip(strip);
    }

    pub fn set_strip(&mut self, strip: CaptureRect) {
        if self.strip != strip {
            self.strip = strip;
            if let Some(engine) = &self.engine {
                engine.set_strip(strip);
            }
        }
    }
}
