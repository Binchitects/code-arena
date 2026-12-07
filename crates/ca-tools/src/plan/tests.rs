use super::*;

fn cmd(c: &str) -> bool {
    c.starts_with("cargo") || c.starts_with("npm")
}

fn apply(p: &Plan, args: Value) -> Result<(Plan, Vec<String>), PlanError> {
    p.apply(&args, &cmd, &mut Refusals::new())
}

#[test]
fn a_plan_written_whole_then_changed_step_by_step() {
    let (p, _) = apply(
        &Plan::default(),
        json!({"title": "Fix the parser", "goal": "Numbers with exponents parse", "steps": [
            {"title": "Write a failing test", "check": "cargo test -p parser exponent"},
            {"title": "Fix the lexer", "files": ["src/lex.rs"], "depends_on": [1]},
            {"title": "Docs", "check": "the README says so"}
        ]}),
    )
    .expect("made");
    assert_eq!(p.steps.iter().map(|s| s.number).collect::<Vec<_>>(), vec![1, 2, 3]);
    assert_eq!(p.steps[1].depends_on, vec![1]);
    let (p, _) = apply(&p, json!({"steps": [{"number": 1, "status": "doing"}]})).expect("begun");
    assert_eq!(p.current().map(|s| s.number), Some(1));
    // Done only once its command passed.
    let e = apply(&p, json!({"steps": [{"number": 1, "status": "done"}]})).expect_err("not yet");
    assert!(e.0.contains("only once its check passed"), "{e}");
    let ran =
        p.ran("cd crates && cargo test -p parser exponent 2>&1 | tail -5", false, "1 failed", "t").expect("its check");
    let e = apply(&ran, json!({"steps": [{"number": 1, "status": "done"}]})).expect_err("failed");
    assert!(e.0.contains("failed last time"), "{e}");
    let ran = ran.ran("cargo test -p parser exponent", true, "ok", "t").expect("its check");
    let (p, _) = apply(&ran, json!({"steps": [{"number": 1, "status": "done"}]})).expect("done");
    assert_eq!(p.done(), 1);
    // A check in words is the model's to judge.
    let (p, _) = apply(&p, json!({"steps": [{"number": 3, "status": "done"}]})).expect("words");
    assert_eq!(p.done(), 2);
    // Removing a step takes it out of what waits for it.
    let (p, _) = apply(&p, json!({"steps": [{"number": 1, "remove": true}]})).expect("removed");
    assert!(p.steps.iter().all(|s| s.depends_on.is_empty()));
    assert!(p.text().contains("1 of 2 done."), "{}", p.text());
}

#[test]
fn a_call_is_read_kindly_and_said_back() {
    let (p, mended) = apply(
        &Plan::default(),
        json!({"steps": "[{\"id\": \"#1\", \"description\": \"look\", \"status\": \"in_progress\"}, {\"name\": \"fix\", \"dependsOn\": [1]}]"}),
    )
    .expect("made");
    assert!(mended.iter().any(|m| m.contains("string of JSON")));
    assert_eq!(p.steps[0].title, "look");
    assert_eq!(p.steps[0].status, DOING);
    assert_eq!(p.steps[1].depends_on, vec![1]);
    assert_eq!(p.title, "Plan");
}

#[test]
fn what_arenas_rules_refuse() {
    let base = apply(&Plan::default(), json!({"steps": [{"title": "a"}, {"title": "b"}]})).expect("made").0;
    let e = apply(&base, json!({"steps": [{"number": 1, "depends_on": [2]}, {"number": 2, "depends_on": [1]}]}))
        .expect_err("circle");
    assert!(e.0.contains("circle"), "{e}");
    let e = apply(&base, json!({"steps": [{"number": 1, "depends_on": [9]}]})).expect_err("no such");
    assert!(e.0.contains("does not have"), "{e}");
    let e = apply(&base, json!({"steps": [{"number": 7, "status": "done"}]})).expect_err("no step");
    assert!(e.0.contains("no step 7"), "{e}");
    let e = apply(&base, json!({"steps": [{"number": 1, "status": "maybe"}]})).expect_err("status");
    assert!(e.0.contains("one of todo, doing"), "{e}");
    assert!(apply(&base, json!({"steps": [{"check": "x"}]})).is_err(), "a new step needs a title");
}

