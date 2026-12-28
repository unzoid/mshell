use anyhow::Result;
use std::time::Instant;
use windows::Win32::{
    Foundation::*,
    System::{ProcessStatus::*, Threading::*},
};

/// How evenly the pictures of a flight came.
pub fn frames(what: &str, asked: Instant, all: &[Instant]) {
    let mut gaps: Vec<_> = all
        .windows(2)
        .map(|own| (own[1] - own[0]).as_secs_f64() * 1000.)
        .collect();
    gaps.sort_by(f64::total_cmp);
    let (Some(first), Some(longest)) = (all.first(), gaps.last()) else {
        return println!("{what}: nothing was drawn");
    };
    let at = |part: f64| gaps[(gaps.len() as f64 * part) as usize];
    let took = first.saturating_duration_since(asked).as_secs_f64() * 1000.;
    println!(
        "{what}: {} pictures, the first after {took:.1} ms, p50 {:.2} p99 {:.2} longest {longest:.2} ms",
        all.len(),
        at(0.5),
        at(0.99),
    );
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
    pub fn report(&self) -> Result<()> {
        let now = Self::get()?;
        println!(
            "CPU {:.1} ms, working set {:.1} to {:.1} MiB",
            (now.cpu - self.cpu) as f64 / 10000.,
            self.rss as f64 / 1048576.,
            now.rss as f64 / 1048576.
        );
        Ok(())
    }
}
