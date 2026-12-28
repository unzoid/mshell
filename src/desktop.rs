use crate::{
    appbar::{self, Edge, Reservation},
    backdrop::{BackdropEngine, CaptureRect, Reader},
    composition::{Display, Layer},
    controls::{Shape, Status, Widget},
    dock, live,
    menu::*,
    motion,
    overlay::{FrameSource, StaticBackdrop},
    paint::{self, Fonts},
    prefs, reference,
    rightclick::{ASKED, Clicks},
    spotlight::{self, Spotlight, SpotlightAnchor, SpotlightConfig, SpotlightShellAction},
    stage::{self, LiveSpec, MorphSpec, Stage, StageConfig},
    system::{self, Command, Worker},
    widgets::Widgets,
};
use anyhow::{Result, bail, ensure};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use uiui::glass::GlassMaterial;
use windows::Win32::{
    Foundation::*,
    Graphics::{
        Direct3D11::ID3D11Device,
        Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo},
        Gdi::*,
    },
    System::{
        DataExchange::{AddClipboardFormatListener, RemoveClipboardFormatListener},
        LibraryLoader::GetModuleHandleW,
        SystemInformation::GetLocalTime,
        WinRT::*,
    },
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, Shell::ShellExecuteW, WindowsAndMessaging::*},
};
use windows::core::*;

const DISMISS: u32 = WM_APP + 1;
const RESIZE: u32 = WM_APP + 2;
const CANCEL_PRESS: u32 = WM_APP + 4;
const BACKDROP_UPDATED: u32 = WM_APP + 5;
const MORPH_DONE: u32 = WM_APP + 6;
const REPOSITION: u32 = WM_APP + 7;
const SPOTLIGHT_VISIBILITY: u32 = WM_APP + 8;
const SPOTLIGHT_ACTION: u32 = WM_APP + 9;
const SPOTLIGHT_OPEN_INITIAL: u32 = WM_APP + 10;
const SPOTLIGHT_HIDE: u32 = WM_APP + 11;
const CLICKS: u32 = WM_APP + 12;
const SINK: u32 = WM_APP + 13;
const _: () = assert!(SINK < appbar::NOTIFY);

const HOTKEY_SPOTLIGHT: i32 = 1;

fn encode_spotlight_action(action: SpotlightShellAction) -> usize {
    match action {
        SpotlightShellAction::ToggleDarkMode => 0,
        SpotlightShellAction::ToggleTaskbarAutoHide => 1,
        SpotlightShellAction::ToggleFocus => 2,
        SpotlightShellAction::ToggleNightLight => 3,
        SpotlightShellAction::ToggleWifi => 4,
        SpotlightShellAction::ToggleBluetooth => 5,
        SpotlightShellAction::ToggleMute => 6,
    }
}

fn decode_spotlight_action(code: usize) -> Option<SpotlightShellAction> {
    Some(match code {
        0 => SpotlightShellAction::ToggleDarkMode,
        1 => SpotlightShellAction::ToggleTaskbarAutoHide,
        2 => SpotlightShellAction::ToggleFocus,
        3 => SpotlightShellAction::ToggleNightLight,
        4 => SpotlightShellAction::ToggleWifi,
        5 => SpotlightShellAction::ToggleBluetooth,
        6 => SpotlightShellAction::ToggleMute,
        _ => return None,
    })
}

const CLASS: PCWSTR = w!("GlassShell.Bar");
const PREVIEW: PCWSTR = w!("GlassShell.Preview");
const PREVIEW_TITLE: PCWSTR = w!("Glass Shell Preview");
const SCENE: PCWSTR = w!("GlassShell.Scene");

const TICK: usize = 1;
const CHECK: usize = 2;
/// Spotlight closed a while ago, and lets go of what it drew with.
const REST: usize = 3;
const MOUSE_LEAVE: u32 = 0x02a3;

struct AppRuntime {
    shell: Shell,
    scene: Option<(HWND, Display, Layer)>,
    verify: bool,
    phase: u32,
    demo: bool,
    hotkey_registered: bool,
    clipboard_listening: bool,
    error: Rc<RefCell<Option<anyhow::Error>>>,
    queue: Option<windows::System::DispatcherQueueController>,
    ro_init: bool,
}

thread_local! {
    static RUNTIME: RefCell<Option<AppRuntime>> = const { RefCell::new(None) };
}

/// Tear down all shell WinRT/D3D11/Win32 resources while the GPUI message loop
/// and COM/STA (`OleInitialize`) are still active, preventing exit-time `0x87a` crashes.
fn shutdown_runtime() {
    let rt = RUNTIME.with(|cell| cell.borrow_mut().take());
    let Some(mut rt) = rt else {
        return;
    };
    dock::close();
    let hwnd = rt.shell.hwnd;
    let scene_hwnd = rt.scene.as_ref().map(|s| s.0);
    let hotkey_registered = rt.hotkey_registered;
    let clipboard_listening = rt.clipboard_listening;
    if let Some(spotlight) = rt.shell.spotlight.take() {
        spotlight.close_and_cleanup();
    }
    let _ = rt.shell.stage.hide();
    // Drop Shell (BackdropEngine, Display/Compositor, Reservation) and scene Display
    // before destroying windows and shutting down DispatcherQueue / WinRT.
    let queue = rt.queue.take();
    let ro_init = rt.ro_init;
    drop(rt);
    unsafe {
        if !hwnd.0.is_null() && IsWindow(Some(hwnd)).as_bool() {
            if hotkey_registered {
                let _ = UnregisterHotKey(Some(hwnd), HOTKEY_SPOTLIGHT);
            }
            if clipboard_listening {
                let _ = RemoveClipboardFormatListener(hwnd);
            }
            let _ = DestroyWindow(hwnd);
        }
        if let Some(scene) = scene_hwnd
            && !scene.0.is_null()
            && IsWindow(Some(scene)).as_bool()
        {
            let _ = DestroyWindow(scene);
        }
    }
    drop(queue);
    if ro_init {
        unsafe {
            RoUninitialize();
        }
    }
}

