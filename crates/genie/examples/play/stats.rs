use anyhow::Result;
use windows::Win32::{
    Foundation::*,
    Graphics::Dwm::*,
    System::{Performance::*, ProcessStatus::*, Threading::*},
};

pub fn qpc() -> i64 {
    let (mut t, mut f) = (0, 0);
    unsafe {
        let _ = QueryPerformanceCounter(&mut t);
        let _ = QueryPerformanceFrequency(&mut f);
    }
    (t as i128 * 10_000_000 / f.max(1) as i128) as i64
}

pub fn timing() -> Result<()> {
    let mut info = DWM_TIMING_INFO {
        cbSize: size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    unsafe {
        DwmGetCompositionTimingInfo(HWND::default(), &mut info)?;
    }
    let (frame, vblank, refresh) = (info.cFrame, info.qpcVBlank, info.qpcRefreshPeriod);
    println!("DWM frame {frame} vblank {vblank} refresh {refresh}");
    Ok(())
}
pub struct Stats {
    cpu: u64,
    rss: usize,
}
impl Stats {
    pub fn get() -> Result<Self> {
        unsafe {
            let mut mem = PROCESS_MEMORY_COUNTERS::default();
            let process = GetCurrentProcess();
            GetProcessMemoryInfo(process, &mut mem, size_of::<PROCESS_MEMORY_COUNTERS>() as _)?;
            let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
            GetProcessTimes(process, &mut start, &mut end, &mut kernel, &mut user)?;
            let ticks = |x: FILETIME| ((x.dwHighDateTime as u64) << 32) + x.dwLowDateTime as u64;
            Ok(Self {
                cpu: ticks(kernel) + ticks(user),
                rss: mem.WorkingSetSize,
            })
        }
    }
    pub fn report(&self, times: &[i64]) -> Result<()> {
        let now = Self::get()?;
        let mut dt: Vec<_> = times
            .windows(2)
            .map(|p| (p[1] - p[0]) as f64 / 10000.)
            .collect();
        dt.sort_by(f64::total_cmp);
        if !dt.is_empty() {
            println!(
                "{} ticks p50 {:.3} p95 {:.3} max {:.3} ms",
                times.len(),
                dt[dt.len() / 2],
                dt[dt.len() * 95 / 100],
                dt.last().unwrap()
            );
        }
        println!(
            "CPU {:.1} ms working set {:.1} -> {:.1} MiB",
            (now.cpu - self.cpu) as f64 / 10000.,
            self.rss as f64 / 1048576.,
            now.rss as f64 / 1048576.
        );
        Ok(())
    }
}
