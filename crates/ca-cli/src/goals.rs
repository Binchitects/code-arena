//! Goal mode in the terminal: `/goal TEXT [--check CMD | --when CONDITION] [--steps N] [--minutes N] [--tokens N]
//! [--cost N] [--until-met]` (until it is met unless a limit is given; only the limits given count), `/goal` (where it stands), `pause`, `resume`, `cancel`, `next`, `drop N`; and
//! `code-arena -p --goal TEXT`. After each goal turn the check runs (a command in the sandbox as run_shell runs one; a
//! condition read by a fresh sub-agent), and the next turn starts by itself while the goal is worked on. The IDE's
//! goal messages (`ide_goal.rs`) change the goals through the same functions.

use std::sync::Arc;

use ca_agent::goal::{self, Budget, Check, Checker, Goal, GoalBook, Goals, TurnSpent};
use ca_tools::Tool;
use serde_json::json;

use crate::session::Prepared;

/// The check, as the session runs it.
pub struct SessionChecker {
    /// What the session's requests cost: the check's own are the goal's.
    pub meter: ca_llm::money::Meter,
    pub ctx: ca_tools::Context,
    pub crew: Arc<std::sync::Mutex<Option<ca_agent::task::Crew>>>,
}

#[async_trait::async_trait]
impl Checker for SessionChecker {
    async fn command(&self, text: &str, root: bool) -> (bool, String) {
        let ctx = check_ctx(&self.ctx, text, root);
        let o = ca_tools::RunShell.run(json!({"command": text, "timeout": goal::CHECK_TIME.as_secs()}), &ctx).await;
        let tail: Vec<&str> = o.text.lines().rev().take(30).collect();
        let tail: Vec<&str> = tail.into_iter().rev().collect();
        (!o.is_error, tail.join("\n"))
    }

    async fn condition(&self, text: &str, persons: bool) -> (bool, String) {
        // A crew of its own: the check is not one of the sub-agents a message in team mode may start.
        let own = self.crew.lock().ok().and_then(|c| c.clone()).map(ca_agent::task::Crew::without_team);
        let t = ca_agent::task::TaskTool::new(std::sync::Arc::new(std::sync::Mutex::new(own)));
        // A condition the person wrote takes its `@files` with it.
        let t = if persons { t.of_the_persons_words() } else { t };
        let o = t
            .run(
                json!({"description": "checking the goal", "prompt": format!(
                    "Check whether this condition holds in the working directory now, by reading the code and its files (change nothing):\n\n{text}\n\nAnswer with MET or NOT MET on the first line, then in a few lines what you looked at and why."
                )}),
                &self.ctx,
            )
            .await;
        if o.is_error {
            return (false, o.text);
        }
        // "NAME reports (…):\nMET\n…"
        let report = o.text.split_once('\n').map(|(_, r)| r).unwrap_or(&o.text).trim().to_string();
        let first = report.lines().next().unwrap_or("").trim().trim_end_matches(['.', ':']).to_ascii_uppercase();
        let why = report.split_once('\n').map(|(_, w)| w.trim().to_string()).unwrap_or_default();
        (first.starts_with("MET"), if why.is_empty() { report } else { why })
    }

    fn paid(&self) -> (ca_llm::money::Money, bool) {
        self.meter.take_goal()
    }
}

/// What a goal's check command runs with: the session's context, as root when it runs something as root and the
/// person allowed that (`root`: they wrote it with `--check`, or said yes to it as such when the agent wrote it down):
/// it runs outside the sandbox, sudo's password asked of them each time. Any other check cannot gain root.
fn check_ctx(base: &ca_tools::Context, text: &str, root: bool) -> ca_tools::Context {
    let mut c = base.clone();
    c.as_root = root && ca_agent::policy::elevates(text);
    c
}

/// `/goal` and its words. What to say.
pub fn command(rest: &str, p: &mut Prepared) -> String {
    let book = p.goals.clone();
    let words: Vec<&str> = rest.split_whitespace().collect();
    let said = |r: Result<String, String>| r.unwrap_or_else(|e| e);
    match words.first().copied() {
        None => book.get().describe(),
        Some("pause") => said(book.change(pause)),
        Some("resume") => said(book.change(resume)),
        Some("cancel") => said(book.change(cancel)),
        Some("next") if words.len() == 1 => said(book.change(start_next)),
        Some("drop") => match words.get(1).and_then(|n| n.parse::<usize>().ok()) {
            Some(n) => said(book.change(|g| drop_waiting(g, n))),
            None => "/goal drop N: the waiting goal's number.".into(),
        },
        Some(_) => match parse(rest).and_then(|g| crate::cost::for_goal(g, p)) {
            Ok(goal) => said(book.change(|g| g.set(goal))),
            Err(e) => e,
        },
    }
}

