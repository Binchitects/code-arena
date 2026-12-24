//! The passes of a review: the reviewer's, then the checker's, each a sub-agent of the session's that reads only and
//! never asks. Its words and how its answer is read are [`crate::review`]. A review the person asks for (`/review`,
//! the review view) and the one after a turn ([`crate::critic`]) both run here.
//!
//! The model is the `review` route's, else the session's as ever; what a pass is given to read is cut to the window
//! of the model that reads it, and where the route's model cannot answer the pass starts again with the session's.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ca_tools::{Kind, Tool};
use serde_json::json;

use crate::policy::{Mode, NoAsking};
use crate::review::{self as engine, Review};
use crate::second_model;
use crate::task::{Crew, End, Stop, SubEvent, TaskTool, Work};

/// What the usage log calls its sub-agents, by which the `task` tool knows a review's.
pub const AGENT: &str = "review";

/// What a review says while it runs.
pub enum Heard {
    /// A pass began: asked, this stops it where it is.
    Began(Arc<Stop>),
    /// A step of the reviewer's.
    Step(String),
    /// The reviewer is given the changes: whole, or cut to what its window has room for. Said again where another
    /// model takes the pass over.
    Given { whole: bool },
    /// The checker could not answer, and why: the findings stand as the reviewer said them.
    Unchecked(String),
}

/// [`Heard::Unchecked`] in words.
pub fn unchecked(why: &str) -> String {
    format!("The findings were not checked a second time: {}", why.lines().next().unwrap_or_default())
}

/// Who hears it.
pub type Hear = Arc<dyn Fn(Heard) + Send + Sync>;

/// The model a review by `crew` is read by, as things stand.
pub fn model_of(crew: &Crew) -> String {
    second_model::helper(crew, &["review"]).model
}

/// Reviews `diff`, which is of `scope` ([`engine::scope_words`]), in both passes. `run` names it among the reviews of
/// this process. Dropped, it stops; `stopped` says that the person asked it to between its passes.
pub async fn passes(
    crew: &Crew,
    run: u64,
    hear: &Hear,
    scope: &str,
    diff: &str,
    stopped: impl Fn() -> bool,
) -> Result<Review, String> {
    let root = crew.ctx.workspace.cwd().to_path_buf();
    let (facts, rules) = crate::review_facts::of_folder(&crew.ctx, &root, diff).await;
    let of = engine::Changes { facts: &facts, rules: &rules, ..engine::Changes::own(scope, diff) };
    passes_over(crew, run, hear, of, stopped).await
}

/// The same for changes that may be a stranger's, or for one kind of fault alone.
pub async fn passes_over(
    crew: &Crew,
    run: u64,
    hear: &Hear,
    of: engine::Changes<'_>,
    stopped: impl Fn() -> bool,
) -> Result<Review, String> {
    // As a command's output is, before they are cut and marked: a change may bring a key, or take one away.
    let diff = crew.ctx.secrets.hide_in_diff(of.diff);
    let facts = crew.ctx.secrets.hide(of.facts.to_string());
    let rules = crew.ctx.secrets.hide(of.rules.to_string());
    let of = engine::Changes { diff: &diff, facts: &facts, rules: &rules, ..of };
    let ask = |most| {
        hear(Heard::Given { whole: !engine::cut_diff(of.diff, of.room(most)).1 });
        engine::prompt(of, most)
    };
    let mut first = of.focus.parse(&pass(crew, run, hear, of.focus.reviewer(), ask, "Review the changes").await?)?;
    if first.findings.is_empty() || stopped() {
        return Ok(first);
    }
    hear(Heard::Step("Checking each finding again".into()));
    // The findings the checker had no room for are kept as the reviewer said them.
    let given = AtomicUsize::new(0);
    let ask = |most| {
        let (prompt, n) = engine::check_prompt(of, &first, most);
        given.store(n, Ordering::Relaxed);
        prompt
    };
    let checked = pass(crew, run, hear, of.focus.checker(), ask, "Check the findings").await;
    // A checker that could not answer leaves the reviewer's findings as they were.
    let mut checked = match checked.and_then(|s| of.focus.parse(&s)) {
        Ok(r) => r,
        Err(why) => {
            hear(Heard::Unchecked(why));
            return Ok(first);
        }
    };
    engine::keep_attacks(&mut checked, &first);
    checked.findings.extend(first.findings.drain(given.load(Ordering::Relaxed)..));
    engine::settle(&mut checked);
    Ok(checked)
}

