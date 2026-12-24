//! The last good state: when a check passes, a mark is put over the copies this module keeps already, so that what is
//! written after it can be put back as it was at the pass. The marks are this run's and in memory; what a shell command
//! changed is not covered, as for a rewind.

use std::path::PathBuf;

use ca_llm::ToolDef;
use serde_json::{Value, json};

use super::{Changed, Checkpoints, Copy, Restored, Taken, left, reached, stamp_of, take};
use crate::{Context, Kind, Output, Owner, Tool};

/// The checks whose last pass is marked.
const MOST: usize = 8;

/// A check that passed, and each file as it was then, taken as it is first written after.
#[derive(Debug)]
pub(super) struct Mark {
    check: String,
    since: Taken,
    /// The writes since.
    writes: usize,
    /// It failed after it passed: what is put back first.
    failed: bool,
}

/// What was written since a check passed, when it fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Since {
    pub files: Vec<PathBuf>,
    pub writes: usize,
}

fn named(check: &str) -> String {
    check.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn wrote(marks: &mut [Mark], path: &std::path::Path, at: u64, foreign: bool, before: &super::Was) {
    for m in marks {
        take(&mut m.since, path, at, foreign, before);
        m.writes += 1;
    }
}

impl Checkpoints {
    /// This check passed: the files are as they should be now.
    pub fn mark_passing(&self, check: &str) {
        let check = named(check);
        if let Ok(mut g) = self.inner.lock() {
            g.marks.retain(|m| m.check != check);
            g.marks.push(Mark { check, since: Taken::new(), writes: 0, failed: false });
            if g.marks.len() > MOST {
                g.marks.remove(0);
            }
        }
    }

    /// This check failed: what the agent wrote since it passed, when it did pass and something was written.
    pub fn failed_since(&self, check: &str) -> Option<Since> {
        let check = named(check);
        let (files, writes) = {
            let mut g = self.inner.lock().ok()?;
            for m in &mut g.marks {
                m.failed = m.check == check;
            }
            let m = g.marks.iter().find(|m| m.check == check)?;
            (m.since.clone(), m.writes)
        };
        let differs =
            |p: &PathBuf, c: &Copy| stamp_of(&c.was).and_then(|s| super::holds(p, s)).is_none_or(|same| !same);
        let files: Vec<PathBuf> = files.into_iter().filter(|(p, c)| differs(p, c)).map(|(p, _)| p).collect();
        (!files.is_empty()).then_some(Since { files, writes })
    }

    /// Puts what was written since a check passed back as it was then: the check named, else the one that failed last,
    /// else the one that passed last. A file someone else changed meanwhile is left. The change is `owner`'s, so that
    /// a rewind of its turn takes it back too. `None`: no such pass is known.
    pub fn restore_passing(&self, check: Option<&str>, owner: &Owner) -> Option<(String, Restored)> {
        let check = check.map(named).filter(|c| !c.is_empty());
        let (check, files) = {
            let g = self.inner.lock().ok()?;
            let m = match &check {
                Some(c) => g.marks.iter().find(|m| m.check == *c),
                None => g.marks.iter().rev().find(|m| m.failed).or(g.marks.last()),
            }?;
            (m.check.clone(), m.since.keys().cloned().collect::<Vec<_>>())
        };
        // Kept as for any write: the turn's copy, and every other mark's.
        for f in &files {
            self.before_write(f, owner);
        }
        let _order = self.order.lock().ok()?;
        let back = {
            let g = self.inner.lock().ok()?;
            let m = g.marks.iter().find(|m| m.check == check)?;
            reached(std::iter::once(&m.since), None, &g.left)
        };
        let (r, now) = self.go_back(&back, Changed::Keep);
        let stays = r.stays();
        if let Ok(mut g) = self.inner.lock() {
            for (p, was) in &now {
                g.left.insert(p.to_path_buf(), stamp_of(was).unwrap_or_default());
            }
            if let Some(m) = g.marks.iter_mut().find(|m| m.check == check) {
                m.since.retain(|p, _| stays.contains(p));
                (m.writes, m.failed) = (m.since.len(), false);
            }
        }
        for (p, was) in &now {
            self.save(&[left(p, was)]);
        }
        Some((check, r))
    }
}

/// The `restore_passing` tool.
pub struct RestorePassing;

#[async_trait::async_trait]
impl Tool for RestorePassing {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "restore_passing".into(),
            description: "Puts the files you wrote since a check last passed back as they were then. Files someone else changed are left; what commands changed is not covered.".into(),
            parameters: json!({"type": "object", "properties": {
                "check": {"type": "string", "description": "The command that passed; leave out for the one that failed last."}
            }}),
        }
    }

    fn kind(&self) -> Kind {
        Kind::Edit
    }

    fn subject(&self, args: &Value) -> String {
        match args["check"].as_str().map(str::trim).filter(|c| !c.is_empty()) {
            Some(c) => format!("the files as when {c} passed"),
            None => "the files as at the last passing check".into(),
        }
    }

    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let named = args["check"].as_str();
        let Some((check, r)) = ctx.checkpoints.restore_passing(named, &ctx.owner) else {
            return Output::error(match named.map(str::trim).filter(|c| !c.is_empty()) {
                Some(c) => format!("There is no state to put back: `{c}` has not passed in this run."),
                None => "There is no state to put back: no check has passed in this run.".to_string(),
            });
        };
        let list = |v: &[PathBuf]| v.iter().map(|p| ctx.workspace.display(p)).collect::<Vec<_>>().join(", ");
        let mut said = Vec::new();
        if !r.put_back.is_empty() {
            said.push(format!("Put back as when `{check}` passed: {}.", list(&r.put_back)));
        }
        if !r.removed.is_empty() {
            said.push(format!("Taken away, made since `{check}` passed: {}.", list(&r.removed)));
        }
        if !r.kept.is_empty() {
            said.push(format!("Left as now, changed by someone else meanwhile: {}.", list(&r.kept)));
        }
        for (p, why) in &r.failed {
            said.push(format!("Not put back: {} ({why}).", ctx.workspace.display(p)));
        }
        if said.is_empty() {
            said.push(format!("Nothing you wrote differs from when `{check}` passed."));
        } else {
            said.push("What commands changed is not put back. Read a file again before you change it.".into());
        }
        let mut o = Output::ok(said.join("\n"));
        o.is_error = r.put_back.is_empty() && r.removed.is_empty() && !r.failed.is_empty();
        o.wrote = r.put_back.into_iter().chain(r.removed).collect();
        o
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(ctx: &Context, name: &str, text: &str) -> PathBuf {
        let p = ctx.workspace.root().join(name);
        ctx.checkpoints.before_write(&p, &ctx.owner);
        std::fs::write(&p, text).expect("write");
        ctx.checkpoints.wrote(&p);
        p
    }

    fn turn() -> (tempfile::TempDir, Context) {
        let (d, mut ctx) = crate::testing::context();
        ctx.owner = Owner::Session(Some(1));
        ctx.checkpoints.begin(1);
        (d, ctx)
    }

    fn read(p: &std::path::Path) -> Option<String> {
        std::fs::read_to_string(p).ok()
    }

    #[tokio::test]
    async fn what_was_written_since_the_pass_goes_back_and_what_the_person_changed_stays() {
        let (_d, ctx) = turn();
        let (a, b) = (write(&ctx, "a.py", "good"), write(&ctx, "b.py", "good"));
        ctx.checkpoints.mark_passing("pytest  -q");
        write(&ctx, "a.py", "worse");
        write(&ctx, "a.py", "bad");
        write(&ctx, "b.py", "bad");
        let c = write(&ctx, "c.py", "new");
        let s = ctx.checkpoints.failed_since("pytest -q").expect("it passed");
        assert_eq!((s.files, s.writes), (vec![a.clone(), b.clone(), c.clone()], 4));
        assert_eq!(ctx.checkpoints.failed_since("pytest other"), None);
        std::fs::write(&b, "the person's").expect("write");
        let o = RestorePassing.run(json!({"check": "pytest -q"}), &ctx).await;
        assert!(!o.is_error, "{}", o.text);
        assert_eq!((read(&a).as_deref(), read(&b).as_deref(), read(&c)), (Some("good"), Some("the person's"), None));
        assert!(
            o.text.contains("Put back as when `pytest -q` passed: a.py.")
                && o.text.contains("someone else meanwhile: b.py."),
            "{}",
            o.text
        );
        assert_eq!(o.wrote.len(), 2);
        let o = RestorePassing.run(json!({}), &ctx).await;
        assert!(o.text.contains("someone else meanwhile: b.py"), "asked again it is left again: {}", o.text);
        // The turn's own copies are as they were: a rewind takes it all back.
        ctx.checkpoints.rewind(1);
        assert_eq!((read(&a), read(&c)), (None, None));
        assert!(RestorePassing.run(json!({}), &ctx).await.is_error, "a rewind ends the marks");
    }

    #[tokio::test]
    async fn the_change_back_is_the_turns_own_and_another_mark_still_holds() {
        let (_d, mut ctx) = turn();
        let a = write(&ctx, "a.py", "one");
        ctx.checkpoints.mark_passing("one");
        write(&ctx, "a.py", "two");
        ctx.checkpoints.mark_passing("two");
        ctx.owner = Owner::Session(Some(2));
        ctx.checkpoints.begin(2);
        RestorePassing.run(json!({"check": "one"}), &ctx).await;
        assert_eq!(read(&a).as_deref(), Some("one"));
        RestorePassing.run(json!({"check": "two"}), &ctx).await;
        assert_eq!(read(&a).as_deref(), Some("two"));
        RestorePassing.run(json!({"check": "one"}), &ctx).await;
        ctx.checkpoints.rewind(2);
        assert_eq!(read(&a).as_deref(), Some("two"), "as before the second question");
    }

    #[tokio::test]
    async fn with_no_pass_it_says_so_and_with_nothing_written_too() {
        let (_d, ctx) = turn();
        write(&ctx, "a.py", "x");
        let o = RestorePassing.run(json!({}), &ctx).await;
        assert!(o.is_error && o.text.contains("no check has passed"), "{}", o.text);
        ctx.checkpoints.mark_passing("make test");
        assert_eq!(ctx.checkpoints.failed_since("make test"), None);
        let o = RestorePassing.run(json!({}), &ctx).await;
        assert!(o.text.starts_with("Nothing you wrote differs"), "{}", o.text);
        let o = RestorePassing.run(json!({"check": "make x"}), &ctx).await;
        assert!(o.is_error && o.text.contains("`make x` has not passed"), "{}", o.text);
    }

    #[test]
    fn its_definition_is_small() {
        let n = serde_json::to_string(&RestorePassing.def()).expect("json").len();
        assert!(n <= 500, "{n} bytes");
    }
}
