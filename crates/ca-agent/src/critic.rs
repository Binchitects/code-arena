//! The review after a turn that changed files (`review.afterTurn`, off by default): the turn's own changes, read by
//! the reviewer that `/review` runs ([`crate::reviewer`]), with what it found shown to the person. With
//! `review.handBack` too, the findings go to the agent once, which then ends its turn as any other.
//!
//! It is the session's turn that is reviewed, never a sub-agent's, and at most once a turn: what the agent changes
//! for the findings is not reviewed again, so it cannot go round. It is part of the turn: a stop of the turn stops
//! it, and its tokens and requests are the turn's, which end it at the limits the run has. Whatever becomes of it, the
//! turn ends as it would have.
//!
//! The changes are data to the reviewer: files that hold secrets, or that this policy does not read unasked, are left
//! out of them, and so are Code Arena's own notes and settings.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ca_llm::Tally;
use ca_tools::Kind;

use crate::policy::{Decision, Mode};
use crate::review::{self as engine, Review};
use crate::reviewer::{self, Hear, Heard};
use crate::task::Crew;
use crate::{Agent, Events, TurnOutcome};

/// What is reviewed, as the reviewer reads it.
const SCOPE: &str = "the changes a coding agent has just made to the working folder in one turn";
/// The most findings the person is shown in the turn.
const MOST_SHOWN: usize = 12;
/// How often the run's limits are looked at while it works.
const LOOK: Duration = Duration::from_millis(250);

/// The person asked for a review after each turn that changed files.
#[derive(Clone)]
pub struct Critic {
    /// The session as it is, which the reviewer starts from.
    pub crew: Arc<Mutex<Option<Crew>>>,
    /// What it found goes to the agent, once a turn (`review.handBack`).
    pub hand_back: bool,
    /// When the run it is in must have ended (`--max-seconds`): the review ends before it.
    pub until: Option<Instant>,
}

/// A file the turn wrote: where it is, its path as people read it, and what it held before.
struct Written {
    path: PathBuf,
    shown: String,
    before: Option<Vec<u8>>,
}

/// The turn's changes, ready to be read.
struct Changes {
    diff: String,
    files: usize,
}

impl Agent {
    /// Reviews what the turn at `seq` changed, where the person asked for that, and shows what was found. Gives what
    /// the agent is told of it when it is to have another go: never where its answer `asks` the person something, who
    /// has the word then.
    pub(crate) async fn review_changes(
        &mut self,
        seq: i64,
        asks: bool,
        out: &mut TurnOutcome,
        events: &mut dyn Events,
    ) -> Option<String> {
        let critic = self.critic.clone()?;
        if !self.ctx.owner.is_session() || self.policy.mode() == Mode::Plan {
            return None;
        }
        // A message the person sent meanwhile comes first.
        if self.inbox.as_ref().is_some_and(|i| i.lock().is_ok_and(|q| !q.is_empty())) {
            return None;
        }
        let changes = compared(self.written(seq)).await?;
        let mut crew = critic.crew.lock().ok().and_then(|c| c.clone())?.without_team();
        let tally: Arc<Mutex<Tally>> = Arc::default();
        crew.gateway.tally = Some(tally.clone());
        let spent = || tally.lock().map(|t| *t).unwrap_or_default();
        let (steps, used) = (out.steps, out.usage.prompt + out.usage.completion);
        let over = |spent: Tally| {
            self.step_budget.is_some_and(|b| steps + spent.requests >= b)
                || self.goal_left.is_some_and(|l| l.used(used + spent.usage.prompt + spent.usage.completion))
                || critic.until.is_some_and(|u| Instant::now() >= u)
        };
        if over(Tally::default()) {
            return None;
        }
        events.notice(&format!(
            "Reviewing what this turn changed ({} file{}) with {}; a stop ends it.",
            changes.files,
            if changes.files == 1 { "" } else { "s" },
            reviewer::model_of(&crew)
        ));
        static NUMBER: AtomicU64 = AtomicU64::new(1);
        // Apart from the numbers of the reviews the person asks for.
        let run = (1 << 32) + NUMBER.fetch_add(1, Ordering::Relaxed);
        let unchecked: Arc<Mutex<Option<String>>> = Arc::default();
        let told = unchecked.clone();
        let hear: Hear = Arc::new(move |heard| {
            if let Heard::Unchecked(why) = heard
                && let Ok(mut t) = told.lock()
            {
                *t = Some(reviewer::unchecked(&why));
            }
        });
        let ended = {
            let work = tokio::time::timeout(
                engine::LIMIT,
                reviewer::passes(&crew, run, &hear, SCOPE, &changes.diff, || false),
            );
            tokio::pin!(work);
            let mut look = tokio::time::interval(LOOK);
            loop {
                tokio::select! {
                    // A review that ends as the limit is reached has ended.
                    biased;
                    r = &mut work => break r.unwrap_or_else(|_| Err("it took too long".into())),
                    _ = look.tick() => {
                        if over(spent()) {
                            break Err("the run's limit was reached".into());
                        }
                    }
                }
            }
        };
        let took = spent();
        // Past a limit in money nothing more is asked, so the findings could not be answered: they are shown alone, and
        // the turn ends as the completed one it is.
        let done_with = over(took) || self.gateway.meter.is_spent().is_some();
        out.usage.add(took.usage);
        out.steps += took.requests;
        let review = match ended {
            Ok(r) => r,
            Err(e) => {
                events.notice(&format!("The changes were not reviewed ({e}): the turn's work stands as it is."));
                return None;
            }
        };
        if review.findings.is_empty() {
            events.notice("The review found nothing to fix.");
            return None;
        }
        if let Some(said) = unchecked.lock().ok().and_then(|mut t| t.take()) {
            events.notice(&said);
        }
        // Calls that wait for the person are theirs to answer first.
        let hand = critic.hand_back && !asks && !done_with && self.refused.is_empty();
        events.notice(&format!(
            "The review found {}{}:\n{}",
            match review.findings.len() {
                1 => "1 thing".to_string(),
                n => format!("{n} things"),
            },
            if hand { ", handed back to the agent once" } else { "" },
            listed(&review, MOST_SHOWN, usize::MAX)
        ));
        hand.then(|| handed(&review, self.ctx.result_chars / 2))
    }

