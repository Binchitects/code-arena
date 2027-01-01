use super::*;

#[test]
fn how_a_run_ended_is_the_jobs_status() {
    assert_eq!(outcome("completed", 0, 0), (Status::Done, None));
    assert_eq!(outcome("closed", 0, 3).0, Status::Done);
    assert_eq!(outcome("closed", 0, 0).0, Status::Blocked, "no plan was made: nothing says it is done");
    assert_eq!(outcome("closed", 2, 3).0, Status::Blocked);
    let (s, n) = outcome("completed", 2, 3);
    assert_eq!(s, Status::Blocked);
    assert!(n.is_some_and(|n| n.contains("2 steps")));
    assert_eq!(outcome("error", 0, 0).0, Status::Failed);
    assert_eq!(outcome("unsaved", 0, 0).0, Status::Failed);
    for r in ["max_turns", "max_seconds", "max_cost", "needs_decision", "blocked", "unfinished", "stopped"] {
        assert_eq!(outcome(r, 1, 1).0, Status::Blocked, "{r}");
    }
}

#[test]
fn the_folder_of_the_jobs_is_the_nearest_one_above_that_has_them() {
    let dir = tempfile::tempdir().expect("temp");
    let deep = dir.path().join("a/b");
    std::fs::create_dir_all(&deep).expect("dirs");
    assert_eq!(root_of(Some(&deep)), deep, "none anywhere: here");
    std::fs::create_dir_all(dir.path().join(job::DIR)).expect("jobs");
    assert_eq!(root_of(Some(&deep)), dir.path());
}

#[test]
fn show_tells_the_goal_the_status_the_skills_and_the_steps_of_the_plans_file() {
    let dir = tempfile::tempdir().expect("temp");
    std::fs::create_dir_all(dir.path().join(".code-arena/plans")).expect("dir");
    std::fs::write(dir.path().join(".code-arena/plans/p.md"), "---\ntitle: P\n---\n\n- [x] 1. one\n- [ ] 2. two\n")
        .expect("plan");
    let store = Store::at(dir.path());
    store.create("Do the thing", Some("j1"), Status::Planned).expect("job");
    let j = store.follow("j1", Some(".code-arena/plans/p.md"), Some("s9"), &["debug".into()]).expect("follow");
    let text = show_text(&store, &j);
    for want in [
        "job j1  running",
        "goal: Do the thing",
        "session: s9",
        "skills: debug",
        "steps (1 of 2 done):",
        "[x] 1. one",
        "[ ] 2. two",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
    let v = view(&store, &j);
    assert_eq!((v["status"].as_str(), v["steps"][1]["title"].as_str()), (Some("running"), Some("two")));
}