/// The crew a review's sub-agent is made from: the session's, with only its tools that read (those sent whole and
/// those listed for it to load) but the backlog, which changes a shared list, in plan mode, asking nobody.
pub fn reviewer(crew: &Crew, words: &str) -> Result<Crew, String> {
    let mut crew = crew.clone();
    let reads = |t: &Arc<dyn Tool>| t.kind() == Kind::Read && t.def().name != ca_tools::backlog::NAME;
    crew.tools.retain(reads);
    crew.deferred.retain(reads);
    if crew.tools.is_empty() {
        return Err("The reviewer has no tool to read the files with.".into());
    }
    crew.system = format!("{}\n\n{words}", crew.system);
    crew.gateway.agent = Some(AGENT.into());
    crew.policy.force(Mode::Plan);
    crew.approver = Arc::new(NoAsking);
    // What it may not read is no question for the person: kept with the session's, a run with nobody there would end
    // as one that waits for their decision.
    crew.refused = Arc::default();
    crew.say = Arc::new(|_| {});
    Ok(crew)
}

/// One pass of the review: a sub-agent of the session's that reads only and never asks. Its last words. `ask` makes
/// its task of how many characters of the changes it may be given.
async fn pass(
    crew: &Crew,
    run: u64,
    hear: &Hear,
    words: &str,
    ask: impl Fn(usize) -> String,
    title: &str,
) -> Result<String, String> {
    let mut crew = reviewer(crew, words)?;
    loop {
        let helper = second_model::helper(&crew, &["review"]);
        let prompt = ask(second_model::reading_room(&crew, &helper, engine::MOST_DIFF));
        let (e, stopped) = match once(crew.clone(), run, hear, prompt, title).await {
            Ok(report) => return Ok(report),
            Err(e) => e,
        };
        // Past a limit in money the session's model may not be asked either, and the other one did answer.
        if stopped || !helper.second || crew.gateway.meter.is_spent().is_some() {
            return Err(e);
        }
        hear(Heard::Step(format!("{} could not review ({e}): {} does.", helper.model, crew.model)));
        crew.gateway.rest(&helper.model);
        crew.gateway.router.set("review", None);
    }
}

/// A pass by one model: its last words, or why it has none and whether it was stopped.
async fn once(mut crew: Crew, run: u64, hear: &Hear, prompt: String, title: &str) -> Result<String, (String, bool)> {
    let end: Arc<Mutex<Option<End>>> = Arc::default();
    let (h, e) = (hear.clone(), end.clone());
    crew.watch = Some(Arc::new(move |ev| match ev {
        SubEvent::Started(b) => h(Heard::Began(b.stop)),
        SubEvent::Step { work: Work::ToolStart { name, subject, .. }, .. } => {
            h(Heard::Step(format!("{name} {subject}").trim().to_string()))
        }
        SubEvent::Step { work: Work::Notice(t), .. } => h(Heard::Step(t)),
        SubEvent::Step { .. } => {}
        SubEvent::Ended { end, .. } => {
            if let Ok(mut g) = e.lock() {
                *g = Some(end);
            }
        }
    }));
    let mut ctx = crew.ctx.clone();
    ctx.call = Some(format!("review-{run}"));
    ctx.owner = ca_tools::Owner::Apart(format!("review {run}"));
    let tool = TaskTool::new(Arc::new(Mutex::new(Some(crew))));
    let o = tool.run(json!({"description": title, "prompt": prompt}), &ctx).await;
    let ended = end.lock().ok().and_then(|mut g| g.take());
    match ended {
        Some(End { status: "done", report, .. }) => Ok(report),
        Some(End { status, error, .. }) => Err((error.unwrap_or(o.text), status == "stopped")),
        None => Err((o.text, false)),
    }
}
