//! Native 480 Hz macOS Tahoe Spotlight + New Siri Effect overlay backed by a
//! focusable transparent GPUI DirectComposition `WindowKind::PopUp` sharing
//! GPUI's single `ID3D11Device` and `Shell`'s `BackdropEngine`.

pub mod calculator;
mod cli;
pub mod data;
pub mod emoji;
#[cfg(test)]
mod film;
pub mod icons;
pub mod persistence;
pub mod quicklinks;
pub mod siri;
pub mod snippets;
pub mod ui;
pub mod win_ops;
pub mod window_mgmt;

use crate::overlay::{self, FrameSource, Overlay, StageBelow};
use anyhow::Result;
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
            GWLP_HWNDPARENT, HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, SW_HIDE, SW_SHOW,
            SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow,
            SetWindowLongPtrW, SetWindowPos, ShowWindow,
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
    /// Logical distance between the field and the top of the window.
    pub pill_top: f32,
    /// The size that the field grows from.
    pub source_width: f32,
    pub source_height: f32,
}

impl SpotlightAnchor {
    /// Where the window goes, in pixels of the screen.
    pub fn place(&self) -> crate::backdrop::CaptureRect {
        crate::backdrop::CaptureRect {
            x: self.screen_x,
            y: self.screen_y,
            w: self.width.max(16) as u32,
            h: self.height.max(16) as u32,
        }
    }

    /// Where the field and the results below it begin, in points.
    pub fn positions(&self, field_h: f64) -> (f64, f64) {
        let inset = f64::from(self.pill_top);
        (inset, inset + field_h + siri::PANEL_GAP)
    }
}

/// Configuration for creating the Spotlight overlay window.
pub struct SpotlightConfig {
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

/// Where Spotlight goes in the given part of the screen, in physical pixels: in the middle, a
/// little above the center, as on a Mac.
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

    let width = (want_w_pt * scale).round() as i32;
    let height = (want_h_pt * scale).round() as i32;
    let above = (0.2 * container_h as f32 - MARGIN * scale).max(0.) as i32;

    SpotlightAnchor {
        screen_x: container_x + (container_w - width) / 2,
        screen_y: container_y + above,
        width: width.max(16),
        height: height.min(container_h - above).max(16),
        scale,
        pill_top: MARGIN,
        source_width: siri::PILL_W as f32 * 0.86,
        source_height: siri::PILL_H as f32 * 0.9,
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
    /// Bind the focusable overlay opened alongside the stage.
    pub fn open(overlay: Overlay<ui::SpotlightView>, config: SpotlightConfig) -> Result<Self> {
        let Overlay {
            app,
            window,
            hwnd,
            below,
            topmost,
        } = overlay;
        let open_flag = Arc::new(AtomicBool::new(false));
        if !topmost && !config.owner.0.is_null() {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, config.owner.0 as isize);
            }
        }

        let open_for_win = open_flag.clone();
        let vis_cb = config.on_visibility.clone();
        let action_cb = config.on_action.clone();
        let demo = config.demo;
        let initial_scale = config.scale;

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

        let quit_clone = this.clone();
        this.app.try_update(|cx| {
            window.update(cx, |view, _, _| {
                view.configure(hwnd, initial_scale, demo, open_for_win, vis_cb, action_cb);
            })?;
            cx.on_app_quit(move |cx| {
                quit_clone.cleanup_with_app(cx);
                async {}
            })
            .detach();
            Ok::<_, anyhow::Error>(())
        })??;
        SPOTLIGHT_HWND.store(hwnd.0 as isize, Ordering::Release);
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

    /// Draw once more, with the glass as it was chosen now.
    pub fn look_again(&self) {
        if !self.is_open() {
            return;
        }
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |_, win, cx| {
                cx.notify();
                win.refresh();
            });
        });
    }

    /// Show and focus Spotlight at `anchor`.
    pub fn show(&self, anchor: SpotlightAnchor) -> Result<()> {
        self.present(anchor, false)
    }

    pub fn show_chat(&self, anchor: SpotlightAnchor) -> Result<()> {
        self.present(anchor, true)
    }

    fn present(&self, anchor: SpotlightAnchor, chat: bool) -> Result<()> {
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
            if chat {
                let _ = overlay::put(
                    self.hwnd,
                    Some(z),
                    anchor.place(),
                    SWP_FRAMECHANGED | SWP_NOACTIVATE,
                );
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            } else {
                let _ = overlay::put(self.hwnd, Some(z), anchor.place(), SWP_FRAMECHANGED);
                let _ = ShowWindow(self.hwnd, SW_SHOW);
                let _ = SetForegroundWindow(self.hwnd);
                let _ = SetFocus(Some(self.hwnd));
            }
        }

        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, win, cx| {
                if chat {
                    view.open_chat(anchor, win, cx);
                } else {
                    view.open_spotlight(anchor, win, cx);
                }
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

    /// Closes it the way it came.
    pub fn fold(&self) {
        let _ = self
            .app
            .try_update(|app| self.window.update(app, |view, win, cx| view.fold(win, cx)));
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
        let (level, how) = if self.topmost {
            (HWND_TOPMOST, SWP_NOACTIVATE)
        } else {
            (HWND_TOP, SWP_NOACTIVATE | SWP_NOZORDER)
        };
        let _ = overlay::put(self.hwnd, Some(level), anchor.place(), how);
        let _ = self.app.try_update(|app| {
            let _ = self.window.update(app, |view, win, cx| {
                view.update_anchor(anchor, win, cx);
            });
        });
        Ok(())
    }

    /// See [`crate::overlay::rest`].
    pub fn rest(&self) {
        crate::overlay::rest(self.hwnd);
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
    fn calculator_and_web_action_for_widget_query() {
        let data = data::SpotlightData::new(true);
        let results = data.search("18% of 240", data::SearchFilter::All);
        let answer = results[0].calc.as_ref().unwrap();
        assert_eq!(answer.primary_value, "43.2");
        assert!(results.iter().any(|r| r.item_id == "fallback:google"
            && matches!(r.kind, data::SearchResultKind::FallbackSearch { .. })));
    }

    #[test]
    fn it_floats_in_the_middle_above_the_center() {
        for (x, y, w, h, scale) in [
            (0, 0, 2940, 1912, 2.),
            (0, 0, 2368, 1332, 1.25),
            (100, 80, 1200, 990, 1.5),
        ] {
            let a = overlay_bounds(x, y, w, h, scale);
            assert!((a.screen_x + a.width / 2 - (x + w / 2)).abs() <= 1);
            assert!(a.screen_y + a.height <= y + h);
            let (field, results) = a.positions(siri::PILL_H);
            let top = a.screen_y - y + (field as f32 * scale) as i32;
            assert!(top > h / 10 && top < h / 2, "{top} of {h}");
            assert_eq!(results, field + siri::PILL_H + siri::PANEL_GAP);
        }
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
