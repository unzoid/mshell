use super::{Item, Menu, Submenu};
use anyhow::{Context, Result, ensure};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, PROPERTYKEY, WPARAM},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{HSTRING, Interface, PCSTR, PCWSTR, PSTR, PWSTR},
};

const FIRST: u32 = 1;
const LAST: u32 = 0x7fff;

pub(super) struct Source {
    pub context: IContextMenu,
    pub owner: HWND,
    pub point: POINT,
    pub directory: Option<HSTRING>,
    pub flags: u32,
    pub view: Option<super::view::Selection>,
}

struct Popup(HMENU);
impl Drop for Popup {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyMenu(self.0);
        }
    }
}

enum Action {
    Open(HMENU, u32, String, Option<Menu>),
    Sort(SORTCOLUMN),
    Group(PROPERTYKEY, bool),
    /// Turns this of the view on or off.
    Flag(FOLDERFLAGS),
    Invoke(u32),
    Disabled,
}

pub(super) struct Native {
    root: Popup,
    source: Source,
    actions: Vec<Action>,
}

fn caption(raw: &str) -> (String, Option<String>) {
    let (label, key) = raw.split_once('\t').unwrap_or((raw, ""));
    let mut plain = String::new();
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '&' || chars.next_if_eq(&'&').is_some() {
            plain.push(c);
        }
    }
    (
        plain.trim().to_owned(),
        (!key.trim().is_empty()).then(|| key.trim().to_owned()),
    )
}

