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
    time::{Duration, Instant},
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

impl CaptureRect {
    pub fn has(&self, (x, y): (i32, i32)) -> bool {
        let (x, y) = (x - self.x, y - self.y);
        x >= 0 && y >= 0 && x < self.w as i32 && y < self.h as i32
    }
}

#[derive(Default)]
struct CaptureTarget {
    /// Feed the next callback writes into, and the screen rectangle it covers.
    feed: Option<Arc<BackdropFeed>>,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    /// The part of it that the next picture is for: x, y, width and height.
    tile: (i32, i32, i32, i32),
    /// Where that part begins in the picture.
    off_x: i32,
    off_y: i32,
    ok: bool,
    changed: bool,
    /// What the picture before was like, when that was of another place.
    before: Option<u64>,
    /// What this one is like.
    sum: u64,
    /// It is the one before once more, so nothing was taken from it.
    stale: bool,
}

/// Tells two pictures apart by some of their rows.
fn sum(bytes: &[u8], stride: usize) -> u64 {
    let rows = bytes.chunks(stride).step_by(5);
    rows.flat_map(|row| row.as_chunks::<8>().0)
        .fold(7, |all, own| {
            (all.rotate_left(5) ^ u64::from_le_bytes(*own)).wrapping_mul(0x9e37_79b9_7f4a_7c15)
        })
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
        let (dst_w, dst_h) = (target.w as usize, target.h as usize);
        let Some(feed) = target.feed.clone() else {
            target.ok = false;
            return false.into();
        };
        if dst_w == 0 || dst_h == 0 {
            target.ok = false;
            return false.into();
        }
        let all =
            unsafe { std::slice::from_raw_parts(source.cast::<u8>(), stride * src_h as usize) };
        target.sum = sum(all, stride);
        target.stale = target.before == Some(target.sum);
        if target.stale {
            target.ok = true;
            return true.into();
        }
        // One buffer, of the captured part only; written in place while it is compared.
        let mut front = feed.front.lock().unwrap();
        let place = CaptureRect {
            x: target.x,
            y: target.y,
            w: target.w,
            h: target.h,
        };
        let mut changed = front.go_to(place);
        let (off_x, off_y) = (target.off_x, target.off_y);
        let max_sx = src_w as i32 - 1;
        let max_sy = src_h as i32 - 1;

        // The part of the buffer that this picture is for.
        let (left, top) = (target.tile.0 as usize, target.tile.1 as usize);
        let dst_w = (target.tile.2 as usize).min(dst_w - left);
        let dst_h = (target.tile.3 as usize).min(dst_h - top);

        // Precompute horizontal clamp segments so the hot middle span is a straight slice loop.
        let left_clamp = (-off_x).clamp(0, dst_w as i32) as usize;
        let mid_end = (src_w as i32 - off_x).clamp(left_clamp as i32, dst_w as i32) as usize;
        let src_start = (off_x + left_clamp as i32).max(0) as usize;
        let mid_count = mid_end - left_clamp;

        let base = source.cast::<u8>();
        let rows = front.data.chunks_exact_mut(target.w as usize * 4);
        for (dy, dst_row) in rows.skip(top).take(dst_h).enumerate() {
            let sy = (off_y + dy as i32).clamp(0, max_sy) as usize;
            let src_line =
                unsafe { std::slice::from_raw_parts(base.add(sy * stride), src_w as usize * 4) };
            let src_px = src_line.as_chunks::<4>().0;
            let dst_px = &mut dst_row.as_chunks_mut::<4>().0[left..left + dst_w];

            if left_clamp > 0 {
                let first = [src_px[0][0], src_px[0][1], src_px[0][2], 255];
                if dst_px[..left_clamp].iter().any(|px| *px != first) {
                    dst_px[..left_clamp].fill(first);
                    changed = true;
                }
            }
            if mid_count > 0 {
                for (dst, src) in dst_px[left_clamp..mid_end]
                    .iter_mut()
                    .zip(&src_px[src_start..src_start + mid_count])
                {
                    let px = [src[0], src[1], src[2], 255];
                    if *dst != px {
                        *dst = px;
                        changed = true;
                    }
                }
            }
            if mid_end < dst_w {
                let last_src = src_px[max_sx as usize];
                let last = [last_src[0], last_src[1], last_src[2], 255];
                if dst_px[mid_end..].iter().any(|px| *px != last) {
                    dst_px[mid_end..].fill(last);
                    changed = true;
                }
            }
        }
        target.changed |= changed;
        target.ok = true;
        true.into()
    })
}

struct FrontBuffer {
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    generation: u64,
    data: Vec<u8>,
}