#[test]
fn one_step_doing_at_a_time() {
    let base =
        apply(&Plan::default(), json!({"steps": [{"title": "a", "status": "doing"}, {"title": "b"}]})).expect("made").0;
    let (p, mended) = apply(&base, json!({"steps": [{"number": 2, "status": "doing"}]})).expect("moved on");
    assert_eq!(p.current().map(|s| s.number), Some(2));
    assert_eq!(p.steps[0].status, TODO);
    assert!(mended[0].contains("step 1 was doing"));
}

#[test]
fn checks_are_told_from_the_commands_that_run_them() {
    assert!(runs("cargo test", "cargo test"));
    assert!(runs("cd src && cargo  test", "cargo test"));
    assert!(runs("cargo test 2>&1 | tail -20", "cargo test"));
    assert!(!runs("cargo test -p other", "cargo test"));
    assert!(!runs("cargo build", ""));
}

#[test]
fn arenas_shape_and_back_from_the_store() {
    let (p, _) =
        apply(&Plan::default(), json!({"title": "T", "steps": [{"title": "a", "check": "npm test"}]})).expect("made");
    let v = p.to_arena("/repo");
    assert_eq!(v["steps"][0]["dependsOn"], json!([]));
    assert_eq!(v["place"], "/repo");
    let back: Plan = serde_json::from_str(&serde_json::to_string(&p).expect("json")).expect("back");
    assert_eq!(back, p);
}

#[tokio::test]
async fn the_tool_proposes_in_plan_mode_and_reads_with_nothing() {
    let (_d, mut ctx) = crate::testing::context();
    ctx.planning = true;
    let o = PlanTool.run(json!({"title": "T", "steps": [{"title": "a"}]}), &ctx).await;
    assert!(!o.is_error, "{}", o.text);
    assert!(o.text.contains("proposed"));
    assert_eq!(ctx.plan.get().review.as_deref(), Some(PROPOSED));
    let o = PlanTool.run(json!({}), &ctx).await;
    assert!(o.text.starts_with("Plan: T"));
    let changed = Arc::new(Mutex::new(0));
    let c2 = changed.clone();
    ctx.plan.on_change(Arc::new(move |_| *c2.lock().expect("n") += 1));
    let begun = Arc::new(Mutex::new(Vec::new()));
    let b2 = begun.clone();
    ctx.plan.on_begin(Arc::new(move |n| b2.lock().expect("b").push(n)));
    PlanTool.run(json!({"steps": [{"number": 1, "status": "doing"}]}), &ctx).await;
    assert_eq!(*changed.lock().expect("n"), 1);
    assert_eq!(*begun.lock().expect("b"), vec![1]);
    // Read, or given back as it was: no change is made or told.
    let made = ctx.plan.changes();
    for same in [json!({}), json!({"steps": []}), json!({"steps": [{"number": 1, "status": "doing"}]})] {
        let o = PlanTool.run(same.clone(), &ctx).await;
        assert!(!o.is_error && o.text.starts_with("Plan: T"), "{same}: {}", o.text);
    }
    assert_eq!((ctx.plan.changes(), *changed.lock().expect("n")), (made, 1));
    // A change refused: why, and the plan as it stands.
    let o = PlanTool.run(json!({"steps": [{"number": 9, "status": "done"}]}), &ctx).await;
    assert!(o.is_error);
    assert!(o.text.starts_with("The plan has no step 9"), "{}", o.text);
    assert!(o.text.contains("The plan is as it was:\nPlan: T"), "{}", o.text);
}

