//! Bends the picture of a window with the graphics card.
use crate::warp::Shape;
use anyhow::{Context, Result};
use windows::{
    Graphics::DirectX::Direct3D11::IDirect3DDevice,
    Win32::{
        Foundation::{HMODULE, RECT},
        Graphics::{
            Direct3D::{Fxc::D3DCompile, *},
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
        System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice,
    },
    core::{Interface, PCSTR, s},
};

const SHADER: &str = include_str!("genie.hlsl");
const FORMAT: DXGI_FORMAT = DXGI_FORMAT_B8G8R8A8_UNORM;
const ONE: DXGI_SAMPLE_DESC = DXGI_SAMPLE_DESC {
    Count: 1,
    Quality: 0,
};

#[repr(C)]
struct Frame {
    shape: Shape,
    opacity: f32,
    rest: [f32; 2],
}

pub struct Painter {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    pub winrt: IDirect3DDevice,
    factory: IDXGIFactory2,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    frame: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    cut: ID3D11RasterizerState,
}

fn compile(name: PCSTR, kind: PCSTR) -> Result<ID3DBlob> {
    let (mut code, mut wrong) = (None, None);
    let done = unsafe {
        D3DCompile(
            SHADER.as_ptr().cast(),
            SHADER.len(),
            None,
            None,
            None,
            name,
            kind,
            0,
            0,
            &mut code,
            Some(&mut wrong),
        )
    };
    done.with_context(|| {
        wrong.map_or_else(String::new, |own| {
            String::from_utf8_lossy(bytes(&own)).into_owned()
        })
    })?;
    code.context("no shader")
}

fn bytes(own: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(own.GetBufferPointer().cast(), own.GetBufferSize()) }
}

impl Painter {
    pub fn new() -> Result<Self> {
        unsafe {
            let (mut device, mut context) = (None, None);
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device = device.context("no device")?;
            let context = context.context("no context")?;
            // Windows captures into our textures from a thread of its own.
            let _ = context
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true);
            let dxgi: IDXGIDevice = device.cast()?;
            let _ = dxgi.SetGPUThreadPriority(5);
            let winrt = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?;
            let factory = dxgi.GetAdapter()?.GetParent()?;
            let (mut vertex, mut pixel) = (None, None);
            let code = compile(s!("vs"), s!("vs_5_0"))?;
            device.CreateVertexShader(bytes(&code), None, Some(&mut vertex))?;
            let code = compile(s!("ps"), s!("ps_5_0"))?;
            device.CreatePixelShader(bytes(&code), None, Some(&mut pixel))?;
            let (mut frame, mut sampler, mut cut) = (None, None, None);
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: size_of::<Frame>() as u32,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut frame),
            )?;
            device.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_ANISOTROPIC,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    MaxAnisotropy: 8,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                },
                Some(&mut sampler),
            )?;
            device.CreateRasterizerState(
                &D3D11_RASTERIZER_DESC {
                    FillMode: D3D11_FILL_SOLID,
                    CullMode: D3D11_CULL_NONE,
                    ScissorEnable: true.into(),
                    ..Default::default()
                },
                Some(&mut cut),
            )?;
            Ok(Self {
                device,
                context,
                winrt,
                factory,
                vertex: vertex.context("no shader")?,
                pixel: pixel.context("no shader")?,
                frame: frame.context("no buffer")?,
                sampler: sampler.context("no sampler")?,
                cut: cut.context("no state")?,
            })
        }
    }

    /// Keeps a picture, also at smaller sizes so that it stays smooth where it gets narrow.
    pub fn keep(
        &self,
        from: &ID3D11Texture2D,
        (w, h): (u32, u32),
    ) -> Result<ID3D11ShaderResourceView> {
        unsafe {
            let mut own = None;
            self.device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: w,
                    Height: h,
                    MipLevels: 0,
                    ArraySize: 1,
                    Format: FORMAT,
                    SampleDesc: ONE,
                    BindFlags: (D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET).0 as u32,
                    MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut own),
            )?;
            let own = own.context("no texture")?;
            let part = D3D11_BOX {
                right: w,
                bottom: h,
                back: 1,
                ..Default::default()
            };
            self.context
                .CopySubresourceRegion(&own, 0, 0, 0, 0, from, 0, Some(&part));
            let mut view = None;
            self.device
                .CreateShaderResourceView(&own, None, Some(&mut view))?;
            let view = view.context("no view")?;
            self.context.GenerateMips(&view);
            Ok(view)
        }
    }

    pub fn surface(&self, (w, h): (u32, u32)) -> Result<IDXGISwapChain1> {
        let how = DXGI_SWAP_CHAIN_DESC1 {
            Width: w,
            Height: h,
            Format: FORMAT,
            SampleDesc: ONE,
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            ..Default::default()
        };
        Ok(unsafe {
            self.factory
                .CreateSwapChainForComposition(&self.device, &how, None)?
        })
    }

    pub fn paint(
        &self,
        to: &IDXGISwapChain1,
        (w, h): (u32, u32),
        picture: &ID3D11ShaderResourceView,
        shape: Shape,
        opacity: f32,
    ) -> Result<()> {
        let frame = Frame {
            shape,
            opacity,
            rest: [0.; 2],
        };
        let cut = RECT {
            left: (shape.left.min(shape.left + shape.dl) - 2.).max(0.) as i32,
            top: (shape.top - 2.).max(0.) as i32,
            right: (shape.right.max(shape.right + shape.dr) + 2.).min(w as f32) as i32,
            bottom: (shape.bottom + 2.).min(h as f32) as i32,
        };
        let to_all = D3D11_VIEWPORT {
            Width: w as f32,
            Height: h as f32,
            MaxDepth: 1.,
            ..Default::default()
        };
        unsafe {
            let back: ID3D11Texture2D = to.GetBuffer(0)?;
            let mut view = None;
            self.device
                .CreateRenderTargetView(&back, None, Some(&mut view))?;
            let view = view.context("no target")?;
            let c = &self.context;
            c.UpdateSubresource(&self.frame, 0, None, (&raw const frame).cast(), 0, 0);
            c.ClearRenderTargetView(&view, &[0.; 4]);
            c.OMSetRenderTargets(Some(&[Some(view)]), None);
            c.RSSetViewports(Some(&[to_all]));
            c.RSSetScissorRects(Some(&[cut]));
            c.RSSetState(&self.cut);
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.vertex, None);
            c.PSSetShader(&self.pixel, None);
            c.PSSetConstantBuffers(0, Some(&[Some(self.frame.clone())]));
            c.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            c.PSSetShaderResources(0, Some(&[Some(picture.clone())]));
            c.Draw(3, 0);
            c.OMSetRenderTargets(None, None);
            to.Present(0, DXGI_PRESENT(0)).ok()?;
        }
        Ok(())
    }

    /// Gives the memory of what is no longer used back.
    pub fn rest(&self) {
        unsafe {
            self.context.ClearState();
            self.context.Flush();
            if let Ok(own) = self.device.cast::<IDXGIDevice3>() {
                own.Trim();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shader_compiles_and_takes_the_whole_frame() {
        compile(s!("vs"), s!("vs_5_0")).unwrap();
        compile(s!("ps"), s!("ps_5_0")).unwrap();
        assert_eq!(size_of::<Frame>(), 48);
    }
}