fn display_refresh_hz() -> f64 {
    unsafe {
        let mut timing = DWM_TIMING_INFO {
            cbSize: size_of::<DWM_TIMING_INFO>() as u32,
            ..Default::default()
        };
        if DwmGetCompositionTimingInfo(HWND::default(), &mut timing).is_ok()
            && timing.rateRefresh.uiDenominator > 0
            && timing.rateRefresh.uiNumerator > 0
        {
            return f64::from(timing.rateRefresh.uiNumerator)
                / f64::from(timing.rateRefresh.uiDenominator);
        }
        let mut dm = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        if EnumDisplaySettingsW(None, ENUM_CURRENT_SETTINGS, &mut dm).as_bool()
            && dm.dmDisplayFrequency > 0
        {
            return f64::from(dm.dmDisplayFrequency);
        }
    }
    60.0
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        appbar::notify(hwnd, msg, w, l, RESIZE);
        if msg == appbar::NOTIFY {
            // Explorer may call back synchronously during a layout change.
            // Close after that update and never reopen on exit from fullscreen.
            if w.0 as u32 == windows::Win32::UI::Shell::ABN_FULLSCREENAPP && l.0 != 0 {
                let _ = PostMessageW(Some(hwnd), SPOTLIGHT_HIDE, WPARAM(0), LPARAM(0));
            }
            return LRESULT(0);
        }
        match msg {
            WM_CLOSE => {
                shutdown_runtime();
                PostQuitMessage(0);
                return LRESULT(0);
            }
            WM_ACTIVATE if w.0 & 0xffff == WA_INACTIVE as usize => {
                let _ = PostMessageW(Some(hwnd), DISMISS, WPARAM(0), LPARAM(0));
            }
            WM_CANCELMODE | WM_CAPTURECHANGED => {
                let _ = PostMessageW(Some(hwnd), CANCEL_PRESS, WPARAM(0), LPARAM(0));
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                let _ = PostMessageW(Some(hwnd), RESIZE, WPARAM(0), LPARAM(0));
            }
            WM_SETTINGCHANGE if w.0 == SPI_SETDESKWALLPAPER.0 as usize => {
                let _ = PostMessageW(Some(hwnd), prefs::CHANGED, WPARAM(0), LPARAM(0));
            }
            WM_MOVE => {
                let _ = PostMessageW(Some(hwnd), REPOSITION, WPARAM(0), LPARAM(0));
            }
            WM_DESTROY => PostQuitMessage(0),
            WM_ERASEBKGND => return LRESULT(1),
            _ => {}
        }

        // Dispatch shell-owned events directly from GPUI's native message loop.
        let handled = matches!(
            msg,
            WM_LBUTTONDOWN
                | WM_LBUTTONUP
                | WM_MOUSEMOVE
                | WM_RBUTTONDOWN
                | MOUSE_LEAVE
                | CANCEL_PRESS
                | DISMISS
                | system::UPDATED
                | WM_KEYDOWN
                | WM_HOTKEY
                | WM_CLIPBOARDUPDATE
                | WM_TIMER
                | RESIZE
                | BACKDROP_UPDATED
                | MORPH_DONE
                | REPOSITION
                | SPOTLIGHT_VISIBILITY
                | SPOTLIGHT_ACTION
                | SPOTLIGHT_OPEN_INITIAL
                | SPOTLIGHT_HIDE
                | prefs::CHANGED
                | CLICKS
                | SINK
        );
        if handled {
            let mut action_to_run: Option<(HWND, Action)> = None;
            let mut fatal_err: Option<anyhow::Error> = None;
            let mut should_quit = false;

            RUNTIME.with(|cell| {
                let Ok(mut guard) = cell.try_borrow_mut() else {
                    return;
                };
                let Some(rt) = guard.as_mut() else {
                    return;
                };

                if rt.scene.as_ref().is_some_and(|s| s.0 == hwnd) {
                    if msg == WM_LBUTTONDOWN {
                        let _ = PostMessageW(Some(rt.shell.hwnd), DISMISS, WPARAM(0), LPARAM(0));
                    }
                    return;
                }
                if hwnd != rt.shell.hwnd {
                    return;
                }

                // Coalesce bursts of WM_MOUSEMOVE during active drags so high-polling
                // mice never starve the 480 Hz GPUI compositor. Leave non-drag moves
                // uncoalesced so title-bar hover sequences (and --verify phase 5) stay exact.
                let mut l = l;
                if msg == WM_MOUSEMOVE && rt.shell.pressed {
                    let mut next = MSG::default();
                    while PeekMessageW(&mut next, Some(hwnd), WM_MOUSEMOVE, WM_MOUSEMOVE, PM_REMOVE)
                        .as_bool()
                    {
                        l = next.lParam;
                    }
                }

                let res: Result<()> = (|| {
                    match msg {
                        BACKDROP_UPDATED => {
                            if let Some(spotlight) = &rt.shell.spotlight
                                && spotlight.is_open()
                            {
                                spotlight.backdrop_changed();
                            } else {
                                rt.shell.stage.backdrop_changed();
                            }
                            dock::backdrop_changed();
                        }
                        MORPH_DONE => {
                            if rt.shell.state.open.is_some() {
                                rt.shell.set_backdrop_polling(true);
                            }
                        }
                        prefs::CHANGED => rt.shell.look_again(),
                        SINK => {
                            if let Some(widgets) = &rt.shell.widgets {
                                widgets.sink();
                            }
                        }
                        REPOSITION => {
                            rt.shell.reposition_overlay()?;
                        }
                        WM_HOTKEY if w.0 as i32 == HOTKEY_SPOTLIGHT => {
                            rt.shell.toggle_spotlight(true)?;
                        }
                        WM_CLIPBOARDUPDATE => {
                            if let Some(spotlight) = &rt.shell.spotlight {
                                spotlight.on_clipboard_update();
                            }
                        }
                        SPOTLIGHT_VISIBILITY => {
                            rt.shell.on_spotlight_visibility(w.0 != 0)?;
                        }
                        SPOTLIGHT_ACTION => {
                            if let Some(action) = decode_spotlight_action(w.0) {
                                rt.shell.handle_spotlight_action(action);
                            }
                        }
                        SPOTLIGHT_HIDE if rt.shell.state.spotlight_open => {
                            rt.shell.dismiss_spotlight()
                        }
                        SPOTLIGHT_OPEN_INITIAL => {
                            rt.shell.open_spotlight(false)?;
                        }
                        RESIZE if !rt.demo => {
                            rt.shell.state.focus(None);
                            rt.shell.width = GetSystemMetrics(SM_CXSCREEN);
                            rt.shell.scale = GetDpiForWindow(hwnd) as f32 / 96.;
                            rt.shell.bar = None;
                            rt.shell.layout_changed(false)?;
                            rt.shell.reposition_spotlight()?;
                            rt.shell.show_widgets();
                        }
                        CLICKS if w.0 == ASKED && rt.shell.clicks.is_some() => {
                            rt.shell.open_spotlight(true)?
                        }
                        CLICKS => rt.shell.hear_click(w.0),
                        WM_TIMER if w.0 == CLICKS as usize => {
                            if let Some(clicks) = &rt.shell.clicks {
                                clicks.watch();
                            }
                        }
                        WM_TIMER if w.0 == REST => {
                            let _ = KillTimer(Some(hwnd), REST);
                            if let Some(spotlight) = &rt.shell.spotlight {
                                spotlight.rest();
                            }
                        }
                        WM_TIMER if w.0 == CHECK => {
                            if let Some((back, _, layer)) = &rt.scene {
                                let phase = rt.phase;
                                rt.phase += 1;
                                if check(&mut rt.shell, *back, layer, phase)? {
                                    should_quit = true;
                                }
                            }
                        }
                        WM_TIMER if w.0 == TICK => {
                            if let Some(widgets) = &rt.shell.widgets {
                                widgets.tick(rt.shell.state.bar());
                            }
                            if rt.shell.state.open.is_some_and(Menu::is_panel) {
                                rt.shell.poll();
                            }
                            let time = now(rt.shell.state.seconds);
                            if time != rt.shell.time {
                                rt.shell.time = time;
                                rt.shell.update_bar()?;
                            }
                        }
                        WM_LBUTTONDOWN
                        | WM_LBUTTONUP
                        | WM_MOUSEMOVE
                        | WM_RBUTTONDOWN
                        | MOUSE_LEAVE
                        | CANCEL_PRESS
                        | DISMISS
                        | system::UPDATED
                        | WM_KEYDOWN => {
                            if let Some(action) = rt.shell.event(msg, w, l)? {
                                if rt.verify {
                                    bail!("unexpected action in verification");
                                }
                                action_to_run = Some((hwnd, action));
                            }
                        }
                        _ => {}
                    }
                    Ok(())
                })();

                if let Err(err) = res {
                    if rt.verify {
                        *rt.error.borrow_mut() = Some(err);
                        should_quit = true;
                    } else {
                        fatal_err = Some(err);
                    }
                }
            });

            if let Some(err) = fatal_err {
                eprintln!("{err}");
            }
            if should_quit {
                shutdown_runtime();
                PostQuitMessage(0);
            } else if let Some((hwnd, action)) = action_to_run
                && let Err(e) = run_action(hwnd, action)
            {
                eprintln!("{e}");
            }
        }

        DefWindowProcW(hwnd, msg, w, l)
    }
}

fn now(seconds: bool) -> String {
    let t = unsafe { GetLocalTime() };
    clock(
        t.wDayOfWeek,
        t.wMonth,
        t.wDay,
        t.wHour,
        t.wMinute,
        seconds.then_some(t.wSecond),
    )
}

enum Host {
    // Keep every preview visual under the same native title bar and lifetime.
    Preview {
        pixels: tiny_skia::Pixmap,
        _wallpaper: Layer,
        backdrop: Arc<StaticBackdrop>,
    },
    Desktop {
        backdrop: Option<Rc<BackdropEngine>>,
    },
}

struct Shell {
    hwnd: HWND,
    verify: bool,
    reservation: Option<Reservation>,
    width: i32,
    scale: f32,
    fonts: Fonts,
    bar: Option<Layer>,
    stage: Stage,
    clicks: Option<Clicks>,
    widgets: Option<Widgets>,
    spotlight: Option<Spotlight>,
    spotlight_last_dismiss: Option<Instant>,
    host: Host,
    display: Display,
    state: State,
    layout: Layout,
    // The panel on the screen, which a morph starts from.
    shown: Option<Panel>,
    // Control Center module that opened the current detail panel.
    expanded_module: Option<Widget>,
    // Currently active live control (Slider or Switch) and hover hint in Stage.
    live_id: Option<Widget>,
    live_kind: Option<live::Kind>,
    hover_id: Option<Widget>,
    released_switch: Option<Widget>,
    time: String,
    pressed: bool,
    // The pointer across the open panel, in points.
    pointer: f32,
    worker: Option<Worker>,
}

impl Shell {
    #[allow(clippy::too_many_arguments)]
    fn new(
        hwnd: HWND,
        width: i32,
        scale: f32,
        macbook: bool,
        reserve: bool,
        demo: bool,
        verify: bool,
        preview_height: Option<i32>,
        spotlight_preview: bool,
        stage: Stage,
        device: Option<ID3D11Device>,
    ) -> Result<Self> {
        let mut state = State {
            macbook,
            ..Default::default()
        };
        if demo {
            state.controls.sample = true;
            state.controls.status = Status::sample();
        }
        let fonts = Fonts::new();
        let layout = Layout::new(&state, width as f32 / scale);
        let display = match device {
            Some(dev) => Display::new_with_device(hwnd, dev)?,
            None => Display::new(hwnd)?,
        };
        stage.set_owner(hwnd);

        let window = stage.take_spotlight_window().filter(|_| !verify);
        let spotlight = if let Some(window) = window {
            let hwnd_raw = hwnd.0 as usize;
            let on_visibility: Arc<dyn Fn(bool) + Send + Sync> = Arc::new(move |open| unsafe {
                let _ = PostMessageW(
                    Some(HWND(hwnd_raw as *mut _)),
                    SPOTLIGHT_VISIBILITY,
                    WPARAM(usize::from(open)),
                    LPARAM(0),
                );
            });
            let on_action: Arc<dyn Fn(SpotlightShellAction) + Send + Sync> =
                Arc::new(move |action| unsafe {
                    let _ = PostMessageW(
                        Some(HWND(hwnd_raw as *mut _)),
                        SPOTLIGHT_ACTION,
                        WPARAM(encode_spotlight_action(action)),
                        LPARAM(0),
                    );
                });
            match Spotlight::open(
                window,
                SpotlightConfig {
                    demo,
                    scale,
                    owner: hwnd,
                    on_visibility,
                    on_action,
                },
            ) {
                Ok(sp) => Some(sp),
                Err(err) => {
                    eprintln!("Spotlight initialization failed: {err}");
                    None
                }
            }
        } else {
            None
        };

        let host = if let Some(height) = preview_height {
            display.size(width, height)?;
            let pixels = if spotlight_preview {
                reference::preview_backdrop(width as u32, height as u32, scale)
            } else {
                reference::backdrop(width as u32, height as u32, scale)
            };
            let layer = display.layer(0, 0, &pixels, None)?;
            let backdrop = Arc::new(StaticBackdrop::new(width as u32, height as u32, &pixels));
            let source: Arc<dyn FrameSource> = backdrop.clone();
            stage.set_backdrop(Some(source.clone()));
            if let Some(sp) = &spotlight {
                sp.set_backdrop(Some(source));
            }
            Host::Preview {
                pixels,
                _wallpaper: layer,
                backdrop,
            }
        } else {
            Host::Desktop { backdrop: None }
        };

        let mut this = Self {
            host,
            stage,
            clicks: None,
            widgets: None,
            spotlight,
            spotlight_last_dismiss: None,
            hwnd,
            verify,
            reservation: if reserve {
                Some(Reservation::register(hwnd, Edge::Top)?)
            } else {
                None
            },
            width,
            scale,
            fonts,
            bar: None,
            display,
            state,
            layout,
            shown: None,
            expanded_module: None,
            live_id: None,
            live_kind: None,
            hover_id: None,
            released_switch: None,
            time: now(false),
            pressed: false,
            pointer: 0.,
            worker: (!demo).then(|| Worker::new(hwnd)),
        };
        if !demo {
            prefs::listen(hwnd);
        }
        this.watch_backdrop();
        if !demo && !verify && preview_height.is_none() {
            this.replace_menus(prefs::get().right_click);
            this.show_widgets();
        }
        this.layout_changed(false)?;
        Ok(this)
    }

