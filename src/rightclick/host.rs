//! Shows the menu of a right click in Explorer. Explorer stays in front and keeps the keyboard, so
//! what is selected there stays as it was, and this window never becomes the active one.
use super::{Event, Item, Listener, Menu, Session, Submenu};
use crate::{
    backdrop::{BackdropEngine, CaptureRect},
    overlay::{self, FrameSource, Overlay, StageBelow},
    rightclick::context::{ContextMenu, Wants},
};
use gpui::{
    AppContext as _, AsyncApp, Context, Entity, IntoElement, ParentElement as _, Pixels, Point,
    Render, Styled as _, Window, canvas, div, point, px,
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    io,
    rc::Rc,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use uiui::{MenuItem, Symbol};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, VIRTUAL_KEY, VK_ESCAPE, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
        },
        Shell::{DefSubclassProc, SetWindowSubclass},
        WindowsAndMessaging::{
            GWL_EXSTYLE, GetCursorPos, GetWindowLongPtrW, HWND_TOPMOST, KillTimer, MA_NOACTIVATE,
            MONITORINFOF_PRIMARY, PostMessageW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
            SetTimer, SetWindowLongPtrW, ShowWindow, WM_MOUSEACTIVATE, WS_EX_LAYERED,
            WS_EX_NOACTIVATE, WS_EX_TRANSPARENT,
        },
    },
};

/// What puts the menu away. The buttons only do so beside it.
const KEYS: [VIRTUAL_KEY; 4] = [VK_ESCAPE, VK_LBUTTON, VK_RBUTTON, VK_MBUTTON];

const NATIVE: &str = "native";
const ASK: &str = "ask";
/// The message says this instead of a menu when somebody chose "Ask Siri".
pub const ASKED: usize = usize::MAX;
/// The part of the screen that the menu and those beside it may use, in points. A window as large
/// as the screen would cost many times the memory.
const ROOM: (f32, f32) = (960., 900.);
/// Where in it the pointer is: most of a menu is to the right of it, and below.
const BEFORE: (f32, f32) = (330., 90.);
/// How far from there it may be when the button goes up.
const SLIP: f32 = 80.;

/// In the order and with the words of Windows, and the looks of a Mac.
fn convert(menu: &Menu) -> uiui::Menu {
    menu.items
        .split(|own| *own == Item::Line)
        .filter(|own| !own.is_empty())
        .fold(uiui::Menu::new(), |all, items| {
            all.section(items.iter().filter_map(row).collect::<Vec<_>>())
        })
}

fn row(own: &Item) -> Option<MenuItem> {
    let Item::Row {
        id,
        label,
        shortcut,
        verb,
        enabled,
        checked,
        submenu,
        ..
    } = own
    else {
        return None;
    };
    let mut item = MenuItem::new(id.to_string(), label.clone()).checked(*checked);
    let symbol = match verb.to_ascii_lowercase().as_str() {
        "copy" => Some(Symbol::COPY),
        "paste" => Some(Symbol::PASTE),
        "cut" => Some(Symbol::SCISSORS),
        "delete" => Some(Symbol::TRASH),
        "share" | "windows.modernshare" => Some(Symbol::SHARE),
        "refresh" | "undo" => Some(Symbol::RESET),
        "new" => Some(Symbol::PLUS),
        "view" => Some(Symbol::MENU),
        "arrange" => Some(Symbol::SORT),
        "rename" => Some(Symbol::new(
            "M4.8 19.2l.9-4.3L15.9 4.700a2 2 0 0 1 2.800 0l.6.600a2 2 0 0 1 0 2.800L9.100 18.300zM14.200 6.400l3.400 3.400",
            "",
        )),
        "properties" => Some(Symbol::new(
            "M12 3a9 9 0 1 1 0 18 9 9 0 0 1 0-18M12 11v6",
            "M12 6.5a1.2 1.2 0 1 1 0 2.4 1.2 1.2 0 0 1 0-2.4z",
        )),
        _ => None,
    };
    if let Some(symbol) = symbol {
        item = item.symbol(symbol);
    }
    if let Some(keys) = shortcut {
        item = item.subtitle(keys.clone());
    }
    if !enabled {
        item = item.disabled();
    }
    Some(match submenu {
        // It is empty until it is asked for.
        Some(Submenu::Lazy(_)) => item.submenu(uiui::Menu::new()),
        Some(Submenu::Now(menu)) => item.submenu(convert(menu)),
        None => item,
    })
}

