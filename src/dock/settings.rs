//! What the user chose for the Dock, kept in a file.
use super::{
    apps::{self, App, AppKey, Launch},
    geometry::Metrics,
};
use icon_looks::{Look, Shade};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The looks that macOS has for its icons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icons {
    Default,
    Dark,
    Clear,
    Tinted,
}

impl Icons {
    pub const ALL: [(Self, &str); 4] = [
        (Self::Default, "Default"),
        (Self::Dark, "Dark"),
        (Self::Clear, "Clear"),
        (Self::Tinted, "Tinted"),
    ];
}

/// Icons can be tinted with these.
pub const TINTS: [(&str, [u8; 3]); 8] = [
    ("Blue", [0x4a, 0x9b, 0xf7]),
    ("Purple", [0xb0, 0x6a, 0xf0]),
    ("Pink", [0xf5, 0x6a, 0xa8]),
    ("Red", [0xf2, 0x5c, 0x5c]),
    ("Orange", [0xf5, 0x97, 0x3c]),
    ("Yellow", [0xf2, 0xc9, 0x3e]),
    ("Green", [0x5a, 0xc8, 0x6c]),
    ("Graphite", [0xa3, 0xa8, 0xb3]),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub icons: Icons,
    pub tint: [u8; 3],
    /// How large tiles are, in points.
    pub tile: f64,
    pub magnifies: bool,
    /// How large they get below the pointer.
    pub large: f64,
    /// The Dock is only there when the pointer is at the edge of the screen.
    pub hides: bool,
    /// Windows go into the Dock like a genie, or else they only shrink.
    pub genie: bool,
    /// The taskbar of Windows is out of the way.
    pub replaces: bool,
    pub pins: Vec<App>,
}

pub const TILES: std::ops::RangeInclusive<f64> = 16.0..=128.0;

impl Default for Settings {
    fn default() -> Self {
        Self {
            icons: Icons::Default,
            tint: TINTS[0].1,
            tile: 64.,
            magnifies: false,
            large: 128.,
            hides: false,
            genie: true,
            replaces: true,
            pins: Vec::new(),
        }
    }
}

fn file() -> Option<PathBuf> {
    let folder = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Glass Shell");
    Some(folder.join("dock.json"))
}

impl Settings {
    /// The first time, the Dock begins with the pins of the taskbar.
    pub fn load() -> Self {
        let kept = file().and_then(|file| std::fs::read_to_string(file).ok());
        let own = kept.and_then(|own| serde_json::from_str(&own).ok());
        let own: Value = own.unwrap_or_default();
        let mut all = Self::read(&own);
        if own["apps"].is_null() {
            all.pins = apps::pinned();
        }
        all
    }

    pub fn save(&self) {
        keep_in_file(self.write());
    }

    pub fn look(&self) -> Look {
        match self.icons {
            Icons::Default => Look::Default,
            Icons::Dark => Look::Dark,
            Icons::Clear => Look::Clear(Shade::Dark),
            Icons::Tinted => Look::Tinted(Shade::Dark, self.tint),
        }
    }

    pub fn metrics(&self) -> Metrics {
        Metrics {
            tile: self.tile,
            large: if self.magnifies {
                self.large.max(self.tile)
            } else {
                self.tile
            },
        }
    }

    /// How much magnification there is, from 0 for none to 1 for the most.
    pub fn magnified(&self) -> f64 {
        let more = self.metrics().large - self.tile;
        (more / (TILES.end() - self.tile).max(1.)).clamp(0., 1.)
    }

    pub fn magnify(&mut self, part: f64) {
        let large = self.tile + (TILES.end() - self.tile) * part.clamp(0., 1.);
        self.magnifies = large.round() > self.tile;
        if self.magnifies {
            self.large = large.round();
        }
    }

    pub fn is_pinned(&self, key: &AppKey) -> bool {
        self.pins.iter().any(|own| own.key == *key)
    }

    /// What is missing or makes no sense stays as it is by default.
    fn read(own: &Value) -> Self {
        let base = Self::default();
        let yes = |name: &str, other| own[name].as_bool().unwrap_or(other);
        let size = |name: &str, other: f64| {
            let own = own[name].as_f64().filter(|own| own.is_finite());
            own.map_or(other, |own| own.clamp(*TILES.start(), *TILES.end()).round())
        };
        let icons = own["icons"].as_str();
        let tint = own["tint"].as_str().and_then(|own| {
            let own = own.strip_prefix('#').filter(|own| own.len() == 6)?;
            let [_, r, g, b] = u32::from_str_radix(own, 16).ok()?.to_be_bytes();
            Some([r, g, b])
        });
        Self {
            icons: Icons::ALL
                .iter()
                .find(|(_, name)| icons.is_some_and(|own| own.eq_ignore_ascii_case(name)))
                .map_or(base.icons, |own| own.0),
            tint: tint.unwrap_or(base.tint),
            tile: size("size", base.tile),
            magnifies: yes("magnification", base.magnifies),
            large: size("magnified_size", base.large),
            hides: yes("autohide", base.hides),
            genie: yes("genie", base.genie),
            replaces: yes("hide_windows_taskbar", base.replaces),
            pins: own["apps"]
                .as_array()
                .map(|all| all.iter().filter_map(read_app).collect())
                .unwrap_or_default(),
        }
    }

    fn write(&self) -> Value {
        let mut own = json!({
            "size": self.tile,
            "magnification": self.magnifies,
            "magnified_size": self.large,
            "autohide": self.hides,
            "genie": self.genie,
            "hide_windows_taskbar": self.replaces,
            "apps": self.pins.iter().map(write_app).collect::<Vec<_>>(),
        });
        if let (Value::Object(own), Value::Object(look)) =
            (&mut own, write_look(self.icons, self.tint))
        {
            own.extend(look);
        }
        own
    }
}