#[test]
fn a_long_plan_is_said_within_its_bound_a_line_a_step_then_the_steps_done_by_number() {
    let steps: Vec<Value> = (1..=MOST_STEPS)
        .map(|n| {
            json!({"title": format!("step {n} error: it failed {}", "t".repeat(400)), "check": "the page shows it",
                   "files": (0..50).map(|f| format!("src/{f}.rs")).collect::<Vec<_>>(), "notes": "n".repeat(3000),
                   "status": if n < 150 { "done" } else if n == 150 { "doing" } else { "todo" }})
        })
        .collect();
    let (p, _) = apply(&Plan::default(), json!({"title": "Big", "steps": steps.clone()})).expect("made");
    assert!(p.text().chars().count() > RESULT_CHARS);
    let t = p.text_within(RESULT_CHARS);
    assert!(t.chars().count() <= RESULT_CHARS, "{}", t.chars().count());
    assert!(t.starts_with("Plan: Big\nDone: steps 1, 2, 3,"), "{t}");
    assert!(t.ends_with("more steps not done.\n149 of 200 done."), "{t}");
    // Titles that look like errors are steps, not a command's output: no lines are listed as errors.
    assert!(!t.contains("look like errors"), "{t}");
    // The steps not done that fit, in their order, the one doing first among them.
    assert!(t.contains("\n150. [doing] step 150 error: it failed"), "{t}");
    let shown = t.lines().filter(|l| l.contains(". [todo] ")).count();
    assert!(shown > 0 && t.contains(&format!("+{} more steps not done.", 50 - shown)), "{t}");
    // The doing step is kept when it is the last: the others give way to it.
    let mut last_doing = steps.clone();
    last_doing[149]["status"] = json!("todo");
    last_doing[199]["status"] = json!("doing");
    let (p, _) = apply(&Plan::default(), json!({"title": "t".repeat(9_000), "steps": last_doing})).expect("made");
    let t = p.text_within(RESULT_CHARS);
    assert!(t.chars().count() <= RESULT_CHARS, "{}", t.chars().count());
    assert!(t.contains("\n200. [doing] step 200"), "{t}");
    assert!(t.lines().next().is_some_and(|l| l.chars().count() < 300), "a long title is cut");
    // A short plan is said whole.
    let (small, _) =
        apply(&Plan::default(), json!({"title": "Small", "steps": [{"title": "a", "notes": "why"}]})).expect("made");
    assert_eq!(small.text_within(RESULT_CHARS), small.text());
    // A line a step when that fits: every step on its line.
    let mid: Vec<Value> = (1..=40).map(|n| json!({"title": format!("step {n}"), "notes": "n".repeat(3000)})).collect();
    let (mid, _) = apply(&Plan::default(), json!({"title": "Mid", "steps": mid})).expect("made");
    assert!(mid.text().chars().count() > RESULT_CHARS);
    let t = mid.text_within(RESULT_CHARS);
    assert!(t.contains("\n40. [todo] step 40\n0 of 40 done."), "{t}");
    assert!(!t.contains("notes:"), "{t}");
}

/// A project with a script a check may run.
fn with_script() -> (tempfile::TempDir, Context) {
    let (d, ctx) = crate::testing::context();
    std::fs::write(ctx.workspace.root().join("verify.sh"), "exit 0\n").expect("script");
    (d, ctx)
}

#[tokio::test]
async fn a_check_written_as_a_sentence_does_not_hold_a_step_back() {
    let (_d, ctx) = with_script();
    // As a run had it: its first word runs, the rest is what to see.
    let made = PlanTool
        .run(json!({"steps": [{"title": "Verify", "check": "./verify.sh output shows all modules passing"}]}), &ctx)
        .await;
    assert!(!made.is_error, "{}", made.text);
    let o = PlanTool.run(json!({"steps": [{"number": 1, "status": "done"}]}), &ctx).await;
    assert!(!o.is_error, "{}", o.text);
    assert_eq!(ctx.plan.get().done(), 1);
    assert_eq!(ctx.plan.get().steps[0].notes, None);
}

#[tokio::test]
async fn a_done_refused_twice_passes_the_third_time_with_a_note() {
    let (_d, ctx) = with_script();
    let steps = json!({"steps": [{"title": "a", "check": "./verify.sh --all"}, {"title": "b", "check": "./verify.sh", "notes": "kept"}]});
    assert!(!PlanTool.run(steps, &ctx).await.is_error);
    ctx.plan.ran("./verify.sh", false, "1 failed");
    // Both asked done in one call: each is refused twice, then passes.
    let done = json!({"steps": [{"number": 1, "status": "done"}, {"number": 2, "status": "done"}]});
    for n in 1..=2 {
        let o = PlanTool.run(done.clone(), &ctx).await;
        assert!(o.is_error, "refusal {n}: {}", o.text);
        assert!(
            o.text.starts_with(
                "Step 1 is done only once its check passed: run it with run_shell (`./verify.sh --all`) since the step began.\n"
            ),
            "{}",
            o.text
        );
        assert_eq!(ctx.plan.get().done(), 0);
    }
    let o = PlanTool.run(done, &ctx).await;
    assert!(!o.is_error, "{}", o.text);
    let p = ctx.plan.get();
    assert_eq!(p.done(), 2);
    assert_eq!(p.steps[0].notes.as_deref(), Some("Marked done without its check passing: no run of it was recorded."));
    assert_eq!(p.steps[1].notes.as_deref(), Some("kept\nMarked done without its check passing: it failed last time."));
    assert!(
        o.text.ends_with(
            "\n(Read so: step 1 is done though its check did not pass (refused twice before): say so in your answer; step 2 is done though its check did not pass (refused twice before): say so in your answer.)"
        ),
        "{}",
        o.text
    );
}

