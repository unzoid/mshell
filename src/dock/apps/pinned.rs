//! Apps the owner keeps: the pins of the Windows taskbar, and the login items we make for them.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RegGetValueW};
use windows::core::PCWSTR;

use super::favorites::parse_favorites;
use super::shortcut::{is_lnk, read_shortcut, write_shortcut};
use super::win::{Com, is_exe, is_path_key, norm_path, wide};
use super::{App, AppKey, Launch};

const TASKBAND_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Taskband";
const STARTUP_PREFIX: &str = "Dock - ";
/// File Explorer's app id in `shell:AppsFolder`.
pub(crate) const EXPLORER_AUMID: &str = "Microsoft.Windows.Explorer";

/// What the owner has pinned to the Windows taskbar, left to right.
///
/// The order and the app ids come from `Taskband\Favorites`, which is a binary value; see
/// `favorites.rs` for its layout. Pins that the value does not mention, or all pins when the value
/// cannot be read, follow in the order the shortcut files were created.
pub fn pinned() -> Vec<App> {
    let _com = Com::init();
    let Some(dir) = taskbar_pins_dir() else {
        return Vec::new();
    };
    let mut files: HashMap<String, (PathBuf, Option<SystemTime>)> = HashMap::new();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_lnk(&path) {
            continue;
        }
        let Some(name) = path
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
        else {
            continue;
        };
        let created = entry.metadata().ok().and_then(|m| m.created().ok());
        files.insert(name, (path, created));
    }

    let entries = favorites_blob()
        .map(|b| parse_favorites(&b))
        .unwrap_or_default();
    let mut out = Vec::new();
    let mut used = HashSet::new();
    for entry in entries {
        let key = entry.file.to_ascii_lowercase();
        if let Some((path, _)) = files.get(&key)
            && used.insert(key)
        {
            out.push(pin_app(path, entry.aumid));
        }
    }
    let mut rest: Vec<_> = files
        .into_iter()
        .filter(|(name, _)| !used.contains(name))
        .collect();
    rest.sort_by(|a, b| a.1.1.cmp(&b.1.1).then_with(|| a.0.cmp(&b.0)));
    for (_, (path, _)) in rest {
        out.push(pin_app(&path, None));
    }
    out
}

pub(crate) fn taskbar_pins_dir() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(appdata)
            .join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"),
    )
}

/// The `.lnk` files directly in a folder, by name.
pub(crate) fn lnk_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_lnk(p) && p.is_file())
        .collect();
    out.sort();
    out
}

/// `Favorites` of `Taskband`, which lists the pins in order with their app ids.
fn favorites_blob() -> Option<Vec<u8>> {
    let subkey = wide(TASKBAND_KEY);
    let value = wide("Favorites");
    let mut size = 0u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_BINARY,
            None,
            None,
            Some(&mut size),
        )
    };
    if status.0 != 0 || size == 0 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_BINARY,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status.0 != 0 {
        return None;
    }
    buf.truncate(size as usize);
    Some(buf)
}

/// A pinned shortcut as an app. Clicking it opens the shortcut itself, with its arguments and
/// working directory, which is how the owner pinned it.
fn pin_app(path: &Path, favorites_aumid: Option<String>) -> App {
    let shortcut = read_shortcut(path);
    let aumid = favorites_aumid
        .or_else(|| shortcut.aumid.clone())
        .or_else(|| apps_folder_arg(&shortcut.args));
    let program = shortcut.target.clone().filter(|target| {
        !(target
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("explorer.exe"))
            && apps_folder_arg(&shortcut.args).is_some())
    });
    let key = match (&aumid, &shortcut.target) {
        (Some(id), _) => AppKey(id.to_ascii_lowercase()),
        (None, Some(target)) => AppKey(norm_path(target)),
        (None, None) => AppKey(norm_path(path)),
    };
    App {
        key,
        name: shortcut.name,
        launch: Launch::Path(path.to_path_buf()),
        program,
    }
}

