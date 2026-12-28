//! An ordinary DesktopWindowTarget. Windows owns and refreshes the backdrop.
//! Only our glyphs, controls and material highlights are uploaded by the app.
use std::cell::RefCell;
use std::collections::HashMap;
use tiny_skia::Pixmap;
use windows::Foundation::{IPropertyValue, PropertyValue, Size};
use windows::Graphics::{DirectX::*, Effects::*};
use windows::UI::Composition::{Desktop::DesktopWindowTarget, *};
use windows::Win32::{
    Foundation::{E_BOUNDS, E_INVALIDARG, HMODULE, HWND, POINT, RECT},
    Graphics::{
        Direct2D::{CLSID_D2D1ArithmeticComposite, CLSID_D2D1ColorMatrix, CLSID_D2D1GaussianBlur},
        Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
        Direct3D11::*,
    },
    System::WinRT::{Composition::*, Graphics::Direct2D::*},
};
use windows::core::*;
use windows_numerics::{Vector2, Vector3};

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct Filter {
    id: GUID,
    properties: Vec<IPropertyValue>,
    sources: Vec<IGraphicsEffectSource>,
}
impl IGraphicsEffectSource_Impl for Filter_Impl {}
impl IGraphicsEffect_Impl for Filter_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(HSTRING::new())
    }
    fn SetName(&self, _: &HSTRING) -> Result<()> {
        Err(E_INVALIDARG.into())
    }
}
impl IGraphicsEffectD2D1Interop_Impl for Filter_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(self.id)
    }
    fn GetNamedPropertyMapping(
        &self,
        _: &PCWSTR,
        _: *mut u32,
        _: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        Err(E_INVALIDARG.into())
    }
    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(self.properties.len() as u32)
    }
    fn GetProperty(&self, i: u32) -> Result<IPropertyValue> {
        self.properties
            .get(i as usize)
            .cloned()
            .ok_or_else(|| E_BOUNDS.into())
    }
    fn GetSourceCount(&self) -> Result<u32> {
        Ok(self.sources.len() as u32)
    }
    fn GetSource(&self, i: u32) -> Result<IGraphicsEffectSource> {
        self.sources
            .get(i as usize)
            .cloned()
            .ok_or_else(|| E_BOUNDS.into())
    }
}
fn blurred(name: &HSTRING, sigma: f32) -> Result<IGraphicsEffectSource> {
    let source = CompositionEffectSourceParameter::Create(name)?.cast()?;
    // Standard deviation, balanced optimization, hard (clamped) border.
    Ok(Filter {
        id: CLSID_D2D1GaussianBlur,
        sources: vec![source],
        properties: vec![
            PropertyValue::CreateSingle(sigma)?.cast()?,
            PropertyValue::CreateUInt32(1)?.cast()?,
            PropertyValue::CreateUInt32(1)?.cast()?,
        ],
    }
    .into())
}

fn matrix(input: IGraphicsEffectSource, rows: [f32; 20]) -> Result<IGraphicsEffect> {
    Ok(Filter {
        id: CLSID_D2D1ColorMatrix,
        sources: vec![input],
        properties: vec![
            PropertyValue::CreateSingleArray(&rows)?.cast()?,
            PropertyValue::CreateUInt32(1)?.cast()?,
            PropertyValue::CreateBoolean(true)?.cast()?,
        ],
    }
    .into())
}

fn glass_effect(glass: &Glass) -> Result<IGraphicsEffect> {
    let mut color = blurred(h!("Backdrop"), glass.sigma)?;
    // GPUI-Glass scales RGB by 1 - luminance * (1 - max_luminance).
    // A second source keeps this an effect tree. Neither input leaves the compositor.
    const REC709: [f32; 3] = [0.2126, 0.7152, 0.0722];
    if glass.compression > 0. {
        let [r, g, b] = REC709.map(|v| -v * glass.compression);
        #[rustfmt::skip]
        let gain=matrix(blurred(h!("Gain"),glass.sigma)?,[
            r,r,r,0., g,g,g,0., b,b,b,0., 0.,0.,0.,1., 1.,1.,1.,0.
        ])?;
        color = Filter {
            id: CLSID_D2D1ArithmeticComposite,
            sources: vec![color, gain.cast()?],
            properties: vec![
                PropertyValue::CreateSingleArray(&[1., 0., 0., 0.])?.cast()?,
                PropertyValue::CreateBoolean(false)?.cast()?,
            ],
        }
        .into();
    }
    let (s, k) = (glass.saturation, glass.black);
    let [r, g, b] = REC709.map(|v| v * (glass.white - k - s));
    #[rustfmt::skip]
    let rows = [
        r+s,r,r,0., g,g+s,g,0., b,b,b+s,0., 0.,0.,0.,1., k,k,k,0.
    ];
    matrix(color, rows)
}

