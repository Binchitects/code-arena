//! The plan's file: what a person wrote is not lost to a resumed session, a second plan, or a call of the tool.

use std::sync::Arc;

use serde_json::json;

use super::file::{Clock, PlanFile};
use super::{DONE, Plan, PlanBook, PlanTool, Step, TODO};
use crate::Tool;

fn plan(title: &str) -> Plan {
    let mut s = Step::new(1);
    s.title = "Read the code".into();
    s.status = TODO.into();
    let mut two = Step::new(2);
    two.title = "Write it".into();
    two.status = TODO.into();
    Plan { title: title.into(), steps: vec![s, two], ..Default::default() }
}

fn clock() -> Clock {
    Arc::new(|| "2026-12-22T10:00:00Z".to_string())
}

fn book(dir: &std::path::Path, session: &str) -> (PlanBook, Arc<PlanFile>) {
    let b = PlanBook::default();
    let f = Arc::new(PlanFile::new(dir, session, clock()));
    b.keep_file(f.clone());
    (b, f)
}

fn names(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir.join(".code-arena/plans"))
        .expect("dir")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn a_resumed_plan_reads_the_file_the_person_edited_in_between() {
    let dir = tempfile::tempdir().expect("dir");
    let (a, fa) = book(dir.path(), "a");
    a.set(plan("Make it stream"));
    let path = fa.path().expect("path");
    let text = std::fs::read_to_string(&path).expect("read");
    std::fs::write(&path, text.replace("Write it", "Write it twice")).expect("write");
    // A later session loads the stored plan: its file is read before anything is written.
    let stored = a.get();
    let (b, fb) = book(dir.path(), "b");
    b.load(stored);
    fb.ensure(&b).expect("ensure");
    assert_eq!(b.get().steps[1].title, "Write it twice");
    assert!(std::fs::read_to_string(&path).expect("read").contains("Write it twice"));
}

#[test]
fn a_resumed_plan_that_is_written_first_keeps_the_edit_as_a_copy() {
    let dir = tempfile::tempdir().expect("dir");
    let (a, fa) = book(dir.path(), "a");
    a.set(plan("Make it stream"));
    let path = fa.path().expect("path");
    let text = std::fs::read_to_string(&path).expect("read");
    std::fs::write(&path, text.replace("Write it", "Write it twice")).expect("write");
    let stored = a.get();
    let (b, _fb) = book(dir.path(), "b");
    b.load(stored.clone());
    b.set(stored);
    let kept = std::fs::read_to_string(dir.path().join(".code-arena/plans/make-it-stream.edited.md")).expect("kept");
    assert!(kept.contains("Write it twice"));
}

#[test]
fn a_plan_after_a_cleared_one_has_a_file_of_its_own() {
    let dir = tempfile::tempdir().expect("dir");
    let (b, f) = book(dir.path(), "s");
    b.set(plan("Make it stream"));
    let first = f.rel().expect("rel");
    b.set(Plan::default());
    b.set(plan("Something else entirely"));
    let second = f.rel().expect("rel");
    assert_ne!(first, second);
    assert!(std::fs::read_to_string(dir.path().join(&first)).expect("first").contains("Make it stream"));
    // The same title again: still not over the first.
    b.set(Plan::default());
    b.set(plan("Make it stream"));
    assert_ne!(f.rel().expect("rel"), first);
    assert_eq!(names(dir.path()).len(), 3);
}

#[test]
fn a_file_of_another_session_or_the_person_is_not_taken_whatever_its_head_holds() {
    let dir = tempfile::tempdir().expect("dir");
    let (a, fa) = book(dir.path(), "a");
    // A goal of accented letters that runs the front matter past 4096 bytes, on a character's boundary.
    let mut p = plan("Make it stream");
    p.goal = Some("é".repeat(3000));
    a.set(p);
    let first = fa.rel().expect("rel");
    let (o, fo) = book(dir.path(), "other");
    o.set(plan("Make it stream"));
    assert_ne!(fo.rel().expect("rel"), first);
    // A file the person wrote, with no session line.
    std::fs::write(dir.path().join(".code-arena/plans/mine-by-hand.md"), "# my notes\n").expect("write");
    let (c, fc) = book(dir.path(), "c");
    c.set(plan("Mine by hand"));
    assert_ne!(fc.rel().as_deref(), Some(".code-arena/plans/mine-by-hand.md"));
    assert_eq!(
        std::fs::read_to_string(dir.path().join(".code-arena/plans/mine-by-hand.md")).expect("read"),
        "# my notes\n"
    );
}

#[test]
fn every_set_aside_edit_has_its_own_copy() {
    let dir = tempfile::tempdir().expect("dir");
    let (b, f) = book(dir.path(), "s");
    b.set(plan("Make it stream"));
    let path = f.path().expect("path");
    for word in ["one", "two"] {
        let text = std::fs::read_to_string(&path).expect("read");
        std::fs::write(&path, format!("{text}\nedit {word}\n")).expect("write");
        let mut p = b.get();
        p.goal = Some(format!("goal {word}"));
        b.set(p);
    }
    let all = names(dir.path());
    assert_eq!(all, vec!["make-it-stream.edited-2.md", "make-it-stream.edited.md", "make-it-stream.md"]);
}

#[tokio::test]
async fn a_call_of_the_tool_reads_the_persons_edit_first_and_says_so() {
    let dir = tempfile::tempdir().expect("dir");
    let (_d, ctx) = crate::testing::context();
    let f = Arc::new(PlanFile::new(dir.path(), "s", clock()));
    ctx.plan.keep_file(f.clone());
    ctx.plan.set(plan("Make it stream"));
    let path = f.path().expect("path");
    let text = std::fs::read_to_string(&path).expect("read");
    std::fs::write(&path, text.replace("Read the code", "Read the code well")).expect("write");
    let o = PlanTool.run(json!({"steps": [{"number": 2, "status": "doing"}]}), &ctx).await;
    assert!(!o.is_error, "{}", o.text);
    assert!(o.text.contains("The person edited the plan's file"), "{}", o.text);
    let now = ctx.plan.get();
    assert_eq!(now.steps[0].title, "Read the code well");
    assert_eq!(now.steps[1].status, "doing");
    assert!(std::fs::read_to_string(&path).expect("read").contains("Read the code well"));
    assert!(names(dir.path()).iter().all(|n| !n.contains("edited")));
    // A file that does not read: the plan goes on, the person's version is kept, and the call says so.
    std::fs::write(&path, "broken").expect("write");
    let o = PlanTool.run(json!({"steps": [{"number": 2, "status": "done"}]}), &ctx).await;
    assert!(o.text.contains("cannot be read"), "{}", o.text);
    assert_eq!(
        std::fs::read_to_string(dir.path().join(".code-arena/plans/make-it-stream.edited.md")).expect("kept"),
        "broken"
    );
    let _ = DONE;
}
