//! What stands in for a system's tray where it is taken out, or where there never was one: the same names, and no
//! icon is ever made.

use super::{Ear, Shown};

/// None is ever made.
#[derive(Debug)]
pub enum Icon {}

impl Icon {
    pub fn new(_: Shown, _: Ear) -> Result<Icon, String> {
        Err("this version has no tray on this system".into())
    }

    pub fn set(&self, _: Shown) {
        match *self {}
    }

    pub fn seen(&self) -> bool {
        match *self {}
    }
}

/// Whether the first thread is ready for the desktop's loop: there is none to run.
pub fn ready() -> bool {
    false
}

/// The desktop's loop, which there is none of: it is over at once.
pub fn run() {}

/// Ends that loop.
pub fn leave() {}
