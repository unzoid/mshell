//! Transparent GPUI windows over the desktop, and the picture of what is below them.

use anyhow::{Context as _, Result, ensure};
use gpui::{
    AsyncApp, Bounds, Context, Render, TitlebarOptions, Window, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, point, px, size,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use tiny_skia::Pixmap;
use uiui_render::{Below, Light};
use windows::{
    Win32::{
        Foundation::HWND,
        Graphics::{
            Direct3D11::{
                D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX,
                D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11DeviceContext,
                ID3D11Texture2D,
            },
            Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
        },
        UI::{
            HiDpi::GetDpiForWindow,
            WindowsAndMessaging::{
                FindWindowW, GWL_EXSTYLE, GWL_STYLE, GWLP_HWNDPARENT, GetWindowLongPtrW,
                HWND_NOTOPMOST, HWND_TOPMOST, IsWindowVisible, SET_WINDOW_POS_FLAGS, SW_HIDE,
                SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetWindowLongPtrW,
                SetWindowPos, ShowWindow, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_CLIENTEDGE,
                WS_EX_DLGMODALFRAME, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
                WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_EX_WINDOWEDGE, WS_POPUP,
            },
        },
    },
    core::HSTRING,
};

/// Supplies tightly-packed BGRA8 backdrop pixels (4 bytes/pixel) aligned 1:1
/// with the overlay window's physical pixels.
pub trait FrameSource: Send + Sync + 'static {
    /// Monotonically increasing generation counter (`0` means no frame yet).
    fn latest_gen(&self) -> u64;
    /// Invokes `f` with the latest frame.
    fn with_latest(&self, f: &mut dyn FnMut(Frame));
}

/// A piece of the desktop. `x` and `y` are where it was taken.
pub struct Frame<'a> {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub generation: u64,
    pub bgra: &'a [u8],
}

/// Static BGRA backdrop source for Preview (`--demo`) mode.
#[derive(Default)]
pub struct StaticBackdrop {
    generation: AtomicU64,
    inner: Mutex<StaticBuf>,
}

#[derive(Default)]
struct StaticBuf {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    generation: u64,
    bgra: Vec<u8>,
}

impl StaticBackdrop {
    pub fn new(width: u32, height: u32, pixels: &Pixmap) -> Self {
        let this = Self::default();
        this.set_region(pixels, 0, 0, width, height);
        this
    }

    /// Crop and edge-clamp a region from an RGBA `Pixmap` into a reusable BGRA
    /// buffer, bumping the generation counter.
    pub fn set_region(&self, pixels: &Pixmap, left: i32, top: i32, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        let mut guard = self.inner.lock().unwrap();
        let bytes = width as usize * height as usize * 4;
        guard.bgra.resize(bytes, 0);
        let src = pixels.data().as_chunks::<4>().0;
        let (sw, sh) = (pixels.width() as i32, pixels.height() as i32);
        let (w, h) = (width as i32, height as i32);
        let inside = left.clamp(0, sw - 1)..(left + w).clamp(1, sw);
        let start = (inside.start - left).clamp(0, w - 1) as usize;
        let n = inside.len().min(w as usize - start);

        for y in 0..h {
            let from = (y + top).clamp(0, sh - 1) as usize * sw as usize;
            let line = &src[from..from + sw as usize];
            let dst_row = &mut guard.bgra
                [y as usize * width as usize * 4..(y as usize + 1) * width as usize * 4];
            let dst = dst_row.as_chunks_mut::<4>().0;

            let first = line[inside.start as usize];
            let first_bgra = [first[2], first[1], first[0], 255];
            dst[..start].fill(first_bgra);

            for (d, s) in dst[start..start + n]
                .iter_mut()
                .zip(&line[inside.start as usize..inside.start as usize + n])
            {
                *d = [s[2], s[1], s[0], 255];
            }

            let last = line[inside.end as usize - 1];
            let last_bgra = [last[2], last[1], last[0], 255];
            dst[start + n..].fill(last_bgra);
        }

        let next_gen = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        (guard.x, guard.y) = (left, top);
        guard.width = width;
        guard.height = height;
        guard.generation = next_gen;
    }
}

impl FrameSource for StaticBackdrop {
    fn latest_gen(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    fn with_latest(&self, f: &mut dyn FnMut(Frame)) {
        let guard = self.inner.lock().unwrap();
        if guard.generation > 0 && guard.width > 0 && guard.height > 0 {
            f(Frame {
                x: guard.x,
                y: guard.y,
                width: guard.width,
                height: guard.height,
                generation: guard.generation,
                bgra: &guard.bgra,
            });
        }
    }
}

/// Persistent GPU `uiui_render::Below` bridge backed by a single reused
/// `D3D11_USAGE_DEFAULT` `ID3D11Texture2D` (zero staging textures, zero per-frame allocations).
pub(crate) struct StageBelow {
    device: RefCell<Option<ID3D11Device>>,
    context: RefCell<Option<ID3D11DeviceContext>>,
    source: RefCell<Option<Arc<dyn FrameSource>>>,
    texture: RefCell<Option<(u32, u32, ID3D11Texture2D)>>,
    uploaded_gen: Cell<u64>,
    version: Cell<u32>,
    place: Cell<Option<crate::backdrop::CaptureRect>>,
}

impl StageBelow {
    pub(crate) fn new() -> Self {
        Self {
            device: RefCell::new(None),
            context: RefCell::new(None),
            source: RefCell::new(None),
            texture: RefCell::new(None),
            uploaded_gen: Cell::new(0),
            version: Cell::new(0),
            place: Cell::new(None),
        }
    }

