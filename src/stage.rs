//! Native GPU stage backed by a real GPUI DirectComposition `WindowKind::PopUp`
//! and `uiui_render::Below`. Renders all glass panels, Control Center tiles,
//! expanding tile morphs, press highlights, and live sliders/switches directly
//! on one shared `ID3D11Device` at display refresh rate (up to 480 Hz) with
//! zero CPU readbacks and zero per-frame texture allocations.

use crate::{
    controls::{Shape, Widget},
    glass, live,
    menu::Menu,
    motion::{self, Curve},
};
use anyhow::{Context as _, Result, ensure};
use gpui::{
    AppContext as _, AsyncApp, Bounds, Context, IntoElement, QuitMode, Render, Styled as _,
    TitlebarOptions, Window, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind,
    WindowOptions, canvas, point, px, size,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tiny_skia::Pixmap;
use uiui::{
    animation::{Animated, Spring},
    glass::{Appearance, GlassGroup, GlassMaterial, GlassShape, GlassVariant},
};
use uiui_render::{
    Below, Light,
    color::{Color, ColorMatrix, rgba},
    filter::Filter,
    geometry::{point as upoint, rect, size as usize_},
    layer::{
        Contents, CornerCurve, Highlight, ImageData, Layer, SdfEffect, SdfElementLayer, SdfLayer,
        Shadow, ShadowPlacement,
    },
};
use windows::{
    Win32::{
        Foundation::HWND,
        Graphics::Gdi::{InvalidateRect, UpdateWindow},
        Graphics::{
            Direct3D11::{
                D3D11_BIND_SHADER_RESOURCE, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
            },
            Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
        },
        UI::WindowsAndMessaging::{
            FindWindowW, GWL_EXSTYLE, GWL_STYLE, GWLP_HWNDPARENT, GetWindowLongPtrW,
            HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, SW_HIDE, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED,
            SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos,
            ShowWindow, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_CLIENTEDGE, WS_EX_DLGMODALFRAME,
            WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
            WS_EX_WINDOWEDGE, WS_POPUP,
        },
    },
    core::HSTRING,
};

/// Supplies tightly-packed BGRA8 backdrop pixels (4 bytes/pixel) aligned 1:1
/// with the stage overlay window's physical pixels.
pub trait FrameSource: Send + Sync + 'static {
    /// Monotonically increasing generation counter (`0` means no frame yet).
    fn latest_gen(&self) -> u64;
    /// Invokes `f(width, height, generation, bgra_bytes)` with the latest frame.
    #[allow(clippy::type_complexity)]
    fn with_latest(&self, f: &mut dyn FnMut(u32, u32, u64, &[u8]));
}

/// Static BGRA backdrop source for Preview (`--demo`) mode.
pub struct StaticBackdrop {
    generation: AtomicU64,
    inner: Mutex<StaticBuf>,
}

struct StaticBuf {
    width: u32,
    height: u32,
    generation: u64,
    bgra: Vec<u8>,
}

impl StaticBackdrop {
    pub fn new(width: u32, height: u32, pixels: &Pixmap) -> Self {
        let this = Self {
            generation: AtomicU64::new(0),
            inner: Mutex::new(StaticBuf {
                width: 0,
                height: 0,
                generation: 0,
                bgra: Vec::new(),
            }),
        };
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
        guard.width = width;
        guard.height = height;
        guard.generation = next_gen;
    }
}

impl FrameSource for StaticBackdrop {
    fn latest_gen(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    fn with_latest(&self, f: &mut dyn FnMut(u32, u32, u64, &[u8])) {
        let guard = self.inner.lock().unwrap();
        if guard.generation > 0 && guard.width > 0 && guard.height > 0 {
            f(guard.width, guard.height, guard.generation, &guard.bgra);
        }
    }
}

pub struct StageConfig {
    /// True for Desktop mode (`WS_EX_TOPMOST`), false for Preview mode (owned non-topmost).
    pub topmost: bool,
    /// Initial display scale factor.
    pub scale: f32,
}

/// Live interactive slider or switch rendered directly on GPU inside the stage.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct LiveSpec {
    pub kind: live::Kind,
    /// Strip origin relative to the panel's top-left corner, in logical points.
    pub x: f32,
    pub y: f32,
    pub track: live::Track,
    pub value: live::Value,
    pub fade_in: bool,
}