impl FrontBuffer {
    /// Makes room for another place, and keeps what both of them have. Returns whether it is new.
    fn go_to(&mut self, to: CaptureRect) -> bool {
        let needed = to.w as usize * to.h as usize * 4;
        let same = self.data.len() == needed;
        if same && (self.x, self.y, self.w, self.h) == (to.x, to.y, to.w, to.h) {
            return false;
        }
        let old = std::mem::replace(&mut self.data, vec![0; needed]);
        if old.len() == self.w as usize * self.h as usize * 4 {
            let left = self.x.max(to.x);
            let right = (self.x + self.w as i32).min(to.x + to.w as i32);
            let rows = self.y.max(to.y)..(self.y + self.h as i32).min(to.y + to.h as i32);
            if left < right {
                let size = (right - left) as usize * 4;
                for y in rows {
                    let at = |x: i32, top: i32, w: u32| {
                        ((y - top) as usize * w as usize + (left - x) as usize) * 4
                    };
                    let (from, into) = (at(self.x, self.y, self.w), at(to.x, to.y, to.w));
                    self.data[into..into + size].copy_from_slice(&old[from..from + size]);
                }
            }
        }
        (self.x, self.y, self.w, self.h) = (to.x, to.y, to.w, to.h);
        true
    }
}

/// Lock-free generation check + zero-alloc BGRA front buffer shared with GPU renderer.
pub struct BackdropFeed {
    generation: AtomicU64,
    front: Mutex<FrontBuffer>,
}

impl BackdropFeed {
    fn new() -> Self {
        Self {
            generation: AtomicU64::new(0),
            front: Mutex::new(FrontBuffer {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
                generation: 0,
                data: Vec::new(),
            }),
        }
    }

    pub fn latest_gen(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn with_latest(&self, f: &mut dyn FnMut(crate::overlay::Frame)) {
        let front = self.front.lock().unwrap();
        if front.w > 0
            && front.h > 0
            && front.data.len() == (front.w as usize * front.h as usize * 4)
        {
            f(crate::overlay::Frame {
                x: front.x,
                y: front.y,
                width: front.w,
                height: front.h,
                generation: front.generation,
                bgra: &front.data,
            });
        }
    }
}

impl crate::overlay::FrameSource for BackdropFeed {
    fn latest_gen(&self) -> u64 {
        BackdropFeed::latest_gen(self)
    }

