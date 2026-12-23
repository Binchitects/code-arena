//! Goal mode: the agent works turn after turn until a goal is met as its check says (a command's exit code, or a
//! condition a fresh sub-agent reads), within the budget the person set (steps, minutes, tokens, each only when they
//! set it; with none, until it is met); then it says how it checked. The person pauses, resumes or cancels it; more goals wait their turn. Kept with the session and
//! sent to Arena with the chat.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use ca_llm::ToolDef;
use ca_llm::money::{CURRENCY, Money};
use ca_tools::{Context, Kind, Output, Tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const WORKING: &str = "working";
pub const PAUSED: &str = "paused";
pub const MET: &str = "met";
pub const BUDGET: &str = "budget";
pub const STUCK: &str = "stuck";
pub const CANCELLED: &str = "cancelled";

/// Turns in a row with no tool call while the check fails: the agent is not getting on.
const MOST_IDLE_TURNS: u32 = 3;
/// Turns that may go by before the agent wrote its check down.
const MOST_TURNS_UNCHECKED: u32 = 3;
const MOST_GOALS: usize = 20;
/// How long a command check may run.
pub const CHECK_TIME: Duration = Duration::from_secs(300);
/// How a goal's first turn begins; its next turns say their number after "Goal".
const STARTS: &str = "(Code Arena) Goal: ";

/// Whether a request is a goal's first (the start of its run), not one of its next turns.
pub fn starts_goal(text: &str) -> bool {
    text.starts_with(STARTS)
}

/// Whether a request is one of a goal's next turns: Code Arena's own words, made again for each turn.
pub fn goes_on_goal(text: &str) -> bool {
    text.starts_with("(Code Arena) Goal (turn ")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    /// "command" or "condition".
    pub kind: String,
    pub text: String,
    /// "person" (set with the goal) or "agent" (written down with goal_check).
    pub by: String,
    /// The person allowed it as a command run as root when the agent wrote it down (goal_check asks about one every
    /// time): it runs as root after each turn. One the agent wrote that was not so allowed cannot gain root.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub root: bool,
}

impl Check {
    pub fn describe(&self) -> String {
        if self.kind == "command" {
            format!("`{}` succeeds", self.text)
        } else {
            format!("a fresh reader finds that {}", self.text)
        }
    }
}

/// What a goal's budget leaves a turn of time and tokens (each none: no limit of that kind).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Left {
    pub until: Option<std::time::Instant>,
    pub tokens: Option<u64>,
}

impl Left {
    /// The time is up, or the turn's `tokens` reach what was left.
    pub fn used(&self, tokens: u64) -> bool {
        self.until.is_some_and(|u| std::time::Instant::now() >= u) || self.tokens.is_some_and(|t| tokens >= t)
    }
}

/// The limits the person set a goal: each only when they set it (none: no limit of that kind). Without any, or with
/// `until_met`, the goal is worked on until it is met.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Budget {
    #[serde(default)]
    pub steps: Option<u64>,
    #[serde(default)]
    pub minutes: Option<u64>,
    #[serde(default)]
    pub tokens: Option<u64>,
    /// What the goal may cost, by the person's prices (`models.prices`), all that is asked for it counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<Money>,
    /// The currency's label of `cost`, as it was when the goal was set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    /// No budget, whatever the limits say.
    #[serde(default)]
    pub until_met: bool,
}

impl Default for Budget {
    /// Until it is met: a limit is the person's own, set only when they give it.
    fn default() -> Self {
        Budget { steps: None, minutes: None, tokens: None, cost: None, currency: None, until_met: true }
    }
}

impl Budget {
    /// No limit at all: the goal is worked on until it is met.
    pub fn unlimited(&self) -> bool {
        self.until_met
            || (self.steps.is_none() && self.minutes.is_none() && self.tokens.is_none() && self.cost.is_none())
    }

    /// The label its amounts are said with.
    pub fn currency(&self) -> &str {
        self.currency.as_deref().unwrap_or(CURRENCY)
    }

    /// Each limit set, as words, with what is left of it after `spent` (steps, ms, tokens, money).
    fn left(&self, spent: (u64, u64, u64, Money)) -> Vec<String> {
        let mut v = Vec::new();
        if let Some(s) = self.steps {
            v.push(format!("{} steps", s.saturating_sub(spent.0)));
        }
        if let Some(m) = self.minutes {
            v.push(format!("{} minutes", m.saturating_sub(spent.1 / 60_000)));
        }
        if let Some(t) = self.tokens {
            v.push(format!("{}k tokens", t.saturating_sub(spent.2) / 1000));
        }
        if let Some(c) = self.cost {
            v.push(c.less(spent.3).words(self.currency()));
        }
        v
    }