/// Parameters for an expanding/collapsing Control Center tile morph on GPU.
pub struct MorphSpec {
    pub module: Widget,
    pub menu: Menu,
    pub curve: Curve,
    pub from: f32,
    pub to: f32,
    /// Tile geometry relative to the stage margin anchor, in logical points.
    pub tile: Shape,
    /// `[tile_material, panel_material]`.
    pub glass: [GlassMaterial; 2],
    /// Remaining Control Center tiles (`(material, shapes)` in Control Center coordinates).
    pub other_shapes: Vec<(GlassMaterial, Vec<Shape>)>,
    /// Offset of Control Center origin relative to the stage margin anchor, in logical points.
    pub center_offset: (f32, f32),
    /// Offset of the expanded detail panel origin relative to the stage margin anchor, in logical points.
    pub panel_offset: (f32, f32),
    /// Control Center foreground ink with the morphing tile cut out.
    pub other_ink: Pixmap,
    /// Morphing tile foreground ink (cropped to tile bounds).
    pub tile_ink: Pixmap,
    /// Target panel foreground ink.
    pub panel_ink: Pixmap,
    /// Whether `module` is a wide tile (controls horizontal centering of `tile_ink`).
    pub wide: bool,
    /// Invoked on the UI thread when the morph finishes, with `(frames_rendered, elapsed_secs)`.
    pub on_done: Option<Box<dyn FnOnce(u32, f32)>>,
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
        }
    }

    pub(crate) fn device(&self) -> Option<ID3D11Device> {
        self.device.borrow().clone()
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
        if self.device.borrow().is_none() {
            *self.device.borrow_mut() = Some(device.clone());
            if let Ok(ctx) = unsafe { device.GetImmediateContext() } {
                *self.context.borrow_mut() = Some(ctx);
            }
        }
        let src = self.source.borrow().clone()?;
        let generation = src.latest_gen();
        if generation == 0 {
            return None;
        }
        if generation != self.uploaded_gen.get() {
            let mut updated = false;
            src.with_latest(&mut |w, h, g, bgra| {
                let needed = w as usize * h as usize * 4;
                if w == 0 || h == 0 || bgra.len() < needed {
                    return;
                }
                let mut slot = self.texture.borrow_mut();
                let needs_new = slot.as_ref().is_none_or(|(tw, th, _)| *tw != w || *th != h);
                if needs_new {
                    let desc = D3D11_TEXTURE2D_DESC {
                        Width: w,
                        Height: h,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_DEFAULT,
                        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                        CPUAccessFlags: 0,
                        MiscFlags: 0,
                    };
                    let init = D3D11_SUBRESOURCE_DATA {
                        pSysMem: bgra.as_ptr().cast(),
                        SysMemPitch: w * 4,
                        SysMemSlicePitch: 0,
                    };
                    let mut tex = None;
                    if unsafe { device.CreateTexture2D(&desc, Some(&init), Some(&mut tex)) }.is_ok()
                        && let Some(tex) = tex
                    {
                        *slot = Some((w, h, tex));
                        updated = true;
                    }
                } else if let Some((_, _, tex)) = slot.as_ref()
                    && let Some(ctx) = self.context.borrow().as_ref()
                {
                    unsafe {
                        ctx.UpdateSubresource(tex, 0, None, bgra.as_ptr().cast(), w * 4, 0);
                    }
                    updated = true;
                }
                if updated {
                    self.uploaded_gen.set(g);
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

/// Convert an RGBA `Pixmap` into premultiplied BGRA `ImageData` for `uiui_render`.
fn pixmap_to_image(pixmap: &Pixmap) -> Rc<ImageData> {
    let mut bgra = Vec::with_capacity(pixmap.data().len());
    bgra.extend_from_slice(pixmap.data());
    for px in bgra.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    Rc::new(ImageData {
        width: pixmap.width(),
        height: pixmap.height(),
        pixels: bgra,
    })
}

/// Pure additive specular boost on top of `GlassGroup`'s built-in vibrant
/// highlight for Clear panels, matching macOS / `glass.rs`'s ~160–223/255
/// top/bottom rim peaks without altering the flat interior face, the 1px dark
/// side stroke, or the crisp 1pt falloff.
#[rustfmt::skip]
fn clear_rim_matrix() -> ColorMatrix {
    const BIAS: f32 = 0.45;
    ColorMatrix([
        1.0, 0.0, 0.0, 0.0, BIAS,
        0.0, 1.0, 0.0, 0.0, BIAS,
        0.0, 0.0, 1.0, 0.0, BIAS,
        0.0, 0.0, 0.0, 1.0, 0.0,
    ])
}

fn clear_rim_highlight(spread: f64) -> Highlight {
    Highlight {
        color: Color::WHITE,
        height: 1.0,
        angle: 0.0,
        spread,
        amount: 0.45,
        curvature: 0.75,
        diffuse_height_scale: 1.0,
        diffuse_amount_scale: 0.01,
        diffuse_spread_scale: 0.65,
    }
}

/// Sharp top/bottom specular rim overlay paired with a `GlassGroup` for Clear
/// panels. Uses `uiui_render`'s fused `only_light` + `VibrantColorMatrix`
/// single-pass shader so both resting panels and morphs share identical rims.
struct ClearRim {
    field: SdfLayer,
    elements: Vec<SdfElementLayer>,
}

impl ClearRim {
    fn new() -> Self {
        let field = SdfLayer::new();
        field.set_anchor_point(upoint(0.0, 0.0));
        field.set_frame(rect(0.0, 0.0, 0.0, 0.0));
        field.set_filters(vec![Filter::VibrantColorMatrix {
            matrix: clear_rim_matrix(),
            clamp_limit: 1.0,
            preserves_hue: false,
        }]);
        field.set_hidden(true);
        Self {
            field,
            elements: Vec::new(),
        }
    }

    fn layer(&self) -> &Layer {
        &self.field
    }

    fn clear(&mut self) {
        self.field.set_hidden(true);
        for el in self.elements.drain(..) {
            el.remove_from_superlayer();
        }
    }

    fn sync_element(el: &SdfElementLayer, shape: GlassShape, ovalization: f64) {
        let most = shape.rect.size.shorter_side() / 2.0;
        el.set_frame(shape.rect);
        el.set_corner_radii(shape.corner_radii.map(|r| r.clamp(0.0, most)));
        el.set_corner_curve(shape.corner_curve);
        el.set_ovalization(ovalization);
    }

    fn set_one(&mut self, material: GlassMaterial, shape: GlassShape) {
        if shape.rect.is_empty() {
            self.clear();
            return;
        }
        self.field.set_hidden(false);
        self.field
            .set_effect(SdfEffect::KeyFillHighlight(clear_rim_highlight(
                material.highlight_spread,
            )));
        while self.elements.len() > 1 {
            if let Some(unused) = self.elements.pop() {
                unused.remove_from_superlayer();
            }
        }
        if self.elements.is_empty() {
            let el = SdfElementLayer::new();
            self.field.add_sublayer(&el);
            self.elements.push(el);
        }
        Self::sync_element(&self.elements[0], shape, material.ovalization);
    }

    fn set(&mut self, material: GlassMaterial, shapes: &[GlassShape]) {
        if shapes.is_empty() {
            self.clear();
            return;
        }
        self.field.set_hidden(false);
        self.field
            .set_effect(SdfEffect::KeyFillHighlight(clear_rim_highlight(
                material.highlight_spread,
            )));
        while self.elements.len() > shapes.len() {
            if let Some(unused) = self.elements.pop() {
                unused.remove_from_superlayer();
            }
        }
        while self.elements.len() < shapes.len() {
            let el = SdfElementLayer::new();
            self.field.add_sublayer(&el);
            self.elements.push(el);
        }
        for (el, &shape) in self.elements.iter().zip(shapes.iter()) {
            Self::sync_element(el, shape, material.ovalization);
        }
    }
}

#[derive(Clone, Copy)]
struct FadeAnim {
    curve: Curve,
    from: f32,
    to: f32,
    start: Instant,
    dismiss_on_done: bool,
}

impl FadeAnim {
    fn value(&self) -> f32 {
        self.curve.value(self.from, self.to, self.start.elapsed())
    }

    fn done(&self) -> bool {
        self.start.elapsed() >= Duration::from_millis(self.curve.millis().into())
    }
}

#[derive(Clone, Copy)]
struct PressLight {
    tile: usize,
    held: bool,
    since: Instant,
    from: f32,
}

impl PressLight {
    fn value(&self) -> f32 {
        let t = self.since.elapsed().as_secs_f32();
        if self.held {
            (self.from + t / 0.07).min(1.0)
        } else {
            let left = (1.0 - t / 0.3).max(0.0);
            self.from * left * left
        }
    }

    fn moving(&self) -> bool {
        if self.held {
            self.value() < 1.0
        } else {
            self.value() > 0.0
        }
    }
}

struct FadingHint {
    layer: Layer,
    start: Instant,
    from: f32,
}

struct MorphState {
    module: Widget,
    menu: Menu,
    curve: Curve,
    from: f32,
    to: f32,
    tile: Shape,
    panel_offset: (f32, f32),
    glass: [GlassMaterial; 2],
    wide: bool,
    start: Instant,
    frames: u32,
    on_done: Option<Box<dyn FnOnce(u32, f32)>>,
    // GPU layer subtree for the morph:
    root: Layer,
    others_container: Layer,
    _other_glass: [GlassGroup; 3],
    _other_rim: [ClearRim; 3],
    _other_ink_layer: Layer,
    morph_glass: GlassGroup,
    morph_rim: ClearRim,
    clip_layer: Layer,
    tile_ink_layer: Layer,
    tile_ink_size: (f64, f64),
    panel_ink_size: (f64, f64),
    // For DisplayDetail: single centered layer.
    // For Network / Bluetooth / Sharing / Sound: 4 clipped sub-layers matching desktop.rs.
    panel_whole: Option<Layer>,
    panel_parts: Option<[(Layer, Layer); 4]>,
}

impl MorphState {
    fn new(spec: MorphSpec, scale: f32, margin: (f64, f64)) -> Self {
        let fine = f64::from(scale);
        let root = Layer::new();
        let others_container = Layer::new();
        root.add_sublayer(&others_container);

        let (dx, dy) = (
            f64::from(spec.center_offset.0),
            f64::from(spec.center_offset.1),
        );
        let mut other_rim = std::array::from_fn(|_| ClearRim::new());
        let other_glass = std::array::from_fn(|i| {
            let group = GlassGroup::new(fine);
            others_container.add_sublayer(group.layer());
            others_container.add_sublayer(other_rim[i].layer());
            if let Some((mat, shapes)) = spec.other_shapes.get(i) {
                let glass_shapes: Vec<GlassShape> = shapes
                    .iter()
                    .map(|s| {
                        GlassShape::new(
                            rect(
                                margin.0 + dx + f64::from(s.x),
                                margin.1 + dy + f64::from(s.y),
                                s.w.into(),
                                s.h.into(),
                            ),
                            s.radius.into(),
                        )
                    })
                    .collect();
                group.set_material(*mat);
                group.set_shapes(glass_shapes.iter().copied());
                other_rim[i].set(*mat, &glass_shapes);
            }
            group
        });

        let other_ink_w = spec.other_ink.width() as f64 / fine;
        let other_ink_h = spec.other_ink.height() as f64 / fine;
        let other_ink_layer = Layer::new();
        other_ink_layer.set_frame(rect(margin.0 + dx, margin.1 + dy, other_ink_w, other_ink_h));
        other_ink_layer.set_contents(Contents::Image {
            data: pixmap_to_image(&spec.other_ink),
            tint: None,
        });
        others_container.add_sublayer(&other_ink_layer);

        let morph_glass = GlassGroup::new(fine);
        root.add_sublayer(morph_glass.layer());
        let morph_rim = ClearRim::new();
        root.add_sublayer(morph_rim.layer());

        let clip_layer = Layer::new();
        clip_layer.set_masks_to_bounds(true);
        clip_layer.set_corner_curve(CornerCurve::Continuous);
        root.add_sublayer(&clip_layer);

        let tile_ink_size = (
            spec.tile_ink.width() as f64 / fine,
            spec.tile_ink.height() as f64 / fine,
        );
        let tile_ink_layer = Layer::new();
        tile_ink_layer.set_contents(Contents::Image {
            data: pixmap_to_image(&spec.tile_ink),
            tint: None,
        });
        clip_layer.add_sublayer(&tile_ink_layer);

        let panel_img = pixmap_to_image(&spec.panel_ink);
        let panel_ink_size = (
            spec.panel_ink.width() as f64 / fine,
            spec.panel_ink.height() as f64 / fine,
        );
        let (panel_whole, panel_parts) = if spec.menu == Menu::DisplayDetail {
            let layer = Layer::new();
            layer.set_contents(Contents::Image {
                data: panel_img,
                tint: None,
            });
            clip_layer.add_sublayer(&layer);
            (Some(layer), None)
        } else {
            let parts = std::array::from_fn(|_| {
                let clip = Layer::new();
                clip.set_masks_to_bounds(true);
                let img = Layer::new();
                img.set_contents(Contents::Image {
                    data: panel_img.clone(),
                    tint: None,
                });
                clip.add_sublayer(&img);
                clip_layer.add_sublayer(&clip);
                (clip, img)
            });
            (None, Some(parts))
        };

        let glass = spec.glass;

        Self {
            module: spec.module,
            menu: spec.menu,
            curve: spec.curve,
            from: spec.from,
            to: spec.to,
            tile: spec.tile,
            panel_offset: spec.panel_offset,
            glass,
            wide: spec.wide,
            start: Instant::now(),
            frames: 0,
            on_done: spec.on_done,
            root,
            others_container,
            _other_glass: other_glass,
            _other_rim: other_rim,
            _other_ink_layer: other_ink_layer,
            morph_glass,
            morph_rim,
            clip_layer,
            tile_ink_layer,
            tile_ink_size,
            panel_ink_size,
            panel_whole,
            panel_parts,
        }
    }

    fn progress(&self) -> f32 {
        self.curve.value(self.from, self.to, self.start.elapsed())
    }

    fn done(&self) -> bool {
        self.start.elapsed() >= Duration::from_millis(self.curve.millis().into())
    }

    fn apply(&mut self, p: f32, margin: (f64, f64)) {
        let p = p.clamp(0.0, 1.0);
        let p64 = f64::from(p);
        self.others_container
            .set_opacity((1.0 - p64).clamp(0.0, 1.0));

        let mix = |a: f32, b: f32| a + (b - a) * p;
        let t = self.tile;
        let target_radius = self.menu.shapes()[0].radius;
        let sx = f64::from(mix(t.x, self.panel_offset.0));
        let sy = f64::from(mix(t.y, self.panel_offset.1));
        let sw = f64::from(mix(t.w, self.menu.width()));
        let sh = f64::from(mix(t.h, self.menu.height()));
        let sr = f64::from(mix(t.radius, target_radius));

        let material = GlassMaterial::interpolated(&self.glass[0], &self.glass[1], p64);
        let morph_shape = GlassShape::new(rect(margin.0 + sx, margin.1 + sy, sw, sh), sr);
        self.morph_glass.set_material(material);
        self.morph_glass.set_shapes([morph_shape]);
        self.morph_rim.set_one(material, morph_shape);

        self.clip_layer
            .set_frame(rect(margin.0 + sx, margin.1 + sy, sw, sh));
        self.clip_layer.set_corner_radius(sr);

        let (tw, th) = self.tile_ink_size;
        let tile_x = if self.wide { (sw - tw) * 0.5 } else { 0.0 };
        self.tile_ink_layer
            .set_frame(rect(tile_x, (sh - th) * 0.5, tw, th));
        self.tile_ink_layer
            .set_opacity(f64::from((1.0 - p).powf(1.6)));

        let (pw, ph) = self.panel_ink_size;
        let shown = f64::from((p * 1.9).min(1.0));
        if let Some(whole) = &self.panel_whole {
            whole.set_frame(rect((sw - pw) * 0.5, (sh - ph) * 0.5, pw, ph));
            whole.set_opacity(shown);
        } else if let Some(parts) = &self.panel_parts {
            let (foot, side) = (ph - 35.5, pw - 84.0);
            let split = side.min(sw - (pw - side));
            let fold = foot.min(sh - (ph - foot));
            let pinned = match self.menu {
                Menu::Network => fold,
                Menu::Sound(_) => 0.0,
                _ => 42.0f64.min(fold),
            };
            // Each entry: (src_l, src_t, src_r, src_b, dst_x0, dst_y0)
            let specs = [
                (0.0, 0.0, split, pinned, 0.0, 0.0),
                (side, 0.0, pw, pinned, sw - pw, 0.0),
                (0.0, pinned, pw, fold, 0.0, 0.0),
                (0.0, foot, pw, ph, 0.0, sh - ph),
            ];
            for ((clip, img), (sl, st, sr_, sb, x0, y0)) in parts.iter().zip(specs) {
                let cw = (sr_ - sl).max(0.0);
                let ch = (sb - st).max(0.0);
                if cw <= 0.0 || ch <= 0.0 {
                    clip.set_hidden(true);
                } else {
                    clip.set_hidden(false);
                    clip.set_frame(rect(x0 + sl, y0 + st, cw, ch));
                    clip.set_opacity(shown);
                    img.set_frame(rect(-sl, -st, pw, ph));
                }
            }
        }
    }
}

/// GPU-native live Slider & Switch rendered directly inside `GlassView` at exact
/// macOS Control Center proportions (`4 pt` slider track / `54×24 pt` switch),
/// using `uiui`'s `GlassVariant::Slider` liquid-glass lens and `uiui::animation::Spring`.
struct GpuLiveControl {
    kind: live::Kind,
    /// Strip origin in overlay window coordinates (`margin + spec.x/y`).
    origin: (f64, f64),
    track: live::Track,
    scale: f64,
    // Root & fade
    root: Layer,
    fade: Option<FadeAnim>,
    // Track layers
    clip: Layer,
    track_layer: Layer,
    fill_layer: Layer,
    // Resting white thumb + lifted glass lens
    knob_layer: Layer,
    lens_group: GlassGroup,
    // Shared lens animation state
    expansion: Animated,
    expansion_spring: Spring,
    lift: Animated,
    lift_spring: Spring,
    lifted: bool,
    lifted_at: Option<Instant>,
    lowers_at: Option<Instant>,
    last_tick: Option<Instant>,
    // Slider state
    slider_value: f64,
    slider_pos: Animated,
    slider_scale: Animated,
    slider_tracking: bool,
    slider_grip: (f32, f32),
    slider_glides: Instant,
    // Switch state
    switch_on: bool,
    switch_enabled: bool,
    switch_knob: Animated,
    switch_strip: Animated,
    switch_press: Option<SwitchPress>,
}

#[derive(Clone, Copy)]
struct SwitchPress {
    started_at: f32,
    started_on: bool,
    changed_at: f32,
    toggles: bool,
    moved: f32,
}

const HANG_TIME: Duration = Duration::from_millis(220);
const SLIDER_STRETCH: f64 = 8.0;
const SWITCH_SIZE: (f64, f64) = (54.0, 24.0);
const SWITCH_KNOB: (f64, f64) = (32.0, 20.0);
const SWITCH_LIFTED: (f64, f64) = (49.7, 32.9);
const SWITCH_ENDS: [f64; 2] = [18.0, 36.0];
const SWITCH_DRAG: f32 = 21.4;

impl GpuLiveControl {
    fn new(spec: LiveSpec, margin: (f64, f64), scale: f32) -> Self {
        let root = Layer::new();
        let clip = Layer::new();
        clip.set_masks_to_bounds(true);
        clip.set_corner_curve(CornerCurve::Continuous);
        let track_layer = Layer::new();
        track_layer.set_corner_curve(CornerCurve::Continuous);
        let fill_layer = Layer::new();
        fill_layer.set_corner_curve(CornerCurve::Continuous);
        clip.add_sublayer(&track_layer);
        clip.add_sublayer(&fill_layer);
        root.add_sublayer(&clip);

        let knob_layer = Layer::new();
        knob_layer.set_corner_curve(CornerCurve::Continuous);
        knob_layer.set_background(Color::WHITE);
        knob_layer.set_shadow(Shadow {
            color: Color::BLACK,
            opacity: 20.0 / 255.0,
            radius: 1.5,
            offset: upoint(0.0, 1.0),
            placement: ShadowPlacement::Below,
        });
        root.add_sublayer(&knob_layer);

        let lens_group = GlassGroup::new(f64::from(scale));
        lens_group.layer().set_hidden(true);
        root.add_sublayer(lens_group.layer());

        let (slider_value, switch_on, switch_enabled) = match spec.value {
            live::Value::Level(v) => (f64::from(v.clamp(0.0, 1.0)), false, true),
            live::Value::Toggle(on) => (0.0, on == Some(true), on.is_some()),
        };

        let rest_spring = Spring::from_response(0.25, 1.0);
        let switch_end = SWITCH_ENDS[usize::from(switch_on)];
        let fade = spec.fade_in.then(|| FadeAnim {
            curve: motion::HOVER,
            from: 0.0,
            to: 1.0,
            start: Instant::now(),
            dismiss_on_done: false,
        });

        let mut this = Self {
            kind: spec.kind,
            origin: (margin.0 + f64::from(spec.x), margin.1 + f64::from(spec.y)),
            track: spec.track,
            scale: f64::from(scale),
            root,
            fade,
            clip,
            track_layer,
            fill_layer,
            knob_layer,
            lens_group,
            expansion: Animated::at(0.0),
            expansion_spring: rest_spring,
            lift: Animated::at(0.0),
            lift_spring: rest_spring,
            lifted: false,
            lifted_at: None,
            lowers_at: None,
            last_tick: None,
            slider_value,
            slider_pos: Animated::at(slider_value),
            slider_scale: Animated::at(1.0),
            slider_tracking: false,
            slider_grip: (0.0, slider_value as f32),
            slider_glides: Instant::now(),
            switch_on,
            switch_enabled,
            switch_knob: Animated::at(switch_end),
            switch_strip: Animated::at(if switch_on { 1.0 } else { 0.0 }),
            switch_press: None,
        };
        this.present();
        this
    }

    fn set_lifted(&mut self, lifted: bool) {
        let now = Instant::now();
        if self.lifted == lifted {
            if lifted && self.lowers_at.take().is_some() {
                self.lifted_at = Some(now);
            }
            return;
        }
        self.lowers_at = None;
        if lifted {
            self.lifted_at = Some(now);
        } else if let Some(at) = self.lifted_at
            && now < at + HANG_TIME
        {
            self.lowers_at = Some(at + HANG_TIME);
            return;
        }
        self.retarget_lens(lifted);
    }

    fn retarget_lens(&mut self, lifted: bool) {
        self.lifted = lifted;
        let target = f64::from(u8::from(lifted));
        let (exp_s, exp_imp, lift_s, lift_imp) = if lifted {
            let s = Spring::from_response(0.27, 0.625);
            (s, 0.032, s, 0.032)
        } else {
            (
                Spring::from_response(0.5, 0.7),
                0.016,
                Spring::from_response(0.4, 1.0),
                0.0,
            )
        };
        self.expansion_spring = exp_s;
        self.expansion.retarget(target, exp_s, exp_imp);
        self.lift_spring = lift_s;
        self.lift.retarget(target, lift_s, lift_imp);
    }

    fn set_value(&mut self, value: live::Value, animate: bool) {
        match (self.kind, value) {
            (live::Kind::Slider, live::Value::Level(v)) => {
                let v = f64::from(v.clamp(0.0, 1.0));
                if !animate || (self.slider_value - v).abs() > 0.0051 {
                    self.slider_value = v;
                    if animate {
                        self.slider_pos.target = v;
                    } else {
                        self.slider_pos.set(v);
                    }
                }
            }
            (live::Kind::Switch, live::Value::Toggle(on)) => {
                self.switch_enabled = on.is_some();
                let target_on = on == Some(true);
                if self.switch_on != target_on || !animate {
                    self.switch_on = target_on;
                    let end = SWITCH_ENDS[usize::from(target_on)];
                    let strip = if target_on { 1.0 } else { 0.0 };
                    if animate {
                        self.switch_knob.target = end;
                        self.switch_strip.target = strip;
                    } else {
                        self.switch_knob.set(end);
                        self.switch_strip.set(strip);
                    }
                }
            }
            _ => {}
        }
        self.present();
    }

    fn press(&mut self, x: f32) {
        match self.kind {
            live::Kind::Slider => {
                let cur = self.slider_value as f32;
                let thumb_x = self.track.left + live::center(cur, self.track.width);
                self.slider_grip = (thumb_x, cur);
                let away = (x - thumb_x).abs() > live::THUMB.0 * 0.5;
                self.slider_glides =
                    Instant::now() + Duration::from_millis(if away { 350 } else { 0 });
                self.slider_tracking = true;
                self.slider_scale.target = 1.45;
                self.set_lifted(true);
                // If clicking away on the track, glide toward target immediately.
                if away {
                    let target = live::value(x - self.track.left, self.track.width).clamp(0.0, 1.0);
                    self.slider_value = f64::from(target);
                    self.slider_pos.target = self.slider_value;
                }
            }
            live::Kind::Switch => {
                if !self.switch_enabled {
                    return;
                }
                self.switch_press = Some(SwitchPress {
                    started_at: x,
                    started_on: self.switch_on,
                    changed_at: 0.0,
                    toggles: true,
                    moved: 0.0,
                });
                self.set_lifted(true);
            }
        }
        self.present();
    }

    fn drag(&mut self, x: f32) {
        match self.kind {
            live::Kind::Slider => {
                let raw = live::value(x - self.track.left, self.track.width);
                let clamped = raw.clamp(0.0, 1.0);
                self.slider_value = f64::from(clamped);
                if (0.0..=1.0).contains(&raw) && Instant::now() >= self.slider_glides {
                    self.slider_pos.set(f64::from(raw));
                } else {
                    self.slider_pos.target = f64::from(raw);
                }
            }
            live::Kind::Switch => {
                let Some(press) = &mut self.switch_press else {
                    return;
                };
                press.moved = x - press.started_at;
                let since = press.moved - press.changed_at;
                let changes = if self.switch_on {
                    since < -SWITCH_DRAG
                } else {
                    since > SWITCH_DRAG
                };
                if changes {
                    press.changed_at = press.moved;
                    press.toggles = false;
                    self.switch_on = !self.switch_on;
                    self.switch_strip.target = if self.switch_on { 1.0 } else { 0.0 };
                }
                let base = SWITCH_ENDS[usize::from(press.started_on)];
                let wanted = base + f64::from(press.moved);
                let kept = wanted.clamp(SWITCH_ENDS[0], SWITCH_ENDS[1]);
                let past = wanted - kept;
                let rubber = if past == 0.0 {
                    0.0
                } else {
                    let most = 10.0f64.copysign(past);
                    most * (1.0 - 1.0 / (past / most * 0.55 + 1.0))
                };
                self.switch_knob.target = kept + rubber;
            }
        }
        self.present();
    }

    fn release(&mut self) {
        match self.kind {
            live::Kind::Slider => {
                self.slider_tracking = false;
                self.slider_pos.target = self.slider_value;
                self.slider_scale.target = 1.0;
                self.set_lifted(false);
            }
            live::Kind::Switch => {
                if let Some(press) = self.switch_press.take() {
                    if press.toggles {
                        self.switch_on = !self.switch_on;
                    }
                    self.switch_knob.target = SWITCH_ENDS[usize::from(self.switch_on)];
                    self.switch_strip.target = if self.switch_on { 1.0 } else { 0.0 };
                }
                self.set_lifted(false);
            }
        }
        self.present();
    }

    fn is_on(&self) -> bool {
        self.kind == live::Kind::Switch && self.switch_on
    }

    /// Advance springs to `now`. Returns `true` if another animation frame is needed.
    fn advance(&mut self) -> bool {
        let now = Instant::now();
        let dt = self
            .last_tick
            .replace(now)
            .map_or(0.0, |prev| (now - prev).as_secs_f64().min(0.05));

        if let Some(at) = self.lowers_at
            && now >= at
        {
            self.lowers_at = None;
            self.retarget_lens(false);
        }

        let mut moving = false;

        if let Some(fade) = self.fade {
            let v = fade.value();
            self.root.set_opacity(f64::from(v));
            if fade.done() {
                self.fade = None;
            } else {
                moving = true;
            }
        }

        self.expansion.advance(self.expansion_spring, dt);
        self.lift.advance(self.lift_spring, dt);
        moving |= self.expansion.settle(1e-4, 1e-3);
        moving |= self.lift.settle(1e-4, 1e-3);
        moving |= self.lowers_at.is_some();

        match self.kind {
            live::Kind::Slider => {
                let pos_spring = Spring::from_response(0.25, 1.0);
                let scale_spring = Spring::from_response(0.25, 1.0);
                self.slider_pos.advance(pos_spring, dt);
                self.slider_scale.advance(scale_spring, dt);
                moving |= self.slider_pos.settle(1e-5, 1e-4);
                moving |= self.slider_scale.settle(1e-4, 1e-3);
            }
            live::Kind::Switch => {
                let knob_s = Spring::from_response(0.3, 1.0);
                let strip_s = Spring::from_response(if self.switch_on { 0.68 } else { 0.4 }, 1.0);
                self.switch_knob.advance(knob_s, dt);
                self.switch_strip.advance(strip_s, dt);
                moving |= self.switch_knob.settle(1e-4, 1e-3);
                moving |= self.switch_strip.settle(1e-4, 1e-3);
            }
        }

        if !moving {
            self.last_tick = None;
        }
        self.present();
        moving
    }

    fn present(&mut self) {
        let (ox, oy) = self.origin;
        let lift = self.lift.value.clamp(0.0, 1.0);
        let exp = self.expansion.value.max(0.0);
        let optics = self.scale.max(2.0);

        let (center, resting, enlarged, disabled_opacity) = match self.kind {
            live::Kind::Slider => {
                let base_w = f64::from(self.track.width);
                let base_h = 4.0 * self.slider_scale.value;
                let u = self.slider_pos.value;
                let t = u.clamp(0.0, 1.0);
                let past = (u - t) * base_w;
                let overflow =
                    SLIDER_STRETCH * (1.0 - 1.0 / (0.55 * past.abs() / SLIDER_STRETCH + 1.0));
                let shift = 0.77 * overflow.copysign(past);
                let w = base_w + 0.73 * overflow;
                let squished = (base_h * 0.92).min(base_h - 1.5).max(1.5);
                let h = base_h + (squished - base_h) * overflow / SLIDER_STRETCH;
                let tx = ox + f64::from(self.track.left) + (base_w - w) * 0.5 + shift;
                let ty = oy + f64::from(self.track.middle) - h * 0.5;

                self.clip.set_frame(rect(tx, ty, w, h));
                self.clip.set_corner_radius(w.min(h) * 0.5);
                self.track_layer.set_frame(rect(0.0, 0.0, w, h));
                self.track_layer.set_corner_radius(w.min(h) * 0.5);
                self.track_layer
                    .set_background(rgba(1.0, 1.0, 1.0, 45.0 / 255.0));

                let fill_w = f64::from(live::fill(t as f32, w as f32)).clamp(0.0, w);
                self.fill_layer.set_frame(rect(0.0, 0.0, fill_w, h));
                self.fill_layer.set_corner_radius(w.min(h) * 0.5);
                self.fill_layer.set_background(Color::WHITE);

                let resting = usize_(f64::from(live::THUMB.0), f64::from(live::THUMB.1));
                let enlarged = usize_(resting.width * 1.55, resting.height * 1.55);
                let cx = tx + resting.width * 0.5 + t * (w - resting.width);
                let cy = oy + f64::from(self.track.middle);
                (upoint(cx, cy), resting, enlarged, 1.0)
            }
            live::Kind::Switch => {
                let (w, h) = SWITCH_SIZE;
                let tx = ox + f64::from(self.track.left);
                let ty = oy + f64::from(self.track.middle) - h * 0.5;
                self.clip.set_frame(rect(tx, ty, w, h));
                self.clip.set_corner_radius(h * 0.5);
                self.track_layer.set_frame(rect(0.0, 0.0, w, h));
                self.track_layer.set_corner_radius(h * 0.5);
                self.track_layer
                    .set_background(rgba(1.0, 1.0, 1.0, 52.0 / 255.0));

                let s = self.switch_strip.value.clamp(0.0, 1.0);
                let blue = Color::hex(0x007aff);
                if s <= 0.001 {
                    self.fill_layer.set_hidden(true);
                } else {
                    self.fill_layer.set_hidden(false);
                    self.fill_layer.set_frame(rect(0.0, 0.0, w * s, h));
                    self.fill_layer.set_corner_radius(h * 0.5);
                    self.fill_layer.set_background(blue);
                }

                let resting = usize_(SWITCH_KNOB.0, SWITCH_KNOB.1);
                let enlarged = usize_(SWITCH_LIFTED.0, SWITCH_LIFTED.1);
                let cx = tx + self.switch_knob.value;
                let cy = oy + f64::from(self.track.middle);
                let alpha = if self.switch_enabled { 1.0 } else { 0.5 };
                (upoint(cx, cy), resting, enlarged, alpha)
            }
        };

        let kw = resting.width + (enlarged.width - resting.width) * exp;
        let kh = resting.height + (enlarged.height - resting.height) * exp;
        let krect = rect(center.x - kw * 0.5, center.y - kh * 0.5, kw, kh);

        let fill_alpha = (1.0 - lift).clamp(0.0, 1.0) * disabled_opacity;
        if fill_alpha <= 0.002 {
            self.knob_layer.set_hidden(true);
        } else {
            self.knob_layer.set_hidden(false);
            self.knob_layer.set_frame(krect);
            self.knob_layer.set_corner_radius(kw.min(kh) * 0.5);
            self.knob_layer.set_opacity(fill_alpha);
        }

        if lift <= 0.002 {
            self.lens_group.layer().set_hidden(true);
            self.lens_group.set_shapes([]);
        } else {
            self.lens_group.layer().set_hidden(false);
            let full = GlassMaterial::resolve(
                GlassVariant::Slider,
                usize_(kw, kh),
                Appearance::Dark,
                optics,
            );
            let mat = GlassMaterial::interpolated(&GlassMaterial::identity(), &full, lift);
            self.lens_group.set_display_scale(self.scale);
            self.lens_group.set_material(mat);
            self.lens_group.set_shapes([GlassShape::capsule(krect)]);
        }
    }
}

/// Root GPUI view hosted in the transparent DirectComposition overlay window.
struct GlassView {
    scale: f32,
    margin: (f64, f64),
    probing_device: bool,
    below: Rc<StageBelow>,
    // Root layer tree painted in one `uiui_render::paint` call:
    root: Layer,
    panel_root: Layer,
    glass: [GlassGroup; 4],
    rims: [ClearRim; 4],
    ink_layer: Layer,
    hints_root: Layer,
    hint_layer: Layer,
    fading_hints: Vec<FadingHint>,
    live_root: Layer,
    // Active panel state
    menu: Option<Menu>,
    ink_size: (u32, u32),
    ink_bgra: Vec<u8>,
    press: Option<PressLight>,
    last_lit: Option<(usize, f32)>,
    fade: Option<FadeAnim>,
    // Active live control & morph
    live: Option<GpuLiveControl>,
    morph: Option<MorphState>,
    last_morph_rate: f32,
    hwnd: Cell<HWND>,
}

impl GlassView {
    fn new(scale: f32, below: Rc<StageBelow>) -> Self {
        let fine = f64::from(scale);
        let root = Layer::new();
        let panel_root = Layer::new();
        root.add_sublayer(&panel_root);

        let rims = std::array::from_fn(|_| ClearRim::new());
        let glass = std::array::from_fn(|i| {
            let g = GlassGroup::new(fine);
            panel_root.add_sublayer(g.layer());
            panel_root.add_sublayer(rims[i].layer());
            g
        });
        let ink_layer = Layer::new();
        panel_root.add_sublayer(&ink_layer);
        let hints_root = Layer::new();
        panel_root.add_sublayer(&hints_root);
        let hint_layer = Layer::new();
        hint_layer.set_hidden(true);
        hints_root.add_sublayer(&hint_layer);
        let live_root = Layer::new();
        panel_root.add_sublayer(&live_root);

        // One-time tiny 4x4 probe shape so frame 0 triggers `StageBelow::newest(&device)`.
        glass[0].set_shapes([GlassShape::new(rect(0.0, 0.0, 4.0, 4.0), 2.0)]);

        Self {
            scale,
            margin: (f64::from(glass::MARGIN), f64::from(glass::MARGIN)),
            probing_device: true,
            below,
            root,
            panel_root,
            glass,
            rims,
            ink_layer,
            hints_root,
            hint_layer,
            fading_hints: Vec::new(),
            live_root,
            menu: None,
            ink_size: (0, 0),
            ink_bgra: Vec::new(),
            press: None,
            last_lit: None,
            fade: None,
            live: None,
            morph: None,
            last_morph_rate: 0.0,
            hwnd: Cell::new(HWND::default()),
        }
    }

    fn finish_probe(&mut self) {
        self.probing_device = false;
        self.glass[0].set_shapes([]);
    }

    fn apply_panel_glass(&mut self, menu: Menu, press: Option<(usize, f32)>) {
        let optics = self.scale.max(2.0);
        let pieces = glass::pieces_for(menu, optics, press);
        let is_clear = menu.is_panel();
        let (mx, my) = self.margin;
        for (i, (group, rim)) in self.glass.iter().zip(self.rims.iter_mut()).enumerate() {
            group.set_display_scale(f64::from(self.scale));
            if let Some((mat, shapes)) = pieces.get(i) {
                let glass_shapes: Vec<GlassShape> = shapes
                    .iter()
                    .map(|s| {
                        GlassShape::new(
                            rect(
                                mx + f64::from(s.x),
                                my + f64::from(s.y),
                                s.w.into(),
                                s.h.into(),
                            ),
                            s.radius.into(),
                        )
                    })
                    .collect();
                group.set_material(*mat);
                group.set_shapes(glass_shapes.iter().copied());
                if is_clear {
                    rim.set(*mat, &glass_shapes);
                } else {
                    rim.clear();
                }
            } else {
                group.set_shapes([]);
                rim.clear();
            }
        }
    }

    fn set_ink(&mut self, ink: &Pixmap) {
        self.ink_size = (ink.width(), ink.height());
        self.ink_bgra.clear();
        self.ink_bgra.extend_from_slice(ink.data());
        for px in self.ink_bgra.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
        let img = Rc::new(ImageData {
            width: ink.width(),
            height: ink.height(),
            pixels: self.ink_bgra.clone(),
        });
        let s = f64::from(self.scale);
        self.ink_layer.set_frame(rect(
            self.margin.0,
            self.margin.1,
            ink.width() as f64 / s,
            ink.height() as f64 / s,
        ));
        self.ink_layer.set_contents(Contents::Image {
            data: img,
            tint: None,
        });
    }

    fn patch_ink_strip(&mut self, top_px: i32, strip: &Pixmap) {
        let (w, h) = self.ink_size;
        if w == 0 || strip.width() != w || top_px < 0 {
            return;
        }
        let top = top_px as u32;
        if top + strip.height() > h {
            return;
        }
        let row_bytes = w as usize * 4;
        let dst_start = top as usize * row_bytes;
        let dst_end = dst_start + strip.data().len();
        if dst_end > self.ink_bgra.len() {
            return;
        }
        for (dst, src) in self.ink_bgra[dst_start..dst_end]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(strip.data().as_chunks::<4>().0)
        {
            *dst = [src[2], src[1], src[0], src[3]];
        }
        let img = Rc::new(ImageData {
            width: w,
            height: h,
            pixels: self.ink_bgra.clone(),
        });
        self.ink_layer.set_contents(Contents::Image {
            data: img,
            tint: None,
        });
    }

    fn clear_panel_resources(&mut self) {
        self.menu = None;
        self.fade = None;
        self.press = None;
        self.last_lit = None;
        for (g, r) in self.glass.iter().zip(self.rims.iter_mut()) {
            g.set_shapes([]);
            r.clear();
        }
        self.ink_layer.set_contents(Contents::None);
        self.ink_bgra.clear();
        self.ink_bgra.shrink_to_fit();
        self.ink_size = (0, 0);
        self.hint_layer.set_contents(Contents::None);
        self.hint_layer.set_hidden(true);
        for old in self.fading_hints.drain(..) {
            old.layer.remove_from_superlayer();
        }
        if let Some(live) = self.live.take() {
            live.root.remove_from_superlayer();
        }
        if let Some(morph) = self.morph.take() {
            morph.root.remove_from_superlayer();
        }
        self.below.release_texture();
    }

    fn current_opacity(&self) -> f32 {
        self.fade.map_or(1.0, |f| f.value())
    }

    fn is_animating(&self) -> bool {
        self.morph.is_some()
            || self.fade.is_some()
            || self.press.as_ref().is_some_and(PressLight::moving)
            || !self.fading_hints.is_empty()
            || self
                .live
                .as_ref()
                .is_some_and(|l| l.last_tick.is_some() || l.fade.is_some() || l.lowers_at.is_some())
    }

    fn step_animations(&mut self) -> bool {
        let mut needs_next = false;

        // 1. Morph animation
        type MorphDone = (u32, f32, Option<Box<dyn FnOnce(u32, f32)>>);
        let mut morph_finished: Option<MorphDone> = None;
        if let Some(morph) = &mut self.morph {
            if morph.done() {
                let took = morph.start.elapsed().as_secs_f32().max(1e-4);
                let frames = morph.frames;
                let cb = morph.on_done.take();
                morph_finished = Some((frames, took, cb));
            } else {
                morph.frames += 1;
                let p = morph.progress();
                morph.apply(p, self.margin);
                needs_next = true;
            }
        }
        if let Some((frames, took, cb)) = morph_finished {
            if let Some(morph) = self.morph.take() {
                morph.root.remove_from_superlayer();
            }
            self.last_morph_rate = frames as f32 / took;
            self.panel_root.set_hidden(false);
            if let Some(cb) = cb {
                cb(frames, took);
            }
        }

        // 2. Panel open/close fade
        if let Some(fade) = self.fade {
            let v = fade.value();
            self.panel_root.set_opacity(f64::from(v));
            if fade.done() {
                self.fade = None;
                if fade.dismiss_on_done {
                    self.clear_panel_resources();
                    let hwnd = self.hwnd.get();
                    if !hwnd.0.is_null() {
                        unsafe {
                            let _ = ShowWindow(hwnd, SW_HIDE);
                        }
                    }
                }
            } else {
                needs_next = true;
            }
        }

        // 3. Control Center press light
        if let Some(press) = self.press {
            let v = press.value();
            let lit = if v > 0.0 { Some((press.tile, v)) } else { None };
            if lit != self.last_lit {
                self.last_lit = lit;
                if let Some(menu) = self.menu {
                    self.apply_panel_glass(menu, lit);
                }
            }
            if !press.held && v <= 0.0 {
                self.press = None;
            } else if press.moving() {
                needs_next = true;
            }
        }

        // 4. Fading hover hints
        let mut i = 0;
        while i < self.fading_hints.len() {
            let h = &self.fading_hints[i];
            let elapsed = h.start.elapsed();
            if elapsed >= Duration::from_millis(motion::HOVER.millis().into()) {
                let removed = self.fading_hints.swap_remove(i);
                removed.layer.remove_from_superlayer();
            } else {
                let op = motion::HOVER.value(h.from, 0.0, elapsed);
                h.layer.set_opacity(f64::from(op));
                needs_next = true;
                i += 1;
            }
        }

        // 5. Live slider / switch springs
        if let Some(live) = &mut self.live
            && live.advance()
        {
            needs_next = true;
        }

        needs_next
    }
}

impl Render for GlassView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let needs_next = if !self.probing_device {
            self.step_animations()
        } else {
            false
        };
        let root = self.root.clone();
        let below = self.below.clone();
        canvas(
            move |_, win, _| {
                if needs_next {
                    win.request_animation_frame();
                }
            },
            move |bounds, (), win, _| {
                root.set_frame(rect(
                    0.0,
                    0.0,
                    f64::from(f32::from(bounds.size.width)),
                    f64::from(f32::from(bounds.size.height)),
                ));
                // Re-bind thread-local `Below` for this window right before painting so
                // multiple GPUI glass windows (Stage + Spotlight) never clobber each other.
                uiui_render::set_below(Some(below.clone()), win);
                uiui_render::paint(&root, bounds.origin, bounds, win);
            },
        )
        .size_full()
    }
}

type QuitHook = Box<dyn FnOnce(&mut gpui::App)>;

pub(crate) struct ReservedSpotlightWindow {
    pub(crate) window: WindowHandle<crate::spotlight::ui::SpotlightView>,
    pub(crate) hwnd: HWND,
    pub(crate) below: Rc<StageBelow>,
}

/// Handle to the native 480 Hz GPUI glass stage. All methods are safe to call
/// synchronously on the UI thread (including from Win32 `WndProc`).
#[derive(Clone)]
pub struct Stage {
    app: AsyncApp,
    window: WindowHandle<GlassView>,
    hwnd: HWND,
    topmost: bool,
    below: Rc<StageBelow>,
    quit_hooks: Rc<RefCell<Vec<QuitHook>>>,
    reserved_spotlight: Rc<RefCell<Option<ReservedSpotlightWindow>>>,
}

/// Start the GPUI Windows application (`QuitMode::Explicit`, native 480 Hz
/// `IDXGIOutput::WaitForVBlank` pacing), open the transparent overlay stage,
/// capture its single shared `ID3D11Device`, invoke `launch(stage)` on the main
/// UI thread, and run the Win32 message loop until `PostQuitMessage`.
pub fn run<T: 'static>(
    config: StageConfig,
    launch: impl FnOnce(Stage) -> Result<T> + 'static,
) -> Result<()> {
    let launch_err: Rc<RefCell<Option<anyhow::Error>>> = Rc::new(RefCell::new(None));
    let keep_alive: Rc<RefCell<Option<T>>> = Rc::new(RefCell::new(None));
    let stage_hold: Rc<RefCell<Option<Stage>>> = Rc::new(RefCell::new(None));
    let err_slot = launch_err.clone();
    let alive_slot = keep_alive.clone();
    let stage_slot = stage_hold.clone();

    gpui_platform::application()
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            let alive_on_quit = alive_slot.clone();
            let stage_on_quit = stage_slot.clone();
            cx.on_app_quit(move |cx| {
                if let Some(stage) = stage_on_quit.borrow().as_ref() {
                    let hooks: Vec<QuitHook> = stage.quit_hooks.borrow_mut().drain(..).collect();
                    for hook in hooks {
                        hook(cx);
                    }
                }
                drop(alive_on_quit.borrow_mut().take());
                if let Some(stage) = stage_on_quit.borrow_mut().take() {
                    if let Some(spot) = stage.reserved_spotlight.borrow_mut().take() {
                        let _ = spot.window.update(cx, |view, win, cx| {
                            view.close_immediately(win, cx);
                            uiui_render::set_below(None, win);
                        });
                        spot.below.clear_gpu();
                    }
                    let _ = stage.window.update(cx, |view, win, _| {
                        view.clear_panel_resources();
                        uiui_render::set_below(None, win);
                    });
                    stage.below.clear_gpu();
                }
                async {}
            })
            .detach();
            cx.spawn(
                async move |cx: &mut AsyncApp| match init_stage(cx, config).await {
                    Ok(stage) => {
                        *stage_slot.borrow_mut() = Some(stage.clone());
                        match launch(stage) {
                            Ok(state) => {
                                *alive_slot.borrow_mut() = Some(state);
                            }
                            Err(err) => {
                                *err_slot.borrow_mut() = Some(err);
                                let _ = cx.try_update(|cx| cx.quit());
                            }
                        }
                    }
                    Err(err) => {
                        *err_slot.borrow_mut() = Some(err);
                        let _ = cx.try_update(|cx| cx.quit());
                    }
                },
            )
            .detach();
        });

    drop(keep_alive.borrow_mut().take());
    if let Some(stage) = stage_hold.borrow_mut().take() {
        stage.below.clear_gpu();
    }
    if let Some(err) = launch_err.borrow_mut().take() {
        return Err(err);
    }
    Ok(())
}

