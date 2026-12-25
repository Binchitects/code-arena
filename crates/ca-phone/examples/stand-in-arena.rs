//! The stand-in Arena of the tests as a program, to try the app against by hand: no account, no model and no credit of
//! anybody's. `cargo run -p ca-phone --example stand-in-arena -- [PORT] [--second-factor]`
//!
//! It listens on this computer alone. From an emulator the network address is 10.0.2.2, from a phone on a cable
//! 127.0.0.1 after `adb reverse tcp:PORT tcp:PORT`.
#![allow(clippy::unwrap_used)]

#[path = "../tests/stand_in/arena.rs"]
mod arena;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let port = args.iter().find_map(|a| a.parse().ok()).unwrap_or(8443);
    let a = arena::Arena::with("arena", &["ca"], port);
    a.world().second_factor = args.iter().any(|a| a == "--second-factor");
    a.give_chat(
        "The basket's total",
        &[("user", "The total is wrong with a coupon."), ("assistant", "It is taken off twice.")],
    );
    println!("Arena {} at 127.0.0.1", a.url());
    println!("User {}, password {:?}, code {}", arena::USER, arena::PASSWORD, arena::CODE);
    println!("Its CA is crates/ca-net/tests/certs/ca.pem. Ctrl+C ends it.");
    loop {
        std::thread::park();
    }
}