/// The goal worked on paused: no turn carries it on until it is resumed.
pub fn pause(g: &mut Goals) -> Result<String, String> {
    match &mut g.current {
        Some(c) if c.status == goal::WORKING => {
            c.status = goal::PAUSED.into();
            Ok("The goal is paused: /goal resume carries it on.".into())
        }
        _ => Err("No goal is being worked on.".into()),
    }
}

/// The paused goal worked on again.
pub fn resume(g: &mut Goals) -> Result<String, String> {
    match &mut g.current {
        Some(c) if c.status == goal::PAUSED => {
            c.status = goal::WORKING.into();
            Ok("The goal is worked on again from the next turn (send a message, or press Enter on an empty line)."
                .into())
        }
        _ => Err("No goal is paused.".into()),
    }
}

/// The goal worked on or paused given up.
pub fn cancel(g: &mut Goals) -> Result<String, String> {
    match &mut g.current {
        Some(c) if c.status == goal::WORKING || c.status == goal::PAUSED => {
            c.status = goal::CANCELLED.into();
            c.outcome = Some(c.cancelled());
            Ok("The goal is cancelled.".into())
        }
        _ => Err("No goal to cancel.".into()),
    }
}

/// The first goal waiting started, once the one before it has ended (met, spent, stuck or cancelled).
pub fn start_next(g: &mut Goals) -> Result<String, String> {
    if g.current.as_ref().is_some_and(|c| c.status == goal::WORKING || c.status == goal::PAUSED) {
        return Err("A goal is being worked on: the next starts when it is met.".into());
    }
    if !g.start_next() {
        return Err("No goal waits.".into());
    }
    Ok(format!("Next goal: {}", g.current.as_ref().map(|c| c.text.as_str()).unwrap_or("")))
}

/// The goal waiting at `n` (from 1) dropped.
pub fn drop_waiting(g: &mut Goals, n: usize) -> Result<String, String> {
    if (1..=g.next.len()).contains(&n) {
        let d = g.next.remove(n - 1);
        Ok(format!("Dropped: {}", d.text))
    } else {
        Err(format!("No goal waits at {n}: /goal lists them."))
    }
}

/// `TEXT [--check CMD | --when CONDITION] [--steps N] [--minutes N] [--tokens N] [--cost N] [--until-met]`.
pub fn parse(rest: &str) -> Result<Goal, String> {
    let mut text = Vec::new();
    let mut check: Option<Check> = None;
    let mut budget = Budget::default();
    let mut until_met = false;
    let mut words = rest.split_whitespace().peekable();
    while let Some(w) = words.next() {
        let rest_of = |words: &mut std::iter::Peekable<std::str::SplitWhitespace<'_>>| {
            let mut v = Vec::new();
            while let Some(x) = words.peek() {
                if x.starts_with("--") {
                    break;
                }
                v.push(*x);
                words.next();
            }
            v.join(" ")
        };
        let number = |s: String, what: &str| s.parse::<u64>().map_err(|_| format!("--{what} takes a number"));
        match w {
            "--check" => {
                check =
                    Some(Check { kind: "command".into(), text: rest_of(&mut words), by: "person".into(), root: false })
            }
            "--when" => {
                check = Some(Check {
                    kind: "condition".into(),
                    text: rest_of(&mut words),
                    by: "person".into(),
                    root: false,
                })
            }
            "--steps" => budget.steps = Some(number(rest_of(&mut words), "steps")?),
            "--minutes" => budget.minutes = Some(number(rest_of(&mut words), "minutes")?),
            "--tokens" => budget.tokens = Some(number(rest_of(&mut words), "tokens")?),
            "--cost" => budget.cost = Some(crate::cost::amount(&rest_of(&mut words), "--cost")?),
            "--until-met" => until_met = true,
            other => text.push(other),
        }
    }
    // A limit given is a budget, unless --until-met says there is none.
    budget.until_met = false;
    budget.until_met = until_met || budget.unlimited();
    if check.as_ref().is_some_and(|c| c.text.is_empty()) {
        return Err("--check takes the command, --when the condition.".into());
    }
    Ok(Goal::new(&text.join(" "), check, budget))
}