fn command(context: &IContextMenu, offset: usize, kind: u32) -> Option<String> {
    let mut name = [0u16; 512];
    unsafe {
        context
            .GetCommandString(
                offset,
                kind,
                None,
                PSTR(name.as_mut_ptr().cast()),
                name.len() as u32,
            )
            .ok()?;
    }
    let end = name.iter().position(|&c| c == 0)?;
    let name = String::from_utf16(&name[..end]).ok()?;
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

fn view_mode(verb: &str) -> Option<(FOLDERVIEWMODE, i32)> {
    Some(match verb {
        "viewlogicaliconsextralarge" => (FVM_ICON, 256),
        "viewlogicaliconslarge" => (FVM_ICON, 96),
        "viewlogicaliconsmedium" => (FVM_ICON, 48),
        "viewlogicaliconssmall" => (FVM_SMALLICON, 16),
        "viewlogicallist" => (FVM_LIST, -1),
        "viewlogicaldetails" => (FVM_DETAILS, -1),
        "viewlogicaltiles" => (FVM_TILE, -1),
        "viewlogicalcontent" => (FVM_CONTENT, -1),
        _ => return None,
    })
}

/// Checks what Explorer shows now, and lets the rows of its flags work.
fn looks(
    view: &IFolderView2,
    desktop: bool,
    menu: &mut Menu,
    actions: &mut Vec<Action>,
) -> Result<()> {
    let (mut mode, mut size) = (FOLDERVIEWMODE::default(), 0);
    let flags = unsafe {
        view.GetViewModeAndIconSize(&mut mode, &mut size)?;
        FOLDERFLAGS(view.GetCurrentFolderFlags()? as i32)
    };
    bind_looks(menu, actions, desktop, (mode, size), flags);
    Ok(())
}

fn bind_looks(
    menu: &mut Menu,
    actions: &mut Vec<Action>,
    desktop: bool,
    (mode, size): (FOLDERVIEWMODE, i32),
    flags: FOLDERFLAGS,
) {
    let hidden = flags.contains(FWF_NOICONS);
    let icons = matches!(
        mode,
        FVM_ICON | FVM_SMALLICON | FVM_THUMBNAIL | FVM_THUMBSTRIP
    );
    let shown = match mode {
        FVM_ICON | FVM_THUMBNAIL if size >= 176 => "viewlogicaliconsextralarge",
        FVM_ICON | FVM_THUMBNAIL if size >= 72 => "viewlogicaliconslarge",
        FVM_ICON | FVM_THUMBNAIL if size > 32 => "viewlogicaliconsmedium",
        FVM_ICON | FVM_THUMBNAIL | FVM_SMALLICON => "viewlogicaliconssmall",
        FVM_LIST => "viewlogicallist",
        FVM_DETAILS => "viewlogicaldetails",
        FVM_TILE => "viewlogicaltiles",
        FVM_CONTENT => "viewlogicalcontent",
        _ => "",
    };
    for item in &mut menu.items {
        let Item::Row {
            id,
            verb,
            enabled,
            checked,
            ..
        } = item
        else {
            continue;
        };
        if verb.starts_with("viewlogical") {
            *checked = verb == shown;
        }
        let flag = match verb.as_str() {
            "arrangeauto" => FWF_AUTOARRANGE,
            "arrangeautogrid" => FWF_SNAPTOGRID,
            _ => continue,
        };
        *checked = flags.contains(flag);
        *enabled = icons && !hidden;
        actions[*id as usize] = if *enabled {
            Action::Flag(flag)
        } else {
            Action::Disabled
        };
    }
    if desktop {
        // The others would take the icons from their places, and Windows doesn't offer them there.
        menu.items.retain(|own| match own {
            Item::Row { verb, .. } => {
                !verb.starts_with("viewlogical")
                    || matches!(
                        verb.as_str(),
                        "viewlogicaliconslarge"
                            | "viewlogicaliconsmedium"
                            | "viewlogicaliconssmall"
                    )
            }
            Item::Line => true,
        });
        // Only the view that Explorer itself shows has this row.
        menu.items.push(Item::Row {
            id: actions.len() as u32,
            label: "Show Desktop Icons".into(),
            verb: String::new(),
            shortcut: None,
            enabled: true,
            checked: !hidden,
            submenu: None,
        });
        actions.push(Action::Flag(FWF_NOICONS));
    }
}

// A detached view has no active columns. Match the localized names in Explorer.
fn columns(view: &IFolderView2, kind: &str, menu: &mut Menu, actions: &mut [Action]) -> Result<()> {
    unsafe {
        let manager: IColumnManager = view.cast()?;
        let count = manager.GetColumnCount(CM_ENUM_VISIBLE)?;
        ensure!((1..=128).contains(&count));
        let mut keys = vec![PROPERTYKEY::default(); count as usize];
        manager.GetColumns(CM_ENUM_VISIBLE, &mut keys)?;
        let mut names = Vec::new();
        for key in keys {
            let mut info = CM_COLUMNINFO {
                cbSize: size_of::<CM_COLUMNINFO>() as u32,
                dwMask: CM_MASK_NAME.0 as u32,
                ..Default::default()
            };
            manager.GetColumnInfo(&key, &mut info)?;
            let len = info
                .wszName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.wszName.len());
            names.push((String::from_utf16_lossy(&info.wszName[..len]), key));
        }
        let sort = kind == "arrange";
        let (current, up) = if sort {
            // It wants room for exactly as many as there are, and the desktop may have none.
            let mut all = vec![SORTCOLUMN::default(); view.GetSortColumnCount()?.max(0) as usize];
            if !all.is_empty() {
                view.GetSortColumns(&mut all)?;
            }
            let first = all.first().copied().unwrap_or_default();
            (first.propkey, first.direction == SORT_ASCENDING)
        } else {
            let mut key = PROPERTYKEY::default();
            let mut up = windows::core::BOOL::default();
            view.GetGroupBy(&mut key, Some(&mut up))?;
            (key, up.as_bool())
        };
        bind_columns(menu, actions, &names, sort, current, up)
    }
}

fn bind_columns(
    menu: &mut Menu,
    actions: &mut [Action],
    names: &[(String, PROPERTYKEY)],
    sort: bool,
    current: PROPERTYKEY,
    up: bool,
) -> Result<()> {
    let mut matched = false;
    for row in &mut menu.items {
        let Item::Row {
            id,
            label,
            verb,
            enabled,
            checked,
            ..
        } = row
        else {
            continue;
        };
        let (key, ascending) = match verb.as_str() {
            "sortascending" | "groupascending" | "sortdescending" | "groupdescending" => {
                if current == PROPERTYKEY::default() {
                    continue;
                }
                let ascending = verb.ends_with("ascending");
                *checked = up == ascending;
                (current, ascending)
            }
            "" => {
                let Some((_, key)) = names.iter().find(|(name, _)| name == label) else {
                    *enabled = false;
                    actions[*id as usize] = Action::Disabled;
                    continue;
                };
                matched = true;
                *checked = current == *key;
                (*key, !*checked || !up)
            }
            _ => continue,
        };
        *enabled = true;
        actions[*id as usize] = if sort {
            Action::Sort(SORTCOLUMN {
                propkey: key,
                direction: if ascending {
                    SORT_ASCENDING
                } else {
                    SORT_DESCENDING
                },
            })
        } else {
            Action::Group(key, ascending)
        };
    }
    ensure!(matched, "no matching view columns");
    Ok(())
}

