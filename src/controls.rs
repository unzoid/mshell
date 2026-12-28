//! Control Center uses the same point-space geometry for glass, pointer input,
//! keyboard navigation and painting. The space between tiles belongs to the desktop.
use crate::live;
use crate::menu::Menu;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Shape {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub radius: f32,
}
impl Shape {
    pub const fn new(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Self {
        Self { x, y, w, h, radius }
    }
    pub fn contains(self, x: f32, y: f32) -> bool {
        let u = (x - self.x).clamp(self.radius, self.w - self.radius);
        let v = (y - self.y).clamp(self.radius, self.h - self.radius);
        (x - self.x - u).powi(2) + (y - self.y - v).powi(2) <= self.radius.powi(2)
    }
    pub fn center(self) -> (f32, f32) {
        (self.x + self.w * 0.5, self.y + self.h * 0.5)
    }
}
const fn tile(x: f32, y: f32, w: f32) -> Shape {
    Shape::new(x, y, w, 64., 32.)
}
// CleanShot at 2x. The upper left module is the origin. Adjacent modules
// have 12 pt of open space. The edit button is its own piece of glass.
pub const TILES: [Shape; 12] = [
    tile(0., 0., 140.),
    tile(0., 76., 140.),
    tile(0., 152., 140.),
    Shape::new(152., 0., 140., 140., 36.),
    tile(152., 152., 64.),
    tile(228., 152., 64.),
    tile(0., 228., 64.),
    tile(76., 228., 64.),
    tile(152., 228., 140.),
    // The full-width sliders have continuous shoulders and straight ends.
    Shape::new(0., 304., 292., 64., 23.5),
    Shape::new(0., 380., 292., 64., 23.5),
    Shape::new(99.5, 460., 93., 24., 12.),
];
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Widget {
    Wifi,
    WifiSwitch,
    Hotspot,
    Networks,
    WifiSettings,
    Bluetooth,
    BluetoothSwitch,
    Sharing,
    SharingSwitch,
    // A line in the list of a Sound, Bluetooth or Nearby Sharing panel.
    Row(u8),
    PanelSettings,
    Multitasking,
    Mirror,
    Appearance,
    Taskbar,
    Focus,
    Previous,
    Play,
    Next,
    Display,
    DisplaySettings,
    DarkMode,
    NightShift,
    TrueTone,
    Brightness,
    Mute,
    Volume,
    Sound,
    Edit,
}
use Widget::*;
impl Widget {
    /// Rows that say Settings are the only ones that leave the shell.
    pub fn settings(self, menu: Menu) -> Option<&'static str> {
        Some(match (self, menu) {
            (WifiSettings, _) => "ms-settings:network-wifi",
            (Networks, _) => "ms-availablenetworks:",
            (DisplaySettings, _) => "ms-settings:display",
            (PanelSettings, Menu::Bluetooth(_)) => "ms-settings:bluetooth",
            (PanelSettings, Menu::Sharing) => "ms-settings:crossdevice",
            (PanelSettings, Menu::Sound(_)) => "ms-settings:sound",
            _ => return None,
        })
    }
    /// The module that a press or the pointer acts on in Control Center.
    pub fn module(self) -> Self {
        match self {
            WifiSwitch => Wifi,
            BluetoothSwitch => Bluetooth,
            SharingSwitch => Sharing,
            Brightness => Display,
            Volume | Mute => Sound,
            id => id,
        }
    }
    /// A module as wide as Control Center, whose content stays centered.
    pub fn is_wide(self) -> bool {
        matches!(self, Display | Sound)
    }
    pub fn expands(self) -> bool {
        matches!(self, Wifi | Bluetooth | Sharing | Display | Sound)
    }
    pub fn is_switch(self) -> bool {
        matches!(self, WifiSwitch | BluetoothSwitch | SharingSwitch)
    }
    pub fn track(self, menu: Menu) -> Option<(f32, f32)> {
        match self {
            Brightness if menu == Menu::DisplayDetail => Some((36.5, 270.)),
            Brightness => Some((36.5, 254.)),
            Volume if matches!(menu, Menu::Sound(_)) => Some((36.5, 262.)),
            Volume => Some((34., 214.)),
            _ => None,
        }
    }
    pub fn value_at(self, menu: Menu, x: f32) -> Option<u8> {
        let (min, max) = self.track(menu)?;
        let value = crate::live::value(x - min, max - min);
        Some((value.clamp(0., 1.) * 100.).round() as u8)
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Link {
    #[default]
    Offline,
    Wired,
    Wireless(String, bool),
    Other,
}
impl Link {
    pub fn name(&self) -> &str {
        match self {
            Self::Offline => "Not Connected",
            Self::Wired => "Ethernet",
            Self::Wireless(name, _) if !name.trim().is_empty() => name,
            Self::Wireless(..) => "Wi-Fi",
            Self::Other => "Connected",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub wifi: Option<bool>,
    pub bluetooth: Option<bool>,
    pub link: Link,
    pub volume: Option<u8>,
    pub muted: bool,
    pub brightness: Option<u8>,
    pub media: Option<(String, bool)>,
    pub dark: Option<bool>,
    pub night: Option<bool>,
    pub hdr: Option<bool>,
    pub focus: Option<bool>,
    pub taskbar_hidden: bool,
    pub hotspot: Option<bool>,
    // 0 off, 1 own devices, 2 everyone nearby.
    pub sharing: u8,
    pub devices: Vec<(String, bool)>,
    // Endpoint ID, name, and whether Windows plays through it.
    pub outputs: Vec<(String, String, bool)>,
}
/// Rows that fit a panel next to its header and footer.
pub const MAX_ROWS: usize = 6;
impl Status {
    pub fn sample() -> Self {
        Self {
            wifi: Some(true),
            bluetooth: Some(true),
            link: Link::Wireless("Wifi".into(), true),
            volume: Some(67),
            muted: false,
            brightness: Some(51),
            media: None,
            dark: Some(true),
            night: Some(false),
            hdr: Some(false),
            focus: Some(false),
            taskbar_hidden: false,
            hotspot: Some(false),
            sharing: 2,
            devices: vec![("Headphones".into(), true), ("Controller".into(), false)],
            outputs: vec![
                ("a".into(), "Speakers".into(), true),
                ("b".into(), "Headphones".into(), false),
            ],
        }
    }
    pub fn level(&self, id: Widget) -> Option<u8> {
        match id {
            Volume => self.volume,
            Brightness => self.brightness,
            _ => None,
        }
    }
    pub fn adjust(&mut self, id: Widget, value: u8) {
        match id {
            Volume => {
                self.volume = Some(value);
                self.muted = false;
            }
            Brightness => self.brightness = Some(value),
            _ => {}
        }
    }
    /// Show the result of a press at once. The worker confirms or reverts it.
    pub fn simulate(&mut self, id: Widget) {
        let flip = |v: &mut Option<bool>| *v = v.map(|on| !on);
        match id {
            Mute => self.muted = !self.muted,
            WifiSwitch => {
                flip(&mut self.wifi);
                if self.wifi == Some(false) && matches!(self.link, Link::Wireless(..)) {
                    self.link = Link::Offline;
                }
            }
            BluetoothSwitch => flip(&mut self.bluetooth),
            SharingSwitch => self.sharing = if self.sharing == 0 { 1 } else { 0 },
            Hotspot => flip(&mut self.hotspot),
            Appearance | DarkMode => flip(&mut self.dark),
            NightShift => flip(&mut self.night),
            TrueTone => flip(&mut self.hdr),
            Focus => flip(&mut self.focus),
            Taskbar => self.taskbar_hidden ^= true,
            Play => {
                if let Some((_, playing)) = &mut self.media {
                    *playing = !*playing
                }
            }
            _ => {}
        }
    }
    /// Whether pressing this control does something on this PC.
    pub fn can_press(&self, id: Widget) -> bool {
        match id {
            WifiSwitch => self.wifi.is_some(),
            BluetoothSwitch => self.bluetooth.is_some(),
            Hotspot => self.hotspot.is_some(),
            Appearance | DarkMode => self.dark.is_some(),
            NightShift => self.night.is_some(),
            TrueTone => self.hdr.is_some(),
            Focus => self.focus.is_some(),
            Previous | Play | Next => self.media.is_some(),
            Mute => self.volume.is_some(),
            SharingSwitch | Taskbar => true,
            _ => false,
        }
    }
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Target {
    pub id: Widget,
    pub area: Shape,
}
impl Target {
    const EMPTY: Self = Self {
        id: Wifi,
        area: Shape::new(0., 0., 0., 0., 0.),
    };
    fn new(id: Widget, area: Shape) -> Self {
        Self { id, area }
    }
}

/// Fixed-capacity stack list of panel targets (zero heap allocations on mouse move).
pub struct Targets {
    items: [Target; 24],
    len: usize,
}
impl Targets {
    fn new() -> Self {
        Self {
            items: [Target::EMPTY; 24],
            len: 0,
        }
    }
    fn push(&mut self, target: Target) {
        debug_assert!(self.len < self.items.len());
        self.items[self.len] = target;
        self.len += 1;
    }
}
impl std::ops::Deref for Targets {
    type Target = [Target];
    fn deref(&self) -> &[Target] {
        &self.items[..self.len]
    }
}
impl IntoIterator for Targets {
    type Item = Target;
    type IntoIter = std::iter::Take<std::array::IntoIter<Target, 24>>;
    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter().take(self.len)
    }
}
#[derive(Clone, PartialEq, Debug)]
pub struct Controls {
    pub status: Status,
    pub sample: bool,
    pub editing: bool,
    pub swap: Option<usize>,
    pub order: [Widget; 7],
    pub pressed: Option<Widget>,
    pub drag: Option<Widget>,
    pub from_center: bool,
    // Draw a focus ring only for someone who navigates by keyboard.
    pub keyboard: bool,
    // Leave out the slider or switch that a live control draws.
    pub bare: bool,
}
impl Default for Controls {
    fn default() -> Self {
        Self {
            status: Status::default(),
            sample: false,
            editing: false,
            swap: None,
            pressed: None,
            drag: None,
            from_center: false,
            keyboard: false,
            bare: false,
            order: [
                Wifi,
                Bluetooth,
                Sharing,
                Multitasking,
                Mirror,
                Appearance,
                Taskbar,
            ],
        }
    }
}
impl Controls {
    /// Where a module sits in Control Center after any rearranging.
    pub fn slot(&self, id: Widget) -> Option<usize> {
        match id {
            Focus => Some(8),
            Display => Some(9),
            Sound => Some(10),
            Edit => Some(11),
            _ => {
                let i = self.order.iter().position(|&w| w == id)?;
                Some(if i < 3 { i } else { i + 1 })
            }
        }
    }
    /// The panel behind a module, sized for what there is to list.
    pub fn panel(&self, id: Widget) -> Option<Menu> {
        let rows = |n: usize| n.clamp(1, MAX_ROWS) as u8;
        Some(match id {
            Wifi => Menu::Network,
            Bluetooth => Menu::Bluetooth(rows(self.status.devices.len())),
            Sharing => Menu::Sharing,
            Display => Menu::DisplayDetail,
            Sound => Menu::Sound(rows(self.status.outputs.len())),
            _ => return None,
        })
    }
    /// The slider or switch that a panel shows, or Control Center under the pointer.
    pub fn live(&self, menu: Menu, over: Option<Widget>) -> Option<(Widget, live::Value)> {
        let s = &self.status;
        let id = match (menu, over.map(Widget::module)) {
            (Menu::Network, _) => WifiSwitch,
            (Menu::Bluetooth(_), _) => BluetoothSwitch,
            (Menu::Sharing, _) => SharingSwitch,
            (Menu::DisplayDetail, _) => Brightness,
            (Menu::Sound(_), _) => Volume,
            (Menu::Control, Some(Display)) if !self.editing => Brightness,
            (Menu::Control, Some(Sound)) if !self.editing => Volume,
            _ => return None,
        };
        let value = match id {
            WifiSwitch => live::Value::Toggle(s.wifi),
            BluetoothSwitch => live::Value::Toggle(s.bluetooth),
            SharingSwitch => live::Value::Toggle(Some(s.sharing > 0)),
            Volume if s.muted => s.volume.map(|_| live::Value::Level(0.))?,
            _ => live::Value::Level(f32::from(s.level(id)?) / 100.),
        };
        Some((id, value))
    }
    /// The live control that the pointer holds.
    pub fn held(&self, menu: Option<Menu>) -> Option<Widget> {
        let switch = self.pressed.filter(|id| id.is_switch());
        self.drag
            .or(switch.filter(|_| menu.is_some_and(|m| m != Menu::Control)))
    }
    pub fn leave(&mut self) {
        self.editing = false;
        self.swap = None;
        self.pressed = None;
        self.drag = None;
        self.from_center = false;
    }
    pub fn edit(&mut self, id: Widget) {
        if id == Edit {
            self.editing = !self.editing;
            self.swap = None;
        } else if let Some(i) = self.order.iter().position(|&w| w == id) {
            match self.swap {
                Some(first) if (first < 3) == (i < 3) => {
                    self.order.swap(first, i);
                    self.swap = None;
                }
                _ => self.swap = Some(i),
            }
        }
    }
    pub fn targets(&self, menu: Menu) -> Targets {
        use Target as T;
        let area = Shape::new;
        let mut v = Targets::new();
        if menu == Menu::DisplayDetail {
            if self.status.brightness.is_some() {
                v.push(T::new(Brightness, area(10., 34., 288., 34., 15.)));
            }
            for (i, id) in [DarkMode, NightShift, TrueTone].into_iter().enumerate() {
                v.push(T::new(id, area(4. + i as f32 * 101.5, 69., 97., 84., 15.)));
            }
            v.push(T::new(DisplaySettings, area(7., 163., 294., 22., 10.)));
            return v;
        }
        if menu == Menu::Network {
            if self.status.can_press(WifiSwitch) {
                v.push(T::new(WifiSwitch, area(240., 9., 54., 24., 12.)));
            }
            if self.status.can_press(Hotspot) {
                v.push(T::new(Hotspot, area(7., 70., 294., 32., 10.)));
            }
            v.push(T::new(Networks, area(7., 178., 294., 22., 10.)));
            v.push(T::new(WifiSettings, area(7., 211., 294., 22., 10.)));
            return v;
        }
        if let Some((first, _)) = menu.list() {
            let rows = match menu {
                Menu::Sound(_) => {
                    if self.status.volume.is_some() {
                        v.push(T::new(Mute, area(8., 39., 25., 25., 12.)));
                        v.push(T::new(Volume, area(33., 38., 240., 26., 12.)));
                    }
                    self.status.outputs.len()
                }
                Menu::Sharing => {
                    v.push(T::new(SharingSwitch, area(240., 9., 54., 24., 12.)));
                    2
                }
                _ => {
                    if self.status.bluetooth.is_some() {
                        v.push(T::new(BluetoothSwitch, area(240., 9., 54., 24., 12.)));
                    }
                    // Windows has no way to connect a paired device for an app.
                    0
                }
            };
            for i in 0..rows.min(MAX_ROWS) {
                let y = first + i as f32 * Menu::LIST_ROW;
                v.push(T::new(Row(i as u8), area(7., y - 16., 294., 32., 10.)));
            }
            v.push(T::new(
                PanelSettings,
                area(7., menu.height() - 29., 294., 22., 10.),
            ));
            return v;
        }
        if menu != Menu::Control {
            return v;
        }
        for (i, &id) in self.order.iter().enumerate() {
            // The round icon is a switch of its own. The rest of the module expands.
            if i < 3 && !self.editing {
                let switch = match id {
                    Wifi => WifiSwitch,
                    Bluetooth => BluetoothSwitch,
                    _ => SharingSwitch,
                };
                v.push(T::new(switch, area(14., TILES[i].y + 14., 36., 36., 18.)));
            }
            v.push(T::new(id, TILES[if i < 3 { i } else { i + 1 }]));
        }
        if !self.editing {
            v.push(T::new(Focus, TILES[8]));
            if self.status.media.is_some() {
                for (i, id) in [Previous, Play, Next].into_iter().enumerate() {
                    v.push(T::new(id, area(160. + 41. * i as f32, 93., 41., 36., 16.)));
                }
            }
            if self.status.brightness.is_some() {
                v.push(T::new(Brightness, area(10., 331., 272., 31., 15.)));
            }
            v.push(T::new(Display, TILES[9]));
            if self.status.volume.is_some() {
                v.push(T::new(Mute, area(8., 410., 25., 25., 12.)));
                v.push(T::new(Volume, area(33., 410., 188., 26., 12.)));
            }
            v.push(T::new(Sound, TILES[10]));
        }
        v.push(T::new(Edit, TILES[11]));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tile_positions_and_drag_values_match_the_drawn_tracks() {
        let mut c = Controls {
            status: Status::sample(),
            ..Default::default()
        };
        let hit = |c: &Controls, x, y| {
            c.targets(Menu::Control)
                .into_iter()
                .find(|t| t.area.contains(x, y))
                .map(|t| t.id)
        };
        for (x, y, want) in [
            (146., 32., None),
            (32., 32., Some(WifiSwitch)),
            (80., 32., Some(Wifi)),
            (50., 70., None),
            (125., 346., Some(Brightness)),
            (21., 422., Some(Mute)),
            (21., 402., Some(Sound)),
            (130., 422., Some(Volume)),
            (250., 422., Some(Sound)),
        ] {
            assert_eq!(hit(&c, x, y), want);
        }
        for id in [Volume, Brightness] {
            let (start, end) = id.track(Menu::Control).unwrap();
            assert_eq!(id.value_at(Menu::Control, -50.), Some(0));
            assert_eq!(id.value_at(Menu::Control, (start + end) * 0.5), Some(50));
            assert_eq!(id.value_at(Menu::Control, 360.), Some(100));
        }
        c.status.volume = None;
        c.status.brightness = None;
        assert_eq!(hit(&c, 130., 422.), Some(Sound));
        assert_eq!(hit(&c, 130., 346.), Some(Display));
        c.edit(Edit);
        c.edit(Wifi);
        c.edit(Taskbar);
        assert_eq!(c.order[0], Wifi);
        assert_eq!(hit(&c, 130., 422.), None);
        c.edit(Mirror);
        assert_eq!(c.order[4], Taskbar);
        c.leave();
        assert_eq!(hit(&c, 256., 181.), Some(Taskbar));
    }
}
