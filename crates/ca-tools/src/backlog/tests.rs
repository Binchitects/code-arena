use std::sync::atomic::{AtomicI64, Ordering};

use super::*;

const DAY: i64 = 24 * 3600;

/// A clock the test moves, and a wait that moves it by a second (or only gives way).
fn fake(start: i64) -> (Arc<AtomicI64>, Clock, Pause) {
    let now = Arc::new(AtomicI64::new(start));
    let (c, p) = (now.clone(), now.clone());
    (
        now,
        Arc::new(move || c.load(Ordering::SeqCst)),
        Arc::new(move || {
            p.fetch_add(1, Ordering::SeqCst);
        }),
    )
}

fn yielding() -> Pause {
    Arc::new(std::thread::yield_now)
}

fn store(root: &Path, list: &str, at: i64) -> (Store, Arc<AtomicI64>) {
    let (now, clock, pause) = fake(at);
    (Store::new(root, list, clock, pause), now)
}

fn add(f: &mut File, subject: &str, blocked: &[u64]) -> u64 {
    f.add(&[json!({"subject": subject, "blockedBy": blocked})], 1_000).expect("added")[0]
}

#[test]
fn a_task_with_open_blockers_is_not_completed_until_they_are() {
    let mut f = File::default();
    let a = add(&mut f, "write the parser", &[]);
    let b = add(&mut f, "test it", &[a]);
    let e = f.update(&json!({"id": b, "status": "completed"}), 2_000).expect_err("waits");
    assert!(e.contains("waits for") && e.contains("#1 write the parser"), "{e}");
    assert!(e.ends_with("do not remove blockedBy to get past this."), "{e}");
    f.update(&json!({"id": a, "status": "completed"}), 2_000).expect("a done");
    f.update(&json!({"id": b, "status": "done"}), 2_001).expect("b done now");
    assert_eq!(f.find(b).map(|t| t.status.as_str()), Some(COMPLETED));
    // A blocker that is no more is no wait.
    let c = add(&mut f, "ship", &[b]);
    f.remove(b).expect("removed");
    assert!(f.find(c).is_some_and(|t| t.blocked_by.is_empty()));
}

#[test]
fn one_task_is_in_progress_for_each_owner_and_for_none() {
    let mut f = File::default();
    let a = f.add(&[json!({"subject": "a", "owner": "ann"}), json!({"subject": "b", "owner": "ann"})], 1).expect("add");
    let c = add(&mut f, "c", &[]);
    let d = add(&mut f, "d", &[]);
    f.update(&json!({"id": a[0], "status": "in_progress"}), 2).expect("ann starts");
    let e = f.update(&json!({"id": a[1], "status": "in_progress"}), 2).expect_err("ann has one");
    assert!(e.contains("already in progress for owner ann") && e.contains("#1"), "{e}");
    // Another owner, and no owner, each have their own.
    f.update(&json!({"id": c, "status": "in_progress", "owner": "bob"}), 2).expect("bob starts");
    f.update(&json!({"id": d, "status": "in_progress"}), 2).expect("nobody's starts");
    let e = f.update(&json!({"id": a[1], "status": "in_progress", "owner": ""}), 2).expect_err("nobody has one");
    assert!(e.contains("no owner"), "{e}");
    // Saying the same status again is no refusal; a task handed to a busy owner is.
    f.update(&json!({"id": a[0], "status": "in_progress"}), 3).expect("again");
    let e = f.update(&json!({"id": c, "owner": "ann"}), 3).expect_err("ann is busy");
    assert!(e.contains("already in progress"), "{e}");
    // Done, ann may start the next.
    f.update(&json!({"id": a[0], "status": "completed"}), 4).expect("done");
    f.update(&json!({"id": a[1], "status": "in_progress"}), 4).expect("next");
}

#[test]
fn a_circle_is_refused_however_long() {
    let mut f = File::default();
    let a = add(&mut f, "a", &[]);
    let b = add(&mut f, "b", &[a]);
    let c = add(&mut f, "c", &[b]);
    for (id, waits, why) in [(a, a, "itself"), (a, c, "circle"), (a, b, "circle")] {
        let e = f.update(&json!({"id": id, "blockedBy": [waits]}), 5).expect_err(why);
        assert!(e.contains(why), "{e}");
    }
    let e = f.add(&[json!({"subject": "x", "blockedBy": [99]})], 5).expect_err("no such task");
    assert!(e.contains("#99"), "{e}");
    f.update(&json!({"id": c, "blockedBy": [a]}), 5).expect("a line, not a circle");
    assert_eq!(f.tasks.len(), 3, "nothing was added by a refused call");
}