    /// Each limit set, as words.
    fn limits(&self) -> Vec<String> {
        let mut v = Vec::new();
        if let Some(s) = self.steps {
            v.push(format!("{s} steps"));
        }
        if let Some(m) = self.minutes {
            v.push(format!("{m} min"));
        }
        if let Some(t) = self.tokens {
            v.push(format!("{}k tokens", t / 1000));
        }
        if let Some(c) = self.cost {
            v.push(c.words(self.currency()));
        }
        v
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Goal {
    pub text: String,
    #[serde(default)]
    pub check: Option<Check>,
    #[serde(default)]
    pub budget: Budget,
    pub status: String,
    #[serde(default)]
    pub turns: u32,
    #[serde(default)]
    pub steps: u64,
    #[serde(default)]
    pub tokens: u64,
    /// What it cost so far, where the person wrote prices; `cost_approx`: some of it is an estimate.
    #[serde(default, skip_serializing_if = "Money::is_zero")]
    pub cost: Money,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cost_approx: bool,
    #[serde(default)]
    pub ms: u64,
    #[serde(default)]
    pub idle_turns: u32,
    #[serde(default)]
    pub passed: Option<bool>,
    #[serde(default)]
    pub said: Option<String>,
    #[serde(default)]
    pub outcome: Option<String>,
}

impl Goal {
    pub fn new(text: &str, check: Option<Check>, budget: Budget) -> Self {
        Goal {
            text: text.trim().to_string(),
            check,
            budget,
            status: WORKING.into(),
            turns: 0,
            steps: 0,
            tokens: 0,
            cost: Money::ZERO,
            cost_approx: false,
            ms: 0,
            idle_turns: 0,
            passed: None,
            said: None,
            outcome: None,
        }
    }

    pub fn usage(&self) -> String {
        format!(
            "{} turn{}, {} steps, {} min, {}k tokens{}",
            self.turns,
            if self.turns == 1 { "" } else { "s" },
            self.steps,
            self.ms / 60_000,
            self.tokens / 1000,
            if self.cost.is_zero() { String::new() } else { format!(", {}", self.cost_words()) }
        )
    }

    /// What it cost so far, as people read it.
    pub fn cost_words(&self) -> String {
        let about = if self.cost_approx { "about " } else { "" };
        format!("{about}{}", self.cost.words(self.budget.currency()))
    }

    /// More was spent on it.
    pub fn pay(&mut self, (money, approx): (Money, bool)) {
        self.cost = self.cost.plus(money);
        self.cost_approx |= approx;
    }

    /// What its limit in money has left (none: it has no such limit).
    pub fn cost_left(&self) -> Option<Money> {
        self.budget.cost.filter(|_| !self.budget.until_met).map(|c| c.less(self.cost))
    }

    /// Its limit in money is reached.
    pub fn cost_is_spent(&self) -> bool {
        self.budget.cost.is_some_and(|c| !self.budget.until_met && self.cost >= c)
    }

    /// The outcome of a goal the person cancelled: what it spent, as it stands (said again when a turn of its is
    /// counted after the person cancelled it, as one that ran meanwhile is).
    pub fn cancelled(&self) -> String {
        format!("Cancelled by the person after {}.", self.usage())
    }

    /// What of the budget is spent, when some of it is.
    pub fn spent(&self) -> Option<String> {
        let b = &self.budget;
        if b.until_met {
            return None;
        }
        if let Some(s) = b.steps.filter(|s| self.steps >= *s) {
            Some(format!("its {s} steps are used"))
        } else if let Some(m) = b.minutes.filter(|m| self.ms / 60_000 >= *m) {
            Some(format!("its {m} minutes are used"))
        } else if let Some(c) = b.cost.filter(|_| self.cost_is_spent()) {
            Some(format!("its cost limit of {} is reached", c.words(b.currency())))
        } else {
            b.tokens.filter(|t| self.tokens >= *t).map(|t| format!("its {}k tokens are used", t / 1000))
        }
    }

    /// The time and tokens the next turn may take, within the budget, from now (none: no limit of either).
    pub fn left(&self) -> Option<Left> {
        let b = &self.budget;
        if b.until_met {
            return None;
        }
        let until = b.minutes.map(|m| {
            std::time::Instant::now() + Duration::from_millis(m.saturating_mul(60_000).saturating_sub(self.ms))
        });
        let tokens = b.tokens.map(|t| t.saturating_sub(self.tokens));
        (until.is_some() || tokens.is_some()).then_some(Left { until, tokens })
    }

    /// Steps the next turn may take, within the budget (none: no limit of steps).
    pub fn steps_left(&self) -> Option<u64> {
        if self.budget.until_met {
            return None;
        }
        self.budget.steps.map(|s| s.saturating_sub(self.steps))
    }

    /// Arena's shape for it (`PUT /api/code-arena/chats/{id}/goal`). Arena keeps a budget of all three limits, each
    /// one or more, or none: a goal with fewer limits set is sent with none (Arena would refuse a null limit).
    pub fn to_arena(&self) -> Value {
        let b = &self.budget;
        let budget = match (b.until_met, b.steps, b.minutes, b.tokens) {
            (false, Some(steps), Some(minutes), Some(tokens)) => {
                json!({"steps": steps, "minutes": minutes, "tokens": tokens})
            }
            _ => Value::Null,
        };
        json!({
            "text": self.text,
            "check": self.check.as_ref().map(|c| json!({"kind": c.kind, "text": c.text, "by": c.by})),
            "budget": budget,
            "status": self.status, "turns": self.turns, "steps": self.steps, "tokens": self.tokens, "ms": self.ms,
            "passed": self.passed, "said": self.said, "outcome": self.outcome,
        })
    }
}

/// The session's goals: the one worked on (or the last, ended) and those waiting.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Goals {
    #[serde(default)]
    pub current: Option<Goal>,
    #[serde(default)]
    pub next: Vec<Goal>,
}

impl Goals {
    pub fn working(&self) -> bool {
        self.current.as_ref().is_some_and(|g| g.status == WORKING)
    }

    /// A goal set: worked on now when none is, else waiting its turn. What to say.
    pub fn set(&mut self, goal: Goal) -> Result<String, String> {
        if goal.text.is_empty() {
            return Err("Say what the goal is: /goal TEXT.".into());
        }
        let busy = self.current.as_ref().is_some_and(|g| g.status == WORKING || g.status == PAUSED);
        if busy {
            if self.next.len() >= MOST_GOALS {
                return Err(format!("{MOST_GOALS} goals wait already: /goal drop N drops one."));
            }
            let mut g = goal;
            g.status = "queued".into();
            self.next.push(g);
            return Ok(format!(
                "It waits its turn ({} waiting): it starts when the goal before it is met.",
                self.next.len()
            ));
        }
        self.current = Some(goal);
        Ok("The agent works on it from now on, turn after turn, until it is met.".into())
    }

    /// The next goal waiting, started.
    pub fn start_next(&mut self) -> bool {
        if self.next.is_empty() {
            return false;
        }
        let mut g = self.next.remove(0);
        g.status = WORKING.into();
        self.current = Some(g);
        true
    }

    /// What the person wrote of the goal worked on: its text, and its check where they gave it.
    pub fn persons_words(&self) -> Option<String> {
        let g = self.current.as_ref().filter(|g| g.status == WORKING)?;
        Some(match g.check.as_ref().filter(|c| c.by == "person") {
            Some(c) => format!("{}\n{}", g.text, c.text),
            None => g.text.clone(),
        })
    }

