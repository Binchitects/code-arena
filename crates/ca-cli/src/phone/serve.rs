//! The process phones are answered by (`code-arena phone serve`). Its frame is the door's ([`super::door::run`]): the
//! lock, the lines, the person's own programs, the end. What a phone asks for is the [`super::door::Desk`]'s behind it,
//! and there is none yet: every message is answered `not_there_yet`.

use std::sync::Arc;

use super::door::{self, Empty};

/// Its exit code.
pub fn run() -> i32 {
    door::run(Arc::new(Empty::default()))
}
