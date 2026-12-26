mod appbar;
mod composition;
mod desktop;
mod glass;
mod ink;
mod menu;
mod paint;
mod reference;

fn main() -> anyhow::Result<()> {
    let mut mode = "";
    let mut macbook = true;
    let mut reserve = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--compare" if mode.is_empty() && !reserve => {
                let (Some(a), Some(b), None) = (args.next(), args.next(), args.next()) else {
                    anyhow::bail!("usage: glass-shell --compare reference.png candidate.png")
                };
                return reference::compare(&a, &b);
            }
            "--macbook" => macbook = true,
            "--compact" => macbook = false,
            "--reserve" => reserve = true,
            "--render" | "--demo" | "--verify" if mode.is_empty() => {
                mode = match arg.as_str() {
                    "--render" => "render",
                    "--demo" => "demo",
                    _ => "verify",
                }
            }
            "--help" | "-h" => {
                println!(
                    "glass-shell [--macbook | --compact] [--reserve | --demo | --render | --verify]"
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
    desktop::run(!mode.is_empty(), mode == "verify", macbook, reserve)
}
