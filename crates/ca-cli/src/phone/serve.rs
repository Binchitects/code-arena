//! The process phones are answered by (`code-arena phone serve`): its lock (`guard::PHONE`), the phones connected, the
//! sessions lent, the drivers of its own. It gives each message to the part that answers it and ends when `phone.enabled`
//! goes off. Not there yet: it says so and ends.

/// Its exit code.
pub fn run() -> i32 {
    eprintln!("{}", super::NOT_YET);
    1
}