    fn replace_menus(&mut self, enabled: bool) {
        if !enabled {
            self.clicks = None;
        } else if self.clicks.is_none() {
            self.clicks = Clicks::new(self.stage.app(), self.hwnd, CLICKS)
                .inspect_err(|err| eprintln!("Windows keeps its menus: {err}"))
                .ok();
        }
    }

    fn show_widgets(&mut self) {
        // Only the shell itself listens, and not a preview.
        let wanted = self.worker.is_some() && !self.verify && prefs::get().widgets;
        if !wanted {
            self.widgets = None;
            return;
        }
        let hwnd = self.hwnd.0 as usize;
        let widgets = self.widgets.get_or_insert_with(|| {
            Widgets::new(self.stage.app(), move || unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as _)), SINK, WPARAM(0), LPARAM(0));
            })
        });
        widgets.renew(self.state.bar());
    }

    fn hear_click(&self, w: usize) {
        if let (Some(clicks), Host::Desktop { backdrop }) = (&self.clicks, &self.host)
            && clicks.hear(w, backdrop.as_deref(), self.spotlight.is_some())
        {
            // The click was held back, so nothing else tells them of it.
            dock::dismiss();
            for close in [DISMISS, SPOTLIGHT_HIDE] {
                unsafe {
                    let _ = PostMessageW(Some(self.hwnd), close, WPARAM(0), LPARAM(0));
                }
            }
        }
    }

    fn max_overlay_size(&self) -> (i32, i32) {
        let px = |v: f32| (v * self.scale).round() as i32;
        let pad = (crate::glass::MARGIN * self.scale).round() as i32;
        (
            px(320.) + 2 * pad,
            px(Menu::Control.height() + CONTROL_GAP) + 2 * pad,
        )
    }

    fn hidden_hwnds(&self) -> Vec<HWND> {
        let mut hwnds = vec![self.hwnd, self.stage.hwnd()];
        if let Some(spotlight) = &self.spotlight {
            hwnds.push(spotlight.hwnd());
        }
        hwnds
    }

    fn watch_backdrop(&mut self) {
        let hidden = self.hidden_hwnds();
        if let Host::Desktop { backdrop } = &mut self.host {
            let hwnd_raw = self.hwnd.0 as usize;
            let wakeup: Arc<dyn Fn() + Send + Sync> = Arc::new(move || unsafe {
                let _ = PostMessageW(
                    Some(HWND(hwnd_raw as *mut _)),
                    BACKDROP_UPDATED,
                    WPARAM(0),
                    LPARAM(0),
                );
            });
            *backdrop = BackdropEngine::spawn(wakeup)
                .inspect_err(|e| eprintln!("Live refraction is unavailable: {e}"))
                .map(Rc::new)
                .ok();
            if let Some(engine) = backdrop.as_ref() {
                engine.set_hidden(&hidden);
                engine.begin_at(false);
                let feed: Arc<dyn FrameSource> = engine.feed();
                self.stage.set_backdrop(Some(feed.clone()));
                if let Some(spotlight) = &self.spotlight {
                    spotlight.set_backdrop(Some(feed));
                }
            } else {
                self.stage.set_backdrop(None);
                if let Some(spotlight) = &self.spotlight {
                    spotlight.set_backdrop(None);
                }
            }
        }
    }

    /// Somebody chose another look for the shell.
    fn look_again(&mut self) {
        self.stage.look_again();
        if let Some(spotlight) = &self.spotlight {
            spotlight.look_again();
        }
        self.replace_menus(prefs::get().right_click);
        self.show_widgets();
        crate::appearance::renew(self.stage.app());
    }

    fn spotlight_anchor(&self) -> SpotlightAnchor {
        match &self.host {
            Host::Preview { pixels, .. } => {
                let mut origin = POINT::default();
                unsafe {
                    let _ = ClientToScreen(self.hwnd, &mut origin);
                }
                spotlight::overlay_bounds(
                    origin.x,
                    origin.y,
                    pixels.width() as i32,
                    pixels.height() as i32,
                    self.scale,
                )
            }
            Host::Desktop { .. } => {
                let (cx, cy, cw, ch) = unsafe {
                    let monitor = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTOPRIMARY);
                    let mut info = MONITORINFO {
                        cbSize: size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    if GetMonitorInfoW(monitor, &mut info).as_bool() {
                        let r = info.rcMonitor;
                        (r.left, r.top, r.right - r.left, r.bottom - r.top)
                    } else {
                        (
                            0,
                            0,
                            GetSystemMetrics(SM_CXSCREEN),
                            GetSystemMetrics(SM_CYSCREEN),
                        )
                    }
                };
                spotlight::overlay_bounds(cx, cy, cw, ch, self.scale)
            }
        }
    }

    fn prepare_spotlight_backdrop(&self, anchor: SpotlightAnchor, poll: bool) {
        match &self.host {
            Host::Preview {
                pixels, backdrop, ..
            } => {
                let mut origin = POINT::default();
                unsafe {
                    let _ = ClientToScreen(self.hwnd, &mut origin);
                }
                backdrop.set_region(
                    pixels,
                    anchor.screen_x - origin.x,
                    anchor.screen_y - origin.y,
                    anchor.width as u32,
                    anchor.height as u32,
                );
            }
            Host::Desktop { backdrop } => {
                if let Some(engine) = backdrop {
                    let rect = CaptureRect {
                        x: anchor.screen_x,
                        y: anchor.screen_y,
                        w: anchor.width as u32,
                        h: anchor.height as u32,
                    };
                    let _ = engine.capture_now(Reader::Bar, rect, poll);
                }
            }
        }
    }

    fn open_spotlight(&mut self, chat: bool) -> Result<()> {
        if self.spotlight.is_none() {
            return Ok(());
        }
        if self.state.open.is_some() {
            let old = self.state.clone();
            self.state.focus(None);
            self.sync(&old, false)?;
        }
        self.spotlight_last_dismiss = None;
        dock::dismiss();
        let anchor = self.spotlight_anchor();
        self.prepare_spotlight_backdrop(anchor, true);
        if let Some(spotlight) = &self.spotlight {
            if chat {
                spotlight.show_chat(anchor)?;
            } else {
                spotlight.show(anchor)?;
                unsafe {
                    let _ = SetForegroundWindow(spotlight.hwnd());
                }
            }
        }
        if !self.state.spotlight_open {
            self.state.spotlight_open = true;
            self.update_bar()?;
        }
        Ok(())
    }

    fn dismiss_spotlight(&mut self) {
        if let Some(spotlight) = &self.spotlight
            && spotlight.is_open()
        {
            let _ = spotlight.dismiss();
        }
        if self.state.open.is_none() {
            self.set_backdrop_polling(false);
        }
        if self.state.spotlight_open {
            self.state.spotlight_open = false;
            let _ = self.update_bar();
        }
    }

    fn toggle_spotlight(&mut self, from_hotkey: bool) -> Result<()> {
        let Some(spotlight) = &self.spotlight else {
            return Ok(());
        };
        if spotlight.is_open() {
            spotlight.fold();
            return Ok(());
        }
        if !from_hotkey
            && self
                .spotlight_last_dismiss
                .take()
                .is_some_and(|t| t.elapsed() < Duration::from_millis(250))
        {
            return Ok(());
        }
        self.open_spotlight(false)
    }

    fn reposition_spotlight(&self) -> Result<()> {
        let Some(spotlight) = &self.spotlight else {
            return Ok(());
        };
        if !spotlight.is_open() {
            return Ok(());
        }
        let anchor = self.spotlight_anchor();
        match &self.host {
            Host::Preview {
                pixels, backdrop, ..
            } => {
                let mut origin = POINT::default();
                unsafe {
                    let _ = ClientToScreen(self.hwnd, &mut origin);
                }
                backdrop.set_region(
                    pixels,
                    anchor.screen_x - origin.x,
                    anchor.screen_y - origin.y,
                    anchor.width as u32,
                    anchor.height as u32,
                );
            }
            Host::Desktop {
                backdrop: Some(engine),
            } => {
                engine.set_rect(CaptureRect {
                    x: anchor.screen_x,
                    y: anchor.screen_y,
                    w: anchor.width as u32,
                    h: anchor.height as u32,
                });
            }
            Host::Desktop { backdrop: None } => {}
        }
        spotlight.reposition(anchor)
    }

    fn on_spotlight_visibility(&mut self, open: bool) -> Result<()> {
        if !open {
            self.spotlight_last_dismiss = Some(Instant::now());
            unsafe {
                SetTimer(Some(self.hwnd), REST, 10_000, None);
            }
            if self.state.open.is_none() {
                self.set_backdrop_polling(false);
            }
        }
        if self.state.spotlight_open != open {
            self.state.spotlight_open = open;
            self.update_bar()?;
        }
        Ok(())
    }

    fn handle_spotlight_action(&mut self, action: SpotlightShellAction) {
        let widget = match action {
            SpotlightShellAction::ToggleDarkMode => Widget::DarkMode,
            SpotlightShellAction::ToggleTaskbarAutoHide => Widget::Taskbar,
            SpotlightShellAction::ToggleFocus => Widget::Focus,
            SpotlightShellAction::ToggleNightLight => Widget::NightShift,
            SpotlightShellAction::ToggleWifi => Widget::WifiSwitch,
            SpotlightShellAction::ToggleBluetooth => Widget::BluetoothSwitch,
            SpotlightShellAction::ToggleMute => Widget::Mute,
        };
        self.state.controls.status.simulate(widget);
        if let Some(worker) = &mut self.worker {
            worker.send(Command::Press(widget));
        }
    }

    fn set_backdrop_polling(&self, active: bool) {
        if let Host::Desktop {
            backdrop: Some(engine),
        } = &self.host
        {
            engine.set_active(Reader::Bar, active);
        }
    }

    /// Overlay bounds in shell-local physical pixels `(x0, y0, w, h)` and the
    /// panel's logical offset `(margin_x, margin_y)` inside the overlay.
    fn overlay_rect(&self, p: Panel) -> (i32, i32, i32, i32, f32, f32) {
        let scale = self.scale;
        let px = |v: f32| (v * scale).round() as i32;
        let pad = (crate::glass::MARGIN * scale).round() as i32;
        let (x0, y0, w, h) = if self.state.tab() == Some(Menu::Control) {
            let left = self.width - px(320.) - pad;
            let top = px(self.state.bar()) - pad;
            let (w, h) = self.max_overlay_size();
            (left, top, w, h)
        } else {
            let left = px(p.x) - pad;
            let top = px(p.y) - pad;
            let w = px(p.menu.width()) + 2 * pad;
            let h = px(p.menu.height()) + 2 * pad;
            (left, top, w, h)
        };
        let margin_x = (px(p.x) - x0) as f32 / scale;
        let margin_y = (px(p.y) - y0) as f32 / scale;
        (x0, y0, w, h, margin_x, margin_y)
    }

    fn reposition_overlay(&self) -> Result<()> {
        self.reposition_spotlight()?;
        let Some(p) = self.layout.panel else {
            return Ok(());
        };
        if self.state.open.is_none() {
            return Ok(());
        }
        let (x0, y0, w, h, margin_x, margin_y) = self.overlay_rect(p);
        let mut origin = POINT::default();
        unsafe {
            ClientToScreen(self.hwnd, &mut origin).ok()?;
        }
        self.stage.set_rect(
            origin.x + x0,
            origin.y + y0,
            w,
            h,
            margin_x,
            margin_y,
            self.scale,
        )?;
        if let Host::Desktop {
            backdrop: Some(engine),
        } = &self.host
        {
            engine.set_rect(CaptureRect {
                x: origin.x + x0,
                y: origin.y + y0,
                w: w as u32,
                h: h as u32,
            });
        }
        Ok(())
    }

    fn paint_popup_ink(&self, menu: Menu) -> tiny_skia::Pixmap {
        // Detail panels with an active GPU live control leave out the static
        // slider/switch from foreground ink so only the live GPU layer draws it.
        if self.state.controls.live(menu, None).is_some() {
            let mut state = self.state.clone();
            state.controls.bare = true;
            paint::popup(menu, &state, &self.fonts, self.scale)
        } else {
            paint::popup(menu, &self.state, &self.fonts, self.scale)
        }
    }

    fn update_hover(&mut self, animate: bool) -> Result<()> {
        let id = self
            .state
            .controls
            .drag
            .or_else(|| self.state.widget())
            .map(Widget::module)
            .filter(|id| id.expands() && !self.state.controls.editing);
        let changed = self.hover_id != id;
        self.hover_id = id;
        let Some(id) = id else {
            if changed {
                self.stage.set_hover_hint(None, animate)?;
            }
            return Ok(());
        };
        // Live GPU slider handles the thumb; hover hint draws only the chevron.
        let hint = paint::hover(id, &self.state, &self.fonts, self.scale, false);
        match hint {
            Some((top, image)) => {
                self.stage
                    .set_hover_hint(Some((top, &image)), animate && changed)?;
            }
            None if changed => {
                self.stage.set_hover_hint(None, animate)?;
            }
            None => {}
        }
        Ok(())
    }

    fn morph(&mut self, module: Widget, panel: Panel, opening: bool, from: f32) -> Result<()> {
        let Some(slot) = self.state.controls.slot(module) else {
            return Ok(());
        };
        let center = Panel {
            x: self.width as f32 / self.scale - CONTROL_GAP - Menu::Control.width(),
            y: self.state.bar() + CONTROL_GAP,
            menu: Menu::Control,
        };
        let scale = self.scale;
        let px = |v: f32| (v * scale).round() as i32;

        let mut control_state = self.state.clone();
        control_state.open = Some(Menu::Control);
        control_state.selected = None;
        if opening {
            control_state.select_widget(module);
        }
        let mut other_ink = paint::popup(Menu::Control, &control_state, &self.fonts, scale);
        let tile = crate::controls::TILES[slot];

        let mut tile_ink = other_ink
            .clone_rect(
                tiny_skia::IntRect::from_xywh(
                    px(tile.x),
                    px(tile.y),
                    px(tile.w) as u32,
                    px(tile.h) as u32,
                )
                .unwrap(),
            )
            .unwrap();
        if opening
            && let Some((_, hint)) = paint::hover(module, &control_state, &self.fonts, scale, true)
        {
            reference::composite(&mut tile_ink, &hint, 0, 0);
        }

        // Clear the morphing tile out of Control Center's fading foreground ink.
        other_ink.fill_rect(
            tiny_skia::Rect::from_xywh(
                px(tile.x) as f32,
                px(tile.y) as f32,
                px(tile.w) as f32,
                px(tile.h) as f32,
            )
            .unwrap(),
            &tiny_skia::Paint {
                blend_mode: tiny_skia::BlendMode::Clear,
                ..Default::default()
            },
            tiny_skia::Transform::identity(),
            None,
        );

        let mut panel_state = self.state.clone();
        panel_state.open = Some(panel.menu);
        panel_state.selected = None;
        let panel_ink = paint::popup(panel.menu, &panel_state, &self.fonts, scale);

        let optics = scale.max(2.);
        let mut other_shapes: Vec<(GlassMaterial, Vec<Shape>)> = Vec::new();
        for (i, shape) in Menu::Control.shapes().into_iter().enumerate() {
            if i == slot {
                continue;
            }
            let material = paint::clear_material(shape.w.min(shape.h), optics);
            match other_shapes.iter_mut().find(|(m, _)| *m == material) {
                Some((_, shapes)) => shapes.push(shape),
                None => other_shapes.push((material, vec![shape])),
            }
        }

        let hwnd_raw = self.hwnd.0 as usize;
        let on_done: Box<dyn FnOnce(u32, f32)> = Box::new(move |_, _| unsafe {
            let _ = PostMessageW(
                Some(HWND(hwnd_raw as *mut _)),
                MORPH_DONE,
                WPARAM(0),
                LPARAM(0),
            );
        });

        // Pause background Magnification polling during the short 167-250 ms morph
        // so DWM has zero capture contention while rendering at full 480 Hz.
        self.set_backdrop_polling(false);

        // `stage.set_rect` anchors `stage.margin` at `panel` when opening and at
        // `center` when closing. Compute both offsets in exact rounded display
        // pixels relative to that anchor so neither endpoint shifts by even 1 px.
        let anchor = if opening { panel } else { center };
        let offset = |target: Panel| {
            (
                (px(target.x) - px(anchor.x)) as f32 / scale,
                (px(target.y) - px(anchor.y)) as f32 / scale,
            )
        };
        let center_offset = offset(center);
        let panel_offset = offset(panel);

        self.stage.start_morph(MorphSpec {
            module,
            menu: panel.menu,
            curve: if opening {
                motion::EXPAND
            } else {
                motion::COLLAPSE
            },
            from,
            to: if opening { 1. } else { 0. },
            tile: Shape {
                x: tile.x + center_offset.0,
                y: tile.y + center_offset.1,
                ..tile
            },
            glass: [
                paint::clear_material(tile.w.min(tile.h), optics),
                paint::material(panel.menu, optics),
            ],
            other_shapes,
            center_offset,
            panel_offset,
            other_ink,
            tile_ink,
            panel_ink,
            wide: module.is_wide(),
            on_done: Some(on_done),
        })?;
        Ok(())
    }

    /// Put the live GPU control where the pointer or the panel needs it and pass
    /// on what happens to it. `held` is the control that was held before.
    fn follow(&mut self, held: Option<Widget>, animate: bool) -> Result<()> {
        let Some(menu) = self.state.open else {
            return Ok(());
        };
        let animate = animate && motion::enabled();
        let c = &self.state.controls;
        let shown = c.live(menu, c.drag.or_else(|| self.state.widget()));
        let holds = c.held(Some(menu));
        let already_released = self.released_switch.take();

        if self.live_id != shown.map(|s| s.0) {
            if menu == Menu::Control
                && let Some(old_id) = self.live_id
            {
                // Restore the static resting track on the Control Center tile we left.
                let (top, strip) = paint::drag_strip(old_id, &self.state, &self.fonts, self.scale);
                self.stage.update_ink_strip(top, &strip)?;
            }
            self.live_id = shown.map(|s| s.0);
            self.live_kind = shown.map(|s| s.1.kind());

            let Some((id, value)) = shown else {
                self.stage.set_live(None)?;
                return Ok(());
            };
            let kind = value.kind();
            let (start, end, line, reach) = live_geometry(menu, id);
            if menu == Menu::Control {
                // Erase the static track under the newly mounted GPU live slider.
                let (top, strip) = paint::live_ink(id, menu, &self.state, &self.fonts, self.scale);
                self.stage.update_ink_strip(top, &strip)?;
            }
            self.stage.set_live(Some(LiveSpec {
                kind,
                x: start - reach,
                y: line - live::REACH.1,
                track: live::Track {
                    left: reach,
                    width: end - start,
                    middle: live::REACH.1,
                },
                value,
                fade_in: animate && menu == Menu::Control && holds.is_none(),
            }))?;
        }

        let Some((id, value)) = shown else {
            return Ok(());
        };
        let (start, _, _, reach) = live_geometry(menu, id);
        let pointer = self.pointer - (start - reach);
        match (held, holds) {
            (None, Some(_)) => {
                self.stage.live_press(pointer)?;
                self.stage.live_drag(pointer)?;
            }
            (Some(_), Some(_)) => {
                self.stage.live_drag(pointer)?;
            }
            (Some(h), None) => {
                // Avoid double-releasing a live switch already released in `point()`.
                if already_released != Some(h) {
                    self.stage.live_release()?;
                }
                self.stage.live_set_value(value, true)?;
            }
            (None, None) => {
                self.stage.live_set_value(value, true)?;
            }
        }
        Ok(())
    }

    fn layout_changed(&mut self, animate: bool) -> Result<()> {
        let scale = self.scale;
        let px = |v: f32| (v * scale).round() as i32;
        let bar_height = px(self.state.bar());
        let (left, top, flags) = if let Some(reservation) = &mut self.reservation {
            let rect = reservation.place(bar_height)?;
            let width = rect.right - rect.left;
            if width != self.width {
                self.width = width;
                self.bar = None;
            }
            (rect.left, rect.top, SWP_NOACTIVATE)
        } else {
            (0, 0, SWP_NOACTIVATE | SWP_NOMOVE)
        };
        self.layout = Layout::new(&self.state, self.width as f32 / self.scale);
        let panel = self.layout.panel;
        let animate = animate && motion::enabled();
        let old_panel = std::mem::replace(&mut self.shown, panel);
        let old_menu = old_panel.map(|p| p.menu);
        let prev_expanded = self.expanded_module;
        self.expanded_module = self.state.expanded();

        // The panel, its module, and whether it opens or folds up.
        let change = match (panel, old_panel) {
            (Some(new), Some(old)) if old.menu == Menu::Control => {
                self.state.expanded().map(|id| (new, id, true))
            }
            (Some(new), Some(old)) if new.menu == Menu::Control => {
                prev_expanded.map(|id| (old, id, false))
            }
            _ => None,
        }
        .filter(|_| animate);

        let in_flight_morph = self.stage.morph_progress();
        let resume = if old_menu.is_none() && self.stage.is_animating() {
            self.stage.opacity()
        } else {
            0.
        };

        if let Host::Desktop { .. } = &self.host {
            let height = panel.map_or(bar_height, |p| px(p.y) + px(p.menu.height()));
            self.display.size(self.width, height)?;
            unsafe {
                SetWindowPos(
                    self.hwnd,
                    None,
                    left,
                    top,
                    self.width,
                    height,
                    flags | SWP_NOZORDER,
                )?;
                let region = CreateRectRgn(0, 0, self.width, bar_height);
                ensure!(!region.is_invalid(), "failed to create bar region");
                if let Some(p) = panel {
                    let (x, y) = (px(p.x), px(p.y));
                    for s in p.menu.shapes() {
                        // The fractional visual contour comes from the GPU mask. Allow
                        // for the hard edge of the integer input region inside corners.
                        let diameter = (px(s.radius * 2.) - 4).max(1);
                        let sub = CreateRoundRectRgn(
                            x + px(s.x),
                            y + px(s.y),
                            x + px(s.x + s.w) + 1,
                            y + px(s.y + s.h) + 1,
                            diameter,
                            diameter,
                        );
                        let combined = CombineRgn(Some(region), Some(region), Some(sub), RGN_OR);
                        let _ = DeleteObject(sub.into());
                        if combined.0 == 0 {
                            let _ = DeleteObject(region.into());
                            bail!("failed to create menu region")
                        }
                    }
                }
                if SetWindowRgn(self.hwnd, Some(region), true) == 0 {
                    let _ = DeleteObject(region.into());
                    bail!("failed to set input region")
                }
            }
        }
        self.update_bar()?;

        if let (Some(menu), Some(p)) = (self.state.open, panel) {
            if let Some(spotlight) = &self.spotlight
                && spotlight.is_open()
            {
                let _ = spotlight.dismiss();
                self.state.spotlight_open = false;
                self.update_bar()?;
            }
            let (x0, y0, w, h, margin_x, margin_y) = self.overlay_rect(p);
            let mut origin = POINT::default();
            unsafe {
                ClientToScreen(self.hwnd, &mut origin).ok()?;
            }
            let screen_x = origin.x + x0;
            let screen_y = origin.y + y0;

            match &self.host {
                Host::Preview {
                    pixels, backdrop, ..
                } => {
                    backdrop.set_region(pixels, x0, y0, w as u32, h as u32);
                }
                Host::Desktop { backdrop } => {
                    if let Some(engine) = backdrop {
                        let rect = CaptureRect {
                            x: screen_x,
                            y: screen_y,
                            w: w as u32,
                            h: h as u32,
                        };
                        let _ = engine.capture_now(Reader::Bar, rect, change.is_none());
                    }
                }
            }

            self.stage
                .set_rect(screen_x, screen_y, w, h, margin_x, margin_y, scale)?;

            let ink = self.paint_popup_ink(menu);
            let fade = if animate && old_menu.is_none() && self.state.tab() == Some(Menu::Control) {
                Some((motion::OPEN, resume, 1.))
            } else {
                None
            };
            self.live_id = None;
            self.live_kind = None;
            self.hover_id = None;
            self.released_switch = None;
            self.stage.set_hover_hint(None, false)?;
            self.stage.set_live(None)?;
            self.stage.show_panel(menu, &ink, fade)?;

            if menu == Menu::Control {
                self.update_hover(false)?;
            }
            self.follow(None, false)?;

            if let Some((detail, module, opening)) = change {
                let rest = if opening { 0. } else { 1. };
                let from = in_flight_morph
                    .filter(|(m, _)| *m == module)
                    .map_or(rest, |(_, progress)| progress);
                self.morph(module, detail, opening, from)?;
            }
        } else {
            if !self.state.spotlight_open {
                self.set_backdrop_polling(false);
            }
            self.live_id = None;
            self.live_kind = None;
            self.hover_id = None;
            self.released_switch = None;
            if animate && let Some(prev) = old_menu {
                let curve = if prev.is_panel() {
                    motion::CLOSE
                } else {
                    motion::MENU_CLOSE
                };
                self.stage.dismiss(Some((curve, self.stage.opacity())))?;
            } else {
                self.stage.hide()?;
            }
        }
        Ok(())
    }

    fn update_bar(&mut self) -> Result<()> {
        let image = paint::bar(
            self.width as u32,
            self.scale,
            &self.layout,
            &self.state,
            &self.time,
            &self.fonts,
        );
        if let Some(bar) = &self.bar {
            bar.update(&image)?
        } else {
            self.bar = Some(self.display.bar(&image, self.scale)?);
        }
        Ok(())
    }

    fn sync(&mut self, old: &State, animate: bool) -> Result<()> {
        if old.macbook != self.state.macbook {
            self.bar = None;
        }
        if old.seconds != self.state.seconds {
            self.time = now(self.state.seconds);
        }
        if old.open != self.state.open || old.macbook != self.state.macbook {
            if self.state.open.is_some_and(Menu::is_panel) {
                self.poll();
            }
            return self.layout_changed(animate);
        }
        let changed = old.selected != self.state.selected || old.controls != self.state.controls;
        if changed && let Some(menu) = self.state.open {
            if menu == Menu::Control {
                let c = &self.state.controls;
                let held_tile = c.pressed.filter(|id| {
                    use Widget::*;
                    !c.editing && !matches!(id, Brightness | Volume | Mute | Previous | Play | Next)
                });
                self.stage
                    .set_press(held_tile.and_then(|id| c.slot(id.module())))?;
                self.update_hover(animate)?;
            }

            if let Some(id) = self.state.controls.drag
                && old.controls.drag == Some(id)
                && old.controls.status.level(id) != self.state.controls.status.level(id)
            {
                // Live GPU slider renders the track/thumb directly; only update the
                // strip when muted state changes (speaker icon) or no live control is mounted.
                if self.live_id != Some(id) {
                    let (top, image) = paint::drag_strip(id, &self.state, &self.fonts, self.scale);
                    self.stage.update_ink_strip(top, &image)?;
                } else if old.controls.status.muted != self.state.controls.status.muted {
                    let (top, image) =
                        paint::live_ink(id, menu, &self.state, &self.fonts, self.scale);
                    self.stage.update_ink_strip(top, &image)?;
                }
            } else {
                let ink = self.paint_popup_ink(menu);
                self.stage.update_ink(&ink)?;
                if menu == Menu::Control
                    && let Some(live_id) = self.live_id
                {
                    let (top, strip) =
                        paint::live_ink(live_id, menu, &self.state, &self.fonts, self.scale);
                    self.stage.update_ink_strip(top, &strip)?;
                }
            }
        }
        let held = old.controls.held(old.open);
        if changed || held.is_some() {
            self.follow(held, animate)?;
        }
        Ok(())
    }

    fn poll(&mut self) {
        if let Some(worker) = &mut self.worker
            && self.state.controls.drag.is_none()
        {
            worker.send(if self.state.open == Some(Menu::Network) {
                Command::NetworkOnly
            } else {
                Command::Poll
            });
        }
    }

    fn adjust(&mut self, id: Widget, value: u8) {
        let s = &mut self.state.controls.status;
        if s.level(id).is_none()
            || (s.level(id) == Some(value) && !(id == Widget::Volume && s.muted))
        {
            return;
        }
        s.adjust(id, value);
        if let Some(worker) = &mut self.worker {
            worker.send(Command::Set(id, value))
        }
    }

    fn press_widget(&mut self, id: Widget) -> Option<Action> {
        use Widget::*;
        if id == Edit || self.state.controls.editing {
            self.state.controls.edit(id);
            if id == Edit {
                self.state.select_widget(id);
            }
            return None;
        }
        let menu = self.state.open?;
        // A switch without its device still opens the panel that says so.
        let id = match id {
            WifiSwitch | BluetoothSwitch
                if menu == Menu::Control && !self.state.controls.status.can_press(id) =>
            {
                id.module()
            }
            id => id,
        };
        if menu == Menu::Control
            && let Some(panel) = self.state.controls.panel(id)
        {
            self.state.focus(Some(panel));
            self.state.controls.from_center = true;
            return None;
        }
        if let Some(uri) = id.settings(menu) {
            self.state.focus(None);
            return Some(Action::Open(uri));
        }
        // Windows opens these overlays itself, on top of everything.
        let key = match id {
            Multitasking => Some(VK_TAB),
            Mirror => Some(VK_K),
            _ => None,
        };
        if let Some(key) = key {
            self.state.focus(None);
            return Some(Action::Shortcut(key.0));
        }
        let status = &mut self.state.controls.status;
        let command = match id {
            Row(i) if menu == Menu::Sharing => {
                status.sharing = i + 1;
                Command::Share(i + 1)
            }
            Row(i) => {
                let chosen = status.outputs.get(usize::from(i))?.0.clone();
                for output in &mut status.outputs {
                    output.2 = output.0 == chosen;
                }
                Command::Output(chosen)
            }
            id if status.can_press(id) => {
                status.simulate(id);
                Command::Press(id)
            }
            _ => return None,
        };
        if let Some(worker) = &mut self.worker {
            worker.send(command);
        }
        None
    }

    fn end_press(&mut self) {
        self.pressed = false;
        self.state.controls.pressed = None;
        self.state.controls.drag = None;
    }

    fn point(&mut self, msg: u32, x: f32, y: f32) -> Option<Action> {
        self.state.controls.keyboard = false;
        let local_x = self.layout.panel.map_or(x, |p| x - p.x);
        self.pointer = local_x;
        if let Some(id) = self.state.controls.drag {
            self.adjust(id, id.value_at(self.state.open?, local_x)?);
            if msg == WM_LBUTTONUP {
                self.end_press();
            }
            return None;
        }
        let tab = self.layout.tab_at(x, y);
        match msg {
            WM_LBUTTONDOWN => {
                self.pressed = true;
                if let Some(tab) = tab {
                    let next = if self.state.expanded().is_some() && tab == Menu::Control {
                        // Back to Control Center, as on macOS.
                        Some(tab)
                    } else {
                        (self.state.tab() != Some(tab)).then_some(tab)
                    };
                    self.state.focus(next);
                } else if let Some(menu) = self.state.open {
                    self.state.selected = self.layout.row_at(menu, &self.state.controls, x, y);
                    if y < self.layout.bar
                        || self.layout.panel.is_some_and(|p| {
                            !p.menu.shapes().iter().any(|s| s.contains(x - p.x, y - p.y))
                        })
                    {
                        self.state.focus(None)
                    } else if let Some(id) = self.state.widget() {
                        self.state.controls.pressed = Some(id);
                        if let Some(value) = id.value_at(menu, local_x) {
                            self.state.controls.drag = Some(id);
                            self.adjust(id, value);
                        }
                    }
                }
            }
            WM_MOUSEMOVE => {
                if let Some(menu) = self.state.open {
                    if let Some(tab) = tab
                        && tab.is_title()
                        && menu.is_title()
                        && tab != menu
                    {
                        self.state.focus(Some(tab))
                    } else {
                        self.state.selected = self.layout.row_at(menu, &self.state.controls, x, y)
                    }
                }
            }
            WM_LBUTTONUP if self.pressed => {
                let pressed = self.state.controls.pressed;
                let held = self.state.controls.held(self.state.open);
                self.end_press();
                if let Some(id) = held
                    && self.live_id == Some(id)
                    && self.live_kind == Some(live::Kind::Switch)
                {
                    // The switch knows whether it was tapped or pulled over.
                    let menu = self.state.open?;
                    self.state.selected = self.layout.row_at(menu, &self.state.controls, x, y);
                    let _ = self.stage.live_release();
                    self.released_switch = Some(id);
                    let on = self.stage.live_is_on();
                    let (_, shown) = self.state.controls.live(menu, None)?;
                    return (shown != live::Value::Toggle(Some(on))).then_some(Action::Widget(id));
                }
                if let Some(menu) = self.state.open {
                    self.state.selected = self.layout.row_at(menu, &self.state.controls, x, y);
                    if menu.is_panel() {
                        // Never toggle a device on a drag from the bar or
                        // when the release lands on a different control.
                        return pressed
                            .filter(|id| Some(*id) == self.state.widget())
                            .map(Action::Widget);
                    }
                    if self.state.selected.is_some() {
                        return self.state.activate();
                    }
                    if tab.is_none() {
                        self.state.focus(None)
                    }
                }
            }
            _ => {}
        }
        None
    }

    fn key(&mut self, key: VIRTUAL_KEY) -> Option<Action> {
        if self.pressed && key != VK_ESCAPE {
            return None;
        }
        self.state.controls.keyboard = key != VK_ESCAPE;
        match key {
            VK_ESCAPE => {
                if self.state.open.is_some() {
                    if self.pressed {
                        self.end_press();
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                    }
                    self.state.dismiss()
                } else if self.state.spotlight_open {
                    self.dismiss_spotlight();
                } else {
                    return Some(Action::Quit);
                }
            }
            VK_LEFT | VK_RIGHT => {
                let d = if key == VK_LEFT { -1 } else { 1 };
                if let Some(id) = self.state.widget()
                    && let Some(level) = self.state.controls.status.level(id)
                {
                    self.adjust(id, (level as isize + d * 2).clamp(0, 100) as u8);
                    return None;
                }
                let next = self
                    .state
                    .open
                    .map_or(Menu::Apple, |m| self.layout.adjacent(m, d));
                self.state.focus(Some(next));
                self.state.step(1);
            }
            VK_UP | VK_DOWN | VK_TAB => {
                if self.state.open.is_none() {
                    self.state.focus(Some(Menu::Apple))
                }
                let back = key == VK_UP
                    || (key == VK_TAB && unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0);
                self.state.step(if back { -1 } else { 1 });
            }
            VK_RETURN | VK_SPACE => return self.state.activate(),
            _ => {}
        }
        None
    }

    fn event(&mut self, msg: u32, w: WPARAM, l: LPARAM) -> Result<Option<Action>> {
        let old = self.state.clone();
        let mut result = None;
        match msg {
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEMOVE => {
                let x = l.0 as i16 as f32 / self.scale;
                let y = (l.0 >> 16) as i16 as f32 / self.scale;
                if msg == WM_LBUTTONDOWN
                    && !self.verify
                    && self.spotlight.is_some()
                    && self.state.controls.drag.is_none()
                    && self.layout.tab_at(x, y) == Some(Menu::Search)
                {
                    self.end_press();
                    if unsafe { GetCapture() } == self.hwnd {
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                    }
                    self.toggle_spotlight(false)?;
                    return Ok(None);
                }
                unsafe {
                    if msg == WM_LBUTTONDOWN {
                        let _ = SetCapture(self.hwnd);
                    }
                    if msg == WM_LBUTTONUP {
                        let _ = ReleaseCapture();
                    }
                    if msg == WM_MOUSEMOVE && self.state.open.is_some() {
                        let mut t = TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: self.hwnd,
                            ..Default::default()
                        };
                        let _ = TrackMouseEvent(&mut t);
                    }
                }
                result = self.point(msg, x, y);
            }
            MOUSE_LEAVE if self.state.controls.drag.is_none() => self.state.selected = None,
            CANCEL_PRESS if unsafe { GetCapture() } != self.hwnd => self.end_press(),
            DISMISS | WM_RBUTTONDOWN => {
                self.end_press();
                if unsafe { GetCapture() } == self.hwnd {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
                self.state.focus(None)
            }
            system::UPDATED => {
                if let Some((status, failed)) = self.worker.as_mut().and_then(Worker::take) {
                    self.state.update_status(status);
                    if let Some(id) = failed
                        && self.state.open.is_some_and(Menu::is_panel)
                        && matches!(id, Widget::Volume | Widget::Brightness)
                    {
                        self.end_press();
                        if id == Widget::Volume {
                            self.state.controls.status.volume = None;
                        } else {
                            self.state.controls.status.brightness = None;
                        }
                        self.state.selected = None;
                    }
                }
            }
            WM_KEYDOWN => result = self.key(VIRTUAL_KEY(w.0 as u16)),
            _ => {}
        }
        if let Some(Action::Widget(id)) = result {
            result = self.press_widget(id);
        }
        self.sync(&old, msg != WM_KEYDOWN)?;
        Ok(result)
    }
}

