//! The session's messages on their way into the window. The thread that reads them puts each in a queue, joined to
//! the one before it when the two say one thing (an answer's words as they come, one terminal's output), and the
//! window takes them a slice at a time: a few milliseconds' worth, then a frame is drawn and keys are read before
//! the rest is taken. So a burst (a long answer streamed, a build's log in the terminal) never holds the window. An
//! answer's words joined into one long message are taken a piece at a time ([`PIECE`]), and a slice takes at most
//! [`WORDS_A_FRAME`] of them: taking words is quick, laying them out after is not (the clock of a slice does not see
//! it), so the words of a burst are laid out and drawn over a few frames, a key typed meanwhile drawn between them.
//! What waits is bounded: past [`MOST_WAITING`] of the turn's own messages (or [`MOST_WORDS`] bytes of words) they
//! are let go and the window is told so ([`THREAD_BEHIND`]: it asks for the session's state, the turn so far said
//! again).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::Value;

/// How long the window takes messages for before it lets a frame be drawn and takes the rest after it.
pub const BUDGET: Duration = Duration::from_millis(4);

/// The most bytes of an answer's words (or thinking) taken in as one message: more that came joined is taken a piece
/// at a time, each piece a message of its own, so the budget is looked at between them.
pub const PIECE: usize = 1024;

/// The words (and thinking) a slice takes: pieces until it has this many bytes, so two pieces when the first was cut
/// short at a word's end. Measured off-screen on the software renderer, the frame after such a slice of an answer's
/// words is laid out in about 18 ms and drawn in about 11, so a key typed while a long answer streams is drawn within
/// about 30 ms (with twice as many words a slice, about 43 ms).
pub const WORDS_A_FRAME: usize = PIECE;

/// The most of the turn's own messages that wait, as many as the session's channel holds for the window before it is
/// left behind. Others count for nothing here: they are not said again, so none is let go.
pub const MOST_WAITING: usize = 4096;

/// The most bytes of an answer's words and thinking that wait (a terminal's output is held to its own most).
pub const MOST_WORDS: usize = 64 << 20;

/// What the window is told when the turn's messages were let go: it asks for the state again (the turn so far said
/// again with it). Not `behind`, which the session's channel says when every kind may be lost, and on which the
/// terminals, the language servers and the debugger take up their own again too.
pub const THREAD_BEHIND: &str = "thread_behind";

/// The turn's own messages, which the session says again (`state` and the turn so far) once the window asks for it:
/// what is let go when too much waits.
const REBUILT: &[&str] = &[
    "text",
    "reasoning",
    "thought",
    "tool_waiting",
    "tool_start",
    "tool_progress",
    "tool_end",
    "step_end",
    "steps_compacted",
];

/// A picture of the browser's page (`browser_view.rs`): the latest only waits.
const FRAME: &str = "browser_frame";

/// What calls the window to take what has come in (in the window, its trigger registered with Floem).
type Wake = Box<dyn Fn() + std::marker::Send>;

#[derive(Default)]
struct Queue {
    waiting: VecDeque<Value>,
    /// How much of the first message's words its pieces took already.
    cut: usize,
    /// The bytes of words (and thinking) waiting.
    words: usize,
    /// How many of the waiting messages are the turn's own.
    turns: usize,
    /// The window was called to take what is waiting and has not yet found the queue empty.
    called: bool,
    /// A `THREAD_BEHIND` waits: the turn's messages that come meanwhile are let go (the state it asks for says them
    /// again).
    behind: bool,
    wake: Option<Wake>,
    /// How many messages were joined to the one before them (for the tests).
    joined: usize,
    /// How many were let go for want of room (for the tests).
    dropped: usize,
}

