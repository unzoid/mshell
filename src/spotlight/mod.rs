//! Native 480 Hz macOS Tahoe Spotlight + New Siri Effect overlay backed by a
//! focusable transparent GPUI DirectComposition `WindowKind::PopUp` sharing
//! GPUI's single `ID3D11Device` and `Shell`'s `BackdropEngine`.

pub mod calculator;
mod cli;
pub mod data;
pub mod emoji;
pub mod icons;
pub mod persistence;
pub mod quicklinks;
pub mod siri;
pub mod snippets;
pub mod ui;
pub mod win_ops;
pub mod window_mgmt;

use crate::{
    overlay::{FrameSource, StageBelow},
    stage::Stage,
};
use anyhow::{Context as _, Result};
use gpui::{AsyncApp, WindowHandle};
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicIsize, Ordering},
    },
};
use windows::Win32::{
    Foundation::HWND,
    Graphics::Gdi::InvalidateRect,
    UI::{
        Input::KeyboardAndMouse::SetFocus,
        WindowsAndMessaging::{
            GWL_EXSTYLE, GWL_STYLE, GWLP_HWNDPARENT, GetWindowLongPtrW, HWND_NOTOPMOST, HWND_TOP,
            HWND_TOPMOST, SW_HIDE, SW_SHOW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOZORDER,
            SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, WS_CLIPCHILDREN,
            WS_CLIPSIBLINGS, WS_EX_CLIENTEDGE, WS_EX_DLGMODALFRAME, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_EX_WINDOWEDGE, WS_POPUP,
        },
    },
};

/// Logical glass margin around Spotlight's widest/tallest surfaces for refraction,
/// specular rims, and soft drop shadows.
pub const MARGIN: f32 = 64.0;

/// Maximum Spotlight logical canvas footprint (covers 840pt Files grid & 640pt expanded Siri Chat).
const MAX_CONTENT_W: f32 = 840.0;
const MAX_CONTENT_H: f32 = 640.0;

static PREVIOUS_FOREGROUND_HWND: AtomicIsize = AtomicIsize::new(0);
static SPOTLIGHT_HWND: AtomicIsize = AtomicIsize::new(0);

/// Raw `HWND` (as `isize`) of the user application window that was active right before
/// Spotlight opened. Used by Window Management and Direct Paste (`Ctrl+V`).
pub fn previous_foreground_hwnd() -> Option<isize> {
    let raw = PREVIOUS_FOREGROUND_HWND.load(Ordering::Acquire);
    (raw != 0).then_some(raw)
}

/// Update the tracked pre-Spotlight foreground window handle (primarily for testing/overrides).
#[allow(dead_code)]
pub fn set_previous_foreground_hwnd(hwnd: Option<isize>) {
    PREVIOUS_FOREGROUND_HWND.store(hwnd.unwrap_or(0), Ordering::Release);
}

/// Raw `HWND` (as `isize`) of the Spotlight overlay window, if opened.
#[allow(dead_code)]
pub fn spotlight_hwnd() -> Option<isize> {
    let raw = SPOTLIGHT_HWND.load(Ordering::Acquire);
    (raw != 0).then_some(raw)
}

/// Shell-synchronized actions triggered from Spotlight's Actions mode or Siri.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(clippy::enum_variant_names)]
pub enum SpotlightShellAction {
    ToggleDarkMode,
    ToggleTaskbarAutoHide,
    ToggleFocus,
    ToggleNightLight,
    ToggleWifi,
    ToggleBluetooth,
    ToggleMute,
}

/// Physical-pixel overlay placement & logical pill anchor for Spotlight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpotlightAnchor {
    pub screen_x: i32,
    pub screen_y: i32,
    pub width: i32,
    pub height: i32,
    pub scale: f32,
    /// Logical top Y of the Search Pill / Working Pill / Siri Chat Window inside the overlay.
    pub pill_top: f32,
}

