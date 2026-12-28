//! The two private entry points are confined here. No code runs in the source app.
//! ABI reference: https://gist.github.com/ADeltaX/c0e565a50d2cedb62dab5c13674cb8b5
use anyhow::{Context, Result};
use std::{ffi::c_void, ptr::null_mut};
use windows::{
    UI::Composition::*,
    Win32::{
        Foundation::{HWND, RECT},
        Graphics::{DirectComposition::*, Dwm::*},
        System::LibraryLoader::*,
    },
    core::*,
};
use windows_numerics::Vector2;

windows_core::imp::define_interface!(
    PartnerFactory,
    PartnerVtbl,
    0x22118adf_23f1_4801_bcfa_66cbf48cc51b
);
#[repr(C)]
pub struct PartnerVtbl {
    base: IInspectable_Vtbl,
    create: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *mut c_void,
        *const GUID,
        *mut *mut c_void,
    ) -> HRESULT,
}
pub fn device() -> Result<IDCompositionDesktopDevice> {
    let factory = windows_core::factory::<Compositor, PartnerFactory>()?;
    let mut raw = null_mut();
    unsafe {
        (factory.vtable().create)(
            factory.as_raw(),
            null_mut(),
            null_mut(),
            &IDCompositionDesktopDevice::IID,
            &mut raw,
        )
        .ok()?;
        anyhow::ensure!(!raw.is_null());
        Ok(IDCompositionDesktopDevice::from_raw(raw))
    }
}
pub struct Thumbnail(isize);
impl Thumbnail {
    pub fn freeze(&self) {
        const FREEZE: u32 = 0x100000;
        unsafe {
            let _ = DwmUpdateThumbnailProperties(
                self.0,
                &DWM_THUMBNAIL_PROPERTIES {
                    dwFlags: FREEZE,
                    ..Default::default()
                },
            );
        }
    }
}
impl Drop for Thumbnail {
    fn drop(&mut self) {
        unsafe {
            let _ = DwmUnregisterThumbnail(self.0);
        }
    }
}

type Create = unsafe extern "system" fn(
    HWND,
    HWND,
    u32,
    *const DWM_THUMBNAIL_PROPERTIES,
    *mut c_void,
    *mut *mut c_void,
    *mut isize,
) -> HRESULT;

pub fn thumbnail(
    dev: &IDCompositionDesktopDevice,
    host: HWND,
    source: HWND,
    size: Vector2,
) -> Result<(Thumbnail, Visual)> {
    unsafe {
        let query = Thumbnail(DwmRegisterThumbnail(host, source)?);
        let dims = DwmQueryThumbnailSourceSize(query.0)?;
        anyhow::ensure!(dims.cx > 0 && dims.cy > 0);
        let create: Create = std::mem::transmute(
            GetProcAddress(GetModuleHandleW(w!("dwmapi.dll"))?, PCSTR(147 as _))
                .context("shared thumbnail unavailable")?,
        );
        const ENABLE_3D: u32 = 0x4000000;
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION
                | DWM_TNP_RECTSOURCE
                | DWM_TNP_OPACITY
                | DWM_TNP_VISIBLE
                | DWM_TNP_SOURCECLIENTAREAONLY
                | ENABLE_3D,
            rcDestination: RECT {
                right: size.X as i32,
                bottom: size.Y as i32,
                ..Default::default()
            },
            rcSource: RECT {
                right: dims.cx,
                bottom: dims.cy,
                ..Default::default()
            },
            opacity: 255,
            fVisible: true.into(),
            ..Default::default()
        };
        let mut raw = null_mut();
        let mut id = 0;
        create(host, source, 2, &props, dev.as_raw(), &mut raw, &mut id).ok()?;
        let thumb = Thumbnail(id);
        anyhow::ensure!(!raw.is_null());
        let child = IDCompositionVisual2::from_raw(raw);
        let container = dev.CreateVisual()?;
        container.AddVisual(&child, true, None)?;
        let visual = container.cast::<Visual>()?;
        visual.SetSize(size)?;
        Ok((thumb, visual))
    }
}
