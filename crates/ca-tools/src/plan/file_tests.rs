//! The plan as a file: what is written, what a person's edit does, and what a bad file keeps.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use super::file::{self, Clock, PlanFile, apply_edit, parse, render};
use super::{BLOCKED, DOING, DONE, PROPOSED, Plan, PlanBook, Step, TODO};

fn step(n: u32, title: &str, status: &str) -> Step {
    let mut s = Step::new(n);
    s.title = title.into();
    s.status = status.into();
    s
}

/// A plan with every field the file holds.
fn rich() -> Plan {
    let mut one = step(1, "Read the parser", DONE);
    one.check = Some("the entry points are known".into());
    let mut two = step(2, "Write the stream reader", DOING);
    two.check = Some("cargo test -p parser".into());
    two.files = vec!["src/stream.rs".into(), "src/lib.rs".into()];
    two.depends_on = vec![1];
    two.notes = Some("keep the old reader\n\nuntil the tests pass".into());
    let mut three = step(3, "Remove the old reader", TODO);
    three.depends_on = vec![1, 2];
    let four = step(4, "Wait for the owner", BLOCKED);
    Plan {
        title: "Make the parser stream".into(),
        goal: Some("Parse a file without holding it whole.\nKeep the API.".into()),
        steps: vec![one, two, three, four],
        review: Some(PROPOSED.into()),
        critique: None,
        file: None,
    }
}

fn clock() -> Clock {
    let n = Arc::new(AtomicU32::new(0));
    Arc::new(move || format!("2026-12-22T10:00:{:02}Z", n.fetch_add(1, Ordering::Relaxed)))
}

fn book_in(dir: &std::path::Path) -> (PlanBook, Arc<PlanFile>) {
    let book = PlanBook::default();
    let f = Arc::new(PlanFile::new(dir, "sess-1", clock()));
    book.keep_file(f.clone());
    (book, f)
}

fn edit_on_disk(f: &PlanFile, change: impl Fn(&str) -> String) {
    let path = f.path().expect("path");
    let now = std::fs::read_to_string(&path).expect("read");
    std::fs::write(&path, change(&now)).expect("write");
}

#[test]
fn a_rich_plan_is_the_same_after_the_file() {
    let plan = rich();
    let text = render(&plan, "sess-1", "2026-12-22T10:00:00Z");
    assert!(text.starts_with("---\ntitle: Make the parser stream\n"), "{text}");
    for want in [
        "- [x] 1. Read the parser\n  check: the entry points are known\n",
        "- [/] 2. Write the stream reader\n",
        "  files: src/stream.rs, src/lib.rs\n",
        "  after: 1\n",
        "  notes: keep the old reader\n    \n    until the tests pass\n",
        "- [ ] 3. Remove the old reader\n  after: 1, 2\n",
        "- [!] 4. Wait for the owner\n",
        "review: proposed\n",
        "session: sess-1\n",
        "goal: Parse a file without holding it whole.\n  Keep the API.\n",
    ] {
        assert!(text.contains(want), "{want:?} is not in\n{text}");
    }
    let edited = parse(&text).expect("parse");
    // Onto the plan itself: nothing changes.
    let (same, changes) = apply_edit(&plan, &edited, None).expect("apply");
    assert_eq!(same, plan);
    assert!(changes.is_empty(), "{changes:?}");
    // Onto no plan at all: the plan is made again from the file (its review is not taken from it).
    let (made, _) = apply_edit(&Plan::default(), &edited, None).expect("apply");
    assert_eq!(Plan { review: Some(PROPOSED.into()), ..made }, plan);
    // And written again it is the same file.
    assert_eq!(render(&same, "sess-1", "2026-12-22T10:00:00Z"), text);
}

