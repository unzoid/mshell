//! What somebody chose for all of the shell, kept in a file. Whoever shows something of it is told
//! by a message when it changes, and then looks here.
use crate::{
    clarity,
    dock::settings::{Icons, Settings, replace},
    widgets::weather::Place,
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{LazyLock, Mutex, MutexGuard},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
    UI::WindowsAndMessaging::{PostMessageW, WM_APP},
};
use windows::core::w;

/// Something here is different now.
pub const CHANGED: u32 = WM_APP + 70;

/// Of the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    /// How solid the glass is, see [`clarity`].
    pub glass: f64,
    /// Widgets are on the desktop.
    pub widgets: bool,
    pub side: Side,
    /// Where the weather is of.
    pub place: Option<Place>,
    /// Our menu comes instead of that of Windows.
    pub right_click: bool,
    /// The Dock keeps these two.
    pub icons: Icons,
    pub tint: [u8; 3],
}

impl Default for Prefs {
    fn default() -> Self {
        let dock = Settings::default();
        Self {
            glass: clarity::MIDDLE,
            widgets: true,
            side: Side::Left,
            place: None,
            right_click: true,
            icons: dock.icons,
            tint: dock.tint,
        }
    }
}

struct Kept {
    prefs: Prefs,
    /// All of the file, with what a newer version put there.
    whole: Value,
    listeners: Vec<isize>,
}

static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(|| {
    Mutex::new(Kept {
        prefs: Prefs::default(),
        whole: json!({}),
        listeners: Vec::new(),
    })
});

fn kept() -> MutexGuard<'static, Kept> {
    KEPT.lock().unwrap_or_else(|own| own.into_inner())
}

fn file() -> Option<PathBuf> {
    let folder = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Glass Shell");
    Some(folder.join("shell.json"))
}

/// Once, when the shell starts.
pub fn load() {
    let text = file().and_then(|file| std::fs::read_to_string(file).ok());
    let whole: Option<Value> = text.and_then(|own| serde_json::from_str(&own).ok());
    let mut whole = whole.filter(Value::is_object).unwrap_or_else(|| json!({}));
    if whole.get("weather_place").is_none()
        && let Some(place) = place_before()
    {
        whole["weather_place"] = place;
    }
    let dock = Settings::load();
    let mut own = kept();
    own.prefs = Prefs {
        icons: dock.icons,
        tint: dock.tint,
        ..read(&whole)
    };
    own.whole = whole;
    clarity::set_level(own.prefs.glass);
}

/// The taskbar of widgets has weather too, and keeps where it is of here.
fn place_before() -> Option<Value> {
    let text = std::fs::read_to_string(file()?.with_file_name("weather.json")).ok()?;
    let own: Value = serde_json::from_str(&text).ok()?;
    Place::from_json(&own["place"]).map(|own| own.to_json())
}

/// Whether the desktop of Windows has icons.
fn shows_icons() -> bool {
    let mut hidden = 0u32;
    let mut size = size_of::<u32>() as u32;
    let found = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced"),
            w!("HideIcons"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut hidden).cast()),
            Some(&mut size),
        )
    };
    found.is_err() || hidden == 0
}

fn read(own: &Value) -> Prefs {
    let base = Prefs::default();
    let yes = |name: &str, other| own[name].as_bool().unwrap_or(other);
    Prefs {
        glass: own["liquid_glass"]
            .as_f64()
            .map_or(base.glass, |own| own.clamp(0., 1.)),
        widgets: yes("widgets", base.widgets),
        side: match own["widgets_side"].as_str() {
            Some("left") => Side::Left,
            Some("right") => Side::Right,
            // Windows has its icons on the left, and macOS its widgets.
            _ if shows_icons() => Side::Right,
            _ => Side::Left,
        },
        place: Place::from_json(&own["weather_place"]),
        right_click: yes("right_click", base.right_click),
        ..base
    }
}

fn write(own: &Prefs, whole: &mut Value) {
    whole["liquid_glass"] = json!((own.glass * 1000.).round() / 1000.);
    whole["widgets"] = json!(own.widgets);
    whole["widgets_side"] = json!(match own.side {
        Side::Left => "left",
        Side::Right => "right",
    });
    whole["weather_place"] = own.place.as_ref().map_or(Value::Null, Place::to_json);
    whole["right_click"] = json!(own.right_click);
}

pub fn get() -> Prefs {
    kept().prefs.clone()
}

/// The window gets [`CHANGED`] from now on.
pub fn listen(hwnd: HWND) {
    let mut own = kept();
    let hwnd = hwnd.0 as isize;
    if !own.listeners.contains(&hwnd) {
        own.listeners.push(hwnd);
    }
}

pub fn leave(hwnd: HWND) {
    kept().listeners.retain(|own| *own != hwnd.0 as isize);
}

/// Changes something, for now. [`save`] keeps it.
pub fn change(how: impl FnOnce(&mut Prefs)) {
    let mut own = kept();
    let before = own.prefs.clone();
    how(&mut own.prefs);
    if own.prefs == before {
        return;
    }
    clarity::set_level(own.prefs.glass);
    drop(own);
    tell();
}

/// Everybody has to look here again.
pub fn tell() {
    for hwnd in &kept().listeners {
        unsafe {
            let _ = PostMessageW(Some(HWND(*hwnd as *mut _)), CHANGED, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn save() {
    let text = {
        let mut own = kept();
        let Kept { prefs, whole, .. } = &mut *own;
        write(prefs, whole);
        format!("{whole:#}")
    };
    let done = file().ok_or_else(|| std::io::ErrorKind::NotFound.into());
    if let Err(error) = done.and_then(|file| replace(&file, &text)) {
        eprintln!("The settings were not saved: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_kept_comes_back_with_what_a_newer_one_put_there() {
        let own = Prefs {
            glass: 0.25,
            widgets: false,
            right_click: false,
            ..Prefs::default()
        };
        let mut whole = json!({"later": [1, 2], "widgets": true});
        write(&own, &mut whole);
        assert_eq!(read(&whole), own);
        assert_eq!(whole["later"], json!([1, 2]));
    }

    #[test]
    fn nonsense_in_the_file_is_left_out() {
        let own = read(&json!({"liquid_glass": 7, "widgets": "no", "right_click": null}));
        assert_eq!(
            own,
            Prefs {
                glass: 1.,
                ..Prefs::default()
            }
        );
    }
}
