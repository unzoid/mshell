//! The Dock of macOS, at the bottom of the screen. This is what decides; [`view`] draws it, and
//! all of its windows let the mouse through to one that only listens.
mod air;
pub mod apps;
mod carried;
mod drops;
mod geometry;
pub mod glass;
mod icons;
mod menu;
mod menus;
mod model;
mod motion;
mod screen;
pub mod settings;
mod thumbs;
pub mod view;

#[cfg(test)]
mod film;
#[cfg(test)]
mod live;

use crate::{
    appbar::{self, Edge, Reservation},
    backdrop::{BackdropEngine, CaptureRect, Reader},
    guard::Guard,
    overlay::{self, FrameSource, Overlay},
    prefs,
    spotlight::win_ops,
    taskbar,
};
use air::{Air, Flight};
use anyhow::{Result, ensure};
pub use apps::process_exe;
use apps::{App, AppKey, Running, Snapshot, Watcher};
use carried::Carried;
use drops::Mat;
use geometry::Metrics;
use gpui::{AppContext as _, AsyncApp, point as at, px};
use icons::{Loader, Style, Subject};
use menu::{AROUND, LEAD, MenuView, TAIL, Told};
use menus::Act;
use model::{Item, Shelf};
use motion::Hops;
use screen::Screen;
use settings::{Icons, Settings, TILES, TINTS};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use thumbs::Thumbs;
use tiny_skia::Pixmap;
use uiui::Menu;
use view::{Art, DockView, Face, Key, Kind};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        System::{LibraryLoader::GetModuleHandleW, SystemServices::MK_LBUTTON},
        UI::{
            Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
            Controls::WM_MOUSELEAVE,
            Input::KeyboardAndMouse::{
                GetKeyState, HOT_KEY_MODIFIERS, RegisterHotKey, ReleaseCapture, SetCapture,
                TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, UnregisterHotKey, VK_CONTROL,
                VK_ESCAPE, VK_MENU,
            },
            Shell::ABN_POSCHANGED,
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

const CLASS: PCWSTR = w!("GlassShell.Dock");

const SNAPSHOT: u32 = WM_APP + 1;
/// An app wants to be looked at.
const CALLS: u32 = WM_APP + 2;
const DRAWN: u32 = WM_APP + 3;
/// Something happened to a window: `wParam` is the window, and `lParam` the event.
const WINDOW: u32 = WM_APP + 4;
const FLY: u32 = WM_APP + 5;
const LANDED: u32 = WM_APP + 6;
const TOLD: u32 = WM_APP + 7;
const PLACES: u32 = WM_APP + 8;
const DISMISS: u32 = WM_APP + 9;

const TICK: usize = 1;
const HOLDS: usize = 2;
const COMES: usize = 3;
const LEAVES: usize = 4;

/// All of the Dock is drawn in the lowest part of the screen, this many points high.
const HIGH: f64 = 300.;
/// Something that is held so long has its menu.
const HOLD: Duration = Duration::from_millis(500);
/// A button that is held longer than this chooses where it is let go.
const CHOOSES: Duration = Duration::from_millis(280);
/// A hidden Dock waits for the pointer to stay at the edge.
const WAITS: Duration = Duration::from_millis(150);
/// Some apps never show a window. Those hop no longer than this.
const HOPS: Duration = Duration::from_secs(20);
/// An app that wants to be looked at hops for one round.
const CALLING: Duration = Duration::from_millis(1900);
/// Whether something can be done to windows again is asked no more often than this.
const RETRIES: Duration = Duration::from_secs(5);
/// The first frame waits so long for icons.
const PATIENCE: Duration = Duration::from_millis(1500);

/// The windows that GPUI draws, which can only be opened while it starts.
#[derive(Clone)]
pub(crate) struct Overlays {
    view: Overlay<DockView>,
    menu: Overlay<MenuView>,
}

pub(crate) async fn overlays(cx: &mut AsyncApp) -> Result<Overlays> {
    let rest = Settings::default().metrics();
    let view = overlay::overlay(cx, true, "Dock", true, move |below, window, cx| {
        let scale = window.scale_factor().into();
        cx.new(|_| DockView::new(Some(below), rest, scale))
    });
    let view = view.await?;
    let menu = overlay::overlay(cx, true, "DockMenu", true, |below, _, cx| {
        cx.new(|_| MenuView::new(Some(below), tell))
    });
    Ok(Overlays {
        view,
        menu: menu.await?,
    })
}

impl Overlays {
    pub(crate) fn cleanup(&self, cx: &mut gpui::App) {
        self.view.cleanup(cx);
        self.menu.cleanup(cx);
    }
}

thread_local! {
    static DOCK: RefCell<Option<Dock>> = const { RefCell::new(None) };
    static INPUT: Cell<isize> = const { Cell::new(0) };
    static NEWS: RefCell<Vec<Told>> = const { RefCell::new(Vec::new()) };
    /// Messages that came while the Dock was busy with another one.
    static LATER: RefCell<Vec<(u32, usize, isize)>> = const { RefCell::new(Vec::new()) };
}

fn post(hwnd: isize, msg: u32, w: usize, l: isize) {
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), msg, WPARAM(w), LPARAM(l));
    }
}

/// The menu says something while it is drawn, and the Dock hears of it after that.
fn tell(told: Told) {
    NEWS.with(|own| own.borrow_mut().push(told));
    post(INPUT.get(), TOLD, 0, 0);
}

pub(crate) struct Config {
    pub engine: Option<Rc<BackdropEngine>>,
    /// Other windows leave the Dock its room.
    pub reserve: bool,
    /// Gets this message when a menu of the Dock opens.
    pub bar: (HWND, u32),
}

pub(crate) fn open(overlays: Overlays, config: Config) -> Result<()> {
    let own = Dock::new(overlays, config)?;
    DOCK.with(|cell| *cell.borrow_mut() = Some(own));
    Ok(())
}

/// Everything of Windows that the Dock took the place of comes back.
pub(crate) fn close() {
    let own = DOCK.with(|cell| cell.borrow_mut().take());
    drop(own);
}

/// Something else of ours opens, and a menu of the Dock closes.
pub(crate) fn dismiss() {
    if INPUT.get() != 0 {
        post(INPUT.get(), DISMISS, 0, 0);
    }
}

/// Tells the Dock that there is a new picture of the desktop.
pub(crate) fn backdrop_changed() {
    DOCK.with(|cell| {
        if let Ok(own) = cell.try_borrow()
            && let Some(own) = own.as_ref()
        {
            if own.menu_is_open() {
                own.menu.update(|_, window, _| window.present_again());
            } else {
                own.view.update(|_, window, _| window.present_again());
            }
        }
    });
}

/// Files are dragged over the Dock. Gives whether something there takes them.
fn dragged(told: drops::Told) -> bool {
    DOCK.with(|cell| {
        let mut own = cell.try_borrow_mut().ok()?;
        Some(own.as_mut()?.dragged(told))
    })
    .unwrap_or_default()
}