#[test]
fn a_persons_edit_renames_adds_and_removes_and_keeps_what_the_file_lacks() {
    let mut plan = rich();
    plan.steps[1].symbols = vec!["Reader::next".into()];
    plan.steps[1].impact = Some("3 callers".into());
    plan.steps[1].check_result = Some("passed".into());
    plan.steps[1].check_output = Some("ok".into());
    let text = render(&plan, "s", "t")
        .replace("Write the stream reader", "Write the streaming reader")
        .replace("- [!] 4. Wait for the owner\n", "")
        .replace("Remove the old reader", "Add a test, then remove the old reader");
    let text = format!("{text}- [ ] Tidy the docs\n  after: 3\n  files: docs\\parser.md\n");
    let (made, changes) = apply_edit(&plan, &parse(&text).expect("parse"), None).expect("apply");
    assert_eq!(changes.removed, vec![4]);
    // 3 kept its number (its title changed); the line with no number is new.
    assert_eq!(changes.changed, vec![2, 3]);
    assert_eq!(changes.added, vec![5]);
    let two = &made.steps[1];
    assert_eq!(two.title, "Write the streaming reader");
    assert_eq!(two.symbols, vec!["Reader::next".to_string()]);
    assert_eq!(two.impact.as_deref(), Some("3 callers"));
    assert_eq!(two.check_result.as_deref(), Some("passed"), "the same check keeps how it went");
    assert_eq!(two.status, DOING);
    let five = made.steps.last().expect("step");
    assert_eq!((five.number, five.title.as_str(), five.depends_on.clone()), (5, "Tidy the docs", vec![3]));
    assert_eq!(five.files, vec!["docs/parser.md".to_string()], "paths are kept with /");
    assert_eq!(made.review.as_deref(), Some(PROPOSED), "the review stays");
    assert!(changes.words().contains("removed step 4"), "{}", changes.words());

    // A changed check starts again.
    let text = render(&plan, "s", "t").replace("check: cargo test -p parser", "check: cargo test -p parser --lib");
    let (made, _) = apply_edit(&plan, &parse(&text).expect("parse"), None).expect("apply");
    assert_eq!(made.steps[1].check.as_deref(), Some("cargo test -p parser --lib"));
    assert_eq!(made.steps[1].check_result, None);
    assert_eq!(made.steps[1].check_output, None);
}

#[test]
fn a_status_is_taken_only_where_the_person_changed_it() {
    let plan = rich();
    let before = parse(&render(&plan, "s", "t")).expect("parse");
    // The person marks step 3 doing and step 2 stays as the file said: the plan's own step 2 is done since.
    let mut now = plan.clone();
    now.steps[1].status = DONE.into();
    let text = render(&plan, "s", "t").replace("- [ ] 3.", "- [/] 3.");
    let (made, changes) = apply_edit(&now, &parse(&text).expect("parse"), Some(&before)).expect("apply");
    assert_eq!(made.steps[1].status, DONE, "the file's old word for step 2 is not the person's");
    assert_eq!(made.steps[2].status, DOING, "step 3 is the person's");
    assert!(changes.changed.contains(&3));
    assert!(!changes.changed.contains(&2));
}

#[test]
fn one_step_is_doing_at_a_time_and_the_persons_wins() {
    let plan = rich();
    let text = render(&plan, "s", "t").replace("- [ ] 3.", "- [/] 3.");
    let (made, changes) = apply_edit(&plan, &parse(&text).expect("parse"), None).expect("apply");
    let doing: Vec<u32> = made.steps.iter().filter(|s| s.status == DOING).map(|s| s.number).collect();
    assert_eq!(doing, vec![3]);
    assert!(changes.words().contains("Step 2 is to do again"), "{}", changes.words());
}