/// The app id in arguments such as `shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App`,
/// which is how shortcuts to packaged apps start them.
pub(crate) fn apps_folder_arg(args: &str) -> Option<String> {
    let lower = args.to_ascii_lowercase();
    let at = lower.find("shell:appsfolder\\")? + "shell:appsfolder\\".len();
    let rest = args.get(at..)?;
    let id: String = rest
        .chars()
        .take_while(|c| !c.is_whitespace() && *c != '"')
        .collect();
    (!id.is_empty()).then_some(id)
}

/// `%WINDIR%\explorer.exe`, which starts apps by app id.
pub(crate) fn explorer_exe() -> PathBuf {
    std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("explorer.exe")
}

/// Where our login shortcuts live: the user's `shell:startup` folder.
fn startup_dir() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs\Startup"))
}

/// Our own shortcut for an app in `shell:startup`. Its name starts with `Dock - ` so that a
/// shortcut the app or the owner made is never taken for ours.
pub(crate) fn startup_link(app: &App) -> Option<PathBuf> {
    let dir = startup_dir()?;
    let clean: String = app
        .name
        .chars()
        .map(|c| {
            if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let clean = clean.trim().trim_end_matches('.').trim();
    let clean = if clean.is_empty() { "App" } else { clean };
    Some(dir.join(format!("{STARTUP_PREFIX}{clean}.lnk")))
}

/// Whether the app starts when the owner logs in, by a shortcut that we made.
pub fn opens_at_login(app: &App) -> bool {
    startup_link(app).is_some_and(|link| link.is_file())
}

/// Adds or removes our shortcut in `shell:startup`. Returns at once; the work runs on a thread.
pub fn set_opens_at_login(app: &App, on: bool) {
    let app = app.clone();
    super::actions::spawn("dock-login", move || {
        let Some(link) = startup_link(&app) else {
            return;
        };
        if !on {
            let _ = std::fs::remove_file(&link);
            return;
        }
        let _com = Com::init();
        let aumid = (!is_path_key(&app.key.0)).then(|| app.key.0.clone());
        let (target, args) = match &app.launch {
            Launch::Id(id) => (explorer_exe(), format!("shell:AppsFolder\\{id}")),
            Launch::Path(path) => {
                let program = app.program.clone().filter(|p| is_exe(p));
                (program.unwrap_or_else(|| path.clone()), String::new())
            }
        };
        let _ = write_shortcut(&link, &target, &args, aumid.as_deref(), &app.name);
    });
}

#[cfg(test)]
mod tests {
    use super::{EXPLORER_AUMID, apps_folder_arg, startup_link};
    use crate::dock::apps::{App, AppKey, Launch};

    #[test]
    fn reads_an_apps_folder_argument() {
        assert_eq!(
            apps_folder_arg(r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App")
                .as_deref(),
            Some("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App")
        );
        assert_eq!(
            apps_folder_arg(r#""shell:AppsFolder\Some.App!Id" --flag"#).as_deref(),
            Some("Some.App!Id")
        );
        assert_eq!(
            apps_folder_arg("--source-shortcut-location=start-menu"),
            None
        );
        assert_eq!(apps_folder_arg("shell:AppsFolder\\"), None);
        assert_eq!(EXPLORER_AUMID, "Microsoft.Windows.Explorer");
    }

    #[test]
    fn our_login_shortcut_has_a_safe_name() {
        let app = App {
            key: AppKey("com.example.app".into()),
            name: r#"Bad: name/with*chars?."#.into(),
            launch: Launch::Id("com.example.app".into()),
            program: None,
        };
        let link = startup_link(&app).unwrap();
        let file = link.file_name().unwrap().to_string_lossy().into_owned();
        assert!(file.starts_with("Dock - "));
        assert!(file.ends_with(".lnk"));
        assert!(!file.contains([':', '/', '*', '?']));
        assert_eq!(link.parent().unwrap().file_name().unwrap(), "Startup");
        assert_eq!(
            link.parent()
                .unwrap()
                .parent()
                .unwrap()
                .file_name()
                .unwrap(),
            "Programs"
        );
        assert!(
            link.to_string_lossy()
                .contains(r"Microsoft\Windows\Start Menu\Programs\Startup")
        );
    }
}