/// After a turn: when a goal was worked on, its check runs and the next goal turn's message is given back (`None`: the
/// goal is not worked on any more). What to say goes through `say`.
pub async fn after_turn(
    p: &mut Prepared,
    out: Option<&ca_agent::TurnOutcome>,
    took: std::time::Duration,
    say: &dyn Fn(String),
) -> Option<String> {
    let said = GoalCheck::of(p, out, took)?.run_saying(&|t| say(t.to_string())).await;
    if !said.is_empty() {
        say(said);
    }
    p.goals.get().prompt()
}

/// A goal's check after a turn, apart from the session: it holds none of it, so what the person says (Ctrl+C, the
/// IDE's Stop, the goal's Pause) reaches the session while it runs.
pub struct GoalCheck {
    book: Arc<GoalBook>,
    spent: TurnSpent,
    checker: SessionChecker,
    /// The goal it checks.
    text: String,
}

impl GoalCheck {
    /// The check of the goal worked on (`None`: none is; the turn's spend is counted on the goal it began on, when
    /// the person paused or cancelled that goal while it ran).
    pub fn of(p: &mut Prepared, out: Option<&ca_agent::TurnOutcome>, took: std::time::Duration) -> Option<GoalCheck> {
        // No outcome: stopped by the person, or failed. A turn that used the goal's steps ended well: its budget ends
        // the goal.
        let mut spent = spent(out, took, out.is_none());
        spent.cost = p.agent.gateway.meter.take_goal();
        let Some(text) = p.goals.turn_ends(spent) else {
            lift(&p.goals, &p.agent.gateway.meter);
            return None;
        };
        crate::session::refresh_crew(p, p_ui(p));
        let checker =
            SessionChecker { meter: p.agent.gateway.meter.clone(), ctx: p.agent.ctx.clone(), crew: p.crew.clone() };
        Some(GoalCheck { book: p.goals.clone(), spent, checker, text })
    }

    /// The check run, and the goal met, carried on or ended; the wait before the next goal turn (a run that does
    /// nothing turn after turn waits longer each time) is said through `say` as it begins. What to say.
    pub async fn run_saying(&self, say: &dyn Fn(&str)) -> String {
        let said = goal::after_turn_saying(&self.book, self.spent, &self.checker, say).await;
        lift(&self.book, &self.checker.meter);
        said
    }

    /// The check stopped before it ended (its future dropped): the turn's spend is counted and the goal paused, as if
    /// the turn itself had been stopped. What to say.
    pub fn stopped(&self) -> String {
        let mut spent = self.spent;
        let (money, approx) = self.checker.meter.take_goal();
        spent.cost = (spent.cost.0.plus(money), spent.cost.1 || approx);
        let said = goal::check_stopped(&self.book, spent, &self.text);
        lift(&self.book, &self.checker.meter);
        said
    }

    /// The goal it checks is no longer the one worked on: the person paused, cancelled or set it aside meanwhile.
    pub fn moot(&self) -> bool {
        !self.book.get().current.is_some_and(|g| g.status == goal::WORKING && g.text == self.text)
    }
}

/// The steps the next turn may take, set before every turn: while a goal with a limit of steps is worked on, what its
/// budget has left (at least one), whether the turn carries the goal on or is the person's own message; else none,
/// and the turn runs until the model ends it or the person stops it. The turn is the goal's worked on as it begins:
/// its spend is counted on that goal at its end, even when the person paused or cancelled the goal meanwhile.
pub fn budget_turn(p: &mut Prepared) {
    p.goals.turn_begins();
    limit_cost(p);
    let goals = p.goals.get();
    p.agent.step_budget = goals
        .current
        .as_ref()
        .filter(|g| g.status == goal::WORKING)
        .and_then(Goal::steps_left)
        .map(|left| left.max(1) as usize);
    // A run that goes on until the work is done recovers rather than ending a turn: its goal's time and tokens end
    // the turn where they are used, as its steps do.
    p.agent.goal_left = if p.goals.persists() {
        goals.current.as_ref().filter(|g| g.status == goal::WORKING).and_then(Goal::left)
    } else {
        None
    };
}