impl Native {
    pub fn query(source: Source) -> Result<(Self, Menu)> {
        let root = Popup(unsafe { CreatePopupMenu()? });
        unsafe {
            source
                .context
                .QueryContextMenu(root.0, 0, FIRST, LAST, source.flags | CMF_SYNCCASCADEMENU)
                .ok()?;
        }
        let mut own = Self {
            root,
            source,
            actions: Vec::new(),
        };
        let menu = own.read_menu(own.root.0)?;
        if own.source.view.is_none() {
            // Compare the probe's output with the strings Windows actually attached to the popup.
            let mut shown = menu.items.iter().filter_map(|row| match row {
                Item::Row { label, .. } => Some(label),
                _ => None,
            });
            for i in 0..unsafe { GetMenuItemCount(Some(own.root.0)) } {
                let mut name = [0; 2048];
                let len =
                    unsafe { GetMenuStringW(own.root.0, i as u32, Some(&mut name), MF_BYPOSITION) };
                if len > 0 {
                    let (label, _) = caption(&String::from_utf16_lossy(&name[..len as usize]));
                    ensure!(
                        shown.any(|s| *s == label),
                        "missing or reordered row {label}"
                    );
                }
            }
        }
        Ok((own, menu))
    }

    fn read_menu(&mut self, menu: HMENU) -> Result<Menu> {
        Self::read(menu, &mut self.actions, |id, kind| {
            command(&self.source.context, id, kind)
        })
    }

