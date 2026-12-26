# Glass Shell

A Windows 11 prototype of a macOS-style menu bar. The first release draws a dark bar on the primary display and maps Finder-style menus to Windows folders and settings. The clock uses local time. Explorer, the taskbar, the registry, and startup settings stay in place.

## Try it

Extract the portable folder. **Preview.cmd** opens a sample desktop with two native windows. **Start.cmd** opens the bar across your primary display and reserves space for maximized windows until you quit. Run one copy at a time.

Click a title and move across the bar to switch menus. Press and drag to select, or use the arrow keys and Enter. Click elsewhere or press Escape to dismiss. With the bar focused, Escape again quits. The Apple menu also has **Quit Glass Shell**. In the View menu, toggle the MacBook height or clock seconds. Preferences last for this session.

From PowerShell in the portable folder, these switches are available.

| Command | Behavior |
| --- | --- |
| `.\glass-shell.exe --demo` | Opens a 1400 × 500 px test scene on a large enough display. Menu items launch real applications. |
| `.\glass-shell.exe --reserve` | Asks Explorer for a strip above maximized windows. Closing normally releases it. |
| `.\glass-shell.exe` | Overlays the bar at the top of the desktop. It may cover window controls. |
| `.\glass-shell.exe --reserve --macbook` | Uses the measured 33 pt bar height with desktop reservation. |
| `.\glass-shell.exe --verify` | Runs a short, visible check against a second test window and exits. Keep the pointer outside the test scene. |
| `.\glass-shell.exe --render` | Writes GPUI-Glass scenes and open and idle bar crops under `captures`. |
| `.\glass-shell.exe --compare reference.png candidate.png` | Compares equal-sized PNGs and writes `captures/difference.png`. |

## What actually runs

The live window uses a [Windows Composition backdrop brush](https://learn.microsoft.com/en-us/uwp/api/windows.ui.composition.compositor.createbackdropbrush) and a [composition effect graph](https://learn.microsoft.com/en-us/uwp/api/windows.ui.composition.compositor.createeffectfactory). Two blurred samples feed an arithmetic product and a color matrix derived from [GPUI-Glass](https://github.com/unzoid/GPUI-Glass/tree/e2e80a24388ba4dadf7d2def3a5391ad9db0a627). This handles luminance compression, saturation, black level and white level. DWM updates the backdrop. The application uploads its own foreground surfaces only when something changes. The optional [appbar registration](https://learn.microsoft.com/en-us/windows/win32/shell/application-desktop-toolbars) reserves the strip independently of the open menu.

Full lens displacement runs in the offscreen GPUI-Glass renderer against an application-owned test pattern. The live desktop has blur and adaptive color, with an approximate rim. It lacks per-pixel refraction, spectral dispersion, variable blur and the full shadow. The desktop path uses no screen-recording loop or code inside another process. Verification reads individual test pixels only.

The menus are fixed shortcuts. They do not mirror the foreground application's commands. The status icons are launchers, with no network or battery telemetry. No Dock or window chrome is installed. There is no system-wide change to fonts or corners.

## Reference and verification

The MacBook Air report measured a 1470 × 956 pt desktop at 2× on macOS 27.2.1, a 33 pt bar, and a 179 pt camera area between x = 645.5 and 824.5 pt. The menu font measured 13 pt with 16 pt line height and a 13 pt baseline. The application title was bold. The menu bar PNG and Accessibility frames were unavailable during the locked session. The 24 pt desktop height, padding, corner shapes and icons remain provisional.

Windows uses the Inter faces bundled by GPUI-Glass. The regular advance scale is fit to “Edit View Window Help” at 139.65 pt and the bold scale to “File” at 22.84 pt. The independent regular “File” check came out at 21.07 pt, versus 21.06 pt measured on the Mac. Different outlines and antialiasing remain visible.

Keep Windows at the normal scale. The 125% scene is 1400 × 500 px with a 30 px bar. The 2× scene is a 2940 × 800 px top crop with a 66 px bar. The word “macbook” in an output filename describes a render profile. All included previews are Windows outputs.

For reference comparisons, use the same wallpaper, application, clock, profile, crop and color space. For the built-in Mac display compare a 2940 × 66 px menu strip with `captures/macbook-idle.png`. The diff counts any changed premultiplied RGBA channel, reports the mean and worst absolute channel error, and shows the largest error at each pixel in red at 4× gain and green at 1×. It does no rescaling or color profile conversion. A mismatched wallpaper or clock also changes these numbers.

## Build from the repository

Use the MSVC Rust toolchain pinned in `rust-toolchain.toml`, Visual Studio C++ Build Tools, and a Windows SDK with the FXC shader compiler. GPUI-Glass is pinned to commit `e2e80a2`. Local edits to a sibling checkout are separate. The headless reference renderer uses GPUI's test support.

```powershell
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --release --locked
.\target\release\glass-shell.exe --verify
.\target\release\glass-shell.exe --render
```

The live check changes the lower window between two solid colors and a sharp split. It tests color response, spatial mixing, opening, separator skipping, title switching, dismissal and input outside the menu. It does not measure latency, GPU load or 480 Hz behavior.