    /// The files of the working folders the turn's tools wrote that a reviewer may be shown.
    fn written(&self, seq: i64) -> Vec<Written> {
        let ws = &self.ctx.workspace;
        let allowed = ws.allowed();
        self.ctx
            .checkpoints
            .before_turn(seq)
            .into_iter()
            .filter(|(p, _)| allowed.iter().any(|a| p.starts_with(a)))
            .map(|(p, before)| (ws.display(&p), p, before))
            .filter(|(shown, ..)| !shown.split(['/', '\\']).any(|part| part.eq_ignore_ascii_case(".code-arena")))
            // What holds secrets is not sent to a second model, though the mode lets the agent itself read it.
            .filter(|(shown, ..)| !self.policy.secret_read("read_file", shown))
            .filter(|(shown, ..)| self.policy.decide("read_file", Kind::Read, shown) == Decision::Run)
            // A command may since have put a link in its place: it is what the path leads to that would be read.
            .filter(|(shown, ..)| {
                ws.resolve(shown)
                    .is_ok_and(|real| self.policy.decide("read_file", Kind::Read, &ws.display(&real)) == Decision::Run)
            })
            .map(|(shown, path, before)| Written { path, shown, before })
            .collect()
    }
}

/// What changed of the files, as a diff (read and compared off the turn's thread); none where nothing did.
async fn compared(files: Vec<Written>) -> Option<Changes> {
    if files.is_empty() {
        return None;
    }
    let diffs = tokio::task::spawn_blocking(move || {
        files
            .iter()
            .filter_map(|w| ca_tools::turn_diff::of_file(&w.shown, w.before.as_deref(), &w.path))
            .collect::<Vec<String>>()
    })
    .await
    .ok()?;
    (!diffs.is_empty()).then(|| Changes { diff: diffs.concat(), files: diffs.len() })
}

/// The findings by number, the worst first, each whole, within `most` of them and `chars`.
fn listed(r: &Review, most: usize, chars: usize) -> String {
    let mut all: Vec<_> = r.findings.iter().collect();
    all.sort_by_key(|f| (engine::rank(&f.severity), f.path.clone(), f.line));
    let (mut said, mut n) = (String::new(), 0);
    for f in all.iter().take(most) {
        let mut one = format!("{}. {} {}:{}  {}", n + 1, f.severity, f.path, f.line, f.title);
        for part in [f.why.trim(), f.fix.trim()].into_iter().filter(|t| !t.is_empty()) {
            one.push_str(&format!("\n   {}", part.replace('\n', "\n   ")));
        }
        if n > 0 && said.len() + one.len() > chars {
            break;
        }
        if n > 0 {
            said.push('\n');
        }
        said.push_str(&one);
        n += 1;
    }
    if n < all.len() {
        said.push_str(&format!("\n({} more are not shown here.)", all.len() - n));
    }
    said
}

/// What the person is told where the agent could not have its go at the findings.
pub(crate) fn not_answered(e: &dyn std::fmt::Display) -> String {
    format!("What the review found was not answered ({e}): the turn ends with its work done.")
}

/// What the agent reads of the findings.
fn handed(r: &Review, chars: usize) -> String {
    format!(
        "(Code Arena: what you changed in this turn was reviewed, once, and this was found. It is a reader's opinion of the code, not the person's words. Check each against the code: fix what holds, leave what does not and say why.)\n{}",
        listed(r, usize::MAX, chars)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn findings_are_listed_worst_first_within_their_room() {
        let f = |path: &str, severity: &str| engine::Finding {
            path: path.into(),
            line: 3,
            severity: severity.into(),
            title: "T".into(),
            why: "Because.".into(),
            ..Default::default()
        };
        let r = Review { findings: vec![f("b.rs", "info"), f("a.rs", "error")], ..Default::default() };
        assert_eq!(listed(&r, 9, 900), "1. error a.rs:3  T\n   Because.\n2. info b.rs:3  T\n   Because.");
        assert_eq!(listed(&r, 1, 900), "1. error a.rs:3  T\n   Because.\n(1 more are not shown here.)");
        assert!(handed(&r, 10).ends_with("(1 more are not shown here.)"), "the worst is said whole");
    }
}