/// Configuration for creating the Spotlight overlay window.
pub struct SpotlightConfig {
    /// True for Desktop mode (`WS_EX_TOPMOST`), false for `--demo` Preview mode (owned non-topmost).
    pub topmost: bool,
    /// True in `--demo` Preview mode (seeds rich sample apps, files, actions, and clipboard items).
    pub demo: bool,
    /// Initial display scale factor.
    pub scale: f32,
    /// Owner `HWND` (`shell.hwnd`, used for Preview ownership).
    pub owner: HWND,
    /// Invoked whenever Spotlight opens (`true`) or dismisses (`false`).
    pub on_visibility: Arc<dyn Fn(bool) + Send + Sync>,
    /// Invoked when Spotlight triggers a Control-Center-synced system toggle.
    pub on_action: Arc<dyn Fn(SpotlightShellAction) + Send + Sync>,
}

/// Compute the centered Spotlight overlay bounds inside `(container_x, container_y, container_w, container_h)`
/// physical pixels (primary monitor in Desktop mode, Preview client rect in `--demo` mode).
///
/// Anchors the top edge of the Search Pill / Working Pill / Siri Chat Window at ~19.9% of
/// container height (clamped cleanly so expanded panels and Preview mode never clip off-screen).
pub fn overlay_bounds(
    container_x: i32,
    container_y: i32,
    container_w: i32,
    container_h: i32,
    scale: f32,
) -> SpotlightAnchor {
    let scale = scale.max(0.5);
    let container_w_pt = container_w as f32 / scale;
    let container_h_pt = container_h as f32 / scale;

    let want_w_pt = (MAX_CONTENT_W + 2.0 * MARGIN).min(container_w_pt.max(520.0));
    let want_h_pt = (MAX_CONTENT_H + 2.0 * MARGIN).min(container_h_pt.max(360.0));

    // Anchor pill top near ~19.9% of screen height (190 pt on 956 pt Retina), while ensuring
    // the full overlay fits inside `container_h_pt` (especially in compact Preview windows).
    let desired_pill_screen_y_pt = (container_h_pt * 0.199).min(200.0);
    let max_overlay_top_pt = (container_h_pt - want_h_pt).max(0.0);
    let overlay_top_pt = (desired_pill_screen_y_pt - MARGIN).clamp(0.0, max_overlay_top_pt);
    let pill_top =
        (desired_pill_screen_y_pt - overlay_top_pt).clamp(12.0, (want_h_pt - 260.0).max(12.0));

    let width = (want_w_pt * scale).round() as i32;
    let height = (want_h_pt * scale).round() as i32;
    let screen_x = container_x + ((container_w - width) / 2);
    let screen_y = container_y + (overlay_top_pt * scale).round() as i32;

    SpotlightAnchor {
        screen_x,
        screen_y,
        width: width.max(16),
        height: height.max(16),
        scale,
        pill_top,
    }
}

/// Handle to the focusable 480 Hz GPUI Spotlight overlay window.
/// All methods are safe to call synchronously on the UI thread (including from Win32 `WndProc`).
#[derive(Clone)]
pub struct Spotlight {
    app: AsyncApp,
    window: WindowHandle<ui::SpotlightView>,
    hwnd: HWND,
    owner: HWND,
    topmost: bool,
    below: Rc<StageBelow>,
    open_flag: Arc<AtomicBool>,
    on_visibility: Arc<dyn Fn(bool) + Send + Sync>,
    cleaned: Rc<Cell<bool>>,
}

impl Spotlight {
    /// Configure and bind the hidden focusable transparent Spotlight GPUI `WindowKind::PopUp`
    /// pre-opened on `stage`'s single shared `ID3D11Device`, and register its teardown hook.
    pub fn open(stage: &Stage, config: SpotlightConfig) -> Result<Self> {
        let app = stage.app();
        let reserved = stage
            .take_spotlight_window()
            .context("Spotlight window was already opened")?;
        let window = reserved.window;
        let hwnd = reserved.hwnd;
        let below = reserved.below;
        let open_flag = Arc::new(AtomicBool::new(false));
        let topmost = config.topmost;

        unsafe {
            // Strip frame/caption borders so client (0, 0) matches window origin 1:1,
            // while keeping the window focusable and mouse-interactive (NO WS_EX_NOACTIVATE / WS_EX_TRANSPARENT).
            SetWindowLongPtrW(
                hwnd,
                GWL_STYLE,
                (WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN).0 as isize,
            );
            let mut ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            ex &= !(WS_EX_WINDOWEDGE
                | WS_EX_DLGMODALFRAME
                | WS_EX_CLIENTEDGE
                | WS_EX_NOACTIVATE
                | WS_EX_TRANSPARENT)
                .0;
            ex |= WS_EX_TOOLWINDOW.0;
            if topmost {
                ex |= WS_EX_TOPMOST.0;
            } else {
                ex &= !WS_EX_TOPMOST.0;
                if !config.owner.0.is_null() {
                    SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, config.owner.0 as isize);
                }
            }
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex as isize);
            let z = if topmost {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            };
            let _ = SetWindowPos(
                hwnd,
                Some(z),
                -32000,
                -32000,
                16,
                16,
                SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
            let _ = ShowWindow(hwnd, SW_HIDE);
        }