#[test]
fn a_call_that_is_refused_changes_nothing_and_ids_are_never_given_twice() {
    let mut f = File::default();
    let e = f.add(&[json!({"subject": "ok"}), json!({"description": "no subject"})], 1).expect_err("second");
    assert!(e.contains("no subject"), "{e}");
    assert!(f.tasks.is_empty() && f.next_id == 1);
    let a = add(&mut f, "a", &[]);
    f.remove(a).expect("removed");
    assert_eq!(add(&mut f, "b", &[]), 2, "an id is not reused");
    let many: Vec<Value> = (0..MOST_ADDED + 1).map(|i| json!({"subject": format!("t{i}")})).collect();
    assert!(f.add(&many, 1).is_err());
    let e = f.update(&json!({"id": 2, "status": "nonsense"}), 2).expect_err("status");
    assert!(e.contains("pending"), "{e}");
}

#[test]
fn a_week_after_it_is_done_a_task_is_dropped_when_read() {
    let dir = tempfile::tempdir().expect("temp");
    let (s, now) = store(dir.path(), "l", 1_000_000);
    s.change(|f, at| {
        f.add(
            &[json!({"subject": "old"}), json!({"subject": "new"}), json!({"subject": "open", "blockedBy": [1]})],
            at,
        )?;
        f.update(&json!({"id": 1, "status": "completed"}), at)?;
        Ok(())
    })
    .expect("kept");
    now.store(1_000_000 + 3 * DAY, Ordering::SeqCst);
    s.change(|f, at| f.update(&json!({"id": 2, "status": "completed"}), at).map(|_| ())).expect("second done");
    now.store(1_000_000 + 7 * DAY + 1, Ordering::SeqCst);
    let f = s.read().expect("read");
    let names: Vec<&str> = f.tasks.iter().map(|t| t.subject.as_str()).collect();
    assert_eq!(names, ["new", "open"], "the first is a week old and done");
    assert!(f.find(3).is_some_and(|t| t.blocked_by.is_empty()), "what waited for it waits no more");
    // Reading wrote nothing: the file still has all three.
    let raw: File = serde_json::from_str(&std::fs::read_to_string(s.path()).expect("file")).expect("json");
    assert_eq!(raw.tasks.len(), 3);
    // A write keeps the pruned list.
    s.change(|f, at| f.add(&[json!({"subject": "later"})], at).map(|_| ())).expect("write");
    let raw: File = serde_json::from_str(&std::fs::read_to_string(s.path()).expect("file")).expect("json");
    assert_eq!(raw.tasks.len(), 3, "old gone, later in");
}

