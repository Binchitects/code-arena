//! What a character shows, worked out in one place from the driver's own messages, so that no two faces differ.

use std::time::Instant;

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

/// Reads the driver's messages as they are sent, and says when what a character shows is another.
#[derive(Debug, Default)]
pub struct Watch {}

impl Watch {
    /// Whether [`Watch::take`] needs this message at all, by its first bytes: every message of every turn passes here
    /// as text, and only a few are worth reading.
    pub fn wants(text: &str) -> bool {
        let _ = text;
        false
    }

    /// A message taken in: how the work stands now, when that is another than before.
    pub fn take(&mut self, m: &Value, at: Instant) -> Option<Now> {
        let _ = (m, at);
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