    /// The device that GPUI draws with, once it has drawn something.
    pub(crate) fn device(&self) -> Option<ID3D11Device> {
        self.device.borrow().clone()
    }

    /// Where the window is. Frames may then be of any part of it, instead of all of it.
    pub(crate) fn set_place(&self, place: crate::backdrop::CaptureRect) {
        if self.place.replace(Some(place)) != Some(place) {
            self.uploaded_gen.set(0);
        }
    }

    pub(crate) fn set_source(&self, source: Option<Arc<dyn FrameSource>>) {
        *self.source.borrow_mut() = source;
        self.uploaded_gen.set(0);
    }

    pub(crate) fn release_texture(&self) {
        self.texture.borrow_mut().take();
        self.uploaded_gen.set(0);
    }

    /// Release every D3D11 COM pointer held by `StageBelow` so nothing survives
    /// into `LdrShutdownProcess` TLS teardown.
    pub(crate) fn clear_gpu(&self) {
        self.texture.borrow_mut().take();
        self.context.borrow_mut().take();
        self.device.borrow_mut().take();
        self.source.borrow_mut().take();
        self.uploaded_gen.set(0);
    }
}

impl Below for StageBelow {
    fn newest(&self, device: &ID3D11Device) -> Option<(u32, Light)> {
        if self.context.borrow().is_none() {
            *self.device.borrow_mut() = Some(device.clone());
            *self.context.borrow_mut() = unsafe { device.GetImmediateContext() }.ok();
        }
        let src = self.source.borrow().clone()?;
        let generation = src.latest_gen();
        if generation == 0 {
            return None;
        }
        if generation != self.uploaded_gen.get() {
            let mut updated = false;
            src.with_latest(&mut |frame| {
                let pitch = frame.width as usize * 4;
                if pitch == 0 || frame.bgra.len() < pitch * frame.height as usize {
                    return;
                }
                let place = self.place.get().unwrap_or(crate::backdrop::CaptureRect {
                    x: frame.x,
                    y: frame.y,
                    w: frame.width,
                    h: frame.height,
                });
                // The part of the frame that is inside of the window, in pixels of the frame.
                let inside = |from: i32, size: u32, own: i32, room: u32| {
                    let low = (own - from).clamp(0, size as i32);
                    let high = (own + room as i32 - from).clamp(low, size as i32);
                    (low, high)
                };
                let (left, right) = inside(frame.x, frame.width, place.x, place.w);
                let (top, bottom) = inside(frame.y, frame.height, place.y, place.h);
                if left == right || top == bottom {
                    self.uploaded_gen.set(frame.generation);
                    return;
                }
                let mut slot = self.texture.borrow_mut();
                if slot
                    .as_ref()
                    .is_none_or(|(w, h, _)| (*w, *h) != (place.w, place.h))
                {
                    let desc = D3D11_TEXTURE2D_DESC {
                        Width: place.w,
                        Height: place.h,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_DEFAULT,
                        BindFlags: (D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET).0 as u32,
                        CPUAccessFlags: 0,
                        MiscFlags: 0,
                    };
                    let (mut texture, mut view) = (None, None);
                    // The device clears it: pixels to begin with would stay in upload memory.
                    if unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }.is_ok()
                        && let Some(texture) = texture
                        && unsafe { device.CreateRenderTargetView(&texture, None, Some(&mut view)) }
                            .is_ok()
                        && let Some(view) = view
                        && let Some(context) = self.context.borrow().as_ref()
                    {
                        unsafe { context.ClearRenderTargetView(&view, &[0.; 4]) };
                        *slot = Some((place.w, place.h, texture));
                    }
                }
                if let Some((_, _, texture)) = slot.as_ref()
                    && let Some(context) = self.context.borrow().as_ref()
                {
                    let area = D3D11_BOX {
                        left: (frame.x + left - place.x) as u32,
                        top: (frame.y + top - place.y) as u32,
                        front: 0,
                        right: (frame.x + right - place.x) as u32,
                        bottom: (frame.y + bottom - place.y) as u32,
                        back: 1,
                    };
                    let first = &frame.bgra[top as usize * pitch + left as usize * 4..];
                    unsafe {
                        context.UpdateSubresource(
                            texture,
                            0,
                            Some(&area),
                            first.as_ptr().cast(),
                            pitch as u32,
                            0,
                        );
                    }
                    updated = true;
                    self.uploaded_gen.set(frame.generation);
                }
            });
            if updated {
                let next = self.version.get().wrapping_add(1).max(1);
                self.version.set(next);
            }
        }
        self.texture.borrow().as_ref()?;
        Some((self.version.get(), Light::Screen))
    }