fn live_geometry(menu: Menu, id: Widget) -> (f32, f32, f32, f32) {
    match id.track(menu) {
        Some((start, end)) => {
            let line = match (menu, id) {
                (Menu::Control, Widget::Brightness) => crate::controls::TILES[9].y + 42.,
                (Menu::Control, _) => crate::controls::TILES[10].y + 42.,
                _ => 51.,
            };
            (start, end, line, live::REACH.0)
        }
        None => (240., 294., 21., 14.),
    }
}

fn run_action(hwnd: HWND, action: Action) -> Result<()> {
    let (target, params) = match action {
        Action::Quit => {
            shutdown_runtime();
            unsafe { PostQuitMessage(0) };
            return Ok(());
        }
        Action::Shortcut(key) => {
            let press = |vk: VIRTUAL_KEY, flags| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        dwFlags: flags,
                        ..Default::default()
                    },
                },
            };
            let (down, up) = (KEYBD_EVENT_FLAGS(0), KEYEVENTF_KEYUP);
            let key = VIRTUAL_KEY(key);
            let keys = [
                press(VK_LWIN, down),
                press(key, down),
                press(key, up),
                press(VK_LWIN, up),
            ];
            let sent = unsafe { SendInput(&keys, size_of::<INPUT>() as i32) };
            ensure!(sent == 4, "Windows blocked the shortcut");
            return Ok(());
        }
        Action::Appearance => {
            let app = RUNTIME.with(|slot| {
                let own = slot.borrow();
                own.as_ref().map(|own| own.shell.stage.app().clone())
            });
            if let Some(app) = app {
                crate::appearance::show(&app);
            }
            return Ok(());
        }
        Action::Open("control.exe folders") => ("control.exe", "folders"),
        Action::Open(uri) => (uri, ""),
        Action::Show(folder) => ("explorer.exe", folder),
        _ => return Ok(()),
    };
    let res = unsafe {
        ShellExecuteW(
            Some(hwnd),
            w!("open"),
            &HSTRING::from(target),
            &HSTRING::from(params),
            None,
            SW_SHOWNORMAL,
        )
    };
    if res.0 as isize <= 32 {
        bail!(
            "Windows could not open {target} {params} (code {})",
            res.0 as isize
        )
    }
    Ok(())
}

