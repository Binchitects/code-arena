use super::*;

const PLAN: &str = "---\ntitle: Make the parser stream\ngoal: Parse a file without holding it whole.\n---\n\n- [x] 1. Read the parser\n- [/] 2. Write the stream reader\n  check: cargo test -p parser\n- [ ] 3. Remove the old reader\n  after: 2\n";

fn with_plan() -> (tempfile::TempDir, Store, Job) {
    let dir = tempfile::tempdir().expect("temp");
    let store = Store::at(dir.path());
    std::fs::create_dir_all(dir.path().join(".code-arena/plans")).expect("dir");
    std::fs::write(dir.path().join(".code-arena/plans/parser.md"), PLAN).expect("plan");
    let job = store.create("Make the parser stream", Some("j1"), Status::Planned).expect("job");
    let job =
        store.follow(&job.id, Some(".code-arena/plans/parser.md"), Some("s1"), &["debug".to_string()]).expect("follow");
    (dir, store, job)
}

#[test]
fn a_job_is_kept_as_a_versioned_file_and_read_back() {
    let dir = tempfile::tempdir().expect("temp");
    let store = Store::at(dir.path());
    let job = store.create("  Ship it  ", None, Status::Planned).expect("job");
    assert!(job.id.starts_with("j-") && good_id(&job.id), "{}", job.id);
    assert_eq!((job.goal.as_str(), job.status, job.version), ("Ship it", Status::Planned, FORMAT));
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(store.path(&job.id)).expect("file")).expect("json");
    assert_eq!((raw["version"].as_u64(), raw["status"].as_str()), (Some(1), Some("planned")));
    assert!(raw["createdAt"].is_string() && raw["updatedAt"].is_string());
    assert_eq!(store.get(&job.id).expect("get"), job);
    assert!(store.create("", None, Status::Planned).is_err(), "no goal, no job");
    assert!(store.create("x", Some(&job.id), Status::Planned).is_err(), "an id is taken once");
    let leftovers: Vec<_> = std::fs::read_dir(dir.path().join(DIR)).expect("dir").flatten().collect();
    assert_eq!(leftovers.len(), 1, "no half file is left beside it");
}

#[test]
fn an_id_a_program_gave_is_made_fit_and_a_path_is_refused() {
    assert_eq!(clean_id("run 42/a").as_deref(), Some("run-42-a"));
    assert_eq!(clean_id("../../etc").as_deref(), Some("etc"));
    assert!(clean_id("///").is_none());
    let store = Store::at(tempfile::tempdir().expect("temp").path());
    assert!(store.get("../x").is_err());
}

#[test]
fn a_file_of_a_newer_format_or_none_is_not_read_and_the_list_skips_it() {
    let dir = tempfile::tempdir().expect("temp");
    let store = Store::at(dir.path());
    let a = store.create("one", Some("a"), Status::Running).expect("a");
    std::fs::write(store.path("new"), r#"{"version": 9, "id": "new", "goal": "x"}"#).expect("write");
    std::fs::write(store.path("old"), r#"{"id": "old", "goal": "x"}"#).expect("write");
    assert!(store.get("new").is_err_and(|e| e.contains("newer")));
    assert!(store.get("old").is_err());
    assert_eq!(store.list().iter().map(|j| j.id.clone()).collect::<Vec<_>>(), vec![a.id]);
}

#[test]
fn the_steps_are_the_plan_files_and_a_step_edit_is_written_into_it() {
    let (dir, store, job) = with_plan();
    let steps = store.steps(&job).expect("steps");
    assert_eq!(steps.len(), 3);
    assert_eq!(
        (steps[1].number, steps[1].status.as_str(), steps[1].title.as_str()),
        (2, "doing", "Write the stream reader")
    );
    assert_eq!(job.status, Status::Running, "a planned job with steps begins running");
    assert_eq!(job.skills, vec!["debug"]);
    assert_eq!(job.session.as_deref(), Some("s1"));

    let after = store.set_step("j1", 3, Some("Remove  the\nold reader and its tests"), Some("blocked")).expect("edit");
    assert_eq!((after[2].title.as_str(), after[2].status.as_str()), ("Remove the old reader and its tests", "blocked"));
    let text = std::fs::read_to_string(dir.path().join(".code-arena/plans/parser.md")).expect("plan");
    assert!(text.contains("- [!] 3. Remove the old reader and its tests\n  after: 2"), "{text}");
    assert!(text.contains("check: cargo test -p parser"), "what the edit did not touch stays: {text}");
    // The plan the session loads is the edited file.
    let plan = store.plan(&store.get("j1").expect("job")).expect("plan").expect("some");
    assert_eq!((plan.steps[2].status.as_str(), plan.file.as_deref()), ("blocked", Some(".code-arena/plans/parser.md")));
    assert!(store.set_step("j1", 9, None, Some("done")).is_err());
    assert!(store.set_step("j1", 1, None, Some("finished")).is_err());
    assert!(store.set_step("j1", 1, Some("  "), None).is_err());
}

#[test]
fn status_follows_the_steps_and_an_ended_job_stays_ended() {
    let st = |s: &[&str]| {
        s.iter()
            .enumerate()
            .map(|(i, s)| JobStep { number: i as u32 + 1, title: "t".into(), status: (*s).into() })
            .collect::<Vec<_>>()
    };
    assert_eq!(settled(Status::Planned, &[]), Status::Running);
    assert_eq!(settled(Status::Running, &st(&["done", "done"])), Status::Done);
    assert_eq!(settled(Status::Running, &st(&["done", "blocked"])), Status::Blocked);
    assert_eq!(settled(Status::Running, &st(&["blocked", "doing"])), Status::Running);
    assert_eq!(settled(Status::Blocked, &st(&["done", "todo"])), Status::Running);
    assert_eq!(settled(Status::Cancelled, &st(&["done"])), Status::Cancelled);
    assert_eq!(settled(Status::Failed, &st(&["todo"])), Status::Failed);
}

#[test]
fn cancel_ends_a_job_once_and_resume_tells_the_goal_the_steps_and_the_skills() {
    let (_d, store, job) = with_plan();
    let said = resume_prompt(&job, &store.steps(&job).expect("steps"));
    for want in ["Make the parser stream", "(1 of 3 done)", "- [/] 2. Write the stream reader", "debug"] {
        assert!(said.contains(want), "{want}: {said}");
    }
    assert!(line(&job, &store.steps(&job).expect("steps")).ends_with("running · 1/3"));
    let c = store.cancel("j1", Some("not needed")).expect("cancel");
    assert_eq!((c.status, c.note.as_deref()), (Status::Cancelled, Some("not needed")));
    assert!(store.cancel("j1", None).is_err_and(|e| e.contains("cancelled already")));
    let again = store.follow("j1", None, Some("s2"), &[]).expect("follow");
    assert_eq!(again.status, Status::Cancelled, "a session's end does not bring a cancelled job back");
}
