//! Only the overlay HWND is a capture target. No desktop texture is requested.
use anyhow::{Context, Result, ensure};
use std::{
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};
use windows::{
    Graphics::{
        Capture::*,
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        SizeInt32,
    },
    Win32::{
        Foundation::*,
        Graphics::{
            Direct3D::*,
            Direct3D11::*,
            Dxgi::{Common::*, IDXGIDevice},
        },
        System::WinRT::{Direct3D11::*, Graphics::Capture::*},
        UI::WindowsAndMessaging::GetWindowThreadProcessId,
    },
    core::{Interface, factory},
};
pub struct Recording {
    session: GraphicsCaptureSession,
    pool: Direct3D11CaptureFramePool,
    ctx: ID3D11DeviceContext,
    stage: ID3D11Texture2D,
    size: SizeInt32,
    frames: Vec<(i64, Vec<u8>)>,
}
impl Recording {
    pub fn new(host: HWND) -> Result<Self> {
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(host, Some(&mut pid));
            ensure!(pid == std::process::id());
            let item: GraphicsCaptureItem =
                factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?
                    .CreateForWindow(host)?;
            let size = item.Size()?;
            println!("WGC {size:?}");
            let mut device = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )?;
            let dev = device.unwrap();
            let ctx = dev.GetImmediateContext()?;
            let device: IDirect3DDevice =
                CreateDirect3D11DeviceFromDXGIDevice(&dev.cast::<IDXGIDevice>()?)?.cast()?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &device,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                3,
                size,
            )?;
            let session = pool.CreateCaptureSession(&item)?;
            session.SetIsCursorCaptureEnabled(false)?;
            let _ = session.SetMinUpdateInterval(Default::default());
            let mut stage = None;
            dev.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: size.Width as _,
                    Height: size.Height as _,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_STAGING,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as _,
                    ..Default::default()
                },
                None,
                Some(&mut stage),
            )?;
            session.StartCapture()?;
            Ok(Self {
                session,
                pool,
                ctx,
                stage: stage.unwrap(),
                size,
                frames: vec![],
            })
        }
    }
    pub fn sample(&mut self) -> Result<()> {
        while let Ok(f) = self.pool.TryGetNextFrame() {
            let ts = f.SystemRelativeTime()?.Duration;
            // Keep the first samples and the restore handoff at full cadence.
            if self.frames.len() > 12
                && ts - self.frames[1].0 < 9_500_000
                && self
                    .frames
                    .last()
                    .is_some_and(|(prev, _)| ts - prev < 75_000)
            {
                f.Close()?;
                continue;
            }
            unsafe {
                let tex: ID3D11Texture2D = f
                    .Surface()?
                    .cast::<IDirect3DDxgiInterfaceAccess>()?
                    .GetInterface()?;
                if self.frames.len() < 3 {
                    println!("WGC frame {ts} acquired {}", crate::qpc());
                }
                self.ctx.CopyResource(&self.stage, &tex);
                let mut data = D3D11_MAPPED_SUBRESOURCE::default();
                self.ctx
                    .Map(&self.stage, 0, D3D11_MAP_READ, 0, Some(&mut data))?;
                let row = self.size.Width as usize * 4;
                let mut buf = Vec::with_capacity(row * self.size.Height as usize);
                for y in 0..self.size.Height as usize {
                    buf.extend_from_slice(std::slice::from_raw_parts(
                        data.pData.cast::<u8>().add(y * data.RowPitch as usize),
                        row,
                    ));
                }
                self.ctx.Unmap(&self.stage, 0);
                self.frames.push((ts, buf));
            }
            f.Close()?;
        }
        Ok(())
    }
    pub fn write(self) -> Result<()> {
        self.session.Close()?;
        self.pool.Close()?;
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../ref/genie")
            .join(format!("{}-{}", std::process::id(), crate::qpc()));
        std::fs::create_dir_all(&root)?;
        println!("{} frames at {}", self.frames.len(), root.display());
        let mut ff = Command::new("ffmpeg")
            .args([
                "-loglevel",
                "error",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "bgra",
                "-s",
                &format!("{}x{}", self.size.Width, self.size.Height),
                "-i",
                "-",
                "-pix_fmt",
                "rgba",
            ])
            .arg(root.join("%04d.png"))
            .stdin(Stdio::piped())
            .spawn()
            .context("ffmpeg")?;
        let mut times = std::fs::File::create(root.join("qpc.txt"))?;
        let mut stdin = ff.stdin.take().unwrap();
        for (t, frame) in self.frames {
            writeln!(times, "{t}")?;
            stdin.write_all(&frame)?;
        }
        drop(stdin);
        ensure!(ff.wait()?.success());
        Ok(())
    }
}
