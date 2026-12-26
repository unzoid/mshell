//! An ordinary DesktopWindowTarget. Windows owns and refreshes the backdrop.
//! Only our glyphs, controls and material highlights are uploaded by the app.
use tiny_skia::Pixmap;
use windows::Foundation::{IPropertyValue, PropertyValue, Size};
use windows::Graphics::{DirectX::*, Effects::*};
use windows::UI::Composition::{Desktop::DesktopWindowTarget, *};
use windows::Win32::{
    Foundation::{E_BOUNDS, E_INVALIDARG, HMODULE, HWND, POINT},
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

fn brush(c: &Compositor, glass: &Glass) -> Result<CompositionEffectBrush> {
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
    let effect=matrix(color,[
        r+s,r,r,0., g,g+s,g,0., b,b,b+s,0., 0.,0.,0.,1., k,k,k,0.
    ])?;
    let brush = c.CreateEffectFactory(&effect)?.CreateBrush()?;
    brush.SetSourceParameter(h!("Backdrop"), &c.CreateBackdropBrush()?)?;
    if glass.compression > 0. {
        brush.SetSourceParameter(h!("Gain"), &c.CreateBackdropBrush()?)?;
    }
    Ok(brush)
}

/// Choose light or dark ink over the neighborhood of each label. The background
/// is only a shader input, so uncovered pixels stay transparent.
fn bar_brush(
    c: &Compositor,
    mask: &CompositionSurfaceBrush,
    scale: f32,
) -> Result<CompositionMaskBrush> {
    let [r, g, b] = [0.2126, 0.7152, 0.0722].map(|v| -10. * v);
    #[rustfmt::skip]
    let effect=matrix(blurred(h!("Paper"),12.*scale)?,[
        r,r,r,0.,g,g,g,0.,b,b,b,0.,0.,0.,0.,1.,6.15,6.15,6.15,0.
    ])?;
    let ink = c.CreateEffectFactory(&effect)?.CreateBrush()?;
    ink.SetSourceParameter(h!("Paper"), &c.CreateBackdropBrush()?)?;
    let brush = c.CreateMaskBrush()?;
    brush.SetMask(mask)?;
    brush.SetSource(&ink)?;
    Ok(brush)
}

pub struct Display {
    compositor: Compositor,
    root: ContainerVisual,
    _target: DesktopWindowTarget,
    graphics: CompositionGraphicsDevice,
    context: ID3D11DeviceContext,
}

impl Display {
    pub fn new(hwnd: HWND) -> Result<Self> {
        let compositor = Compositor::new()?;
        let target = unsafe {
            compositor
                .cast::<ICompositorDesktopInterop>()?
                .CreateDesktopWindowTarget(hwnd, true)?
        };
        let root = compositor.CreateContainerVisual()?;
        target.SetRoot(&root)?;
        let create = |driver| {
            let (mut dev, mut ctx) = (None, None);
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
                    Some(&mut ctx),
                )?
            };
            Ok::<_, Error>((dev.unwrap(), ctx.unwrap()))
        };
        let (device, context) =
            create(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| create(D3D_DRIVER_TYPE_WARP))?;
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
        })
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
        if let Some(glass) = glass {
            let effect = c.CreateSpriteVisual()?;
            effect.SetSize(size)?;
            effect.SetBrush(&brush(c, &glass)?)?;
            if glass.radius > 0. {
                let shape = c.CreateRoundedRectangleGeometry()?;
                shape.SetSize(size)?;
                shape.SetCornerRadius(Vector2 {
                    X: glass.radius,
                    Y: glass.radius,
                })?;
                effect.SetClip(&c.CreateGeometricClipWithGeometry(&shape)?)?;
            }
            container.Children()?.InsertAtTop(&effect)?;
        }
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
        let brush = c.CreateSurfaceBrushWithSurface(&surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        if let Some(scale) = ink_scale {
            sprite.SetBrush(&bar_brush(c, &brush, scale)?)?;
        } else {
            sprite.SetBrush(&brush)?;
        }
        container.Children()?.InsertAtTop(&sprite)?;
        let layer = Layer {
            root: self.root.clone(),
            container,
            surface,
            context: self.context.clone(),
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
    pub radius: f32,
}
pub struct Layer {
    root: ContainerVisual,
    container: ContainerVisual,
    surface: CompositionDrawingSurface,
    context: ID3D11DeviceContext,
}
impl Layer {
    pub fn update(&self, image: &Pixmap) -> Result<()> {
        let size = self.surface.Size()?;
        if (image.width(), image.height()) != (size.Width as u32, size.Height as u32) {
            return Err(E_INVALIDARG.into());
        }
        let mut data = image.data().to_vec();
        for px in data.as_chunks_mut::<4>().0 {
            px.swap(0, 2)
        }
        let surface: ICompositionDrawingSurfaceInterop = self.surface.cast()?;
        let mut offset = POINT::default();
        // BeginDraw can return a tile in a shared texture. Only touch the requested rectangle.
        unsafe {
            let texture: ID3D11Texture2D = surface.BeginDraw(None, &mut offset)?;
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
                data.as_ptr().cast(),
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
