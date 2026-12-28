# Genie

Use one `Genie` in the Dock's process. It draws on a thread of its own, so nothing the Dock does can hold it up. Give it physical screen rectangles, including negative origins.

1. Call `Genie::new()?` and choose `effect`, `Effect::Genie` or `Effect::Scale`. `windows()` are its own windows, which the glass of the Dock has to leave out.
2. Call `genie.prepare(hwnd)?` as the Dock starts tracking each visible window. This disables native DWM transitions for that HWND. Keep its latest visible frame bounds in the Dock. By the time the minimise event arrives Windows may have moved the window offscreen.
3. On `EVENT_SYSTEM_MINIMIZESTART` from the Dock's out-of-context WinEvent hook, call `genie.minimise(hwnd, frame, tile, done)`. This draws the transition for a minimise already initiated by Windows.
4. Call `genie.aim(hwnd, tile)` as the slot opens or closes. Supply the fitted picture rectangle inside the slot. The Dock owns the layout and the final thumbnail.
5. On a Dock click, call `genie.restore(hwnd, tile, activate, done)` before showing the window. Genie requests the restore under the final frame. Windows controls permission to take foreground focus. A reversal goes on from where the window is and replaces the pending callback. Callbacks run on the thread of the genie.
6. Call `genie.forget(hwnd)` when tracking ends. Dropping Genie also clears the transition flags. The flag is write-only and the reset assumes the Windows default. A crash can leave transitions disabled on those HWNDs, so another process has to call `genie::animate` for them then. No SPI setting is written.

## How it draws

A flight begins with the live DWM thumbnail in place of the window, which is there at once. One picture is taken of it with Windows.Graphics.Capture, and a pixel shader bends that picture for every refresh of the screen. On the way back the last picture covers the window for 120 ms and fades in 80 ms, as some apps show a blank frame first.

The private [shared thumbnail interfaces](https://gist.github.com/ADeltaX/c0e565a50d2cedb62dab5c13674cb8b5) were tested on Windows 11 build 26200. Without them `new` fails. Protected content can give a blank picture. An elevated app can reject window operations. The game guard prevents startup or new transitions while a VALORANT process is present.

## Play

Run `cargo run -p genie --release --example play -- 660 540 740 620`. The four numbers are left, top, right and bottom of the place in the Dock. `scale`, `reverse` or `multi` after them plays the other effect, turns around on the way, or moves two windows. `GENIE_LARGE=1` uses a window of 2368 by 1180. It prints how many pictures were drawn, the gaps between them, the processor time and the memory. The example launches its own chart process, takes no focus, and hooks only that process.
