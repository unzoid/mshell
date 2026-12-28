//! Reads the desktop behind our own windows through the documented Magnification
//! API. Frames stay in memory and are only used as the lens input. Unlike
//! WDA_EXCLUDEFROMCAPTURE this keeps the shell visible in ordinary screenshots.
use anyhow::{Result, ensure};
use std::{
    cell::RefCell,
    ffi::c_void,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
#[cfg(test)]
use tiny_skia::Pixmap;
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::HRGN,
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::*, Magnification::*, WindowsAndMessaging::*},
    },
    core::*,
};

/// Screen-space capture rectangle in physical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CaptureRect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

#[derive(Default)]
struct CaptureTarget {
    /// Destination BGRA buffer (len == target_w * target_h * 4 on success).
    data: Vec<u8>,
    target_w: u32,
    target_h: u32,
    /// Offset of `rect` origin relative to the magnifier source origin (`rect.x - cap_x`, `rect.y - cap_y`).
    off_x: i32,
    off_y: i32,
    ok: bool,
}

thread_local! {
    // Legacy synchronous RGBA Pixmap callback slot (used by `Backdrop::read`).
    #[cfg(test)]
    static FRAME: RefCell<Option<Pixmap>> = const { RefCell::new(None) };
    // Zero-alloc BGRA callback slot (used by `BackdropEngine`'s background thread).
    static BGRA_TARGET: RefCell<CaptureTarget> = RefCell::new(CaptureTarget::default());
}

#[cfg(test)]
unsafe extern "system" fn receive(
    _: HWND,
    source: *mut c_void,
    header: MAGIMAGEHEADER,
    _: *mut c_void,
    _: MAGIMAGEHEADER,
    _: RECT,
    _: RECT,
    _: HRGN,
) -> BOOL {
    let (w, h, stride) = (header.width, header.height, header.stride as usize);
    if source.is_null() || stride < w as usize * 4 || header.cbSize < stride * h as usize {
        return false.into();
    }
    let Some(mut frame) = Pixmap::new(w, h) else {
        return false.into();
    };
    for (y, row) in frame
        .data_mut()
        .chunks_exact_mut(w as usize * 4)
        .enumerate()
    {
        // The magnifier hands over 32-bit rows of B, G, R, unused.
        let line = unsafe {
            std::slice::from_raw_parts(source.cast::<u8>().add(y * stride), w as usize * 4)
        };
        for (dst, src) in row
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(line.as_chunks::<4>().0)
        {
            *dst = [src[2], src[1], src[0], 255];
        }
    }
    FRAME.set(Some(frame));
    true.into()
}

