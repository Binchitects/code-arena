//! `/best N TASK`: the same task tried up to N times, one try after another, each by an agent of its own in a git
//! worktree that begins with the same files. The tries stop at the first one that passes the project's check, unless
//! all are asked for. They are ranked by the check, then (where that does not tell them apart) by what the reviewer
//! finds in them, then by which changed less. The person picks one or none; the one picked is put into the folder whole
//! or not at all, and the others are thrown away.
//!
//! Only the person starts it: no tool of the model's does.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ca_llm::Tally;
use ca_llm::money::Spent;
use ca_tools::Owner;

use crate::policy::Mode;
use crate::reviewer::{self, Hear};
use crate::task::{Crew, Steps, Stop};
use crate::worktree::apart::{Apart, Back, CHECK_TIME, Changed, Ran, may_run, tail};

pub const FEWEST: usize = 2;
pub const MOST: usize = 4;

/// How it is asked for.
pub const HOW: &str = "/best N [--all] [--take-best] [--max-cost N] TASK: N tries (2 to 4) at the task, one after another, each in a copy of the folder; it stops at the first that passes the project's check, or makes all of them with --all. You pick one, or none; --take-best puts the best in without a question when it did not fail the check.";

/// What the person asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub tries: usize,
    /// All of them are made, though an earlier one passes the check.
    pub all: bool,
    pub task: String,
    /// What people outside wrote that goes with the task (an issue, a script's data), marked as theirs.
    pub given: Option<String>,
}

impl Asked {
    pub fn new(tries: usize, all: bool, task: &str) -> Result<Asked, String> {
        let task = task.trim();
        if !(FEWEST..=MOST).contains(&tries) || task.is_empty() {
            return Err(HOW.into());
        }
        Ok(Asked { tries, all, task: task.to_string(), given: None })
    }

    /// What it may take, said before it starts.
    pub fn takes(&self) -> String {
        let n = self.tries;
        let ends = match self.all {
            true => "All of them are made (--all).".to_string(),
            false => "It stops at the first that passes the check.".to_string(),
        };
        format!(
            "{n} tries, one after another: this may take {n} times the tokens and the time of doing it once, and more where a review has to tell them apart. {ends} A try sees the task and the folder, not this conversation."
        )
    }
}

/// What the project's check said of a try.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// It was not run (the round says why).
    NotRun,
    Passed,
    /// The end of what it said.
    Failed(String),
}

/// One try as it ended.
pub struct Try {
    pub number: usize,
    pub check: Check,
    pub changed: Vec<Changed>,
    /// Lines added and taken away.
    pub lines: (usize, usize),
    pub used: Tally,
    pub took: Duration,
    /// What it cost, where prices say so.
    pub cost: Spent,
    /// Errors, warnings and remarks of the reviewer's, when it was asked.
    pub found: Option<(usize, usize, usize)>,
    /// Its last words.
    pub said: String,
    /// What went wrong in it.
    pub trouble: Option<String>,
    apart: Apart,
}

impl Try {
    /// Where it can be looked at while the person picks.
    pub fn place(&self) -> &std::path::Path {
        self.apart.top()
    }

    fn score(&self) -> Score {
        let class = match (&self.check, self.changed.is_empty()) {
            (_, true) => 3,
            (Check::Passed, _) => 0,
            (Check::NotRun, _) => 1,
            (Check::Failed(_), _) => 2,
        };
        Score { class, found: self.found, size: self.lines.0 + self.lines.1, number: self.number }
    }
}

/// What a try is ranked by, the best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Score {
    class: u8,
    found: Option<(usize, usize, usize)>,
    size: usize,
    number: usize,
}

/// All that came of it.
pub struct Round {
    /// The best first.
    pub tries: Vec<Try>,
    /// The check's command, or why no check told the tries apart.
    pub check: Result<String, String>,
    /// Fewer tries were made than asked for, though none passed: why.
    pub short: Option<String>,
    /// What else the person should know of the ranking.
    pub notes: Vec<String>,
    /// What the reviews took; where the person stopped it, what all of it did.
    pub reviews: Tally,
    /// The person stopped it: no try is left.
    pub stopped: bool,
}

/// Lines a change adds and takes away.
fn lines(changed: &[Changed]) -> (usize, usize) {
    let mut n = (0, 0);
    for c in changed {
        let Some(d) = diff_of(c) else { continue };
        for l in d.lines().skip_while(|l| !l.starts_with("@@")) {
            match l.as_bytes().first() {
                Some(b'+') => n.0 += 1,
                Some(b'-') => n.1 += 1,
                _ => {}
            }
        }
    }
    n
}