#[test]
fn the_file_is_made_by_the_first_change_and_a_file_not_ours_is_left_alone() {
    let dir = tempfile::tempdir().expect("temp");
    let (s, _) = store(dir.path(), "l", 10);
    assert_eq!(s.read().expect("empty"), File::default());
    s.change(|_, _| Ok(())).expect("nothing");
    s.change(|f, _| f.update(&json!({"id": 1, "status": "completed"}), 1).map(|_| ())).expect_err("no task");
    assert!(!s.path().exists(), "no change, no file");
    s.change(|f, at| f.add(&[json!({"subject": "a"})], at).map(|_| ())).expect("added");
    assert!(s.path().exists());
    assert!(std::fs::read_to_string(s.path()).expect("file").contains("\"version\": 1"));
    let only: Vec<String> = std::fs::read_dir(s.path().parent().expect("dir"))
        .expect("dir")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(only, ["l.json"], "no lock or temporary file is left: {only:?}");
    // Not a list, and a newer version: refused, and not written over.
    std::fs::write(s.path(), "{not json").expect("write");
    assert!(s.change(|f, at| f.add(&[json!({"subject": "b"})], at).map(|_| ())).expect_err("bad").contains("not read"));
    assert_eq!(std::fs::read_to_string(s.path()).expect("file"), "{not json");
    std::fs::write(s.path(), r#"{"version": 2, "next_id": 1, "tasks": []}"#).expect("write");
    assert!(s.read().expect_err("newer").contains("version 2"));
}

#[test]
fn a_lock_of_a_dead_writer_is_taken_over_and_a_live_one_waited_for() {
    let dir = tempfile::tempdir().expect("temp");
    let (s, now) = store(dir.path(), "l", 1_000);
    std::fs::create_dir_all(s.path().parent().expect("dir")).expect("dir");
    // Old: taken over at once, with no wait.
    std::fs::write(s.lock_path(), "9-9 980").expect("lock");
    s.change(|f, at| f.add(&[json!({"subject": "a"})], at).map(|_| ())).expect("taken over");
    assert_eq!(now.load(Ordering::SeqCst), 1_000, "it did not wait");
    assert!(!s.lock_path().exists());
    // Fresh: waited for (each wait is a second of the fake clock) until it is ten seconds old.
    std::fs::write(s.lock_path(), "9-9 1000").expect("lock");
    s.change(|f, at| f.add(&[json!({"subject": "b"})], at).map(|_| ())).expect("after the wait");
    let waited = now.load(Ordering::SeqCst) - 1_000;
    assert!((10..=12).contains(&waited), "waited {waited} s");
    assert_eq!(s.read().expect("read").tasks.len(), 2);
    assert!(!s.lock_path().exists(), "the lock is released");
}

#[test]
fn a_lock_that_is_not_ours_is_not_released_by_us() {
    let dir = tempfile::tempdir().expect("temp");
    let (s, _) = store(dir.path(), "l", 1_000);
    let r = s.change(|f, at| {
        f.add(&[json!({"subject": "a"})], at)?;
        // Another writer took the lock over meanwhile.
        std::fs::write(s.lock_path(), "someone-else 1000").expect("lock");
        Ok(())
    });
    r.expect("written");
    assert_eq!(std::fs::read_to_string(s.lock_path()).expect("theirs"), "someone-else 1000");
}

#[test]
fn two_writers_at_once_lose_nothing() {
    let dir = tempfile::tempdir().expect("temp");
    let root = dir.path().to_path_buf();
    let clock: Clock = Arc::new(|| 5_000);
    let mut threads = vec![];
    for w in 0..2 {
        let s = Store::new(&root, "shared", clock.clone(), yielding()).tries(50_000_000);
        threads.push(std::thread::spawn(move || {
            for i in 0..20 {
                s.change(|f, at| f.add(&[json!({"subject": format!("w{w} t{i}")})], at).map(|_| ())).expect("added");
            }
        }));
    }
    for t in threads {
        t.join().expect("thread");
    }
    let f = Store::new(&root, "shared", clock, yielding()).read().expect("read");
    assert_eq!(f.tasks.len(), 40);
    let mut ids: Vec<u64> = f.tasks.iter().map(|t| t.id).collect();
    ids.sort_unstable();
    assert_eq!(ids, (1..=40).collect::<Vec<_>>(), "every id once");
    assert_eq!(f.next_id, 41);
}

/// Windows refuses a file just deleted that another process still has open; elsewhere a refusal is one that stays.
#[test]
fn a_file_that_is_going_away_is_tried_again_and_a_refusal_that_stays_is_said() {
    use std::io::{Error, ErrorKind};
    let mut asked = 0;
    let mut third = || {
        asked += 1;
        if asked < 3 { Err(Error::from(ErrorKind::PermissionDenied)) } else { Ok(asked) }
    };
    assert_eq!(patiently(true, &mut third).expect("the third time"), 3);
    let mut times = 0;
    let mut refused = |kind: ErrorKind| {
        times += 1;
        Err::<(), _>(Error::from(kind))
    };
    assert_eq!(
        patiently(false, || refused(ErrorKind::PermissionDenied)).expect_err("refused").kind(),
        ErrorKind::PermissionDenied
    );
    assert_eq!(
        patiently(true, || refused(ErrorKind::AlreadyExists)).expect_err("there").kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(times, 2, "neither is tried again");
}

#[test]
fn list_names_are_safe_file_names() {
    assert_eq!(list_id(Some("  work "), "abc"), "work");
    assert_eq!(list_id(None, "ab12-cd"), "s-ab12-cd");
    assert_eq!(list_id(Some(""), "x"), "s-x");
    assert_eq!(clean_name("../../etc/passwd"), "-..-etc-passwd");
    assert!(!clean_name("../x").contains('/') && !clean_name("..").starts_with('.'));
    assert_eq!(clean_name("a b\\c"), "a-b-c");
    assert_eq!(clean_name("..."), "main");
    assert_eq!(clean_name(&"x".repeat(500)).len(), NAME_CHARS);
}

fn handle_in(dir: &Path, list: &str) -> Arc<Handle> {
    let h = Arc::new(Handle::default());
    h.bind(dir, list);
    h.set_clock(Arc::new(|| 50_000));
    h.set_pause(yielding());
    h
}

async fn call(ctx: &Context, args: Value) -> Output {
    BacklogTool.run(args, ctx).await
}

#[tokio::test]
async fn the_tool_adds_updates_lists_gets_and_removes() {
    let (dir, mut ctx) = crate::testing::context();
    ctx.backlog = handle_in(dir.path(), "t");
    let o = call(
        &ctx,
        json!({"op": "add", "tasks": [{"subject": "parse"}, {"subject": "test", "blockedBy": [1], "owner": "ann"}]}),
    )
    .await;
    assert!(!o.is_error && o.text.contains("#1 parse") && o.text.contains("2 open of 2"), "{}", o.text);
    // A call with the tasks as a string of JSON is read as the list.
    let o = call(&ctx, json!({"op": "add", "tasks": "[{\"subject\": \"docs\"}]"})).await;
    assert!(!o.is_error && o.text.contains("#3 docs"), "{}", o.text);
    let o = call(&ctx, json!({"op": "update", "id": 2, "status": "completed"})).await;
    assert!(o.is_error && o.text.contains("waits for"), "{}", o.text);
    let o = call(&ctx, json!({"op": "update", "id": 1, "status": "in_progress", "notes": "started"})).await;
    assert!(!o.is_error && o.text.contains("#1 [in_progress] parse"), "{}", o.text);
    let o = call(&ctx, json!({"op": "list"})).await;
    let lines: Vec<&str> = o.text.lines().collect();
    assert_eq!(lines[0], "Backlog: 3 open of 3.");
    assert_eq!(lines[1], "#1 [in_progress] parse", "in progress first: {}", o.text);
    assert!(lines[2].starts_with("#2 [pending] test (owner ann; waits for #1)"), "{}", o.text);
    let o = call(&ctx, json!({"op": "list", "owner": "ann", "status": "pending"})).await;
    assert!(o.text.contains("#2") && !o.text.contains("#3"), "{}", o.text);
    let o = call(&ctx, json!({"op": "get", "id": 1})).await;
    assert!(o.text.contains("Notes: started"), "{}", o.text);
    let o = call(&ctx, json!({"op": "remove", "id": 3})).await;
    assert!(o.text.contains("Removed #3 docs") && o.text.contains("2 open of 2"), "{}", o.text);
    for bad in [
        json!({"op": "nonsense"}),
        json!({}),
        json!({"op": "get", "id": 9}),
        json!({"op": "add"}),
        json!({"op": "list", "status": "x"}),
    ] {
        assert!(call(&ctx, bad).await.is_error);
    }
}

#[tokio::test]
async fn sub_agents_share_the_list_and_a_resumed_session_finds_it() {
    let (dir, mut ctx) = crate::testing::context();
    ctx.backlog = handle_in(dir.path(), "s-session-1");
    call(&ctx, json!({"op": "add", "tasks": [{"subject": "shared"}]})).await;
    // A sub-agent holds a copy of the context (and its own plan, as the task tool makes it).
    let mut sub = ctx.clone();
    sub.plan = Arc::default();
    let o = call(&sub, json!({"op": "add", "tasks": [{"subject": "from the sub-agent", "owner": "sub"}]})).await;
    assert!(o.text.contains("#2"), "{}", o.text);
    // A worker in another folder (a worktree) is given the handle: it reaches the session's file.
    let other = tempfile::tempdir().expect("temp");
    let ws = ca_workspace::Workspace::open(other.path(), &[]).expect("ws");
    let mut worker = Context::new(Arc::new(ws), None, std::time::Duration::from_secs(5));
    worker.backlog = ctx.backlog.clone();
    assert!(call(&worker, json!({"op": "list"})).await.text.contains("#2 [pending] from the sub-agent (owner sub)"));
    assert!(!other.path().join(".code-arena").exists(), "nothing was made in the worktree");
    // A new session with the same id, a new handle: the same list.
    let (_d2, mut again) = crate::testing::context();
    again.backlog = handle_in(dir.path(), "s-session-1");
    assert!(call(&again, json!({"op": "list"})).await.text.starts_with("Backlog: 2 open of 2."));
    // Another list is another file.
    again.backlog = handle_in(dir.path(), "s-session-2");
    assert!(call(&again, json!({"op": "list"})).await.text.starts_with("Backlog: 0 open of 0."));
}

#[tokio::test]
async fn the_tool_reads_and_writes_in_plan_mode_and_is_a_reading_tool() {
    let (dir, mut ctx) = crate::testing::context();
    ctx.backlog = handle_in(dir.path(), "p");
    ctx.planning = true;
    assert_eq!(BacklogTool.kind(), Kind::Read);
    let o = call(&ctx, json!({"op": "add", "tasks": [{"subject": "later"}]})).await;
    assert!(!o.is_error, "{}", o.text);
    assert!(o.text.contains("#1 later"));
    // It writes only its own list file: no file of the project is the call's to report.
    assert!(o.wrote.is_empty());
    assert_eq!(BacklogTool.def().name, "backlog");
}

#[tokio::test]
async fn a_listing_fits_the_window_the_call_runs_in() {
    let (dir, mut ctx) = crate::testing::context();
    ctx.backlog = handle_in(dir.path(), "big");
    let items: Vec<Value> =
        (0..50).map(|i| json!({"subject": format!("task number {i} {}", "x".repeat(150))})).collect();
    call(&ctx, json!({"op": "add", "tasks": items})).await;
    for (result_chars, least, most) in [(3_000, 1_200, 1_550), (16_000, 7_500, 8_050), (200_000, 7_500, 8_050)] {
        ctx.result_chars = result_chars;
        let o = call(&ctx, json!({"op": "list"})).await;
        let n = o.text.chars().count();
        assert!(n >= least && n <= most, "{result_chars}: {n}");
        assert!(o.text.contains("more (list with status or owner narrows it)."), "{}", o.text);
    }
}

#[test]
fn the_note_for_a_start_or_a_compaction_lists_the_open_tasks_to_fit() {
    let dir = tempfile::tempdir().expect("temp");
    assert!(backlog_note(dir.path(), "n", 2_000).is_none(), "no list");
    let (s, _) = store(dir.path(), "n", system_clock()());
    s.change(|f, at| {
        for i in 0..10 {
            f.add(&[json!({"subject": format!("task {i}")})], at)?;
        }
        f.update(&json!({"id": 1, "status": "completed"}), at)?;
        f.update(&json!({"id": 7, "status": "in_progress"}), at)?;
        Ok(())
    })
    .expect("kept");
    let note = backlog_note(dir.path(), "n", 5_000).expect("note");
    let lines: Vec<&str> = note.lines().collect();
    assert_eq!(lines[0], "(Code Arena: your backlog as it stands, 9 open of 10.)");
    assert_eq!(lines[1], "- #7 [in_progress] task 6", "in progress first: {note}");
    assert_eq!(lines.len(), 10, "{note}");
    assert!(!note.contains("task 0"), "a completed task is not open: {note}");
    for max in [100, 130, 180, 230] {
        let n = backlog_note(dir.path(), "n", max).expect("note");
        assert!(n.chars().count() <= max, "{max}: {}", n.chars().count());
        assert!(n.contains("more open."), "{n}");
    }
    assert!(backlog_note(dir.path(), "n", 30).is_none(), "too small to say anything");
    s.change(|f, at| {
        for id in 2..=10 {
            f.update(&json!({"id": id, "status": "completed"}), at)?;
        }
        Ok(())
    })
    .expect("all done");
    assert!(backlog_note(dir.path(), "n", 5_000).is_none(), "nothing open, nothing said");
}