fn preview_window(width: i32, height: i32, scale: f32) -> Result<(HWND, i32, i32)> {
    let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    let ex = WS_EX_APPWINDOW | WS_EX_NOREDIRECTIONBITMAP;
    unsafe {
        let mut frame = RECT::default();
        AdjustWindowRectExForDpi(&mut frame, style, false, ex, (scale * 96.).round() as u32)?;
        let mut work = RECT::default();
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(std::ptr::from_mut(&mut work).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )?;
        let dw = frame.right - frame.left;
        let dh = frame.bottom - frame.top;
        let w = (work.right - work.left - 16).min(width + dw);
        let h = (work.bottom - work.top - 16).min(height + dh);
        ensure!(w - dw > 450 && h - dh > 300, "preview area is too small");
        let hwnd = CreateWindowExW(
            ex,
            PREVIEW,
            PREVIEW_TITLE,
            style,
            (work.left + work.right - w) / 2,
            (work.top + work.bottom - h) / 2,
            w,
            h,
            None,
            None,
            Some(GetModuleHandleW(None)?.into()),
            None,
        )?;
        let mut client = RECT::default();
        GetClientRect(hwnd, &mut client)?;
        Ok((hwnd, client.right, client.bottom))
    }
}

struct RuntimeGuard;

impl Drop for RuntimeGuard {
    fn drop(&mut self) {
        shutdown_runtime();
    }
}

