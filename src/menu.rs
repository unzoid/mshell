//! All coordinates are logical points. Both the renderer and input use this layout.
use crate::controls::{Controls, Shape, Widget};

pub const POPUP_WIDTH: f32 = 229.;
pub const GAP: f32 = 1.;
pub const CONTROL_GAP: f32 = 12.;
pub const RADIUS: f32 = 13.;
pub const PAD: f32 = 5.;
const ROW: f32 = 24.;
const DIVIDER: f32 = 11.;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    Open(&'static str),
    // A Windows overlay that only opens through its shortcut, Win and this key.
    Shortcut(u16),
    Show(&'static str),
    Appearance,
    Widget(Widget),
    Clock,
    Profile,
    Quit,
    Separator,
    Disabled,
}

#[derive(Clone, Copy, Debug)]
pub struct Item(pub &'static str, pub Action);

use Action::*;
const LINE: Item = Item("", Separator);
const QUIT: Item = Item("Quit Glass Shell", Quit);
const SETTINGS: Item = Item("System Settings…", Open("ms-settings:"));
const APPEARANCE: Item = Item("Appearance…", Appearance);
const ABOUT: Item = Item("About This PC", Open("ms-settings:about"));
const EXPLORER: Item = Item("New Finder Window", Show("shell:MyComputerFolder"));
const DESKTOP: Item = Item("Desktop", Show("shell:Desktop"));
const DOWNLOADS: Item = Item("Downloads", Show("shell:Downloads"));
const RECENT: Item = Item("Recent Items", Show("shell:Recent"));
const CLOCK: Item = Item("Show Seconds", Clock);
const PROFILE: Item = Item("MacBook Bar Height", Profile);
const DISPLAY: Item = Item("Displays…", Open("ms-settings:display"));
const DATE: Item = Item("Date & Time…", Open("ms-settings:dateandtime"));
const TASKS: Item = Item("Task Manager…", Open("taskmgr.exe"));

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Menu {
    Apple,
    Finder,
    File,
    Edit,
    View,
    Go,
    Window,
    Help,
    Network,
    Power,
    Search,
    Control,
    DisplayDetail,
    Bluetooth(u8),
    Sharing,
    Sound(u8),
    Time,
}
use Menu::*;

impl Menu {
    pub fn title(self) -> &'static str {
        match self {
            Finder => "Finder",
            File => "File",
            Edit => "Edit",
            View => "View",
            Go => "Go",
            Window => "Window",
            Help => "Help",
            _ => "",
        }
    }

    pub fn items(self) -> &'static [Item] {
        match self {
            Apple => &[
                ABOUT,
                LINE,
                SETTINGS,
                Item("App Store…", Open("ms-windows-store:")),
                LINE,
                RECENT,
                LINE,
                Item("Force Quit…", Open("taskmgr.exe")),
                LINE,
                Item("Sleep", Disabled),
                Item("Restart…", Disabled),
                Item("Shut Down…", Disabled),
                LINE,
                Item("Lock Screen Settings…", Open("ms-settings:lockscreen")),
                QUIT,
            ],
            Finder => &[
                Item("About Finder", Open("winver.exe")),
                LINE,
                EXPLORER,
                Item("Finder Settings…", Open("control.exe folders")),
                APPEARANCE,
                LINE,
                QUIT,
            ],
            File => &[
                EXPLORER,
                LINE,
                RECENT,
                DOWNLOADS,
                DESKTOP,
                LINE,
                Item("Trash", Show("shell:RecycleBinFolder")),
            ],
            Edit => &[
                Item("Clipboard Settings…", Open("ms-settings:clipboard")),
                Item("Typing Settings…", Open("ms-settings:typing")),
                Item("Language & Region…", Open("ms-settings:regionlanguage")),
            ],
            View => &[
                PROFILE,
                CLOCK,
                LINE,
                APPEARANCE,
                DISPLAY,
                Item("Wallpaper…", Open("ms-settings:personalization-background")),
            ],
            Go => &[
                Item("Home", Show("shell:Profile")),
                DESKTOP,
                Item("Documents", Show("shell:Personal")),
                DOWNLOADS,
                Item("Pictures", Show("shell:My Pictures")),
                LINE,
                Item("Applications", Show("shell:AppsFolder")),
                Item("Computer", Show("shell:MyComputerFolder")),
                Item("Network", Show("shell:NetworkPlacesFolder")),
            ],
            Window => &[
                Item("Multitasking…", Open("ms-settings:multitasking")),
                DISPLAY,
                LINE,
                TASKS,
            ],
            Help => &[
                ABOUT,
                Item("Accessibility…", Open("ms-settings:easeofaccess")),
                Item("Windows Update…", Open("ms-settings:windowsupdate")),
            ],
            Power => &[
                Item("Power Settings…", Open("ms-settings:powersleep")),
                Item(
                    "Battery Usage…",
                    Open("ms-settings:batterysaver-usagedetails"),
                ),
            ],
            Network | Control | DisplayDetail | Bluetooth(_) | Sharing | Sound(_) => &[],
            Search => &[
                Item("Search Files…", Open("search-ms:")),
                RECENT,
                LINE,
                Item("Search Settings…", Open("ms-settings:search")),
            ],
            Time => &[
                CLOCK,
                LINE,
                DATE,
                Item("Notifications…", Open("ms-settings:notifications")),
            ],
        }
    }

    /// The titles on the left. Once one is open, pointing at another is enough.
    /// The icons and the clock on the right have to be clicked.
    pub fn is_title(self) -> bool {
        !self.is_panel() && !matches!(self, Power | Search | Time)
    }
    pub fn is_panel(self) -> bool {
        self == Control || self.module().is_some()
    }
    /// The Control Center module that this panel grows out of.
    pub fn module(self) -> Option<Widget> {
        Some(match self {
            Network => Widget::Wifi,
            Bluetooth(_) => Widget::Bluetooth,
            Sharing => Widget::Sharing,
            DisplayDetail => Widget::Display,
            Sound(_) => Widget::Sound,
            _ => return None,
        })
    }
    pub const LIST_ROW: f32 = 32.;
    /// Center of the first row and the number of rows.
    pub fn list(self) -> Option<(f32, u8)> {
        match self {
            Bluetooth(n) => Some((63., n)),
            Sharing => Some((63., 2)),
            Sound(n) => Some((112., n)),
            _ => None,
        }
    }
    pub fn tab(self) -> Self {
        match self {
            DisplayDetail | Bluetooth(_) | Sharing | Sound(_) => Control,
            menu => menu,
        }
    }
    pub fn width(self) -> f32 {
        match self {
            _ if self.module().is_some() => 308.,
            Control => 292.,
            _ => POPUP_WIDTH,
        }
    }
    pub fn height(self) -> f32 {
        if let Some((first, n)) = self.list() {
            return first + (f32::from(n) - 1.) * Self::LIST_ROW + 55.;
        }
        match self {
            Network => 240.,
            DisplayDetail => 192.,
            Control => 484.,
            _ => 2. * PAD + self.items().iter().map(Item::height).sum::<f32>(),
        }
    }
    pub fn shapes(self) -> Vec<Shape> {
        match self {
            Control => crate::controls::TILES.to_vec(),
            _ => vec![Shape::new(
                0.,
                0.,
                self.width(),
                self.height(),
                if self.module().is_some() { 16. } else { RADIUS },
            )],
        }
    }

    pub fn rows(self) -> impl Iterator<Item = (usize, f32, &'static Item)> {
        self.items().iter().enumerate().scan(PAD, |y, (i, item)| {
            let at = *y;
            *y += item.height();
            Some((i, at, item))
        })
    }
}
impl Item {
    pub fn enabled(&self) -> bool {
        !matches!(self.1, Separator | Disabled)
    }
    pub fn height(&self) -> f32 {
        if self.1 == Separator { DIVIDER } else { ROW }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Tab {
    pub menu: Menu,
    pub x: f32,
    pub w: f32,
}
impl Tab {
    pub fn pill_width(self) -> f32 {
        match self.menu {
            Network | Power | Search => 42.,
            Control => 46.,
            _ => self.w + 8.,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Panel {
    pub x: f32,
    pub y: f32,
    pub menu: Menu,
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct State {
    pub open: Option<Menu>,
    pub selected: Option<usize>,
    pub seconds: bool,
    pub macbook: bool,
    pub spotlight_open: bool,
    pub controls: Controls,
}
impl State {
    pub fn bar(&self) -> f32 {
        if self.macbook { 33. } else { 24. }
    }
    pub fn focus(&mut self, menu: Option<Menu>) {
        if self.open != menu {
            self.controls.leave();
        }
        self.open = menu;
        self.selected = None;
    }
    pub fn step(&mut self, dir: isize) {
        let Some(menu) = self.open else { return };
        let items = menu.items();
        let n = if menu.is_panel() {
            self.controls.targets(menu).len()
        } else {
            items.len()
        } as isize;
        let mut i = self
            .selected
            .map_or(if dir > 0 { -1 } else { 0 }, |i| i as isize);
        for _ in 0..n {
            i = (i + dir).rem_euclid(n);
            if menu.is_panel() || items[i as usize].enabled() {
                self.selected = Some(i as usize);
                return;
            }
        }
    }
    pub fn activate(&mut self) -> Option<Action> {
        if self.open?.is_panel() {
            return self.widget().map(Action::Widget);
        }
        let item = self.open?.items().get(self.selected?)?.1;
        if matches!(item, Separator | Disabled) {
            return None;
        }
        self.focus(None);
        match item {
            Clock => self.seconds = !self.seconds,
            Profile => self.macbook = !self.macbook,
            _ => {}
        }
        Some(item)
    }
    pub fn widget(&self) -> Option<Widget> {
        let i = self.selected?;
        Some(self.controls.targets(self.open?).get(i)?.id)
    }
    pub fn select_widget(&mut self, id: Widget) {
        self.selected = self
            .open
            .and_then(|m| self.controls.targets(m).iter().position(|t| t.id == id));
    }
    /// The module that the open panel collapses into. The Wi-Fi panel can also
    /// be opened on its own, from the menu bar.
    pub fn expanded(&self) -> Option<Widget> {
        let menu = self.open?;
        menu.module()
            .filter(|_| menu != Network || self.controls.from_center)
    }
    /// The menu bar item that the open panel belongs to.
    pub fn tab(&self) -> Option<Menu> {
        if self.expanded().is_some() {
            return Some(Control);
        }
        self.open.map(Menu::tab)
    }
    pub fn dismiss(&mut self) {
        if self.controls.editing {
            self.controls.edit(Widget::Edit);
            self.select_widget(Widget::Edit);
        } else if let Some(module) = self.expanded() {
            self.focus(Some(Control));
            self.select_widget(module);
        } else {
            self.focus(None);
        }
    }
    // Keep focus on the same control when a media session appears or a
    // monitor starts reporting brightness. A stale index can select a switch.
    pub fn update_status(&mut self, status: crate::controls::Status) {
        let current = self.widget();
        self.controls.status = status;
        // A list grows or shrinks with the devices behind it.
        if let Some(Bluetooth(_) | Sound(_)) = self.open {
            self.open = self
                .open
                .and_then(Menu::module)
                .and_then(|id| self.controls.panel(id));
        }
        if let Some(id) = current {
            self.select_widget(id);
            if self.selected.is_none() {
                self.controls.pressed = None;
                self.controls.drag = None;
            }
        }
    }
}

pub struct Layout {
    pub tabs: Vec<Tab>,
    pub bar: f32,
    pub panel: Option<Panel>,
}
impl Layout {
    pub fn new(state: &State, width: f32) -> Self {
        // AX frames in points. macOS gives each adjacent pair a shared point.
        let mut tabs = vec![Tab {
            menu: Apple,
            x: 10.,
            w: 34.,
        }];
        let extra = if state.seconds { 21. } else { 0. };
        let mut right = width - 20.;
        let mut status = Vec::new();
        for (menu, offset, w) in [
            (Time, 144., 124. + extra),
            (Control, 186., 26.),
            (Search, 227., 34.),
            (Power, 260., 26.),
            (Network, 298., 22.),
        ] {
            let x = width - offset - extra;
            if x < 108. {
                break;
            }
            right = x;
            status.push(Tab { menu, x, w });
        }
        for (menu, x, w) in [
            (Finder, 43., 62.),
            (File, 104., 42.),
            (Edit, 145., 45.),
            (View, 189., 50.),
            (Go, 238., 38.),
            (Window, 275., 69.),
            (Help, 343., 49.),
        ] {
            if x + w > right - 2. {
                break;
            }
            tabs.push(Tab { menu, x, w });
        }
        tabs.extend(status.into_iter().rev());
        let bar = state.bar();
        let panel = state.open.and_then(|menu| {
            let t = tabs.iter().find(|t| t.menu == menu.tab())?;
            let x = match menu {
                Apple => 5.,
                Control => width - CONTROL_GAP - t.menu.width(),
                _ if state.expanded().is_some() => width - 8. - menu.width(),
                Network => t.x + t.w * 0.5 - 21.,
                Power | Search | Time => t.x + t.w - t.menu.width(),
                _ => t.x - 6.,
            };
            Some(Panel {
                x: x.clamp(5., (width - menu.width() - 5.).max(5.)),
                y: bar
                    + match menu {
                        Control => CONTROL_GAP,
                        _ if state.expanded().is_some() => 6.,
                        _ => GAP,
                    },
                menu,
            })
        });
        Self { tabs, bar, panel }
    }
    pub fn tab_at(&self, x: f32, y: f32) -> Option<Menu> {
        if !(0. ..self.bar).contains(&y) {
            return None;
        }
        self.tabs
            .iter()
            .find(|t| x >= t.x && x < t.x + t.w)
            .map(|t| t.menu)
    }
    pub fn row_at(&self, menu: Menu, controls: &Controls, x: f32, y: f32) -> Option<usize> {
        let p = self.panel?;
        if menu.is_panel() {
            return controls
                .targets(menu)
                .iter()
                .position(|t| t.area.contains(x - p.x, y - p.y));
        }
        if x < p.x || x >= p.x + menu.width() {
            return None;
        }
        menu.rows()
            .find(|(_, top, item)| {
                item.enabled() && y >= p.y + top && y < p.y + top + item.height()
            })
            .map(|r| r.0)
    }
    pub fn adjacent(&self, menu: Menu, d: isize) -> Menu {
        let i = self
            .tabs
            .iter()
            .position(|t| t.menu == menu.tab())
            .unwrap_or_default();
        self.tabs[(i as isize + d).rem_euclid(self.tabs.len() as isize) as usize].menu
    }
}

pub fn clock(
    day: u16,
    month: u16,
    date: u16,
    hour: u16,
    minute: u16,
    second: Option<u16>,
) -> String {
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ][month.saturating_sub(1) as usize % 12];
    let day = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][day as usize % 7];
    let suffix = if hour < 12 { "AM" } else { "PM" };
    let h = (hour + 11) % 12 + 1;
    let seconds = second.map_or_else(String::new, |v| format!(":{v:02}"));
    format!("{day} {month} {date}  {h}:{minute:02}{seconds} {suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint::Fonts;
    #[test]
    fn clock_handles_midnight_noon_and_week_rollover() {
        assert_eq!(clock(0, 1, 1, 0, 5, None), "Sun Jan 1  12:05 AM");
        assert_eq!(clock(6, 12, 26, 12, 35, Some(3)), "Sat Dec 26  12:35:03 PM");
        assert_eq!(clock(3, 5, 4, 23, 59, None), "Wed May 4  11:59 PM");
    }

    #[test]
    fn reference_metrics() {
        let fonts = Fonts::new();
        for (text, bold, pt) in [
            ("File", false, 21.06),
            ("File", true, 22.84),
            ("Edit View Window Help", false, 139.65),
        ] {
            assert!((fonts.width(text, bold) - pt).abs() < 0.03);
        }
        let state = State {
            macbook: true,
            ..Default::default()
        };
        let layout = Layout::new(&state, 1470.);
        let image = crate::paint::bar(2940, 2., &layout, &state, "Sat  9:41 AM", &fonts);
        assert_eq!((image.width(), image.height()), (2940, 66));
        for t in layout.tabs {
            assert!(
                t.x + t.w <= 645.5 || t.x >= 824.5,
                "tab overlaps MacBook camera housing"
            );
        }
    }

    #[test]
    fn rows_and_tabs_share_coordinates_at_fractional_dpi() {
        let fonts = Fonts::new();
        for width in [320., 720., 1120., 1470., 2048.] {
            for scale in [1., 1.25, 1.5, 2.] {
                let mut state = State::default();
                let layout = Layout::new(&state, width);
                let mut end = 0.;
                for t in &layout.tabs {
                    assert!(t.x >= end - 1.01 && t.x + t.w <= width);
                    end = t.x + t.w;
                    let pixel = |v: f32| (v * scale).round() / scale;
                    assert_eq!(
                        layout.tab_at(pixel(t.x + t.w / 2.), pixel(10.)),
                        Some(t.menu)
                    );
                    state.focus(Some(t.menu));
                    let open = Layout::new(&state, width);
                    let p = open.panel.unwrap();
                    assert!(p.x >= 0. && p.x + p.menu.width() <= width);
                    for (i, y, item) in t.menu.rows() {
                        let hit = open.row_at(
                            t.menu,
                            &state.controls,
                            pixel(p.x + 11.),
                            pixel(p.y + y + item.height() / 2.),
                        );
                        assert_eq!(hit, (item.enabled()).then_some(i));
                        assert!(fonts.width(item.0, false) < POPUP_WIDTH - 40.);
                    }
                    assert_eq!(
                        open.row_at(t.menu, &state.controls, p.x - 1., p.y + 10.),
                        None
                    );
                }
            }
        }
    }

    #[test]
    fn apple_menu_matches_accessibility_and_hover_capture() {
        let state = State {
            open: Some(Apple),
            selected: Some(2),
            macbook: true,
            ..Default::default()
        };
        let layout = Layout::new(&state, 1470.);
        assert_eq!(
            layout.panel,
            Some(Panel {
                x: 5.,
                y: 34.,
                menu: Apple
            })
        );
        assert_eq!(layout.tab_at(9., 10.), None);
        assert_eq!(layout.tab_at(43., 10.), Some(Apple));
        assert_eq!(layout.tab_at(44., 10.), Some(Finder));
        let fonts = Fonts::new();
        let popup = crate::paint::popup(Apple, &state, &fonts, 2.);
        assert_eq!((popup.width(), popup.height()), (458, 610));
        let at = |x, y| popup.pixel(x, y).unwrap();
        assert_eq!(at(9, 104).alpha(), 0);
        assert_eq!(at(448, 104).alpha(), 0);
        assert_eq!(at(10, 80).alpha(), 0);
        for y in 80..128 {
            let c = at(360, y);
            assert_eq!(
                [c.red(), c.green(), c.blue(), c.alpha()],
                [0, 122, 255, 255]
            );
        }
        let rounded = (80..96).any(|y| (10..26).any(|x| (1..255).contains(&at(x, y).alpha())));
        assert!(rounded, "hover corners must contain partial coverage");
        // Effective uncovered pixels on each row of the 2x CleanShot corner.
        // Check the whole transition into the horizontal/vertical tangents.
        let expected = [
            12.06, 7.86, 6.03, 4.77, 3.71, 2.87, 2.24, 1.59, 1.29, 0.83, 0.62, 0.47, 0.34, 0.25,
            0.18, 0.13, 0.10, 0.08, 0.05, 0.03, 0.01,
        ];
        for (dy, expected) in expected.into_iter().enumerate() {
            for top in [true, false] {
                let y = if top { 80 + dy as u32 } else { 127 - dy as u32 };
                for right in [true, false] {
                    let inset: f32 = (0..23)
                        .map(|i| {
                            let x = if right { 447 - i } else { 10 + i };
                            1. - at(x, y).alpha() as f32 / 255.
                        })
                        .sum();
                    assert!(
                        (inset - expected).abs() < 0.17,
                        "corner at y={y}: {inset} instead of {expected}"
                    );
                }
            }
        }
    }

    #[test]
    fn active_titles_use_full_capsules_at_both_backing_scales() {
        let fonts = Fonts::new();
        for (scale, width) in [(1.25, 1400), (2., 2940)] {
            for menu in [Apple, Finder, Network, Control] {
                let state = State {
                    open: Some(menu),
                    macbook: true,
                    ..Default::default()
                };
                let layout = Layout::new(&state, width as f32 / scale);
                let tab = layout.tabs.iter().find(|t| t.menu == menu).unwrap();
                let img =
                    crate::paint::bar(width, scale, &layout, &state, "Sat Dec 26  3:28 PM", &fonts);
                let left = (tab.x + (tab.w - tab.pill_width()) * 0.5) * scale;
                let top = img.height() as f32 / 2. - 12. * scale;
                let pixel = |x: f32, y: f32| {
                    img.pixel((left + x * scale) as u32, (top + y * scale) as u32)
                        .unwrap()
                        .alpha()
                };
                assert_eq!(pixel(2., 2.), 0, "square corner on {menu:?}");
                assert_eq!(pixel(2., 12.), 38);
                assert_eq!(pixel(6., 4.), 38);
                assert_eq!(pixel(12., 2.), 38);
                assert_eq!(pixel(12., -1.), 0);
                assert_eq!(pixel(1., 21.), 0);
            }
        }
    }

    #[test]
    fn media_changes_preserve_selected_device_and_drop_missing_targets() {
        use crate::controls::{Status, Widget::*};
        let mut state = State::default();
        state.focus(Some(Control));
        state.update_status(Status::sample());
        state.select_widget(Volume);
        let mut incoming = Status::sample();
        incoming.media = Some(("Sample".into(), false));
        state.update_status(incoming.clone());
        assert_eq!(state.widget(), Some(Volume));
        state.select_widget(Play);
        assert_eq!(state.activate(), Some(Action::Widget(Play)));
        state.controls.pressed = Some(Play);
        incoming.media = None;
        state.update_status(incoming);
        assert_eq!(state.controls.pressed, None);
        assert!(state.activate().is_none());
    }

    #[test]
    fn keyboard_skips_lines_wraps_and_closes() {
        let mut s = State::default();
        s.focus(Some(Apple));
        s.step(1);
        s.step(1);
        assert_eq!(s.selected, Some(2));
        s.step(-1);
        s.step(-1);
        assert_eq!(s.activate(), Some(Quit));
        assert_eq!(s.open, None);
        s.focus(Some(View));
        s.step(1);
        assert_eq!(s.activate(), Some(Profile));
        assert_eq!(s.bar(), 33.);
        s.focus(Some(Time));
        s.step(1);
        assert_eq!(s.activate(), Some(Clock));
        assert!(s.seconds);
    }
}