impl Queue {
    /// Past the most that may wait: the turn's own messages let go, and one `THREAD_BEHIND` put after the rest.
    /// Once behind, the turn's messages are let go as they come, and what else waits is what must be taken.
    fn bound(&mut self) {
        if self.behind || (self.turns <= MOST_WAITING && self.words <= MOST_WORDS) {
            return;
        }
        let before = self.waiting.len();
        self.waiting.retain(|m| !rebuilt(m));
        self.dropped += before - self.waiting.len();
        // Words are all let go (they are the turn's): the first message, the one cut in pieces if any, is another now.
        (self.words, self.turns, self.cut) = (0, 0, 0);
        self.behind = true;
        self.waiting.push_back(serde_json::json!({"type": THREAD_BEHIND}));
    }
}

/// Whether it is one of the turn's own messages.
fn rebuilt(m: &Value) -> bool {
    m["type"].as_str().is_some_and(|k| REBUILT.contains(&k))
}

/// The bytes of words (or thinking) a message carries.
fn words_of(m: &Value) -> usize {
    match m["type"].as_str() {
        Some("text" | "reasoning") => m["delta"].as_str().map_or(0, str::len),
        _ => 0,
    }
}

/// An answer's words (or thinking) alone, which are cut in pieces ([`piece`]) and laid out a frame's worth at a time:
/// their kind and words. One with more to it (words said again, as the state they follow is) is taken whole.
fn words_alone(m: &Value) -> Option<(&str, &str)> {
    let kind = m["type"].as_str().filter(|k| matches!(*k, "text" | "reasoning"))?;
    let o = m.as_object()?;
    if !o.keys().all(|k| matches!(k.as_str(), "type" | "delta")) {
        return None;
    }
    Some((kind, o.get("delta")?.as_str()?))
}

/// What a slice of the waiting messages took: how many, and whether some are left for after the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slice {
    pub taken: usize,
    pub left: bool,
}

/// The queue between the thread that reads the session's messages and the window, shared by both.
#[derive(Clone, Default)]
pub struct Inbox(Arc<Mutex<Queue>>);

impl Inbox {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What calls the window to take messages from now on; called at once when some came in before it was set.
    pub fn set_wake(&self, wake: impl Fn() + std::marker::Send + 'static) {
        let mut q = self.queue();
        q.wake = Some(Box::new(wake));
        if q.called
            && let Some(w) = &q.wake
        {
            w();
        }
    }

    /// A message read: joined to the one waiting before it when they say one thing, or queued after it. The window
    /// is called when it was not already on its way.
    pub fn put(&self, m: Value) {
        let mut q = self.queue();
        // A picture of the browser's page takes the place of one still waiting: only the latest is drawn.
        if m["type"] == FRAME {
            let before = q.waiting.len();
            q.waiting.retain(|w| w["type"] != FRAME);
            q.dropped += before - q.waiting.len();
        }
        if q.behind && rebuilt(&m) {
            q.dropped += 1;
        } else {
            q.words += words_of(&m);
            if q.waiting.back_mut().is_some_and(|last| join(last, &m)) {
                q.joined += 1;
            } else {
                q.turns += usize::from(rebuilt(&m));
                q.waiting.push_back(m);
            }
            q.bound();
        }
        if !std::mem::replace(&mut q.called, true)
            && let Some(w) = &q.wake
        {
            w();
        }
    }

    /// Takes the waiting messages in order, one to `each` at a time, while `more` says there is time left (always
    /// at least one) and until [`WORDS_A_FRAME`] of an answer's words alone were taken (those said again are left to
    /// the clock, as the state before them is). When some are still waiting the slice says so,
    /// and the window takes them after a frame (the reading thread does not call it meanwhile: it is on its way);
    /// when none are, the next message that comes in calls it.
    pub fn take(&self, mut more: impl FnMut() -> bool, mut each: impl FnMut(Value)) -> Slice {
        let (mut taken, mut words) = (0, 0);
        loop {
            // The lock is let go while a message is taken in, so the reading thread queues meanwhile.
            let next = {
                let mut q = self.queue();
                let q = &mut *q;
                // A long run of words: its next piece now, the rest left first in line (what comes meanwhile is still
                // joined to it), its last piece taken with it.
                let next = match q.waiting.front().map(|m| piece(m, &mut q.cut)) {
                    Some(Some(p)) => Some(p),
                    Some(None) => q.waiting.pop_front().map(|m| {
                        q.turns = q.turns.saturating_sub(usize::from(rebuilt(&m)));
                        rest_of(m, std::mem::take(&mut q.cut))
                    }),
                    None => None,
                };
                let Some(m) = next else {
                    q.called = false;
                    return Slice { taken, left: false };
                };
                q.words = q.words.saturating_sub(words_of(&m));
                if m["type"] == THREAD_BEHIND {
                    q.behind = false;
                }
                m
            };
            words += words_alone(&next).map_or(0, |(_, w)| w.len());
            each(next);
            taken += 1;
            if words >= WORDS_A_FRAME || !more() {
                let mut q = self.queue();
                let left = !q.waiting.is_empty();
                q.called = left;
                return Slice { taken, left };
            }
        }
    }