unsafe extern "system" fn receive_bgra(
    _: HWND,
    source: *mut c_void,
    header: MAGIMAGEHEADER,
    _: *mut c_void,
    _: MAGIMAGEHEADER,
    _: RECT,
    _: RECT,
    _: HRGN,
) -> BOOL {
    let (src_w, src_h, stride) = (header.width, header.height, header.stride as usize);
    if source.is_null()
        || src_w == 0
        || src_h == 0
        || stride < src_w as usize * 4
        || header.cbSize < stride * src_h as usize
    {
        return false.into();
    }
    BGRA_TARGET.with(|cell| {
        let mut target = cell.borrow_mut();
        let (dst_w, dst_h) = (target.target_w as usize, target.target_h as usize);
        if dst_w == 0 || dst_h == 0 {
            target.ok = false;
            return false.into();
        }
        let needed = dst_w * dst_h * 4;
        if target.data.len() != needed {
            target.data.resize(needed, 0);
        }
        let (off_x, off_y) = (target.off_x, target.off_y);
        let max_sx = src_w as i32 - 1;
        let max_sy = src_h as i32 - 1;

        // Precompute horizontal clamp segments so the hot middle span is a straight slice loop.
        let left_clamp = (-off_x).clamp(0, dst_w as i32) as usize;
        let mid_end = (src_w as i32 - off_x).clamp(left_clamp as i32, dst_w as i32) as usize;
        let src_start = (off_x + left_clamp as i32).max(0) as usize;
        let mid_count = mid_end - left_clamp;

        let base = source.cast::<u8>();
        for (dy, dst_row) in target.data.chunks_exact_mut(dst_w * 4).enumerate() {
            let sy = (off_y + dy as i32).clamp(0, max_sy) as usize;
            let src_line =
                unsafe { std::slice::from_raw_parts(base.add(sy * stride), src_w as usize * 4) };
            let src_px = src_line.as_chunks::<4>().0;
            let dst_px = dst_row.as_chunks_mut::<4>().0;

            if left_clamp > 0 {
                let first = [src_px[0][0], src_px[0][1], src_px[0][2], 255];
                dst_px[..left_clamp].fill(first);
            }
            if mid_count > 0 {
                for (dst, src) in dst_px[left_clamp..mid_end]
                    .iter_mut()
                    .zip(&src_px[src_start..src_start + mid_count])
                {
                    *dst = [src[0], src[1], src[2], 255];
                }
            }
            if mid_end < dst_w {
                let last_src = src_px[max_sx as usize];
                let last = [last_src[0], last_src[1], last_src[2], 255];
                dst_px[mid_end..].fill(last);
            }
        }
        target.ok = true;
        true.into()
    })
}

struct FrontBuffer {
    w: u32,
    h: u32,
    generation: u64,
    data: Vec<u8>,
}

/// Lock-free generation check + zero-alloc BGRA front buffer shared with GPU renderer.
pub struct BackdropFeed {
    generation: AtomicU64,
    front: Mutex<FrontBuffer>,
}

impl BackdropFeed {
    fn new(capacity: usize) -> Self {
        Self {
            generation: AtomicU64::new(0),
            front: Mutex::new(FrontBuffer {
                w: 0,
                h: 0,
                generation: 0,
                data: Vec::with_capacity(capacity),
            }),
        }
    }

    pub fn latest_gen(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    #[allow(clippy::type_complexity)]
    pub fn with_latest(&self, f: &mut dyn FnMut(u32, u32, u64, &[u8])) {
        let front = self.front.lock().unwrap();
        if front.w > 0
            && front.h > 0
            && front.data.len() == (front.w as usize * front.h as usize * 4)
        {
            f(front.w, front.h, front.generation, &front.data);
        }
    }
}

impl crate::stage::FrameSource for BackdropFeed {
    fn latest_gen(&self) -> u64 {
        BackdropFeed::latest_gen(self)
    }