fn diff_of(c: &Changed) -> Option<String> {
    ca_tools::turn_diff::of(&crate::worktree::shown(&c.path), c.before.as_deref(), c.after.as_deref())
}

/// The change as the reviewer is given it: without the files that may hold secrets.
fn diff(crew: &Crew, changed: &[Changed]) -> String {
    let may = |c: &&Changed| {
        let path = crate::worktree::shown(&c.path);
        !ca_tools::text::holds_secrets(&path) && !crew.policy.secret_read("read_file", &path)
    };
    changed.iter().filter(may).filter_map(diff_of).collect()
}

fn spent_since(now: Spent, before: &Spent) -> Spent {
    Spent {
        money: now.money.less(before.money),
        priced: now.priced.saturating_sub(before.priced),
        unpriced: now.unpriced.difference(&before.unpriced).cloned().collect(),
        ..now
    }
}

/// Why no try could be made here, before anything is said of them or done for them.
pub async fn ready(crew: &Crew) -> Result<(), String> {
    if crew.policy.mode() == Mode::Plan {
        return Err("Plan mode changes nothing, so no try is made: /mode ask first.".into());
    }
    ca_tools::commits::has_commit(crew.ctx.workspace.root())
        .await
        .map_err(|why| format!("/best works in git worktrees, and there is none: {why}."))
}

/// Makes the tries and ranks them. `tell` says to the person how it goes.
pub async fn run(
    crew: &Crew,
    asked: &Asked,
    stop: &Arc<Stop>,
    tell: &(dyn Fn(String) + Send + Sync),
) -> Result<Round, String> {
    ready(crew).await?;
    // It is the person's own turn, tried several times: not a helper's work.
    let crew = &crew.clone().without_team();
    // Asked before the first try, so that the person need not wait for one to answer.
    let check = match crate::verify::whole_check(&crew.ctx) {
        None => Err("this project has no check command that is known".to_string()),
        Some(c) => tokio::select! {
            biased;
            () = stop.wait() => Err("it was stopped".into()),
            may = may_run(crew, &c) => may.map(|()| c.clone()).map_err(|why| format!("`{c}` was not run: {why}")),
        },
    };
    if let Err(why) = &check
        && !stop.asked()
    {
        tell(format!(
            "No check tells the tries apart ({why}). They are ranked by the review and by size alone, and all are made."
        ));
    }
    let mut round =
        Round { tries: vec![], check, short: None, notes: vec![], reviews: Tally::default(), stopped: false };
    let mut start = None;
    for number in 1..=asked.tries {
        if stop.asked() {
            return Ok(round.stop().await);
        }
        if let Some(why) = crew.gateway.meter.is_spent() {
            round.short = Some(why);
            break;
        }
        tell(format!("Try {number} of {} begins.", asked.tries));
        let what =
            format!("try {number} of {} of /best: {}", asked.tries, asked.task.lines().next().unwrap_or_default());
        let apart = match Apart::make(crew, &what, start.clone(), stop).await {
            Ok(a) => a.passing(),
            Err(_) if stop.asked() => return Ok(round.stop().await),
            // The first says it for all: nothing can be tried without a worktree.
            Err(why) if number == 1 => return Err(format!("/best works in git worktrees, and there is none: {why}.")),
            Err(why) => {
                round.short = Some(format!("no worktree could be made for it: {why}"));
                break;
            }
        };
        start.get_or_insert_with(|| apart.start());
        let t = match one(crew, asked, number, apart, round.check.as_deref().ok(), stop, tell).await? {
            Ok(t) => t,
            Err(used) => {
                round.reviews.usage.add(used.usage);
                return Ok(round.stop().await);
            }
        };
        let passed = t.check == Check::Passed && !t.changed.is_empty();
        tell(format!("Try {number}: {}.", t.outcome()));
        round.tries.push(t);
        if passed && !asked.all {
            break;
        }
    }
    if !round.judge(crew, asked, stop, tell).await {
        return Ok(round.stop().await);
    }
    round.tries.sort_by_key(Try::score);
    Ok(round)
}