#[test]
fn a_file_that_cannot_be_read_names_the_line() {
    let cases: [(&str, usize, &str); 9] = [
        ("title: x\n", 1, "front matter"),
        ("---\ntitle: x\n", 1, "not closed"),
        ("---\ntitle: x\n---\n- [?] 1. a\n", 4, "mark"),
        ("---\ntitle: x\n---\n- [ ] 1. a\n  colour: red\n", 5, "colour"),
        ("---\ntitle: x\n---\n- [ ] 1. a\n  after: one\n", 5, "one"),
        ("---\ntitle: x\n---\n- [ ] 1. a\n- [ ] 1. b\n", 5, "twice"),
        ("---\ntitle: x\n---\nwords\n", 4, "step is a line"),
        ("---\ntitle: x\n---\n- [ ] 0. a\n", 4, "from 1"),
        ("---\ntitle: x\n---\n- [ ] 1.\n", 4, "title"),
    ];
    for (text, line, word) in cases {
        let e = parse(text).expect_err(text);
        assert_eq!(e.line, line, "{text:?}: {e}");
        assert!(e.message.contains(word), "{text:?}: {e}");
        assert!(e.to_string().starts_with(&format!("line {line}")), "{e}");
    }
    assert_eq!(parse("  \n").expect_err("empty").line, 0);
    // A step that waits for one the file lacks, and a circle, are said with the step's line or the plan's words.
    let d = parse("---\ntitle: x\n---\n- [ ] 1. a\n  after: 7\n").expect("parse");
    let e = apply_edit(&Plan::default(), &d, None).expect_err("missing step");
    assert_eq!(e.line, 4);
    assert!(e.message.contains("step 7"), "{e}");
    let d = parse("---\ntitle: x\n---\n- [ ] 1. a\n  after: 2\n- [ ] 2. b\n  after: 1\n").expect("parse");
    let e = apply_edit(&Plan::default(), &d, None).expect_err("circle");
    assert!(e.message.contains("circle"), "{e}");
}

#[test]
fn windows_line_ends_and_a_byte_order_mark_are_read() {
    let text = render(&rich(), "s", "t").replace('\n', "\r\n");
    let text = format!("\u{feff}{text}");
    let edited = parse(&text).expect("parse");
    let (made, changes) = apply_edit(&rich(), &edited, None).expect("apply");
    assert!(changes.is_empty(), "{changes:?}");
    assert_eq!(made, rich());
}

#[test]
fn the_file_is_written_after_each_change_with_stored_paths_in_slashes() {
    let dir = tempfile::tempdir().expect("dir");
    let (book, f) = book_in(dir.path());
    assert!(!dir.path().join(".code-arena").exists(), "the folder is made when there is a plan to write");
    book.set(rich());
    let plan = book.get();
    assert_eq!(plan.file.as_deref(), Some(".code-arena/plans/make-the-parser-stream.md"));
    let path = dir.path().join(".code-arena").join("plans").join("make-the-parser-stream.md");
    let text = std::fs::read_to_string(&path).expect("file");
    assert!(text.contains("updated: 2026-12-22T10:00:00Z"), "{text}");
    assert_eq!(f.path().as_deref(), Some(path.as_path()));
    // The stored JSON says where.
    let json = serde_json::to_value(&plan).expect("json");
    assert_eq!(json["file"], ".code-arena/plans/make-the-parser-stream.md");
    // Another change writes it again with the time of that moment; the same plan said again does not.
    let mut next = plan.clone();
    next.steps[2].status = DOING.into();
    next.steps[1].status = TODO.into();
    book.set(next.clone());
    assert!(std::fs::read_to_string(&path).expect("file").contains("updated: 2026-12-22T10:00:01Z"));
    book.set(next);
    assert!(std::fs::read_to_string(&path).expect("file").contains("updated: 2026-12-22T10:00:01Z"));
    // No other file is left behind (the temporary one was renamed over).
    let names: Vec<String> = std::fs::read_dir(path.parent().expect("dir"))
        .expect("list")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["make-the-parser-stream.md".to_string()]);
    // A plan with no file in its store (older sessions) is old data that loads as it was.
    let old: Plan = serde_json::from_str(r#"{"title":"Old","steps":[]}"#).expect("old");
    assert_eq!(old.file, None);
}