    fn with_latest(&self, f: &mut dyn FnMut(u32, u32, u64, &[u8])) {
        BackdropFeed::with_latest(self, f)
    }
}

struct Control {
    active: bool,
    shutdown: bool,
    rect: CaptureRect,
    /// Excluded HWNDs stored as `usize` for `Send`.
    hidden: Vec<usize>,
    sync_req: u64,
    sync_done: u64,
    sync_ok: bool,
    interval: Duration,
}

/// Background Magnification API capture engine with ping-pong BGRA buffers.
/// Parks on a Condvar (0% CPU) whenever no popup is open.
pub struct BackdropEngine {
    feed: Arc<BackdropFeed>,
    sync: Arc<(Mutex<Control>, Condvar, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl BackdropEngine {
    /// Start the dedicated background capture thread sized for up to `(max_w, max_h)`.
    /// `wakeup` is invoked whenever background polling detects changed desktop pixels.
    pub fn spawn(max_w: i32, max_h: i32, wakeup: Arc<dyn Fn() + Send + Sync>) -> Result<Self> {
        let max_w = max_w.max(1);
        let max_h = max_h.max(1);
        let cap_bytes = max_w as usize * max_h as usize * 4;
        let feed = Arc::new(BackdropFeed::new(cap_bytes));
        let sync = Arc::new((
            Mutex::new(Control {
                active: false,
                shutdown: false,
                rect: CaptureRect::default(),
                hidden: Vec::new(),
                sync_req: 0,
                sync_done: 0,
                sync_ok: false,
                interval: Duration::from_millis(16),
            }),
            Condvar::new(),
            Condvar::new(),
        ));
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<()>>(1);
        let thread_feed = Arc::clone(&feed);
        let thread_sync = Arc::clone(&sync);

        let thread = thread::Builder::new()
            .name("glass-backdrop".into())
            .spawn(move || {
                capture_thread(max_w, max_h, thread_feed, thread_sync, wakeup, init_tx);
            })?;

        init_rx
            .recv()
            .map_err(|_| anyhow::anyhow!("backdrop capture thread exited during init"))??;

        Ok(Self {
            feed,
            sync,
            thread: Some(thread),
        })
    }

    pub fn feed(&self) -> Arc<BackdropFeed> {
        Arc::clone(&self.feed)
    }

    pub fn set_hidden(&self, hidden: &[HWND]) {
        let (lock, _, _) = &*self.sync;
        let mut ctrl = lock.lock().unwrap();
        ctrl.hidden.clear();
        ctrl.hidden.extend(hidden.iter().map(|h| h.0 as usize));
    }

    /// Synchronously capture `rect` right now so frame 0 has the exact live backdrop.
    /// `keep_polling` controls whether periodic background refresh stays active afterward.
    pub fn capture_now(
        &self,
        rect: CaptureRect,
        hidden: &[HWND],
        keep_polling: bool,
    ) -> Result<u64> {
        ensure!(rect.w > 0 && rect.h > 0, "capture rect must be non-empty");
        let (lock, wake_cv, done_cv) = &*self.sync;
        let mut ctrl = lock.lock().unwrap();
        ctrl.rect = rect;
        ctrl.hidden.clear();
        ctrl.hidden.extend(hidden.iter().map(|h| h.0 as usize));
        ctrl.active = keep_polling;
        ctrl.sync_req += 1;
        let target_req = ctrl.sync_req;
        wake_cv.notify_one();
        while ctrl.sync_done < target_req && !ctrl.shutdown {
            ctrl = done_cv.wait(ctrl).unwrap();
        }
        ensure!(ctrl.sync_ok, "Windows returned no backdrop frame");
        Ok(self.feed.latest_gen())
    }

    /// Pause or resume background desktop polling. When paused, the capture thread
    /// parks on a Condvar with zero wakeups.
    pub fn set_active(&self, active: bool) {
        let (lock, wake_cv, _) = &*self.sync;
        let mut ctrl = lock.lock().unwrap();
        if ctrl.active != active {
            ctrl.active = active;
            if active {
                wake_cv.notify_one();
            }
        }
    }

    /// Update the tracked screen rectangle while active (takes effect on next poll).
    pub fn set_rect(&self, rect: CaptureRect) {
        let (lock, _, _) = &*self.sync;
        let mut ctrl = lock.lock().unwrap();
        ctrl.rect = rect;
    }
}

impl Drop for BackdropEngine {
    fn drop(&mut self) {
        let (lock, wake_cv, _) = &*self.sync;
        {
            let mut ctrl = lock.lock().unwrap();
            ctrl.shutdown = true;
            ctrl.active = false;
            wake_cv.notify_all();
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

struct MagState {
    host: HWND,
    lens: HWND,
    size: (i32, i32),
    last_filter: Vec<(usize, bool)>,
    filter_hwnds: Vec<HWND>,
}

impl MagState {
    fn new(w: i32, h: i32) -> Result<Self> {
        unsafe {
            let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            MagInitialize().ok()?;
            let instance = GetModuleHandleW(None)?;
            let host = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("Static"),
                None,
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance.into()),
                None,
            )?;
            let mut this = Self {
                host,
                lens: HWND::default(),
                size: (w, h),
                last_filter: Vec::new(),
                filter_hwnds: Vec::new(),
            };
            this.create_lens(w, h)?;
            Ok(this)
        }
    }

    fn create_lens(&mut self, w: i32, h: i32) -> Result<()> {
        unsafe {
            if !self.lens.0.is_null() {
                let _ = DestroyWindow(self.lens);
                self.lens = HWND::default();
            }
            let instance = GetModuleHandleW(None)?;
            self.lens = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                WC_MAGNIFIER,
                None,
                WS_CHILD | WS_VISIBLE,
                0,
                0,
                w,
                h,
                Some(self.host),
                None,
                Some(instance.into()),
                None,
            )?;
            MagSetImageScalingCallback(self.lens, Some(receive_bgra)).ok()?;
            self.size = (w, h);
            // Force filter re-application on the new magnifier control.
            self.last_filter.clear();
            Ok(())
        }
    }

    fn ensure_size(&mut self, w: i32, h: i32) -> Result<()> {
        if w > self.size.0 || h > self.size.1 {
            // Recreate rather than resizing in-place (resizing a magnifier can
            // make Windows overrun its own frame buffer).
            self.create_lens(w.max(self.size.0), h.max(self.size.1))?;
        }
        Ok(())
    }

    fn apply_filter(&mut self, hidden: &[usize], force: bool) -> Result<()> {
        // An exclusion set while a window is hidden does not hold once shown,
        // so track both HWND identity and current visibility (cheap user32 read).
        let mut changed = force || hidden.len() != self.last_filter.len();
        if !changed {
            for (&raw, &(prev_raw, prev_vis)) in hidden.iter().zip(&self.last_filter) {
                let vis = unsafe { IsWindowVisible(HWND(raw as *mut c_void)).as_bool() };
                if raw != prev_raw || vis != prev_vis {
                    changed = true;
                    break;
                }
            }
        }
        if !changed {
            return Ok(());
        }
        self.last_filter.clear();
        self.filter_hwnds.clear();
        for &raw in hidden {
            let hwnd = HWND(raw as *mut c_void);
            let vis = unsafe { IsWindowVisible(hwnd).as_bool() };
            self.last_filter.push((raw, vis));
            if !hwnd.0.is_null() {
                self.filter_hwnds.push(hwnd);
            }
        }
        unsafe {
            MagSetWindowFilterList(
                self.lens,
                MW_FILTERMODE_EXCLUDE,
                self.filter_hwnds.len() as i32,
                self.filter_hwnds.as_ptr().cast_mut(),
            )
            .ok()?;
        }
        Ok(())
    }

    fn capture(&mut self, rect: CaptureRect, hidden: &[usize], force_filter: bool) -> bool {
        if rect.w == 0 || rect.h == 0 {
            return false;
        }
        if self.ensure_size(rect.w as i32, rect.h as i32).is_err() {
            return false;
        }
        if self.apply_filter(hidden, force_filter).is_err() {
            return false;
        }
        let (mag_w, mag_h) = self.size;
        let (screen_w, screen_h) = unsafe {
            (
                GetSystemMetrics(SM_CXSCREEN).max(1),
                GetSystemMetrics(SM_CYSCREEN).max(1),
            )
        };
        let cap_x = rect.x.clamp(0, (screen_w - mag_w).max(0));
        let cap_y = rect.y.clamp(0, (screen_h - mag_h).max(0));

        BGRA_TARGET.with(|cell| {
            let mut target = cell.borrow_mut();
            target.target_w = rect.w;
            target.target_h = rect.h;
            target.off_x = rect.x - cap_x;
            target.off_y = rect.y - cap_y;
            target.ok = false;
        });

        let ok = unsafe {
            MagSetWindowSource(
                self.lens,
                RECT {
                    left: cap_x,
                    top: cap_y,
                    right: cap_x + mag_w,
                    bottom: cap_y + mag_h,
                },
            )
            .as_bool()
        };
        if !ok {
            return false;
        }
        BGRA_TARGET.with(|cell| cell.borrow().ok)
    }
}

impl Drop for MagState {
    fn drop(&mut self) {
        unsafe {
            if !self.host.0.is_null() {
                let _ = DestroyWindow(self.host);
            }
            let _ = MagUninitialize();
        }
    }
}

fn capture_thread(
    max_w: i32,
    max_h: i32,
    feed: Arc<BackdropFeed>,
    sync: Arc<(Mutex<Control>, Condvar, Condvar)>,
    wakeup: Arc<dyn Fn() + Send + Sync>,
    init_tx: mpsc::SyncSender<Result<()>>,
) {
    let mut mag = match MagState::new(max_w, max_h) {
        Ok(mag) => {
            let _ = init_tx.send(Ok(()));
            mag
        }
        Err(e) => {
            let _ = init_tx.send(Err(e));
            return;
        }
    };

    // Pre-allocate the back buffer once; swapped with `feed.front` on change (ping-pong).
    BGRA_TARGET.with(|cell| {
        cell.borrow_mut()
            .data
            .reserve(max_w as usize * max_h as usize * 4);
    });

    let mut hidden_scratch: Vec<usize> = Vec::with_capacity(4);
    let mut last_rect = CaptureRect::default();
    let (lock, wake_cv, done_cv) = &*sync;

    loop {
        let (is_sync, sync_req, rect) = {
            let mut ctrl = lock.lock().unwrap();
            loop {
                if ctrl.shutdown {
                    return;
                }
                if ctrl.sync_req > ctrl.sync_done {
                    hidden_scratch.clear();
                    hidden_scratch.extend_from_slice(&ctrl.hidden);
                    break (true, ctrl.sync_req, ctrl.rect);
                }
                if ctrl.active {
                    let interval = ctrl.interval;
                    let (guard, timeout) = wake_cv.wait_timeout(ctrl, interval).unwrap();
                    ctrl = guard;
                    if ctrl.shutdown {
                        return;
                    }
                    if ctrl.sync_req > ctrl.sync_done {
                        hidden_scratch.clear();
                        hidden_scratch.extend_from_slice(&ctrl.hidden);
                        break (true, ctrl.sync_req, ctrl.rect);
                    }
                    if ctrl.active && timeout.timed_out() {
                        hidden_scratch.clear();
                        hidden_scratch.extend_from_slice(&ctrl.hidden);
                        break (false, 0, ctrl.rect);
                    }
                } else {
                    ctrl = wake_cv.wait(ctrl).unwrap();
                }
            }
        };

        let rect_changed = rect != last_rect;
        let ok = mag.capture(rect, &hidden_scratch, is_sync);
        let mut bumped = false;

        if ok {
            last_rect = rect;
            BGRA_TARGET.with(|cell| {
                let mut target = cell.borrow_mut();
                let mut front = feed.front.lock().unwrap();
                let changed = rect_changed
                    || front.w != rect.w
                    || front.h != rect.h
                    || front.data != target.data;
                if changed {
                    std::mem::swap(&mut front.data, &mut target.data);
                    front.w = rect.w;
                    front.h = rect.h;
                    front.generation = front.generation.wrapping_add(1).max(1);
                    feed.generation.store(front.generation, Ordering::Release);
                    bumped = true;
                }
            });
        }

        if is_sync {
            let mut ctrl = lock.lock().unwrap();
            ctrl.sync_ok = ok;
            ctrl.sync_done = sync_req;
            done_cv.notify_all();
        } else if bumped {
            wakeup();
        }
    }
}

#[cfg(test)]
pub struct Backdrop {
    host: HWND,
    lens: HWND,
    hidden: Vec<HWND>,
    size: (i32, i32),
}

#[cfg(test)]
impl Backdrop {
    /// `hidden` are the top-level windows the glass must see through. The size
    /// is fixed, because resizing a magnifier can make Windows overrun its own
    /// frame buffer.
    pub fn new(hidden: &[HWND], w: i32, h: i32) -> Result<Self> {
        unsafe {
            MagInitialize().ok()?;
            let instance = GetModuleHandleW(None)?;
            let host = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("Static"),
                None,
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance.into()),
                None,
            )?;
            // From here on Drop releases the windows and the runtime.
            let mut this = Self {
                host,
                lens: HWND::default(),
                hidden: hidden.to_vec(),
                size: (w, h),
            };
            this.lens = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                WC_MAGNIFIER,
                None,
                WS_CHILD | WS_VISIBLE,
                0,
                0,
                w,
                h,
                Some(host),
                None,
                Some(instance.into()),
                None,
            )?;
            MagSetImageScalingCallback(this.lens, Some(receive)).ok()?;
            Ok(this)
        }
    }