/// One try to its end; what it had used when the person stopped it.
async fn one(
    crew: &Crew,
    asked: &Asked,
    number: usize,
    apart: Apart,
    check: Option<&str>,
    stop: &Arc<Stop>,
    tell: &(dyn Fn(String) + Send + Sync),
) -> Result<Result<Try, Tally>, String> {
    let (began, before) = (Instant::now(), crew.gateway.meter.total());
    let tests = check.map(|c| format!(" (the project's check is `{c}`)")).unwrap_or_default();
    let more = format!(
        "# One of several tries\n\nThe person asked for {} separate tries at one task and picks one of them. This is try {number}. You see neither the conversation before it nor the other tries. Do the whole task by yourself, change only what it needs, and test it{tests}. Change nothing outside this folder, on this machine or elsewhere: that could not be taken back when another try is picked. End with two or three sentences on what you changed and why.",
        asked.tries
    );
    let mut agent = apart.agent(&format!("best-{number}"), &more)?;
    let tally: Arc<Mutex<Tally>> = Arc::default();
    let used = || tally.lock().map(|t| *t).unwrap_or_default();
    agent.gateway.tally = Some(tally.clone());
    // The task is as the person typed it: the files they name with `@` go with it.
    agent.persons_words = true;
    let mut events = Steps::new(&format!("try {number}"), crew.say.clone(), None);
    let mut task = apart.paths_in(&asked.task);
    if let Some(given) = &asked.given {
        // It is no word of theirs: no file it names goes with it, and what follows it is held to as after any such text.
        agent.policy.outside_text();
        agent.persons_part = Some(task.clone());
        task.push_str(given);
    }
    let ended = tokio::select! {
        biased;
        () = stop.wait() => None,
        r = agent.turn(&task, &mut events) => Some(r),
    };
    let Some(ended) = ended else {
        drop(agent);
        apart.discard().await;
        return Ok(Err(used()));
    };
    let mut refused = std::mem::take(&mut agent.refused);
    let (said, mut trouble) = match ended {
        Ok(o) => {
            refused.extend(o.refused);
            (o.answer.trim().to_string(), o.cost_limit.or(o.unfinished))
        }
        Err(e) => (String::new(), Some(e.to_string())),
    };
    refused.dedup();
    if let (None, Some(r)) = (&trouble, refused.first()) {
        let more = if refused.len() > 1 { format!(" and {} more", refused.len() - 1) } else { String::new() };
        trouble = Some(format!("not run, since nobody could be asked: {} {}{more}", r.tool, r.subject));
    }
    let said = said.replace(&*apart.top().to_string_lossy(), &crew.ctx.workspace.root().to_string_lossy());
    let changed = apart.changed(None)?;
    let mut result = Check::NotRun;
    if let Some(c) = check.filter(|_| !changed.is_empty()) {
        tell(format!("Try {number}: running `{c}`."));
        // What the check itself writes (a cache, a snapshot) is not the try's change.
        let mark = apart.mark()?;
        result = match apart.run(c, CHECK_TIME, true, stop).await {
            Ran::Passed(_) => Check::Passed,
            Ran::Failed(text) => Check::Failed(tail(&text, 1500).trim().to_string()),
            Ran::Stopped => {
                apart.discard().await;
                return Ok(Err(used()));
            }
        };
        apart.back_to(&mark)?;
    }
    Ok(Ok(Try {
        number,
        check: result,
        lines: lines(&changed),
        changed,
        used: used(),
        took: began.elapsed(),
        cost: spent_since(crew.gateway.meter.total(), &before),
        found: None,
        said,
        trouble,
        apart: apart.rest(),
    }))
}

impl Try {
    /// Its check in words.
    pub fn outcome(&self) -> &'static str {
        match (&self.check, self.changed.is_empty()) {
            (_, true) => "changed nothing",
            (Check::Passed, _) => "check passed",
            (Check::Failed(_), _) => "check failed",
            (Check::NotRun, _) => "not checked",
        }
    }
}

impl Round {
    /// Every try thrown away.
    async fn stop(mut self) -> Round {
        for t in self.tries.drain(..) {
            self.reviews.usage.add(t.used.usage);
            t.apart.discard().await;
        }
        self.stopped = true;
        self
    }

