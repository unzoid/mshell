# Glass Shell

Windows 11 menu bar prototype for the primary display. Keep your normal Windows scale. The default 33 pt bar is 41 pixels at 125% and 66 pixels at 200%.

## Try the portable build

Extract the full folder, then run one launcher at a time.

- **Preview.cmd** opens an interactive sample desktop with a synthetic blue wallpaper. Its menu actions can open real Windows applications.
- **Start.cmd** places the bar across your primary display. Explorer reserves space above maximized windows until you quit. Opening a menu leaves the work area unchanged.

Click a title and move across the bar to switch menus. Press and drag to select, or use the arrow keys and Enter. Click elsewhere or press Escape to dismiss. With the bar focused, Escape again quits. You can also choose **Quit Glass Shell** from the Apple menu.

**View** lets you switch bar height and toggle clock seconds for this session. The clock uses Windows local time. No changes are made to startup, the registry, system fonts or display settings.

## Rendering

[GPUI-Glass](https://github.com/unzoid/GPUI-Glass/tree/e2e80a24388ba4dadf7d2def3a5391ad9db0a627) renders the popup with a D3D11 surface, a dark Regular material and a rounded GlassShape. The light, shadow and edge coverage are separated from the background by rendering against two neutral backdrops. A transparent, click-through window carries the visual layers. Its shadow can extend beyond the input region. The material survives hover changes, which update the text and selection layer.

- The preview and exported scenes give the full GPUI-Glass lens access to an application-owned background. This includes samples beyond the menu edges.
- On the desktop, Windows Composition refreshes a live backdrop with blur, saturation and luminance compression under the GPUI highlights and shadow. The shell does not read other windows into the GPUI renderer. Desktop refraction and dispersion over other apps remain incomplete.
- The bar itself is transparent. Windows Composition chooses light or dark lettering from the nearby backdrop. Text and icons use coverage masks. Vector artwork and dynamic text are rasterized with four samples per axis and resolved at the actual display scale.

Finder-style menus contain fixed Windows shortcuts. They do not yet follow the foreground application. Force Quit opens Task Manager. Sleep, Restart and Shut Down are disabled. The status icons are launchers with fixed imagery, including the charging symbol. There is no live battery or Wi-Fi telemetry yet. Explorer and its taskbar stay installed. This build has no Dock or system-wide window decorations.

## MacBook measurements

The source display measured 1470 × 956 pt at 2×. The bar uses the Finder Accessibility frames, including the 1 pt overlap between adjacent titles. Its Apple hit target begins at x = 10 pt and spans 34 pt. The selected background is 42 × 24 pt. The Apple menu begins at (5, 34) pt, measures 229 × 305 pt and has 5 pt padding, 24 pt rows and 11 pt separators. The selected row has an 8 pt radius and an opaque #007AFF fill. A separate GPU test checks shadow falloff against the captured alpha values.

The personal build uses two local grayscale masks under `references/local`, next to the executable or relative to the working directory. They contain only the static Apple and Finder titles and four status symbols. They are split into individual controls and resampled by pixel area. No account row, wallpaper, Mac screenshots or Apple font file is needed at runtime. These masks are excluded from Git. Without them the shell draws vector symbols and Inter, which is also used for the clock and menu rows. The popup text differs from macOS.

## Command line

| Command | Behavior |
| --- | --- |
| `.\glass-shell.exe --demo` | Opens the interactive sample. |
| `.\glass-shell.exe --reserve` | Reserves the desktop strip. |
| `.\glass-shell.exe --reserve --compact` | Uses a 24 pt strip. The default is `--macbook`. |
| `.\glass-shell.exe` | Overlays the bar without reserving space. It may cover window controls. |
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

The GPU test needs D3D11. The live check samples known pixels on our own test windows. It checks the material against solid colors and a sharp split, light and dark bar lettering, the blue hover fill, keyboard navigation, dismissal and input outside the menu.

For the private 2× calibration assets, run these checks after rendering.

```powershell
.\target\release\glass-shell.exe --compare references/local/bar-alpha-topleft@2x.png captures/finder-coverage.png
.\target\release\glass-shell.exe --compare references/local/status-alpha-span@2x.png captures/status-coverage.png
```

The two checks verify placement and coverage of the reused masks. They exclude the clock, popup, backdrop and color response. All packaged previews are Windows outputs. The file named `desktop.png` is the 125% compact test scene and `macbook.png` is a 2× render. The `live.png` capture shows the running Windows preview.
