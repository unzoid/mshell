mod appbar;
mod backdrop;
mod composition;
mod controls;
mod desktop;
mod dock;
mod glass;
mod ink;
mod live;
mod menu;
mod motion;
mod overlay;
mod paint;
mod reference;
mod spotlight;
mod stage;
mod switches;
mod system;
mod taskbar;

fn main() -> anyhow::Result<()> {
    let mut mode = "";
    let mut macbook = true;
    let mut reserve = false;
    let mut open_spotlight = false;
    let mut with_dock = true;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--compare" if mode.is_empty() && !reserve && !open_spotlight => {
                let (Some(a), Some(b), None) = (args.next(), args.next(), args.next()) else {
                    anyhow::bail!("usage: glass-shell --compare reference.png candidate.png")
                };
                return reference::compare(&a, &b);
            }
            "--macbook" => macbook = true,
            "--compact" => macbook = false,
            "--reserve" => reserve = true,
            "--no-dock" => with_dock = false,
            // Another one of us, which waits to bring the taskbar back.
            "--guard" => {
                let (process, how) = (args.next(), args.next());
                let process = process.and_then(|own| own.parse().ok());
                anyhow::ensure!(process.is_some(), "--guard needs a process");
                taskbar::guard(process.unwrap_or_default(), how.as_deref() == Some("stayed"));
                return Ok(());
            }
            "--spotlight" => open_spotlight = true,
            "--render" | "--demo" | "--verify" if mode.is_empty() => {
                mode = match arg.as_str() {
                    "--render" => "render",
                    "--demo" => "demo",
                    _ => "verify",
                }
            }
            "--help" | "-h" => {
                println!(
                    "glass-shell [--macbook | --compact] [--no-dock] [--spotlight] [--reserve | --demo | --render | --verify]"
                );
                println!("glass-shell --compare reference.png candidate.png");
                return Ok(());
            }
            _ => anyhow::bail!("unexpected argument {arg}"),
        }
    }
    anyhow::ensure!(
        !reserve || mode.is_empty(),
        "--reserve is only supported on the desktop"
    );
    anyhow::ensure!(
        !open_spotlight || mode.is_empty() || mode == "demo",
        "--spotlight is only supported on the desktop or with --demo"
    );
    if mode == "render" {
        return reference::export();
    }
    if mode != "verify" {
        use windows::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
        // A double-click gives us a private console. Leave an existing terminal alone.
        unsafe {
            if GetConsoleProcessList(&mut [0; 2]) == 1 {
                let _ = FreeConsole();
            }
        }
    }
    desktop::run(
        !mode.is_empty(),
        mode == "verify",
        macbook,
        reserve,
        open_spotlight,
        with_dock,
    )
}
