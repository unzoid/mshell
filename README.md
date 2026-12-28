# mshell

macOS-style menu bar, Dock, Control Center, Spotlight and right-click menu for Windows 11.

![Screenshot](docs/screenshot.png)

## Build

Needs Rust, the Visual Studio C++ Build Tools and the Windows SDK.

```
cargo build --release
```

## Run

```
target\release\glass-shell.exe --reserve
```

`--demo` opens it in a window instead. Quit from the Apple menu.