    fn read(
        menu: HMENU,
        actions: &mut Vec<Action>,
        get: impl Fn(usize, u32) -> Option<String>,
    ) -> Result<Menu> {
        let count = unsafe { GetMenuItemCount(Some(menu)) };
        ensure!(
            (1..=512).contains(&count) && actions.len() + count as usize <= 2048,
            "invalid menu size"
        );
        let mut items = Vec::new();
        let mut line = false;
        for i in 0..count as u32 {
            let mut name = [0u16; 2048];
            let mut row = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_ID | MIIM_FTYPE | MIIM_SUBMENU | MIIM_STATE | MIIM_STRING,
                dwTypeData: PWSTR(name.as_mut_ptr()),
                cch: name.len() as u32,
                ..Default::default()
            };
            unsafe {
                GetMenuItemInfoW(menu, i, true, &mut row)?;
            }
            if row.fType.contains(MFT_SEPARATOR) {
                line = !items.is_empty();
                continue;
            }
            let offset = (FIRST..=LAST)
                .contains(&row.wID)
                .then(|| (row.wID - FIRST) as usize);
            let verb = offset.and_then(|id| get(id, GCS_VERBW)).unwrap_or_default();
            let len = (row.cch as usize).min(name.len());
            let (mut label, shortcut) = caption(&String::from_utf16_lossy(&name[..len]));
            if label.is_empty() || len >= name.len() - 1 {
                label = if !verb.is_empty() {
                    verb.clone()
                } else if let Some(help) = offset.and_then(|id| get(id, GCS_HELPTEXTW)) {
                    help
                } else {
                    continue;
                };
            }
            if line {
                items.push(Item::Line);
                line = false;
            }
            let id = actions.len() as u32;
            let enabled = row.fState.0 & MFS_DISABLED.0 == 0;
            let submenu = (!row.hSubMenu.is_invalid()).then_some(Submenu::Lazy(id));
            actions.push(if !enabled {
                Action::Disabled
            } else if submenu.is_some() {
                Action::Open(row.hSubMenu, i, verb.clone(), None)
            } else {
                ensure!((FIRST..=LAST).contains(&row.wID), "unaddressable command");
                Action::Invoke(row.wID - FIRST)
            });
            items.push(Item::Row {
                id,
                label,
                verb,
                shortcut,
                enabled,
                checked: row.fState.contains(MFS_CHECKED),
                submenu,
            });
        }
        ensure!(!items.is_empty(), "empty menu");
        Ok(Menu { items })
    }

    pub fn open(&mut self, id: u32) -> Result<Menu> {
        let Some(Action::Open(handle, index, verb, cached)) = self.actions.get(id as usize) else {
            anyhow::bail!("not a submenu")
        };
        if let Some(menu) = cached {
            return Ok(menu.clone());
        }
        let (handle, index, verb) = (*handle, *index, verb.clone());
        let (w, l) = (WPARAM(handle.0 as usize), LPARAM(index as isize));
        unsafe {
            if let Ok(context) = self.source.context.cast::<IContextMenu3>() {
                let _ = context.HandleMenuMsg2(WM_INITMENUPOPUP, w, l, None);
            } else if let Ok(context) = self.source.context.cast::<IContextMenu2>() {
                let _ = context.HandleMenuMsg(WM_INITMENUPOPUP, w, l);
            }
        }
        let mut menu = self.read_menu(handle)?;
        if let Some(selection) = &self.source.view
            && matches!(verb.as_str(), "arrange" | "groupby")
        {
            columns(selection.verify()?, &verb, &mut menu, &mut self.actions)?;
        }
        if let Some(selection) = &self.source.view
            && verb == "view"
        {
            looks(
                selection.verify()?,
                selection.desktop,
                &mut menu,
                &mut self.actions,
            )?;
        }
        self.actions[id as usize] = Action::Open(handle, index, verb, Some(menu.clone()));
        Ok(menu)
    }

    pub fn choose(&self, id: u32, confirm: impl FnOnce() -> Result<()>) -> Result<()> {
        let source = &self.source;
        let view = source
            .view
            .as_ref()
            .context("missing live view")?
            .verify()?;
        unsafe {
            let offset = match self.actions.get(id as usize) {
                Some(Action::Sort(column)) => {
                    confirm()?;
                    return Ok(view.SetSortColumns(&[*column])?);
                }
                Some(Action::Group(key, ascending)) => {
                    confirm()?;
                    return Ok(view.SetGroupBy(key, *ascending)?);
                }
                Some(Action::Flag(flag)) => {
                    confirm()?;
                    let now = view.GetCurrentFolderFlags()? & flag.0 as u32;
                    return Ok(view.SetCurrentFolderFlags(flag.0 as u32, now ^ flag.0 as u32)?);
                }
                Some(Action::Invoke(offset)) => *offset as usize,
                _ => anyhow::bail!("not a command"),
            };
            let verb = command(&source.context, offset, GCS_VERBW).unwrap_or_default();
            confirm()?;
            // These belong to the visible view, not the helper's windowless one.
            if verb.eq_ignore_ascii_case("rename") {
                return Ok(view.DoRename()?);
            }
            if verb.eq_ignore_ascii_case("refresh") {
                return Ok(view.cast::<IShellView>()?.Refresh()?);
            }
            if let Some((mode, size)) = view_mode(&verb) {
                // The desktop has no list, and its small icons are larger.
                let desktop = source.view.as_ref().is_some_and(|own| own.desktop);
                let (mode, size) = if desktop && mode == FVM_SMALLICON {
                    (FVM_ICON, 32)
                } else {
                    (mode, size)
                };
                return Ok(view.SetViewModeAndIconSize(mode, size)?);
            }
            let info = CMINVOKECOMMANDINFOEX {
                cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                fMask: SEE_MASK_UNICODE | SEE_MASK_NOASYNC | CMIC_MASK_PTINVOKE,
                hwnd: source.owner,
                lpVerb: PCSTR(offset as *const u8),
                lpVerbW: PCWSTR(offset as *const u16),
                lpDirectoryW: source
                    .directory
                    .as_ref()
                    .map_or(PCWSTR::null(), |dir| PCWSTR(dir.as_ptr())),
                ptInvoke: source.point,
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            source.context.InvokeCommand((&raw const info).cast())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::w;

    #[test]
    fn reads_state_and_maps_only_enabled_commands() -> Result<()> {
        let mut actions = Vec::new();
        let root = Popup(unsafe { CreatePopupMenu()? });
        assert!(Native::read(root.0, &mut actions, |_, _| None).is_err());
        unsafe {
            AppendMenuW(root.0, MF_SEPARATOR, 0, None)?;
            AppendMenuW(root.0, MF_CHECKED, 1, w!("&First\tAlt+1"))?;
            AppendMenuW(root.0, MF_SEPARATOR, 0, None)?;
            AppendMenuW(root.0, MF_SEPARATOR, 0, None)?;
            AppendMenuW(root.0, MF_DISABLED, 22, w!("Unavailable"))?;
            AppendMenuW(root.0, MF_STRING, 37, w!("Last"))?;
            AppendMenuW(root.0, MF_SEPARATOR, 0, None)?;
        }
        let menu = Native::read(root.0, &mut actions, |_, _| None)?;
        assert!(matches!(menu.items.as_slice(),[
            Item::Row{id:0,checked:true,enabled:true,shortcut:Some(key),..},
            Item::Line,Item::Row{id:1,enabled:false,..},Item::Row{id:2,enabled:true,..}
        ] if key=="Alt+1"));
        assert!(matches!(
            actions.as_slice(),
            [Action::Invoke(0), Action::Disabled, Action::Invoke(36)]
        ));
        Ok(())
    }

    #[test]
    fn unnamed_rows_use_the_verb_then_help_or_are_skipped() -> Result<()> {
        let root = Popup(unsafe { CreatePopupMenu()? });
        for i in 1..=3 {
            unsafe {
                AppendMenuW(root.0, MF_OWNERDRAW, i, None)?;
            }
        }
        let mut actions = Vec::new();
        let menu = Native::read(root.0, &mut actions, |offset, kind| match (offset, kind) {
            (0, GCS_VERBW) => Some("copy".into()),
            (2, GCS_HELPTEXTW) => Some("Open with".into()),
            _ => None,
        })?;
        assert!(
            matches!(&menu.items[..], [Item::Row {label:a,..}, Item::Row {label:b,..}] if a=="copy" && b=="Open with")
        );
        assert!(matches!(
            actions[..],
            [Action::Invoke(0), Action::Invoke(2)]
        ));
        Ok(())
    }

    #[test]
    fn sort_uses_live_keys_and_does_not_guess_at_missing_columns() -> Result<()> {
        let root = Popup(unsafe { CreatePopupMenu()? });
        unsafe {
            AppendMenuW(root.0, MF_DISABLED, 1, w!("Naam"))?;
            AppendMenuW(root.0, MF_DISABLED, 2, w!("Grootte"))?;
            AppendMenuW(root.0, MF_DISABLED, 3, w!("Oplopend"))?;
        }
        let mut actions = Vec::new();
        let mut menu = Native::read(root.0, &mut actions, |id, _| {
            (id == 2).then(|| "sortascending".into())
        })?;
        let key = PROPERTYKEY {
            pid: 7,
            ..Default::default()
        };
        assert!(bind_columns(&mut menu, &mut actions, &[], true, key, true).is_err());
        bind_columns(
            &mut menu,
            &mut actions,
            &[("Naam".into(), key)],
            true,
            key,
            true,
        )?;
        assert!(
            matches!(actions[..], [Action::Sort(a),Action::Disabled,Action::Sort(b)] if a.propkey == key && a.direction == SORT_DESCENDING && b.direction == SORT_ASCENDING)
        );
        Ok(())
    }

    #[test]
    fn the_view_of_the_desktop_can_hide_its_icons() {
        let row = |id, verb: &str| Item::Row {
            id,
            label: verb.into(),
            verb: verb.into(),
            shortcut: None,
            enabled: verb.starts_with("view"),
            checked: verb == "viewlogicaltiles",
            submenu: None,
        };
        let mut menu = Menu {
            items: vec![
                row(0, "viewlogicaliconsmedium"),
                row(1, "viewlogicaltiles"),
                row(2, "arrangeauto"),
            ],
        };
        let mut actions = vec![Action::Invoke(0), Action::Invoke(1), Action::Disabled];
        let flags = FWF_AUTOARRANGE | FWF_DESKTOP;
        bind_looks(&mut menu, &mut actions, true, (FVM_ICON, 48), flags);
        let state: Vec<_> = menu
            .items
            .iter()
            .map(|own| match own {
                Item::Row {
                    id,
                    enabled,
                    checked,
                    ..
                } => (*id, *enabled, *checked),
                Item::Line => unreachable!(),
            })
            .collect();
        assert_eq!(state, [(0, true, true), (2, true, true), (3, true, true)]);
        assert!(matches!(
            actions[..],
            [
                Action::Invoke(0),
                Action::Invoke(1),
                Action::Flag(FWF_AUTOARRANGE),
                Action::Flag(FWF_NOICONS)
            ]
        ));
    }

    #[test]
    fn removes_mnemonics_and_keeps_literal_ampersands() {
        assert_eq!(
            caption("Cu&t\tCtrl+X"),
            ("Cut".into(), Some("Ctrl+X".into()))
        );
        assert_eq!(caption("A && &B"), ("A & B".into(), None));
        assert_eq!(caption("&Öffnen"), ("Öffnen".into(), None));
    }
}