fn root(menu: &Menu) -> uiui::Menu {
    convert(menu).section(vec![MenuItem::new(NATIVE, "Show Windows Menu")])
}

fn lead() -> MenuItem {
    MenuItem::new(ASK, "Ask Siri").symbol(Symbol::new("M12 2.500a9.500 9.500 0 1 1 0 19 9.500 9.500 0 0 1 0-19zM3 14.400c1.300-1.700 2.800-2.600 4.600-2.600 3 0 5.300 3 8.900 3 1.600 0 3-.5 4.200-1.600", ""))
}

/// What a row does.
#[derive(Debug, PartialEq)]
enum Act {
    Ask,
    Native,
    Choose(u32),
}
fn act(id: &str) -> Option<Act> {
    match id {
        ASK => Some(Act::Ask),
        NATIVE => Some(Act::Native),
        id => id.parse().ok().map(Act::Choose),
    }
}

#[derive(Clone, Copy)]
struct Looks {
    /// Nothing is known of what is behind it.
    solid: bool,
    /// Its first row asks Siri.
    asks: bool,
    /// The window that lets clicks through as soon as the menu goes.
    hwnd: Option<HWND>,
}

/// The window of the menu.
pub struct Sheet {
    menu: Entity<ContextMenu>,
    session: Option<Session>,
    below: Option<Rc<StageBelow>>,
    /// The menu of this token is not seen any more.
    gone: Rc<dyn Fn(u64)>,
    /// Somebody chose the first row.
    asks: Rc<dyn Fn()>,
    /// What is on screen, until its last frame.
    seen: Option<u64>,
    hwnd: Option<HWND>,
}

impl Sheet {
    fn new(
        below: Option<Rc<StageBelow>>,
        gone: Rc<dyn Fn(u64)>,
        asks: Rc<dyn Fn()>,
        cx: &mut Context<Self>,
    ) -> Self {
        let menu = cx.new(ContextMenu::new);
        cx.subscribe(&menu, |own, _, wants: &Wants, _| {
            if let (Some(session), Ok(id)) = (&own.session, wants.0.parse()) {
                session.open(id);
            }
        })
        .detach();
        Self {
            menu,
            session: None,
            below,
            gone,
            asks,
            seen: None,
            hwnd: None,
        }
    }

    fn present(
        &mut self,
        session: Session,
        menu: &Menu,
        at: Point<Pixels>,
        looks: Looks,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(before) = self.session.take() {
            before.dismiss();
        }
        let (chosen, asks) = (session.clone(), self.asks.clone());
        self.menu.update(cx, |own, cx| {
            own.set_solid(looks.solid);
            own.set_lead(looks.asks.then(lead));
            own.present(
                &root(menu),
                at,
                move |id, _| match act(id) {
                    // Explorer hears from `render` that its menu is gone.
                    Some(Act::Ask) => asks(),
                    Some(Act::Native) => chosen.native(),
                    Some(Act::Choose(id)) => chosen.choose(id),
                    None => chosen.dismiss(),
                },
                window,
                cx,
            );
        });
        self.seen = Some(session.token());
        self.hwnd = looks.hwnd;
        self.session = Some(session);
        cx.notify();
    }

    fn fill(&mut self, id: u32, menu: &Menu, window: &mut Window, cx: &mut Context<Self>) {
        self.menu.update(cx, |own, cx| {
            own.fill(&id.to_string(), convert(menu), window, cx)
        });
    }

    fn dismiss(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.menu.update(cx, |own, cx| own.dismiss(cx));
        cx.notify();
    }
}

impl Render for Sheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let menu = self.menu.read(cx);
        let (open, seen, cut) = (menu.is_open(), menu.is_seen(), menu.is_cut(window));
        if !open && let Some(session) = self.session.take() {
            // After a choice nobody listens for this.
            session.dismiss();
        }
        if !open && let Some(hwnd) = self.hwnd.take() {
            let_through(hwnd, true);
        }
        // Rows that nobody can reach are worse than the menu of Windows.
        if open
            && cut
            && let Some(session) = self.session.take()
        {
            session.native();
            cx.defer_in(window, |own, window, cx| own.dismiss(window, cx));
        }
        if !seen && let Some(token) = self.seen.take() {
            (self.gone)(token);
        }
        let below = self.below.clone();
        div()
            .relative()
            .size_full()
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, (), window, _| {
                        // All windows of a thread share this, and another one may have been drawn.
                        if let Some(below) = below {
                            uiui_render::set_below(Some(below), window);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(self.menu.clone())
    }
}

