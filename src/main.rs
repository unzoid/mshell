mod appbar;
mod composition;
mod desktop;
mod menu;
mod paint;
mod reference;

fn main() -> anyhow::Result<()> {
    let mut mode = "";
    let mut macbook = false;
    let mut reserve = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--compare" if mode.is_empty() && !reserve && !macbook => {
                let (Some(a), Some(b), None) = (args.next(), args.next(), args.next()) else {
                    anyhow::bail!("usage: glass-shell --compare reference.png candidate.png")
                };
                return reference::compare(&a, &b);
            }
            "--macbook" => macbook = true,
            "--reserve" => reserve = true,
            "--render" | "--demo" | "--verify" if mode.is_empty() => {
                mode = match arg.as_str() {
                    "--render" => "render",
                    "--demo" => "demo",
                    _ => "verify",
                }
            }
            "--help" | "-h" => {
                println!("glass-shell [--macbook] [--reserve | --demo | --render | --verify]");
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
    desktop::run(!mode.is_empty(), mode == "verify", macbook, reserve)
}
