//! Stub.

use crate::state::{Send, Ui};

pub fn register(_ui: Ui, _send: &Send) {}

pub fn key(_ui: Ui, _key: &floem::keyboard::Key, _mods: floem::keyboard::Modifiers) -> bool {
    false
}