/// Listens to Explorer for as long as it is there.
pub struct Clicks {
    shell: HWND,
    /// The message that something came, and the timer while a menu is open.
    note: u32,
    events: Arc<Mutex<VecDeque<Event>>>,
    own: Rc<RefCell<Option<Overlay<Sheet>>>>,
    token: Cell<Option<u64>>,
    place: Cell<CaptureRect>,
    /// A picture from before the menu, of which place and when.
    early: Cell<Option<(CaptureRect, POINT, Instant, u64)>>,
    _listener: Option<Listener>,
}

impl Clicks {
    pub fn new(app: &AsyncApp, shell: HWND, note: u32) -> io::Result<Self> {
        let events = Arc::<Mutex<VecDeque<Event>>>::default();
        let (into, target) = (events.clone(), shell.0 as usize);
        let post = move |w: usize| unsafe {
            let _ = PostMessageW(Some(HWND(target as _)), note, WPARAM(w), LPARAM(0));
        };
        let hear = move |event| {
            into.lock().unwrap().push_back(event);
            post(0);
        };
        #[cfg(not(test))]
        let listener = Some(Listener::start(hear)?);
        #[cfg(test)]
        let listener = Listener::start(hear).ok();
        #[cfg(test)]
        {
            *super::live::EVENTS.lock().unwrap() = Some(events.clone());
        }
        let own = Rc::<RefCell<Option<Overlay<Sheet>>>>::default();
        let slot = Rc::downgrade(&own);
        app.spawn(async move |cx| {
            let gone: Rc<dyn Fn(u64)> = Rc::new(move |token| post(token as usize));
            let asks: Rc<dyn Fn()> = Rc::new(move || post(ASKED));
            let made = overlay::overlay(cx, true, "Menu", false, move |below, window, cx| {
                uiui_render::set_below(Some(below.clone()), window);
                cx.new(|cx| Sheet::new(Some(below), gone, asks, cx))
            })
            .await;
            match (made, slot.upgrade()) {
                (Ok(made), Some(slot)) => {
                    unsafe {
                        let old = GetWindowLongPtrW(made.hwnd, GWL_EXSTYLE);
                        let new = old | WS_EX_NOACTIVATE.0 as isize;
                        SetWindowLongPtrW(made.hwnd, GWL_EXSTYLE, new);
                        let _ = SetWindowSubclass(made.hwnd, Some(calm), 1, 0);
                    }
                    *slot.borrow_mut() = Some(made);
                }
                (Ok(made), None) => close(&made),
                (Err(err), _) => eprintln!("The menu of Explorer has no window: {err}"),
            }
        })
        .detach();
        Ok(Self {
            shell,
            note,
            events,
            own,
            token: Cell::default(),
            place: Cell::default(),
            early: Cell::default(),
            _listener: listener,
        })
    }

    /// Whether a button went down, which closes what else is open.
    pub fn hear(&self, w: usize, engine: Option<&BackdropEngine>, asks: bool) -> bool {
        if w != 0 {
            // Another one may have been opened while it faded.
            if self.token.get() == Some(w as u64) {
                self.hide();
            }
            return false;
        }
        let mut pressed = false;
        loop {
            let Some(event) = self.events.lock().unwrap().pop_front() else {
                return pressed;
            };
            match event {
                Event::Soon { x, y } => {
                    pressed = true;
                    self.prepare(POINT { x, y }, engine);
                }
                Event::Show {
                    session,
                    x,
                    y,
                    menu,
                } => self.show(session, POINT { x, y }, &menu, engine, asks),
                Event::Opened { token, id, menu } if self.token.get() == Some(token) => {
                    self.with(|own, window, cx| own.fill(id, &menu, window, cx));
                }
                Event::Closed { token } if self.token.get() == Some(token) => {
                    self.with(Sheet::dismiss);
                }
                _ => {}
            }
        }
    }

