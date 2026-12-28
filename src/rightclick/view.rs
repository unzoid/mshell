use super::{Click, policy, shell::Source};
use anyhow::{Result, bail, ensure};
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Foundation::HWND,
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, CoCreateInstance, CoTaskMemFree,
                IDispatch, IServiceProvider,
            },
            Ole::IObjectWithSite,
            Variant::VARIANT,
        },
        UI::{
            Accessibility::*,
            Shell::{Common::ITEMIDLIST, *},
            WindowsAndMessaging::{GA_ROOT, GetAncestor, WindowFromPoint},
        },
    },
    core::{HSTRING, Interface},
};

struct Pidl(*mut ITEMIDLIST);
impl Drop for Pidl {
    fn drop(&mut self) {
        unsafe { ILFree(Some(self.0)) }
    }
}

pub(super) struct Selection {
    view: IFolderView2,
    parent: Pidl,
    selected: Vec<Pidl>,
    pub desktop: bool,
    /// Its icons are hidden, and may still be selected.
    bare: bool,
}

impl Selection {
    pub fn verify(&self) -> Result<&IFolderView2> {
        unsafe {
            let persist: IPersistFolder2 = self.view.GetFolder()?;
            let parent = Pidl(persist.GetCurFolder()?);
            ensure!(
                ILIsEqual(self.parent.0, parent.0).as_bool(),
                "folder changed"
            );
            ensure!(
                self.bare || self.view.ItemCount(SVGIO_SELECTION)? == self.selected.len() as i32,
                "selection changed"
            );
            for item in &self.selected {
                ensure!(
                    self.view.GetSelectionState(item.0)? & SVSI_SELECT.0 as u32 != 0,
                    "selection changed"
                );
            }
        }
        Ok(&self.view)
    }
}

fn active(dispatch: IDispatch) -> windows::core::Result<IShellView> {
    unsafe {
        let services: IServiceProvider = dispatch.cast()?;
        let browser: IShellBrowser = services.QueryService(&SID_STopLevelBrowser)?;
        browser.QueryActiveShellView()
    }
}

fn find(click: Click) -> Result<IShellView> {
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
        if click.desktop {
            let empty = VARIANT::default();
            let dispatch =
                windows.FindWindowSW(&empty, &empty, SWC_DESKTOP, &mut 0, SWFO_NEEDDISPATCH)?;
            let view = active(dispatch)?;
            ensure!(view.GetWindow()?.0 as isize == click.view);
            return Ok(view);
        }
        // Several tabs can share a top-level window.
        for i in 0..windows.Count()? {
            if let Ok(view) = windows.Item(&VARIANT::from(i)).and_then(active)
                && view.GetWindow().is_ok_and(|w| w.0 as isize == click.view)
            {
                return Ok(view);
            }
        }
        bail!("view changed")
    }
}

// A DirectUIHWND holds both column headings and items. Walk up from text and icons only.
fn on_item(click: Click) -> Result<Option<IUIAutomationSelectionItemPattern>> {
    unsafe {
        ensure!(WindowFromPoint(click.point()).0 as isize == click.target);
        if click.view == click.target {
            // The icons of the desktop are hidden.
            return Ok(None);
        }
        let ui: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let mut element = ui.ElementFromPoint(click.point())?;
        let walker = ui.RawViewWalker()?;
        for depth in 0..5 {
            let kind = element.CurrentControlType()?;
            if kind == UIA_ListItemControlTypeId || kind == UIA_DataItemControlTypeId {
                let item: IUIAutomationSelectionItemPattern =
                    element.GetCurrentPatternAs(UIA_SelectionItemPatternId)?;
                // Explorer got the down event. Never act on the old selection if it hasn't caught up.
                return Ok(Some(item));
            }
            if kind == UIA_ListControlTypeId || kind == UIA_DataGridControlTypeId {
                ensure!(depth == 0, "not empty space");
                return Ok(None);
            }
            ensure!(
                // A name in a list with details is an edit that is only read.
                kind == UIA_TextControlTypeId
                    || kind == UIA_ImageControlTypeId
                    || kind == UIA_EditControlTypeId,
                "not the file list"
            );
            element = walker.GetParentElement(&element)?;
        }
        bail!("unknown control")
    }
}