/// A goal that ended or waits no longer limits what the session asks: the person's next message is not its work.
fn lift(book: &GoalBook, meter: &ca_llm::money::Meter) {
    if !book.get().working() {
        meter.limit_goal(None);
    }
}

/// What the goal worked on has left to spend, held from here on by the session's gateway: every request of the session
/// counts, its sub-agents' and those beside the turn too. What was spent since the goal's last check (memory, a commit's
/// message) is put on it first.
fn limit_cost(p: &mut Prepared) {
    let meter = &p.agent.gateway.meter;
    let between = meter.take_goal();
    let going = |g: &Goal| g.status == goal::WORKING && g.turns > 0;
    if !between.0.is_zero() && p.goals.get().current.as_ref().is_some_and(going) {
        p.goals.change(|g| {
            if let Some(c) = g.current.as_mut() {
                c.pay(between);
            }
        });
    }
    let left = p.goals.get().current.as_ref().filter(|g| g.status == goal::WORKING).and_then(Goal::cost_left);
    meter.limit_goal(left);
}

/// What a goal's turn spent, from its outcome (none: it has none to say).
fn spent(out: Option<&ca_agent::TurnOutcome>, took: std::time::Duration, stopped: bool) -> TurnSpent {
    TurnSpent {
        steps: out.map(|o| o.steps as u64).unwrap_or(0),
        tokens: out.map(|o| o.usage.prompt + o.usage.completion).unwrap_or(0),
        ms: took.as_millis() as u64,
        tool_calls: out.map(|o| o.tool_calls as u64).unwrap_or(0),
        stopped,
        blocked: out.is_some_and(|o| o.blocked),
        refused: out.is_some_and(|o| !o.refused.is_empty()),
        wrote: out.map(|o| o.wrote.len() as u64).unwrap_or(0),
        // Read from the session's meter by the caller.
        cost: Default::default(),
    }
}

fn p_ui(p: &Prepared) -> crate::ui::Ui {
    p.ui
}

/// The goal's book, as the store keeps it; every change kept and sent to Arena.
pub fn book(
    store: &Arc<std::sync::Mutex<ca_session::Store>>,
    session: &str,
    sync: Option<Arc<ca_sync::ChatSync>>,
) -> Arc<GoalBook> {
    let book = Arc::new(GoalBook::default());
    if let Some(json) = store.lock().ok().and_then(|s| s.goals(session).ok().flatten())
        && let Ok(g) = serde_json::from_str(&json)
    {
        book.load(g);
    }
    let (st, id) = (store.clone(), session.to_string());
    book.on_change(Arc::new(move |g| {
        let json = (g.current.is_some() || !g.next.is_empty()).then(|| serde_json::to_string(g).unwrap_or_default());
        if let Ok(s) = st.lock() {
            let _ = s.set_goals(&id, json.as_deref());
        }
        if let Some(sy) = &sync {
            sy.poke();
        }
    }));
    book
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_goals_cost_is_read_as_an_amount_and_is_a_limit_by_itself() {
        let g = parse("make it work --cost 2.50 --check cargo test").expect("a goal");
        assert_eq!(g.budget.cost.map(|c| c.to_string()).as_deref(), Some("2.5"));
        assert!(!g.budget.unlimited() && g.text == "make it work");
        assert!(parse("x --cost 2 --until-met").expect("a goal").budget.unlimited());
        for bad in ["x --cost", "x --cost 0", "x --cost two", "x --cost -1"] {
            assert!(parse(bad).is_err_and(|e| e.contains("--cost takes an amount")), "{bad}");
        }
    }

    #[test]
    fn a_goals_check_that_runs_as_root_runs_as_one_and_the_rest_cannot_gain_root() {
        let d = tempfile::tempdir().expect("temp");
        let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("ws");
        let base = ca_tools::Context::new(Arc::new(ws), None, std::time::Duration::from_secs(5));
        assert!(check_ctx(&base, "sudo make check", true).as_root);
        assert!(!check_ctx(&base, "sudo make check", false).as_root, "never allowed as root: it cannot gain it");
        assert!(!check_ctx(&base, "cargo test", true).as_root);
    }
}
