mod appbar;
mod appearance;
mod backdrop;
mod clarity;
mod composition;
mod controls;
mod desktop;
mod dock;
mod glass;
mod glyph;
mod guard;
mod ink;
mod live;
mod menu;
mod motion;
mod overlay;
mod paint;
mod prefs;
mod reference;
mod rightclick;
mod spotlight;
mod stage;
mod switches;
mod system;
mod taskbar;
mod widgets;

fn main() -> anyhow::Result<()> {
    if std::env::args_os().nth(1).as_deref() == Some("--rightclick-helper".as_ref()) {
        return rightclick::helper();
    }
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
            "--rightclick-probe" => return rightclick::probe(args.next().unwrap_or_default()),
            "--guard" => return Ok(guard::wait()?),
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
