//! What a character shows, worked out in one place from the driver's own messages, so that no two faces differ.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

/// What the PET says of the work, the most urgent first ([`first`] goes by this order), then the ones that are only
/// pictures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum State {
    /// Something waits for the person's word.
    Asks,
    Failed,
    Done,
    Working,
    Thinking,
    Idle,
    Sleeping,
    Greets,
    Held,
    Listening,
    Speaking,
}

impl State {
    pub const ALL: [State; 11] = [
        State::Asks,
        State::Failed,
        State::Done,
        State::Working,
        State::Thinking,
        State::Idle,
        State::Sleeping,
        State::Greets,
        State::Held,
        State::Listening,
        State::Speaking,
    ];

    /// Its name in packs and messages.
    pub fn name(self) -> &'static str {
        match self {
            State::Asks => "asks",
            State::Failed => "failed",
            State::Done => "done",
            State::Working => "working",
            State::Thinking => "thinking",
            State::Idle => "idle",
            State::Sleeping => "sleeping",
            State::Greets => "greets",
            State::Held => "held",
            State::Listening => "listening",
            State::Speaking => "speaking",
        }
    }

    pub fn parse(name: &str) -> Option<State> {
        State::ALL.into_iter().find(|s| s.name() == name)
    }

    /// Whether `pet_now` says it; the others are only pictures.
    pub fn said(self) -> bool {
        self <= State::Sleeping
    }

    /// The state shown in its place by a pack that has no pictures for it; none for idle, which every pack has.
    pub fn fallback(self) -> Option<State> {
        match self {
            State::Idle => None,
            State::Listening => Some(State::Thinking),
            State::Thinking => Some(State::Working),
            State::Speaking | State::Greets => Some(State::Done),
            _ => Some(State::Idle),
        }
    }
}

/// How the work stands, as `pet_now` says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Now {
    pub state: State,
    /// How many things are in that state (questions that wait, tasks at work).
    pub count: u32,
    /// Since when, in milliseconds since 1970.
    pub since: u64,
}

/// The most urgent of several (one a window): the first of equals by when it began. None: nobody says anything.
pub fn first(all: &[Now]) -> Option<Now> {
    all.iter().copied().min_by_key(|n| (n.state, n.since))
}

/// How long a turn that failed, and one that ended well, are said.
const FAILED: Duration = Duration::from_secs(30);
const DONE: Duration = Duration::from_secs(10);
/// After how long of nothing it sleeps.
const SLEEPY: Duration = Duration::from_secs(600);
/// How long a state is said at least, so that nothing flickers between two tools; a question does not wait.
const HOLD: Duration = Duration::from_millis(600);

/// The messages that say something of the work.
const HEARD: &[&str] = &[
    "turn_start",
    "text",
    "reasoning",
    "tool_waiting",
    "tool_start",
    "tool_end",
    "turn_end",
    "ask",
    "answered",
    "question",
    "question_closed",
    "jobs",
];

/// Reads the driver's messages as they are sent, and says when what a character shows is another.
///
/// Nobody has to ask it all the time: [`Watch::due`] is the one moment at which the state changes though no message
/// comes (a turn that failed was said long enough, nothing happened for ten minutes); [`Watch::tick`] is for then.
#[derive(Debug, Default)]
pub struct Watch {
    /// The questions that wait, `ask` and `question` each with its id.
    asks: BTreeSet<(bool, String)>,
    /// A turn runs; whether it writes or uses a tool now (else it thinks).
    turn: Option<bool>,
    /// The tools at work in it.
    tools: u32,
    /// The tasks beside the turn, by their ids: how each is.
    jobs: BTreeMap<String, State>,
    /// What just ended, and until when that is said.
    ended: Option<(State, Instant)>,
    /// When there was something last.
    busy: Option<Instant>,
    said: Option<(Now, Instant)>,
}

impl Watch {
    /// Whether [`Watch::take`] needs this message at all, by its first bytes: every message of every turn passes here
    /// as text, and only a few are worth reading.
    pub fn wants(text: &str) -> bool {
        let Some(kind) = text.strip_prefix("{\"type\":\"").and_then(|t| t.split('"').next()) else { return false };
        HEARD.contains(&kind)
    }

