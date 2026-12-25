//! The pet's icon alone, to look at it on a desktop and to press it: `cargo run -p ca-desk --example tray`.
//!
//! It says what it hears. A line typed changes it: `none`, `asks`, `working`, `failed`, `shown`, `hidden`, `end`.

use std::io::BufRead;

use ca_desk::pet::{self, Asked, Now, Waits};
use ca_desk::{Desk, Heard};

fn main() {
    std::process::exit(ca_desk::main(start));
}

fn start(desk: Desk) {
    let mut now = Now { at_login: Some(false), ..Now::default() };
    let ends = desk.clone();
    let heard = move |heard: Heard| {
        let means = if let Heard::Chosen(id) = &heard { pet::asked(id) } else { None };
        println!("{heard:?} {means:?}");
        if means == Some(Asked::Quit) {
            ends.end(0);
        }
    };
    println!("this desktop shows a tray: {}", ca_desk::shows_trays());
    let tray = match desk.tray(now.look(), now.items(), heard) {
        Ok(tray) => tray,
        Err(why) => {
            println!("no tray: {why:?}");
            return desk.end(1);
        }
    };
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        match line.trim() {
            "shown" => now.shown = true,
            "hidden" => now.shown = false,
            "end" => break,
            sign => {
                (now.waits, now.failed, now.working) = (Vec::new(), sign == "failed", usize::from(sign == "working"));
                if sign == "asks" {
                    now.waits.push(Waits { id: "1".into(), text: "arena: may it run a command?".into() });
                }
            }
        }
        tray.set(now.look(), now.items());
    }
    drop(tray);
    desk.end(0);
}