pub fn run(
    demo: bool,
    verify: bool,
    macbook: bool,
    reserve: bool,
    open_spotlight: bool,
    with_dock: bool,
) -> Result<()> {
    prefs::load();
    let with_dock = with_dock && !demo;
    let preview = demo && !verify;
    unsafe {
        if preview && let Ok(other) = FindWindowW(PREVIEW, PREVIEW_TITLE) {
            let _ = ShowWindow(other, SW_RESTORE);
            let _ = SetForegroundWindow(other);
            if open_spotlight {
                let _ = PostMessageW(Some(other), SPOTLIGHT_OPEN_INITIAL, WPARAM(0), LPARAM(0));
            }
            return Ok(());
        }
        // A second launch of Start.cmd must not reserve another strip.
        // The reservation sets GWLP_USERDATA while registered with Explorer.
        if reserve {
            let mut last = None;
            while let Ok(other) = FindWindowExW(None, last, CLASS, w!("Glass Shell")) {
                if GetWindowLongPtrW(other, GWLP_USERDATA) == 1 {
                    return Ok(());
                }
                last = Some(other);
            }
        }
        if !AreDpiAwarenessContextsEqual(
            GetThreadDpiAwarenessContext(),
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
        .as_bool()
        {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        }
        let instance = GetModuleHandleW(None)?;
        for name in [CLASS, SCENE, PREVIEW] {
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance.into(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: name,
                ..Default::default()
            };
            ensure!(
                RegisterClassW(&class) != 0,
                "window class registration failed"
            );
        }

        let screen = GetSystemMetrics(SM_CXSCREEN);
        let scale = GetDpiForSystem() as f32 / 96.;
        let (x, y, init_width) = if demo {
            (40, 80, (screen - 80).min(1400))
        } else {
            (0, 0, screen)
        };
        let desired = ((33. + CONTROL_GAP + Menu::Control.height() + crate::glass::MARGIN) * scale)
            .ceil() as i32;
        let height = 500.max(desired).min(GetSystemMetrics(SM_CYSCREEN) - y - 10);

        let verify_error: Rc<RefCell<Option<anyhow::Error>>> = Rc::new(RefCell::new(None));
        let err_for_launch = verify_error.clone();

        stage::run(
            StageConfig {
                topmost: !preview,
                scale,
                dock: with_dock,
            },
            move |stage| {
                // Initialize WinRT & DispatcherQueue after GPUI's OleInitialize so
                // RuntimeGuard/shutdown_runtime tears them down before OleUninitialize.
                let ro_init = RoInitialize(RO_INIT_SINGLETHREADED).is_ok();
                let queue = CreateDispatcherQueueController(DispatcherQueueOptions {
                    dwSize: size_of::<DispatcherQueueOptions>() as u32,
                    threadType: DQTYPE_THREAD_CURRENT,
                    apartmentType: DQTAT_COM_NONE,
                })?;
                let device = stage.device();
                let create = |class, h| {
                    let mut style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP;
                    if class == SCENE {
                        style |= WS_EX_NOACTIVATE;
                    }
                    CreateWindowExW(
                        style,
                        class,
                        w!("Glass Shell"),
                        WS_POPUP,
                        x,
                        y,
                        init_width,
                        h,
                        None,
                        None,
                        Some(instance.into()),
                        None,
                    )
                };

                // Only the compositor test needs a second window with a known pattern.
                let scene = if verify {
                    ensure!(height > 300 && init_width > 450, "test area is too small");
                    let hwnd = create(SCENE, height)?;
                    let display = match device.clone() {
                        Some(dev) => Display::new_with_device(hwnd, dev)?,
                        None => Display::new(hwnd)?,
                    };
                    display.size(init_width, height)?;
                    let pixels = reference::backdrop(init_width as u32, height as u32, scale);
                    let layer = display.layer(0, 0, &pixels, None)?;
                    Some((hwnd, display, layer))
                } else {
                    None
                };

                let (hwnd, width, preview_height) = if preview {
                    let (preview_width, preview_height) = if open_spotlight {
                        (
                            (1470. * scale).round() as i32,
                            (920. * scale).round() as i32,
                        )
                    } else {
                        (init_width, desired.max((660. * scale).ceil() as i32))
                    };
                    let (hwnd, w, h) = preview_window(preview_width, preview_height, scale)?;
                    (hwnd, w, Some(h))
                } else {
                    (create(CLASS, 1)?, init_width, None)
                };

                let reserved_dock = stage.take_dock();
                let shell = Shell::new(
                    hwnd,
                    width,
                    scale,
                    macbook,
                    reserve,
                    demo,
                    verify,
                    preview_height,
                    preview && open_spotlight,
                    stage,
                    device,
                )?;

                let hotkey_registered = if !verify {
                    if RegisterHotKey(
                        Some(hwnd),
                        HOTKEY_SPOTLIGHT,
                        MOD_ALT | MOD_NOREPEAT,
                        u32::from(VK_SPACE.0),
                    )
                    .is_ok()
                    {
                        true
                    } else {
                        eprintln!("Alt+Space hotkey unavailable; falling back to Ctrl+Alt+Space");
                        if RegisterHotKey(
                            Some(hwnd),
                            HOTKEY_SPOTLIGHT,
                            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                            u32::from(VK_SPACE.0),
                        )
                        .is_ok()
                        {
                            true
                        } else {
                            eprintln!(
                                "Ctrl+Alt+Space hotkey unavailable; Spotlight hotkey disabled"
                            );
                            false
                        }
                    }
                } else {
                    false
                };

                let clipboard_listening = if !verify && !demo {
                    AddClipboardFormatListener(hwnd).is_ok()
                } else {
                    false
                };

                if let Some((back, _, _)) = &scene {
                    let _ = ShowWindow(*back, SW_SHOWNOACTIVATE);
                }
                if preview {
                    let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
                } else {
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                    )?;
                }
                ensure!(
                    SetTimer(Some(hwnd), TICK, 1000, None) != 0,
                    "clock failed to start"
                );
                if verify {
                    ensure!(
                        SetTimer(Some(hwnd), CHECK, 400, None) != 0,
                        "verification timer failed"
                    )
                }

                println!(
                    "Glass Shell | width {width}px | DPI {} | bar {}pt | display {:.0} Hz",
                    GetDpiForWindow(hwnd),
                    shell.state.bar(),
                    display_refresh_hz()
                );

                let engine = match &shell.host {
                    Host::Desktop { backdrop } => backdrop.clone(),
                    Host::Preview { .. } => None,
                };
                RUNTIME.with(|cell| {
                    *cell.borrow_mut() = Some(AppRuntime {
                        shell,
                        scene,
                        verify,
                        phase: 0,
                        demo,
                        hotkey_registered,
                        clipboard_listening,
                        error: err_for_launch,
                        queue: Some(queue),
                        ro_init,
                    });
                });

                if let Some(overlays) = reserved_dock {
                    let config = dock::Config {
                        engine,
                        reserve,
                        bar: (hwnd, DISMISS),
                    };
                    // The menu bar is of use without it.
                    if let Err(error) = dock::open(overlays, config) {
                        eprintln!("The Dock is unavailable: {error}");
                    }
                }

                if open_spotlight && !verify {
                    let _ = PostMessageW(Some(hwnd), SPOTLIGHT_OPEN_INITIAL, WPARAM(0), LPARAM(0));
                }

                Ok(RuntimeGuard)
            },
        )?;

        if let Some(err) = verify_error.borrow_mut().take() {
            return Err(err);
        }
    }
    Ok(())
}

