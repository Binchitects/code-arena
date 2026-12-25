//! The icon added to a real desktop, changed and taken away again: on Windows and macOS alone, whose parts were
//! written without a desktop to look at. A program of its own and no list of tests, since macOS gives its menu bar
//! to a program's first thread only, and a test runs on another.
//!
//! On Linux there is nothing to do here: the tests beside `src/linux.rs` have a bus of their own, and the person's
//! is not touched.

#[cfg(not(any(windows, target_os = "macos")))]
fn main() {}

#[cfg(any(windows, target_os = "macos"))]
fn main() {
    use std::sync::mpsc;
    use std::time::Duration;

    use ca_desk::pet::{Now, Waits};
    use ca_desk::{Heard, Why};

    // For what never comes: nothing here takes this long.
    const NEVER: Duration = Duration::from_secs(120);
    let code = ca_desk::main(|desk| {
        let (say, heard) = mpsc::channel();
        let now = Now { at_login: Some(true), ..Now::default() };
        let tray = match desk.tray(now.look(), now.items(), move |h| drop(say.send(h))) {
            Ok(tray) => tray,
            // Taken out by its line: then this is all there is to say.
            Err(Why::NotHere) => return desk.end(if ca_pty::tray::HERE { 1 } else { 0 }),
            Err(Why::Failed(why)) => {
                eprintln!("no tray: {why}");
                return desk.end(2);
            }
        };
        // The menu bar is always there on a Mac. A Windows runner may have no taskbar: it is said, and no failure.
        if cfg!(target_os = "macos") {
            assert_eq!(heard.recv_timeout(NEVER), Ok(Heard::Seen(true)));
        }
        println!("the icon is shown on this desktop: {}", tray.seen());
        let waits = vec![Waits { id: "1".into(), text: "arena: may it run a command & more?".into() }];
        let asks = Now { waits, ..now.clone() };
        tray.set(asks.look(), asks.items());
        tray.set(now.look(), now.items());
        drop(tray);
        // A second one after the first went: nothing of the first is in its way.
        let second = desk.tray(now.look(), now.items(), |_| {}).expect("a second icon");
        drop(second);
        desk.end(0);
    });
    println!("ended with {code}");
    std::process::exit(code);
}
