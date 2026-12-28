//! A window in front of all others, in which one other window flies.
use crate::{interop::*, paint::Painter};
use anyhow::Result;
use windows::{
    Graphics::{Capture::*, DirectX::DirectXPixelFormat, SizeInt32},
    UI::Composition::Visual,
    Win32::{
        Foundation::*,
        Graphics::{
            Direct3D11::{ID3D11ShaderResourceView, ID3D11Texture2D},
            DirectComposition::*,
            Dwm::*,
            Dxgi::{Common::DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG, IDXGISwapChain1},
        },
        System::{LibraryLoader::GetModuleHandleW, WinRT::Direct3D11::*},
        UI::WindowsAndMessaging::*,
    },
    core::{Interface, w},
};
use windows_numerics::{Matrix3x2, Vector2};

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, m, w, l) }
}

pub struct Host {
    pub hwnd: HWND,
    target: IDCompositionTarget,
}
impl Drop for Host {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
impl Host {
    pub fn new(dev: &IDCompositionDesktopDevice) -> Result<Self> {
        unsafe {
            let instance = GetModuleHandleW(None)?.into();
            let class = w!("Glass.Genie");
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance,
                lpszClassName: class,
                ..Default::default()
            });
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_NOREDIRECTIONBITMAP,
                class,
                class,
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance),
                None,
            )?;
            let host = Self {
                hwnd,
                target: dev.CreateTargetForHwnd(hwnd, true)?,
            };
            SetLayeredWindowAttributes(hwnd, Default::default(), 255, LWA_ALPHA)?;
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                (&1i32 as *const i32).cast(),
                4,
            )?;
            Ok(host)
        }
    }
    /// Shows nothing, until it is used again.
    pub fn rest(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            let _ = self.target.SetRoot(None);
        }
    }
    fn place(&self, r: RECT) -> Result<()> {
        unsafe {
            SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )?;
        }
        Ok(())
    }
}

/// Windows shows the window itself until there is a picture of it to bend.
struct Live {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    _thumbnail: Thumbnail,
    visual: IDCompositionVisual2,
}
impl Drop for Live {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

pub struct Overlay {
    host: Option<Host>,
    root: IDCompositionVisual2,
    surface: IDXGISwapChain1,
    live: Option<Live>,
    picture: Option<ID3D11ShaderResourceView>,
    size: (u32, u32),
    pub bounds: RECT,
}

fn extent(r: RECT) -> (u32, u32) {
    ((r.right - r.left) as u32, (r.bottom - r.top) as u32)
}

impl Overlay {
    /// Shows `source`, which has `size` pixels, at `at` for now.
    pub fn new(
        dev: &IDCompositionDesktopDevice,
        painter: &Painter,
        host: &Host,
        source: HWND,
        size: (u32, u32),
        at: RECT,
        bounds: RECT,
    ) -> Result<Self> {
        unsafe {
            let all = Vector2 {
                X: size.0 as f32,
                Y: size.1 as f32,
            };
            let (thumbnail, inner) = thumbnail(dev, host.hwnd, source, all)?;
            let visual = dev.CreateVisual()?;
            visual.AddVisual(&inner, true, None)?;
            let (wide, high) = extent(at);
            visual.SetTransform2(&Matrix3x2 {
                M11: wide as f32 / all.X,
                M22: high as f32 / all.Y,
                M31: (at.left - bounds.left) as f32,
                M32: (at.top - bounds.top) as f32,
                ..Default::default()
            })?;
            let root = dev.CreateVisual()?;
            root.AddVisual(&visual, true, None)?;
            host.target.SetRoot(&root)?;
            dev.Commit()?;
            // The window itself is gone by now, so this comes before all that takes time.
            host.place(bounds)?;
            let item = GraphicsCaptureItem::CreateFromVisual(&inner.cast::<Visual>()?)?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &painter.winrt,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                1,
                SizeInt32 {
                    Width: size.0 as i32,
                    Height: size.1 as i32,
                },
            )?;
            let session = pool.CreateCaptureSession(&item)?;
            let _ = session.SetIsCursorCaptureEnabled(false);
            let surface = painter.surface(extent(bounds))?;
            let front = dev.CreateVisual()?;
            front.SetContent(&surface)?;
            root.AddVisual(&front, true, &visual)?;
            dev.Commit()?;
            session.StartCapture()?;
            Ok(Self {
                host: None,
                root,
                surface,
                live: Some(Live {
                    pool,
                    session,
                    _thumbnail: thumbnail,
                    visual,
                }),
                picture: None,
                size,
                bounds,
            })
        }
    }

    /// Gives the window back at the end.
    pub fn keep(mut self, host: Host) -> Self {
        self.host = Some(host);
        self
    }

    /// Whether there is a picture to bend now.
    pub fn ready(&mut self, painter: &Painter) -> Result<bool> {
        if self.picture.is_some() {
            return Ok(true);
        }
        let Some(live) = &self.live else {
            return Ok(false);
        };
        let Ok(frame) = live.pool.TryGetNextFrame() else {
            return Ok(false);
        };
        let from: ID3D11Texture2D = unsafe {
            frame
                .Surface()?
                .cast::<IDirect3DDxgiInterfaceAccess>()?
                .GetInterface()?
        };
        self.picture = Some(painter.keep(&from, self.size)?);
        frame.Close()?;
        Ok(true)
    }

    /// The bent picture is on the screen, so the window itself is no longer needed.
    pub fn take_over(&mut self, dev: &IDCompositionDesktopDevice) {
        if let Some(live) = self.live.take() {
            unsafe {
                let _ = self.root.RemoveVisual(&live.visual);
                let _ = dev.Commit();
            }
        }
    }

    pub fn grow(&mut self, bounds: RECT) -> Result<()> {
        let (w, h) = extent(bounds);
        unsafe {
            self.surface.ResizeBuffers(
                0,
                w,
                h,
                DXGI_FORMAT_UNKNOWN,
                DXGI_SWAP_CHAIN_FLAG::default(),
            )?;
        }
        if let Some(host) = &self.host {
            host.place(bounds)?;
        }
        self.bounds = bounds;
        Ok(())
    }

    pub fn paint(&self, painter: &Painter, shape: crate::warp::Shape, opacity: f32) -> Result<()> {
        match &self.picture {
            Some(own) => painter.paint(&self.surface, extent(self.bounds), own, shape, opacity),
            None => Ok(()),
        }
    }

    /// Ends it. The window can be used again.
    pub fn close(mut self) -> Option<Host> {
        let host = self.host.take()?;
        host.rest();
        Some(host)
    }
}