    /// Takes the waiting messages for at most `budget` (the window's is `BUDGET`), by the clock.
    pub fn take_for(&self, budget: Duration, each: impl FnMut(Value)) -> Slice {
        let start = Instant::now();
        self.take(|| start.elapsed() < budget, each)
    }

    /// How many messages are waiting.
    #[cfg(test)]
    pub fn waiting(&self) -> usize {
        self.queue().waiting.len()
    }

    /// How many messages were joined to the one before them.
    #[cfg(test)]
    pub fn joined(&self) -> usize {
        self.queue().joined
    }

    /// How many messages were let go for want of room.
    #[cfg(test)]
    pub fn dropped(&self) -> usize {
        self.queue().dropped
    }
}

/// The next piece of an answer's words (or thinking) whose words from `cut` on are longer than [`PIECE`]: cut after
/// the last space or line's end within it (in a word only when it has none), a message as `m` is, and `cut` moved on
/// past it. `m` itself is left as it is, and the piece made of its kind and the piece's words alone (the rest of `m`'s
/// words are not copied). Only a message of words alone is cut ([`words_alone`]).
fn piece(m: &Value, cut: &mut usize) -> Option<Value> {
    let (kind, words) = words_alone(m)?;
    let words = words.get(*cut..)?;
    if words.len() <= PIECE {
        return None;
    }
    let mut at = PIECE;
    while !words.is_char_boundary(at) {
        at -= 1;
    }
    if let Some(space) = words[..at].rfind([' ', '\n']) {
        at = space + 1;
    }
    *cut += at;
    Some(serde_json::json!({"type": kind, "delta": &words[..at]}))
}

/// A message taken whole: of its words, those from `cut` on (the pieces before were taken).
fn rest_of(mut m: Value, cut: usize) -> Value {
    if cut > 0
        && let Some(Value::String(words)) = m.get_mut("delta")
    {
        words.drain(..cut.min(words.len()));
    }
    m
}

/// Whether a message has only these fields, each a string but its `id`.
fn only(m: &Value, fields: &[&str]) -> bool {
    m.as_object().is_some_and(|o| {
        o.len() == fields.len() && fields.iter().all(|f| o.get(*f).is_some_and(|v| *f == "id" || v.is_string()))
    })
}

