//! Shortcuts of the Start menu and the taskbar: what they start, what they are called, and the app
//! id they carry.

use std::path::{Path, PathBuf};

use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ,
};
use windows::Win32::UI::Shell::PropertiesSystem::{
    GPS_DEFAULT, IPropertyStore, SHGetPropertyStoreFromParsingName,
};
use windows::Win32::UI::Shell::{IShellLinkW, SLGP_RAWPATH, ShellLink};
use windows::core::{Interface, PCWSTR};

use super::win::{PKEY_APP_USER_MODEL_ID, expand_env, from_wide, is_exe, norm_path, wide};

/// A shortcut file, read once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Shortcut {
    /// As the Start menu calls it: the file name without `.lnk`.
    pub name: String,
    pub path: PathBuf,
    /// The program or file the shortcut starts, with environment variables expanded.
    pub target: Option<PathBuf>,
    pub args: String,
    /// Where the icon comes from. Launchers such as Discord's stub point this at the program they
    /// start, which is the only place that names it.
    pub icon: Option<PathBuf>,
    /// `System.AppUserModel.ID` of the shortcut, if it has one.
    pub aumid: Option<String>,
}

/// Reads a shortcut file. COM must be initialized on the calling thread.
pub(crate) fn read_shortcut(path: &Path) -> Shortcut {
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (target, args, icon) = read_link(path);
    Shortcut {
        name,
        path: path.to_path_buf(),
        target,
        args,
        icon,
        aumid: shortcut_aumid(path),
    }
}

/// Whether the shortcut starts its target program by itself rather than opening a document or
/// folder with it: `--profile-directory=Default` is a switch, `"C:\Program Files\..."` is not.
fn starts_program(args: &str) -> bool {
    let args = args.trim();
    args.is_empty() || args.starts_with('-') || args.starts_with('/')
}

const JUNK: &[&str] = &[
    "uninstall",
    "readme",
    "read me",
    "release notes",
    "documentation",
    "manual",
    "license",
    "website",
    "help",
    "on the web",
];

fn is_junk(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    JUNK.iter().any(|j| lower.contains(j))
}

/// The shortcut that belongs to a program. One that starts the program by its path wins over one
/// that only uses it for its icon. Within each kind a shortcut with an app id wins, then one whose
/// name is not a help page, then the shortest name.
pub(crate) fn match_shortcut<'a>(shortcuts: &'a [Shortcut], exe: &Path) -> Option<&'a Shortcut> {
    let exe = norm_path(exe);
    let by_target = shortcuts.iter().filter(|s| {
        starts_program(&s.args) && s.target.as_deref().is_some_and(|t| norm_path(t) == exe)
    });
    let by_icon = shortcuts.iter().filter(|s| {
        s.icon
            .as_deref()
            .is_some_and(|i| is_exe(i) && norm_path(i) == exe)
    });
    pick(by_target).or_else(|| pick(by_icon))
}

fn pick<'a>(candidates: impl Iterator<Item = &'a Shortcut>) -> Option<&'a Shortcut> {
    candidates.min_by_key(|s| {
        (
            s.aumid.is_none(),
            is_junk(&s.name),
            s.name.len(),
            s.path.to_string_lossy().to_ascii_lowercase(),
        )
    })
}

/// Every `.lnk` under the Start menu of the user and of all users.
pub(crate) fn start_menu_shortcuts() -> Vec<Shortcut> {
    let mut out = Vec::new();
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let dir = PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs");
        collect_lnks(&dir, 0, &mut out);
    }
    if let Some(program_data) = std::env::var_os("ProgramData") {
        let dir = PathBuf::from(program_data).join(r"Microsoft\Windows\Start Menu\Programs");
        collect_lnks(&dir, 0, &mut out);
    }
    out
}

fn collect_lnks(dir: &Path, depth: usize, out: &mut Vec<Shortcut>) {
    if depth > 5 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_lnks(&path, depth + 1, out);
        } else if is_lnk(&path) {
            out.push(read_shortcut(&path));
        }
    }
}

pub(crate) fn is_lnk(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
}

/// `System.AppUserModel.ID` of a shortcut file. COM must be initialized on the calling thread.
pub(crate) fn shortcut_aumid(path: &Path) -> Option<String> {
    let path = wide(&path.to_string_lossy());
    unsafe {
        let store: IPropertyStore =
            SHGetPropertyStoreFromParsingName(PCWSTR(path.as_ptr()), None, GPS_DEFAULT).ok()?;
        let value = store.GetValue(&PKEY_APP_USER_MODEL_ID).ok()?;
        let text = value.to_string();
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    }
}

