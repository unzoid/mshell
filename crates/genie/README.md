# Genie

Use one `Genie` on the Dock's per-monitor V2 message thread. Give it physical screen rectangles, including negative origins. Dispatch messages normally. The crate waits for the compositor clock off-thread and calls completions on the message thread.

1. Call `Genie::new()?` and choose `edge` and `effect`. The defaults are `Edge::Bottom` and `Effect::Genie`. The other choices are `Left`, `Right` and `Scale`.
2. Call `genie.prepare(hwnd)?` as the Dock starts tracking each visible window. This disables native DWM transitions for that HWND and measures its invisible resize border. Keep its latest visible frame bounds in the Dock. By the time the minimise event arrives Windows may have moved the window offscreen.
3. On `EVENT_SYSTEM_MINIMIZESTART` from the Dock's out-of-context WinEvent hook, call `genie.minimise(hwnd, frame, tile, done)`. This draws the transition for a minimise already initiated by Windows.
4. Call `genie.aim(hwnd, tile)` as the slot opens or closes. Supply the fitted picture rectangle inside the slot. The Dock owns the layout and the final thumbnail.
5. On a Dock click, call `genie.restore(hwnd, tile, activate, done)` before showing the window. Genie requests the restore under the final frame. Windows controls permission to take foreground focus. A reversal replaces the pending callback. Disabled animations can complete synchronously.
6. Call `genie.forget(hwnd)` when tracking ends. Dropping Genie also clears the transition flags. The flag is write-only and the reset assumes the Windows default. A crash can leave transitions disabled on those HWNDs, so another process has to call `genie::animate_all()` then. No SPI setting is written.

The private [shared thumbnail and compositor interfaces](https://gist.github.com/ADeltaX/c0e565a50d2cedb62dab5c13674cb8b5) were tested on Windows 11 build 26200. A missing interop factory fails initialisation. A failed thumbnail request fades a translucent rectangle. Protected content can also produce a blank picture even if registration succeeds. An elevated app can reject window operations. The game guard prevents startup or new transitions while a VALORANT process is present.

## Play

Run `cargo run -p genie --release --example play -- 660 540 740 620`. The four numbers are left, top, right and bottom. Append one mode to exercise a particular path.

| Mode | Purpose |
| --- | --- |
| `scale` | 200 ms Scale in each direction |
| `left`, `right` | Side Dock. Try `12 495 92 575 left` |
| `reverse` | Turn around after 250 ms |
| `aim` | Change the picture width with the opening slot |
| `multi` | Run two charts together and verify both callbacks |
| `live` | Ask the minimised GDI chart to paint a green patch |
| `compare` | Time one thumbnail through WGC and 96 plain DWM strips |
| `bench` | Measure the host without recording overhead |

The example launches its own no-activate chart process and hooks only that PID. WGC subscribes to one overlay HWND. It cannot verify the composited desktop under the overlay. PNGs and frame timestamps go under `../ref/genie/<pid>-<qpc>` using ffmpeg on PATH. The recorder samples the middle of the run and retains the frames in memory until the test windows close. Times in `qpc.txt` are 100 ns units. Tick statistics measure message dispatch intervals.