    /// A message taken in: how the work stands now, when that is another than before.
    pub fn take(&mut self, m: &Value, at: Instant) -> Option<Now> {
        // The thread shown again: it is over.
        if m["replay"].as_bool() == Some(true) {
            return None;
        }
        let id = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_string);
        match m["type"].as_str().unwrap_or("") {
            "turn_start" => (self.turn, self.tools, self.ended) = (Some(false), 0, None),
            "reasoning" => self.turn = Some(self.tools > 0),
            "text" => self.turn = Some(true),
            "tool_waiting" | "tool_start" => {
                self.tools += u32::from(m["type"] == "tool_start");
                self.turn = Some(true);
            }
            "tool_end" => {
                self.tools = self.tools.saturating_sub(1);
                self.turn = self.turn.map(|_| self.tools > 0);
            }
            "turn_end" => {
                (self.turn, self.tools) = (None, 0);
                self.asks.clear();
                // A turn the person stopped is nothing to tell them.
                let stopped = !matches!(m["stopped"], Value::Null | Value::Bool(false));
                if !stopped {
                    self.end(if m["ok"].as_bool() == Some(false) { State::Failed } else { State::Done }, at);
                }
            }
            "ask" => drop(self.asks.insert((true, id(&m["id"])))),
            "answered" => drop(self.asks.remove(&(true, id(&m["id"])))),
            "question" => drop(self.asks.insert((false, id(&m["id"])))),
            "question_closed" => drop(self.asks.remove(&(false, id(&m["id"])))),
            "jobs" => self.jobs(m, at),
            _ => return None,
        }
        self.tick(at)
    }

    /// Every task there is now.
    fn jobs(&mut self, m: &Value, at: Instant) {
        let mut now = BTreeMap::new();
        for j in m["items"].as_array().into_iter().flatten() {
            let state = match j["state"].as_str().unwrap_or("") {
                "waiting" => State::Asks,
                "running" => State::Working,
                "completed" => State::Done,
                "failed" | "interrupted" => State::Failed,
                _ => State::Idle,
            };
            let id = j["id"].as_str().map_or_else(|| j["id"].to_string(), str::to_string);
            // Only one seen at work tells its end: the list may begin with what ended yesterday.
            let was = self.jobs.get(&id).copied();
            if matches!(was, Some(State::Working | State::Asks)) && matches!(state, State::Done | State::Failed) {
                self.end(state, at);
            }
            now.insert(id, state);
        }
        self.jobs = now;
    }

    fn end(&mut self, state: State, at: Instant) {
        let until = at + if state == State::Failed { FAILED } else { DONE };
        // A failure is not covered by what ends well after it.
        if self.ended.is_none_or(|(s, u)| state <= s || u <= at) {
            self.ended = Some((state, until));
        }
    }

    /// The person saw what is said: what failed or was done need not be said any longer.
    pub fn seen(&mut self, at: Instant) -> Option<Now> {
        self.ended = None;
        self.tick(at)
    }

    /// How it stands: the state, and how many are in it.
    fn stands(&self, at: Instant) -> (State, u32) {
        let jobs = |s: State| self.jobs.values().filter(|j| **j == s).count() as u32;
        let asks = self.asks.len() as u32 + jobs(State::Asks);
        let working = u32::from(self.turn == Some(true)) + jobs(State::Working);
        if asks > 0 {
            (State::Asks, asks)
        } else if let Some((s, _)) = self.ended.filter(|(_, until)| at < *until) {
            (s, 1)
        } else if working > 0 {
            (State::Working, working)
        } else if self.turn.is_some() {
            (State::Thinking, 1)
        } else if self.busy.is_some_and(|b| at >= b + SLEEPY) {
            (State::Sleeping, 0)
        } else {
            (State::Idle, 0)
        }
    }

    /// The time went on: how the work stands now, when that is another than before.
    pub fn tick(&mut self, at: Instant) -> Option<Now> {
        let (state, count) = self.stands(at);
        if state <= State::Thinking || self.busy.is_none() {
            self.busy = Some(at);
        }
        if let Some((said, since)) = &self.said {
            let same = said.state == state;
            if (same && said.count == count) || (state != State::Asks && !same && at < *since + HOLD) {
                return None;
            }
            // Another number of the same: the state began when it did.
            if same {
                let now = Now { count, ..*said };
                self.said = Some((now, *since));
                return Some(now);
            }
        }
        let since = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        let now = Now { state, count, since };
        self.said = Some((now, at));
        Some(now)
    }

    /// When [`Watch::tick`] will have something to say though nothing comes: none, when only a message can change it.
    pub fn due(&self, at: Instant) -> Option<Instant> {
        let (state, _) = self.stands(at);
        let (said, since) = self.said.as_ref()?;
        if said.state != state {
            return Some((*since + HOLD).max(at));
        }
        match state {
            State::Failed | State::Done => self.ended.map(|(_, until)| until),
            State::Idle => self.busy.map(|b| b + SLEEPY),
            _ => None,
        }
    }

    /// What was said last.
    pub fn now(&self) -> Option<Now> {
        self.said.as_ref().map(|(n, _)| *n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A watch, and a time that only goes on when it is told to.
    struct Told(Watch, Instant);

    impl Told {
        fn new() -> Told {
            Told(Watch::default(), Instant::now())
        }

        /// The state and the number said for a message that comes `after` milliseconds.
        fn hears(&mut self, after: u64, m: Value) -> Option<(State, u32)> {
            self.1 += Duration::from_millis(after);
            self.0.take(&m, self.1).map(|n| (n.state, n.count))
        }

        /// What it says at the moment it named itself, and how long that was away.
        fn waits(&mut self) -> Option<(Duration, State)> {
            let due = self.0.due(self.1)?;
            let away = due - self.1;
            self.1 = due;
            self.0.tick(due).map(|n| (away, n.state))
        }
    }

    #[test]
    fn a_turn_is_thinking_then_working_then_done_and_then_nothing_until_it_sleeps() {
        let mut w = Told::new();
        assert_eq!(w.hears(0, json!({"type": "turn_start"})), Some((State::Thinking, 1)));
        assert_eq!(w.hears(700, json!({"type": "tool_start", "id": "a"})), Some((State::Working, 1)));
        assert_eq!(w.hears(700, json!({"type": "tool_end", "id": "a"})), Some((State::Thinking, 1)));
        assert_eq!(w.hears(700, json!({"type": "text", "delta": "x"})), Some((State::Working, 1)));
        assert_eq!(w.hears(5, json!({"type": "text", "delta": "y"})), None);
        assert_eq!(w.hears(700, json!({"type": "turn_end", "ok": true})), Some((State::Done, 1)));
        assert_eq!(w.waits(), Some((DONE, State::Idle)));
        let (away, state) = w.waits().expect("it goes to sleep");
        assert!(state == State::Sleeping && away <= SLEEPY && away > SLEEPY - DONE * 2, "{away:?}");
        // Asleep, there is nothing to wake for.
        assert_eq!(w.0.due(w.1), None);
        assert_eq!(w.hears(0, json!({"type": "turn_start"})), None, "it holds a moment");
        assert_eq!(w.waits(), Some((HOLD, State::Thinking)));
    }

    #[test]
    fn a_question_is_said_at_once_and_outranks_a_failure_and_a_stopped_turn_is_nothing() {
        let mut w = Told::new();
        w.hears(0, json!({"type": "turn_start"}));
        assert_eq!(w.hears(1, json!({"type": "ask", "id": 4})), Some((State::Asks, 1)));
        assert_eq!(w.hears(1, json!({"type": "question", "id": 4})), Some((State::Asks, 2)));
        assert_eq!(w.hears(1, json!({"type": "answered", "id": 4})), Some((State::Asks, 1)));
        assert_eq!(w.hears(700, json!({"type": "question_closed", "id": 4})), Some((State::Thinking, 1)));
        assert_eq!(w.hears(700, json!({"type": "turn_end", "ok": false, "error": "x"})), Some((State::Failed, 1)));
        // What the person saw is said no more.
        w.1 += HOLD;
        assert_eq!(w.0.seen(w.1).map(|n| n.state), Some(State::Idle));
        w.hears(700, json!({"type": "turn_start"}));
        assert_eq!(w.hears(700, json!({"type": "turn_end", "ok": false, "stopped": true})), Some((State::Idle, 0)));
    }

    #[test]
    fn tasks_beside_the_turn_count_and_only_one_seen_at_work_tells_its_end() {
        let jobs = |all: &[(&str, &str)]| json!({"type": "jobs", "items": all.iter().map(|(i, s)| json!({"id": i, "state": s})).collect::<Vec<_>>()});
        let mut w = Told::new();
        assert_eq!(w.hears(0, jobs(&[("old", "failed")])), Some((State::Idle, 0)));
        assert_eq!(w.hears(700, jobs(&[("a", "running"), ("b", "running")])), Some((State::Working, 2)));
        assert_eq!(w.hears(700, jobs(&[("a", "waiting"), ("b", "running")])), Some((State::Asks, 1)));
        assert_eq!(w.hears(700, jobs(&[("a", "failed"), ("b", "running")])), Some((State::Failed, 1)));
        // What ends well after it does not cover it.
        assert_eq!(w.hears(700, jobs(&[("a", "failed"), ("b", "completed")])), None);
        assert_eq!(w.waits().map(|(_, s)| s), Some(State::Idle));
    }

    #[test]
    fn a_thread_shown_again_says_nothing_and_only_the_messages_it_reads_are_wanted() {
        let mut w = Told::new();
        assert_eq!(w.hears(0, json!({"type": "turn_start", "replay": true})), None);
        assert!(Watch::wants(&json!({"type": "turn_start"}).to_string()));
        assert!(Watch::wants(r#"{"type":"jobs","items":[]}"#));
        for not in [r#"{"type":"diff","path":"turn_start"}"#, r#"{"to_face":3,"type":"jobs"}"#, "", "{"] {
            assert!(!Watch::wants(not), "{not}");
        }
    }

    #[test]
    fn every_state_has_a_name_of_its_own_and_falls_back_to_idle_in_the_end() {
        for s in State::ALL {
            assert_eq!(State::parse(s.name()), Some(s));
            let mut at = s;
            for _ in 0..State::ALL.len() {
                at = at.fallback().unwrap_or(State::Idle);
            }
            assert_eq!(at, State::Idle, "{}", s.name());
        }
        assert_eq!(State::parse("Asks"), None);
        assert_eq!(State::ALL.iter().filter(|s| s.said()).count(), 7);
    }

    #[test]
    fn a_question_that_waits_comes_before_all_else_and_the_older_of_two_first() {
        let now = |state, since| Now { state, count: 1, since };
        let all = [now(State::Idle, 1), now(State::Asks, 9), now(State::Working, 2), now(State::Asks, 5)];
        assert_eq!(first(&all), Some(now(State::Asks, 5)));
        assert_eq!(first(&[]), None);
    }
}
