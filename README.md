# Glass Shell

Windows 11 menu bar and Dock prototype for the primary display. Keep your normal Windows scale. The default 33 pt bar is 41 pixels at 125% and 66 pixels at 200%.

## Try the portable build

Extract the full folder. Preview and the desktop bar can run independently.

- **Preview.cmd** opens a movable, minimizable window called **Glass Shell Preview**. Its wallpaper, bar and panels share a single window. Close it with the title bar or Alt+F4, even while a panel is opening. A second launch restores the existing Preview. The sliders, mute and radio switches operate on sample data. Links to applications and Windows settings, Task View and Cast still open the real thing.
- **Start.cmd** places the bar and the Dock on your primary display. Explorer reserves space for both beside maximized windows until you quit. The Windows taskbar is hidden for that time. Opening a menu leaves the work area unchanged.

Click a title and move across the bar to switch menus. Press and drag to select, or use the arrow keys and Enter. Click elsewhere or press Escape to dismiss. With the bar focused, Escape again quits. You can also choose **Quit Glass Shell** from the Apple menu.

**View** lets you switch bar height and toggle clock seconds for this session. The clock uses Windows local time. Launching the bar leaves existing device settings alone. The program does not install a startup entry for itself or replace Explorer.

## Dock

The Dock follows macOS 27 in the Dark appearance. It shows the Finder, the apps you keep, what else runs, the line, minimized windows and the Trash. The first time it starts with the pins of the Windows taskbar.

- Click an app to open it or bring it forward. An app that starts hops until its first window appears. Middle-click opens another window. Ctrl+click shows the app in File Explorer.
- Right-click an app, or hold the button on it, for its menu: its windows, **Keep in Dock**, **Open at Login**, **Show in Finder**, **Hide** and **Quit**. With Alt held down Quit becomes **Force Quit**. An app that shares its process with another one, such as a web app of a browser, is only asked to close.
- Drag icons to sort them. An icon that is pulled out of the Dock is no longer kept there.
- Minimized windows fly into the Dock and show a live picture of themselves with the icon of their app. Click one to get it back.
- Drop files on an app to open them with it, or on the Trash to move them to the Recycle Bin. Windows asks first when a file can only be deleted for good, such as one on a network drive. **Empty Trash** asks first too.
- Drag the line up or down to resize the Dock. Right-click it for hiding, magnification and its size, the Genie or Scale effect, the Windows taskbar and the look of icons.

