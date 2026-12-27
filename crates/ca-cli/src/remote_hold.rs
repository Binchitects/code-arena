//! A session on an SSH host that goes on when the link to its window drops, and is taken up where it is by the same
//! window. The driver that ssh started stays the driver: when its link drops it is *held* (its turn, its jobs and its
//! terminals go on), and the next `code-arena ide --stdio --resume SESSION` that shows it the window's key becomes a
//! relay, which copies the bytes between its own input and output and the held driver's socket.
//!
//! Which drivers can: those of a window on another computer (no `--client`, no `--folders`) on Linux and macOS, while
//! `remote.keepAfterDrop` is above 0. The driver's hello then says `holds: true`; a window that can take such a session
//! up says `holds: true` in its own. Without both, a dropped link ends the session as it did before.
//!
//! # The lines
//!
//! Between the window and the host, once both hellos said `holds`:
//! - the window's hello carries, from its second link on, `attach{key, stop?, only?, end?}`: the key it was given;
//!   `stop`, the turn (its `turn_start`'s `at`) to stop if it still runs; `only`, that it takes nothing up (a Stop
//!   brought by a connection of its own, after the window closed); and `end`, with `only`: the session is to end.
//!   With `by_itself` beside `attach` (nobody asked for this link: the one before dropped) a session that another
//!   window took up meanwhile, and is linked to, is not taken from it: `remote_refused`.
//! - the host's first line after the hellos (but for `alive`): `remote_session{attached, key, keeps_min, took, ended?,
//!   from?, to?}`. `attached`: the session was taken up as it is, else it was begun again from what is kept of it.
//!   `key`: what the window shows next time. `keeps_min`: how long the session would go on without a link (0: it does
//!   not). `took`: the keys of the `send`s the session has read, the last [`MOST_TOOK`]: any other of them was lost.
//!   `ended` (`done`, `limit`, `stopped`, `taken`), `from` and `to` (milliseconds since 1970): how the held session
//!   that the key was for came to its end. To `only` it is `remote_session{attached: false, stopped}`: the Stop was
//!   taken, or there is nothing left to stop (false); null: the driver did not answer, and is to be asked again.
//!
//! Between the relay and the held driver, on its socket (`drivers/PID.sock` of the data folder, its owner's alone), one
//! line each: `hold_hello{protocol, version, session, key, arena?, ca?, way?, door?, project?, stop?, only?, end?}` or,
//! from `code-arena sessions --stop`, `hold_stop{session}`; answered by `hold_welcome{took, keeps_min}` and then the session's own lines, by
//! `hold_done`, or by `hold_refused{why}`: `key` (`other`: not the key either, and the session's own window is linked),
//! `version`, `session`, `ending`, `linked` (to `hold_stop`: its window is there to stop it).

use ca_core::job::State;
use serde_json::Value;

use crate::ide_ext::{Area, Ctx, Rule, Shared, kind};

#[cfg(unix)]
pub mod host;

/// How many of the keys of the `send`s read a driver keeps.
#[cfg(unix)]
pub const MOST_TOOK: usize = 256;

/// What is said of a session that does not go on without a window.
pub const NOT_HELD: &str = "it does not go on by itself here: only a session whose window's connection dropped does.";

/// A number of minutes in words: whole hours from two on.
pub fn minutes_words(minutes: u64) -> String {
    match minutes {
        1 => "1 minute".into(),
        m if m >= 120 && m % 60 == 0 => format!("{} hours", m / 60),
        m => format!("{m} minutes"),
    }
}

/// This area in the driver: what the holder asks of the session.
pub struct Here;

/// What of a session goes on without its window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(not(unix), allow(dead_code))]
pub struct Work {
    /// A turn runs, a command of the agent's, or a task given to a sub-agent. (A loop is not work: it never ends. What
    /// the person runs in a terminal is known by the terminal alone.)
    pub busy: bool,
    /// The terminals that are open.
    pub terminals: usize,
}

impl Work {
    fn of(sh: &Shared) -> Work {
        let turn = sh.kept.of::<crate::ide_chat::times::TurnTimes>().began_at().is_some();
        let commands = sh.jobs.as_ref().is_some_and(|j| j.list().iter().any(|j| j.running));
        let tasks = || crate::ide_agents::jobs(sh).iter().any(|j| matches!(j.state, State::Running | State::Waiting));
        Work { busy: turn || commands || tasks(), terminals: sh.side.terminals() }
    }
}

