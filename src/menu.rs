//! All coordinates are logical points. Both the renderer and input use this layout.
use crate::paint::Fonts;

pub const POPUP_WIDTH: f32 = 234.;
pub const GAP: f32 = 4.;
pub const RADIUS: f32 = 15.;
pub const PAD: f32 = 6.;
const ROW: f32 = 23.;
const DIVIDER: f32 = 11.;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    Open(&'static str),
    Show(&'static str),
    Clock,
    Profile,
    Quit,
    Separator,
}

#[derive(Clone, Copy, Debug)]
pub struct Item(pub &'static str, pub Action);

use Action::*;
const LINE: Item = Item("", Separator);
const QUIT: Item = Item("Quit Glass Shell", Quit);
const SETTINGS: Item = Item("System Settings…", Open("ms-settings:"));
const ABOUT: Item = Item("About This PC", Open("ms-settings:about"));
const EXPLORER: Item = Item("New Finder Window", Show("shell:MyComputerFolder"));
const DESKTOP: Item = Item("Desktop", Show("shell:Desktop"));
const DOWNLOADS: Item = Item("Downloads", Show("shell:Downloads"));
const RECENT: Item = Item("Recent Items", Show("shell:Recent"));
const CLOCK: Item = Item("Show Seconds", Clock);
const PROFILE: Item = Item("MacBook Bar Height", Profile);
const WIFI: Item = Item("Network Settings…", Open("ms-settings:network-status"));
const DISPLAY: Item = Item("Displays…", Open("ms-settings:display"));
const SOUND: Item = Item("Sound…", Open("ms-settings:sound"));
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
    Search,
    Control,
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
                TASKS,
                LINE,
                Item("Power Options…", Open("ms-settings:powersleep")),
                LINE,
                QUIT,
            ],
            Finder => &[
                Item("About Finder", Open("winver.exe")),
                LINE,
                EXPLORER,
                Item("Finder Settings…", Open("control.exe folders")),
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
            Network => &[
                WIFI,
                Item("Wi-Fi…", Open("ms-settings:network-wifi")),
                Item("Ethernet…", Open("ms-settings:network-ethernet")),
            ],
            Search => &[
                Item("Search Files…", Open("search-ms:")),
                RECENT,
                LINE,
                Item("Search Settings…", Open("ms-settings:search")),
            ],
            Control => &[
                WIFI,
                Item("Bluetooth…", Open("ms-settings:bluetooth")),
                LINE,
                DISPLAY,
                SOUND,
                LINE,
                SETTINGS,
            ],
            Time => &[
                CLOCK,
                LINE,
                DATE,
                Item("Notifications…", Open("ms-settings:notifications")),
            ],
        }
    }

    pub fn height(self) -> f32 {
        2. * PAD + self.items().iter().map(Item::height).sum::<f32>()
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
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Panel {
    pub x: f32,
    pub y: f32,
    pub height: f32,
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct State {
    pub open: Option<Menu>,
    pub selected: Option<usize>,
    pub seconds: bool,
    pub macbook: bool,
}
impl State {
    pub fn bar(&self) -> f32 {
        if self.macbook { 33. } else { 24. }
    }
    pub fn focus(&mut self, menu: Option<Menu>) {
        self.open = menu;
        self.selected = None;
    }
    pub fn step(&mut self, dir: isize) {
        let Some(menu) = self.open else { return };
        let items = menu.items();
        let n = items.len() as isize;
        let mut i = self
            .selected
            .map_or(if dir > 0 { -1 } else { 0 }, |i| i as isize);
        for _ in 0..n {
            i = (i + dir).rem_euclid(n);
            if items[i as usize].1 != Separator {
                self.selected = Some(i as usize);
                return;
            }
        }
    }
    pub fn activate(&mut self) -> Option<Action> {
        let item = self.open?.items().get(self.selected?)?.1;
        if item == Separator {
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
}

pub struct Layout {
    pub tabs: Vec<Tab>,
    pub bar: f32,
    pub panel: Option<Panel>,
}
impl Layout {
    pub fn new(state: &State, fonts: &Fonts, width: f32) -> Self {
        let mut tabs = vec![Tab {
            menu: Apple,
            x: 8.,
            w: 32.,
        }];
        let mut right = width - 9.;
        let mut status = Vec::new();
        // Keep the clock hit box stable while the minute changes.
        for (menu, w) in [
            (Time, if state.seconds { 122. } else { 96. }),
            (Control, 35.),
            (Search, 33.),
            (Network, 35.),
        ] {
            if right - w < 118. {
                break;
            }
            right -= w;
            status.push(Tab { menu, x: right, w });
        }
        let mut x = 40.;
        for menu in [Finder, File, Edit, View, Go, Window, Help] {
            let w = fonts.width(menu.title(), menu == Finder) + 19.;
            if x + w > right - 5. {
                break;
            }
            tabs.push(Tab { menu, x, w });
            x += w;
        }
        tabs.extend(status.into_iter().rev());
        let bar = state.bar();
        let panel = tabs.iter().find(|t| Some(t.menu) == state.open).map(|t| {
            let x = if [Network, Search, Control, Time].contains(&t.menu) {
                t.x + t.w - POPUP_WIDTH
            } else {
                t.x
            };
            Panel {
                x: x.clamp(5., (width - POPUP_WIDTH - 5.).max(5.)).round(),
                y: bar + GAP,
                height: t.menu.height(),
            }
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
    pub fn row_at(&self, menu: Menu, x: f32, y: f32) -> Option<usize> {
        let p = self.panel?;
        if x < p.x || x >= p.x + POPUP_WIDTH {
            return None;
        }
        menu.rows()
            .find(|(_, top, item)| {
                item.1 != Separator && y >= p.y + top && y < p.y + top + item.height()
            })
            .map(|r| r.0)
    }
    pub fn adjacent(&self, menu: Menu, d: isize) -> Menu {
        let i = self
            .tabs
            .iter()
            .position(|t| t.menu == menu)
            .unwrap_or_default();
        self.tabs[(i as isize + d).rem_euclid(self.tabs.len() as isize) as usize].menu
    }
}

pub fn clock(day: u16, hour: u16, minute: u16, second: Option<u16>) -> String {
    let day = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][day as usize % 7];
    let suffix = if hour < 12 { "AM" } else { "PM" };
    let h = (hour + 11) % 12 + 1;
    let seconds = second.map_or_else(String::new, |v| format!(":{v:02}"));
    format!("{day}  {h}:{minute:02}{seconds} {suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clock_handles_midnight_noon_and_week_rollover() {
        assert_eq!(clock(0, 0, 5, None), "Sun  12:05 AM");
        assert_eq!(clock(6, 12, 35, Some(3)), "Sat  12:35:03 PM");
        assert_eq!(clock(3, 23, 59, None), "Wed  11:59 PM");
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
        let layout = Layout::new(&state, &fonts, 1470.);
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
                let layout = Layout::new(&state, &fonts, width);
                let mut end = 0.;
                for t in &layout.tabs {
                    assert!(t.x >= end - 0.01 && t.x + t.w <= width);
                    end = t.x + t.w;
                    let pixel = |v: f32| (v * scale).round() / scale;
                    assert_eq!(
                        layout.tab_at(pixel(t.x + t.w / 2.), pixel(10.)),
                        Some(t.menu)
                    );
                    state.focus(Some(t.menu));
                    let open = Layout::new(&state, &fonts, width);
                    let p = open.panel.unwrap();
                    assert!(p.x >= 0. && p.x + POPUP_WIDTH <= width);
                    for (i, y, item) in t.menu.rows() {
                        let hit = open.row_at(
                            t.menu,
                            pixel(p.x + 11.),
                            pixel(p.y + y + item.height() / 2.),
                        );
                        assert_eq!(hit, (item.1 != Separator).then_some(i));
                        assert!(fonts.width(item.0, false) < POPUP_WIDTH - 40.);
                    }
                    assert_eq!(open.row_at(t.menu, p.x - 1., p.y + 10.), None);
                }
            }
        }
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
