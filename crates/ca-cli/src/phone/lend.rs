//! A program with a session open lends it to the phone process: it joins with `lend_hello`, says the session's state,
//! and passes the session's messages on only while a phone follows it. One thread that waits on a socket, begun and
//! ended by `ide_phone::settings`. Nothing is lent yet.

/// This line's own number (`lend_hello.lend`): a program of another version is lent as long as both know it.
pub const LINE: u64 = 1;