fn directory(parent: &Pidl, desktop: bool) -> Option<HSTRING> {
    unsafe {
        // Virtual folders have no working directory.
        let path = if desktop {
            SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None)
        } else {
            SHGetNameFromIDList(parent.0, SIGDN_FILESYSPATH)
        }
        .ok()?;
        let dir = HSTRING::from_wide(path.as_wide());
        CoTaskMemFree(Some(path.0.cast()));
        Some(dir)
    }
}

fn flags(desktop: bool, hit: bool) -> u32 {
    let mode = if desktop { CMF_NORMAL } else { CMF_EXPLORE };
    if hit { mode | CMF_CANRENAME } else { mode }
}

fn selected(hit: bool, mut state: impl FnMut() -> Result<(bool, i32)>) -> Result<i32> {
    let until = Instant::now() + Duration::from_millis(150);
    loop {
        let (selected, count) = state()?;
        if policy::consistent(hit, selected, count) {
            return Ok(count);
        }
        ensure!(
            (!hit || count <= 512) && Instant::now() < until,
            "ambiguous selection"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

// The view contributes View, Sort by, Refresh and clipboard commands.
fn background(folder: &IShellFolder, owner: HWND) -> Result<IContextMenu> {
    unsafe {
        let view: IShellView = folder.CreateViewObject(owner)?;
        Ok(view.GetItemObject(SVGIO_BACKGROUND)?)
    }
}

pub(super) fn live(click: Click) -> Result<Source> {
    of(click, on_item(click)?)
}

fn of(click: Click, item: Option<IUIAutomationSelectionItemPattern>) -> Result<Source> {
    let hit = item.is_some();
    let bare = click.view == click.target;
    let shell = find(click)?;
    let owner = unsafe { GetAncestor(HWND(click.view as _), GA_ROOT) };
    ensure!(!owner.is_invalid());
    unsafe {
        let view: IFolderView2 = shell.cast()?;
        // Explorer doesn't know of the click, so this selects what it would have.
        match &item {
            Some(item) if !item.CurrentIsSelected()?.as_bool() => item.Select()?,
            None if !bare && view.ItemCount(SVGIO_SELECTION)? > 0 => {
                view.SelectItem(-1, SVSI_DESELECTOTHERS.0 as u32)?;
            }
            _ => {}
        }
        let count = selected(hit, || {
            let yes = match &item {
                Some(item) => item.CurrentIsSelected()?.as_bool(),
                None => false,
            };
            let count = if bare {
                0
            } else {
                view.ItemCount(SVGIO_SELECTION)?
            };
            Ok((yes, count))
        })?;
        let persist: IPersistFolder2 = view.GetFolder()?;
        let parent = Pidl(persist.GetCurFolder()?);
        // Bind again here so all the menu handlers run in this process.
        let folder: IShellFolder = if click.desktop {
            SHGetDesktopFolder()?
        } else {
            SHBindToObject(None, parent.0, None)?
        };
        let directory = directory(&parent, click.desktop);
        let mut selected = Vec::new();
        let context: IContextMenu = if hit {
            let mut last = -1;
            for _ in 0..count {
                let index = view.GetSelectedItem(last)?;
                ensure!(index > last);
                selected.push(Pidl(view.Item(index)?));
                last = index;
            }
            // A key may have moved the selection in the meantime.
            if let Some(item) = &item {
                ensure!(
                    item.CurrentIsSelected()?.as_bool()
                        && view.ItemCount(SVGIO_SELECTION)? == count,
                    "selection changed"
                );
            }
            let ids: Vec<_> = selected.iter().map(|p| p.0.cast_const()).collect();
            folder.GetUIObjectOf(owner, &ids, None)?
        } else {
            background(&folder, owner)?
        };
        if let Ok(site) = context.cast::<IObjectWithSite>() {
            let _ = site.SetSite(&shell);
        }
        Ok(Source {
            context,
            owner,
            point: click.point(),
            directory,
            flags: flags(click.desktop, hit),
            view: Some(Selection {
                view,
                parent,
                selected,
                desktop: click.desktop,
                bare,
            }),
        })
    }
}

pub(super) fn sample(dir: &std::path::Path, kind: &str) -> Result<Source> {
    let directory = HSTRING::from(dir.as_os_str());
    let owner = HWND::default();
    let context = unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&directory, None)?;
        let folder: IShellFolder = item.BindToHandler(None, &BHID_SFObject)?;
        if kind == "desktop" {
            background(&SHGetDesktopFolder()?, owner)?
        } else if kind == "background" {
            background(&folder, owner)?
        } else {
            let path = match kind {
                "file" => {
                    let path = dir.join("example.txt");
                    std::fs::write(&path, "test")?;
                    path
                }
                "folder" => {
                    let path = dir.join("example");
                    std::fs::create_dir(&path)?;
                    path
                }
                _ => bail!("unknown sample"),
            };
            let pidl = Pidl(ILCreateFromPathW(&HSTRING::from(path.as_os_str())));
            ensure!(!pidl.0.is_null());
            folder.GetUIObjectOf(owner, &[ILFindLastID(pidl.0)], None)?
        }
    };
    Ok(Source {
        context,
        owner,
        point: Default::default(),
        directory: (kind != "desktop").then_some(directory),
        flags: flags(kind == "desktop", matches!(kind, "file" | "folder")),
        view: None,
    })
}

/// A point where the desktop itself is seen.
#[cfg(test)]
pub(super) fn in_sight() -> Option<windows::Win32::Foundation::POINT> {
    use windows::Win32::{Foundation::POINT, UI::WindowsAndMessaging::*};
    unsafe {
        let class = windows::core::w!("SHELLDLL_DefView");
        let view = FindWindowExW(Some(GetShellWindow()), None, class, None).ok()?;
        let (w, h) = (
            GetSystemMetrics(SM_CXSCREEN) / 16,
            GetSystemMetrics(SM_CYSCREEN) / 16,
        );
        // From below, as most windows are at the top.
        (0..w * h)
            .rev()
            .map(|i| POINT {
                x: i % w * 16,
                y: i / w * 16,
            })
            .find(|at| WindowFromPoint(*at) == view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn this_pc_has_no_working_directory() -> Result<()> {
        unsafe {
            windows::Win32::System::Ole::OleInitialize(None)?;
            let result = (|| -> Result<()> {
                let pc = Pidl(SHGetKnownFolderIDList(
                    &FOLDERID_ComputerFolder,
                    KF_FLAG_DEFAULT.0 as u32,
                    None,
                )?);
                ensure!(directory(&pc, false).is_none());
                Ok(())
            })();
            windows::Win32::System::Ole::OleUninitialize();
            result
        }
    }

    /// Only reads what Explorer has.
    #[test]
    #[ignore = "requires the desktop of Explorer"]
    fn the_desktop_has_a_menu_without_its_icons() -> Result<()> {
        use windows::{
            Win32::UI::WindowsAndMessaging::{FindWindowExW, FindWindowW},
            core::w,
        };
        unsafe {
            windows::Win32::System::Ole::OleInitialize(None)?;
            let top = FindWindowW(w!("Progman"), None)?;
            let view = FindWindowExW(Some(top), None, w!("SHELLDLL_DefView"), None)?;
            let click = Click {
                front: 0,
                root: top.0 as isize,
                view: view.0 as isize,
                target: view.0 as isize,
                pid: 0,
                desktop: true,
                x: 0,
                y: 0,
            };
            let shown: IFolderView2 = find(click)?.cast()?;
            println!("{} selected", shown.ItemCount(SVGIO_SELECTION)?);
            let menu = background(&SHGetDesktopFolder()?, top)?;
            let query = Source {
                context: menu,
                owner: top,
                point: Default::default(),
                directory: None,
                flags: flags(true, false),
                view: None,
            };
            let (_, menu) = super::super::shell::Native::query(query)?;
            println!("{} rows", menu.items.len());
            ensure!(menu.items.len() > 5);
        }
        Ok(())
    }

    /// All that follows a click on the desktop until the menu is shown. Chooses nothing.
    #[test]
    #[ignore = "requires a piece of the desktop in sight"]
    fn a_click_on_the_desktop_in_sight_gets_its_menu() -> Result<()> {
        use windows::Win32::UI::{
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
            WindowsAndMessaging::{FindWindowExW, GetShellWindow, GetWindowThreadProcessId},
        };
        unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            windows::Win32::System::Ole::OleInitialize(None)?;
            let top = GetShellWindow();
            let view = FindWindowExW(Some(top), None, windows::core::w!("SHELLDLL_DefView"), None)?;
            let at = in_sight().ok_or_else(|| anyhow::anyhow!("the desktop is covered"))?;
            let mut pid = 0;
            GetWindowThreadProcessId(view, Some(&mut pid));
            let click = Click {
                front: 0,
                root: top.0 as isize,
                view: view.0 as isize,
                target: view.0 as isize,
                pid,
                desktop: true,
                x: at.x,
                y: at.y,
            };
            let start = Instant::now();
            let (mut native, menu) = super::super::shell::Native::query(live(click)?)?;
            println!(
                "{at:?}, {} rows after {:?}",
                menu.items.len(),
                start.elapsed()
            );
            let first = menu.items.iter().find_map(|own| match own {
                super::super::Item::Row { id, verb, .. } if verb == "view" => Some(*id),
                _ => None,
            });
            for item in native.open(first.unwrap())?.items {
                if let super::super::Item::Row {
                    label,
                    enabled,
                    checked,
                    ..
                } = item
                {
                    println!("  {label} enabled {enabled} checked {checked}");
                }
            }
        }
        Ok(())
    }

    /// Asks for every submenu of the desktop, as the pointer would. Chooses nothing.
    #[test]
    #[ignore = "requires the desktop of Explorer"]
    fn every_submenu_of_the_desktop_opens() -> Result<()> {
        use super::super::{Item, shell::Native};
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetShellWindow};
        unsafe {
            windows::Win32::System::Ole::OleInitialize(None)?;
            let top = GetShellWindow();
            let view = FindWindowExW(Some(top), None, windows::core::w!("SHELLDLL_DefView"), None)?;
            let click = Click {
                front: 0,
                root: top.0 as isize,
                view: view.0 as isize,
                target: view.0 as isize,
                pid: 0,
                desktop: true,
                x: 0,
                y: 0,
            };
            let (mut native, menu) = Native::query(of(click, None)?)?;
            let mut failed = 0;
            for own in menu.items {
                let Item::Row {
                    id,
                    label,
                    verb,
                    submenu: Some(_),
                    ..
                } = own
                else {
                    continue;
                };
                match native.open(id) {
                    Ok(menu) => {
                        println!("{label} ({verb})");
                        for own in menu.items {
                            if let Item::Row {
                                label,
                                verb,
                                enabled,
                                checked,
                                ..
                            } = own
                            {
                                println!("  {label} ({verb}) enabled {enabled} checked {checked}");
                            }
                        }
                    }
                    Err(err) => {
                        failed += 1;
                        println!("{label} ({verb}) FAILED: {err:?}");
                    }
                }
            }
            ensure!(failed == 0, "{failed} failed");
        }
        Ok(())
    }

    /// What the first menu of a process costs, and those after it.
    #[test]
    #[ignore = "loads the extensions of this PC"]
    fn how_long_menus_take() -> Result<()> {
        use windows::Win32::System::{
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
            Threading::GetCurrentProcess,
        };
        let memory = || unsafe {
            let mut own = PROCESS_MEMORY_COUNTERS_EX::default();
            let size = size_of_val(&own) as u32;
            GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut own).cast(), size).unwrap();
            own.PrivateUsage as f64 / 1048576.
        };
        unsafe { windows::Win32::System::Ole::OleInitialize(None)? };
        println!("{:.1} MB", memory());
        for kind in [
            "desktop",
            "desktop",
            "background",
            "file",
            "folder",
            "file",
            "desktop",
        ] {
            let folder = tempfile::tempdir()?;
            let start = Instant::now();
            let source = sample(folder.path(), kind)?;
            let made = start.elapsed();
            let own = super::super::shell::Native::query(source)?;
            let asked = start.elapsed();
            drop(own);
            println!("{kind}: made {made:?}, asked {asked:?}, {:.1} MB", memory());
        }
        Ok(())
    }

    #[test]
    fn retries_the_hit_item_before_using_a_selection() {
        let mut states = [(false, 1), (true, 0), (true, 2)].into_iter();
        assert_eq!(selected(true, || Ok(states.next().unwrap())).unwrap(), 2);
        assert!(selected(false, || Ok((false, 1))).is_err());
        // Explorer lets go of the old selection a moment after the click.
        let mut states = [(false, 3), (false, 0)].into_iter();
        assert_eq!(selected(false, || Ok(states.next().unwrap())).unwrap(), 0);
    }
    #[test]
    fn normal_desktop_and_explorer_modes_only_rename_items() {
        assert_eq!(flags(true, false), CMF_NORMAL);
        assert_eq!(flags(true, true), CMF_CANRENAME);
        assert_eq!(flags(false, false), CMF_EXPLORE);
        assert_eq!(flags(false, true), CMF_EXPLORE | CMF_CANRENAME);
    }
}
