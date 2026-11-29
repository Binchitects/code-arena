//! The session's messages on their way into the window. The thread that reads them puts each in a queue, joined to
//! the one before it when the two say one thing (an answer's words as they come, one terminal's output), and the
//! window takes them a slice at a time: a few milliseconds' worth, then a frame is drawn and keys are read before
//! the rest is taken. So a burst (a long answer streamed, a build's log in the terminal) never holds the window.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::Value;

/// How long the window takes messages for before it lets a frame be drawn and takes the rest after it.
pub const BUDGET: Duration = Duration::from_millis(4);

/// What calls the window to take what has come in (in the window, its trigger registered with Floem).
type Wake = Box<dyn Fn() + std::marker::Send>;

#[derive(Default)]
struct Queue {
    waiting: VecDeque<Value>,
    /// The window was called to take what is waiting and has not yet found the queue empty.
    called: bool,
    wake: Option<Wake>,
    /// How many messages were joined to the one before them (for the tests).
    joined: usize,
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
        if q.waiting.back_mut().is_some_and(|last| join(last, &m)) {
            q.joined += 1;
        } else {
            q.waiting.push_back(m);
        }
        if !std::mem::replace(&mut q.called, true)
            && let Some(w) = &q.wake
        {
            w();
        }
    }

    /// Takes the waiting messages in order, one to `each` at a time, while `more` says there is time left (always
    /// at least one). When some are still waiting the slice says so, and the window takes them after a frame (the
    /// reading thread does not call it meanwhile: it is on its way); when none are, the next message that comes in
    /// calls it.
    pub fn take(&self, mut more: impl FnMut() -> bool, mut each: impl FnMut(Value)) -> Slice {
        let mut taken = 0;
        loop {
            // The lock is let go while a message is taken in, so the reading thread queues meanwhile.
            let next = {
                let mut q = self.queue();
                match q.waiting.pop_front() {
                    Some(m) => m,
                    None => {
                        q.called = false;
                        return Slice { taken, left: false };
                    }
                }
            };
            each(next);
            taken += 1;
            if !more() {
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
        let Slice { taken, left } = inbox.take(|| true, |m| seen.push(m));
        assert!(!left);
        println!("inbox: 704 messages put, {taken} taken in, {} joined", inbox.joined());
        assert_eq!(taken, 6);
        assert_eq!(inbox.joined(), 698);
        let words: String = (0..500).map(|n| format!("w{n} ")).collect();
        assert_eq!(seen[0], json!({"type": "text", "delta": words}));
        assert_eq!(seen[1]["data"].as_str().expect("output").lines().count(), 200);
        assert_eq!(seen[2]["id"], 4);
        assert_eq!(seen[3]["running"], true);
        assert_eq!(seen[4]["running"], false);
        assert_eq!(seen[5]["delta"], "end");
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
        inbox.take(|| true, |m| seen.push(m));
        assert_eq!(seen.len(), 2);
        let out = seen[0]["data"].as_str().expect("output");
        assert!(out.len() <= OUTPUT_MOST && out.len() > OUTPUT_MOST / 2 - line.len(), "{} bytes", out.len());
        assert!(out.starts_with("\x1b[0m") && out[4..11].bytes().all(|b| b.is_ascii_digit()), "{:?}", &out[..12]);
        let last = 2 * OUTPUT_MOST / line.len() - 1;
        assert!(out.ends_with(&format!("{last:07}{line}")));
        assert_eq!(seen[1]["delta"].as_str().map(str::len), Some(words.len() + 3));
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
