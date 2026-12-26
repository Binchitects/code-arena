//! The line's number, its sizes and its times. Sizes are bytes of UTF-8.

use std::time::Duration;

/// The number of this protocol. Within one number a message only gains fields; none goes, and none changes its meaning.
pub const PROTOCOL: u64 = 1;
/// The lowest number this build still speaks.
pub const LOWEST: u64 = 1;

/// The longest line before the phone is known, its line end with it.
pub const LINE_BEFORE: usize = 4 * 1024;
/// The longest line a known phone may send, its line end with it.
pub const LINE_TO_COMPUTER: usize = 512 * 1024;
/// The longest line the computer sends, its line end with it: a question's string whole, escaped once more.
pub const LINE_TO_PHONE: usize = 1024 * 1024;
/// The longest line of the page's, and of the shell's, to the engine. One of the page's that is no longer than this
/// always fits [`LINE_TO_COMPUTER`] once the engine made it the phone's ([`ENGINE_ADDS`]).
pub const LINE_TO_ENGINE: usize = LINE_TO_COMPUTER - 4 * 1024;
/// The most a line grows when the engine makes a page's line the phone's: a number of its own (`"n":`, 20 digits, a
/// comma), the word `session` for `row` with a name that is at its longest and written with six signs a letter, and the
/// line end. Everything else is as long as it was or shorter: no message of the page's holds a number of another kind
/// than whole ones, which a page writes digit for digit.
pub const ENGINE_ADDS: usize = 25 + 4 + 6 * super::names::ID + 1;
/// The longest line between the phone process and a program that lends it a session.
pub const LINE_LENT: usize = 1024 * 1024 + 4 * 1024;

/// A message of the person's.
pub const TEXT: usize = 64 * 1024;
/// A question's string of JSON (`phone_ask.body`). One that would be longer is sent cut and says so: it can be denied
/// on the phone and allowed on the computer alone.
pub const BODY: usize = 256 * 1024;
/// A session's page: this many turns at most, and this many bytes (then fewer turns; one turn alone has its longest
/// texts cut).
pub const PAGE_TURNS: usize = 10;
pub const PAGE: usize = 768 * 1024;
/// One answer of `phone_change`: the rest is asked for with its `next`.
pub const CHANGE: usize = 256 * 1024;
/// Rows of one `phone_list`, and hits of one `phone_find`.
pub const ROWS: usize = 100;

/// From the connection's opening to the phone's first line, and from the computer's random bytes to the proof.
pub const SIGN_IN: Duration = Duration::from_secs(5);
/// Lines not signed in yet: all together, and from one address.
pub const UNKNOWN: usize = 8;
pub const UNKNOWN_FROM_ONE: usize = 2;
/// Each side says `alive` this often when it has said nothing else.
pub const ALIVE: Duration = Duration::from_secs(5);
/// A line on which nothing came for this long is lost.
pub const LOST: Duration = Duration::from_secs(15);
/// How long a pairing code lives, and how long the computer waits for the person's Allow.
pub const CODE_LIVES: Duration = Duration::from_secs(120);
/// A phone not seen for this long is let in again only after the person says so on the computer.
pub const AWAY: Duration = Duration::from_secs(30 * 24 * 3600);
/// The engine waits this long before it dials again: 1, 2, 4 ... 30 seconds.
pub const AGAIN_MOST: Duration = Duration::from_secs(30);
/// How long a driver of the computer's own has from its start until its session is lent, and until it took the first
/// words of a new one: `phone_follow` and `phone_new` are answered by then, with an `error` when it did not. At its
/// start it waits for Arena's word on the person's providers (8 seconds at most), for the list of models (30) and for
/// the tool servers (`mcp.startWait`, 3 when nothing is set) one after another, and reads the session from the disk.
/// Where the person set that wait to more than about 45, such a start with all three at their longest does not fit.
pub const BEGINS: Duration = Duration::from_secs(90);
/// How long the phone waits for those two answers: longer than the computer, so that the computer's word is the one that
/// is heard. A driver may first have to wait until another, let go for it, has ended.
pub const BEGINS_HEARD: Duration = BEGINS.saturating_add(Duration::from_secs(30));

/// The wait before try number `n` (0: the first after a line was lost).
pub fn again(n: u32) -> Duration {
    Duration::from_secs(1 << n.min(5)).min(AGAIN_MOST)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_dials_again_after_one_two_four_and_at_most_thirty_seconds() {
        let waits: Vec<u64> = (0..8).map(|n| again(n).as_secs()).collect();
        assert_eq!(waits, [1, 2, 4, 8, 16, 30, 30, 30]);
    }

    #[test]
    fn a_question_of_the_longest_string_fits_its_line() {
        // Each byte of the string is at most two on the line: what is one of JSON's own signs gets a stroke before it,
        // and a control character is written with one inside the string already.
        const { assert!(2 * BODY + 4096 < LINE_TO_PHONE && 6 * TEXT + 4096 < LINE_TO_COMPUTER) }
        const { assert!(PAGE < LINE_TO_PHONE && LINE_TO_PHONE < LINE_LENT) }
        const { assert!(LINE_TO_ENGINE + ENGINE_ADDS <= LINE_TO_COMPUTER && 6 * TEXT + 4096 < LINE_TO_ENGINE) }
    }
}