fn bar_effect(scale: f32) -> Result<IGraphicsEffect> {
    let [r, g, b] = [0.2126, 0.7152, 0.0722].map(|v| -10. * v);
    #[rustfmt::skip]
    let rows = [
        r,r,r,0.,g,g,g,0.,b,b,b,0.,0.,0.,0.,1.,6.15,6.15,6.15,0.
    ];
    matrix(blurred(h!("Paper"), 12. * scale)?, rows)
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
struct GlassKey([u32; 5]);
impl From<&Glass> for GlassKey {
    fn from(g: &Glass) -> Self {
        Self([
            g.compression.to_bits(),
            g.white.to_bits(),
            g.black.to_bits(),
            g.sigma.to_bits(),
            g.saturation.to_bits(),
        ])
    }
}

pub struct Display {
    compositor: Compositor,
    root: ContainerVisual,
    _target: DesktopWindowTarget,
    graphics: CompositionGraphicsDevice,
    context: ID3D11DeviceContext,
    glass_effects: RefCell<HashMap<GlassKey, CompositionEffectFactory>>,
    bar_effects: RefCell<HashMap<u32, CompositionEffectFactory>>,
}

impl Display {
    pub fn new(hwnd: HWND) -> Result<Self> {
        let create = |driver| {
            let mut dev = None;
            unsafe {
                D3D11CreateDevice(
                    None,
                    driver,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut dev),
                    None,
                    None,
                )?
            };
            Ok::<_, Error>(dev.unwrap())
        };
        let device = create(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| create(D3D_DRIVER_TYPE_WARP))?;
        Self::new_with_device(hwnd, device)
    }

    pub fn new_with_device(hwnd: HWND, device: ID3D11Device) -> Result<Self> {
        let compositor = Compositor::new()?;
        let target = unsafe {
            compositor
                .cast::<ICompositorDesktopInterop>()?
                .CreateDesktopWindowTarget(hwnd, true)?
        };
        let root = compositor.CreateContainerVisual()?;
        target.SetRoot(&root)?;
        let context = unsafe { device.GetImmediateContext()? };
        let graphics = unsafe {
            compositor
                .cast::<ICompositorInterop>()?
                .CreateGraphicsDevice(&device)?
        };
        Ok(Self {
            compositor,
            root,
            _target: target,
            graphics,
            context,
            glass_effects: RefCell::new(HashMap::new()),
            bar_effects: RefCell::new(HashMap::new()),
        })
    }

    fn glass_brush(&self, glass: &Glass) -> Result<CompositionEffectBrush> {
        let key = GlassKey::from(glass);
        let cached = self.glass_effects.borrow().get(&key).cloned();
        let factory = match cached {
            Some(factory) => factory,
            None => {
                let effect = glass_effect(glass)?;
                let compiled = self.compositor.CreateEffectFactory(&effect)?;
                self.glass_effects
                    .borrow_mut()
                    .insert(key, compiled.clone());
                compiled
            }
        };
        let brush = factory.CreateBrush()?;
        let backdrop = self.compositor.CreateBackdropBrush()?;
        brush.SetSourceParameter(h!("Backdrop"), &backdrop)?;
        if glass.compression > 0. {
            brush.SetSourceParameter(h!("Gain"), &backdrop)?;
        }
        Ok(brush)
    }

    /// Choose light or dark ink over the neighborhood of each label. The background
    /// is only a shader input, so uncovered pixels stay transparent.
    fn bar_brush(
        &self,
        mask: &CompositionSurfaceBrush,
        scale: f32,
    ) -> Result<CompositionMaskBrush> {
        let key = scale.to_bits();
        let cached = self.bar_effects.borrow().get(&key).cloned();
        let factory = match cached {
            Some(factory) => factory,
            None => {
                let effect = bar_effect(scale)?;
                let compiled = self.compositor.CreateEffectFactory(&effect)?;
                self.bar_effects.borrow_mut().insert(key, compiled.clone());
                compiled
            }
        };
        let ink = factory.CreateBrush()?;
        ink.SetSourceParameter(h!("Paper"), &self.compositor.CreateBackdropBrush()?)?;
        let brush = self.compositor.CreateMaskBrush()?;
        brush.SetMask(mask)?;
        brush.SetSource(&ink)?;
        Ok(brush)
    }
    pub fn size(&self, w: i32, h: i32) -> Result<()> {
        self.root.SetSize(Vector2 {
            X: w as f32,
            Y: h as f32,
        })
    }
    pub fn bar(&self, image: &Pixmap, scale: f32) -> Result<Layer> {
        self.draw(0, 0, image, None, Some(scale))
    }
    pub fn layer(&self, x: i32, y: i32, image: &Pixmap, glass: Option<Glass>) -> Result<Layer> {
        self.draw(x, y, image, glass, None)
    }
    fn draw(
        &self,
        x: i32,
        y: i32,
        image: &Pixmap,
        glass: Option<Glass>,
        ink_scale: Option<f32>,
    ) -> Result<Layer> {
        let c = &self.compositor;
        let size = Vector2 {
            X: image.width() as f32,
            Y: image.height() as f32,
        };
        let container = c.CreateContainerVisual()?;
        container.SetOffset(Vector3 {
            X: x as f32,
            Y: y as f32,
            Z: 0.,
        })?;
        container.SetSize(size)?;
        let surface = self.graphics.CreateDrawingSurface(
            Size {
                Width: size.X,
                Height: size.Y,
            },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )?;
        let sprite = c.CreateSpriteVisual()?;
        sprite.SetSize(size)?;
        let pixels = c.CreateSurfaceBrushWithSurface(&surface)?;
        pixels.SetStretch(CompositionStretch::None)?;
        if let Some(scale) = ink_scale {
            sprite.SetBrush(&self.bar_brush(&pixels, scale)?)?;
        } else if let Some(glass) = glass {
            let masked = c.CreateMaskBrush()?;
            masked.SetSource(&self.glass_brush(&glass)?)?;
            masked.SetMask(&pixels)?;
            sprite.SetBrush(&masked)?;
        } else {
            sprite.SetBrush(&pixels)?;
        }
        container.Children()?.InsertAtTop(&sprite)?;
        let layer = Layer {
            root: self.root.clone(),
            container,
            surface,
            context: self.context.clone(),
            scratch: RefCell::new(Vec::new()),
        };
        layer.update(image)?;
        self.root.Children()?.InsertAtTop(&layer.container)?;
        Ok(layer)
    }
}
pub struct Glass {
    pub compression: f32,
    pub white: f32,
    pub black: f32,
    pub sigma: f32,
    pub saturation: f32,
}
pub struct Layer {
    root: ContainerVisual,
    container: ContainerVisual,
    surface: CompositionDrawingSurface,
    context: ID3D11DeviceContext,
    scratch: RefCell<Vec<u8>>,
}
impl Layer {
    #[allow(dead_code)]
    pub fn fade(&self, curve: crate::motion::Curve, from: f32, to: f32) -> Result<()> {
        let animation = curve.animation(&self.container.Compositor()?, from, to)?;
        self.container.StartAnimation(h!("Opacity"), &animation)
    }