fn read_app(own: &Value) -> Option<App> {
    let text = |name: &str| own[name].as_str().map(str::to_owned);
    Some(App {
        key: AppKey(text("key")?),
        name: text("name")?,
        launch: match (text("id"), text("path")) {
            (Some(id), _) => Launch::Id(id),
            (None, Some(path)) => Launch::Path(path.into()),
            _ => return None,
        },
        program: text("program").map(PathBuf::from),
    })
}

fn write_app(own: &App) -> Value {
    let (id, path) = match &own.launch {
        Launch::Id(id) => (Some(id), None),
        Launch::Path(path) => (None, Some(path)),
    };
    json!({
        "key": own.key.0,
        "name": own.name,
        "id": id,
        "path": path,
        "program": own.program,
    })
}

fn keep_in_file(own: Value) {
    let done = file().ok_or_else(|| std::io::ErrorKind::NotFound.into());
    if let Err(error) = done.and_then(|file| keep(&file, own)) {
        eprintln!("The settings of the Dock were not saved: {error}");
    }
}

/// Only these two, for when there is no Dock.
pub fn save_look(icons: Icons, tint: [u8; 3]) {
    keep_in_file(write_look(icons, tint));
}

fn write_look(icons: Icons, [r, g, b]: [u8; 3]) -> Value {
    let icons = Icons::ALL.iter().find(|own| own.0 == icons);
    json!({
        "icons": icons.map(|own| own.1),
        "tint": format!("#{r:02x}{g:02x}{b:02x}"),
    })
}

/// Puts these into the file. All else that is there stays, and if it can't be understood there
/// will be a copy beside it.
pub(crate) fn keep(file: &Path, own: Value) -> std::io::Result<()> {
    let mut whole = match std::fs::read(file) {
        Ok(text) => match serde_json::from_slice(&text) {
            Ok(Value::Object(all)) => all,
            _ => {
                std::fs::copy(file, file.with_extension("broken.json"))?;
                Default::default()
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Default::default(),
        // It may be fine, so it isn't written over.
        Err(error) => return Err(error),
    };
    if let Value::Object(own) = own {
        whole.extend(own);
    }
    replace(file, &format!("{:#}", Value::Object(whole)))
}

/// The file is the one before or the new one, whatever happens.
fn replace(file: &Path, text: &str) -> std::io::Result<()> {
    let folder = file.parent().ok_or(std::io::ErrorKind::NotFound)?;
    std::fs::create_dir_all(folder)?;
    let new = tempfile::NamedTempFile::new_in(folder)?;
    std::fs::write(new.path(), text)?;
    new.persist(file)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_keeps_what_is_not_ours_and_a_broken_one_has_a_copy() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("dock.json");
        std::fs::write(&file, r#"{"later": 1, "size": 40}"#).unwrap();
        keep(&file, json!({"size": 60})).unwrap();
        let read = || serde_json::from_slice::<Value>(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(read(), json!({"later": 1, "size": 60}));
        std::fs::write(&file, "{ half").unwrap();
        keep(&file, json!({"size": 70})).unwrap();
        assert_eq!(read(), json!({"size": 70}));
        let copy = std::fs::read_to_string(folder.path().join("dock.broken.json"));
        assert_eq!(copy.unwrap(), "{ half");
    }

    #[test]
    fn what_was_kept_comes_back() {
        let own = Settings {
            icons: Icons::Tinted,
            tint: TINTS[4].1,
            tile: 48.,
            magnifies: true,
            large: 96.,
            hides: true,
            genie: false,
            replaces: false,
            pins: vec![
                App {
                    key: AppKey("com.discord".into()),
                    name: "Discord".into(),
                    launch: Launch::Id("com.discord".into()),
                    program: None,
                },
                App {
                    key: AppKey(r"c:\apps\tool.exe".into()),
                    name: "Tool \"2\"".into(),
                    launch: Launch::Path(r"C:\Apps\Tool.lnk".into()),
                    program: Some(r"C:\Apps\tool.exe".into()),
                },
            ],
        };
        let text = own.write().to_string();
        assert_eq!(Settings::read(&serde_json::from_str(&text).unwrap()), own);
    }

    #[test]
    fn magnification_goes_from_the_tile_to_the_most() {
        let mut own = Settings::default();
        assert_eq!(own.magnified(), 0.);
        own.magnify(0.5);
        assert_eq!((own.magnifies, own.large), (true, 96.));
        assert_eq!(own.magnified(), 0.5);
        own.magnify(2.);
        assert_eq!(own.metrics().large, 128.);
        // Without any, it is off, and turning it on again brings back what it was.
        own.magnify(0.);
        assert_eq!((own.magnifies, own.large), (false, 128.));
        own.tile = 128.;
        own.magnify(1.);
        assert!(!own.magnifies);
        assert_eq!(own.magnified(), 0.);
    }

    #[test]
    fn nonsense_in_the_file_is_left_out() {
        let own = json!({
            "icons": "Sparkly", "tint": "#12345é", "size": 4000, "autohide": "yes",
            "apps": [{"name": "No key"}, {"key": "k", "name": "K", "path": "C:\\k.exe"}, 7],
        });
        let own = Settings::read(&own);
        assert_eq!((own.icons, own.tint), (Icons::Default, TINTS[0].1));
        assert_eq!((own.tile, own.hides), (128., false));
        assert_eq!(own.pins.len(), 1);
    }
}
