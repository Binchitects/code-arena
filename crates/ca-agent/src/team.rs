//! Team mode: for a larger task the agent plans, hands independent parts to sub-agents that work at once, has a
//! fresh `verify` sub-agent try to find what is wrong with the result, and answers only then; it thinks at its
//! model's highest level meanwhile. It uses the `task` machinery as it is (four sub-agents at once, each with its own
//! step limit, no sub-agent of a sub-agent), with a cap on how many sub-agents one message may start. It is told to
//! the model as a note when it is turned on or off (as a change of mode is), never in the system prompt, so the
//! prompt that is read again each turn stays the same.
//!
//! What it does not do: it runs no script of its own, keeps no run apart from the session, and does not check its
//! own helpers' work by itself; the model decides whether a task is large enough, and a small one is answered as
//! before.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ca_llm::Thinking;

/// How many sub-agents one message may start in team mode, by default, and at most.
pub const AGENTS: usize = 6;
pub const MOST_AGENTS: usize = 16;

/// Below this window (in tokens) helpers cost more of it than they save: team mode does not apply.
pub const LEAST_WINDOW: u64 = 40_000;

/// What the turn's note of team mode begins with: how the model's last reading of it is found again.
pub const TEAM_SAID: &str = "(Code Arena: team mode is ";

/// Team mode as a turn has it: the level it thinks at, and the sub-agents it may start.
#[derive(Debug, Clone)]
pub struct Team {
    /// The model's highest level; none when its levels are not known (the session's own stays).
    pub thinking: Option<Thinking>,
    /// How many sub-agents one message may start.
    pub agents: usize,
    /// How many it has started since the message began.
    started: Arc<AtomicUsize>,
}

impl Team {
    pub fn new(thinking: Option<Thinking>, agents: usize) -> Team {
        Team { thinking, agents: agents.clamp(1, MOST_AGENTS), started: Arc::default() }
    }

    /// One more sub-agent, if the message has not started as many as it may.
    pub fn take(&self) -> bool {
        // Each start counts, refused or not: the count only says whether the cap is passed.
        self.started.fetch_add(1, Ordering::AcqRel) < self.agents
    }

    /// What a refused start says to the model.
    pub fn full(&self) -> String {
        format!(
            "Team mode lets one message start {} sub-agents, and this one has: finish with what you have, and say what is left (the person can raise agent.teamAgents).",
            self.agents
        )
    }

    /// The note the model reads when team mode comes on.
    pub fn on_note(&self) -> String {
        format!(
            "{TEAM_SAID}on: from now on, for a task larger than a quick answer, work as a team. 1. Plan it briefly: the parts, and which are independent. 2. Hand independent parts to sub-agents with task, several calls in one answer so they run together (agent explore to read and search; a general one to make a change), each prompt whole, since a sub-agent does not see this conversation. 3. When the work is done, have it checked: a task call with agent verify, given what was asked and what was done, which tries to find what is wrong; fix what holds, and check again if the fix was large. 4. Answer with what was done, what was checked and what is left. One message may start at most {} sub-agents. A small question is answered directly, as before.)",
            self.agents
        )
    }
}

/// The note the model reads when team mode goes off.
pub fn off_note() -> String {
    format!("{TEAM_SAID}off: work as before, without the team's plan and checks.)")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_starts_no_more_sub_agents_than_the_cap() {
        let t = Team::new(None, 2);
        assert!(t.take() && t.take());
        assert!(!t.take(), "the third is refused");
        assert!(t.clone().full().contains("2 sub-agents"));
        assert!(!t.clone().take(), "a clone shares the count");
        assert_eq!(Team::new(None, 0).agents, 1);
        assert_eq!(Team::new(None, 99).agents, MOST_AGENTS);
    }

    #[test]
    fn its_notes_say_what_it_does_and_are_found_again() {
        let t = Team::new(None, 6);
        assert!(t.on_note().starts_with(TEAM_SAID) && off_note().starts_with(TEAM_SAID));
        assert!(t.on_note().contains("at most 6 sub-agents"));
        assert!(t.on_note().contains("agent verify"));
    }
}