**Icon Style** offers Default, Dark, Clear and Tinted. **Tint Color** appears while Tinted is chosen. Windows icons have no layers, so `crates/icon-looks` finds the plate and the sign in the finished picture and lights them again. Some icons come out simpler than their macOS counterparts. The gloss and tint math starts from [IconKit](https://github.com/jhao941/IconKit). Its MIT license is in `crates/icon-looks/IconKit-LICENSE.txt` and in `notices/IconKit.txt` of the portable folder.

Settings are in `%LOCALAPPDATA%\Glass Shell\dock.json`. `tint` takes any color as `#rrggbb`. `size` and `magnified_size` go from 16 to 128.

The Dock hides while an app fills the screen, such as a game or a film. The Genie stays off while VALORANT runs. Nothing is injected into other programs. For its own animation the Dock turns off the minimize animation of Windows for open windows. A second small process waits for the end of the first one, and gives the taskbar and those animations back even after a crash. The animations only come back once VALORANT is closed. If that second process can't start, the taskbar and the animations stay as they are.

Sizes, corners, magnification and durations use the formulas of the Dock on a MacBook. The glass is fitted to 2× screenshots. How long hiding takes was not measured, and 300 ms is a guess. The Dock is always at the bottom of the primary display. Windows of programs that run as administrator can't be moved by it.

## Spotlight

Press **Alt+Space** over the desktop to open Spotlight. If another program has the shortcut, try **Ctrl+Alt+Space**. Start typing to search, or click the empty field or press **Down** to browse.

- **Ctrl+1** through **Ctrl+4** open Applications, Files, Actions and Clipboard. **Ctrl+0** returns to the main search. **Escape** clears the query, backs out of a category or closes Spotlight.
- Right-click a result or press **Ctrl+K** to search its actions. **Ctrl+I** toggles the preview for supported results.
- Type `16+2` or `10 f` to see an answer in the search field. Click the answer to copy it. Click **Show Results** or press **Down** to browse other matches.

The desktop version reads Windows app icons, file previews and clipboard entries. It saves up to 100 text-based clipboard entries in `%LOCALAPPDATA%\glass-shell\spotlight_state.json`.

**Spotlight.cmd** opens the preview directly in Spotlight with sample files and clipboard items. The optional local wallpaper for this preview is `references/local/spotlight-wall.png`. On the desktop, the glass samples whatever is behind the panel.

### Ask an AI

Spotlight uses the signed-in **Codex**, **Claude Code** or **Antigravity** CLI on this Windows account. This includes the preview. Each submitted question uses the selected provider's normal quota. Use a recent CLI version and sign in from a terminal first. The tested versions are Codex 0.180.0, Claude Code 2.1.358 and Antigravity 1.6.4.

- Type `/model` in Spotlight or chat, or press **Ctrl+M**. Filter by provider, model name or ID, such as `/model claude`. Use the arrow keys and **Enter** or click a row. **Escape** backs out. Choose **Model reasoning** to change effort.
- **Fastest available** starts with low reasoning where supported. Codex uses speed hints in its local model catalog, Claude uses the Haiku alias, and Antigravity uses the speed hints and reasoning variants returned by `agy models`. The app uses the provider’s default when it has no speed hint. Actual latency depends on the device, network and provider. The app does not enable paid speed tiers.
- When you open the list, Glass Shell requests any missing Antigravity catalog if the CLI is installed. **Other model…** accepts an exact model ID. **CLI default** leaves the choice to the CLI.
- Type a question and press **Shift+Enter** to ask directly. Enter also sends it when **Ask** is the suggested action. Clicking the empty search microphone opens a blank text chat. No audio is recorded.
- Press **Enter** to send a follow-up. Click the square or press **Escape** to stop. Use **+** for a fresh chat. The sliders in the empty composer also open the model list. Switching providers clears prior messages and keeps your unsent draft.
- Glass Shell saves the provider, model and reasoning level in `%LOCALAPPDATA%\Glass Shell\chat.json`. It keeps the conversation in memory until you leave chat. For context each new question includes up to ten recent completed exchanges, limited to 24 KiB. The CLI and service may keep their own records. Glass Shell supplies no clipboard history, screen captures or file index to the model.

The app looks for `codex.exe`, `claude.exe` and `agy.exe` on PATH and in common install locations, including T3’s active Antigravity build. It runs each request in a temporary directory, with prompts passed through standard input. Missing CLIs, expired logins and unavailable models do not trigger automatic fallback to another account. Claude and Antigravity stream text as it arrives. Codex supplies its answer when the turn completes.

Spotlight uses two unhinted cuts of Inter 4.1, spaced to match SF Pro in macOS captures: Glass Text for small sizes and Glass Display from 17pt. The weather widget has a light cut with only digits. `tools/fonts.py` builds them. The license is in `assets/fonts/OFL.txt` in the source and `notices/Inter.txt` in the portable folder.

The monochrome Codex, Claude and Antigravity symbols use paths from [Lobe Icons](https://github.com/lobehub/lobe-icons) 1.107.0. The portable folder includes the MIT license in `notices/Lobe-Icons.txt`.

Spotlight’s interface icons come from [Phosphor](https://github.com/phosphor-icons/core) 2.1.1 and Windows system glyphs. The portable folder includes Phosphor’s MIT license in `notices/Phosphor.txt`.

## Control Center and Wi-Fi

Click the two-switch icon beside the clock. On the desktop, Control Center reads current device values while the panel is open, and its buttons change Windows directly. Only the rows named Settings and Other Networks leave the shell. When Windows refuses a change, the button goes back to the real state.

| Control | Press | Rest of the tile |
| --- | --- | --- |
| Wi-Fi | The icon switches the radio. | Opens hotspot, the current connection and Other Networks. |
| Bluetooth | The icon switches the radio. | Opens the paired devices. The list is read-only because Windows has no public call to connect one. |
| Nearby | The icon switches Nearby Sharing. | Opens My Devices Only and Everyone Nearby. |
| Dark mode, Taskbar | Switches dark mode, or automatic hiding of the taskbar. | |
| Focus | Switches Do Not Disturb. | |
| Multitasking, Mirroring | Opens Task View, or the Windows Cast panel. | |
| Display | Drag for brightness. | Opens dark mode, night light and HDR. |
| Sound | Drag for volume. The small speaker mutes. | The round button opens the list of outputs. |
| Player | Controls the current Windows media session. | |

- Pressing the Control Center icon again, or Escape, folds an open panel back into its tile. Clicking outside dismisses everything.
- Sliders also work with Tab and the arrow keys. Changing the sound level unmutes it. Brightness requires a single readable DDC/CI monitor on the primary output.
- A switch is dimmed when the PC lacks the hardware, such as a Bluetooth radio or an HDR display.
- Do Not Disturb, night light and the choice of sound output have no public Windows API. The shell uses the same internal interfaces and registry records as Windows itself, so a Windows update could break those three.
- In Preview all switches change sample values only.
- Choose Edit Controls and click two matching shapes to swap them for this session. Three connection tiles and four small circular tiles can move. Click Done or press Escape to finish. Gaps between modules pass clicks through to the underlying window.

## Appearance

Choose Appearance… in the Finder or View menu, or in the menu of the Dock's divider.

- **Liquid Glass** goes from very clear on the left, over the default in the middle, to almost solid on the right. It changes the blur of the menus, panels, Control Center, Dock, Spotlight, widgets and the right-click menu at once. The colour of the glass stays as it is, like on macOS.
- **Icon & widget style** is Default, Dark, Clear or Tinted, for the Dock and the widgets.
- **Show Widgets** puts the weather, a clock and the month on the desktop, below all windows. They let clicks through and never take the focus. The glass shows the wallpaper file of Windows, so an animated wallpaper of another app isn't seen in it. They are on the left when the desktop has no icons, otherwise on the right, and only on the main screen.
- **Weather For** is the city. Nothing is requested before you type or choose one. [Open-Meteo](https://open-meteo.com) gets what you type here to look for cities, and then the coordinates of the one you choose. A city that was chosen in the taskbar of widgets is taken over. Degrees follow the region of Windows.
- **Mac Menu on Right-Click** shows the commands of Explorer in a glass menu, on the desktop and in Explorer windows.

The choices are kept in `%LOCALAPPDATA%\Glass Shell\shell.json`.

## Right-click menu

A mouse hook listens for right clicks on the desktop and in Explorer. It is off while something covers the screen and while Valorant runs, and Windows shows its own menu then. A right click for this menu is held back as a whole. A quick click counts while the pointer moves. Holding the button and pulling a file further is a drag, which is given back to Windows. A helper process asks Windows for the menu, so extensions of other apps run there and not in the shell. It stays ready with these loaded, which takes about 13 MB. Nothing is injected into Explorer. The helper goes on until its command is done, for example while Properties is open, also when the shell quits. Shift+right-click, or Show Windows Menu, opens the menu of Windows, and so does anything the shell isn't sure of. `%LOCALAPPDATA%\Glass Shell\menu.log` says when and why that happened, without what was clicked. Menus inside other apps, Open and Save dialogs, windows with other rights than the shell (run as administrator while the shell is not, or the other way around), and menus opened with the keyboard stay those of Windows. Commands that only exist in the short menu of Windows 11 are missing.

## Rendering

[GPUI-Glass](https://github.com/unzoid/GPUI-Glass/tree/e2e80a24388ba4dadf7d2def3a5391ad9db0a627) renders 12 Clear glass shapes for Control Center. The 64 pt tiles, 140 pt player and 24 pt edit pill each use a lens sized to their shorter dimension. The tint, the light along the edges and the soft blur between the tiles are fitted to MacBook screenshots. With the glass slider in the middle, the blur is 5 pt in a tile and 6 pt in a panel. Menu dropdowns use Regular glass.

Two neutral D3D11 passes isolate light, shadow and edge coverage. A third draws the lens over the backdrop. On the desktop a transparent, click-through window carries the visual layers so the shadow can extend beyond the input region. On hover a tile only fades in a chevron, and a slider shows its thumb. Pressing brightens the glass of the tile. The slider is the Slider component of GPUI-Glass at two thirds of its size. Its white thumb lifts into a clear lens while it is held, and the track stretches when it is pulled past its end. The switches are the Switch component at six sevenths, which is the 54 × 24 pt of macOS. They can be tapped or pulled over. Rows in a panel light up under the pointer in a 294 pt wide shape with 10 pt corners that adds light to the glass. Dragging a compact slider updates just its 64 pt strip. The Display and Sound tiles use continuous 23.5 pt corners on a 64 pt height. Connection tiles and Focus keep their capsule ends.

Timing follows the MacBook recordings. Control Center fades in over 300 ms and out over 250 ms. A tile that opens is one piece of glass that grows into its panel, with the lens redrawn on every frame while the other tiles fade behind it. Closing runs the same motion back and can interrupt the opening. Those frames follow the refresh of the desktop compositor. Finder-style menus switch immediately and fade on dismissal. Keyboard operations and Windows with animation effects disabled use immediate transitions. Input regions update before the exit finishes.

- The preview and exported scenes give the full GPUI-Glass lens access to an application-owned background. This includes samples beyond the menu edges.
- On the desktop, the Windows Magnification API reads the area under an open panel and the same GPUI-Glass lens bends it, so refraction works over other applications. The shell excludes its own windows from that read and stays visible in screenshots. Frames stay in memory, are never saved, and are only read while a panel is open. The lens redraws when those pixels change. Protected video may appear black through the glass. If Windows refuses the read, a Windows Composition blur takes over without refraction.
- Below 200% scaling the lens renders at twice the display density with the MacBook's half-point rim, then averages down. The rim is therefore antialiased instead of a full pixel wide.
- The bar itself is transparent. Windows Composition chooses light or dark lettering from the nearby backdrop. Text and icons use coverage masks. Vector artwork and dynamic text are rasterized with four samples per axis and resolved at the actual display scale.

Finder-style menus contain fixed Windows shortcuts. They do not yet follow the foreground application. Force Quit opens Task Manager. Sleep, Restart and Shut Down are disabled. The bar symbols are static, including the charging and Wi-Fi icons. Network information is live inside the panels. This build has no system-wide window decorations.

## MacBook measurements

The source display measured 1470 × 956 pt at 2×. The bar uses the Finder Accessibility frames, including the 1 pt overlap between adjacent titles. Its Apple hit target begins at x = 10 pt and spans 34 pt. Active titles use 24 pt tall capsules with semicircular ends. The Apple menu begins at (5, 34) pt, measures 229 × 305 pt and has 5 pt padding, 24 pt rows and 11 pt separators. The blue #007AFF selection follows a continuous curve fitted to 21 pixel rows of the 2× hover capture. Control Center has 12 pt insets and 12 pt gaps between tiles. Wi-Fi measures 308 × 240 pt.

The personal build uses two local grayscale masks under `references/local`, next to the executable or relative to the working directory. They contain only the static Apple and Finder titles and four status symbols. They are split into individual controls and resampled by pixel area. No account row, wallpaper, Mac screenshots or Apple font file is needed at runtime. These masks are excluded from Git. Without them the shell draws vector symbols and Inter, which is also used for the clock and menu rows. The popup text differs from macOS.

## Command line

| Command | Behavior |
| --- | --- |
| `.\glass-shell.exe --demo` | Opens the interactive sample. |
| `.\glass-shell.exe --demo --spotlight` | Opens the Spotlight preview. |
| `.\glass-shell.exe --reserve` | Reserves the desktop strip. |
| `.\glass-shell.exe --reserve --compact` | Uses a 24 pt strip. The default is `--macbook`. |
| `.\glass-shell.exe` | Overlays the bar and the Dock without reserving space. They may cover window controls. |
| `.\glass-shell.exe --no-dock` | Leaves the Dock out. It works with `--reserve` as well. |
| `.\glass-shell.exe --verify` | Opens a short visible test using a second window. Keep the pointer outside the test area. |
| `.\glass-shell.exe --render` | Writes synthetic Windows renders, bar crops and coverage masks under `captures`. |
| `.\glass-shell.exe --compare reference.png candidate.png` | Compares equal-sized PNGs and writes `captures/difference.png`. |

## Build and verify

Use the MSVC Rust toolchain pinned in `rust-toolchain.toml`, Visual Studio C++ Build Tools, and a Windows SDK with FXC. GPUI-Glass is pinned to commit `e2e80a2`. GPUI test support supplies the headless renderer used in the live application as well as the reference scenes.

```powershell
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked -- --include-ignored
cargo build --release --locked
.\target\release\glass-shell.exe --verify
.\target\release\glass-shell.exe --render
```

Close existing previews before running the full tests. The GPU test needs D3D11. It checks rendered lens displacement over a stripe, slider corner profiles, tile masks, highlights and menu shadow falloff. The device test only reads status. The switch test flips dark mode, Do Not Disturb, night light, taskbar hiding and Nearby Sharing for a moment and restores each one. The Preview integration test opens and closes panels repeatedly and closes the window during an entrance. `a_hand_works_the_dock` runs the whole app on a hidden desktop and clicks, drags and minimizes there. `poses` shows the Dock on your desktop for five seconds. The `film_dock` tests need `GLASS_DOCK_FILM`, a folder with pictures. The live check samples known pixels on our test windows and exercises the input regions, keyboard, simulated switches and sliders, edit mode, panel expansion and its frame rate, sound output choice, dismissal and both material responses.

For the private 2× calibration assets, run these checks after rendering.

```powershell
.\target\release\glass-shell.exe --compare references/local/bar-alpha-topleft@2x.png captures/finder-coverage.png
.\target\release\glass-shell.exe --compare references/local/status-alpha-span@2x.png captures/status-coverage.png
```

The two checks verify placement and coverage of the reused masks. They exclude the clock, popup, backdrop and color response. All packaged previews are Windows outputs. The file named `desktop.png` is the 125% compact test scene. Files prefixed with `macbook` are 2× renders.