#[test]
fn nothing_is_written_when_the_book_has_no_file() {
    let dir = tempfile::tempdir().expect("dir");
    let book = PlanBook::default();
    book.set(rich());
    assert_eq!(book.get().file, None);
    assert_eq!(std::fs::read_dir(dir.path()).expect("list").count(), 0);
    assert!(book.file().is_none());
}

#[test]
fn another_sessions_file_of_the_same_name_is_not_taken() {
    let dir = tempfile::tempdir().expect("dir");
    let (a, _) = book_in(dir.path());
    a.set(rich());
    let book = PlanBook::default();
    book.keep_file(Arc::new(PlanFile::new(dir.path(), "other/odd id", clock())));
    book.set(rich());
    let (one, two) = (a.get().file.expect("a"), book.get().file.expect("b"));
    assert_ne!(one, two);
    assert_eq!(two, ".code-arena/plans/make-the-parser-stream-otherodd.md");
    // A plan with no stored file is a new plan, even of the same session: it never takes a file that is there.
    let again = PlanBook::default();
    again.keep_file(Arc::new(PlanFile::new(dir.path(), "sess-1", clock())));
    again.set(rich());
    assert_ne!(again.get().file.as_deref(), Some(one.as_str()));
}

#[test]
fn a_reload_applies_the_persons_edit_and_the_review_stays_proposed() {
    let dir = tempfile::tempdir().expect("dir");
    let (book, f) = book_in(dir.path());
    book.set(rich());
    assert!(!f.changed());
    edit_on_disk(&f, |t| {
        t.replace("Remove the old reader", "Delete the old reader").replace("review: proposed", "review: approved")
            + "- [ ] Announce it\n  after: 3\n"
    });
    assert!(f.changed());
    let said = f.reload(&book).expect("reload");
    assert!(said.contains("added step 5") && said.contains("changed step 3"), "{said}");
    let plan = book.get();
    assert_eq!(plan.steps[2].title, "Delete the old reader");
    assert_eq!(plan.steps.len(), 5);
    assert_eq!(plan.review.as_deref(), Some(PROPOSED), "the file cannot approve a plan");
    // The file was written again in order, and holds what the plan holds.
    assert!(!f.changed());
    let text = std::fs::read_to_string(f.path().expect("path")).expect("file");
    assert!(text.contains("- [ ] 5. Announce it"), "{text}");
    assert!(text.contains("review: proposed"));
    // Said again with nothing changed.
    assert!(f.reload(&book).expect("again").contains("nothing changed"));
}

#[test]
fn a_bad_file_keeps_the_plan_and_names_the_line() {
    let dir = tempfile::tempdir().expect("dir");
    let (book, f) = book_in(dir.path());
    book.set(rich());
    let before = book.get();
    edit_on_disk(&f, |t| t.replace("  after: 1, 2\n", "  after: soon\n"));
    let e = f.reload(&book).expect_err("bad");
    assert!(e.contains("line 21") || e.contains("line 2"), "{e}");
    assert!(e.contains("the plan is as it was"), "{e}");
    assert_eq!(book.get(), before);
    // A missing file is said, not made up.
    std::fs::remove_file(f.path().expect("path")).expect("remove");
    let e = f.reload(&book).expect_err("gone");
    assert!(e.contains("is not there"), "{e}");
    assert!(!f.changed());
    assert_eq!(book.get(), before);
}

#[test]
fn the_file_is_read_again_before_an_approval_only_when_its_hash_changed() {
    let dir = tempfile::tempdir().expect("dir");
    let (book, f) = book_in(dir.path());
    book.set(rich());
    assert_eq!(f.reload_if_changed(&book).expect("quiet"), None);
    edit_on_disk(&f, |t| t.replace("Read the parser", "Read the parser first"));
    let said = f.reload_if_changed(&book).expect("changed").expect("said");
    assert!(said.contains("changed step 1"), "{said}");
    assert_eq!(book.get().steps[0].title, "Read the parser first");
    assert_eq!(f.reload_if_changed(&book).expect("quiet again"), None);
    // A bad edit refuses, with the plan as it was.
    edit_on_disk(&f, |t| t.replace("- [x] 1.", "- [q] 1."));
    assert!(f.reload_if_changed(&book).is_err());
    assert_eq!(book.get().steps[0].title, "Read the parser first");
}

