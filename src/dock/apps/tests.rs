//! Tests against the real desktop. They only read: no app is started, closed, focused or minimised.

use std::time::{Duration, Instant};

use super::identity::Gatherer;
use super::win::Com;
use super::{Bin, Launch, Watcher};

/// Prints what the Dock would see right now. Run by hand on a live desktop:
/// `cargo test --release shows_what_runs -- --ignored --exact --nocapture`
#[test]
#[ignore = "reads the live desktop; run by hand with --ignored"]
fn shows_what_runs() {
    let _com = Com::init();

    let pins = super::pinned();
    println!("pinned ({}):", pins.len());
    for app in &pins {
        println!(
            "  key={:?} name={:?} launch={} program={}",
            app.key.0,
            app.name,
            describe_launch(&app.launch),
            describe_path(app.program.as_deref())
        );
    }

    let mut gatherer = Gatherer::new();
    let snapshot = gatherer.gather(Bin::default());
    println!("running ({}):", snapshot.running.len());
    for running in &snapshot.running {
        let windows: Vec<String> = running
            .windows
            .iter()
            .map(|w| {
                format!(
                    "{:#x}{}",
                    w.hwnd,
                    if w.minimised { " minimised" } else { "" }
                )
            })
            .collect();
        println!(
            "  key={:?} name={:?} active={} launch={} program={} windows=[{}]",
            running.app.key.0,
            running.app.name,
            snapshot.active.as_ref() == Some(&running.app.key),
            describe_launch(&running.app.launch),
            describe_path(running.app.program.as_deref()),
            windows.join(", ")
        );
    }
    println!(
        "bin: {} items, {} bytes",
        snapshot.bin.items, snapshot.bin.bytes
    );

    // File Explorer has no folder window open most of the time; resolve its program the same way a
    // window of it would be resolved, without opening one.
    let explorer = gatherer.identify_exe(&super::pinned::explorer_exe());
    println!(
        "explorer.exe resolves to key={:?} name={:?} launch={} program={}",
        explorer.key.0,
        explorer.name,
        describe_launch(&explorer.launch),
        describe_path(explorer.program.as_deref())
    );

    for pin in &pins {
        match snapshot.running.iter().find(|r| r.app.key == pin.key) {
            Some(running) => println!(
                "pin {:?} and running {:?} share key {:?}",
                pin.name, running.app.name, pin.key.0
            ),
            None => println!("pin {:?} ({:?}) is not running", pin.name, pin.key.0),
        }
    }
}

fn describe_launch(launch: &Launch) -> String {
    match launch {
        Launch::Id(id) => format!("Id({id:?})"),
        Launch::Path(path) => format!("Path({:?})", path.to_string_lossy()),
    }
}

fn describe_path(path: Option<&std::path::Path>) -> String {
    match path {
        Some(path) => format!("Some({:?})", path.to_string_lossy()),
        None => "None".into(),
    }
}

#[test]
fn watcher_gathers_a_snapshot_and_stops() {
    let watcher = Watcher::new(windows::Win32::Foundation::HWND::default(), 0, 0);
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut first = None;
    while Instant::now() < deadline {
        if let Some(snapshot) = watcher.take() {
            first = Some(snapshot);
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let first = first.expect("the watcher gathers a snapshot when it starts");
    // A second gather over the same desktop sees the same apps in the same places.
    let mut gatherer = Gatherer::new();
    let second = gatherer.gather(Bin::default());
    let keys = |snapshot: &super::Snapshot| -> Vec<String> {
        snapshot
            .running
            .iter()
            .map(|r| r.app.key.0.clone())
            .collect()
    };
    assert_eq!(keys(&first), keys(&second));

    // A request for a fresh snapshot is answered; with nothing changed there is nothing to take.
    watcher.ask();
    std::thread::sleep(Duration::from_millis(300));

    let started = Instant::now();
    drop(watcher);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "drop joins the thread promptly"
    );
}
