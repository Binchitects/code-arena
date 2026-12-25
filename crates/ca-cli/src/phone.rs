//! Phones: the computer's side of the Android app. One process (`code-arena phone serve`) answers the paired phones
//! while `phone.enabled` is on; programs with a session open lend it to that process. What is said is
//! docs/phone-protocol.md, and what phone and computer must have alike is `ca_phone::wire`.
//!
//! **Nothing of it is served in this version.** [`on`] is false whatever the settings say, the commands say so, and no
//! code here listens, starts a process or a thread, or writes a file. The files below are where it is built.

use ca_settings::Settings;

#[allow(dead_code)]
pub mod addresses;
#[allow(dead_code)]
pub mod cert;
#[allow(dead_code)]
pub mod door;
#[allow(dead_code)]
pub mod flows;
#[allow(dead_code)]
pub mod follow;
#[allow(dead_code)]
pub mod lend;
#[allow(dead_code)]
pub mod list;
#[allow(dead_code)]
pub mod pair;
#[allow(dead_code)]
pub mod passes;
#[allow(dead_code)]
pub mod phones;
#[allow(dead_code)]
pub mod qr;
pub mod serve;
#[allow(dead_code)]
pub mod threads;

/// The folder in Code Arena's data for the computer's key and the paired phones. In no backup: another computer that
/// had the key would be this one to every phone (`backup.rs` looks).
#[allow(dead_code)]
pub const FOLDER: &str = "phone";

pub const NOT_YET: &str = "Phones cannot be connected in this version of Code Arena: the Android app is not there yet.";

/// Whether phones are answered. Every part asks this and nothing else. Until there is a process that serves them it is
/// false: `phone.enabled` is not read.
#[allow(dead_code)]
pub fn on(_settings: &Settings) -> bool {
    false
}
