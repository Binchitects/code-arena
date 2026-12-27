//! ssh's own questions (a host's key it has not seen, a password, a passphrase, a second factor), to be asked in the
//! window: ssh starts this program for each (`SSH_ASKPASS`), told by [`ASK`] which window's it is, reads the answer
//! from its output, and takes any other end than 0 as no answer.
//!
//! No ssh is given the variable yet, so nothing is asked this way.

use ca_settings::env::{ASK, Env};

/// This program run by ssh to ask something: what it ends with. None when it was started for anything else. Called
/// before the command line is read: ssh's question is the only argument.
pub fn child() -> Option<i32> {
    Env::from_process().get(ASK).filter(|at| !at.is_empty())?;
    Some(1)
}