    #[allow(dead_code)]
    pub fn set_opacity(&self, value: f32) -> Result<()> {
        self.container.StopAnimation(h!("Opacity"))?;
        self.container.SetOpacity(value)
    }

    #[allow(dead_code)]
    pub fn origin(&self) -> Result<(i32, i32)> {
        let pos = self.container.Offset()?;
        Ok((pos.X as i32, pos.Y as i32))
    }

    pub fn update(&self, image: &Pixmap) -> Result<()> {
        self.upload(image, None)
    }
    #[allow(dead_code)]
    pub fn update_strip(&self, top: i32, image: &Pixmap) -> Result<()> {
        let rect = RECT {
            left: 0,
            top,
            right: image.width() as i32,
            bottom: top + image.height() as i32,
        };
        self.upload(image, Some(rect))
    }
    fn upload(&self, image: &Pixmap, rect: Option<RECT>) -> Result<()> {
        let size = self.surface.Size()?;
        if image.width() != size.Width as u32
            || match rect {
                Some(r) => r.top < 0 || r.bottom > size.Height as i32,
                None => image.height() != size.Height as u32,
            }
        {
            return Err(E_INVALIDARG.into());
        }
        let src = image.data();
        let mut scratch = self.scratch.borrow_mut();
        if scratch.len() < src.len() {
            scratch.resize(src.len(), 0);
        }
        let dst = &mut scratch[..src.len()];
        for (dst_px, src_px) in dst
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(src.as_chunks::<4>().0)
        {
            *dst_px = [src_px[2], src_px[1], src_px[0], src_px[3]];
        }
        let surface: ICompositionDrawingSurfaceInterop = self.surface.cast()?;
        let mut offset = POINT::default();
        // BeginDraw can return a tile in a shared texture. Only touch the requested rectangle.
        unsafe {
            let texture: ID3D11Texture2D =
                surface.BeginDraw(rect.as_ref().map(std::ptr::from_ref), &mut offset)?;
            let (x, y) = (offset.x as u32, offset.y as u32);
            let area = D3D11_BOX {
                left: x,
                top: y,
                front: 0,
                right: x + image.width(),
                bottom: y + image.height(),
                back: 1,
            };
            self.context.UpdateSubresource(
                &texture,
                0,
                Some(&area),
                dst.as_ptr().cast(),
                image.width() * 4,
                0,
            );
            surface.EndDraw()
        }
    }
}
impl Drop for Layer {
    fn drop(&mut self) {
        if let Ok(children) = self.root.Children() {
            let _ = children.Remove(&self.container);
        }
    }
}