    /// The message the next goal turn starts with (`None`: no goal is worked on).
    pub fn prompt(&self) -> Option<String> {
        let g = self.current.as_ref().filter(|g| g.status == WORKING)?;
        let budget = if g.budget.unlimited() {
            "No budget: work until it is met, as long as it takes (a long session: keep notes in files and commit as you go).".to_string()
        } else {
            format!("Budget left: {}.", g.budget.left((g.steps, g.ms, g.tokens, g.cost)).join(", "))
        };
        let after = match self.next.len() {
            0 => String::new(),
            1 => " 1 more goal waits after this one; Code Arena starts it when this one is met.".into(),
            n => format!(" {n} more goals wait after this one; Code Arena starts each when this one is met."),
        };
        let check = match &g.check {
            Some(c) => format!("It is checked once you end your turn: {}{}.", c.describe(), if c.by == "person" { " (the person's check)" } else { " (your check)" }),
            None => "First, before any change, write down how it will be checked with goal_check: a command that succeeds only when it is met (the tests, a build), or a condition to read. Then work.".into(),
        };
        if g.turns == 0 {
            return Some(format!(
                "{STARTS}{}\n\nWork toward this goal until it is met, across as many turns as it takes: Code Arena carries on after each turn until the check passes. {check} {budget}{after}\nEnd your turn when you believe it is met, or when you need the check's word on where it stands.",
                g.text
            ));
        }
        let mut last = match (g.passed, &g.said) {
            (Some(false), Some(s)) if !s.is_empty() => format!("The check did not pass yet:\n{s}\n\n"),
            _ => String::new(),
        };
        // Only a run that goes on until the work is done gets here: elsewhere such a goal is ended as stuck.
        if g.idle_turns >= MOST_IDLE_TURNS {
            last.push_str(&format!(
                "You ended {} turns in a row without a tool call while the check fails: words alone do not meet it. Read what the check said, find what fails, and change it with tool calls, in another way than before.\n\n",
                g.idle_turns
            ));
        }
        Some(format!(
            "(Code Arena) Goal (turn {}): {}\n\n{last}The goal is not met yet: carry on toward it. {check} {budget}",
            g.turns + 1,
            g.text
        ))
    }

    fn end(&mut self, status: &str, outcome: String) -> String {
        if let Some(g) = &mut self.current {
            g.status = status.into();
            g.outcome = Some(outcome.clone());
        }
        outcome
    }

    pub fn describe(&self) -> String {
        let Some(g) = &self.current else {
            return "No goal is set. /goal TEXT sets one: the agent works until it is met (more /goal TEXT wait their turn after it).".into();
        };
        let mut lines = vec![format!("Goal ({}): {}", g.status, g.text)];
        lines.push(match &g.check {
            Some(c) => {
                format!("  checked: {} ({})", c.describe(), if c.by == "person" { "yours" } else { "the agent's" })
            }
            None => "  checked: not written down yet (the agent does it first)".into(),
        });
        lines.push(format!(
            "  spent: {}{}",
            g.usage(),
            if g.budget.unlimited() {
                " (no budget: until met)".to_string()
            } else {
                format!(" of {}", g.budget.limits().join(", "))
            }
        ));
        if let Some(o) = &g.outcome {
            lines.push(format!("  {o}"));
        } else if let Some(s) = &g.said {
            lines.push(format!("  last check: {}", s.lines().next().unwrap_or("")));
        }
        for (i, n) in self.next.iter().enumerate() {
            lines.push(format!("  waiting {}: {}", i + 1, n.text));
        }
        lines.join("\n")
    }
}

/// What the session does when the goals change: keep them, and send them to Arena.
pub type OnChange = Arc<dyn Fn(&Goals) + Send + Sync>;

/// The session's goals, shared by `goal_check`, the session and its turns.
#[derive(Default)]
pub struct GoalBook {
    goals: Mutex<Goals>,
    on_change: Mutex<Option<OnChange>>,
    /// The goal worked on when the turn running began (`None`: none was): its spend is counted on that goal.
    turn_of: Mutex<Option<String>>,
    /// Worked on where nobody can answer, in a run that goes on until the work is done ([`GoalBook::persist`]): the
    /// first wait before a goal that did nothing carries on. `None`: a goal that gets nowhere is ended as stuck.
    persisting: Mutex<Option<Duration>>,
    /// Told of every change, for what waits until a goal is worked on ([`GoalBook::worked_on`]).
    changed: tokio::sync::Notify,
}

impl std::fmt::Debug for GoalBook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GoalBook").field("goals", &self.get()).finish()
    }
}

impl GoalBook {
    pub fn get(&self) -> Goals {
        self.goals.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn load(&self, goals: Goals) {
        if let Ok(mut g) = self.goals.lock() {
            *g = goals;
        }
        self.changed.notify_waiters();
    }

    /// The goals are worked on where nobody can answer, in a run that goes on until the work is done (`-p` with
    /// `agent.persistence`): a goal is never ended as stuck. One with no check written in its first turns is checked
    /// by a fresh reader's judgement of the goal itself; turns that do nothing while the check fails carry on with
    /// a prompt that says so, after a wait that starts at `pause` and doubles each turn more. `None`: as before.
    pub fn persist(&self, pause: Option<Duration>) {
        *self.persisting.lock().unwrap_or_else(|e| e.into_inner()) = pause;
    }

    /// Whether the goals are worked on in a run that goes on until the work is done ([`GoalBook::persist`]).
    pub fn persists(&self) -> bool {
        self.persisting().is_some()
    }

    fn persisting(&self) -> Option<Duration> {
        *self.persisting.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn on_change(&self, f: OnChange) {
        if let Ok(mut c) = self.on_change.lock() {
            *c = Some(f);
        }
    }

    /// A turn begins: it is the goal's worked on now, if any, whatever the person does with that goal while it runs.
    pub fn turn_begins(&self) {
        let text = self.get().current.filter(|g| g.status == WORKING).map(|g| g.text);
        *self.turn_of.lock().unwrap_or_else(|e| e.into_inner()) = text;
    }

    /// The turn that began last ended, having spent `spent`: the goal to check after it (`None`: none is worked on
    /// now). The goal the turn began on, paused or cancelled by the person while it ran (the goal bar answers at
    /// once), is not checked, but the turn's spend is counted on it all the same, as when it is paused or cancelled
    /// while its check runs. A turn that began while no goal was worked on is no goal's.
    pub fn turn_ends(&self, spent: TurnSpent) -> Option<String> {
        let began = self.turn_of.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(g) = self.get().current.filter(|g| g.status == WORKING) {
            return Some(g.text);
        }
        let began = began?;
        self.change(|g| {
            if let Some(c) =
                g.current.as_mut().filter(|c| c.text == began && (c.status == PAUSED || c.status == CANCELLED))
            {
                spent.count(c);
            }
        });
        None
    }

    /// Changes them, and tells the session (kept, sent to Arena).
    pub fn change<T>(&self, f: impl FnOnce(&mut Goals) -> T) -> T {
        let (out, now) = {
            let mut g = self.goals.lock().unwrap_or_else(|e| e.into_inner());
            let out = f(&mut g);
            (out, g.clone())
        };
        if let Some(cb) = self.on_change.lock().ok().and_then(|c| c.clone()) {
            cb(&now);
        }
        self.changed.notify_waiters();
        out
    }

    /// Waits until a goal is worked on (at once when one is).
    pub async fn worked_on(&self) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            // Listened to before the goals are read, so that a change between the two is not missed.
            changed.as_mut().enable();
            if self.get().working() {
                return;
            }
            changed.await;
        }
    }
}