        let open_for_win = open_flag.clone();
        let vis_cb = config.on_visibility.clone();
        let action_cb = config.on_action.clone();
        let demo = config.demo;
        let initial_scale = config.scale;

        let _ = app.try_update(|cx| {
            let _ = window.update(cx, |view, _, _| {
                view.configure(hwnd, initial_scale, demo, open_for_win, vis_cb, action_cb);
            });
        });

        let this = Self {
            app,
            window,
            hwnd,
            owner: config.owner,
            topmost,
            below,
            open_flag,
            on_visibility: config.on_visibility,
            cleaned: Rc::new(Cell::new(false)),
        };
        SPOTLIGHT_HWND.store(hwnd.0 as isize, Ordering::Release);

        // Ensure Spotlight GPU resources are released before `Stage` / `RoUninitialize` teardown.
        let quit_clone = this.clone();
        stage.on_quit(move |cx| {
            quit_clone.cleanup_with_app(cx);
        });

        Ok(this)
    }

    /// Spotlight overlay `HWND` (include in `BackdropEngine::set_hidden`).
    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Raw `HWND` (as `isize`) of the foreground window captured right before Spotlight opened.
    #[allow(dead_code)]
    pub fn previous_foreground_hwnd(&self) -> Option<isize> {
        previous_foreground_hwnd()
    }

    /// Whether Spotlight is currently open/visible.
    pub fn is_open(&self) -> bool {
        self.open_flag.load(Ordering::Acquire)
    }

    /// Bind the shared backdrop source (`BackdropFeed` in Desktop, `StaticBackdrop` in Preview).
    pub fn set_backdrop(&self, source: Option<Arc<dyn FrameSource>>) {
        self.below.set_source(source);
    }

    /// Trigger a zero-layout GPU re-composite when live desktop backdrop pixels update.
    pub fn backdrop_changed(&self) {
        if !self.is_open() {
            return;
        }
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |_, win, _| {
                win.present_again();
            });
        });
    }

    /// Show and focus Spotlight at `anchor`.
    pub fn show(&self, anchor: SpotlightAnchor) -> Result<()> {
        let was_open = self.open_flag.swap(true, Ordering::AcqRel);

        // Capture the active foreground window right before Spotlight takes focus
        // so Window Management and Paste-to-Previous-App act on the real window.
        if !was_open {
            let captured = win_ops::capture_previous_foreground_window(
                self.hwnd.0 as isize,
                self.owner.0 as isize,
            );
            match captured {
                Some(h) => PREVIOUS_FOREGROUND_HWND.store(h, Ordering::Release),
                None => {
                    let prev = PREVIOUS_FOREGROUND_HWND.load(Ordering::Acquire);
                    if prev != 0 && !win_ops::is_valid_target_window(prev) {
                        PREVIOUS_FOREGROUND_HWND.store(0, Ordering::Release);
                    }
                }
            }
        }

        unsafe {
            let z = if self.topmost { HWND_TOPMOST } else { HWND_TOP };
            let _ = SetWindowPos(
                self.hwnd,
                Some(z),
                anchor.screen_x,
                anchor.screen_y,
                anchor.width.max(16),
                anchor.height.max(16),
                SWP_FRAMECHANGED,
            );
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.hwnd));
        }

        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, win, cx| {
                view.open_spotlight(anchor, win, cx);
            });
        });

        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }

        if !was_open {
            (self.on_visibility)(true);
        }
        Ok(())
    }

    /// Dismiss Spotlight immediately, hiding & shrinking the swapchain to 16×16 offscreen
    /// and releasing its backdrop GPU texture so idle VRAM drops below 1 MB.
    pub fn dismiss(&self) -> Result<()> {
        let was_open = self.open_flag.swap(false, Ordering::AcqRel);
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, win, cx| {
                view.close_immediately(win, cx);
            });
        });
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            let z = if self.topmost {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            };
            let _ = SetWindowPos(
                self.hwnd,
                Some(z),
                -32000,
                -32000,
                16,
                16,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
        self.below.release_texture();
        if was_open {
            (self.on_visibility)(false);
        }
        Ok(())
    }

    /// Toggle Spotlight open/closed. Returns the new `is_open` state.
    #[allow(dead_code)]
    pub fn toggle(&self, anchor: SpotlightAnchor) -> Result<bool> {
        if self.is_open() {
            self.dismiss()?;
            Ok(false)
        } else {
            self.show(anchor)?;
            Ok(true)
        }
    }

    /// Reposition Spotlight (e.g., when Preview window moves or display DPI/resolution changes).
    pub fn reposition(&self, anchor: SpotlightAnchor) -> Result<()> {
        if !self.is_open() {
            return Ok(());
        }
        unsafe {
            let z = if self.topmost { HWND_TOPMOST } else { HWND_TOP };
            let flags = if self.topmost {
                SWP_NOACTIVATE
            } else {
                SWP_NOACTIVATE | SWP_NOZORDER
            };
            let _ = SetWindowPos(
                self.hwnd,
                Some(z),
                anchor.screen_x,
                anchor.screen_y,
                anchor.width.max(16),
                anchor.height.max(16),
                flags,
            );
        }
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, win, cx| {
                view.update_anchor(anchor, win, cx);
            });
        });
        Ok(())
    }

    /// Notify Spotlight that the Windows clipboard changed (`WM_CLIPBOARDUPDATE`).
    pub fn on_clipboard_update(&self) {
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, _, cx| {
                view.on_clipboard_update(cx);
            });
        });
    }

    /// Release all D3D11/GPU resources cleanly before WinRT/COM shutdown.
    pub fn close_and_cleanup(&self) {
        if self.cleaned.replace(true) {
            return;
        }
        self.open_flag.store(false, Ordering::Release);
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, win, cx| {
                view.close_immediately(win, cx);
                uiui_render::set_below(None, win);
            });
        });
        unsafe {
            if !self.hwnd.0.is_null() {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        self.below.clear_gpu();
    }

    fn cleanup_with_app(&self, cx: &mut gpui::App) {
        if self.cleaned.replace(true) {
            return;
        }
        self.open_flag.store(false, Ordering::Release);
        let _ = self.window.update(cx, |view, win, cx| {
            view.close_immediately(win, cx);
            uiui_render::set_below(None, win);
        });
        unsafe {
            if !self.hwnd.0.is_null() {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        self.below.clear_gpu();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_bounds_centers_and_anchors_pill_near_20_percent() {
        let a = overlay_bounds(0, 0, 2940, 1912, 2.0);
        // Full 840pt + 2*64pt = 968pt -> 1936px wide, centered horizontally.
        assert_eq!(a.width, 1936);
        assert_eq!(a.screen_x, (2940 - 1936) / 2);
        // Pill top in screen pt should be ~190 pt (~19.9% of 956 pt).
        let pill_screen_y_pt = a.screen_y as f32 / 2.0 + a.pill_top;
        assert!(
            (pill_screen_y_pt - 190.2).abs() < 2.0,
            "pill_screen_y_pt={pill_screen_y_pt}"
        );
    }

    #[test]
    fn overlay_bounds_clamps_cleanly_in_preview_window() {
        let a = overlay_bounds(100, 80, 1200, 990, 1.5);
        assert!(a.screen_x >= 100);
        assert!(a.screen_y >= 80);
        assert!(a.screen_x + a.width <= 1300);
        assert!(a.screen_y + a.height <= 1070);
        assert!(a.pill_top >= 12.0);
    }

    #[test]
    fn previous_foreground_hwnd_tracks_valid_and_cleared_states() {
        set_previous_foreground_hwnd(None);
        assert_eq!(previous_foreground_hwnd(), None);
        set_previous_foreground_hwnd(Some(0x1234));
        assert_eq!(previous_foreground_hwnd(), Some(0x1234));
        set_previous_foreground_hwnd(None);
        assert_eq!(previous_foreground_hwnd(), None);
    }
}