/// Joins `m` to `last` when the two say one thing as one would: an answer's words (or thinking) streamed one after
/// another, one terminal's output. A status is not joined: a part reads each one (what a picker waits for is settled
/// by the status that says it).
fn join(last: &mut Value, m: &Value) -> bool {
    let (kind, field) = match m["type"].as_str() {
        Some(k @ ("text" | "reasoning")) => (k, "delta"),
        Some("term_out") if last["id"] == m["id"] => ("term_out", "data"),
        _ => return false,
    };
    let fields: &[&str] = if kind == "term_out" { &["type", "id", "data"] } else { &["type", "delta"] };
    if last["type"] != kind || !only(last, fields) || !only(m, fields) {
        return false;
    }
    let add = m[field].as_str().unwrap_or("");
    if let Some(Value::String(s)) = last.get_mut(field) {
        s.push_str(add);
        // A terminal's output waiting past the most is cut to its newest half. The driver waits for the window long
        // before that, so only output it no longer paces (a window it took to be gone) gets here. The bytes let go
        // are not acknowledged: at worst the driver waits out one more silence, then counts nothing ahead again.
        if kind == "term_out" {
            crate::terminal::cap_output(s);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serde_json::json;

    use super::*;
    use crate::terminal::OUTPUT_MOST;

    fn counted() -> (Inbox, Arc<AtomicUsize>) {
        let inbox = Inbox::default();
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        inbox.set_wake(move || {
            c.fetch_add(1, Ordering::SeqCst);
        });
        (inbox, calls)
    }

    /// Every message waiting, taken slice after slice with time to spare (as frame after frame): how many slices.
    fn all(inbox: &Inbox, seen: &mut Vec<Value>) -> usize {
        let mut slices = 1;
        while inbox.take(|| true, |m| seen.push(m)).left {
            slices += 1;
        }
        slices
    }

    /// Words are taken quickly and laid out slowly after (by the frame, which the slice's clock does not see): with
    /// all the time there is, a slice takes no more than a frame's words, and what comes after them waits for the
    /// next slice.
    #[test]
    fn a_slice_takes_a_frames_words_at_most_whatever_time_is_left() {
        let (inbox, _) = counted();
        let words = "word ".repeat(WORDS_A_FRAME + 400);
        inbox.put(json!({"type": "text", "delta": words}));
        inbox.put(json!({"type": "status", "running": true}));
        let mut seen = Vec::new();
        let first = inbox.take(|| true, |m| seen.push(m));
        let taken: usize = seen.iter().filter_map(|m| m["delta"].as_str()).map(str::len).sum();
        assert!(first.left && (WORDS_A_FRAME - 5..WORDS_A_FRAME + PIECE).contains(&taken), "{taken} bytes");
        let slices = 1 + all(&inbox, &mut seen);
        let all_words: String = seen.iter().filter_map(|m| m["delta"].as_str()).collect();
        assert_eq!(all_words, words);
        assert_eq!(seen.last().expect("the status")["type"], "status");
        assert!(slices > words.len() / (WORDS_A_FRAME + PIECE), "a frame's words a slice: {slices} slices");
    }

    #[test]
    fn only_the_latest_picture_of_the_browser_waits() {
        let (inbox, _) = counted();
        inbox.put(json!({"type": "browser_frame", "seq": 1}));
        inbox.put(json!({"type": "status", "running": true}));
        for seq in 2..=50 {
            inbox.put(json!({"type": "browser_frame", "seq": seq}));
        }
        let mut seen = Vec::new();
        all(&inbox, &mut seen);
        let kinds: Vec<(&str, u64)> =
            seen.iter().map(|m| (m["type"].as_str().unwrap_or(""), m["seq"].as_u64().unwrap_or(0))).collect();
        assert_eq!(kinds, [("status", 0), ("browser_frame", 50)]);
        assert_eq!(inbox.dropped(), 49);
    }

    #[test]
    fn a_burst_is_joined_into_one_message_for_each_thing_it_says_and_the_window_is_called_once() {
        let (inbox, calls) = counted();
        for n in 0..500 {
            inbox.put(json!({"type": "text", "delta": format!("w{n} ")}));
        }
        for n in 0..200 {
            inbox.put(json!({"type": "term_out", "id": 3, "data": format!("line {n}\r\n")}));
        }
        // Another terminal's output, and a message of another kind, each stand on their own.
        inbox.put(json!({"type": "term_out", "id": 4, "data": "x"}));
        inbox.put(json!({"type": "status", "model": "m", "running": true}));
        inbox.put(json!({"type": "status", "model": "m", "running": false}));
        inbox.put(json!({"type": "text", "delta": "end"}));
        assert_eq!(calls.load(Ordering::SeqCst), 1, "called once for the whole burst");
        let mut seen = Vec::new();
        let slices = all(&inbox, &mut seen);
        let taken = seen.len();
        assert!(slices >= 2, "a frame's words, then the rest: {slices} slices");
        println!("inbox: 704 messages put, {taken} taken in, {} joined", inbox.joined());
        assert_eq!(inbox.joined(), 698);
        // The words joined into one message, taken in pieces of at most `PIECE`.
        let words: String = (0..500).map(|n| format!("w{n} ")).collect();
        let pieces = seen.iter().take_while(|m| m["type"] == "text").count();
        assert_eq!(taken, pieces + 5);
        assert_eq!(pieces, words.len().div_ceil(PIECE));
        let taken_words: String = seen[..pieces].iter().filter_map(|m| m["delta"].as_str()).collect();
        assert_eq!(taken_words, words);
        let seen = &seen[pieces..];
        assert_eq!(seen[0]["data"].as_str().expect("output").lines().count(), 200);
        assert_eq!(seen[1]["id"], 4);
        assert_eq!(seen[2]["running"], true);
        assert_eq!(seen[3]["running"], false);
        assert_eq!(seen[4]["delta"], "end");
        // Found empty: the next message calls the window again.
        inbox.put(json!({"type": "text", "delta": "again"}));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    /// A terminal's output that the window does not take as fast as it comes (`yes`, the driver not waiting) is held
    /// up to `OUTPUT_MOST`, its newest part kept from a line's start; an answer's words are never cut.
    #[test]
    fn a_terminals_output_waiting_is_held_to_the_most_and_its_newest_part_kept() {
        let (inbox, _) = counted();
        let line = "y".repeat(1023) + "\n";
        for n in 0..(2 * OUTPUT_MOST / line.len()) {
            inbox.put(json!({"type": "term_out", "id": 3, "data": format!("{n:07}{line}")}));
        }
        let words = "w ".repeat(OUTPUT_MOST);
        inbox.put(json!({"type": "text", "delta": words}));
        inbox.put(json!({"type": "text", "delta": "end"}));
        let mut seen = Vec::new();
        all(&inbox, &mut seen);
        let out = seen[0]["data"].as_str().expect("output");
        assert!(out.len() <= OUTPUT_MOST && out.len() > OUTPUT_MOST / 2 - line.len(), "{} bytes", out.len());
        assert!(out.starts_with("\x1b[0m") && out[4..11].bytes().all(|b| b.is_ascii_digit()), "{:?}", &out[..12]);
        let last = 2 * OUTPUT_MOST / line.len() - 1;
        assert!(out.ends_with(&format!("{last:07}{line}")));
        // The words, all of them, taken a piece at a time.
        assert!(seen[1..].iter().all(|m| m["type"] == "text"));
        let taken: String = seen[1..].iter().filter_map(|m| m["delta"].as_str()).collect();
        assert_eq!(taken.len(), words.len() + 3);
        assert_eq!(inbox.dropped(), 0);
    }

    /// An answer streamed faster than the window takes it, joined into one long message, is taken a piece at a time,
    /// each cut between words: the budget is looked at between pieces, so a frame is drawn (and a key read) before
    /// the rest. Words that come meanwhile go on after the rest, and what comes after them after all of it.
    #[test]
    fn a_long_run_of_words_is_taken_a_piece_at_a_time_cut_between_words() {
        let (inbox, _) = counted();
        let words: String = (0..3000).map(|n| format!("word{n} ")).collect();
        inbox.put(json!({"type": "text", "delta": words}));
        // One piece a slice: no time to spare.
        let mut seen = Vec::new();
        assert_eq!(inbox.take(|| false, |m| seen.push(m)), Slice { taken: 1, left: true });
        let first = seen[0]["delta"].as_str().expect("words").to_string();
        assert!(first.len() <= PIECE && first.len() > PIECE - 12, "{} bytes", first.len());
        assert!(first.ends_with(' ') && words.starts_with(&first), "cut after a word: {:?}", &first[first.len() - 9..]);
        // Words and a status that come before the rest is taken: the words joined to it, the status after it.
        inbox.put(json!({"type": "text", "delta": "late "}));
        inbox.put(json!({"type": "status", "running": false}));
        let mut slices = 1;
        loop {
            slices += 1;
            if !inbox.take(|| false, |m| seen.push(m)).left {
                break;
            }
        }
        let texts: Vec<&str> = seen.iter().filter_map(|m| m["delta"].as_str()).collect();
        println!("{} bytes of words taken in {} pieces over {slices} slices", words.len(), texts.len());
        assert!(texts.iter().all(|t| t.len() <= PIECE));
        assert!(texts.len() > words.len() / PIECE && slices == texts.len() + 1, "one piece a slice, the status last");
        assert_eq!(texts.concat(), words + "late ");
        assert_eq!(seen.last().expect("the status")["type"], "status");
        assert_eq!(seen.iter().filter(|m| m["type"] == "status").count(), 1);
    }

    #[test]
    fn words_with_more_to_them_or_a_word_longer_than_a_piece_are_taken_as_they_can_be() {
        let (inbox, _) = counted();
        // A message with more to it than words is taken whole.
        let long = "a ".repeat(PIECE);
        inbox.put(json!({"type": "text", "delta": long, "q": 2}));
        // Words said again to this window (the turn so far, after the state it asked for) are taken whole too, as the
        // state before them is.
        inbox.put(json!({"to_face": 0, "type": "reasoning", "delta": long, "replay": true}));
        // One word longer than a piece: cut in it, at a character's edge.
        inbox.put(json!({"type": "status"}));
        inbox.put(json!({"type": "text", "delta": "é".repeat(PIECE)}));
        let mut seen = Vec::new();
        all(&inbox, &mut seen);
        assert_eq!(seen[0]["delta"].as_str().map(str::len), Some(2 * PIECE));
        assert_eq!(seen[0]["q"], 2);
        assert_eq!((seen[1]["type"].as_str(), seen[1]["replay"].as_bool()), (Some("reasoning"), Some(true)));
        assert_eq!(seen[1]["delta"].as_str().map(str::len), Some(2 * PIECE));
        assert_eq!(seen[2]["type"], "status");
        let cut: Vec<&str> = seen[3..].iter().filter_map(|m| m["delta"].as_str()).collect();
        assert_eq!(cut.len(), 2);
        assert_eq!(cut[0].len(), PIECE);
        assert_eq!(cut.concat(), "é".repeat(PIECE));
        // A turn said again, however many words it has, is left to the clock: all of it in one slice with the time.
        for _ in 0..3 {
            inbox.put(json!({"to_face": 0, "type": "text", "delta": long, "replay": true}));
        }
        inbox.put(json!({"type": "status"}));
        assert_eq!(inbox.take(|| true, |_| {}), Slice { taken: 4, left: false });
    }

    /// A window that takes nothing while the session goes on (its thread held): past the most that may wait, the
    /// turn's own messages are let go and it is told once that it is behind (it asks for the state, which says the
    /// turn again); what the turn says until then is let go too, and the rest (a file, an answer to a question) kept.
    #[test]
    fn past_the_most_that_waits_the_turns_messages_are_let_go_for_one_behind() {
        let (inbox, _) = counted();
        inbox.put(json!({"type": "file", "path": "a.rs", "text": "fn main() {}"}));
        inbox.put(json!({"type": "text", "delta": "Looking"}));
        for n in 0..MOST_WAITING {
            inbox.put(json!({"type": "tool_progress", "id": "c1", "progress": n}));
        }
        assert_eq!(inbox.waiting(), 2, "the file, and one behind for the turn's messages let go");
        inbox.put(json!({"type": "ask", "id": 4}));
        for n in 0..10 {
            inbox.put(json!({"type": "text", "delta": format!("w{n} ")}));
        }
        let mut seen = Vec::new();
        inbox.take(|| true, |m| seen.push(m));
        let kinds: Vec<&str> = seen.iter().filter_map(|m| m["type"].as_str()).collect();
        assert_eq!(kinds, ["file", THREAD_BEHIND, "ask"]);
        assert_eq!(inbox.dropped(), MOST_WAITING + 1 + 10);
        // Behind taken: what comes now is kept again.
        inbox.put(json!({"type": "text", "delta": "again"}));
        assert_eq!(inbox.waiting(), 1);
        // Too many bytes of words waiting is too much too.
        inbox.take(|| true, |_| {});
        inbox.put(json!({"type": "text", "delta": "w".repeat(MOST_WORDS + 1)}));
        let mut seen = Vec::new();
        inbox.take(|| true, |m| seen.push(m));
        assert_eq!(seen, [json!({"type": THREAD_BEHIND})]);
        // Past the most of other messages (none the turn's, which are said again): none let go, and none behind.
        let dropped = inbox.dropped();
        inbox.put(json!({"type": "text", "delta": "Looking"}));
        for n in 0..MOST_WAITING + 10 {
            inbox.put(json!({"type": "notice", "text": n}));
        }
        assert_eq!((inbox.waiting(), inbox.dropped()), (MOST_WAITING + 11, dropped));
        let mut seen = Vec::new();
        while inbox.take(|| true, |m| seen.push(m)).left {}
        assert!(seen.iter().all(|m| m["type"] != THREAD_BEHIND), "not behind");
        // The turn's own counted as they wait: taken, they count no more.
        for n in 0..MOST_WAITING {
            inbox.put(json!({"type": "tool_progress", "id": "c1", "progress": n}));
        }
        inbox.put(json!({"type": "notice", "text": "x"}));
        assert_eq!(inbox.dropped(), dropped);
        inbox.put(json!({"type": "tool_end", "id": "c1"}));
        assert_eq!(inbox.dropped(), dropped + MOST_WAITING + 1);
    }

    #[test]
    fn a_message_with_more_to_it_than_words_is_not_joined() {
        let (inbox, _) = counted();
        inbox.put(json!({"type": "text", "delta": "a"}));
        inbox.put(json!({"type": "text", "delta": "b", "q": 2}));
        inbox.put(json!({"type": "reasoning", "delta": "c"}));
        inbox.put(json!({"type": "text", "delta": "d"}));
        assert_eq!(inbox.waiting(), 4);
    }

    #[test]
    fn what_a_slice_has_no_time_for_is_taken_after_a_frame_and_nothing_is_left_behind() {
        let (inbox, calls) = counted();
        for n in 0..10 {
            // Each a message of its own: a notice is never joined.
            inbox.put(json!({"type": "notice", "text": n}));
        }
        // Time for three messages.
        let slice = |inbox: &Inbox, seen: &mut Vec<Value>| {
            let mut left = 3;
            inbox.take(
                || {
                    left -= 1;
                    left > 0
                },
                |m| seen.push(m),
            )
        };
        let mut seen = Vec::new();
        // The rest is said to be left, for the window to take after a frame: the window is not called again at
        // once (on some systems that would take the next slice before the frame is drawn).
        assert_eq!(slice(&inbox, &mut seen), Slice { taken: 3, left: true });
        assert_eq!(calls.load(Ordering::SeqCst), 1, "not called again for the rest");
        assert_eq!(inbox.waiting(), 7);
        // No time at all: one is still taken.
        assert_eq!(inbox.take(|| false, |m| seen.push(m)), Slice { taken: 1, left: true });
        // What comes in meanwhile does not call it: it is on its way.
        inbox.put(json!({"type": "notice", "text": 10}));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let mut slices = 1;
        while slice(&inbox, &mut seen).left {
            slices += 1;
        }
        assert_eq!(slices, 3, "the seven left, three at a time");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let order: Vec<i64> = seen.iter().map(|m| m["text"].as_i64().expect("a number")).collect();
        assert_eq!(order, (0..=10).collect::<Vec<_>>());
        // The last slice found it empty after the last message: the next one calls the window.
        let before = calls.load(Ordering::SeqCst);
        inbox.put(json!({"type": "notice", "text": 11}));
        assert_eq!(calls.load(Ordering::SeqCst), before + 1);
    }

    #[test]
    fn messages_that_came_in_before_the_window_could_be_called_call_it_when_it_can_be() {
        let inbox = Inbox::default();
        inbox.put(json!({"type": "hello"}));
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        inbox.set_wake(move || {
            c.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