    fn with_latest(&self, f: &mut dyn FnMut(crate::overlay::Frame)) {
        BackdropFeed::with_latest(self, f)
    }
}

/// Who has a panel open. One closes while another opens, and then the picture is the other's.
#[derive(Clone, Copy, PartialEq)]
pub enum Reader {
    Bar,
    Dock,
}

struct Control {
    active: bool,
    reader: Reader,
    shutdown: bool,
    rect: CaptureRect,
    /// Excluded HWNDs stored as `usize` for `Send`.
    hidden: Vec<usize>,
    sync_req: u64,
    sync_done: u64,
    sync_ok: bool,
    /// Somebody waits for the picture of a right-click menu.
    menu: Option<CaptureRect>,
    strip: CaptureRect,
    strip_dirty: bool,
    /// Panels come from below, so what is there is read first.
    bottom: bool,
}

/// Background Magnification API capture engine with one reused BGRA buffer,
/// as large as the part being captured. A popup takes priority over the resting strip; once the popup is
/// gone its buffer is released and only the strip's remains.
pub struct BackdropEngine {
    feed: Arc<BackdropFeed>,
    strip_feed: Arc<BackdropFeed>,
    menu_feed: Arc<BackdropFeed>,
    sync: Arc<(Mutex<Control>, Condvar, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl BackdropEngine {
    /// Start the dedicated background capture thread.
    /// `wakeup` is invoked whenever background polling detects changed desktop pixels.
    pub fn spawn(wakeup: Arc<dyn Fn() + Send + Sync>) -> Result<Self> {
        let feed = Arc::new(BackdropFeed::new());
        let strip_feed = Arc::new(BackdropFeed::new());
        let menu_feed = Arc::new(BackdropFeed::new());
        let sync = Arc::new((
            Mutex::new(Control {
                active: false,
                reader: Reader::Bar,
                shutdown: false,
                rect: CaptureRect::default(),
                hidden: Vec::new(),
                sync_req: 0,
                sync_done: 0,
                sync_ok: false,
                menu: None,
                strip: CaptureRect::default(),
                strip_dirty: false,
                bottom: true,
            }),
            Condvar::new(),
            Condvar::new(),
        ));
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<()>>(1);
        let thread_feed = Arc::clone(&feed);
        let thread_sync = Arc::clone(&sync);
        let strip = Arc::clone(&strip_feed);
        let menu = Arc::clone(&menu_feed);

        let thread = thread::Builder::new()
            .name("glass-backdrop".into())
            .spawn(move || {
                capture_thread([thread_feed, strip, menu], thread_sync, wakeup, init_tx);
            })?;

        init_rx
            .recv()
            .map_err(|_| anyhow::anyhow!("backdrop capture thread exited during init"))??;

        Ok(Self {
            feed,
            sync,
            thread: Some(thread),
            strip_feed,
            menu_feed,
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

    /// Windows that are not read either, for as long as they are there.
    pub fn hide_also(&self, hidden: &[HWND]) {
        let all = &mut self.sync.0.lock().unwrap().hidden;
        all.retain(|own| unsafe { IsWindow(Some(HWND(*own as *mut c_void))).as_bool() });
        for own in hidden.iter().map(|own| own.0 as usize) {
            if !all.contains(&own) {
                all.push(own);
            }
        }
    }

    /// At which edge of the screen panels begin.
    pub fn begin_at(&self, bottom: bool) {
        self.sync.0.lock().unwrap().bottom = bottom;
    }

    /// Synchronously capture `rect` right now so frame 0 has the exact live backdrop. Of a tall
    /// one this is the part at the edge of the screen, and the rest follows with the next frames.
    /// `keep_polling` controls whether periodic background refresh stays active afterward.
    pub fn capture_now(
        &self,
        reader: Reader,
        rect: CaptureRect,
        keep_polling: bool,
    ) -> Result<u64> {
        ensure!(rect.w > 0 && rect.h > 0, "capture rect must be non-empty");
        self.wait_for(|ctrl| {
            ctrl.rect = rect;
            ctrl.reader = reader;
            ctrl.active = keep_polling;
        })?;
        Ok(self.feed.latest_gen())
    }

    /// All of `rect` for a right-click menu. Panels that are open keep their own picture.
    pub fn capture_menu(&self, rect: CaptureRect) -> Result<u64> {
        ensure!(rect.w > 0 && rect.h > 0, "capture rect must be non-empty");
        self.wait_for(|ctrl| ctrl.menu = Some(rect))?;
        Ok(self.menu_feed.latest_gen())
    }

    pub fn menu_feed(&self) -> Arc<BackdropFeed> {
        self.menu_feed.clone()
    }

    fn wait_for(&self, ask: impl FnOnce(&mut Control)) -> Result<()> {
        let (lock, wake_cv, done_cv) = &*self.sync;
        let mut ctrl = lock.lock().unwrap();
        ask(&mut ctrl);
        ctrl.sync_req += 1;
        let target_req = ctrl.sync_req;
        wake_cv.notify_one();
        while ctrl.sync_done < target_req && !ctrl.shutdown {
            ctrl = done_cv.wait(ctrl).unwrap();
        }
        ensure!(ctrl.sync_ok, "Windows returned no backdrop frame");
        Ok(())
    }

    pub fn strip_feed(&self) -> Arc<BackdropFeed> {
        self.strip_feed.clone()
    }

    pub fn set_strip(&self, rect: CaptureRect) {
        let (lock, wake, _) = &*self.sync;
        let mut ctrl = lock.lock().unwrap();
        ctrl.strip = rect;
        ctrl.strip_dirty = true;
        wake.notify_one();
    }

    /// Only does something for the last one that captured.
    pub fn set_active(&self, reader: Reader, active: bool) {
        let (lock, wake_cv, _) = &*self.sync;
        let mut ctrl = lock.lock().unwrap();
        if ctrl.reader == reader && ctrl.active != active {
            ctrl.active = active;
            if !active {
                ctrl.strip_dirty = true;
            }
            wake_cv.notify_one();
        }
    }

    /// Update the tracked screen rectangle while active (takes effect on next poll).
    pub fn set_rect(&self, rect: CaptureRect) {
        self.aim()(rect);
    }

    /// Something that moves what is captured, for who does not own the engine.
    pub fn aim(&self) -> impl Fn(CaptureRect) + 'static {
        let sync = self.sync.clone();
        move |rect| sync.0.lock().unwrap().rect = rect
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

/// Windows keeps the last picture of a magnifier that is destroyed, some 2 MB each
/// time, and overruns its own buffer when one is resized. Each also has Direct3D devices of
/// its own. So there is one, which reads what is larger than that in parts.
///
/// It only looks at the screen once in some 16 ms. Asked again before that, it hands out the
/// picture of the place it was at before, so there is one part at a time.
struct MagState {
    host: HWND,
    lens: HWND,
    width: i32,
    /// The place of the last picture, and what that was like.
    last: Option<((i32, i32), u64)>,
    last_filter: Vec<(usize, bool)>,
    filter_hwnds: Vec<HWND>,
}

/// The size of its picture. It takes three times as much memory, and as long for a few rows as
/// for many. Most panels are smaller than this on most screens.
const WIDE: i32 = 1216;
const HIGH: i32 = 512;

/// The parts that a place is read in: left, top, width and height. That at the edge comes first.
fn parts(rect: CaptureRect, wide: i32, bottom: bool) -> Vec<(i32, i32, i32, i32)> {
    let (w, h) = (rect.w as i32, rect.h as i32);
    let mut all = Vec::new();
    for row in 0..h.div_euclid(HIGH) + i32::from(h % HIGH > 0) {
        let near = row * HIGH;
        let high = HIGH.min(h - near);
        let top = if bottom { h - near - high } else { near };
        for left in (0..w).step_by(wide as usize) {
            all.push((left, top, wide.min(w - left), high));
        }
    }
    all
}

/// What came of asking for a part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Got {
    Nothing,
    /// It is too early, and this was the picture before.
    Stale,
    Same,
    Changed,
}

impl MagState {
    fn new() -> Result<Self> {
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
            Ok(Self {
                host,
                lens: HWND::default(),
                width: 0,
                last: None,
                last_filter: Vec::new(),
                filter_hwnds: Vec::new(),
            })
        }
    }

    /// Makes the magnifier the first time, and again for a wider screen.
    fn ensure_width(&mut self, w: i32) -> Result<()> {
        if w <= self.width {
            return Ok(());
        }
        unsafe {
            if !self.lens.0.is_null() {
                let _ = DestroyWindow(self.lens);
                self.lens = HWND::default();
                self.width = 0;
                self.last_filter.clear();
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
                HIGH,
                Some(self.host),
                None,
                Some(instance.into()),
                None,
            )?;
            MagSetImageScalingCallback(self.lens, Some(receive_bgra)).ok()?;
        }
        self.width = w;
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

    /// Reads one of the [`parts`] of `rect` into the buffer of `feed`. With `sure` a picture like
    /// the one before is taken as well, as two places can look the same.
    fn capture(
        &mut self,
        rect: CaptureRect,
        (left, top, w, h): (i32, i32, i32, i32),
        sure: bool,
        hidden: &[usize],
        force_filter: bool,
        feed: &Arc<BackdropFeed>,
    ) -> Got {
        // All screens lie on one large plane, and the main one begins at its zero.
        let (first_x, first_y, all_w, all_h) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
                GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
            )
        };
        if self.ensure_width(WIDE.min(all_w)).is_err()
            || self.apply_filter(hidden, force_filter).is_err()
        {
            return Got::Nothing;
        }
        let (mag_w, mag_h) = (self.width, HIGH);
        let (x, y) = (rect.x + left, rect.y + top);
        let cap_x = x.clamp(first_x, first_x + (all_w - mag_w).max(0));
        let cap_y = y.clamp(first_y, first_y + (all_h - mag_h).max(0));
        let place = (cap_x, cap_y);
        BGRA_TARGET.with(|cell| {
            let mut target = cell.borrow_mut();
            target.feed = Some(feed.clone());
            (target.x, target.y, target.w, target.h) = (rect.x, rect.y, rect.w, rect.h);
            target.tile = (left, top, w, h);
            (target.off_x, target.off_y) = (x - cap_x, y - cap_y);
            (target.ok, target.changed, target.stale) = (false, false, false);
            let before = self.last.filter(|own| !sure && own.0 != place);
            target.before = before.map(|own| own.1);
        });
        let source_ok = unsafe {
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
        BGRA_TARGET.with(|cell| {
            let mut target = cell.borrow_mut();
            target.feed = None;
            if target.stale {
                return Got::Stale;
            }
            if !target.ok {
                return Got::Nothing;
            }
            self.last = Some((place, target.sum));
            // A frame the callback wrote is published even if the call reports failure.
            if target.changed || !source_ok {
                Got::Changed
            } else {
                Got::Same
            }
        })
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

/// How long a closed panel's buffer stays for a fade or morph to take its last frame.
const PANEL_LINGER: Duration = Duration::from_millis(150);
/// The menu comes when the button goes up, which can be a while after its picture.
const MENU_LINGER: Duration = Duration::from_secs(2);

impl BackdropFeed {
    fn let_go(&self) {
        let mut front = self.front.lock().unwrap();
        front.data = Vec::new();
        (front.w, front.h) = (0, 0);
    }

    fn publish(&self) {
        let mut front = self.front.lock().unwrap();
        front.generation = front.generation.wrapping_add(1).max(1);
        self.generation.store(front.generation, Ordering::Release);
    }
}

fn capture_thread(
    feeds: [Arc<BackdropFeed>; 3],
    sync: Arc<(Mutex<Control>, Condvar, Condvar)>,
    wakeup: Arc<dyn Fn() + Send + Sync>,
    init_tx: mpsc::SyncSender<Result<()>>,
) {
    let mut mag = match MagState::new() {
        Ok(mag) => {
            let _ = init_tx.send(Ok(()));
            mag
        }
        Err(e) => {
            let _ = init_tx.send(Err(e));
            return;
        }
    };

    let mut hidden_scratch: Vec<usize> = Vec::with_capacity(4);
    let (lock, wake_cv, done_cv) = &*sync;

    let mut previous_strip = false;
    let mut panel_buffer = false;
    let mut drop_panel_at: Option<Instant> = None;
    let mut drop_menu_at: Option<Instant> = None;
    let mut pass = Pass::default();
    loop {
        let (is_sync, sync_req, rect, strip, bottom, menu) = {
            let mut ctrl = lock.lock().unwrap();
            let mut due = false;
            loop {
                if ctrl.shutdown {
                    return;
                }
                if drop_menu_at.is_some_and(|at| Instant::now() >= at) {
                    feeds[2].let_go();
                    drop_menu_at = None;
                }
                if drop_panel_at.is_some_and(|at| Instant::now() >= at) {
                    feeds[0].let_go();
                    drop_panel_at = None;
                    panel_buffer = false;
                }
                let synchronous = ctrl.sync_req > ctrl.sync_done;
                if synchronous && let Some(rect) = ctrl.menu.take() {
                    hidden_scratch.clear();
                    hidden_scratch.extend_from_slice(&ctrl.hidden);
                    break (true, ctrl.sync_req, rect, false, ctrl.bottom, true);
                }
                let strip = !synchronous && !ctrl.active;
                if synchronous || (strip && ctrl.strip_dirty) || due {
                    hidden_scratch.clear();
                    hidden_scratch.extend_from_slice(&ctrl.hidden);
                    if strip {
                        ctrl.strip_dirty = false;
                    }
                    break (
                        synchronous,
                        ctrl.sync_req,
                        if strip { ctrl.strip } else { ctrl.rect },
                        strip,
                        ctrl.bottom,
                        false,
                    );
                }
                if strip && ctrl.strip.w == 0 && drop_panel_at.is_none() && drop_menu_at.is_none() {
                    ctrl = wake_cv.wait(ctrl).unwrap();
                } else {
                    // The parts of one picture follow each other as soon as they can.
                    let rests = strip && pass.next == 0;
                    let mut interval = Duration::from_millis(if rests { 100 } else { 16 });
                    if strip && let Some(at) = drop_panel_at {
                        interval = interval.min(at.saturating_duration_since(Instant::now()));
                    }
                    let (guard, timeout) = wake_cv.wait_timeout(ctrl, interval).unwrap();
                    ctrl = guard;
                    due = timeout.timed_out();
                }
            }
        };
        if menu {
            let ok = read_all(&mut mag, rect, bottom, &hidden_scratch, &feeds[2]);
            drop_menu_at = Some(Instant::now() + MENU_LINGER);
            let mut ctrl = lock.lock().unwrap();
            ctrl.sync_ok = ok;
            ctrl.sync_done = sync_req;
            done_cv.notify_all();
            continue;
        }
        let feed = &feeds[usize::from(strip)];
        // One feed keeps a buffer at a time; the idle desktop only reads the strip.
        if strip != previous_strip {
            if strip {
                if panel_buffer {
                    drop_panel_at.get_or_insert_with(|| Instant::now() + PANEL_LINGER);
                }
            } else {
                drop_panel_at = None;
                feeds[1].let_go();
            }
            previous_strip = strip;
        }
        let parts = parts(rect, WIDE, bottom);
        pass.go_to(rect, is_sync);
        let mut got = Got::Nothing;
        if let Some(part) = parts.get(pass.next) {
            let began = Instant::now();
            loop {
                let sure = pass.stale > 1 || began.elapsed() > PATIENCE;
                got = mag.capture(rect, *part, sure, &hidden_scratch, is_sync, feed);
                // Somebody waits for this one.
                if got != Got::Stale || !is_sync {
                    break;
                }
                thread::sleep(Duration::from_millis(1));
            }
        }
        panel_buffer |= !strip && matches!(got, Got::Same | Got::Changed);
        let bumped = pass.took(got, parts.len(), is_sync);
        if bumped {
            feed.publish();
        }

        if is_sync {
            let mut ctrl = lock.lock().unwrap();
            ctrl.sync_ok = matches!(got, Got::Same | Got::Changed);
            ctrl.sync_done = sync_req;
            done_cv.notify_all();
        } else if bumped {
            wakeup();
        }
    }
}

/// A context menu has no opening animation or polling to fill the rest later.
fn read_all(
    mag: &mut MagState,
    rect: CaptureRect,
    bottom: bool,
    hidden: &[usize],
    feed: &Arc<BackdropFeed>,
) -> bool {
    for part in parts(rect, WIDE, bottom) {
        let began = Instant::now();
        loop {
            let sure = began.elapsed() > PATIENCE;
            match mag.capture(rect, part, sure, hidden, true, feed) {
                Got::Nothing => return false,
                Got::Stale => thread::sleep(Duration::from_millis(1)),
                Got::Same | Got::Changed => break,
            }
        }
    }
    feed.publish();
    true
}

/// By then Windows has looked at the screen again.
const PATIENCE: Duration = Duration::from_millis(24);

/// Goes over the parts of a place again and again, one for each frame.
#[derive(Default)]
struct Pass {
    rect: CaptureRect,
    next: usize,
    /// The place is new, and some of it wasn't read yet.
    partly: bool,
    /// Something changed that nobody was told of.
    held: bool,
    /// How often the picture was the one before.
    stale: u32,
}

impl Pass {
    fn go_to(&mut self, rect: CaptureRect, is_sync: bool) {
        if self.rect != rect || is_sync {
            (self.rect, self.next, self.partly) = (rect, 0, self.rect != rect);
            self.stale = 0;
        }
    }

    /// Returns whether there is something new to draw. What is only partly read isn't shown,
    /// unless somebody waits for it.
    fn took(&mut self, got: Got, count: usize, is_sync: bool) -> bool {
        match got {
            Got::Stale => {
                self.stale += 1;
                return false;
            }
            Got::Nothing | Got::Same => {}
            Got::Changed => self.held = true,
        }
        self.stale = 0;
        self.next += 1;
        if self.next >= count {
            (self.next, self.partly) = (0, false);
        }
        if is_sync {
            // It was opened with this one, and the rest comes while it still grows.
            self.partly = false;
        }
        !self.partly && std::mem::take(&mut self.held)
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

    #[test]
    fn the_parts_cover_a_place_once_and_begin_at_the_bar() {
        for (w, h) in [(1216, 512), (700, 900), (2368, 118), (1300, 1025), (1, 1)] {
            for bottom in [true, false] {
                let rect = CaptureRect { x: 5, y: 9, w, h };
                let all = parts(rect, WIDE, bottom);
                let area: i32 = all.iter().map(|own| own.2 * own.3).sum();
                assert_eq!(area, (w * h) as i32);
                assert!(
                    all.iter()
                        .all(|own| own.0 >= 0 && own.1 >= 0 && own.2 > 0 && own.3 > 0)
                );
                let edge = if bottom {
                    all[0].1 + all[0].3
                } else {
                    all[0].1
                };
                assert_eq!(edge, if bottom { h as i32 } else { 0 });
            }
        }
        assert!(parts(CaptureRect::default(), WIDE, true).is_empty());
    }

    #[test]
    fn a_new_place_is_only_shown_once_all_of_it_was_read() {
        let (a, b) = (
            CaptureRect {
                x: 0,
                y: 0,
                w: 700,
                h: 900,
            },
            CaptureRect {
                x: 0,
                y: 0,
                w: 700,
                h: 950,
            },
        );
        let mut pass = Pass::default();
        // Somebody waits for the first part, and the rest follows.
        pass.go_to(a, true);
        assert!(pass.took(Got::Changed, 2, true));
        pass.go_to(a, false);
        assert_eq!(pass.next, 1);
        assert!(pass.took(Got::Changed, 2, false));
        assert!(!pass.took(Got::Same, 2, false));
        // It grows while it is open.
        pass.go_to(b, false);
        assert!(!pass.took(Got::Changed, 2, false), "half of it is missing");
        pass.go_to(b, false);
        assert!(!pass.took(Got::Stale, 2, false));
        assert_eq!(pass.next, 1, "it is asked for again");
        assert!(pass.took(Got::Same, 2, false), "both are there");
    }

    #[test]
    fn what_two_places_have_in_common_stays() {
        let feed = BackdropFeed::new();
        let mut front = feed.front.lock().unwrap();
        assert!(front.go_to(CaptureRect {
            x: 10,
            y: 10,
            w: 3,
            h: 2
        }));
        for (at, own) in front.data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *own = [at as u8 + 1; 4];
        }
        assert!(!front.go_to(CaptureRect {
            x: 10,
            y: 10,
            w: 3,
            h: 2
        }));
        assert!(front.go_to(CaptureRect {
            x: 9,
            y: 11,
            w: 3,
            h: 2
        }));
        let all: Vec<_> = front
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|own| own[0])
            .collect();
        assert_eq!(all, [0, 4, 5, 0, 0, 0]);
        // Far away there is nothing in common.
        front.go_to(CaptureRect {
            x: 900,
            y: 11,
            w: 2,
            h: 2,
        });
        assert!(front.data.iter().all(|own| *own == 0));
    }

    // The callback writes into the feed's one buffer and reports what changed.
    #[test]
    fn one_buffer_is_reused_and_notices_changes() {
        let feed = Arc::new(BackdropFeed::new());
        let mut src: Vec<u8> = (0..4 * 3 * 4).map(|i| i as u8).collect();
        let write = |src: &mut [u8],
                     rect: CaptureRect,
                     tile: (i32, i32, i32, i32),
                     off: (i32, i32),
                     (sw, sh): (u32, u32)| {
            BGRA_TARGET.with(|cell| {
                let mut target = cell.borrow_mut();
                target.feed = Some(feed.clone());
                (target.x, target.y, target.w, target.h) = (rect.x, rect.y, rect.w, rect.h);
                target.tile = tile;
                (target.off_x, target.off_y) = off;
                target.ok = false;
                target.changed = false;
            });
            let header = MAGIMAGEHEADER {
                width: sw,
                height: sh,
                stride: sw * 4,
                cbSize: sw as usize * sh as usize * 4,
                ..Default::default()
            };
            let ok = unsafe {
                receive_bgra(
                    HWND::default(),
                    src.as_mut_ptr().cast(),
                    header,
                    std::ptr::null_mut(),
                    MAGIMAGEHEADER::default(),
                    RECT::default(),
                    RECT::default(),
                    HRGN::default(),
                )
            }
            .as_bool();
            BGRA_TARGET.with(|cell| {
                let mut target = cell.borrow_mut();
                target.feed = None;
                (ok && target.ok, target.changed)
            })
        };
        const ALL: (i32, i32, i32, i32) = (0, 0, 1024, 512);
        let rect = CaptureRect {
            x: 10,
            y: 20,
            w: 4,
            h: 3,
        };

        // First frame: fills the buffer, alpha is made opaque.
        assert_eq!(write(&mut src, rect, ALL, (0, 0), (4, 3)), (true, true));
        let ptr = {
            let front = feed.front.lock().unwrap();
            assert_eq!((front.x, front.y, front.w, front.h), (10, 20, 4, 3));
            assert_eq!(front.data.len(), 4 * 3 * 4);
            assert_eq!(front.data[..4], [0, 1, 2, 255]);
            front.data.as_ptr()
        };

        // Same pixels in the same place: no change, same buffer.
        assert_eq!(write(&mut src, rect, ALL, (0, 0), (4, 3)), (true, false));
        assert_eq!(feed.front.lock().unwrap().data.as_ptr(), ptr);

        // One pixel differs.
        src[5] = 99;
        assert_eq!(write(&mut src, rect, ALL, (0, 0), (4, 3)), (true, true));
        assert_eq!(feed.front.lock().unwrap().data[5], 99);

        // Same pixels somewhere else: the frame moved.
        let moved = CaptureRect { x: 11, ..rect };
        assert_eq!(write(&mut src, moved, ALL, (0, 0), (4, 3)), (true, true));
        assert_eq!(feed.front.lock().unwrap().x, 11);

        // A smaller part replaces the buffer with one of exactly its size.
        let mut small = vec![7u8; 2 * 2 * 4];
        let part = CaptureRect {
            x: 0,
            y: 0,
            w: 2,
            h: 2,
        };
        assert_eq!(write(&mut small, part, ALL, (0, 0), (2, 2)), (true, true));
        {
            let front = feed.front.lock().unwrap();
            assert_eq!((front.w, front.h, front.data.len()), (2, 2, 16));
            assert!(front.data.as_ptr() != ptr);
        }
        assert_eq!(write(&mut small, part, ALL, (0, 0), (2, 2)), (true, false));

        // Outside the source the edge pixels are repeated.
        let mut tiny = vec![1u8, 2, 3, 4, 5, 6, 7, 8];
        assert_eq!(write(&mut tiny, rect, ALL, (-1, -1), (2, 1)), (true, true));
        let front = feed.front.lock().unwrap();
        assert_eq!(front.data[..4], [1, 2, 3, 255]);
        assert_eq!(front.data[4..8], [1, 2, 3, 255]);
        assert_eq!(front.data[8..12], [5, 6, 7, 255]);
        assert_eq!(front.data[16..20], [1, 2, 3, 255]);
        assert_eq!(front.data[front.data.len() - 4..], [5, 6, 7, 255]);
        drop(front);

        // A large part comes in tiles, which leave the others alone.
        let mut tile = vec![9u8; 2 * 3 * 4];
        assert_eq!(
            write(&mut tile, rect, (2, 0, 2, 3), (0, 0), (2, 3)),
            (true, true)
        );
        let front = feed.front.lock().unwrap();
        for row in front.data.as_chunks::<16>().0 {
            assert_eq!(
                row[4..8],
                if row[0] == 1 {
                    [1, 2, 3, 255]
                } else {
                    [5, 6, 7, 255]
                }
            );
            assert_eq!(row[8..], [9, 9, 9, 255, 9, 9, 9, 255]);
        }
    }

    #[test]
    #[ignore = "reads the desktop"]
    fn a_menu_leaves_the_picture_of_an_open_panel_alone() {
        let engine = BackdropEngine::spawn(Arc::new(|| {})).unwrap();
        let place = |feed: &BackdropFeed| {
            let front = feed.front.lock().unwrap();
            (front.x, front.y, front.w, front.h, front.data.len())
        };
        let panel = CaptureRect {
            x: 900,
            y: 40,
            w: 460,
            h: 700,
        };
        let menu = CaptureRect {
            x: 100,
            y: 200,
            w: 1300,
            h: 800,
        };
        engine.capture_now(Reader::Bar, panel, true).unwrap();
        for _ in 0..3 {
            let picture = engine.capture_menu(menu).unwrap();
            assert_eq!(picture, engine.menu_feed.latest_gen());
            assert_eq!(
                place(&engine.menu_feed),
                (100, 200, 1300, 800, 1300 * 800 * 4)
            );
            assert_eq!(place(&engine.feed), (900, 40, 460, 700, 460 * 700 * 4));
            // The panel goes on reading, and the menu may wait for the button to go up.
            thread::sleep(Duration::from_millis(400));
            assert_eq!(place(&engine.menu_feed).4, 1300 * 800 * 4);
        }
        let ctrl = engine.sync.0.lock().unwrap();
        assert!(ctrl.active && ctrl.reader == Reader::Bar && ctrl.rect == panel);
        drop(ctrl);
        thread::sleep(MENU_LINGER);
        assert_eq!(place(&engine.menu_feed).4, 0, "it is let go");
        assert_eq!(place(&engine.feed).4, 460 * 700 * 4);
    }

    #[test]
    #[ignore = "reads the desktop"]
    fn opening_panels_again_and_again_keeps_no_pictures() {
        use windows::Win32::System::{
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::GetCurrentProcess,
        };
        let held = || unsafe {
            let mut own = PROCESS_MEMORY_COUNTERS::default();
            let size = size_of_val(&own) as u32;
            GetProcessMemoryInfo(GetCurrentProcess(), &mut own, size).unwrap();
            own.PagefileUsage / (1 << 20)
        };
        let feeds = [Arc::new(BackdropFeed::new()), Arc::new(BackdropFeed::new())];
        let mut mag = MagState::new().unwrap();
        let mut open = |turn: u32| {
            for (strip, w, h) in [(true, 1200, 118), (false, 500 + turn % 5 * 40, 700)] {
                let rect = CaptureRect { x: 0, y: 0, w, h };
                let feed = &feeds[usize::from(strip)];
                for part in parts(rect, WIDE, true) {
                    assert!(mag.capture(rect, part, true, &[], true, feed) != Got::Nothing);
                }
            }
        };
        (0..5).for_each(&mut open);
        let before = held();
        (0..40).for_each(&mut open);
        let after = held();
        assert!(after < before + 12, "{before} MB became {after} MB");
    }

    // Two solid windows of ours, one above the other. Only the lower may appear.
    #[test]
    #[ignore = "opens two small windows on the desktop"]
    fn reads_through_the_excluded_window() -> Result<()> {
        if std::env::var_os("GLASS_MAY_CHANGE_WINDOWS").is_none() {
            return Ok(());
        }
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