/// The target, arguments and icon path of a shortcut, as stored. The raw target is used so that a
/// shortcut with a missing target is never resolved over slow disks or the network.
fn read_link(path: &Path) -> (Option<PathBuf>, String, Option<PathBuf>) {
    let Some((target, args, icon)) = shell_link(path) else {
        return (None, String::new(), None);
    };
    let base = path.parent();
    (
        clean_path(&target, base),
        args.trim().to_string(),
        clean_path(&icon, base),
    )
}

fn clean_path(raw: &str, base: Option<&Path>) -> Option<PathBuf> {
    let text = expand_env(raw.trim());
    let text = text.trim().trim_matches('"');
    if text.is_empty() {
        return None;
    }
    let path = PathBuf::from(text);
    if path.is_absolute() {
        return Some(path);
    }
    base.map(|dir| dir.join(&path))
}

fn shell_link(path: &Path) -> Option<(String, String, String)> {
    let path = wide(&path.to_string_lossy());
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        file.Load(PCWSTR(path.as_ptr()), STGM_READ).ok()?;

        let mut target = [0u16; 1024];
        let mut args = [0u16; 1024];
        let mut icon = [0u16; 1024];
        let mut icon_index = 0i32;
        let target_ok = link
            .GetPath(&mut target, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
            .is_ok();
        let _ = link.GetArguments(&mut args);
        let icon_ok = link.GetIconLocation(&mut icon, &mut icon_index).is_ok();
        Some((
            if target_ok {
                from_wide(&target)
            } else {
                String::new()
            },
            from_wide(&args),
            if icon_ok {
                from_wide(&icon)
            } else {
                String::new()
            },
        ))
    }
}

/// Writes a shortcut file. `aumid` is stored as the shortcut's app id so that whatever it starts
/// keeps the same key. COM must be initialized on the calling thread.
pub(crate) fn write_shortcut(
    path: &Path,
    target: &Path,
    args: &str,
    aumid: Option<&str>,
    description: &str,
) -> windows::core::Result<()> {
    let target = wide(&target.to_string_lossy());
    let args = wide(args);
    let description = wide(description);
    let path = wide(&path.to_string_lossy());
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(PCWSTR(target.as_ptr()))?;
        if args.len() > 1 {
            link.SetArguments(PCWSTR(args.as_ptr()))?;
        }
        link.SetDescription(PCWSTR(description.as_ptr()))?;
        if let Some(id) = aumid {
            let store: IPropertyStore = link.cast()?;
            store.SetValue(&PKEY_APP_USER_MODEL_ID, &PROPVARIANT::from(id))?;
            let _ = store.Commit();
        }
        let file: IPersistFile = link.cast()?;
        file.Save(PCWSTR(path.as_ptr()), true)
    }
}

#[cfg(test)]
mod tests {
    use super::{Shortcut, match_shortcut, starts_program};
    use std::path::{Path, PathBuf};

    fn shortcut(name: &str, target: &str, args: &str, icon: &str, aumid: Option<&str>) -> Shortcut {
        Shortcut {
            name: name.into(),
            path: PathBuf::from(format!(r"C:\Start\{name}.lnk")),
            target: Some(PathBuf::from(target)),
            args: args.into(),
            icon: Some(PathBuf::from(icon)),
            aumid: aumid.map(str::to_string),
        }
    }

    fn exe(path: &str) -> PathBuf {
        PathBuf::from(path)
    }

    #[test]
    fn switches_are_not_documents() {
        assert!(starts_program(""));
        assert!(starts_program("--source-shortcut-location=start-menu"));
        assert!(starts_program(" -x"));
        assert!(!starts_program(
            r#""C:\Program Files (x86)\Windows Kits\10\""#
        ));
        assert!(!starts_program(r"C:\Users\me\Documents"));
    }

