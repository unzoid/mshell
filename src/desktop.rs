use crate::{
    appbar::{self, Reservation},
    composition::{Display, Glass, Layer},
    menu::*,
    paint::{self, Fonts},
    reference,
};
use anyhow::{Result, bail, ensure};
use windows::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::{LibraryLoader::GetModuleHandleW, SystemInformation::GetLocalTime, WinRT::*},
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, Shell::ShellExecuteW, WindowsAndMessaging::*},
};
use windows::core::*;

const DISMISS: u32 = WM_APP + 1;
const RESIZE: u32 = WM_APP + 2;
const CLASS: PCWSTR = w!("GlassShell.Bar");
const SCENE: PCWSTR = w!("GlassShell.Scene");
const TICK: usize = 1;
const CHECK: usize = 2;
const MOUSE_LEAVE: u32 = 0x02a3;

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        appbar::notify(hwnd, msg, w, l, RESIZE);
        match msg {
            WM_CLOSE => {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            WM_ACTIVATE if w.0 & 0xffff == WA_INACTIVE as usize => {
                let _ = PostMessageW(Some(hwnd), DISMISS, WPARAM(0), LPARAM(0));
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                let _ = PostMessageW(Some(hwnd), RESIZE, WPARAM(0), LPARAM(0));
            }
            WM_DESTROY => PostQuitMessage(0),
            WM_ERASEBKGND => return LRESULT(1),
            _ => {}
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

struct Shell {
    hwnd: HWND,
    reservation: Option<Reservation>,
    width: i32,
    scale: f32,
    fonts: Fonts,
    bar: Option<Layer>,
    popup: Option<Layer>,
    material: Option<Layer>,
    blur: Option<Layer>,
    lens: crate::glass::Renderer,
    scene: Option<tiny_skia::Pixmap>,
    overlay: HWND,
    popup_display: Display,
    display: Display,
    state: State,
    layout: Layout,
    time: String,
    pressed: bool,
}

impl Shell {
    fn new(hwnd: HWND, width: i32, scale: f32, macbook: bool, reserve: bool) -> Result<Self> {
        let state = State {
            macbook,
            ..Default::default()
        };
        let fonts = Fonts::new();
        let layout = Layout::new(&state, width as f32 / scale);
        // Keep the antialiased visual independent from the integer input region.
        // The entire shadow window is click-through, including the transparent margin.
        let overlay = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOREDIRECTIONBITMAP
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                CLASS,
                w!("Glass Shell Material"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                Some(hwnd),
                None,
                Some(GetModuleHandleW(None)?.into()),
                None,
            )?
        };
        let mut this = Self {
            overlay,
            material: None,
            blur: None,
            scene: None,
            lens: crate::glass::Renderer::new(scale)?,
            popup_display: Display::new(overlay)?,
            hwnd,
            reservation: if reserve {
                Some(Reservation::register(hwnd)?)
            } else {
                None
            },
            width,
            scale,
            fonts,
            bar: None,
            popup: None,
            display: Display::new(hwnd)?,
            state,
            layout,
            time: now(false),
            pressed: false,
        };
        this.layout_changed()?;
        Ok(this)
    }

    fn layout_changed(&mut self) -> Result<()> {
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
        let height = panel.map_or(bar_height, |p| px(p.y) + px(p.height));
        self.display.size(self.width, height)?;
        self.popup = None;
        self.material = None;
        self.blur = None;
        if panel.is_none() {
            unsafe {
                let _ = ShowWindow(self.overlay, SW_HIDE);
            }
        }
        // SetWindowRgn also restricts native input, even over windows owned by another process.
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
                // The visual clip supplies the anti-aliased edge. Leave it space in the input region.
                let diameter = (px(RADIUS * 2.) - 5).max(1);
                let sub = CreateRoundRectRgn(
                    x,
                    y,
                    x + px(POPUP_WIDTH) + 1,
                    height + 1,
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
            if SetWindowRgn(self.hwnd, Some(region), true) == 0 {
                let _ = DeleteObject(region.into());
                bail!("failed to set input region")
            }
        }
        self.update_bar()?;
        if let (Some(menu), Some(p)) = (self.state.open, panel) {
            if self.lens.scale != scale {
                self.lens = crate::glass::Renderer::new(scale)?;
            }
            let image = paint::popup(menu, &self.state, &self.fonts, scale);
            let area = self.lens.popup(p, self.scene.as_ref())?;
            let pad = self.lens.margin();
            if self.scene.is_none() {
                let m = paint::material(p.height, scale);
                let glass = Glass {
                    compression: 1. - m.face_max_luminance as f32,
                    white: m.face_white as f32,
                    black: m.face_black as f32,
                    sigma: m.fill_blur_radius as f32 * scale,
                    saturation: m.face_saturation as f32,
                    radius: RADIUS * scale,
                };
                let clear = tiny_skia::Pixmap::new(image.width(), image.height()).unwrap();
                self.blur = Some(self.display.layer(px(p.x), px(p.y), &clear, Some(glass))?);
            }
            self.popup_display
                .size(area.width() as i32, area.height() as i32)?;
            self.material = Some(self.popup_display.layer(0, 0, &area, None)?);
            self.popup = Some(self.popup_display.layer(pad, pad, &image, None)?);
            unsafe {
                let mut origin = POINT::default();
                ClientToScreen(self.hwnd, &mut origin).ok()?;
                SetWindowPos(
                    self.overlay,
                    Some(HWND_TOPMOST),
                    origin.x + px(p.x) - pad,
                    origin.y + px(p.y) - pad,
                    area.width() as i32,
                    area.height() as i32,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                )?;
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

    fn sync(&mut self, old: &State) -> Result<()> {
        if old.macbook != self.state.macbook {
            self.bar = None;
        }
        if old.seconds != self.state.seconds {
            self.time = now(self.state.seconds);
        }
        if old.open != self.state.open || old.macbook != self.state.macbook {
            self.layout_changed()?;
        } else if old.selected != self.state.selected
            && let (Some(menu), Some(layer)) = (self.state.open, &self.popup)
        {
            layer.update(&paint::popup(menu, &self.state, &self.fonts, self.scale))?;
        }
        Ok(())
    }

    fn point(&mut self, msg: u32, x: f32, y: f32) -> Option<Action> {
        let tab = self.layout.tab_at(x, y);
        match msg {
            WM_LBUTTONDOWN => {
                self.pressed = true;
                if let Some(tab) = tab {
                    self.state
                        .focus((self.state.open != Some(tab)).then_some(tab));
                } else if let Some(menu) = self.state.open {
                    self.state.selected = self.layout.row_at(menu, x, y);
                    if y < self.layout.bar {
                        self.state.focus(None)
                    }
                }
            }
            WM_MOUSEMOVE => {
                if let Some(menu) = self.state.open {
                    if let Some(tab) = tab {
                        self.state.focus(Some(tab))
                    } else {
                        self.state.selected = self.layout.row_at(menu, x, y)
                    }
                }
            }
            WM_LBUTTONUP if self.pressed => {
                self.pressed = false;
                if let Some(menu) = self.state.open {
                    self.state.selected = self.layout.row_at(menu, x, y);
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
        match key {
            VK_ESCAPE => {
                if self.state.open.is_some() {
                    self.state.focus(None)
                } else {
                    return Some(Action::Quit);
                }
            }
            VK_LEFT | VK_RIGHT => {
                let d = if key == VK_LEFT { -1 } else { 1 };
                let next = self
                    .state
                    .open
                    .map_or(Menu::Apple, |m| self.layout.adjacent(m, d));
                self.state.focus(Some(next));
                self.state.step(1);
            }
            VK_UP | VK_DOWN => {
                if self.state.open.is_none() {
                    self.state.focus(Some(Menu::Apple))
                }
                self.state.step(if key == VK_UP { -1 } else { 1 });
            }
            VK_RETURN | VK_SPACE => return self.state.activate(),
            _ => {}
        }
        None
    }
    fn event(&mut self, m: &MSG) -> Result<Option<Action>> {
        let old = self.state.clone();
        let mut result = None;
        match m.message {
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEMOVE => {
                unsafe {
                    if m.message == WM_LBUTTONDOWN {
                        let _ = SetCapture(self.hwnd);
                    }
                    if m.message == WM_LBUTTONUP {
                        let _ = ReleaseCapture();
                    }
                    if m.message == WM_MOUSEMOVE && self.state.open.is_some() {
                        let mut t = TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: self.hwnd,
                            ..Default::default()
                        };
                        let _ = TrackMouseEvent(&mut t);
                    }
                }
                let x = m.lParam.0 as i16 as f32 / self.scale;
                let y = (m.lParam.0 >> 16) as i16 as f32 / self.scale;
                result = self.point(m.message, x, y);
            }
            MOUSE_LEAVE => self.state.selected = None,
            DISMISS | WM_RBUTTONDOWN => {
                self.pressed = false;
                self.state.focus(None)
            }
            WM_KEYDOWN => result = self.key(VIRTUAL_KEY(m.wParam.0 as u16)),
            WM_TIMER if m.wParam.0 == TICK => {
                let time = now(self.state.seconds);
                if time != self.time {
                    self.time = time;
                    self.update_bar()?;
                }
            }
            _ => {}
        }
        self.sync(&old)?;
        Ok(result)
    }
}

fn run_action(hwnd: HWND, action: Action) -> Result<()> {
    let (target, params) = match action {
        Action::Quit => {
            unsafe { PostQuitMessage(0) };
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

pub fn run(demo: bool, verify: bool, macbook: bool, reserve: bool) -> Result<()> {
    unsafe {
        if !AreDpiAwarenessContextsEqual(
            GetThreadDpiAwarenessContext(),
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
        .as_bool()
        {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        }
        RoInitialize(RO_INIT_SINGLETHREADED)?;
        let _queue = CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_NONE,
        })?;
        let instance = GetModuleHandleW(None)?;
        for name in [CLASS, SCENE] {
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
        let (x, y, width) = if demo {
            (40, 80, (screen - 80).min(1400))
        } else {
            (0, 0, screen)
        };
        let desired =
            ((33. + GAP + Menu::Apple.height() + crate::glass::MARGIN) * scale).ceil() as i32;
        let height = 500.max(desired).min(GetSystemMetrics(SM_CYSCREEN) - y - 10);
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
                width,
                h,
                None,
                None,
                Some(instance.into()),
                None,
            )
        };
        let mut picture = None;
        let scene = if demo {
            ensure!(height > 300 && width > 450, "test area is too small");
            let hwnd = create(SCENE, height)?;
            let display = Display::new(hwnd)?;
            display.size(width, height)?;
            let pixels = reference::backdrop(width as u32, height as u32);
            let layer = display.layer(0, 0, &pixels, None)?;
            if !verify {
                picture = Some(pixels);
            }
            Some((hwnd, display, layer))
        } else {
            None
        };
        let hwnd = create(CLASS, 1)?;
        let mut shell = Shell::new(hwnd, width, scale, macbook, reserve)?;
        shell.scene = picture;
        if let Some((back, _, _)) = &scene {
            let _ = ShowWindow(*back, SW_SHOWNOACTIVATE);
        }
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
        let mut phase = 0;
        println!(
            "Glass Shell | width {width}px | DPI {} | bar {}pt",
            GetDpiForWindow(hwnd),
            shell.state.bar()
        );
        let mut m = MSG::default();
        loop {
            match GetMessageW(&mut m, None, 0, 0).0 {
                0 => break,
                -1 => return Err(Error::from_thread().into()),
                _ => {}
            }
            if m.hwnd == hwnd {
                if m.message == RESIZE && !demo {
                    shell.state.focus(None);
                    shell.width = GetSystemMetrics(SM_CXSCREEN);
                    shell.scale = GetDpiForWindow(hwnd) as f32 / 96.;
                    shell.bar = None;
                    shell.layout_changed()?;
                }
                if m.message == WM_TIMER && m.wParam.0 == CHECK {
                    if let Some((back, _, layer)) = &scene {
                        check(&mut shell, *back, layer, phase)?;
                        phase += 1;
                    }
                    continue;
                }
                if let Some(action) = shell.event(&m)? {
                    if verify {
                        bail!("unexpected action in verification")
                    }
                    if let Err(e) = run_action(hwnd, action) {
                        eprintln!("{e}");
                    }
                }
            } else if scene.as_ref().is_some_and(|s| s.0 == m.hwnd) && m.message == WM_LBUTTONDOWN {
                PostMessageW(Some(hwnd), DISMISS, WPARAM(0), LPARAM(0))?;
            }
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        drop(shell);
        if IsWindow(Some(hwnd)).as_bool() {
            DestroyWindow(hwnd)?
        }
        if let Some((hwnd, _, _)) = scene
            && IsWindow(Some(hwnd)).as_bool()
        {
            DestroyWindow(hwnd)?
        }
    }
    Ok(())
}

// In verification mode only, compare known colors and a sharp edge in our second HWND.
// No desktop frame is saved or used as an effect input.
fn check(shell: &mut Shell, background: HWND, layer: &Layer, phase: u32) -> Result<()> {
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
    let pattern = |left: [u8; 3], right: [u8; 3]| -> Result<()> {
        let mut pixels = tiny_skia::Pixmap::new(
            (rect.right - rect.left) as u32,
            (rect.bottom - rect.top) as u32,
        )
        .unwrap();
        let stride = pixels.width() as usize * 4;
        for line in pixels.data_mut().chunks_exact_mut(stride) {
            for (i, p) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let [r, g, b] = if i < px(190.) as usize { left } else { right };
                *p = [r, g, b, 255];
            }
        }
        layer.update(&pixels)?;
        Ok(())
    };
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
            let expected = [r, g, b].map(|channel| {
                (255. * (0.125 + (1. - 0.65 * y) * (y + 1.3 * (channel - y)))).round() as i32
            });
            println!("Menu pixel {pixel:?} | expected {expected:?}");
            ensure!(
                pixel.iter().zip(expected).all(|(&a, b)| a.abs_diff(b) <= 5),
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
            key(VK_ESCAPE)?;
        }
        6 => {
            ensure!(shell.state.open.is_none(), "Escape did not dismiss");
            let ink = sample_at(26., bar / 2.)?;
            println!("Bar on dark {ink:?}");
            ensure!(ink.iter().all(|&v| v > 240), "light ink missing");
            pattern([248; 3], [248; 3])?;
        }
        _ => {
            let ink = sample_at(26., bar / 2.)?;
            println!("Bar on light {ink:?}");
            ensure!(ink.iter().all(|&v| v < 24), "dark ink missing");
            ensure!(
                unsafe { WindowFromPoint(point(100., bar + 15.)) } == background,
                "closed menu blocks input"
            );
            println!("Live backdrop, input, and dismissal verified");
            unsafe { PostQuitMessage(0) }
        }
    }
    Ok(())
}
