//! Takes files that are dropped on the Dock from any other app.
use std::{cell::Cell, ffi::OsString, os::windows::ffi::OsStringExt as _, path::PathBuf};
use windows::{
    Win32::{
        Foundation::{HWND, POINT, POINTL},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, CoCreateInstance, DVASPECT_CONTENT, FORMATETC, IDataObject,
                TYMED_HGLOBAL,
            },
            Ole::{
                CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE,
                IDropTarget, IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
            },
            SystemServices::MODIFIERKEYS_FLAGS,
        },
        UI::Shell::{CLSID_DragDropHelper, DragQueryFileW, HDROP, IDropTargetHelper},
    },
    core::{Ref, Result, implement},
};

/// What happens to files that somebody drags.
pub enum Told {
    Over(Place),
    Left,
    Dropped(Place, Vec<PathBuf>),
}

/// On the screen, in pixels.
pub type Place = (i32, i32);

/// Gives whether files can be dropped there.
type Hears = fn(Told) -> bool;

/// Files can be dropped on a window as long as this is kept.
pub struct Mat(HWND);

impl Mat {
    pub fn new(hwnd: HWND, hears: Hears) -> Result<Self> {
        let helper =
            unsafe { CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER) }.ok();
        let target: IDropTarget = Target {
            hwnd,
            helper,
            hears,
            files: Cell::new(false),
        }
        .into();
        unsafe { RegisterDragDrop(hwnd, &target)? };
        Ok(Self(hwnd))
    }
}

impl Drop for Mat {
    fn drop(&mut self) {
        unsafe {
            let _ = RevokeDragDrop(self.0);
        }
    }
}

#[implement(IDropTarget)]
struct Target {
    hwnd: HWND,
    /// Shows the picture that Explorer drags along.
    helper: Option<IDropTargetHelper>,
    hears: Hears,
    /// What is over the window is files.
    files: Cell<bool>,
}

impl Target {
    /// Files are never moved by who drags them, which would delete them after that.
    fn effect(&self, at: &POINTL, allowed: DROPEFFECT) -> DROPEFFECT {
        if !self.files.get() || !(self.hears)(Told::Over((at.x, at.y))) {
            return DROPEFFECT_NONE;
        }
        let mut all = [DROPEFFECT_COPY, DROPEFFECT_LINK].into_iter();
        all.find(|own| allowed.contains(*own))
            .unwrap_or(DROPEFFECT_NONE)
    }
}

fn paths(data: &IDataObject) -> Vec<PathBuf> {
    let format = FORMATETC {
        cfFormat: CF_HDROP.0,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    };
    unsafe {
        let Ok(mut medium) = data.GetData(&format) else {
            return Vec::new();
        };
        let files = HDROP(medium.u.hGlobal.0);
        let all = (0..DragQueryFileW(files, u32::MAX, None)).map(|at| {
            let mut path = vec![0; DragQueryFileW(files, at, None) as usize + 1];
            let length = DragQueryFileW(files, at, Some(&mut path)) as usize;
            PathBuf::from(OsString::from_wide(&path[..length]))
        });
        let all = all.collect();
        ReleaseStgMedium(&mut medium);
        all
    }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        effects: *mut DROPEFFECT,
    ) -> Result<()> {
        let data = data.ok()?;
        self.files.set(!paths(data).is_empty());
        unsafe {
            *effects = self.effect(at, *effects);
            if let Some(helper) = &self.helper {
                let _ = helper.DragEnter(self.hwnd, data, &point(at), *effects);
            }
        }
        Ok(())
    }

    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, at: &POINTL, effects: *mut DROPEFFECT) -> Result<()> {
        unsafe {
            *effects = self.effect(at, *effects);
            if let Some(helper) = &self.helper {
                let _ = helper.DragOver(&point(at), *effects);
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        (self.hears)(Told::Left);
        if let Some(helper) = &self.helper {
            let _ = unsafe { helper.DragLeave() };
        }
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        effects: *mut DROPEFFECT,
    ) -> Result<()> {
        let data = data.ok()?;
        unsafe {
            *effects = self.effect(at, *effects);
            if let Some(helper) = &self.helper {
                let _ = helper.Drop(data, &point(at), *effects);
            }
            (self.hears)(if *effects == DROPEFFECT_NONE {
                Told::Left
            } else {
                Told::Dropped((at.x, at.y), paths(data))
            });
        }
        Ok(())
    }
}

fn point(at: &POINTL) -> POINT {
    POINT { x: at.x, y: at.y }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use windows::{
        Win32::{
            System::Ole::OleInitialize,
            UI::Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName},
        },
        core::HSTRING,
    };

    static DROPPED: Mutex<Vec<(Place, Vec<PathBuf>)>> = Mutex::new(Vec::new());

    /// Only takes files on the right.
    fn hears(told: Told) -> bool {
        match told {
            Told::Over((x, _)) => x > 100,
            Told::Left => false,
            Told::Dropped(at, files) => {
                DROPPED.lock().unwrap().push((at, files));
                true
            }
        }
    }

    #[test]
    fn files_land_where_something_takes_them() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("Note.txt");
        std::fs::write(&file, "x").unwrap();
        unsafe {
            OleInitialize(None).unwrap();
            let path = HSTRING::from(file.as_path());
            let item: IShellItem = SHCreateItemFromParsingName(&path, None).unwrap();
            let data: IDataObject = item.BindToHandler(None, &BHID_DataObject).unwrap();
            let mat: IDropTarget = Target {
                hwnd: HWND::default(),
                helper: None,
                hears,
                files: Cell::new(false),
            }
            .into();
            let (keys, all) = (MODIFIERKEYS_FLAGS(1), DROPEFFECT_COPY | DROPEFFECT_LINK);
            let mut effect = all;
            let at = |x| POINTL { x, y: 0 };
            mat.DragEnter(&data, keys, at(50), &mut effect).unwrap();
            assert_eq!(effect, DROPEFFECT_NONE);
            effect = all;
            mat.DragOver(keys, at(150), &mut effect).unwrap();
            assert_eq!(effect, DROPEFFECT_COPY);
            effect = all;
            mat.Drop(&data, keys, at(50), &mut effect).unwrap();
            assert!(DROPPED.lock().unwrap().is_empty());
            effect = all;
            mat.Drop(&data, keys, at(150), &mut effect).unwrap();
        }
        assert_eq!(*DROPPED.lock().unwrap(), [((150, 0), vec![file])]);
    }
}