    #[test]
    fn finds_the_shortcut_that_starts_the_program() {
        let shortcuts = vec![
            shortcut(
                "Helium",
                r"C:\Apps\Helium\chrome.exe",
                "--source-shortcut-location=start-menu",
                r"C:\Apps\Helium\chrome.exe",
                Some("Helium.ABC"),
            ),
            shortcut(
                "Discord",
                r"C:\Users\me\AppData\Local\Discord\Discord.exe",
                "",
                r"C:\Users\me\AppData\Local\Discord\app.ico",
                Some("com.squirrel.Discord.Discord"),
            ),
        ];
        let found = match_shortcut(&shortcuts, &exe(r"c:\apps\helium\CHROME.EXE")).unwrap();
        assert_eq!(found.name, "Helium");
        assert_eq!(found.aumid.as_deref(), Some("Helium.ABC"));

        let found = match_shortcut(
            &shortcuts,
            &exe(r"C:\Users\me\AppData\Local\Discord\Discord.exe"),
        )
        .unwrap();
        assert_eq!(found.aumid.as_deref(), Some("com.squirrel.Discord.Discord"));
        assert!(match_shortcut(&shortcuts, &exe(r"C:\Apps\Other\other.exe")).is_none());
    }

    #[test]
    fn a_shortcut_with_document_arguments_does_not_claim_the_program() {
        let shortcuts = vec![shortcut(
            "Windows Software Development Kit",
            r"C:\Windows\explorer.exe",
            r#""C:\Program Files (x86)\Windows Kits\10\""#,
            "",
            None,
        )];
        assert!(match_shortcut(&shortcuts, &exe(r"C:\Windows\explorer.exe")).is_none());
    }

    #[test]
    fn a_launcher_stub_is_found_through_its_icon() {
        let shortcuts = vec![
            shortcut(
                "Sunbird",
                r"C:\Users\me\AppData\Local\Sunbird\sunbird.exe",
                "",
                r"C:\Users\me\AppData\Local\DiscordPhoenix\app\Discord.exe",
                None,
            ),
            shortcut(
                "Sunbird (access gate only)",
                r"C:\Users\me\AppData\Local\Sunbird\sunbird.exe",
                "--no-runtime",
                r"C:\Users\me\AppData\Local\DiscordPhoenix\app\Discord.exe",
                None,
            ),
            shortcut(
                "Discord Phoenix",
                r"C:\Users\me\AppData\Local\Sunbird\sunbird.exe",
                "",
                r"C:\Users\me\AppData\Local\DiscordPhoenix\app\Discord.exe",
                Some("com.discord.libdiscord"),
            ),
        ];
        let discord = exe(r"C:\Users\me\AppData\Local\DiscordPhoenix\app\Discord.exe");
        let found = match_shortcut(&shortcuts, &discord).unwrap();
        assert_eq!(found.name, "Discord Phoenix");
        assert_eq!(found.aumid.as_deref(), Some("com.discord.libdiscord"));
        assert!(
            match_shortcut(
                &shortcuts,
                Path::new(r"C:\Users\me\AppData\Local\Sunbird\sunbird.exe")
            )
            .is_some()
        );
    }

    #[test]
    fn a_shortcut_that_starts_the_program_wins_over_an_icon_match() {
        let shortcuts = vec![
            shortcut(
                "Stub",
                r"C:\Other\stub.exe",
                "",
                r"C:\Apps\Real\real.exe",
                Some("wrong.id"),
            ),
            shortcut("Real", r"C:\Apps\Real\real.exe", "", "", Some("real.id")),
        ];
        let found = match_shortcut(&shortcuts, &exe(r"C:\Apps\Real\real.exe")).unwrap();
        assert_eq!(found.name, "Real");
    }

    #[test]
    fn writes_and_reads_a_shortcut() {
        let _com = super::super::win::Com::init();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Dock - Helium.lnk");
        super::write_shortcut(
            &path,
            Path::new(r"C:\Windows\notepad.exe"),
            "--flag",
            Some("com.example.helium"),
            "Helium",
        )
        .unwrap();
        let read = super::read_shortcut(&path);
        assert_eq!(read.name, "Dock - Helium");
        assert_eq!(
            read.target.as_deref(),
            Some(Path::new(r"C:\Windows\notepad.exe"))
        );
        assert_eq!(read.args, "--flag");
        assert_eq!(read.aumid.as_deref(), Some("com.example.helium"));
    }

    #[test]
    fn help_pages_and_nameless_shortcuts_lose() {
        let shortcuts = vec![
            shortcut(
                "Uninstall Real",
                r"C:\Apps\Real\real.exe",
                "",
                "",
                Some("real.id"),
            ),
            shortcut("Real", r"C:\Apps\Real\real.exe", "", "", Some("real.id")),
            shortcut("Real Help", r"C:\Apps\Real\real.exe", "", "", None),
        ];
        let found = match_shortcut(&shortcuts, &exe(r"C:\Apps\Real\real.exe")).unwrap();
        assert_eq!(found.name, "Real");
    }
}