    /// Has the reviewer read the tries the check does not tell apart, where those are the best there are. False: the
    /// person stopped it.
    async fn judge(
        &mut self,
        crew: &Crew,
        asked: &Asked,
        stop: &Arc<Stop>,
        tell: &(dyn Fn(String) + Send + Sync),
    ) -> bool {
        let Some(best) = self.tries.iter().map(|t| t.score().class).min().filter(|c| *c < 3) else { return true };
        let tied: Vec<usize> = (0..self.tries.len()).filter(|i| self.tries[*i].score().class == best).collect();
        let same = tied.windows(2).all(|w| self.tries[w[0]].changed == self.tries[w[1]].changed);
        if tied.len() < 2 || same {
            return true;
        }
        let by_size = |why: &str| format!("The review did not tell the tries apart ({why}): they are ranked by size.");
        if let Some(why) = crew.gateway.meter.is_spent() {
            self.notes.push(by_size(&why));
            return true;
        }
        tell(format!("The check does not tell {} tries apart: each is reviewed.", tied.len()));
        // Apart from the numbers of the other reviews of this process.
        static NUMBER: AtomicU64 = AtomicU64::new(1 << 33);
        let tally: Arc<Mutex<Tally>> = Arc::default();
        let hear: Hear = Arc::new(|_| {});
        let scope = format!(
            "one try at this task, made by a coding agent:\n{}",
            asked.task.chars().take(4000).collect::<String>()
        );
        let mut found = Vec::new();
        let mut failed = None;
        for i in &tied {
            let t = &self.tries[*i];
            let mut reader = t.apart.inside().clone();
            reader.gateway.tally = Some(tally.clone());
            let changes = diff(&reader, &t.changed);
            if changes.is_empty() {
                failed = Some("a try changed only files that are not shown to a reviewer".to_string());
                break;
            }
            let run = NUMBER.fetch_add(1, Ordering::Relaxed);
            let reading = reviewer::passes(&reader, run, &hear, &scope, &changes, || stop.asked());
            let r = tokio::select! {
                biased;
                () = stop.wait() => {
                    self.reviews = tally.lock().map(|t| *t).unwrap_or_default();
                    return false;
                }
                r = tokio::time::timeout(crate::review::LIMIT, reading) => r,
            };
            match r.unwrap_or_else(|_| Err("it took too long".into())) {
                Ok(review) => {
                    let n = |rank| review.findings.iter().filter(|f| crate::review::rank(&f.severity) == rank).count();
                    found.push((*i, (n(0), n(1), n(2))));
                }
                Err(why) => {
                    failed = Some(why);
                    break;
                }
            }
        }
        self.reviews = tally.lock().map(|t| *t).unwrap_or_default();
        match failed {
            // One reviewed and another not would be no comparison.
            Some(why) => self.notes.push(by_size(why.lines().next().unwrap_or_default())),
            None => found.into_iter().for_each(|(i, f)| self.tries[i].found = Some(f)),
        }
        true
    }

    /// The try the person picked is put into the folder, as `owner`'s for `/rewind`; the others go. None: all go.
    pub async fn take(self, number: Option<usize>, owner: &Owner, stop: &Stop) -> Option<Back> {
        let mut back = None;
        for t in self.tries {
            if Some(t.number) == number {
                back = Some(t.apart.put_back(owner, stop).await);
            } else {
                t.apart.discard().await;
            }
        }
        back
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_to_four_tries_of_a_task() {
        let a = Asked::new(3, false, " fix it ").expect("asked");
        assert_eq!(a.task, "fix it");
        assert!(a.takes().contains("3 times the tokens and the time"));
        for (n, task) in [(1, "x"), (5, "x"), (2, " ")] {
            assert_eq!(Asked::new(n, false, task), Err(HOW.to_string()));
        }
    }

    #[test]
    fn a_pass_comes_first_then_the_review_then_the_smaller_change() {
        let s = |number, class, found, size| Score { number, class, found, size };
        let mut all = [
            s(1, 2, None, 1),
            s(2, 0, Some((1, 0, 0)), 5),
            s(3, 0, Some((0, 4, 0)), 90),
            s(4, 0, Some((0, 4, 0)), 80),
            s(5, 3, None, 0),
        ];
        all.sort();
        assert_eq!(all.iter().map(|s| s.number).collect::<Vec<_>>(), [4, 3, 2, 1, 5]);
    }

    #[test]
    fn lines_are_counted_without_the_heads() {
        let c = Changed {
            path: "a.txt".into(),
            before: Some(b"1\n2\n3\n".to_vec()),
            after: Some(b"1\ntwo\n3\n4\n".to_vec()),
        };
        assert_eq!(lines(&[c]), (2, 1));
    }
}
