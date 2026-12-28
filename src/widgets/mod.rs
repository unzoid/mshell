//! The weather, a clock and the month on the desktop, below all windows.
mod ground;
pub mod month;
mod view;
pub mod weather;

use crate::{
    backdrop::CaptureRect,
    overlay::{self, Overlay},
    prefs::{self, Prefs, Side},
};
use gpui::{AppContext as _, AsyncApp};
use ground::Ground;
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    sync::{Arc, OnceLock},
};
use view::{Shown, WidgetsView};
use weather::Weather;
use windows::Win32::{
    Foundation::HWND,
    UI::{
        Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
        HiDpi::GetDpiForSystem,
        WindowsAndMessaging::{
            EVENT_SYSTEM_FOREGROUND, GW_HWNDPREV, GWL_EXSTYLE, GetClassNameW, GetForegroundWindow,
            GetSystemMetrics, GetWindow, GetWindowLongPtrW, HWND_BOTTOM, HWND_TOP, SM_CXSCREEN,
            SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, ShowWindow,
            WINEVENT_OUTOFCONTEXT, WS_EX_TOPMOST,
        },
    },
};

/// From the edge of the screen, and from the menu bar.
const BESIDE: f32 = 16.;
const BELOW_BAR: f32 = 34.;

fn cache() -> Option<PathBuf> {
    let folder = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Glass Shell");
    Some(folder.join("weather-widget.json"))
}

/// The weather of where somebody chose, for the widget and for Settings. Nothing is asked for
/// before that.
pub fn weather() -> &'static Weather {
    static OWN: OnceLock<Weather> = OnceLock::new();
    OWN.get_or_init(|| {
        let own = prefs::get();
        let place = own.place.filter(|_| own.widgets);
        Weather::spawn(Arc::new(prefs::tell), cache(), place)
    })
}

type Slot = Rc<RefCell<Option<Overlay<WidgetsView>>>>;

pub struct Widgets {
    own: Slot,
    ground: Arc<Ground>,
    hook: HWINEVENTHOOK,
    place: Cell<CaptureRect>,
    /// Its window is over the desktop that Win+D brought up.
    raised: Cell<bool>,
}

unsafe extern "system" fn heard(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    FRONT.with_borrow(|own| {
        if let Some(own) = own {
            own();
        }
    });
}

thread_local! {
    static FRONT: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
}

impl Widgets {
    /// `front` is called when another window comes to the front, and has to call [`Self::sink`].
    pub fn new(app: &AsyncApp, front: impl Fn() + 'static) -> Self {
        FRONT.set(Some(Box::new(front)));
        let hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(heard),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        let own = Slot::default();
        let ground = Arc::new(Ground::new(prefs::tell));
        let (slot, source) = (Rc::downgrade(&own), ground.source());
        app.spawn(async move |cx| {
            let made = overlay::overlay(cx, false, "Widgets", true, |below, window, cx| {
                let scale = window.scale_factor();
                cx.new(|_| WidgetsView::new(Some(below), scale.into()))
            });
            match (made.await, slot.upgrade()) {
                (Ok(made), Some(slot)) => {
                    made.below.set_source(Some(source));
                    *slot.borrow_mut() = Some(made);
                    prefs::tell();
                }
                (Ok(made), None) => close(&made),
                (Err(error), _) => eprintln!("The widgets did not open: {error}"),
            }
        })
        .detach();
        Self {
            own,
            ground,
            hook,
            place: Cell::default(),
            raised: Cell::new(false),
        }
    }

    /// Shows what there is now, below a menu bar this high.
    pub fn renew(&self, bar: f32) {
        let own = self.own.borrow().clone();
        let Some(own) = own else { return };
        let prefs = prefs::get();
        weather().set_place(prefs.place.clone());
        let scale = unsafe { GetDpiForSystem() } as f32 / 96.;
        let place = place(&prefs, bar, scale);
        self.ground.look(place);
        let shown = Shown::now(&prefs);
        own.update(|view, window, cx| {
            if view.show(shown, scale.into()) {
                cx.notify();
            } else if self.ground.took() {
                window.refresh();
            }
        });
        if self.place.replace(place) != place {
            let _ = overlay::put(own.hwnd, Some(HWND_BOTTOM), place, SWP_NOACTIVATE);
            unsafe {
                let _ = ShowWindow(own.hwnd, SW_SHOWNOACTIVATE);
            }
            self.sink();
        }
    }

    /// Once a second.
    pub fn tick(&self, bar: f32) {
        let own = self.own.borrow().clone();
        let Some(own) = own else { return };
        let now = month::local_now();
        let late = own.update(|view, _, _| !view.is_of(now));
        if late == Some(true) {
            self.renew(bar);
        }
    }

    /// Stays right above the desktop, also when Win+D puts that in front.
    pub fn sink(&self) {
        let Some(hwnd) = self.own.borrow().as_ref().map(|own| own.hwnd) else {
            return;
        };
        let how = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
        unsafe {
            let front = GetForegroundWindow();
            let mut name = [0; 16];
            let size = GetClassNameW(front, &mut name) as usize;
            let name = String::from_utf16_lossy(&name[..size]);
            if matches!(name.as_str(), "Progman" | "WorkerW") {
                let before = GetWindow(front, GW_HWNDPREV).ok();
                if before != Some(hwnd) {
                    // Behind one that is always in front it would be one of those too.
                    let always = |own: &HWND| {
                        GetWindowLongPtrW(*own, GWL_EXSTYLE) & WS_EX_TOPMOST.0 as isize != 0
                    };
                    let before = before.filter(|own| !always(own));
                    let _ = SetWindowPos(hwnd, Some(before.unwrap_or(HWND_TOP)), 0, 0, 0, 0, how);
                    self.raised.set(true);
                }
            } else if self.raised.take() {
                let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), 0, 0, 0, 0, how);
            }
        }
    }
}

impl Drop for Widgets {
    fn drop(&mut self) {
        FRONT.take();
        unsafe {
            let _ = UnhookWinEvent(self.hook);
        }
        if let Some(own) = self.own.take() {
            close(&own);
        }
        weather().set_place(None);
    }
}

fn close(own: &Overlay<WidgetsView>) {
    let _ = own.app.try_update(|app| {
        own.cleanup(app);
        let _ = own
            .window
            .update(app, |_, window, _| window.remove_window());
    });
}

/// The window, in pixels.
fn place(prefs: &Prefs, bar: f32, scale: f32) -> CaptureRect {
    let px = |own: f32| (own * scale).round() as i32;
    let (w, h) = view::SIZE;
    let around = view::AROUND as f32;
    let (w, h) = (w as f32 + 2. * around, h as f32 + 2. * around);
    let x = match prefs.side {
        Side::Left => px(BESIDE - around),
        Side::Right => {
            let screen = unsafe { GetSystemMetrics(SM_CXSCREEN) };
            screen - px(BESIDE - around + w)
        }
    };
    CaptureRect {
        x,
        y: px(bar + BELOW_BAR - around),
        w: px(w) as u32,
        h: px(h) as u32,
    }
}