    fn read(&self, with: &mut dyn FnMut(&ID3D11Texture2D)) -> bool {
        if let Some((_, _, tex)) = self.texture.borrow().as_ref() {
            with(tex);
            true
        } else {
            false
        }
    }
}

/// A transparent window over the desktop, with glass that sees what is below it.
pub(crate) struct Overlay<V: 'static> {
    pub(crate) app: AsyncApp,
    pub(crate) window: WindowHandle<V>,
    pub(crate) hwnd: HWND,
    pub(crate) below: Rc<StageBelow>,
    pub(crate) topmost: bool,
}

impl<V> Clone for Overlay<V> {
    fn clone(&self) -> Self {
        Self {
            app: self.app.clone(),
            window: self.window,
            hwnd: self.hwnd,
            below: self.below.clone(),
            topmost: self.topmost,
        }
    }
}

impl<V: Render> Overlay<V> {
    pub(crate) fn update<R>(
        &self,
        act: impl FnOnce(&mut V, &mut Window, &mut Context<V>) -> R,
    ) -> Option<R> {
        self.app
            .try_update(|app| self.window.update(app, act).ok())
            .ok()
            .flatten()
    }

    pub(crate) fn cleanup(&self, cx: &mut gpui::App) {
        let _ = self
            .window
            .update(cx, |_, window, _| uiui_render::set_below(None, window));
        self.below.clear_gpu();
    }
}

/// Moves a window. Windows gives it another size on the way to a screen with another scale, so it
/// is told twice then.
pub(crate) fn put(
    hwnd: HWND,
    after: Option<HWND>,
    place: crate::backdrop::CaptureRect,
    how: SET_WINDOW_POS_FLAGS,
) -> Result<()> {
    unsafe {
        let (w, h) = (place.w as i32, place.h as i32);
        let before = GetDpiForWindow(hwnd);
        SetWindowPos(hwnd, after, place.x, place.y, w, h, how)?;
        if GetDpiForWindow(hwnd) != before {
            SetWindowPos(hwnd, after, place.x, place.y, w, h, how)?;
        }
    }
    Ok(())
}

/// `hwnd` stays in front of `owner`, and is no window of its own for the user.
pub(crate) fn own(hwnd: HWND, owner: HWND) {
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, owner.0 as isize);
    }
}

/// Tells the renderer that this window stays hidden for a while, so that it lets go of the
/// pictures and surfaces it keeps for the next frame. Each open gives the window its size.
pub(crate) fn rest(hwnd: HWND) {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            let how = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOMOVE;
            let _ = SetWindowPos(hwnd, None, 0, 0, 8, 8, how);
        }
    }
}

/// Opens a hidden window. With `through` the mouse goes to what is below it.
pub(crate) async fn overlay<V: Render>(
    cx: &mut AsyncApp,
    topmost: bool,
    name: &str,
    through: bool,
    make: impl FnOnce(Rc<StageBelow>, &mut Window, &mut gpui::App) -> gpui::Entity<V> + 'static,
) -> Result<Overlay<V>> {
    let below = Rc::new(StageBelow::new());
    let title = format!("GlassShell.{name}.{}", std::process::id());
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(-32000.0), px(-32000.0)),
            size(px(16.0), px(16.0)),
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some(title.clone().into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        focus: false,
        show: false,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        inactive_frame_interval: None,
        low_power_frame_interval: None,
        thermal_frame_interval: None,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let own = below.clone();
    let window = cx
        .open_window(options, move |window, cx| make(own, window, cx))
        .await
        .with_context(|| format!("failed to open the {name} window"))?;
    let hwnd = unsafe { FindWindowW(None, &HSTRING::from(&title)) }
        .with_context(|| format!("failed to find the {name} window"))?;
    ensure!(!hwnd.0.is_null(), "the {name} window has no handle");

    unsafe {
        // Without the frame that GPUI gives it, the client area is all of the window.
        SetWindowLongPtrW(
            hwnd,
            GWL_STYLE,
            (WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN).0 as isize,
        );
        let mut ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        ex &= !(WS_EX_WINDOWEDGE
            | WS_EX_DLGMODALFRAME
            | WS_EX_CLIENTEDGE
            | WS_EX_NOACTIVATE
            | WS_EX_TRANSPARENT
            | WS_EX_TOPMOST)
            .0;
        ex |= WS_EX_TOOLWINDOW.0;
        if through {
            ex |= (WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED).0;
        }
        if topmost {
            ex |= WS_EX_TOPMOST.0;
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex as isize);
        let _ = SetWindowPos(
            hwnd,
            Some(if topmost {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            }),
            -32000,
            -32000,
            16,
            16,
            SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    Ok(Overlay {
        app: cx.clone(),
        window,
        hwnd,
        below,
        topmost,
    })
}
