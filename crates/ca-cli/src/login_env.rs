//! The variables a person's own terminal on the host has: `ssh` starts a window's driver there without them (a PATH
//! that `~/.bashrc` makes, say), so the driver is to ask the login shell for them and start itself anew with them.
//!
//! Nothing is asked yet: the driver has the variables `ssh` gave it.

use std::ffi::OsStr;

/// The first argument of this program when the login shell runs it to say its variables.
const CHILD: &str = "__login-env";

/// This program run by the login shell: what it ends with. None when it was started for anything else.
pub fn child(first: Option<&OsStr>) -> Option<i32> {
    (first? == CHILD).then_some(0)
}

/// Called by a driver of a window on another computer (`ide --stdio` with no `--client` and no `--folders`) once its
/// command line is read, before the runtime and before anything is read of its input or written to its output.
/// `session`: the one it is to take up (`--resume`), which may be there still, with the variables it has.
pub fn before_the_driver(_session: Option<&str>) {}
