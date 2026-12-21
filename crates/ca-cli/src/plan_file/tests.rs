//! The words of the plan's file commands: no editor is started here.

use std::sync::Arc;

use ca_tools::plan::file::{Clock, PlanFile};
use ca_tools::plan::{Plan, PlanBook, Step};

use super::*;

fn plan() -> Plan {
    let mut s: Step =
        serde_json::from_value(serde_json::json!({"number": 1, "title": "Read the code", "status": "todo"}))
            .expect("step");
    s.check = Some("cargo test".into());
    Plan { title: "Fix the thing".into(), steps: vec![s], ..Default::default() }
}

fn book(dir: &std::path::Path) -> PlanBook {
    let b = PlanBook::default();
    let clock: Clock = Arc::new(|| "2026-12-22T10:00:00Z".to_string());
    b.keep_file(Arc::new(PlanFile::new(dir, "s1", clock)));
    b
}

#[test]
fn the_editor_is_the_visual_one_first_with_its_arguments() {
    assert_eq!(editor_command(Some("code --wait"), Some("vi")), Some(("code".into(), vec!["--wait".into()])));
    assert_eq!(editor_command(Some("  "), Some("vi")), Some(("vi".into(), vec![])));
    assert_eq!(editor_command(None, None), None);
    assert_eq!(editor_command(Some(""), Some("")), None);
}

#[test]
fn a_session_without_files_says_so() {
    let b = PlanBook::default();
    assert!(path(&b).expect_err("off").contains("plan.file is off"));
    assert!(reload(&b).expect_err("off").contains("plan.file is off"));
}

#[test]
fn the_path_is_made_and_a_reload_reads_the_persons_change() {
    let dir = tempfile::tempdir().expect("dir");
    let b = book(dir.path());
    assert!(path(&b).expect_err("none").contains("no plan"));
    b.set(plan());
    let at = path(&b).expect("path");
    assert!(at.ends_with("fix-the-thing.md"));
    let text = std::fs::read_to_string(&at).expect("read");
    std::fs::write(&at, text.replace("Read the code", "Read the code well")).expect("write");
    let said = reload(&b).expect("reload");
    assert!(said.contains("changed step 1"), "{said}");
    assert_eq!(b.get().steps[0].title, "Read the code well");
    std::fs::write(&at, "no front matter").expect("write");
    assert!(reload(&b).expect_err("bad").contains("line 1"));
    assert_eq!(b.get().steps[0].title, "Read the code well");
}