    fn with(&self, act: impl FnOnce(&mut Sheet, &mut Window, &mut Context<Sheet>)) {
        let own = self.own.borrow().clone();
        if let Some(own) = own {
            own.update(act);
        }
    }

    /// The picture of what is behind takes longer than the menu, so it is made while the button is
    /// still down.
    fn prepare(&self, at: POINT, engine: Option<&BackdropEngine>) {
        if self.token.get().is_some() {
            // Another menu takes its place at once.
            self.with(Sheet::dismiss);
            self.hide();
        }
        let own = self.own.borrow().clone();
        if let (Some(own), Some((screen, scale, true)), Some(engine)) = (own, screen(at), engine) {
            let place = room(at, screen, scale);
            let picture = self.look(engine, own.hwnd, place);
            self.early
                .set(picture.map(|own| (place, at, Instant::now(), own)));
        }
    }

    fn look(&self, engine: &BackdropEngine, hwnd: HWND, place: CaptureRect) -> Option<u64> {
        engine.hide_also(&[hwnd]);
        engine.capture_menu(place).ok()
    }

    fn show(
        &self,
        session: Session,
        at: POINT,
        menu: &Menu,
        engine: Option<&BackdropEngine>,
        asks: bool,
    ) {
        let own = self.own.borrow().clone();
        let (Some(own), Some((screen, scale, main))) = (own, screen(at)) else {
            return session.native();
        };
        // The pointer may have moved a little between the press and the release.
        let near = |own: POINT| {
            let far = (SLIP * scale) as u32;
            own.x.abs_diff(at.x) <= far && own.y.abs_diff(at.y) <= far
        };
        let early = self.early.take().filter(|own| near(own.1));
        let place = early.map_or_else(|| room(at, screen, scale), |own| own.0);
        // Only the main screen can be captured.
        // Windows may have been faster. The picture comes after that, as it takes longer on a screen
        // with a large scale.
        if !session.claims() {
            return;
        }
        let early = early.is_some_and(|(_, _, when, picture)| {
            when.elapsed() < Duration::from_secs(1)
                && engine.is_some_and(|own| own.menu_feed().latest_gen() == picture)
        });
        let glass = engine
            .filter(|_| main)
            .filter(|engine| early || self.look(engine, own.hwnd, place).is_some());
        own.below
            .set_source(glass.map(|engine| engine.menu_feed() as Arc<dyn FrameSource>));
        own.below.set_place(place);
        unsafe {
            // Forgets the clicks until now, see `watch`.
            for key in KEYS {
                GetAsyncKeyState(i32::from(key.0));
            }
            let_through(own.hwnd, false);
            if overlay::put(own.hwnd, Some(HWND_TOPMOST), place, SWP_NOACTIVATE).is_err() {
                return session.native();
            }
            let _ = ShowWindow(own.hwnd, SW_SHOWNOACTIVATE);
        }
        self.place.set(place);
        self.token.set(Some(session.token()));
        let near = point(
            px((at.x - place.x) as f32 / scale),
            px((at.y - place.y) as f32 / scale),
        );
        let looks = Looks {
            solid: glass.is_none(),
            asks,
            hwnd: Some(own.hwnd),
        };
        if own
            .update(|own, window, cx| own.present(session.clone(), menu, near, looks, window, cx))
            .is_none()
        {
            self.hide();
            return session.native();
        }
        unsafe {
            if SetTimer(Some(self.shell), self.note as usize, 30, None) == 0 {
                self.hide();
                session.native();
            }
        }
    }

    /// The window has no keyboard, and hears nothing of a click elsewhere.
    pub fn watch(&self) {
        let mut at = POINT::default();
        let away = unsafe {
            let _ = GetCursorPos(&mut at);
            // Down now, or for a moment since the last time.
            let down = |key: VIRTUAL_KEY| GetAsyncKeyState(i32::from(key.0)) != 0;
            let pressed = KEYS.map(down);
            let own = self.place.get();
            let inside = (own.x..own.x + own.w as i32).contains(&at.x)
                && (own.y..own.y + own.h as i32).contains(&at.y);
            pressed[0] || !inside && pressed[1..].contains(&true)
        };
        if away {
            self.with(Sheet::dismiss);
        }
    }