/// How the check is run: a command, or a condition read by a fresh sub-agent.
#[async_trait::async_trait]
pub trait Checker: Send + Sync {
    /// `root`: the person allowed it to run as root (they wrote it, or said yes to it as such).
    async fn command(&self, text: &str, root: bool) -> (bool, String);
    /// `persons`: the condition is the person's own words, not one the agent wrote down.
    async fn condition(&self, text: &str, persons: bool) -> (bool, String);
    /// What was spent of the goal's money since its turn's was taken: the check's own requests.
    fn paid(&self) -> (Money, bool) {
        (Money::ZERO, false)
    }
}

/// What a goal turn spent and whether it did anything.
#[derive(Debug, Clone, Copy, Default)]
pub struct TurnSpent {
    pub steps: u64,
    pub tokens: u64,
    /// What it cost, and whether some of that is an estimate.
    pub cost: (Money, bool),
    pub ms: u64,
    pub tool_calls: u64,
    /// The person stopped it (Ctrl+C).
    pub stopped: bool,
    /// It ended at a blocker the model said (and, where nobody can answer, was questioned on).
    pub blocked: bool,
    /// Calls of it were refused because nobody could ask: they wait for the person.
    pub refused: bool,
    /// Files it wrote.
    pub wrote: u64,
}

impl TurnSpent {
    /// What the turn spent, added to its goal's. A goal cancelled meanwhile says its spend with this turn.
    fn count(&self, g: &mut Goal) {
        g.turns += 1;
        g.steps += self.steps;
        g.tokens += self.tokens;
        g.pay(self.cost);
        g.ms += self.ms;
        if g.status == CANCELLED {
            g.outcome = Some(g.cancelled());
        }
    }
}

/// A goal turn's check that did not run to its end: the person stopped it, or quit. The turn's spend is counted on the
/// goal `text` names, and a goal still worked on is paused, as a turn stopped pauses it (one the person paused,
/// cancelled or set aside meanwhile stays as they left it). What to tell the person.
pub fn check_stopped(book: &GoalBook, spent: TurnSpent, text: &str) -> String {
    book.change(|g| {
        let Some(c) = g.current.as_mut().filter(|c| c.text == text) else { return String::new() };
        spent.count(c);
        if c.status != WORKING {
            return String::new();
        }
        c.status = PAUSED.into();
        format!("The goal's check was stopped: the goal is paused ({}). /goal resume carries it on.", c.usage())
    })
}

/// A goal turn ended: what it spent is counted, the check is run, and the goal is met, carries on, or stops (its budget,
/// no progress, the person). What to tell the person.
pub async fn after_turn(book: &GoalBook, spent: TurnSpent, checker: &dyn Checker) -> String {
    after_turn_saying(book, spent, checker, &|_| {}).await
}

/// [`after_turn`], with the wait before the next goal turn (a run that does nothing turn after turn waits longer
/// each time) said through `say` before it begins, so a person sees why nothing happens for minutes.
pub async fn after_turn_saying(book: &GoalBook, spent: TurnSpent, checker: &dyn Checker, say: &dyn Fn(&str)) -> String {
    let Some(goal) = book.get().current.filter(|g| g.status == WORKING) else { return String::new() };
    let mut goal = goal;
    spent.count(&mut goal);
    if spent.stopped {
        goal.status = PAUSED.into();
        let said = format!("Stopped: the goal is paused ({}). /goal resume carries it on.", goal.usage());
        book.change(|g| g.current = Some(goal));
        return said;
    }
    let persisting = book.persisting();
    let Some(check) = goal.check.clone() else {
        let g2 = goal.clone();
        return book.change(|g| {
            g.current = Some(g2.clone());
            if g2.turns >= MOST_TURNS_UNCHECKED && persisting.is_none() {
                g.end(STUCK, format!("The agent did not write down how to check the goal in {} turns: it stopped. Set it again with a check of your own.", g2.turns))
            } else if let Some(s) = g2.spent() {
                g.end(BUDGET, format!("The goal's budget is spent ({s}) before it had a check."))
            } else if g2.turns >= MOST_TURNS_UNCHECKED {
                // A run that goes on until the work is done: Code Arena writes the check down itself.
                if let Some(c) = &mut g.current {
                    c.check = Some(Check {
                        kind: "condition".into(),
                        text: format!("the goal is met: {}", g2.text),
                        by: "agent".into(),
                        root: false,
                    });
                }
                format!("The agent did not write down how to check the goal in {} turns: Code Arena checks it itself from now on, by a fresh reader's judgement of whether the goal is met, and the agent carries on.", g2.turns)
            } else {
                "The goal has no check yet: the agent is asked to write one down.".into()
            }
        });
    };
    let (passed, said) = if check.kind == "command" {
        checker.command(&check.text, check.root || check.by == "person").await
    } else {
        checker.condition(&check.text, check.by == "person").await
    };
    // The check's own requests are the goal's too, whatever comes of it.
    let paid = checker.paid();
    goal.pay(paid);
    goal.passed = Some(passed);
    goal.said = Some(said.clone());
    let one_line =
        |s: &str| s.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").chars().take(300).collect::<String>();
    // Turns that did nothing in a row past the most, in a run that goes on until the work is done: the wait before
    // the next.
    let mut idle_past = 0;
    let said = book.change(|g| {
        // Paused, cancelled or set aside while the check ran: the person's word stands, the turn's spend is counted.
        if !g.current.as_ref().is_some_and(|c| c.status == WORKING && c.text == goal.text) {
            if let Some(c) = g.current.as_mut().filter(|c| c.text == goal.text) {
                c.pay(paid);
                spent.count(c);
            }
            return String::new();
        }
        g.current = Some(goal.clone());
        if passed {
            let how = if check.kind == "command" {
                format!("`{}` succeeded (exit code 0)", check.text)
            } else {
                format!("a fresh reader found that this holds: {}", check.text)
            };
            let met = g.end(MET, format!("Goal met: {how}, after {}.", goal.usage()));
            if g.start_next() {
                let text = g.current.as_ref().map(|c| c.text.clone()).unwrap_or_default();
                return format!("{met}\nNext goal: {text}");
            }
            return met;
        }
        if let Some(s) = goal.spent() {
            return g.end(BUDGET, format!("The goal is not met and {s}: it stopped after {}. The last check said: {}", goal.usage(), one_line(&said)));
        }
        // Where nobody can answer, a turn that ended at a blocker it was questioned on, or with calls that wait for
        // the person, and wrote nothing: the turns after it would do the same, so the goal stops for the person.
        if persisting.is_some() && spent.wrote == 0 && (spent.blocked || spent.refused) {
            let why = if spent.refused {
                "calls it needs were refused because this run cannot ask, and they wait for the person"
            } else {
                "the agent is blocked and says so after being asked to look again"
            };
            return g.end(STUCK, format!(
                "The goal is not met and {why}; the turn wrote nothing: the goal stopped after {}. The last check said: {}",
                goal.usage(),
                one_line(&said)
            ));
        }
        let idle = if spent.tool_calls == 0 { goal.idle_turns + 1 } else { 0 };
        if let Some(c) = &mut g.current {
            c.idle_turns = idle;
        }
        if idle >= MOST_IDLE_TURNS {
            if persisting.is_some() {
                idle_past = idle - MOST_IDLE_TURNS + 1;
                return format!(
                    "The agent ended {idle} turns in a row without doing anything while the check still fails: the run goes on until the goal is met, so the agent is told to go another way. The last check said: {}",
                    one_line(&said)
                );
            }
            return g.end(STUCK, format!(
                "The agent ended {idle} turns in a row without doing anything while the check still fails: the goal stopped. The last check said: {}",
                one_line(&said)
            ));
        }
        format!(
            "The goal is not met yet ({}): the agent carries on. {}.",
            if check.kind == "command" { format!("`{}` failed", check.text) } else { "the condition does not hold".into() },
            goal.usage()
        )
    });
    // Never at speed: each turn more that does nothing waits longer before the next.
    let wait = crate::persist::pause(persisting.unwrap_or_default(), idle_past);
    if !wait.is_zero() {
        say(&format!(
            "The goal's agent did nothing in its last turns: waiting {} s before the next goal turn (Ctrl+C or Stop ends the wait).",
            wait.as_secs()
        ));
        tokio::time::sleep(wait).await;
    }
    said
}