    /// The area at this screen position, in physical pixels.
    pub fn read(&self, x: i32, y: i32) -> Result<Pixmap> {
        let (w, h) = self.size;
        unsafe {
            FRAME.set(None);
            // An exclusion set while a window is still hidden does not hold.
            // Without this the glass captures itself and drifts.
            MagSetWindowFilterList(
                self.lens,
                MW_FILTERMODE_EXCLUDE,
                self.hidden.len() as i32,
                self.hidden.as_ptr().cast_mut(),
            )
            .ok()?;
            MagSetWindowSource(
                self.lens,
                RECT {
                    left: x,
                    top: y,
                    right: x + w,
                    bottom: y + h,
                },
            )
            .ok()?;
        }
        let frame = FRAME.take();
        ensure!(
            frame
                .as_ref()
                .is_some_and(|f| (f.width(), f.height()) == (w as u32, h as u32)),
            "Windows returned no backdrop frame"
        );
        Ok(frame.unwrap())
    }
}

#[cfg(test)]
impl Drop for Backdrop {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.host);
            let _ = MagUninitialize();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::*;

    // Two solid windows of ours, one above the other. Only the lower may appear.
    #[test]
    #[ignore = "opens two small windows on the desktop"]
    fn reads_through_the_excluded_window() -> Result<()> {
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let window = |color: u32| -> Result<HWND> {
                let hwnd = CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    w!("Static"),
                    None,
                    WS_POPUP | WS_VISIBLE,
                    200,
                    200,
                    420,
                    700,
                    None,
                    None,
                    None,
                    None,
                )?;
                let dc = GetDC(Some(hwnd));
                let brush = CreateSolidBrush(COLORREF(color));
                FillRect(
                    dc,
                    &RECT {
                        left: 0,
                        top: 0,
                        right: 420,
                        bottom: 700,
                    },
                    brush,
                );
                let _ = DeleteObject(brush.into());
                ReleaseDC(Some(hwnd), dc);
                Ok(hwnd)
            };
            let below = window(0x00_30_80_c0)?;
            let above = window(0x00_00_ff_00)?;
            std::thread::sleep(std::time::Duration::from_millis(200));
            let backdrop = Backdrop::new(&[above], 400, 680)?;
            let mut times = vec![];
            let mut frame = None;
            for _ in 0..60 {
                let t = std::time::Instant::now();
                frame = Some(backdrop.read(210, 210)?);
                times.push(t.elapsed().as_secs_f64() * 1e3);
            }
            times.sort_by(f64::total_cmp);
            println!("read ms: median {:.2}, p95 {:.2}", times[30], times[56]);
            let p = frame.unwrap().pixel(200, 340).unwrap();
            let _ = (DestroyWindow(above), DestroyWindow(below));
            assert_eq!((p.red(), p.green(), p.blue()), (0xc0, 0x80, 0x30));
            Ok(())
        }
    }
}