async fn init_stage(cx: &mut AsyncApp, config: StageConfig) -> Result<Stage> {
    let below = Rc::new(StageBelow::new());
    let title = format!("GlassShell.Stage.{}", std::process::id());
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

    let below_for_win = below.clone();
    let window = cx
        .open_window(options, move |window, cx| {
            uiui_render::set_below(Some(below_for_win.clone()), window);
            cx.new(|_| GlassView::new(config.scale, below_for_win))
        })
        .await
        .context("failed to open GPUI stage window")?;

    let hwnd = unsafe { FindWindowW(None, &HSTRING::from(&title)) }
        .context("failed to locate GPUI stage HWND")?;
    ensure!(!hwnd.0.is_null(), "GPUI stage HWND is null");

    unsafe {
        // Strip GPUI's `WS_CAPTION` / `WS_EX_WINDOWEDGE` so `ClientToScreen(0, 0)`
        // equals the window origin and client rect matches physical overlay size 1:1.
        SetWindowLongPtrW(
            hwnd,
            GWL_STYLE,
            (WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN).0 as isize,
        );
        let mut ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        ex &= !(WS_EX_WINDOWEDGE | WS_EX_DLGMODALFRAME | WS_EX_CLIENTEDGE).0;
        ex |= (WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_LAYERED).0;
        if config.topmost {
            ex |= WS_EX_TOPMOST.0;
        } else {
            ex &= !WS_EX_TOPMOST.0;
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex as isize);
        let z = if config.topmost {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        let _ = SetWindowPos(
            hwnd,
            Some(z),
            -32000,
            -32000,
            16,
            16,
            SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }

    let _ = cx.try_update(|app| {
        let _ = window.update(app, |view, _, _| {
            view.hwnd.set(hwnd);
        });
    });

    // Trigger one tiny 16x16 offscreen paint so `StageBelow::newest(&device)`
    // captures GPUI's shared `ID3D11Device` synchronously before `launch`.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = UpdateWindow(hwnd);
    }
    if below.device().is_none() {
        let _ = cx.try_update(|app| {
            let _ = window.update(app, |_, win, _| {
                let _ = win.render_to_image();
            });
        });
    }
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    let _ = cx.try_update(|app| {
        let _ = window.update(app, |view, _, cx| {
            view.finish_probe();
            cx.notify();
        });
    });

    // Pre-open the hidden 16x16 offscreen Spotlight GPUI `WindowKind::PopUp` on the same
    // shared `ID3D11Device` while inside `async init_stage`, so `Spotlight::open(&stage, ...)`
    // can configure and return a valid HWND synchronously on the UI thread.
    let spot_below = Rc::new(StageBelow::new());
    let spot_title = format!("GlassShell.Spotlight.{}", std::process::id());
    let spot_options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(-32000.0), px(-32000.0)),
            size(px(16.0), px(16.0)),
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some(spot_title.clone().into()),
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
    let spot_below_for_win = spot_below.clone();
    let spot_window = cx
        .open_window(spot_options, move |window, cx| {
            cx.new(|cx| {
                crate::spotlight::ui::SpotlightView::new_unconfigured(
                    config.scale,
                    spot_below_for_win,
                    window,
                    cx,
                )
            })
        })
        .await
        .context("failed to open GPUI Spotlight window")?;
    let spot_hwnd = unsafe { FindWindowW(None, &HSTRING::from(&spot_title)) }
        .context("failed to locate GPUI Spotlight HWND")?;
    ensure!(!spot_hwnd.0.is_null(), "GPUI Spotlight HWND is null");
    unsafe {
        let _ = ShowWindow(spot_hwnd, SW_HIDE);
    }

    Ok(Stage {
        app: cx.clone(),
        window,
        hwnd,
        topmost: config.topmost,
        below,
        quit_hooks: Rc::new(RefCell::new(Vec::new())),
        reserved_spotlight: Rc::new(RefCell::new(Some(ReservedSpotlightWindow {
            window: spot_window,
            hwnd: spot_hwnd,
            below: spot_below,
        }))),
    })
}