unsafe extern "system" fn heard(
    _: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if object == OBJID_WINDOW.0 && child == 0 {
        post(INPUT.get(), WINDOW, hwnd.0 as usize, event as isize);
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        #[cfg(test)]
        live::PROBE => return live::run(l),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => return LRESULT(1),
        appbar::NOTIFY if w.0 as u32 == ABN_POSCHANGED => post(hwnd.0 as isize, PLACES, 0, 0),
        WM_DISPLAYCHANGE | WM_DPICHANGED => post(hwnd.0 as isize, PLACES, 0, 0),
        WM_APP..
        | WM_TIMER
        | WM_HOTKEY
        | WM_MOUSELEAVE
        | WM_SETCURSOR
        | WM_CAPTURECHANGED
        | WM_MOUSEFIRST..=WM_MOUSELAST => {
            let done = DOCK.with(|cell| {
                let mut own = cell.try_borrow_mut().ok()?;
                Some(own.as_mut().and_then(|own| own.event(msg, w, l)))
            });
            match done {
                Some(done) => {
                    for (msg, w, l) in LATER.take() {
                        post(hwnd.0 as isize, msg, w, l);
                    }
                    if let Some(done) = done {
                        return done;
                    }
                }
                None if msg >= WM_APP => {
                    LATER.with(|own| own.borrow_mut().push((msg, w.0, l.0)));
                }
                None => {}
            }
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

/// What the pointer does.
enum Hand {
    Free,
    Presses {
        key: Key,
        from: (i32, i32),
    },
    Carries {
        app: Box<App>,
        window: Box<Carried>,
        /// From the pointer to the middle of the icon.
        grab: (i32, i32),
    },
    /// Makes the whole Dock larger or smaller.
    Sizes {
        from: i32,
        tile: f64,
    },
    /// Has a menu open since then.
    Menu {
        key: Key,
        since: Instant,
    },
}

/// Where a carried icon would go now.
struct Moved {
    app: App,
    before: Option<AppKey>,
    inside: bool,
}

/// An icon as it was drawn last, and as it was asked for.
struct Known {
    asked: Style,
    /// Something has shown it since the last time that icons were cleaned up.
    used: bool,
    drawn: Option<(Rc<Art>, Pixmap)>,
}

struct Dock {
    input: HWND,
    view: Overlay<DockView>,
    menu: Overlay<MenuView>,
    /// Where the menu is on the screen.
    menu_at: CaptureRect,
    air: Rc<RefCell<Air>>,
    engine: Option<Rc<BackdropEngine>>,
    watcher: Watcher,
    loader: Loader,
    settings: Settings,
    screen: Screen,
    metrics: Metrics,
    snapshot: Snapshot,
    items: Vec<Item>,
    shelf: Shelf,
    /// Windows of apps that are hidden, which are minimised but not in the Dock.
    tucked: HashSet<isize>,
    /// Apps that were started here and have no window yet.
    starts: Vec<(App, Instant)>,
    /// Apps that want to be looked at, and since when.
    calls: HashMap<Key, Instant>,
    icons: HashMap<Subject, Known>,
    /// Where windows were when they were last seen.
    frames: HashMap<isize, RECT>,
    /// Windows that the genie knows.
    prepared: HashSet<isize>,
    /// When it was seen last that nothing may be done to windows, since somebody plays or another
    /// one of us still looks after them.
    waits: Option<Instant>,
    hand: Hand,
    /// The slider for the magnification was used in the menu that is open.
    magnifies: bool,
    moved: Option<Moved>,
    began: Instant,
    shown: bool,
    hidden: bool,
    reserve: bool,
    reservation: Option<Reservation>,
    taskbar: Option<taskbar::Hidden>,
    /// Without it nothing of Windows is changed. It goes last.
    guard: Option<Guard>,
    bar: (HWND, u32),
    hooks: Vec<HWINEVENTHOOK>,
    mat: Option<Mat>,
}

impl Dock {
    fn new(overlays: Overlays, config: Config) -> Result<Self> {
        let Overlays { view, menu } = overlays;
        let input = unsafe {
            let instance = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: CLASS,
                ..Default::default()
            };
            ensure!(RegisterClassW(&class) != 0, "the Dock has no window class");
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
                CLASS,
                w!("Dock"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )?
        };
        INPUT.set(input.0 as isize);
        let thumbs = Thumbs::new()?;
        // Each stays in front of the one that owns it.
        overlay::own(view.hwnd, thumbs.hwnd());
        overlay::own(menu.hwnd, view.hwnd);
        overlay::own(input, view.hwnd);
        if let Some(engine) = &config.engine {
            engine.hide_also(&[thumbs.hwnd(), view.hwnd, menu.hwnd, input]);
            let strip: Arc<dyn FrameSource> = engine.strip_feed();
            view.below.set_source(Some(strip));
            let feed: Arc<dyn FrameSource> = engine.feed();
            menu.below.set_source(Some(feed));
        }
        let air = Air::new(thumbs, input, FLY, config.engine.clone());
        let air = Rc::new(RefCell::new(air));
        let follows = air.clone();
        view.update(|view, _, _| {
            view.hears = Some(Rc::new(move |laid| {
                if let Ok(mut air) = follows.try_borrow_mut() {
                    air.hears(laid);
                }
            }));
        });
        let id = input.0 as isize;
        let watcher = Watcher::new(input, SNAPSHOT, CALLS);
        let hook = |first, last| unsafe {
            let how = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
            SetWinEventHook(first, last, None, Some(heard), 0, 0, how)
        };
        let settings = Settings::load();
        let mut own = Self {
            input,
            view,
            menu,
            menu_at: CaptureRect::default(),
            air,
            engine: config.engine,
            watcher,
            loader: Loader::new(move || post(id, DRAWN, 0, 0)),
            metrics: settings.metrics(),
            settings,
            screen: Screen::main(None),
            snapshot: Snapshot::default(),
            items: Vec::new(),
            shelf: Shelf::default(),
            tucked: HashSet::new(),
            starts: Vec::new(),
            calls: HashMap::new(),
            icons: HashMap::new(),
            frames: HashMap::new(),
            prepared: HashSet::new(),
            waits: None,
            hand: Hand::Free,
            magnifies: false,
            moved: None,
            began: Instant::now(),
            shown: false,
            hidden: false,
            reserve: config.reserve,
            reservation: None,
            taskbar: None,
            guard: Guard::new()
                .inspect_err(|error| eprintln!("Windows keeps its taskbar and animations: {error}"))
                .ok(),
            bar: config.bar,
            hooks: vec![
                hook(EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
                hook(EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
            ],
            mat: Mat::new(input, dragged)
                .inspect_err(|error| eprintln!("The Dock takes no files: {error}"))
                .ok(),
        };
        prefs::listen(input);
        own.replace_taskbar();
        own.settle();
        own.make_genie();
        ensure!(
            unsafe { SetTimer(Some(input), TICK, 1000, None) } != 0,
            "the Dock has no clock"
        );
        own.watcher.ask();
        Ok(own)
    }

    fn event(&mut self, msg: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        match msg {
            SNAPSHOT => {
                if let Some(new) = self.watcher.take() {
                    self.look(new);
                }
            }
            CALLS => self.called(w.0 as isize),
            DRAWN => self.drawn(),
            WINDOW => self.window_did(w.0 as isize, l.0 as u32),
            FLY => self.fly(w.0 as isize),
            LANDED => {
                let hwnd = w.0 as isize;
                self.air.borrow_mut().flights.remove(&hwnd);
                // Windows doesn't always do what it was asked to.
                let down = unsafe { IsIconic(HWND(hwnd as *mut _)) }.as_bool();
                self.set_minimised(hwnd, down);
                self.watcher.ask();
                self.refresh();
            }
            TOLD => {
                let news = NEWS.with(|own| std::mem::take(&mut *own.borrow_mut()));
                for told in news {
                    match told {
                        Told::Chose(id) => self.chose(&id),
                        Told::Gone => self.menu_gone(),
                    }
                }
            }
            PLACES => self.settle(),
            prefs::CHANGED => {
                let all = prefs::get();
                let own = &mut self.settings;
                if (own.icons, own.tint) != (all.icons, all.tint) {
                    (own.icons, own.tint) = (all.icons, all.tint);
                    own.save();
                }
                self.refresh();
                self.menu.update(|_, _, cx| cx.notify());
            }
            WM_TIMER => self.timer(w.0),
            WM_HOTKEY | DISMISS => self.dismiss(),
            WM_SETCURSOR => {
                let sizes = matches!(self.hand, Hand::Sizes { .. })
                    || matches!(self.hand, Hand::Free) && self.under() == Some(Key::Line);
                let cursor = if sizes { IDC_SIZENS } else { IDC_ARROW };
                unsafe { SetCursor(LoadCursorW(None, cursor).ok()) };
                return Some(LRESULT(1));
            }
            WM_MOUSEMOVE => self.moves(w.0),
            WM_MOUSELEAVE => self.left(),
            WM_LBUTTONDOWN => self.down(),
            WM_LBUTTONUP => self.up(),
            WM_RBUTTONDOWN | WM_MBUTTONDOWN if self.menu_is_open() => self.down(),
            WM_MBUTTONDOWN if matches!(self.hand, Hand::Free) => {
                if let Some(Key::App(key)) = self.under()
                    && let Some(item) = self.item(&key)
                {
                    apps::open_new_window(&item.app);
                }
            }
            WM_RBUTTONDOWN if matches!(self.hand, Hand::Free) => {
                if let Some(key) = self.under() {
                    self.open_menu(key);
                }
            }
            WM_RBUTTONUP => {
                if let Hand::Menu { since, .. } = self.hand
                    && since.elapsed() > CHOOSES
                {
                    self.choose();
                }
            }
            WM_CAPTURECHANGED if !matches!(self.hand, Hand::Menu { .. }) => self.let_go(),
            _ => return None,
        }
        Some(LRESULT(0))
    }

    // What there is.

    fn look(&mut self, new: Snapshot) {
        self.snapshot = new;
        let air = self.air.clone();
        let known = &mut self.frames;
        let mut alive = HashSet::new();
        for own in self
            .snapshot
            .running
            .iter_mut()
            .flat_map(|own| &mut own.windows)
        {
            // This may be from before the window began to fly.
            if let Some(flight) = air.borrow().flights.get(&own.hwnd) {
                own.minimised = flight.down;
            }
            alive.insert(own.hwnd);
            if !own.minimised
                && let Some(frame) = screen::frame(HWND(own.hwnd as *mut _))
            {
                known.insert(own.hwnd, frame);
            }
        }
        known.retain(|own, _| alive.contains(own));
        self.tucked.retain(|own| alive.contains(own));
        air.borrow_mut()
            .flights
            .retain(|own, _| alive.contains(own));
        let is_open = |app: &App| {
            let mut running = self.snapshot.running.iter();
            running.any(|own| own.app.key == app.key)
        };
        self.starts
            .retain(|(app, since)| !is_open(app) && since.elapsed() < HOPS);
        let active = self.snapshot.active.as_ref();
        self.calls.retain(|key, _| match key {
            Key::App(key) => active.is_none_or(|own| own.0 != *key),
            _ => false,
        });
        self.prepare();
        self.look_around();
        self.refresh();
    }

    fn make_genie(&mut self) {
        let mut air = self.air.borrow_mut();
        if air.genie.is_none() && self.guard.is_some() {
            // It stays away from games, and then Windows animates its windows as always.
            air.genie = genie::Genie::new().ok();
            self.prepared.clear();
            if air.genie.is_none() && genie::game_running() {
                self.waits = Some(Instant::now());
            }
        }
        if let Some(genie) = &mut air.genie {
            genie.effect = if self.settings.genie {
                genie::Effect::Genie
            } else {
                genie::Effect::Scale
            };
        }
        air.keep_genie_out();
    }

    /// Windows no longer animates what the genie does.
    fn prepare(&mut self) {
        let mut air = self.air.borrow_mut();
        let (Some(genie), Some(guard)) = (&mut air.genie, &mut self.guard) else {
            return;
        };
        if self.waits.is_some() {
            return;
        }
        if !guard.has_windows() {
            self.waits = Some(Instant::now());
            return;
        }
        let running = self.snapshot.running.iter();
        let windows = running.flat_map(|own| &own.windows);
        let alive: HashSet<_> = windows.map(|own| own.hwnd).collect();
        let news = alive.difference(&self.prepared).copied();
        let gone = self.prepared.difference(&alive).copied();
        for (own, is_new) in news
            .map(|own| (own, true))
            .chain(gone.map(|own| (own, false)))
            .collect::<Vec<_>>()
        {
            let hwnd = HWND(own as *mut _);
            // The second process hears of it before it is done, and only forgets it after that.
            let done = match is_new {
                true => guard.remember(own).is_ok() && genie.prepare(hwnd).is_ok(),
                false => genie.forget(hwnd).is_ok(),
            };
            if !done && genie::game_running() {
                self.waits = Some(Instant::now());
                return;
            }
            if is_new {
                self.prepared.insert(own);
            } else {
                self.prepared.remove(&own);
                guard.forget(own);
            }
        }
    }

    /// Shows all that is known now.
    fn refresh(&mut self) {
        self.shelf.follow(&self.snapshot);
        self.shelf.0.retain(|own| !self.tucked.contains(own));
        let mut pins = self.settings.pins.clone();
        if let Some(own) = self.moved.as_ref().filter(|own| own.inside) {
            model::pin(&mut pins, &own.app, own.before.as_ref());
        }
        let starts: Vec<_> = self.starts.iter().map(|own| own.0.clone()).collect();
        self.items = model::items(&pins, &self.snapshot, &starts);
        if let Some(own) = self.moved.as_ref().filter(|own| !own.inside) {
            self.items
                .retain(|item| item.app.key != own.app.key || item.running.is_some());
        }
        let cells = self.items.len() + self.shelf.0.len() + 1;
        let room = f64::from(self.screen.width()) / self.screen.scale - 24.;
        let metrics = self.settings.metrics().fit(cells as f64, 1., room);
        let resized = metrics != self.metrics || !self.shown;
        self.metrics = metrics;
        let faces = self.faces();
        if !self.shown {
            let ready = self.icons.values().all(|own| own.drawn.is_some());
            if self.items.is_empty() || !ready && self.began.elapsed() < PATIENCE {
                return;
            }
        }
        self.air.borrow_mut().thumbs.keep(&self.shelf.0);
        let (now, scale) = (Instant::now(), self.screen.scale);
        let hops: Vec<_> = self
            .items
            .iter()
            .map(|own| (own.key(), self.hops(own)))
            .collect();
        self.view.update(|view, _, cx| {
            view.set_metrics(metrics, scale);
            view.show(faces, now);
            for (key, hops) in hops {
                view.hop(&key, hops, now);
            }
            cx.notify();
        });
        if !self.shown {
            self.shown = true;
            self.reveal();
        }
        if resized && !matches!(self.hand, Hand::Sizes { .. }) {
            self.reserve_room();
        }
    }

    fn hops(&self, item: &Item) -> Option<Hops> {
        if self.starts.iter().any(|own| own.0.key == item.app.key) {
            Some(Hops::Starts)
        } else {
            let since = self.calls.get(&item.key())?;
            (since.elapsed() < CALLING).then_some(Hops::Calls)
        }
    }

    fn faces(&mut self) -> Vec<Face> {
        let line = Face {
            key: Key::Line,
            name: Default::default(),
            art: None,
            kind: Kind::Line,
            runs: false,
        };
        let mut all = Vec::new();
        for item in self.items.clone() {
            all.push(Face {
                key: item.key(),
                name: item.app.name.clone().into(),
                art: self.icon(self.subject(&item)),
                kind: Kind::App { squared: true },
                runs: item.runs() && !self.starts.iter().any(|own| own.0.key == item.app.key),
            });
        }
        all.push(line);
        for hwnd in self.shelf.0.clone() {
            let Some((item, title)) = self.owner(hwnd) else {
                continue;
            };
            let badge = self.icon(self.subject(&item));
            let mut air = self.air.borrow_mut();
            let size = air.thumbs.size(hwnd).unwrap_or((1470., 956.));
            all.push(Face {
                key: Key::Window(hwnd),
                name: title.into(),
                art: None,
                kind: Kind::Window {
                    size,
                    badge,
                    flies: air.flights.contains_key(&hwnd),
                },
                runs: false,
            });
        }
        let full = self.snapshot.bin.items > 0;
        // The other one is ready for when that changes.
        self.icon(Subject::Trash { full: !full });
        all.push(Face {
            key: Key::Trash,
            name: "Trash".into(),
            art: self.icon(Subject::Trash { full }),
            kind: Kind::App { squared: false },
            runs: false,
        });
        // What is dragged out may come back.
        if self.moved.is_none() {
            self.icons
                .retain(|_, own| std::mem::replace(&mut own.used, false));
        }
        all
    }

    fn subject(&self, item: &Item) -> Subject {
        if item.is_finder() {
            Subject::Finder
        } else {
            Subject::app(&item.app)
        }
    }

    fn item(&self, key: &str) -> Option<&Item> {
        self.items.iter().find(|own| own.app.key.0 == key)
    }

    /// The app of a window, and what the window is called.
    fn owner(&self, hwnd: isize) -> Option<(Item, String)> {
        self.items.iter().find_map(|item| {
            let window = item.windows().iter().find(|own| own.hwnd == hwnd)?;
            let title = if window.title.is_empty() {
                &item.app.name
            } else {
                &window.title
            };
            Some((item.clone(), title.clone()))
        })
    }

    fn style(&self) -> Style {
        let side = |points: f64| ((points * self.screen.scale).round() as u32).max(1);
        Style {
            look: self.settings.look(),
            small: side(self.metrics.art()),
            // All sizes are seen while the slider moves, and the largest does for each of them.
            large: if self.magnifies {
                let most = Metrics {
                    large: *TILES.end(),
                    ..self.metrics
                };
                Some(side(most.large_art()))
            } else {
                (self.metrics.large > self.metrics.tile).then(|| side(self.metrics.large_art()))
            },
        }
    }

    /// The icon as it is known now. Another one is drawn if this isn't how it should be.
    fn icon(&mut self, subject: Subject) -> Option<Rc<Art>> {
        let style = self.style();
        let known = self.icons.get_mut(&subject);
        let still = matches!(self.hand, Hand::Sizes { .. });
        match known {
            Some(own) => {
                own.used = true;
                if own.asked != style && !still {
                    own.asked = style;
                    self.loader.ask(subject, style);
                }
                own.drawn.as_ref().map(|own| own.0.clone())
            }
            None => {
                self.loader.ask(subject.clone(), style);
                let known = Known {
                    asked: style,
                    used: true,
                    drawn: None,
                };
                self.icons.insert(subject, known);
                None
            }
        }
    }

    fn drawn(&mut self) {
        for own in self.loader.take() {
            // One in another look or size may be on its way already.
            if let Some(known) = self.icons.get_mut(&own.subject)
                && known.asked == own.style
            {
                let art = Art::new(&own.small, own.large.as_ref());
                known.drawn = Some((art, own.small));
            }
        }
        self.refresh();
    }

    // Where it is.

    /// Goes to its place on the screen, which may have changed.
    fn settle(&mut self) {
        let taskbar = self.taskbar.is_none().then(taskbar::top).flatten();
        let screen = Screen::main(taskbar);
        if screen != self.screen {
            self.dismiss();
            self.let_go();
            self.screen = screen;
        }
        let place = self.screen.bottom(HIGH);
        {
            let mut air = self.air.borrow_mut();
            (air.place, air.scale) = (place, self.screen.scale);
            let _ = air.thumbs.put(place);
        }
        self.view.below.set_place(place);
        let how = SWP_NOACTIVATE | SWP_NOZORDER;
        if let Err(error) = overlay::put(self.view.hwnd, None, place, how) {
            eprintln!("The Dock can't be moved: {error}");
        }
        self.reserve_room();
        if self.shown {
            self.refresh();
        }
    }

    fn reserve_room(&mut self) {
        if !self.reserve || self.settings.hides {
            self.reservation = None;
            return;
        }
        if self.reservation.is_none() {
            self.reservation = Reservation::register(self.input, Edge::Bottom)
                .inspect_err(|error| eprintln!("{error}"))
                .ok();
        }
        let high = (self.metrics.high() + view::BELOW) * self.screen.scale;
        if let Some(own) = &mut self.reservation {
            let _ = own.place(high.round() as i32);
        }
    }

    fn replace_taskbar(&mut self) {
        if !self.settings.replaces {
            self.taskbar = None;
        } else if self.taskbar.is_none() {
            let hidden = self.guard.as_ref().map(taskbar::Hidden::new);
            self.taskbar = hidden.and_then(|own| {
                own.inspect_err(|error| eprintln!("The taskbar stays: {error}"))
                    .ok()
            });
        }
    }

    /// Something may fill the screen now, or no longer.
    fn look_around(&mut self) {
        let hidden = screen::is_filled(self.screen.whole);
        if hidden != self.hidden {
            self.hidden = hidden;
            self.reveal();
        }
    }

    fn reveal(&mut self) {
        let seen = self.shown && !self.hidden;
        let thumbs = {
            let mut air = self.air.borrow_mut();
            air.gone = !seen;
            if !seen {
                air.set_strip(CaptureRect::default());
            }
            air.thumbs.hwnd()
        };
        if !seen {
            self.dismiss();
            self.let_go();
        }
        let how = if seen { SW_SHOWNA } else { SW_HIDE };
        for own in [thumbs, self.view.hwnd, self.input] {
            unsafe {
                let _ = ShowWindow(own, how);
            }
        }
        if seen {
            unsafe {
                let how = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
                let _ = SetWindowPos(thumbs, Some(HWND_TOPMOST), 0, 0, 0, 0, how);
            }
            let away = self.settings.hides;
            self.view.update(|view, _, cx| {
                view.set_away(away, Instant::now());
                cx.notify();
            });
        }
    }

    fn timer(&mut self, id: usize) {
        if id != TICK {
            unsafe {
                let _ = KillTimer(Some(self.input), id);
            }
        }
        match id {
            TICK => self.tick(),
            HOLDS => {
                if let Hand::Presses { key, .. } = &self.hand {
                    let key = key.clone();
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    self.open_menu(key);
                }
            }
            COMES => self.set_away(false),
            LEAVES if matches!(self.hand, Hand::Free) => self.set_away(self.settings.hides),
            _ => {}
        }
    }

    fn tick(&mut self) {
        if let Some(own) = &self.taskbar {
            own.keep();
        }
        if self.waits.is_some_and(|own| own.elapsed() >= RETRIES) {
            self.waits = None;
            if self.air.borrow().genie.is_none() {
                self.make_genie();
            }
            self.prepare();
        }
        self.look_around();
        let front = unsafe { GetForegroundWindow() };
        if self.frames.contains_key(&(front.0 as isize))
            && let Some(frame) = screen::frame(front)
        {
            self.frames.insert(front.0 as isize, frame);
        }
        let before = self.starts.len();
        self.starts.retain(|own| own.1.elapsed() < HOPS);
        let mut calls = self.calls.values().map(Instant::elapsed);
        let quiet = calls.any(|own| (CALLING..CALLING * 2).contains(&own));
        if !self.shown || before != self.starts.len() || quiet {
            self.refresh();
        }
    }

    fn set_away(&mut self, away: bool) {
        self.view.update(|view, _, cx| {
            view.set_away(away, Instant::now());
            cx.notify();
        });
    }

    // Windows that come and go.

    fn window_did(&mut self, hwnd: isize, event: u32) {
        let is_known = self.owner(hwnd).is_some();
        match event {
            EVENT_SYSTEM_MOVESIZEEND if is_known => {
                if let Some(frame) = screen::frame(HWND(hwnd as *mut _)) {
                    self.frames.insert(hwnd, frame);
                }
            }
            EVENT_SYSTEM_MINIMIZESTART if self.tucked.contains(&hwnd) => {
                self.set_minimised(hwnd, true);
                self.refresh();
            }
            EVENT_SYSTEM_MINIMIZESTART if is_known => {
                self.set_minimised(hwnd, true);
                self.shelf.add(hwnd);
                let frame = self.frames.get(&hwnd).copied();
                let seen = self.shown && !self.hidden;
                {
                    let mut air = self.air.borrow_mut();
                    if air.genie.is_some() && seen && frame.is_some() {
                        let flight = Flight {
                            down: true,
                            waits: frame,
                        };
                        air.flights.insert(hwnd, flight);
                    }
                }
                self.refresh();
            }
            EVENT_SYSTEM_MINIMIZEEND if is_known => {
                self.tucked.remove(&hwnd);
                let rises = {
                    let mut air = self.air.borrow_mut();
                    let rises = air.flights.get(&hwnd).is_some_and(|own| !own.down);
                    if !rises {
                        air.flights.remove(&hwnd);
                    }
                    rises
                };
                if !rises {
                    self.set_minimised(hwnd, false);
                    self.shelf.remove(hwnd);
                    self.refresh();
                }
            }
            _ => {}
        }
    }

    fn set_minimised(&mut self, hwnd: isize, minimised: bool) {
        let all = self.snapshot.running.iter_mut();
        for own in all.flat_map(|own| &mut own.windows) {
            if own.hwnd == hwnd {
                own.minimised = minimised;
            }
        }
    }

    /// There is a place for a window now.
    fn fly(&mut self, hwnd: isize) {
        let mut air = self.air.borrow_mut();
        let Some(to) = air.places.get(&hwnd).copied() else {
            return;
        };
        let from = air.flights.get_mut(&hwnd).and_then(|own| own.waits.take());
        if let (Some(from), Some(genie)) = (from, &air.genie) {
            let done = lands(self.input, hwnd);
            genie.minimise(HWND(hwnd as *mut _), from, to, done);
        }
    }

    /// Lets a window out of the Dock.
    fn restore(&mut self, hwnd: isize) {
        let to = self.air.borrow().places.get(&hwnd).copied();
        let ready = self.air.borrow().genie.is_some() && !genie::game_running();
        let Some(to) = to.filter(|_| ready) else {
            return apps::show(hwnd);
        };
        let flight = Flight {
            down: false,
            waits: None,
        };
        self.air.borrow_mut().flights.insert(hwnd, flight);
        self.view
            .update(|view, _, _| view.empty(&Key::Window(hwnd)));
        self.set_minimised(hwnd, false);
        self.shelf.remove(hwnd);
        self.refresh();
        let air = self.air.borrow();
        if let Some(genie) = &air.genie {
            genie.restore(HWND(hwnd as *mut _), to, true, lands(self.input, hwnd));
        }
    }

    fn called(&mut self, hwnd: isize) {
        if let Some((item, _)) = self.owner(hwnd)
            && self.snapshot.active.as_ref() != Some(&item.app.key)
        {
            // It is told again and again, as long as the button of the app would flash.
            let mut is_new = false;
            self.calls.entry(item.key()).or_insert_with(|| {
                is_new = true;
                Instant::now()
            });
            if is_new {
                self.refresh();
            }
        }
    }

    // The pointer.

    fn pointer(&self) -> (i32, i32) {
        #[cfg(test)]
        if let Some(own) = *live::POINTER.lock().unwrap() {
            return own;
        }
        let own = unsafe { GetMessagePos() };
        (i32::from(own as i16), i32::from((own >> 16) as i16))
    }

    /// The pointer in points of the window that the Dock is drawn in, from its middle.
    fn along(&self, x: i32) -> f64 {
        let place = self.air.borrow().place;
        (f64::from(x - place.x) - f64::from(place.w) / 2.) / self.screen.scale
    }

    fn under(&self) -> Option<Key> {
        let x = self.along(self.pointer().0);
        let own = self.view.update(|view, _, _| view.at(x, Instant::now()));
        own.flatten().map(|own| own.0)
    }

    fn point(&mut self, x: Option<i32>) {
        let x = x.map(|x| self.along(x));
        self.view.update(|view, _, cx| {
            view.point(x, Instant::now());
            cx.notify();
        });
    }

    fn moves(&mut self, mut buttons: usize) {
        // A fast mouse tells more often than anything can be drawn.
        let mut next = MSG::default();
        unsafe {
            let (first, how) = (WM_MOUSEMOVE, PM_REMOVE);
            while PeekMessageW(&mut next, Some(self.input), first, first, how).as_bool() {
                buttons = next.wParam.0;
            }
        }
        let holds = matches!(
            self.hand,
            Hand::Presses { .. } | Hand::Carries { .. } | Hand::Sizes { .. }
        );
        if holds && buttons & MK_LBUTTON.0 as usize == 0 {
            // It was let go where nobody told the Dock.
            self.let_go();
        }
        let (x, y) = self.pointer();
        let far = (4. * self.screen.scale) as i32;
        match &self.hand {
            Hand::Free => {
                let mut leaves = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: self.input,
                    dwHoverTime: 0,
                };
                unsafe {
                    // The pointer of a test isn't where Windows would look for it.
                    if !cfg!(test) {
                        let _ = TrackMouseEvent(&mut leaves);
                    }
                    let _ = KillTimer(Some(self.input), LEAVES);
                    if self.settings.hides {
                        SetTimer(Some(self.input), COMES, WAITS.as_millis() as u32, None);
                    }
                }
                self.point(Some(x));
            }
            Hand::Presses { key, from } => {
                let (key, from) = (key.clone(), *from);
                if (x - from.0).abs().max((y - from.1).abs()) > far {
                    self.pick_up(&key, from);
                }
            }
            Hand::Carries { .. } => self.carry(x, y),
            Hand::Sizes { from, tile } => {
                let more = f64::from(from - y) / self.screen.scale / 1.25;
                let tile = (tile + more).round().clamp(*TILES.start(), *TILES.end());
                if tile != self.settings.tile {
                    self.settings.tile = tile;
                    self.refresh();
                }
            }
            Hand::Menu { .. } => {
                let to = self.in_menu(x, y);
                let slides = self.menu.update(|menu, _, cx| menu.slide(to, cx));
                if let Some(Some(part)) = slides {
                    self.magnify(part);
                    if buttons & MK_LBUTTON.0 as usize == 0 {
                        self.magnified();
                    }
                } else {
                    self.menu
                        .update(|menu, window, cx| menu.point(to, window, cx));
                }
            }
        }
    }

    fn left(&mut self) {
        if matches!(self.hand, Hand::Free | Hand::Presses { .. }) {
            self.point(None);
            if self.settings.hides {
                unsafe {
                    let _ = KillTimer(Some(self.input), COMES);
                    SetTimer(Some(self.input), LEAVES, WAITS.as_millis() as u32, None);
                }
            }
        }
    }

    fn down(&mut self) {
        let (x, y) = self.pointer();
        if let Hand::Menu { .. } = self.hand {
            let to = self.in_menu(x, y);
            if let Some(Some(part)) = self.menu.update(|menu, _, cx| menu.grab(to, cx)) {
                self.magnify(part);
            } else if self.menu.update(|menu, _, _| menu.covers(to)) != Some(true) {
                self.dismiss();
            }
            return;
        }
        let Some(key) = self.under() else { return };
        unsafe { SetCapture(self.input) };
        if key == Key::Line {
            self.air.borrow_mut().grab();
            self.hand = Hand::Sizes {
                from: y,
                tile: self.settings.tile,
            };
            return;
        }
        self.press(Some(key.clone()));
        self.hand = Hand::Presses { key, from: (x, y) };
        unsafe {
            SetTimer(Some(self.input), HOLDS, HOLD.as_millis() as u32, None);
        }
    }

    fn up(&mut self) {
        match std::mem::replace(&mut self.hand, Hand::Free) {
            Hand::Free => {}
            Hand::Menu { key, since } => {
                self.hand = Hand::Menu { key, since };
                if !self.magnified() {
                    self.choose();
                }
            }
            Hand::Presses { key, .. } => {
                let same = self.under().as_ref() == Some(&key);
                self.release();
                if same {
                    self.click(&key);
                }
            }
            Hand::Carries { .. } => {
                self.drop_it();
                self.release();
            }
            Hand::Sizes { .. } => {
                self.settings.save();
                self.release();
                self.refresh();
                self.reserve_room();
            }
        }
    }

    fn press(&mut self, key: Option<Key>) {
        self.view.update(|view, _, cx| {
            view.press(key);
            cx.notify();
        });
    }

    /// The button was let go.
    fn release(&mut self) {
        self.press(None);
        self.air.borrow_mut().let_go();
        unsafe {
            let _ = KillTimer(Some(self.input), HOLDS);
            let _ = ReleaseCapture();
        }
    }

    /// Something took the mouse away.
    fn let_go(&mut self) {
        if matches!(self.hand, Hand::Free | Hand::Menu { .. }) {
            return;
        }
        if let Hand::Sizes { .. } = self.hand {
            return self.up();
        }
        self.hand = Hand::Free;
        self.moved = None;
        self.view.update(|view, _, _| {
            view.carry(None);
            view.set_quiet(false);
        });
        self.release();
        self.refresh();
    }

    fn click(&mut self, key: &Key) {
        match key {
            Key::Line => {}
            Key::Trash => apps::open_bin(),
            Key::Window(hwnd) => self.restore(*hwnd),
            Key::App(key) => {
                let Some(item) = self.item(key).cloned() else {
                    return;
                };
                let down = |key| unsafe { GetKeyState(i32::from(key)) } < 0;
                if down(VK_CONTROL.0) {
                    return apps::reveal(&item.app);
                }
                match &item.running {
                    None => self.start(&item.app),
                    Some(running) => self.bring(running),
                }
            }
        }
    }

    fn start(&mut self, app: &App) {
        self.starts.retain(|own| own.0.key != app.key);
        self.starts.push((app.clone(), Instant::now()));
        self.refresh();
        apps::open(app);
    }

    /// Windows that are minimised stay so, unless there are no others. All that were hidden come
    /// back together.
    fn bring(&mut self, running: &Running) {
        let windows = || running.windows.iter().map(|own| own.hwnd);
        let hidden: Vec<_> = windows().filter(|own| self.tucked.contains(own)).collect();
        match running.windows.first() {
            _ if !hidden.is_empty() => apps::show_all(hidden),
            Some(last) if running.windows.iter().all(|own| own.minimised) => {
                self.restore(last.hwnd);
            }
            _ => apps::bring_forward(running),
        }
    }

    // Icons in the hand.

    fn pick_up(&mut self, key: &Key, from: (i32, i32)) {
        let Key::App(id) = key else { return };
        let Some(item) = self.item(id).filter(|own| !own.is_finder()).cloned() else {
            return;
        };
        let place = self.view.update(|view, _, _| view.place(key)).flatten();
        let subject = self.subject(&item);
        let art = self.icons.get(&subject).and_then(|own| own.drawn.as_ref());
        let (Some((middle, _)), Some((_, art))) = (place, art) else {
            return;
        };
        let Ok(window) = Carried::new(art, self.view.hwnd) else {
            return;
        };
        let scale = self.screen.scale;
        let around = self.air.borrow().place;
        let x = around.x + (around.w as i32) / 2 + (middle * scale) as i32;
        let high = (view::BELOW + self.metrics.high() / 2.) * scale;
        let y = self.screen.floor - high as i32;
        unsafe {
            let _ = KillTimer(Some(self.input), HOLDS);
        }
        self.air.borrow_mut().grab();
        self.hand = Hand::Carries {
            app: Box::new(item.app),
            window: Box::new(window),
            grab: (x - from.0, y - from.1),
        };
        let key = key.clone();
        self.view.update(|view, _, cx| {
            view.press(None);
            view.set_quiet(true);
            view.point(None, Instant::now());
            view.carry(Some(key));
            cx.notify();
        });
        let (x, y) = self.pointer();
        self.carry(x, y);
    }

    fn carry(&mut self, x: i32, y: i32) {
        let Hand::Carries { app, window, grab } = &self.hand else {
            return;
        };
        let (x, y) = (x + grab.0, y + grab.1);
        window.follow(x, y);
        let app = App::clone(app);
        let up = f64::from(self.screen.floor - y) / self.screen.scale;
        let inside = up < self.metrics.high() + view::BELOW + self.metrics.tile * 0.6;
        let along = self.along(x);
        let own = Key::App(app.key.0.clone());
        // The first one whose middle is on the right of it comes after it.
        let before = self
            .view
            .update(|view, _, _| {
                let others = self.items.iter().skip(1).filter(|item| item.key() != own);
                let mut others = others.map(|item| (item, view.rests(&item.key(), Instant::now())));
                let next = others.find(|(_, middle)| middle.is_some_and(|own| own > along));
                next.map(|(item, _)| item.app.key.clone())
            })
            .flatten();
        let same = self
            .moved
            .as_ref()
            .is_some_and(|own| own.before == before && own.inside == inside);
        if !same {
            self.moved = Some(Moved {
                app,
                before,
                inside,
            });
            self.refresh();
        }
    }

    fn drop_it(&mut self) {
        if let Some(own) = self.moved.take() {
            if own.inside {
                model::pin(&mut self.settings.pins, &own.app, own.before.as_ref());
            } else {
                self.settings.pins.retain(|pin| pin.key != own.app.key);
            }
            self.settings.save();
        }
        self.view.update(|view, _, _| {
            view.carry(None);
            view.set_quiet(false);
        });
        self.refresh();
    }

    fn dragged(&mut self, told: drops::Told) -> bool {
        if !matches!(self.hand, Hand::Free) {
            return false;
        }
        let mat = self.air.borrow().mat;
        let x = match &told {
            drops::Told::Over(at) | drops::Told::Dropped(at, _) => Some(*at),
            drops::Told::Left => None,
        };
        let x = x.filter(|at| mat.has(*at)).map(|at| at.0);
        let own = x.map(|x| self.along(x)).and_then(|x| {
            let own = self.view.update(|view, _, _| view.at(x, Instant::now()));
            own.flatten().map(|own| own.0)
        });
        let own = own.filter(|own| match own {
            Key::App(key) => self.item(key).is_some_and(|own| !own.is_finder()),
            own => *own == Key::Trash,
        });
        let takes = own.is_some();
        if let drops::Told::Dropped(_, files) = told {
            match own {
                Some(Key::App(key)) => {
                    if let Some(item) = self.item(&key) {
                        apps::open_with(&item.app, &files);
                    }
                }
                Some(_) => apps::bin_files(&files),
                None => {}
            }
            self.press(None);
            self.point(None);
            self.left();
            return takes;
        }
        if x.is_some() && self.settings.hides {
            self.set_away(false);
        }
        self.press(own);
        self.point(x);
        if x.is_none() {
            self.left();
        }
        takes
    }

    // Menus.

    fn menu_is_open(&self) -> bool {
        matches!(self.hand, Hand::Menu { .. })
    }

    fn in_menu(&self, x: i32, y: i32) -> gpui::Point<gpui::Pixels> {
        let own = |v: i32| px((f64::from(v) / self.screen.scale) as f32);
        at(own(x - self.menu_at.x), own(y - self.menu_at.y))
    }

    fn menu_of(&self, key: &Key) -> Option<Menu> {
        Some(match key {
            Key::Line => menus::of_dock(&self.settings),
            Key::Trash => menus::of_trash(self.snapshot.bin.items > 0),
            Key::Window(_) => menus::of_window(),
            Key::App(key) => {
                let item = self.item(key)?;
                let force = unsafe { GetKeyState(i32::from(VK_MENU.0)) } < 0;
                menus::of_app(item, apps::opens_at_login(&item.app), force)
            }
        })
    }

    fn open_menu(&mut self, key: Key) {
        let Some(menu) = self.menu_of(&key) else {
            return;
        };
        let place = self.view.update(|view, _, _| view.place(&key)).flatten();
        let Some((middle, size)) = place else { return };
        let room = self
            .menu
            .update(|_, window, _| MenuView::room(&menu, window));
        let Some(room) = room else { return };
        unsafe {
            let _ = KillTimer(Some(self.input), HOLDS);
        }
        let (scale, whole) = (self.screen.scale, self.screen.whole);
        let pixels = |own: f64| (own * scale).round() as i32;
        let around = self.air.borrow().place;
        let x = around.x + (around.w as i32) / 2 + pixels(middle);
        // Above the glass, or above an icon that is higher than that.
        let icon = self.metrics.under() + size;
        let up = view::BELOW + self.metrics.high().max(icon) + view::TIP;
        let y = self.screen.floor - pixels(up);
        let mut left = x - pixels(f64::from(LEAD + AROUND));
        let right = x + pixels(f64::from(room.wide - LEAD + room.beside + AROUND));
        if right > whole.right {
            // It moves to the left, and what opens beside it goes there too.
            left -= right - whole.right + pixels(room.beside.into());
        }
        let high = f64::from(room.high + AROUND) + TAIL.high;
        let top = (y - pixels(high)).max(whole.top);
        let own = CaptureRect {
            x: left.max(whole.left),
            y: top,
            w: (right.min(whole.right) - left.max(whole.left)) as u32,
            h: (y + pixels(AROUND.into()).min(pixels(up)) - top) as u32,
        };
        self.menu_at = own;
        self.menu.below.set_place(own);
        if let Some(engine) = &self.engine
            && let Err(error) = engine.capture_now(Reader::Dock, own, true)
        {
            eprintln!("The menu has no glass: {error}");
        }
        let how = SWP_NOACTIVATE | SWP_NOZORDER;
        let _ = overlay::put(self.menu.hwnd, None, own, how);
        let tip = self.in_menu(x, y);
        self.menu.update(|view, window, cx| {
            view.present(&menu, tip, window);
            cx.notify();
        });
        self.view.update(|view, _, cx| {
            view.set_quiet(true);
            view.press(Some(key.clone()));
            cx.notify();
        });
        self.hand = Hand::Menu {
            key,
            since: Instant::now(),
        };
        self.air.borrow_mut().grab();
        unsafe {
            let _ = ShowWindow(self.menu.hwnd, SW_SHOWNA);
            let _ = RegisterHotKey(
                Some(self.input),
                1,
                HOT_KEY_MODIFIERS(0),
                u32::from(VK_ESCAPE.0),
            );
            let _ = PostMessageW(Some(self.bar.0), self.bar.1, WPARAM(0), LPARAM(0));
        }
    }

    /// Magnifies this much from now on, and shows it in the part of the Dock beside the menu.
    fn magnify(&mut self, part: f64) {
        let before = self.settings.metrics();
        self.settings.magnify(part);
        let own = self.settings.metrics();
        let changes = (own.large > own.tile) != (before.large > before.tile);
        self.magnifies = true;
        if own != before {
            self.refresh();
        }
        let far = 2.5 * self.metrics.cell();
        let left = self.along(self.menu_at.x) - far;
        let right = self.along(self.menu_at.x + self.menu_at.w as i32) + far;
        let menu = changes.then(|| menus::of_dock(&self.settings));
        self.view.update(|view, _, cx| {
            let now = Instant::now();
            let (first, last) = view.ends(now);
            view.fix(Some(Key::Line), now);
            let at = if left < first && right <= last {
                right
            } else {
                left
            };
            view.show_at(at.max(first).min(last), now);
            cx.notify();
        });
        if let Some(menu) = menu {
            self.menu
                .update(|view, window, _| view.renew(&menu, window));
        }
    }

    /// The slider was let go, if there was one in the hand.
    fn magnified(&mut self) -> bool {
        let done = self.menu.update(|menu, _, _| menu.let_go()) == Some(true);
        if done {
            self.settings.save();
        }
        done
    }

    fn choose(&mut self) {
        let (x, y) = self.pointer();
        let to = self.in_menu(x, y);
        self.menu
            .update(|menu, window, cx| menu.choose(to, window, cx));
    }

    fn dismiss(&mut self) {
        if self.menu_is_open() {
            self.menu.update(|menu, _, cx| menu.dismiss(cx));
            self.give_back();
        }
    }

    /// The menu still fades, but it no longer takes the mouse.
    fn give_back(&mut self) {
        // The Escape key also closes it while the slider is in the hand.
        self.magnified();
        self.hand = Hand::Free;
        if std::mem::take(&mut self.magnifies) {
            self.refresh();
        }
        unsafe {
            let _ = UnregisterHotKey(Some(self.input), 1);
        }
        self.air.borrow_mut().let_go();
        let over = {
            let (_, y) = self.pointer();
            let high = (self.metrics.high() + view::BELOW) * self.screen.scale;
            y > self.screen.floor - high as i32
        };
        self.view.update(|view, _, cx| {
            view.set_quiet(false);
            view.press(None);
            view.fix(None, Instant::now());
            if !over {
                view.point(None, Instant::now());
            }
            cx.notify();
        });
        if !over {
            self.left();
        }
    }

    fn menu_gone(&mut self) {
        // Another one may be open again.
        if self.menu_is_open() {
            return;
        }
        unsafe {
            let _ = ShowWindow(self.menu.hwnd, SW_HIDE);
        }
        self.menu.below.release_texture();
        overlay::rest(self.menu.hwnd);
        if let Some(engine) = &self.engine {
            engine.set_active(Reader::Dock, false);
        }
    }

    fn chose(&mut self, id: &str) {
        let Hand::Menu { key, .. } = &self.hand else {
            return;
        };
        let key = key.clone();
        self.give_back();
        let Some(act) = Act::from_id(id) else { return };
        match key {
            Key::Line => self.change(act),
            Key::Trash => match act {
                Act::Empty => apps::empty_bin(),
                _ => apps::open_bin(),
            },
            Key::Window(hwnd) => match act {
                Act::Close => {
                    let _ = win_ops::close_window(hwnd);
                }
                _ => self.restore(hwnd),
            },
            Key::App(key) => {
                if let Some(item) = self.item(&key).cloned() {
                    self.act(act, &item);
                }
            }
        }
    }

    fn act(&mut self, act: Act, item: &Item) {
        let app = &item.app;
        match (act, &item.running) {
            (Act::Open, _) => self.start(app),
            (Act::NewWindow, _) => apps::open_new_window(app),
            (Act::Show(hwnd), _) if self.shelf.0.contains(&hwnd) => self.restore(hwnd),
            (Act::Show(hwnd), _) => apps::show(hwnd),
            (Act::Hide, Some(running)) => {
                let windows = running.windows.iter().filter(|own| !own.minimised);
                self.tucked.extend(windows.map(|own| own.hwnd));
                apps::hide(running);
            }
            (Act::Quit, Some(running)) => apps::quit(running),
            (Act::ForceQuit, _) => apps::force_quit(&app.key, &self.snapshot.running),
            (Act::Reveal, _) => apps::reveal(app),
            (Act::Login, _) => {
                apps::set_opens_at_login(app, !apps::opens_at_login(app));
            }
            (Act::Pin, _) => {
                if self.settings.is_pinned(&app.key) {
                    self.settings.pins.retain(|own| own.key != app.key);
                } else {
                    model::pin(&mut self.settings.pins, app, None);
                }
                self.settings.save();
                self.refresh();
            }
            _ => {}
        }
    }

    /// Changes the Dock itself.
    fn change(&mut self, act: Act) {
        let own = &mut self.settings;
        match act {
            Act::Hiding => own.hides = !own.hides,
            Act::Magnification(on) => own.magnifies = on,
            Act::Genie(on) => own.genie = on,
            Act::Look(at) => own.icons = Icons::ALL[at.min(Icons::ALL.len() - 1)].0,
            Act::Tint(at) => own.tint = TINTS[at.min(TINTS.len() - 1)].1,
            Act::Taskbar => own.replaces = !own.replaces,
            Act::Appearance => return crate::appearance::show(&self.view.app),
            _ => return,
        }
        own.save();
        prefs::change(|all| (all.icons, all.tint) = (own.icons, own.tint));
        self.make_genie();
        self.replace_taskbar();
        self.settle();
        self.set_away(self.settings.hides);
    }
}

/// What the genie calls at the end, maybe from inside of something else.
fn lands(input: HWND, window: isize) -> genie::Done {
    let input = input.0 as isize;
    Box::new(move || post(input, LANDED, window as usize, 0))
}

impl Drop for Dock {
    fn drop(&mut self) {
        self.view.update(|view, _, _| view.hears = None);
        self.reservation = None;
        self.taskbar = None;
        self.air.borrow_mut().genie = None;
        self.guard = None;
        self.mat = None;
        self.hand = Hand::Free;
        unsafe {
            for own in self.hooks.drain(..) {
                let _ = UnhookWinEvent(own);
            }
            for own in [self.menu.hwnd, self.view.hwnd] {
                let _ = ShowWindow(own, SW_HIDE);
                overlay::own(own, HWND::default());
            }
            let _ = UnregisterHotKey(Some(self.input), 1);
            prefs::leave(self.input);
            let _ = DestroyWindow(self.input);
        }
        INPUT.set(0);
    }
}