    fn hide(&self) {
        if self.token.take().is_none() {
            return;
        }
        unsafe {
            let _ = KillTimer(Some(self.shell), self.note as usize);
        }
        if let Some(own) = &*self.own.borrow() {
            unsafe {
                let _ = ShowWindow(own.hwnd, SW_HIDE);
            }
            own.below.release_texture();
            overlay::rest(own.hwnd);
        }
    }
}

/// Clicks on the menu leave the window of Explorer in front, whatever GPUI would like.
unsafe extern "system" fn calm(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    unsafe { DefSubclassProc(hwnd, msg, w, l) }
}

/// Whether clicks go to what is below it.
fn let_through(hwnd: HWND, on: bool) {
    unsafe {
        let old = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let how = (WS_EX_TRANSPARENT | WS_EX_LAYERED).0 as isize;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, if on { old | how } else { old & !how });
    }
}

fn close(own: &Overlay<Sheet>) {
    let own = own.clone();
    let app = own.app.clone();
    // Not from within a message to another window.
    app.spawn(async move |cx| {
        let _ = cx.try_update(|cx| {
            own.cleanup(cx);
            let _ = own.window.update(cx, |_, window, _| window.remove_window());
        });
    })
    .detach();
}

impl Drop for Clicks {
    fn drop(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.shell), self.note as usize);
        }
        if let Some(own) = self.own.borrow_mut().take() {
            unsafe {
                let _ = ShowWindow(own.hwnd, SW_HIDE);
            }
            // At the end of the app nothing runs after this.
            own.below.clear_gpu();
            close(&own);
        }
    }
}

/// The screen, how large it shows things, and whether it is the main one.
fn screen(at: POINT) -> Option<(CaptureRect, f32, bool)> {
    unsafe {
        let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(monitor, &mut info).ok().ok()?;
        let (mut x, mut y) = (0, 0);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y).ok()?;
        let own = info.rcMonitor;
        Some((
            CaptureRect {
                x: own.left,
                y: own.top,
                w: (own.right - own.left).max(1) as u32,
                h: (own.bottom - own.top).max(1) as u32,
            },
            x as f32 / 96.,
            info.dwFlags & MONITORINFOF_PRIMARY != 0,
        ))
    }
}

