//! Measure integer thumbnail strips and the time to acquire one whole thumbnail.
use crate::{qpc, record::Recording};
use anyhow::Result;
use genie::warp::{BANDS, Rect, warp};
use windows::Win32::{Foundation::*, Graphics::Dwm::*};
struct Strip(isize);
impl Drop for Strip {
    fn drop(&mut self) {
        unsafe {
            let _ = DwmUnregisterThumbnail(self.0);
        }
    }
}

pub fn run(host: HWND, h: HWND, t: RECT, rec: &mut Recording) -> Result<()> {
    let w = Rect {
        left: 0.,
        top: 0.,
        right: 480.,
        bottom: 320.,
    };
    let d = Rect {
        left: (t.left - 100) as _,
        top: (t.top - 140) as _,
        right: (t.right - 100) as _,
        bottom: (t.bottom - 140) as _,
    };
    let props = |src, dst| DWM_THUMBNAIL_PROPERTIES {
        dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_RECTSOURCE | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
        rcSource: src,
        rcDestination: dst,
        fVisible: true.into(),
        opacity: 255,
        ..Default::default()
    };
    unsafe {
        let full = RECT {
            right: 480,
            bottom: 320,
            ..Default::default()
        };
        let begin = qpc();
        let whole = Strip(DwmRegisterThumbnail(host, h)?);
        DwmUpdateThumbnailProperties(whole.0, &props(full, full))?;
        println!("single thumbnail submit {begin} -> {}", qpc());
        for _ in 0..15 {
            DwmFlush()?;
            rec.sample()?;
        }
        drop(whole);
        let start = qpc();
        let strips = (0..BANDS)
            .map(|_| DwmRegisterThumbnail(host, h).map(Strip))
            .collect::<windows::core::Result<Vec<_>>>()?;
        let registered = qpc();
        let mut times = vec![];
        for frame in 0..=50 {
            let before = qpc();
            for (strip, b) in strips.iter().zip(warp(frame as f64 / 100., w, d)) {
                let src = RECT {
                    left: 0,
                    top: (320. * b.start.v).round() as _,
                    right: 480,
                    bottom: (320. * b.end.v).round() as _,
                };
                let dst = RECT {
                    left: b.start.left.round() as _,
                    top: b.start.y.round() as _,
                    right: b.start.right.round() as _,
                    bottom: b.end.y.round() as _,
                };
                DwmUpdateThumbnailProperties(strip.0, &props(src, dst))?;
            }
            times.push(qpc() - before);
            DwmFlush()?;
            rec.sample()?;
        }
        times.sort();
        println!(
            "96 strips register {:.3} ms, updates p50 {:.3} p95 {:.3} ms",
            (registered - start) as f64 / 10000.,
            times[25] as f64 / 10000.,
            times[48] as f64 / 10000.
        );
        for _ in 0..10 {
            DwmFlush()?;
            rec.sample()?;
        }
    }
    Ok(())
}