#[test]
fn an_edit_not_yet_reloaded_is_kept_when_the_plan_changes_under_it() {
    let dir = tempfile::tempdir().expect("dir");
    let (book, f) = book_in(dir.path());
    book.set(rich());
    edit_on_disk(&f, |t| t.replace("Read the parser", "Read it twice"));
    let mut plan = book.get();
    plan.steps[2].status = DOING.into();
    plan.steps[1].status = TODO.into();
    book.set(plan);
    let path = f.path().expect("path");
    let kept = std::fs::read_to_string(path.with_extension("edited.md")).expect("kept");
    assert!(kept.contains("Read it twice"));
    assert!(std::fs::read_to_string(&path).expect("file").contains("Read the parser"));
}

#[test]
fn a_plan_of_an_earlier_session_is_written_to_its_own_file_again() {
    let dir = tempfile::tempdir().expect("dir");
    let (book, f) = book_in(dir.path());
    let mut plan = rich();
    plan.file = Some(".code-arena/plans/older-name.md".into());
    book.load(plan);
    book.set(book.get());
    assert_eq!(f.rel().as_deref(), Some(".code-arena/plans/older-name.md"));
    assert!(dir.path().join(".code-arena/plans/older-name.md").exists());
    // A path that is not ours is not followed.
    let (book, f) = book_in(tempfile::tempdir().expect("dir").path());
    let mut plan = rich();
    plan.file = Some("../outside.md".into());
    book.set(plan);
    assert_eq!(f.rel().as_deref(), Some(".code-arena/plans/make-the-parser-stream.md"));
}

#[test]
fn ensure_writes_a_plan_loaded_from_the_store() {
    let dir = tempfile::tempdir().expect("dir");
    let (book, f) = book_in(dir.path());
    assert!(f.ensure(&book).is_err(), "no plan, no file");
    book.load(rich());
    let path = f.ensure(&book).expect("path");
    assert!(path.exists());
    assert!(book.get().file.is_some());
}

#[test]
fn names_paths_and_the_note_for_the_model() {
    assert_eq!(file::slug("Make the parser stream!"), "make-the-parser-stream");
    assert_eq!(file::slug("  --Ünï-- "), "n");
    assert_eq!(file::slug("???"), "plan");
    assert_eq!(file::slug(&"a".repeat(100)).len(), 48);
    for ok in [".code-arena/plans/a.md", ".code-arena/plans/a-b_2.md"] {
        assert!(file::is_plan_path(ok), "{ok}");
    }
    for no in [
        "",
        "a.md",
        ".code-arena/plans/.md",
        ".code-arena/plans/../x.md",
        ".code-arena/plans/a/b.md",
        ".code-arena/plans\\a.md",
        "/abs/.code-arena/plans/a.md",
        ".code-arena/plans/a.txt",
    ] {
        assert!(!file::is_plan_path(no), "{no}");
    }
    let mut plan = rich();
    assert_eq!(file::plan_file_note(&plan), None);
    plan.file = Some(".code-arena/plans/a.md".into());
    let note = file::plan_file_note(&plan).expect("note");
    assert!(note.contains(".code-arena/plans/a.md") && note.contains("person may edit"), "{note}");
    plan.file = Some("../a.md".into());
    assert_eq!(file::plan_file_note(&plan), None);
}

#[test]
fn the_plan_tools_result_says_where_the_proposal_is_kept() {
    let dir = tempfile::tempdir().expect("dir");
    let (book, _f) = book_in(dir.path());
    book.set(rich());
    let said = file::plan_file_note(&book.get()).expect("note");
    assert!(said.starts_with("Plan saved to .code-arena/plans/"), "{said}");
}