// In verification mode only, compare known colors and a sharp edge in our second HWND.
// Desktop frames only feed the lens. None of them is saved.
fn check(shell: &mut Shell, background: HWND, layer: &Layer, phase: u32) -> Result<bool> {
    let hwnd = shell.hwnd;
    let px = |v: f32| (v * shell.scale).round() as i32;
    let mut rect = RECT::default();
    unsafe { GetWindowRect(background, &mut rect)? };
    let post = |msg, x, y| unsafe {
        PostMessageW(
            Some(hwnd),
            msg,
            WPARAM(0),
            LPARAM((px(x) | (px(y) << 16)) as isize),
        )
    };
    let key = |key: VIRTUAL_KEY| unsafe {
        PostMessageW(Some(hwnd), WM_KEYDOWN, WPARAM(key.0 as usize), LPARAM(0))
    };
    let point = |x, y| POINT {
        x: rect.left + px(x),
        y: rect.top + px(y),
    };
    let bar = shell.state.bar();
    let columns = |color: &dyn Fn(i32) -> [u8; 3]| -> Result<()> {
        let mut pixels = tiny_skia::Pixmap::new(
            (rect.right - rect.left) as u32,
            (rect.bottom - rect.top) as u32,
        )
        .unwrap();
        let stride = pixels.width() as usize * 4;
        for line in pixels.data_mut().chunks_exact_mut(stride) {
            for (i, p) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let [r, g, b] = color(i as i32);
                *p = [r, g, b, 255];
            }
        }
        layer.update(&pixels)?;
        Ok(())
    };
    let pattern = |left, right| columns(&move |x| if x < px(190.) { left } else { right });
    let sample_at = |x: f32, y: f32| -> Result<[i32; 3]> {
        let pt = point(x, y);
        ensure!(unsafe { WindowFromPoint(pt) } == hwnd, "test menu occluded");
        let c = unsafe {
            let dc = GetDC(None);
            let pixel = GetPixel(dc, pt.x, pt.y);
            ReleaseDC(None, dc);
            pixel.0
        };
        ensure!(c != u32::MAX, "could not sample test pixel");
        Ok([
            (c & 255) as i32,
            ((c >> 8) & 255) as i32,
            ((c >> 16) & 255) as i32,
        ])
    };
    let sample = |x| sample_at(x, bar + 21.);
    let click = |x, y| -> Result<()> {
        post(WM_LBUTTONDOWN, x, y)?;
        post(WM_LBUTTONUP, x, y)?;
        Ok(())
    };
    let width = shell.width as f32 / shell.scale;
    let cx = width - CONTROL_GAP - Menu::Control.width();
    let cy = bar + CONTROL_GAP;
    const RED: [u8; 3] = [164, 55, 55];
    const BLUE: [u8; 3] = [55, 55, 164];
    match phase {
        0 => {
            post(WM_LBUTTONDOWN, 22., 10.)?;
            post(WM_LBUTTONUP, 22., 10.)?;
            key(VK_DOWN)?;
            key(VK_DOWN)?;
        }
        1 => {
            ensure!(
                shell.state.open == Some(Menu::Apple) && shell.state.selected == Some(2),
                "menu did not open or skip the divider"
            );
            ensure!(
                unsafe { WindowFromPoint(point(310., bar + 45.)) } == background,
                "input leaked outside the menu"
            );
            let selected = sample_at(190., bar + 53.)?;
            ensure!(
                selected
                    .iter()
                    .zip([0, 122, 255])
                    .all(|(&a, b)| a.abs_diff(b) <= 2),
                "unexpected highlight color {selected:?}"
            );
            pattern(RED, RED)?;
        }
        2 | 3 => {
            let pixel = sample(208.)?;
            let [r, g, b] = if phase == 2 { RED } else { BLUE }.map(|x| x as f32 / 255.);
            let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            // A model of the flat face. GPUI adds a small fill on top of it.
            let expected = [r, g, b].map(|channel| {
                (255. * (0.125 + (1. - 0.65 * y) * (y + 1.3 * (channel - y)))).round() as i32
            });
            println!("Menu pixel {pixel:?} | expected {expected:?}");
            ensure!(
                pixel.iter().zip(expected).all(|(&a, b)| a.abs_diff(b) <= 8),
                "unexpected material response"
            );
            if phase == 2 {
                pattern(BLUE, BLUE)?;
            } else {
                pattern(RED, BLUE)?;
            }
        }
        4 => {
            let [left, mid, right] = [sample(170.)?, sample(190.)?, sample(210.)?];
            println!("Red/blue edge {left:?} {mid:?} {right:?}");
            ensure!(
                mid[0] > right[0] + 20
                    && mid[2] > left[2] + 20
                    && mid[0] < left[0] - 20
                    && mid[2] < right[2] - 20,
                "sharp edge was not blurred"
            );
            key(VK_RIGHT)?;
        }
        5 => {
            ensure!(
                shell.state.open == Some(Menu::Finder),
                "title switching failed"
            );
            // Pointing at a title switches to it. Icons on the right need a click.
            post(WM_MOUSEMOVE, 120., 10.)?;
            post(WM_MOUSEMOVE, width - 210., 10.)?;
        }
        6 => {
            ensure!(
                shell.state.open.is_some_and(Menu::is_title)
                    && shell.state.open != Some(Menu::Finder),
                "pointing at the menu bar opened {:?}",
                shell.state.open
            );
            click(width - 210., 10.)?;
            post(WM_MOUSEMOVE, width - 287., 10.)?;
            post(WM_MOUSEMOVE, 120., 10.)?;
        }
        7 => {
            ensure!(
                shell.state.open == Some(Menu::Search),
                "Search did not stay open, but {:?}",
                shell.state.open
            );
            key(VK_ESCAPE)?;
        }
        8 => {
            ensure!(shell.state.open.is_none(), "Escape did not dismiss");
            let ink = sample_at(26., bar / 2.)?;
            println!("Bar on dark {ink:?}");
            ensure!(ink.iter().all(|&v| v > 240), "light ink missing");
            pattern([248; 3], [248; 3])?;
        }
        9 => {
            let ink = sample_at(26., bar / 2.)?;
            println!("Bar on light {ink:?}");
            ensure!(ink.iter().all(|&v| v < 24), "dark ink missing");
            ensure!(
                unsafe { WindowFromPoint(point(100., bar + 15.)) } == background,
                "closed menu blocks input"
            );
            ensure!(
                shell.worker.is_none() && shell.state.controls.sample,
                "verification requires simulated controls"
            );
            pattern([26, 15, 155], [26, 15, 155])?;
            click(width - 173., bar * 0.5)?;
        }
        10 => {
            ensure!(
                shell.state.open == Some(Menu::Control),
                "Control Center did not open"
            );
            for tile in Menu::Control.shapes() {
                let (x, y) = tile.center();
                ensure!(
                    unsafe { WindowFromPoint(point(cx + x, cy + y)) } == hwnd,
                    "missing tile at {x},{y}"
                );
            }
            for (x, y) in [(146., 32.), (70., 70.), (0., 0.), (70., 374.), (270., 470.)] {
                ensure!(
                    unsafe { WindowFromPoint(point(cx + x, cy + y)) } == background,
                    "input intercepted in gap {x},{y}"
                );
            }
            let face = sample_at(cx + 116., cy + 31.)?;
            println!("Clear Control Center over indigo {face:?}");
            ensure!(
                face.into_iter()
                    .zip([51, 36, 203])
                    .all(|(c, ref_c)| c.abs_diff(ref_c) <= 5),
                "unexpected Clear tint"
            );
            post(WM_LBUTTONDOWN, cx + 130., cy + 422.)?;
            post(WM_MOUSEMOVE, cx + 230., cy + 460.)?;
            post(WM_LBUTTONUP, cx + 85.2, cy + 385.)?;
            key(VK_RIGHT)?;
        }
        11 => {
            ensure!(
                shell.state.controls.status.volume == Some(27),
                "dragging outside the track or keyboard adjustment failed"
            );
            click(cx + 145., cy + 346.)?;
            click(cx + 20., cy + 422.)?;
            click(cx + 70., cy + 32.)?;
        }
        12 => {
            let c = &shell.state.controls;
            ensure!(
                c.status.brightness == Some(50) && c.status.muted,
                "simulated brightness or mute failed"
            );
            ensure!(
                shell.state.open == Some(Menu::Network) && c.from_center,
                "network panel did not open"
            );
            let p = shell.layout.panel.unwrap();
            let switch = sample_at(p.x + 250., p.y + 21.)?;
            ensure!(
                switch[2] > 245 && switch[0] < 10,
                "Wi-Fi switch was not blue"
            );
            click(p.x + 280., p.y + 21.)?;
            key(VK_ESCAPE)?;
        }
        13 => {
            ensure!(
                shell.state.open == Some(Menu::Control)
                    && shell.state.controls.status.wifi == Some(false),
                "simulated Wi-Fi toggle or escape failed"
            );
            click(cx + 146., cy + 472.)?;
            click(cx + 50., cy + 32.)?;
            click(cx + 50., cy + 108.)?;
            key(VK_ESCAPE)?;
        }
        14 => {
            let c = &shell.state.controls;
            ensure!(
                shell.state.open == Some(Menu::Control)
                    && !c.editing
                    && c.order[0] == Widget::Bluetooth
                    && c.status.bluetooth == Some(true),
                "rearranging triggered a switch or lost the edit"
            );
            post(WM_LBUTTONDOWN, cx + 92., cy + 322.)?;
        }
        15 => {
            ensure!(
                shell.state.widget() == Some(Widget::Display),
                "Display header missed"
            );
            let thumb = sample_at(cx + 145., cy + 341.)?;
            ensure!(
                thumb.iter().all(|v| *v > 230),
                "hover thumb missing {thumb:?}"
            );
            post(WM_LBUTTONUP, cx + 92., cy + 322.)?;
        }
        16 => {
            ensure!(
                shell.state.open == Some(Menu::DisplayDetail),
                "Display did not expand"
            );
            let p = shell.layout.panel.unwrap();
            let rate = shell.stage.last_morph_rate();
            println!(
                "Display opened at {:.0} frames per second (display {:.0} Hz)",
                rate,
                display_refresh_hz()
            );
            ensure!(rate > 45., "the panel does not open smoothly");
            let thumb = sample_at(p.x + 153., p.y + 51.)?;
            ensure!(
                thumb.iter().all(|v| *v > 230),
                "expanded slider missing {thumb:?}"
            );
            ensure!(
                unsafe { WindowFromPoint(point(cx + 145., cy + 346.)) } == background,
                "old slider still receives input"
            );
            click(p.x + 154., p.y + 92.)?;
            post(WM_LBUTTONDOWN, p.x + 205.5, p.y + 51.)?;
        }
        17 => {
            ensure!(
                shell.state.controls.status.brightness == Some(75)
                    && shell.state.controls.status.night == Some(true),
                "expanded controls failed, brightness {:?}, night {:?}",
                shell.state.controls.status.brightness,
                shell.state.controls.status.night
            );
            let p = shell.layout.panel.unwrap();
            let lens = sample_at(p.x + 205.5, p.y + 45.)?;
            println!("Held slider thumb {lens:?}");
            ensure!(lens[0] < 150, "the held thumb is not clear");
            post(WM_LBUTTONUP, p.x + 205.5, p.y + 51.)?;
            key(VK_ESCAPE)?;
        }
        18 => {
            ensure!(
                shell.state.open == Some(Menu::Control)
                    && shell.state.widget() == Some(Widget::Display),
                "Escape lost focus when returning to Control Center"
            );
            click(cx + 92., cy + 322.)?;
        }
        19 => {
            ensure!(
                shell.state.open == Some(Menu::DisplayDetail),
                "Display did not reopen"
            );
            // The first click folds the panel up, the second closes Control Center.
            click(width - 173., bar * 0.5)?;
            click(cx + 146., cy + 399.)?;
            click(cx + 146., bar + 6. + 144.)?;
            click(width - 173., bar * 0.5)?;
            click(width - 173., bar * 0.5)?;
        }
        20 => {
            ensure!(
                shell.state.controls.status.outputs[1].2 && shell.state.open.is_none(),
                "choosing a sound output failed"
            );
            // A stripe that the flat glass would only show 26 pt from its edge.
            columns(&|x| {
                if (px(cx + 26.)..px(cx + 38.)).contains(&x) {
                    [255; 3]
                } else {
                    [26, 15, 155]
                }
            })?;
            click(width - 173., bar * 0.5)?;
        }
        21 | 22 => {
            let mut peak = 0;
            for x in 0..3 {
                peak = peak.max(sample_at(cx + x as f32, cy + 330.)?[0]);
            }
            println!(
                "Rim over {} | red {peak}",
                ["stripe", "plain"][phase as usize - 21]
            );
            if phase == 21 {
                ensure!(peak > 110, "the desktop is not refracted at the rim");
                pattern([26, 15, 155], [26, 15, 155])?;
            } else {
                ensure!(peak < 90, "the glass did not follow the desktop");
                click(width - 173., bar * 0.5)?;
                // Every switch moves the captured area.
                for _ in 0..60 {
                    key(VK_RIGHT)?;
                }
                key(VK_ESCAPE)?;
            }
        }
        _ => {
            ensure!(
                shell.state.open.is_none()
                    && !unsafe { IsWindowVisible(shell.stage.hwnd()).as_bool() }
                    && unsafe { WindowFromPoint(point(cx + 145., cy + 50.)) } == background,
                "Display left a visible layer or input region"
            );
            println!(
                "Live backdrop, menu navigation, all tile regions, sliders, Wi-Fi, editing, Display expansion and dismissal verified"
            );
            return Ok(true);
        }
    }
    Ok(false)
}