/// The part of `screen` around the pointer that the window covers.
fn room(at: POINT, screen: CaptureRect, scale: f32) -> CaptureRect {
    let one = |at: i32, from: i32, all: u32, room: f32, before: f32| {
        let side = ((room * scale) as u32).min(all);
        let start = (at - (before * scale) as i32).clamp(from, from + (all - side) as i32);
        (start, side)
    };
    let (x, w) = one(at.x, screen.x, screen.w, ROOM.0, BEFORE.0);
    let (y, h) = one(at.y, screen.y, screen.h, ROOM.1, BEFORE.1);
    CaptureRect { x, y, w, h }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u32, label: &str) -> Item {
        Item::Row {
            id,
            label: label.into(),
            verb: String::new(),
            shortcut: None,
            enabled: true,
            checked: false,
            submenu: None,
        }
    }

    #[test]
    fn symbols_follow_verbs_in_any_language() {
        let mut own = item(1, "Kopiëren");
        if let Item::Row { verb, .. } = &mut own {
            *verb = "Copy".into();
        }
        assert_eq!(row(&own).unwrap().symbol, Some(Symbol::COPY));
        assert_eq!(row(&item(2, "Copy")).unwrap().symbol, None);
    }

    #[test]
    fn rows_keep_their_order_and_the_way_back_to_windows() {
        let menu = Menu {
            items: vec![item(3, "Open"), Item::Line, Item::Line, item(9, "Rename")],
        };
        let own = root(&menu);
        let names: Vec<Vec<_>> = own
            .sections
            .iter()
            .map(|own| own.items.iter().map(|own| own.title.to_string()).collect())
            .collect();
        assert_eq!(
            names,
            [vec!["Open"], vec!["Rename"], vec!["Show Windows Menu"]]
        );
        assert_eq!(act("9"), Some(Act::Choose(9)));
        assert_eq!(act(NATIVE), Some(Act::Native));
    }

    #[test]
    fn a_menu_beside_a_row_is_made_when_it_is_asked_for() {
        use gpui::{
            Modifiers, MouseButton, TestAppContext, TestBackgroundExecutorExt as _,
            VisualTestContext, size,
        };
        let mut app = TestAppContext::builder()
            .with_text_system(gpui_platform::current_text_system())
            .build();
        let gone = Rc::new(Cell::new(false));
        let tells = gone.clone();
        let asked = Rc::new(Cell::new(false));
        let hears = asked.clone();
        let mut looks = Looks {
            solid: false,
            asks: false,
            hwnd: None,
        };
        let (view, mut cx) = app.add_window_view(|_, cx| {
            uiui::init(cx).unwrap();
            Sheet::new(
                None,
                Rc::new(move |token| tells.set(token == 7)),
                Rc::new(move || hears.set(true)),
                cx,
            )
        });
        cx.simulate_resize(size(px(900.), px(700.)));
        let rest = |cx: &mut VisualTestContext, millis: u64| {
            for _ in 0..millis / 10 {
                cx.executor()
                    .advance_clock(std::time::Duration::from_millis(10));
                cx.run_until_parked_with_frame();
            }
        };
        let Item::Row { label, id, .. } = item(5, "Send to") else {
            unreachable!()
        };
        let lazy = Item::Row {
            id,
            label,
            verb: String::new(),
            shortcut: None,
            enabled: true,
            checked: false,
            submenu: Some(Submenu::Lazy(5)),
        };
        let menu = Menu {
            items: vec![item(3, "Open"), lazy],
        };
        let (session, heard) = Session::heard();
        let at = point(px(200.), px(100.));
        view.update_in(&mut cx, |own, window, cx| {
            own.present(session, &menu, at, looks, window, cx)
        });
        rest(&mut cx, 50);
        // The second row is 24 points below the first one.
        let row = point(px(240.), px(141.));
        cx.simulate_mouse_move(row, None, Modifiers::default());
        rest(&mut cx, 200);
        assert_eq!(heard(), ["open 5"]);
        let more = Menu {
            items: vec![item(11, "Desktop")],
        };
        view.update_in(&mut cx, |own, window, cx| own.fill(5, &more, window, cx));
        rest(&mut cx, 50);
        let hull = view.read_with(&cx, |own, cx| own.menu.read(cx).hull().unwrap());
        let beside = point(hull.right() - px(30.), px(141.));
        cx.simulate_mouse_move(beside, None, Modifiers::default());
        cx.simulate_mouse_down(beside, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(beside, MouseButton::Left, Modifiers::default());
        rest(&mut cx, 600);
        assert_eq!(heard()[0], "choose 11");
        assert!(gone.get());

        // One that is longer than the window goes to Windows, and does not stay.
        gone.set(false);
        let long = Menu {
            items: (1..60).map(|id| item(id, "Something")).collect(),
        };
        let (session, heard) = Session::heard();
        view.update_in(&mut cx, |own, window, cx| {
            own.present(session, &long, at, looks, window, cx)
        });
        rest(&mut cx, 600);
        assert_eq!(heard(), ["native"]);
        assert!(gone.get());

        // The first row belongs to the bar. Explorer only hears that its menu is gone.
        looks.asks = true;
        let (session, heard) = Session::heard();
        view.update_in(&mut cx, |own, window, cx| {
            own.present(session, &menu, at, looks, window, cx)
        });
        rest(&mut cx, 50);
        let first = point(px(240.), px(119.));
        cx.simulate_mouse_move(first, None, Modifiers::default());
        cx.simulate_mouse_down(first, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(first, MouseButton::Left, Modifiers::default());
        rest(&mut cx, 600);
        assert!(asked.get());
        assert_eq!(heard(), ["dismiss"]);
    }

    struct Desktop(uiui_render::layer::Layer, Entity<Sheet>);

    impl Render for Desktop {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let ground = self.0.clone();
            let paints = canvas(
                |_, _, _| {},
                move |own, (), window, _| uiui_render::paint(&ground, own.origin, own, window),
            );
            let over = div().absolute().inset_0().child(self.1.clone());
            div()
                .size_full()
                .child(paints.absolute().inset_0())
                .child(over)
        }
    }

    /// `GLASS_FILM` is the folder the pictures go to.
    #[test]
    #[ignore = "requires a headless D3D11 renderer"]
    fn film_menu() {
        use gpui::{TestAppContext, size};
        use uiui_render::{geometry::rect, layer::Contents};
        let own = |name: &str| std::env::var(name).ok();
        let folder = std::path::PathBuf::from(own("GLASS_FILM").unwrap());
        let scale: f32 = own("GLASS_SCALE").map_or(2., |own| own.parse().unwrap());
        let (w, h) = ((340. * scale) as u32, (420. * scale) as u32);
        let back = crate::reference::preview_backdrop(w, h, scale);
        let mut app = TestAppContext::builder()
            .with_text_system(gpui_platform::current_text_system())
            .with_renderer_factory(gpui_platform::current_headless_renderer)
            .build();
        let below = Rc::new(StageBelow::new());
        let source = crate::overlay::StaticBackdrop::new(w, h, &back);
        below.set_source(Some(Arc::new(source)));
        let ground = uiui_render::layer::Layer::new();
        ground.set_frame(rect(0., 0., 340., 420.));
        ground.set_contents(Contents::Image {
            data: crate::dock::view::image(&back),
            tint: None,
        });
        let handle = app
            .open_headless_window(size(px(340.), px(420.)), |_, cx| {
                uiui::init(cx).unwrap();
                crate::spotlight::ui::register_fonts(cx).unwrap();
                cx.set_global(uiui::Theme {
                    appearance: Some(uiui::glass::Appearance::Dark),
                    ..Default::default()
                });
                let sheet =
                    cx.new(|cx| Sheet::new(Some(below), Rc::new(|_| ()), Rc::new(|| ()), cx));
                cx.new(|_| Desktop(ground, sheet))
            })
            .unwrap();
        let window = app.platform().window(handle.into()).unwrap();
        window.simulate_scale_factor_change(scale);
        app.run_until_parked();
        let rows = [
            ("View", "view"),
            ("Sort by", "arrange"),
            ("Refresh", "refresh"),
            ("", ""),
            ("Paste", "paste"),
            ("Undo Delete", "undo"),
            ("Open Git Bash here", ""),
            ("", ""),
            ("New", "new"),
            ("", ""),
            ("Display settings", ""),
            ("Personalize", ""),
        ];
        let items = rows.iter().enumerate().map(|(i, (label, verb))| {
            let mut own = item(i as u32 + 1, label);
            if let Item::Row {
                verb: to,
                enabled,
                submenu,
                ..
            } = &mut own
            {
                *to = (*verb).into();
                *enabled = *verb != "paste";
                *submenu =
                    matches!(*verb, "view" | "arrange" | "new").then_some(Submenu::Lazy(i as u32));
            }
            if label.is_empty() { Item::Line } else { own }
        });
        let menu = Menu {
            items: items.collect(),
        };
        for level in [0., 0.5, 1.] {
            crate::clarity::set_level(level);
            let (session, _) = Session::heard();
            let looks = Looks {
                solid: false,
                asks: true,
                hwnd: None,
            };
            handle
                .update(&mut app, |own, window, cx| {
                    own.1.update(cx, |own, cx| {
                        let at = point(px(40.), px(40.));
                        own.present(session, &menu, at, looks, window, cx);
                    });
                    cx.notify();
                })
                .unwrap();
            app.run_until_parked();
            let shot = crate::glass::shoot(&mut app, handle.into(), w, h).unwrap();
            let name = format!("menu-{level}-{scale}.png");
            shot.save_png(folder.join(name)).unwrap();
        }
    }

    #[test]
    fn the_window_stays_on_its_screen_and_has_the_pointer() {
        let screen = CaptureRect {
            x: -1920,
            y: -200,
            w: 1920,
            h: 1080,
        };
        for scale in [1., 1.25, 2.] {
            for (x, y) in [(-1920, -200), (-1, 879), (-900, 300), (-1919, 870)] {
                let own = room(POINT { x, y }, screen, scale);
                assert!(own.x >= screen.x && own.y >= screen.y);
                assert!(own.x + own.w as i32 <= 0 && own.y + own.h as i32 <= 880);
                assert!((own.x..own.x + own.w as i32).contains(&x));
                assert!((own.y..own.y + own.h as i32).contains(&y));
            }
        }
    }
}