impl Area for Here {
    /// Both are the holder's own (a face that sends one changes nothing): `hold_look` has the driver say what it works
    /// on, `hold_key` has the session taken up with the Arena key the new link brought, or without the one before; or the
    /// way the window says to ask from now on (`remote_way`).
    const MESSAGES: &'static [(&'static str, Rule)] = &[("hold_look", Rule::Turn), ("hold_key", Rule::Latest)];

    fn start(sh: &Shared) {
        #[cfg(unix)]
        if let Some(h) = host::current() {
            h.follow_turns(sh.kept.of());
        }
        let _ = sh;
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        if kind(m) != "hold_look" {
            return false;
        }
        #[cfg(unix)]
        if let Some(h) = host::current() {
            h.looked(Work::of(sh));
        }
        #[cfg(not(unix))]
        let _ = Work::of(sh);
        true
    }

    async fn idle(ctx: &mut Ctx<'_>, m: &Value) -> bool {
        if kind(m) != "hold_key" {
            return false;
        }
        let said = crate::remote_way::there::current().is_some_and(|t| t.way_changed());
        #[cfg(unix)]
        if host::current().is_some_and(|h| h.key_changed()) || said {
            crate::ide_account::key_changed(ctx).await;
        }
        #[cfg(not(unix))]
        let _ = said;
        let _ = ctx;
        true
    }
}

/// The `send`s a session has that wait behind its running turn, by the number they were queued under: read by the
/// session, and lost with it if it ends before their turn comes.
#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Debug, Default)]
pub struct Queued(std::collections::HashMap<u64, String>);

#[cfg_attr(not(unix), allow(dead_code))]
impl Queued {
    /// A line of the session's to its faces, seen. The `send` it says is not taken after all (`refused`), if any.
    pub fn see(&mut self, line: &str) -> Option<String> {
        if !["queued", "took_in", "user", "queue", "refused"].iter().any(|k| crate::remote_face::begins_as(line, k)) {
            return None;
        }
        let v: Value = serde_json::from_str(line).ok()?;
        // Said again to a face that came late: what it says was so then, not now.
        if v["replay"] == true {
            return None;
        }
        match kind(&v) {
            // The queue is kept with the session: it is not lost with the driver.
            "queued" if v["after"] == true => {}
            "queued" => {
                if let (Some(id), Some(key)) = (v["id"].as_u64(), v["key"].as_str()) {
                    self.0.insert(id, key.to_string());
                }
            }
            "took_in" => {
                v["id"].as_u64().map(|id| self.0.remove(&id));
            }
            "user" => {
                for id in v["queued"].as_array().into_iter().flatten().filter_map(Value::as_u64) {
                    self.0.remove(&id);
                }
            }
            "queue" => {
                let left: Vec<u64> =
                    v["items"].as_array().into_iter().flatten().filter_map(|i| i["id"].as_u64()).collect();
                self.0.retain(|id, _| left.contains(id));
            }
            _ if v["of"] == "send" => return v["key"].as_str().map(str::to_string),
            _ => {}
        }
        None
    }

    /// Whether the `send` of this key still waits.
    pub fn waits(&self, key: &str) -> bool {
        self.0.values().any(|k| k == key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_message_waits_from_its_queued_until_the_turn_reads_it_or_it_is_taken_back() {
        let mut q = Queued::default();
        for (id, key) in [(1, "a"), (2, "b"), (3, "c")] {
            assert_eq!(q.see(&json!({"type": "queued", "text": "x", "id": id, "key": key}).to_string()), None);
        }
        q.see(&json!({"type": "took_in", "id": 1, "q": 1, "text": "x"}).to_string());
        q.see(&json!({"type": "user", "text": "x", "q": 2, "late": true, "queued": [2]}).to_string());
        assert_eq!(["a", "b", "c"].map(|k| q.waits(k)), [false, false, true]);
        // Said again to a late face, it is no news.
        q.see(&json!({"type": "queued", "text": "x", "id": 1, "key": "a", "replay": true}).to_string());
        assert!(!q.waits("a"));
        q.see(&json!({"type": "queue", "items": []}).to_string());
        assert!(!q.waits("c"));
        // One of the queue is kept with the session, whatever becomes of its driver.
        q.see(&json!({"type": "queued", "text": "x", "id": 4, "key": "e", "later": true, "after": true}).to_string());
        assert!(!q.waits("e"));
        // One that was refused was not taken.
        let no = json!({"type": "refused", "of": "send", "key": "d", "reason": "Pick the project first."});
        assert_eq!(q.see(&no.to_string()).as_deref(), Some("d"));
        assert_eq!(q.see(&json!({"type": "refused", "of": "again", "key": "d"}).to_string()), None);
    }
}