#[tokio::test]
async fn refusals_are_counted_anew_for_another_check_or_another_plan() {
    let (_d, ctx) = with_script();
    let done = json!({"steps": [{"number": 1, "status": "done"}]});
    let make = json!({"clear": true, "steps": [{"title": "a", "check": "./verify.sh"}]});
    assert!(!PlanTool.run(make.clone(), &ctx).await.is_error);
    assert!(PlanTool.run(done.clone(), &ctx).await.is_error);
    // Loaded over the plan (as `run_steps` does with the steps it begins): the count stands.
    ctx.plan.load(ctx.plan.get());
    // Beginning the step again does not start the count again: it would never end.
    assert!(!PlanTool.run(json!({"steps": [{"number": 1, "status": "doing"}]}), &ctx).await.is_error);
    assert!(PlanTool.run(done.clone(), &ctx).await.is_error);
    assert!(!PlanTool.run(done.clone(), &ctx).await.is_error, "refused twice already");
    assert!(
        !PlanTool
            .run(json!({"steps": [{"number": 1, "status": "todo", "check": "./verify.sh -x"}]}), &ctx)
            .await
            .is_error
    );
    assert!(PlanTool.run(done.clone(), &ctx).await.is_error, "another check");
    assert!(PlanTool.run(done.clone(), &ctx).await.is_error);
    assert!(!PlanTool.run(make, &ctx).await.is_error);
    assert!(PlanTool.run(done.clone(), &ctx).await.is_error, "another plan");
    assert!(PlanTool.run(done.clone(), &ctx).await.is_error);
    assert!(!PlanTool.run(done, &ctx).await.is_error);
}

#[tokio::test]
async fn a_call_that_fails_for_something_else_or_names_a_step_twice_is_one_refusal_at_most() {
    let (_d, ctx) = with_script();
    assert!(!PlanTool.run(json!({"steps": [{"title": "a", "check": "./verify.sh"}]}), &ctx).await.is_error);
    // The refusal is not what these calls answer: not counted.
    let bad = json!({"steps": [{"number": 1, "status": "done"}, {"number": 1, "status": "bogus"}]});
    for _ in 0..2 {
        assert!(PlanTool.run(bad.clone(), &ctx).await.text.starts_with("A step's status is one of"));
    }
    let thrice = json!({"steps": [{"number": 1, "status": "done"}, {"number": 1, "status": "done"}, {"number": 1, "status": "done"}]});
    assert!(PlanTool.run(thrice, &ctx).await.is_error);
    let done = json!({"steps": [{"number": 1, "status": "done"}]});
    assert!(PlanTool.run(done.clone(), &ctx).await.is_error, "the second refusal");
    assert!(!PlanTool.run(done, &ctx).await.is_error);
}

#[test]
fn a_sentence_is_told_from_a_command_line() {
    for sentence in [
        "python3 verify.py output shows all modules passing",
        "cargo test passes",
        "make sure the README says so",
        "python3 verify.py doesn't fail and each module is fixed.",
    ] {
        assert!(is_prose(sentence), "{sentence}");
    }
    for command in [
        "cargo test -p parser exponent",
        "python3 -m pytest -q -k \"parser and the lexer\"",
        "python3 -c 'assert x is None'",
        "grep -q --count=with src/a.rs",
        "make all && ./check.sh with-flags 2>&1 | tail -5",
        "`npm test --silent`",
        "./verify.sh | grep -q passed",
        "make all && grep -c the README.md",
    ] {
        assert!(!is_prose(command), "{command}");
    }
}