impl Stage {
    /// GPUI `AsyncApp` handle for opening sibling transparent windows on the same shared `ID3D11Device`.
    pub(crate) fn app(&self) -> AsyncApp {
        self.app.clone()
    }

    /// Take the pre-opened hidden Spotlight GPUI window handle + HWND once.
    pub(crate) fn take_spotlight_window(&self) -> Option<ReservedSpotlightWindow> {
        self.reserved_spotlight.borrow_mut().take()
    }

    /// Register a teardown hook invoked during `cx.on_app_quit` before COM/D3D11 shutdown.
    pub(crate) fn on_quit(&self, hook: impl FnOnce(&mut gpui::App) + 'static) {
        self.quit_hooks.borrow_mut().push(Box::new(hook));
    }

    /// Click-through GPUI overlay window `HWND` (include in `Backdrop` exclusion list).
    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// GPUI's single shared `ID3D11Device` (pass to `composition::Display::new_with_device`).
    pub fn device(&self) -> Option<ID3D11Device> {
        self.below.device()
    }

    /// Attach an owner `HWND` (e.g. Preview window or Desktop bar/input `HWND`).
    pub fn set_owner(&self, owner: HWND) {
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_HWNDPARENT, owner.0 as isize);
        }
    }

    /// Bind the backdrop source (`BackdropFeed` in Desktop mode, `StaticBackdrop` in Preview).
    pub fn set_backdrop(&self, source: Option<Arc<dyn FrameSource>>) {
        self.below.set_source(source);
    }

    /// Notify GPUI that the backdrop source's generation advanced.
    /// Uses `Window::present_again()` to re-composite on GPU without re-laying out.
    pub fn backdrop_changed(&self) {
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, win, _| {
                if view.menu.is_some() || view.morph.is_some() {
                    win.present_again();
                }
            });
        });
    }

    /// Position and resize the overlay window in screen physical pixels, and set
    /// the panel's logical offset `(margin_x, margin_y)` inside the overlay.
    #[allow(clippy::too_many_arguments)]
    pub fn set_rect(
        &self,
        screen_x: i32,
        screen_y: i32,
        width: i32,
        height: i32,
        margin_x: f32,
        margin_y: f32,
        scale: f32,
    ) -> Result<()> {
        let width = width.max(1);
        let height = height.max(1);
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, _, cx| {
                let changed = view.scale != scale
                    || view.margin != (f64::from(margin_x), f64::from(margin_y));
                view.scale = scale;
                view.margin = (f64::from(margin_x), f64::from(margin_y));
                if changed && let Some(menu) = view.menu {
                    let lit = view.last_lit;
                    view.apply_panel_glass(menu, lit);
                    cx.notify();
                }
            });
        });
        unsafe {
            let z = if self.topmost { HWND_TOPMOST } else { HWND_TOP };
            let flags = if self.topmost {
                SWP_NOACTIVATE
            } else {
                SWP_NOACTIVATE | SWP_NOZORDER
            };
            SetWindowPos(self.hwnd, Some(z), screen_x, screen_y, width, height, flags)?;
        }
        Ok(())
    }

    /// Show and configure the active popup panel (glass shapes, foreground ink, optional fade).
    pub fn show_panel(
        &self,
        menu: Menu,
        ink: &Pixmap,
        fade: Option<(Curve, f32, f32)>,
    ) -> Result<()> {
        // Make the HWND visible BEFORE `win.refresh()` so GPUI sees
        // `IsWindowVisible(hwnd) == true` even when window dimensions are unchanged.
        self.ensure_shown();
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, win, cx| {
                if let Some(morph) = view.morph.take() {
                    morph.root.remove_from_superlayer();
                }
                view.menu = Some(menu);
                view.press = None;
                view.last_lit = None;
                view.apply_panel_glass(menu, None);
                view.set_ink(ink);
                view.panel_root.set_hidden(false);
                if let Some((curve, from, to)) = fade {
                    view.panel_root.set_opacity(f64::from(from));
                    view.fade = Some(FadeAnim {
                        curve,
                        from,
                        to,
                        start: Instant::now(),
                        dismiss_on_done: false,
                    });
                } else {
                    view.fade = None;
                    view.panel_root.set_opacity(1.0);
                }
                cx.notify();
                win.refresh();
            });
        });
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        Ok(())
    }

    /// Update the panel's full foreground ink (e.g. selection or state change).
    pub fn update_ink(&self, ink: &Pixmap) -> Result<()> {
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, _, cx| {
                view.set_ink(ink);
                cx.notify();
            });
        });
        Ok(())
    }

    /// Patch a horizontal strip of foreground ink in display pixels.
    pub fn update_ink_strip(&self, top_px: i32, strip: &Pixmap) -> Result<()> {
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, _, cx| {
                view.patch_ink_strip(top_px, strip);
                cx.notify();
            });
        });
        Ok(())
    }

    /// Update the hover hint layer (Control Center disclosure chevron / thumb).
    pub fn set_hover_hint(&self, hint: Option<(i32, &Pixmap)>, animate: bool) -> Result<()> {
        let animate = animate && motion::enabled();
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, win, cx| {
                if animate && !view.hint_layer.hidden() {
                    let old = Layer::new();
                    old.set_bounds(view.hint_layer.bounds());
                    old.set_position(view.hint_layer.position());
                    old.set_contents(view.hint_layer.contents());
                    old.set_opacity(view.hint_layer.opacity());
                    view.hints_root.add_sublayer(&old);
                    view.fading_hints.push(FadingHint {
                        layer: old,
                        start: Instant::now(),
                        from: view.hint_layer.opacity() as f32,
                    });
                }
                if let Some((top_px, pixmap)) = hint {
                    let s = f64::from(view.scale);
                    view.hint_layer.set_frame(rect(
                        view.margin.0,
                        view.margin.1 + top_px as f64 / s,
                        pixmap.width() as f64 / s,
                        pixmap.height() as f64 / s,
                    ));
                    view.hint_layer.set_contents(Contents::Image {
                        data: pixmap_to_image(pixmap),
                        tint: None,
                    });
                    view.hint_layer.set_opacity(1.0);
                    view.hint_layer.set_hidden(false);
                } else {
                    view.hint_layer.set_contents(Contents::None);
                    view.hint_layer.set_hidden(true);
                }
                cx.notify();
                win.refresh();
            });
        });
        Ok(())
    }

    /// Update Control Center pressed-tile light animation.
    pub fn set_press(&self, tile: Option<usize>) -> Result<()> {
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, win, cx| {
                let now = view.press.map(|l| (l.tile, l.held, l.value()));
                let make = |tile, held, from| PressLight {
                    tile,
                    held,
                    since: Instant::now(),
                    from,
                };
                view.press = match (tile, now) {
                    (Some(t), Some((old, true, _))) if t == old => return,
                    (Some(t), Some((old, _, val))) if t == old => Some(make(t, true, val)),
                    (Some(t), _) => Some(make(t, true, 0.0)),
                    (None, Some((old, true, val))) => Some(make(old, false, val.max(0.7))),
                    _ => return,
                };
                cx.notify();
                win.refresh();
            });
        });
        Ok(())
    }

    /// Mount, update, or remove the live GPU Slider or Switch control.
    pub fn set_live(&self, spec: Option<LiveSpec>) -> Result<()> {
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, win, cx| {
                if let Some(old) = view.live.take() {
                    old.root.remove_from_superlayer();
                }
                if let Some(spec) = spec {
                    let ctrl = GpuLiveControl::new(spec, view.margin, view.scale);
                    view.live_root.add_sublayer(&ctrl.root);
                    view.live = Some(ctrl);
                }
                cx.notify();
                win.refresh();
            });
        });
        Ok(())
    }

    pub fn live_press(&self, x: f32) -> Result<()> {
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, win, cx| {
                if let Some(live) = &mut view.live {
                    live.press(x);
                    cx.notify();
                    win.refresh();
                }
            });
        });
        Ok(())
    }

    pub fn live_drag(&self, x: f32) -> Result<()> {
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, win, cx| {
                if let Some(live) = &mut view.live {
                    live.drag(x);
                    cx.notify();
                    win.refresh();
                }
            });
        });
        Ok(())
    }

    pub fn live_release(&self) -> Result<()> {
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, win, cx| {
                if let Some(live) = &mut view.live {
                    live.release();
                    cx.notify();
                    win.refresh();
                }
            });
        });
        Ok(())
    }

    pub fn live_is_on(&self) -> bool {
        self.app
            .try_update(|app| {
                self.window
                    .update(app, |view, _, _| {
                        view.live.as_ref().is_some_and(GpuLiveControl::is_on)
                    })
                    .unwrap_or(false)
            })
            .unwrap_or(false)
    }

    pub fn live_set_value(&self, value: live::Value, animate: bool) -> Result<()> {
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, win, cx| {
                if let Some(live) = &mut view.live {
                    live.set_value(value, animate);
                    cx.notify();
                    if animate {
                        win.refresh();
                    }
                }
            });
        });
        Ok(())
    }

    /// Start an expanding or collapsing Control Center tile morph at full display refresh rate.
    pub fn start_morph(&self, spec: MorphSpec) -> Result<()> {
        self.ensure_shown();
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, win, cx| {
                if let Some(old) = view.morph.take() {
                    old.root.remove_from_superlayer();
                }
                let mut morph = MorphState::new(spec, view.scale, view.margin);
                morph.apply(morph.from, view.margin);
                view.root.add_sublayer(&morph.root);
                view.panel_root.set_hidden(true);
                view.morph = Some(morph);
                cx.notify();
                win.refresh();
            });
        });
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        Ok(())
    }

    /// Current morph module & progress `(0..1)` if a morph is in flight.
    pub fn morph_progress(&self) -> Option<(Widget, f32)> {
        self.app
            .try_update(|app| {
                self.window
                    .update(app, |view, _, _| {
                        view.morph.as_ref().map(|m| (m.module, m.progress()))
                    })
                    .ok()
                    .flatten()
            })
            .ok()
            .flatten()
    }

    /// Cancel any in-flight morph and reveal the underlying panel.
    #[allow(dead_code)]
    pub fn cancel_morph(&self) -> Result<()> {
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, _, cx| {
                if let Some(old) = view.morph.take() {
                    old.root.remove_from_superlayer();
                }
                view.panel_root.set_hidden(false);
                cx.notify();
            });
        });
        Ok(())
    }

    /// Fade out the currently displayed panel and hide the overlay once finished,
    /// releasing transient ink/backdrop GPU resources.
    pub fn dismiss(&self, fade: Option<(Curve, f32)>) -> Result<()> {
        let Some((curve, from)) = fade else {
            return self.hide();
        };
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, win, cx| {
                if let Some(old) = view.morph.take() {
                    old.root.remove_from_superlayer();
                }
                view.panel_root.set_hidden(false);
                view.fade = Some(FadeAnim {
                    curve,
                    from,
                    to: 0.0,
                    start: Instant::now(),
                    dismiss_on_done: true,
                });
                cx.notify();
                win.refresh();
            });
        });
        Ok(())
    }

    /// Immediately hide the overlay and free transient ink & backdrop GPU textures.
    pub fn hide(&self) -> Result<()> {
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, _, cx| {
                view.clear_panel_resources();
                cx.notify();
            });
        });
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        Ok(())
    }

    /// Current opacity `(0..1)` of the active panel.
    pub fn opacity(&self) -> f32 {
        self.app
            .try_update(|app| {
                self.window
                    .update(app, |view, _, _| view.current_opacity())
                    .unwrap_or(1.0)
            })
            .unwrap_or(1.0)
    }

    /// Whether any fade, morph, press-light, hint, or live control spring is active.
    pub fn is_animating(&self) -> bool {
        self.app
            .try_update(|app| {
                self.window
                    .update(app, |view, _, _| view.is_animating())
                    .unwrap_or(false)
            })
            .unwrap_or(false)
    }

    /// Frames per second of the most recently completed morph.
    pub fn last_morph_rate(&self) -> f32 {
        self.app
            .try_update(|app| {
                self.window
                    .update(app, |view, _, _| view.last_morph_rate)
                    .unwrap_or(0.0)
            })
            .unwrap_or(0.0)
    }

    fn ensure_shown(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            if self.topmost {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn morph_endpoints_have_zero_pixel_shift_on_expand_and_collapse() {
        use crate::menu::{CONTROL_GAP, Layout, Panel, State};
        for scale in [1.0f32, 1.25, 1.5, 2.0] {
            let width = (1920.0 * scale / 1.5).round() as i32;
            let px = |v: f32| (v * scale).round() as i32;
            let pad = (glass::MARGIN * scale).round() as i32;
            let x0 = width - px(320.) - pad;
            let state = State {
                open: Some(Menu::Control),
                ..Default::default()
            };
            let y0 = px(state.bar()) - pad;
            let center = Panel {
                x: width as f32 / scale - CONTROL_GAP - Menu::Control.width(),
                y: state.bar() + CONTROL_GAP,
                menu: Menu::Control,
            };
            let margin_of =
                |p: Panel| ((px(p.x) - x0) as f32 / scale, (px(p.y) - y0) as f32 / scale);
            let margin_center = margin_of(center);

            for menu in [
                Menu::Network,
                Menu::DisplayDetail,
                Menu::Bluetooth(3),
                Menu::Sharing,
                Menu::Sound(2),
            ] {
                let mut open_state = state.clone();
                open_state.open = Some(menu);
                open_state.controls.from_center = true;
                let panel = Layout::new(&open_state, width as f32 / scale)
                    .panel
                    .unwrap();
                let margin_panel = margin_of(panel);
                let tile = crate::controls::TILES[0];

                for opening in [true, false] {
                    let anchor = if opening { panel } else { center };
                    let margin = margin_of(anchor);
                    let offset = |target: Panel| {
                        (
                            (px(target.x) - px(anchor.x)) as f32 / scale,
                            (px(target.y) - px(anchor.y)) as f32 / scale,
                        )
                    };
                    let center_offset = offset(center);
                    let panel_offset = offset(panel);
                    let tile_pos = (tile.x + center_offset.0, tile.y + center_offset.1);

                    // p = 0.0 must match resting Control Center exactly.
                    let at_0 = (margin.0 + tile_pos.0, margin.1 + tile_pos.1);
                    assert!(
                        ((at_0.0 - (margin_center.0 + tile.x)) * scale).abs() < 1e-3
                            && ((at_0.1 - (margin_center.1 + tile.y)) * scale).abs() < 1e-3,
                        "shift at p=0 (scale={scale}, menu={menu:?}, opening={opening})"
                    );
                    let others_0 = (margin.0 + center_offset.0, margin.1 + center_offset.1);
                    assert!(
                        ((others_0.0 - margin_center.0) * scale).abs() < 1e-3
                            && ((others_0.1 - margin_center.1) * scale).abs() < 1e-3,
                        "other_shapes shift (scale={scale}, menu={menu:?}, opening={opening})"
                    );
                    // p = 1.0 must match resting detail panel exactly.
                    let at_1 = (margin.0 + panel_offset.0, margin.1 + panel_offset.1);
                    assert!(
                        ((at_1.0 - margin_panel.0) * scale).abs() < 1e-3
                            && ((at_1.1 - margin_panel.1) * scale).abs() < 1e-3,
                        "shift at p=1 (scale={scale}, menu={menu:?}, opening={opening})"
                    );
                }
            }
        }
    }

    #[test]
    #[ignore = "requires a Windows D3D11 renderer"]
    fn clear_rim_matches_macos_peak_and_preserves_interior_and_sides() -> Result<()> {
        struct RimScene {
            base: Layer,
        }
        impl Render for RimScene {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let base = self.base.clone();
                canvas(
                    |_, _, _| {},
                    move |bounds, (), win, _| uiui_render::paint(&base, bounds.origin, bounds, win),
                )
                .size_full()
            }
        }

        let mut cx = gpui::TestAppContext::builder()
            .with_text_system(gpui_platform::current_text_system())
            .with_renderer_factory(gpui_platform::current_headless_renderer)
            .build();

        for scale in [1.25f32, 2.0] {
            let w_pt = 400.0f32;
            let h_pt = 560.0f32;
            let w_px = (w_pt * scale).round() as u32;
            let h_px = (h_pt * scale).round() as u32;
            let margin = 40.0f64;

            let base = Layer::new();
            base.set_frame(rect(
                0.0,
                0.0,
                w_px as f64 / scale as f64,
                h_px as f64 / scale as f64,
            ));
            let optics = scale.max(2.0);
            let pieces = glass::pieces_for(Menu::Control, optics, None);
            let mut groups = Vec::new();
            let mut rims = Vec::new();
            for (mat, shapes) in &pieces {
                let group = GlassGroup::new(f64::from(scale));
                let mut rim = ClearRim::new();
                let glass_shapes: Vec<GlassShape> = shapes
                    .iter()
                    .map(|s| {
                        GlassShape::new(
                            rect(
                                margin + f64::from(s.x),
                                margin + f64::from(s.y),
                                s.w.into(),
                                s.h.into(),
                            ),
                            s.radius.into(),
                        )
                    })
                    .collect();
                group.set_material(*mat);
                group.set_shapes(glass_shapes.iter().copied());
                rim.set(*mat, &glass_shapes);
                base.add_sublayer(group.layer());
                base.add_sublayer(rim.layer());
                groups.push(group);
                rims.push(rim);
            }
            let _keep = (groups, rims);

            let win = cx.open_headless_window(
                size(px(w_px as f32 / scale), px(h_px as f32 / scale)),
                |_, app| app.new(|_| RimScene { base: base.clone() }),
            )?;
            cx.platform()
                .window(win.into())
                .unwrap()
                .simulate_scale_factor_change(scale);
            cx.run_until_parked();

            for (label, bg) in [
                ("indigo", [26u8, 15, 155]),
                ("midgray", [110u8, 110, 110]),
                ("dark", [36u8, 36, 36]),
            ] {
                let bgra = [bg[2], bg[1], bg[0], 255].repeat((w_px * h_px) as usize);
                win.update(&mut cx, |scene, _, cx| {
                    scene.base.set_contents(Contents::Image {
                        data: Rc::new(ImageData {
                            width: w_px,
                            height: h_px,
                            pixels: bgra,
                        }),
                        tint: None,
                    });
                    cx.notify();
                })?;
                cx.run_until_parked();
                let shot = glass::shoot(&mut cx, win.into(), w_px, h_px)?;
                let at = |x_pt: f32, y_pt: f32| {
                    let p = shot
                        .pixel(
                            ((margin as f32 + x_pt) * scale).round() as u32,
                            ((margin as f32 + y_pt) * scale).round() as u32,
                        )
                        .unwrap();
                    [p.red(), p.green(), p.blue()]
                };
                // Tile 0 (Wi-Fi): x=0..140, y=0..64. Sample top/bottom rim peaks, interior face, and Display left edge.
                let x_mid = ((margin as f32 + 70.0) * scale).round() as u32;
                let y_top = (margin as f32 * scale).round() as u32;
                let y_bot = ((margin as f32 + 64.0) * scale).round() as u32;
                let top_profile: Vec<[u8; 3]> = (-1i32..6)
                    .map(|dy| {
                        let p = shot.pixel(x_mid, (y_top as i32 + dy) as u32).unwrap();
                        [p.red(), p.green(), p.blue()]
                    })
                    .collect();
                let bot_peak = (-3i32..3)
                    .map(|dy| {
                        let p = shot.pixel(x_mid, (y_bot as i32 + dy) as u32).unwrap();
                        [p.red(), p.green(), p.blue()]
                    })
                    .max_by_key(|rgb| rgb[0] as u16 + rgb[1] as u16 + rgb[2] as u16)
                    .unwrap();
                let face = at(116.0, 31.0);
                let left_peak = (0..3).map(|x| at(x as f32, 330.0)[0]).max().unwrap();
                println!(
                    "scale={scale} {label:7} | face={face:?} | left_red={left_peak} | bot_peak={bot_peak:?} | top(-1..+5)={top_profile:?}"
                );
                if label == "indigo" {
                    assert!(
                        face.into_iter()
                            .zip([51, 36, 203])
                            .all(|(c, r)| c.abs_diff(r) <= 5),
                        "interior face shifted: {face:?}"
                    );
                    assert!(
                        left_peak < 90,
                        "left edge red too high over plain indigo: {left_peak}"
                    );
                    let top_r = top_profile.iter().map(|c| c[0]).max().unwrap();
                    assert!(top_r >= 145, "top rim over indigo too dim: {top_r}");
                }
                if label == "midgray" {
                    let top_r = top_profile.iter().map(|c| c[0]).max().unwrap();
                    assert!(
                        (190..=240).contains(&top_r),
                        "top rim over midgray out of target range: {top_r}"
                    );
                }
            }
        }
        Ok(())
    }
}
