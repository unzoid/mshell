use anyhow::Result;
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::w,
};
pub const WINDOW: RECT = RECT {
    left: 100,
    top: 140,
    right: 580,
    bottom: 460,
};

pub const SECOND: RECT = RECT {
    left: 610,
    right: 1090,
    ..WINDOW
};
unsafe extern "system" fn paint(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                SetBkMode(dc, TRANSPARENT);
                SetTextColor(dc, COLORREF(0xffffff));
                for v in 0..8 {
                    for u in 0..12 {
                        let mut cell = RECT {
                            left: u * 40,
                            top: v * 40,
                            right: (u + 1) * 40,
                            bottom: (v + 1) * 40,
                        };
                        let col = COLORREF(
                            (32 + u * 13
                                + ((40 + v * 16) << 8)
                                + ((116 + 70 * ((u + v) % 2)) << 16))
                                as u32,
                        );
                        let brush = CreateSolidBrush(col);
                        FillRect(dc, &cell, brush);
                        let _ = DeleteObject(brush.into());
                        let mut label = format!("{}{}", (b'A' + u as u8) as char, v)
                            .encode_utf16()
                            .collect::<Vec<_>>();
                        DrawTextW(
                            dc,
                            &mut label,
                            &mut cell,
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                        );
                    }
                }
                let _ = EndPaint(h, &ps);
                LRESULT(0)
            }
            WM_APP => {
                let dc = GetDC(Some(h));
                let marker = CreateSolidBrush(COLORREF(0x00ff00));
                FillRect(
                    dc,
                    &RECT {
                        left: 60,
                        top: 60,
                        right: 140,
                        bottom: 140,
                    },
                    marker,
                );
                let _ = DeleteObject(marker.into());
                ReleaseDC(Some(h), dc);
                LRESULT(0)
            }
            WM_TIMER => {
                let _ = DestroyWindow(h);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(h, msg, w, l),
        }
    }
}
pub fn run(second: bool) -> Result<()> {
    anyhow::ensure!(!genie::game_running());
    unsafe {
        let class = w!("Glass.Genie.Chart");
        let instance = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(paint),
            hInstance: instance,
            lpszClassName: class,
            ..Default::default()
        });
        let h = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            class,
            class,
            WS_POPUP | WS_MINIMIZEBOX,
            if second { SECOND.left } else { WINDOW.left },
            WINDOW.top,
            480,
            320,
            None,
            None,
            Some(instance),
            None,
        )?;
        DwmSetWindowAttribute(
            h,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&DWMWCP_ROUND as *const _ as *const u8).cast(),
            4,
        )?;
        SetTimer(Some(h), 1, 3500, None);
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        let _ = UpdateWindow(h);
        println!("{}", h.0 as usize);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            DispatchMessageW(&m);
        }
    }
    Ok(())
}