/// `goal_check`: the agent writes down how its goal will be checked, before it works on it.
pub struct GoalCheckTool {
    pub book: Arc<GoalBook>,
}

#[async_trait::async_trait]
impl Tool for GoalCheckTool {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "goal_check".into(),
            description: "Writes down how the goal the person set will be checked, before you work on it: a command that succeeds only when the goal is met (the tests, a build: its exit code decides), or a condition a fresh reader can judge from the files. Code Arena runs the check after each of your turns, and carries on until it passes.".into(),
            parameters: json!({"type": "object", "properties": {
                "kind": {"type": "string", "enum": ["command", "condition"]},
                "text": {"type": "string", "description": "The command, or the condition in words."}
            }, "required": ["kind", "text"]}),
        }
    }
    fn kind(&self) -> Kind {
        // A command run after every turn: it asks as a command does.
        Kind::Shell
    }
    fn subject(&self, a: &Value) -> String {
        a.get("text").and_then(Value::as_str).unwrap_or_default().to_string()
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let kind = args.get("kind").and_then(Value::as_str).unwrap_or("");
        let text = args.get("text").and_then(Value::as_str).unwrap_or("").trim().to_string();
        if !matches!(kind, "command" | "condition") || text.is_empty() {
            return Output::error("Give kind (command or condition) and text.");
        }
        // Allowed as root by the person (as_root) when it runs something as root.
        let check = Check { kind: kind.into(), text, by: "agent".into(), root: ctx.as_root };
        self.book.change(|g| match &mut g.current {
            Some(c) if c.status == WORKING => {
                if c.check.as_ref().is_some_and(|k| k.by == "person") {
                    return Output::error("The person gave the goal its check: it stays as they wrote it.");
                }
                let said = format!("Written down: the goal is met when {}.", check.describe());
                c.check = Some(check);
                Output::ok(said)
            }
            _ => Output::error("No goal is being worked on."),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed(Vec<bool>, Mutex<usize>);
    #[async_trait::async_trait]
    impl Checker for Fixed {
        async fn command(&self, _t: &str, _root: bool) -> (bool, String) {
            let mut i = self.1.lock().expect("i");
            let r = self.0[(*i).min(self.0.len() - 1)];
            *i += 1;
            (r, if r { "Exit code 0.".into() } else { "Exit code 1.\n2 tests failed".into() })
        }
        async fn condition(&self, _t: &str, _persons: bool) -> (bool, String) {
            (true, "the README says so".into())
        }
    }

    fn spent(tools: u64) -> TurnSpent {
        TurnSpent { steps: 3, tokens: 1000, ms: 1000, tool_calls: tools, ..TurnSpent::default() }
    }

    #[test]
    fn a_goal_is_until_met_unless_the_person_sets_a_limit_and_only_that_limit_counts() {
        let g = Goal::new("x", None, Budget::default());
        assert!(g.budget.unlimited() && g.steps_left().is_none());
        let steps_only = Budget { steps: Some(4), until_met: false, ..Budget::default() };
        let mut g = Goal::new("y", None, steps_only);
        g.ms = 1_000 * 60_000;
        g.tokens = 1_000_000_000;
        assert_eq!((g.spent(), g.steps_left()), (None, Some(4)), "no limit of minutes or tokens was set");
        assert!(
            Goals { current: Some(g.clone()), next: vec![] }
                .prompt()
                .expect("prompt")
                .contains("Budget left: 4 steps.")
        );
        g.steps = 4;
        assert_eq!(g.spent().as_deref(), Some("its 4 steps are used"));
        assert_eq!(g.steps_left(), Some(0));
        let mut kept = Goal::new("z", None, Budget { steps: Some(4), until_met: true, ..Budget::default() });
        kept.steps = 10;
        assert!(kept.spent().is_none(), "until it is met wins over a limit");
    }

    fn money(s: &str) -> Money {
        Money::parse(s).expect("an amount")
    }

    #[test]
    fn a_goals_limit_in_money_is_kept_said_and_counted_exactly() {
        let budget =
            Budget { cost: Some(money("0.3")), currency: Some("EUR".into()), until_met: false, ..Budget::default() };
        assert!(!budget.unlimited());
        let mut g = Goal::new("x", None, budget);
        for _ in 0..2 {
            g.pay((money("0.1"), false));
        }
        assert_eq!((g.spent(), g.cost_left()), (None, Some(money("0.1"))));
        let said = Goals { current: Some(g.clone()), next: vec![] }.prompt().expect("prompt");
        assert!(said.contains("Budget left: 0.10 EUR."), "{said}");
        g.pay((money("0.1"), true));
        assert_eq!(g.spent().as_deref(), Some("its cost limit of 0.30 EUR is reached"));
        assert!(g.usage().ends_with(", about 0.30 EUR"), "{}", g.usage());
        let kept = serde_json::to_string(&g).expect("kept");
        assert_eq!(serde_json::from_str::<Goal>(&kept).expect("read again"), g);
        // One from before has no cost, and one with none is kept as it was.
        let before = json!({"text": "y", "status": "working", "budget": {"steps": 3, "untilMet": false}});
        let old: Goal = serde_json::from_value(before).expect("read");
        assert_eq!((old.cost, old.cost_left(), old.spent()), (Money::ZERO, None, None));
        let again = serde_json::to_string(&old).expect("kept");
        assert!(!again.contains("cost") && !again.contains("currency"), "{again}");
    }

    #[tokio::test]
    async fn what_a_goals_check_costs_is_the_goals_and_ends_it_at_its_limit() {
        struct Dear;
        #[async_trait::async_trait]
        impl Checker for Dear {
            async fn command(&self, _t: &str, _root: bool) -> (bool, String) {
                (false, String::new())
            }
            async fn condition(&self, _t: &str, _persons: bool) -> (bool, String) {
                (false, "not yet".into())
            }
            fn paid(&self) -> (Money, bool) {
                (Money::parse("0.5").expect("an amount"), false)
            }
        }
        let book = GoalBook::default();
        let check = Check { kind: "condition".into(), text: "it holds".into(), by: "person".into(), root: false };
        let budget = Budget { cost: Some(money("1")), until_met: false, ..Budget::default() };
        book.change(|g| g.set(Goal::new("x", Some(check), budget))).expect("set");
        let turn = || TurnSpent { cost: (money("0.2"), false), ..spent(1) };
        after_turn(&book, turn(), &Dear).await;
        let now = book.get().current.expect("goal");
        assert_eq!((now.status.as_str(), now.cost), (WORKING, money("0.7")));
        let said = after_turn(&book, turn(), &Dear).await;
        let now = book.get().current.expect("goal");
        assert_eq!((now.status.as_str(), now.cost), (BUDGET, money("1.4")), "{said}");
        assert!(said.contains("its cost limit of $1.00 is reached"), "{said}");
    }

    #[test]
    fn arena_is_sent_a_budget_only_when_every_limit_is_set() {
        let all =
            Budget { steps: Some(5), minutes: Some(10), tokens: Some(20_000), until_met: false, ..Budget::default() };
        assert_eq!(
            Goal::new("x", None, all.clone()).to_arena()["budget"],
            json!({"steps": 5, "minutes": 10, "tokens": 20_000})
        );
        let some = Budget { steps: Some(5), until_met: false, ..Budget::default() };
        for b in [Budget::default(), some, Budget { until_met: true, ..all }] {
            assert_eq!(Goal::new("x", None, b).to_arena()["budget"], Value::Null, "no null limit reaches Arena");
        }
    }

    /// Stops the goal's check: the person pauses or cancels the goal while it runs.
    struct Meanwhile(Arc<GoalBook>, fn(&mut Goals));
    #[async_trait::async_trait]
    impl Checker for Meanwhile {
        async fn command(&self, _t: &str, _root: bool) -> (bool, String) {
            self.0.change(self.1);
            (false, "Exit code 1.".into())
        }
        async fn condition(&self, t: &str, _persons: bool) -> (bool, String) {
            self.command(t, false).await
        }
    }

    #[tokio::test]
    async fn a_goal_paused_or_cancelled_while_its_check_runs_stays_so_its_turn_counted() {
        let cmd = Check { kind: "command".into(), text: "false".into(), by: "person".into(), root: false };
        let pause: fn(&mut Goals) = |g| g.current.as_mut().expect("goal").status = PAUSED.into();
        let cancel: fn(&mut Goals) = |g| g.current.as_mut().expect("goal").status = CANCELLED.into();
        for (change, status) in [(pause, PAUSED), (cancel, CANCELLED)] {
            let book = Arc::new(GoalBook::default());
            book.change(|g| g.set(Goal::new("x", Some(cmd.clone()), Budget::default()))).expect("set");
            let said = after_turn(&book, spent(1), &Meanwhile(book.clone(), change)).await;
            let g = book.get().current.expect("goal");
            assert_eq!((said.as_str(), g.status.as_str(), g.turns, g.steps), ("", status, 1, 3));
        }
    }

    #[test]
    fn a_turn_whose_goal_was_paused_or_cancelled_while_it_ran_is_counted_on_it_and_not_checked() {
        let pause: fn(&mut Goals) = |g| g.current.as_mut().expect("goal").status = PAUSED.into();
        let cancel: fn(&mut Goals) = |g| {
            let c = g.current.as_mut().expect("goal");
            c.status = CANCELLED.into();
            c.outcome = Some(c.cancelled());
        };
        for (change, status) in [(pause, PAUSED), (cancel, CANCELLED)] {
            let book = GoalBook::default();
            book.change(|g| g.set(Goal::new("x", None, Budget::default()))).expect("set");
            book.turn_begins();
            book.change(change);
            assert_eq!(book.turn_ends(spent(1)), None, "not checked");
            let g = book.get().current.expect("goal");
            assert_eq!((g.status.as_str(), g.turns, g.steps, g.tokens), (status, 1, 3, 1000));
            // Counted once: the next turn's end puts nothing more on it.
            assert_eq!(book.turn_ends(spent(1)), None);
            assert_eq!(book.get().current.expect("goal").turns, 1);
        }
        // The cancelled goal's outcome says the turn it was cancelled in.
        let book = GoalBook::default();
        book.change(|g| g.set(Goal::new("x", None, Budget::default()))).expect("set");
        book.turn_begins();
        book.change(cancel);
        book.turn_ends(spent(1));
        assert_eq!(
            book.get().current.expect("goal").outcome.as_deref(),
            Some("Cancelled by the person after 1 turn, 3 steps, 0 min, 1k tokens.")
        );
    }

    #[test]
    fn a_turn_begun_while_the_goal_was_paused_is_not_the_goals() {
        let book = GoalBook::default();
        book.change(|g| g.set(Goal::new("x", None, Budget::default()))).expect("set");
        book.change(|g| g.current.as_mut().expect("goal").status = PAUSED.into());
        book.turn_begins();
        assert_eq!(book.turn_ends(spent(1)), None);
        assert_eq!(book.get().current.expect("goal").turns, 0, "the person's own message, the goal paused");
        // Resumed while it ran: the goal is checked after it, as before.
        book.turn_begins();
        book.change(|g| g.current.as_mut().expect("goal").status = WORKING.into());
        assert_eq!(book.turn_ends(spent(1)).as_deref(), Some("x"));
        // Worked on as it began and as it ends: checked.
        book.turn_begins();
        assert_eq!(book.turn_ends(spent(1)).as_deref(), Some("x"));
    }

    #[tokio::test]
    async fn a_goal_cancelled_while_its_check_runs_says_its_spend_with_that_turn() {
        let cmd = Check { kind: "command".into(), text: "false".into(), by: "person".into(), root: false };
        let cancel: fn(&mut Goals) = |g| {
            let c = g.current.as_mut().expect("goal");
            c.status = CANCELLED.into();
            c.outcome = Some(c.cancelled());
        };
        let book = Arc::new(GoalBook::default());
        book.change(|g| g.set(Goal::new("x", Some(cmd), Budget::default()))).expect("set");
        after_turn(&book, spent(1), &Meanwhile(book.clone(), cancel)).await;
        let g = book.get().current.expect("goal");
        assert_eq!(g.turns, 1);
        assert_eq!(g.outcome.as_deref(), Some("Cancelled by the person after 1 turn, 3 steps, 0 min, 1k tokens."));
        // Stopped instead: the same.
        let book = GoalBook::default();
        book.change(|g| g.set(Goal::new("y", None, Budget::default()))).expect("set");
        book.change(cancel);
        check_stopped(&book, spent(1), "y");
        assert!(book.get().current.expect("goal").outcome.expect("outcome").contains("after 1 turn,"));
    }

    /// A check that never ends.
    struct Endless;
    #[async_trait::async_trait]
    impl Checker for Endless {
        async fn command(&self, _t: &str, _root: bool) -> (bool, String) {
            std::future::pending().await
        }
        async fn condition(&self, _t: &str, _persons: bool) -> (bool, String) {
            std::future::pending().await
        }
    }

    #[tokio::test]
    async fn a_check_stopped_counts_the_turn_once_and_pauses_the_goal() {
        let book = GoalBook::default();
        let when = Check { kind: "condition".into(), text: "it holds".into(), by: "person".into(), root: false };
        book.change(|g| g.set(Goal::new("x", Some(when), Budget::default()))).expect("set");
        {
            let check = after_turn(&book, spent(1), &Endless);
            tokio::pin!(check);
            tokio::select! {
                biased;
                _ = &mut check => panic!("the check never ends"),
                () = std::future::ready(()) => {}
            }
            // Dropped here, as Ctrl+C or the IDE's Stop drops it.
        }
        assert_eq!(book.get().current.expect("goal").turns, 0, "nothing is written before the check ends");
        let said = check_stopped(&book, spent(1), "x");
        let g = book.get().current.expect("goal");
        assert_eq!((g.status.as_str(), g.turns, g.steps, g.tokens), (PAUSED, 1, 3, 1000));
        assert!(said.contains("paused") && said.contains("1 turn, 3 steps"), "{said}");
        // Another goal by then: nothing of this turn is put on it.
        assert_eq!(check_stopped(&book, spent(1), "y"), "");
        assert_eq!(book.get().current.expect("goal").turns, 1);
    }

    #[tokio::test]
    async fn worked_on_until_its_check_passes_then_the_next_starts() {
        let book = GoalBook::default();
        let cmd = Check { kind: "command".into(), text: "cargo test".into(), by: "person".into(), root: false };
        book.change(|g| g.set(Goal::new("tests pass", Some(cmd), Budget::default()))).expect("set");
        assert!(
            book.change(|g| g.set(Goal::new("docs", None, Budget::default())))
                .expect("queued")
                .contains("waits its turn")
        );
        assert!(book.get().prompt().expect("prompt").contains("checked once you end your turn: `cargo test` succeeds"));
        let checker = Fixed(vec![false, true], Mutex::new(0));
        let s = after_turn(&book, spent(2), &checker).await;
        assert!(s.contains("not met yet"), "{s}");
        assert!(book.get().prompt().expect("prompt").contains("2 tests failed"));
        let s = after_turn(&book, spent(1), &checker).await;
        assert!(s.contains("Goal met") && s.contains("Next goal: docs"), "{s}");
        let g = book.get();
        assert_eq!(g.current.as_ref().map(|c| c.text.as_str()), Some("docs"));
        assert!(g.prompt().expect("prompt").contains("write down how it will be checked with goal_check"));
    }

    #[test]
    fn the_persons_words_of_a_goal_leave_out_what_the_agent_and_the_check_said() {
        let mut g = Goals::default();
        let check = |by: &str| Check { kind: "condition".into(), text: "@a is set".into(), by: by.into(), root: false };
        g.set(Goal::new("read @notes", Some(check("agent")), Budget::default())).expect("set");
        let c = g.current.as_mut().expect("goal");
        c.said = Some("see @.env".into());
        assert_eq!(g.persons_words().as_deref(), Some("read @notes"));
        g.current.as_mut().expect("goal").check = Some(check("person"));
        assert_eq!(g.persons_words().as_deref(), Some("read @notes\n@a is set"));
        g.current.as_mut().expect("goal").status = PAUSED.into();
        assert_eq!(g.persons_words(), None);
    }

    /// The checker is told whose words a condition is: only the person's take their files with them.
    #[tokio::test]
    async fn a_checker_is_told_whether_the_person_wrote_the_condition() {
        struct Told(Mutex<Vec<bool>>);
        #[async_trait::async_trait]
        impl Checker for Told {
            async fn command(&self, _t: &str, _root: bool) -> (bool, String) {
                (false, String::new())
            }
            async fn condition(&self, _t: &str, persons: bool) -> (bool, String) {
                self.0.lock().expect("told").push(persons);
                (false, String::new())
            }
        }
        let told = Told(Mutex::default());
        for by in ["person", "agent"] {
            let book = GoalBook::default();
            let when = Check { kind: "condition".into(), text: "it holds".into(), by: by.into(), root: false };
            book.change(|g| g.set(Goal::new("x", Some(when), Budget::default()))).expect("set");
            after_turn(&book, spent(1), &told).await;
        }
        assert_eq!(*told.0.lock().expect("told"), [true, false]);
    }

    #[tokio::test]
    async fn only_a_goals_first_turn_starts_it() {
        let book = GoalBook::default();
        let cmd = Check { kind: "command".into(), text: "cargo test".into(), by: "person".into(), root: false };
        book.change(|g| g.set(Goal::new("tests pass", Some(cmd), Budget::default()))).expect("set");
        assert!(starts_goal(&book.get().prompt().expect("prompt")));
        let checker = Fixed(vec![false], Mutex::new(0));
        after_turn(&book, spent(2), &checker).await;
        let next = book.get().prompt().expect("prompt");
        assert!(next.starts_with("(Code Arena) Goal (turn 2)") && !starts_goal(&next), "{next}");
        assert!(!starts_goal("(Code Arena: job 1 ended)") && !starts_goal("Goal: x"));
    }

    #[tokio::test]
    async fn no_progress_no_check_a_spent_budget_and_the_persons_stop() {
        let checker = Fixed(vec![false], Mutex::new(0));
        let book = GoalBook::default();
        let cmd = Check { kind: "command".into(), text: "make".into(), by: "agent".into(), root: false };
        book.change(|g| g.set(Goal::new("build", Some(cmd.clone()), Budget::default()))).expect("set");
        for _ in 0..2 {
            after_turn(&book, spent(0), &checker).await;
        }
        assert!(after_turn(&book, spent(0), &checker).await.contains("without doing anything"));
        assert_eq!(book.get().current.expect("g").status, STUCK);

        let book = GoalBook::default();
        book.change(|g| g.set(Goal::new("x", None, Budget::default()))).expect("set");
        for _ in 0..2 {
            after_turn(&book, spent(1), &checker).await;
        }
        assert!(after_turn(&book, spent(1), &checker).await.contains("did not write down"));

        let book = GoalBook::default();
        let small = Budget { steps: Some(4), until_met: false, ..Budget::default() };
        book.change(|g| g.set(Goal::new("y", Some(cmd.clone()), small))).expect("set");
        assert!(after_turn(&book, spent(1), &checker).await.contains("not met yet"));
        assert!(after_turn(&book, spent(1), &checker).await.contains("its 4 steps are used"));

        let book = GoalBook::default();
        book.change(|g| g.set(Goal::new("z", Some(cmd), Budget::default()))).expect("set");
        let s = after_turn(&book, TurnSpent { stopped: true, ..spent(1) }, &checker).await;
        assert!(s.contains("paused"));
    }

    #[tokio::test]
    async fn a_goal_worked_on_until_it_is_met_is_never_stuck_and_goes_another_way() {
        let checker = Fixed(vec![false], Mutex::new(0));
        let book = GoalBook::default();
        book.persist(Some(Duration::ZERO));
        let cmd = Check { kind: "command".into(), text: "make".into(), by: "agent".into(), root: false };
        book.change(|g| g.set(Goal::new("build", Some(cmd), Budget::default()))).expect("set");
        for _ in 0..2 {
            after_turn(&book, spent(0), &checker).await;
        }
        for turn in 3..8 {
            let said = after_turn(&book, spent(0), &checker).await;
            assert!(said.contains("told to go another way"), "{turn}: {said}");
            let g = book.get().current.expect("g");
            assert_eq!((g.status.as_str(), g.idle_turns), (WORKING, turn));
        }
        let prompt = book.get().prompt().expect("still worked on");
        assert!(prompt.contains("You ended 7 turns in a row without a tool call"), "{prompt}");
        // A turn that does something starts the count over, and the prompt is as before.
        assert!(after_turn(&book, spent(2), &checker).await.contains("not met yet"));
        assert!(!book.get().prompt().expect("prompt").contains("without a tool call"));

        // No check written in three turns: Code Arena writes one, from the goal itself, and checks it.
        let book = GoalBook::default();
        book.persist(Some(Duration::ZERO));
        book.change(|g| g.set(Goal::new("docs explain install", None, Budget::default()))).expect("set");
        for _ in 0..2 {
            after_turn(&book, spent(1), &checker).await;
        }
        assert!(after_turn(&book, spent(1), &checker).await.contains("Code Arena checks it itself"));
        let g = book.get().current.expect("g");
        let c = g.check.expect("written");
        assert_eq!(
            (g.status.as_str(), c.kind.as_str(), c.text.as_str()),
            (WORKING, "condition", "the goal is met: docs explain install")
        );
        let met = after_turn(&book, spent(1), &checker).await;
        assert!(met.contains("a fresh reader found that this holds: the goal is met: docs explain install"), "{met}");
        // A budget the person set still ends it.
        let book = GoalBook::default();
        book.persist(Some(Duration::ZERO));
        let small = Budget { steps: Some(4), until_met: false, ..Budget::default() };
        book.change(|g| g.set(Goal::new("y", None, small))).expect("set");
        after_turn(&book, spent(1), &checker).await;
        assert!(after_turn(&book, spent(1), &checker).await.contains("budget is spent"));
        assert_eq!(book.get().current.expect("g").status, BUDGET);
    }

    #[tokio::test]
    async fn the_agent_writes_its_check_unless_the_person_gave_one() {
        let book = Arc::new(GoalBook::default());
        book.change(|g| g.set(Goal::new("docs", None, Budget::default()))).expect("set");
        let t = GoalCheckTool { book: book.clone() };
        let (_d, ctx) = {
            let d = tempfile::tempdir().expect("temp");
            let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("ws");
            (d, Context::new(Arc::new(ws), None, Duration::from_secs(5)))
        };
        let o = t.run(json!({"kind": "condition", "text": "the README explains install"}), &ctx).await;
        assert!(!o.is_error, "{}", o.text);
        assert_eq!(book.get().current.expect("g").check.expect("c").by, "agent");
        let checker = Fixed(vec![false], Mutex::new(0));
        assert!(after_turn(&book, spent(1), &checker).await.contains("a fresh reader found"));
    }

    /// A check the person allowed as root is kept as such (and runs as root); one written unasked is not.
    #[tokio::test]
    async fn a_check_is_kept_as_root_only_when_the_person_allowed_it_so() {
        let book = Arc::new(GoalBook::default());
        book.change(|g| g.set(Goal::new("install", None, Budget::default()))).expect("set");
        let t = GoalCheckTool { book: book.clone() };
        let d = tempfile::tempdir().expect("temp");
        let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("ws");
        let mut ctx = Context::new(Arc::new(ws), None, Duration::from_secs(5));
        t.run(json!({"kind": "command", "text": "sudo make check"}), &ctx).await;
        assert!(!book.get().current.expect("g").check.expect("c").root);
        ctx.as_root = true;
        t.run(json!({"kind": "command", "text": "sudo make check"}), &ctx).await;
        let check = book.get().current.expect("g").check.expect("c");
        assert!(check.root);
        // Kept with the session only when set, so a goal of 1.6's reads as it was.
        assert!(!serde_json::to_string(&Check { root: false, ..check.clone() }).expect("json").contains("root"));
    }
}
