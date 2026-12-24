//! A turn that goes round in a circle is told so, three times at most, and the third time it is asked to say what
//! blocks it and ends; a turn that wrote code and ran nothing is sent back once to run the project's tests.

mod common;

use ca_agent::policy::Mode;
use common::*;
use serde_json::json;

const REPEATED: &str = "(Code Arena: your last";
const STILL: &str = "(Code Arena: you are still repeating yourself";
const KEPT: &str = "(Code Arena: you kept repeating yourself";
const CHANGED: &str = "(Code Arena: you changed";

fn read(n: usize, path: &str) -> String {
    call(n, "read_file", json!({"path": path}))
}

fn files(names: &[&str]) -> tempfile::TempDir {
    let d = tempfile::tempdir().expect("temp");
    for n in names {
        std::fs::write(d.path().join(n), format!("contents of {n}\n")).expect("write");
    }
    d
}

#[tokio::test]
async fn a_b_a_b_in_six_steps_is_one_note_and_the_turn_goes_on() {
    let d = files(&["a.rs", "b.rs"]);
    let mut answers: Vec<String> = (1..=6).map(|n| read(n, if n % 2 == 1 { "a.rs" } else { "b.rs" })).collect();
    answers.push(say("Both read."));
    let (server, seen) = model(answers, "unused").await;
    let mut a = agent(&server, d.path(), file_tools(), ca_agent::Window::default(), Mode::Yolo, "sys");
    let out = a.turn("Read them.", &mut Quiet).await.expect("turn");
    assert_eq!(out.answer, "Both read.");
    assert_eq!(out.steps, 7);
    let reqs = main_requests(&seen);
    assert_eq!(reqs.len(), 7);
    // The note comes after the fourth step's results, once, and stays in every request after it.
    assert!(notes_in(&reqs[3], REPEATED).is_empty(), "not before the fourth step ended");
    let notes = notes_in(&reqs[4], REPEATED);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].starts_with("(Code Arena: your last 4 steps repeated one another: two calls in turn: read_file {\"path\":\"a.rs\"} and read_file {\"path\":\"b.rs\"}.")
            && notes[0].ends_with("Doing it again will not change the result: try something else, or say what blocks you.)"),
        "{}",
        notes[0]
    );
    assert_eq!(notes_in(&reqs[6], STILL).len() + notes_in(&reqs[6], KEPT).len(), 0, "no second level");
    assert!(reqs.iter().all(|r| r["tool_choice"].is_null()), "every request had its tools");
}

#[tokio::test]
async fn the_same_failing_command_gets_a_note_a_stronger_note_and_then_a_request_with_no_tool_that_ends_the_turn() {
    let d = files(&["a.rs"]);
    // The output differs each time: the command and its failure are what repeat.
    let run = |n| call(n, "run_shell", json!({"command": "echo failed at $(date +%N)   ; exit 1"}));
    let mut answers: Vec<String> = (1..=7).map(run).collect();
    answers.push(say("I ran the tests seven times and they fail the same way; nothing I changed matters."));
    answers.push(say("never asked"));
    let (server, seen) = model(answers, "unused").await;
    let mut a = agent(&server, d.path(), shell_tools(), ca_agent::Window::default(), Mode::Yolo, "sys");
    let out = a.turn("Run the tests until they pass.", &mut Quiet).await.expect("turn");
    assert_eq!(out.steps, 8, "seven commands and the answer it was asked for");
    assert!(out.answer.starts_with("I ran the tests seven times"), "{}", out.answer);
    let reqs = all_requests(&seen);
    assert_eq!(reqs.len(), 8, "the turn ended with that answer: no ninth request");
    assert_eq!(notes_in(&reqs[3], REPEATED).len(), 1, "after the third run");
    assert_eq!(notes_in(&reqs[5], STILL).len(), 1, "after the fifth");
    let last = &reqs[7];
    assert_eq!(notes_in(last, KEPT).len(), 1, "after the seventh");
    assert_eq!(last["tool_choice"], "none", "no tool to call in the last request");
    assert!(reqs[..7].iter().all(|r| r["tool_choice"].is_null()));
    assert_eq!(
        last["tools"].to_string(),
        reqs[6]["tools"].to_string(),
        "the tools are as they were, so that the engine's cache holds (as a summary's request keeps them)"
    );
    let note = notes_in(last, KEPT).remove(0);
    assert!(note.ends_with("Stop now and call no tool: say what you tried and what blocks you.)"), "{note}");
    assert!(note.contains("the command failed again and again with no file changed: {\"command\":\"echo failed at $(date +%N) ; exit 1\"}"), "{note}");
}

#[tokio::test]
async fn a_long_varied_turn_is_untouched() {
    let names: Vec<String> = (0..40).map(|i| format!("f{i}.rs")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let d = files(&refs);
    let mut answers: Vec<String> = names.iter().enumerate().map(|(i, n)| read(i + 1, n)).collect();
    answers.push(say("All forty read."));
    let (server, seen) = model(answers, "unused").await;
    let mut a = agent(
        &server,
        d.path(),
        file_tools(),
        ca_agent::Window::new(Some(131_000), Some(8_000), Some(80), 25),
        Mode::Yolo,
        "sys",
    );
    let out = a.turn("Read them all.", &mut Quiet).await.expect("turn");
    assert_eq!((out.answer.as_str(), out.steps), ("All forty read.", 41));
    for r in main_requests(&seen) {
        assert!(
            notes_in(&r, "(Code Arena: your last").is_empty()
                && notes_in(&r, STILL).is_empty()
                && notes_in(&r, KEPT).is_empty()
        );
        assert!(r["tool_choice"].is_null());
    }
}

/// A program of a test's own. A process of its own writes it: one this program had open could be held by a process
/// another test is starting, and running it then fails with "Text file busy".
fn program(path: &std::path::Path, text: &str) {
    if cfg!(windows) {
        return std::fs::write(path, text).expect("write");
    }
    let ok = std::process::Command::new("sh")
        .args(["-c", "printf %s \"$1\" > \"$2\" && chmod 755 \"$2\"", "sh", text])
        .arg(path)
        .status()
        .expect("sh");
    assert!(ok.success());
}

/// A project that has tests, and one that has none. The tests are run by a program of its own (a Gradle project's
/// `gradlew`), so that nothing has to be installed: they fail as long as add() of calc.py takes away or multiplies.
fn project(tests: bool) -> tempfile::TempDir {
    let d = tempfile::tempdir().expect("temp");
    std::fs::write(d.path().join("old.py"), "x = 1\n").expect("write");
    if tests {
        for n in ["build.gradle", "gradlew.bat"] {
            std::fs::write(d.path().join(n), "").expect("write");
        }
        program(
            &d.path().join("gradlew"),
            "#!/bin/sh\nif grep -q 'a [-*] b' calc.py; then echo 'CalcTest > adds() FAILED'; echo '    AssertionError: 3 expected'; exit 1; fi\necho ok\n",
        );
    }
    d
}

fn write_py(n: usize) -> String {
    call(n, "write_file", json!({"path": "calc.py", "content": format!("def add(a, b):\n    return a + b  # {n}\n")}))
}

fn test(n: usize) -> String {
    call(n, "run_shell", json!({"command": "./gradlew test"}))
}

const NUDGE: &str = "(Code Arena: you changed 1 file and ran nothing after the last change. Run `./gradlew test` and say what it gave, or say why you did not.)";

async fn turn_of(
    d: &tempfile::TempDir,
    mode: Mode,
    answers: Vec<String>,
) -> (ca_agent::TurnOutcome, Vec<serde_json::Value>) {
    let (server, seen) = model(answers, "unused").await;
    let mut a = agent(
        &server,
        d.path(),
        shell_tools(),
        ca_agent::Window::new(Some(131_000), Some(8_000), Some(80), 25),
        mode,
        "sys",
    );
    let out = a.turn("Write calc.py with add().", &mut Quiet).await.expect("turn");
    (out, main_requests(&seen))
}

#[tokio::test]
async fn code_written_and_not_run_is_sent_back_once_and_the_turn_ends_after_the_run() {
    let d = project(true);
    let (out, reqs) = turn_of(&d, Mode::Yolo, vec![write_py(1), say("Done."), test(3), say("It ran: all pass.")]).await;
    assert_eq!(out.steps, 4);
    assert!(out.answer.ends_with("It ran: all pass."), "{}", out.answer);
    assert_eq!(reqs[2]["messages"].as_array().expect("m").last().expect("last")["content"], NUDGE);
    assert!(notes_in(&reqs[1], CHANGED).is_empty(), "not before the answer");
}

#[tokio::test]
async fn a_run_after_the_change_spares_the_turn() {
    let d = project(true);
    let (out, reqs) = turn_of(&d, Mode::Yolo, vec![write_py(1), test(2), say("Done.")]).await;
    assert_eq!(out.steps, 3);
    assert!(reqs.iter().all(|r| notes_in(r, CHANGED).is_empty()));
}

#[tokio::test]
async fn a_read_only_turn_and_plan_mode_are_not_sent_back() {
    let d = project(true);
    let (out, reqs) = turn_of(&d, Mode::Yolo, vec![read(1, "old.py"), say("It sets x.")]).await;
    assert_eq!(out.steps, 2);
    assert!(reqs.iter().all(|r| notes_in(r, CHANGED).is_empty()));
    // Plan mode refuses the write: nothing was changed, nothing is checked.
    let d = project(true);
    let (out, reqs) = turn_of(&d, Mode::Plan, vec![write_py(1), say("I would add calc.py.")]).await;
    assert_eq!(out.steps, 2);
    assert!(reqs.iter().all(|r| notes_in(r, CHANGED).is_empty()));
    assert!(!d.path().join("calc.py").exists());
}

#[tokio::test]
async fn the_nudge_is_sent_once_when_it_is_ignored() {
    let d = project(true);
    let (out, reqs) = turn_of(&d, Mode::Yolo, vec![write_py(1), say("Done."), say("Done, really.")]).await;
    assert_eq!(out.steps, 3, "the answer after the note ends the turn");
    let n: usize = reqs.iter().map(|r| notes_in(r, CHANGED).len()).max().expect("some");
    assert_eq!(n, 1);
    assert_eq!(reqs.len(), 3);
}

#[tokio::test]
async fn a_repo_with_no_test_marker_and_notes_written_after_the_run_never_send_it_back() {
    // R6-shaped: no test file or marker; the work is checked by a command of the task's own, then FINAL.txt written.
    let d = project(false);
    let own = shell(2, "echo checked");
    let write_final = |n| call(n, "write_file", json!({"path": "FINAL.txt", "content": "done\n"}));
    let (out, reqs) = turn_of(&d, Mode::Yolo, vec![write_py(1), own, write_final(3), say("Done.")]).await;
    assert_eq!(out.steps, 4);
    assert!(reqs.iter().all(|r| notes_in(r, CHANGED).is_empty()));
    // Code written and nothing run, with no command to run: no nudge either.
    let d = project(false);
    let (out, reqs) = turn_of(&d, Mode::Yolo, vec![write_py(1), say("Done.")]).await;
    assert_eq!(out.steps, 2);
    assert!(reqs.iter().all(|r| notes_in(r, CHANGED).is_empty()));
    // With tests, a note or a data file written after the run is no change to check.
    let d = project(true);
    let (out, _) = turn_of(&d, Mode::Yolo, vec![write_py(1), test(2), write_final(3), say("Done.")]).await;
    assert_eq!(out.steps, 4);
}

#[tokio::test]
async fn code_written_after_a_run_in_a_project_with_tests_is_sent_back() {
    let d = project(true);
    let (out, reqs) =
        turn_of(&d, Mode::Yolo, vec![write_py(1), test(2), write_py(3), say("Done."), test(5), say("Ran.")]).await;
    assert_eq!(out.steps, 6);
    assert_eq!(reqs[4]["messages"].as_array().expect("m").last().expect("last")["content"], NUDGE);
}

fn shell(n: usize, command: &str) -> String {
    call(n, "run_shell", json!({"command": command}))
}

fn last_note(req: &serde_json::Value) -> String {
    req["messages"].as_array().expect("m").last().expect("last")["content"].as_str().unwrap_or_default().to_string()
}

/// What the last call before a request gave.
fn last_result(req: &serde_json::Value) -> String {
    let all = req["messages"].as_array().expect("m");
    let last = all.iter().rev().find(|m| m["role"] == "tool").expect("a result");
    last["content"].as_str().unwrap_or_default().to_string()
}

fn write_as(n: usize, op: &str) -> String {
    call(n, "write_file", json!({"path": "calc.py", "content": format!("def add(a, b):\n    return a {op} b\n")}))
}

#[tokio::test]
async fn a_command_that_checks_nothing_does_not_spare_the_turn() {
    let d = project(true);
    let (out, reqs) =
        turn_of(&d, Mode::Yolo, vec![write_py(1), shell(2, "echo done"), say("Done."), say("Not run.")]).await;
    assert_eq!(out.steps, 4);
    let n = last_note(&reqs[3]);
    assert!(n.contains("nothing you ran after the last change checks it. Run `./gradlew test`"), "{n}");
}

#[tokio::test]
async fn a_check_that_failed_is_sent_back_once_and_what_was_written_since_it_passed_is_named() {
    let d = project(true);
    let answers = vec![
        write_as(1, "+"),
        test(2),
        write_as(3, "-"),
        write_as(4, "*"),
        test(5),
        say("Done."),
        say("It still fails: add multiplies."),
    ];
    let (out, reqs) = turn_of(&d, Mode::Yolo, answers).await;
    assert_eq!(out.steps, 7, "sent back once, then it ends");
    let result = last_note(&reqs[5]);
    assert!(result.contains("it passed before; changed since: calc.py. restore_passing can put them back"), "{result}");
    let n = last_note(&reqs[6]);
    assert!(n.contains("the last check, `./gradlew test`, failed") && n.contains("AssertionError"), "{n}");
}

#[tokio::test]
async fn a_check_that_passes_adds_nothing_to_the_turn() {
    let d = project(true);
    let (out, reqs) = turn_of(&d, Mode::Yolo, vec![write_as(1, "+"), test(2), say("Done.")]).await;
    assert_eq!(out.steps, 3);
    assert!(!last_note(&reqs[2]).contains("Code Arena"), "{}", last_note(&reqs[2]));
}

#[tokio::test]
async fn a_fix_is_shown_by_the_steps_own_command_before_and_after_it() {
    let d = project(true);
    let plan = |n, step: serde_json::Value| call(n, "plan", json!({"title": "Mend add", "steps": [step]}));
    let answers = vec![
        write_as(1, "-"),
        plan(2, json!({"title": "Mend it", "status": "doing", "reproduce": "./gradlew test"})),
        test(3),
        write_as(4, "*"),
        test(5),
        write_as(6, "+"),
        test(7),
        plan(8, json!({"number": 1, "status": "done"})),
        say("Mended."),
    ];
    let (server, seen) = model(answers, "unused").await;
    let mut tools = shell_tools();
    tools.push(std::sync::Arc::new(ca_tools::plan::PlanTool));
    let window = ca_agent::Window::new(Some(131_000), Some(8_000), Some(80), 25);
    let mut a = agent(&server, d.path(), tools, window, Mode::Yolo, "sys");
    let mut told = Notices::default();
    let out = a.turn("Mend add().", &mut told).await.expect("turn");
    assert_eq!(out.steps, 9);
    let reqs = main_requests(&seen);
    const ASKS: &str = "check whether the test itself is wrong";
    let gave = |n: usize| last_result(&reqs[n]);
    assert!(gave(3).contains("FAILED") && !gave(3).contains(ASKS), "nothing was changed yet: {}", gave(3));
    assert!(gave(5).contains(ASKS), "{}", gave(5));
    assert!(gave(7).contains("ok") && !gave(7).contains("Code Arena"), "{}", gave(7));
    let shown = "Step 1 of the plan, reproduce: ./gradlew test (failed before, passes now).";
    assert!(told.0.iter().any(|t| t == shown), "{:?}", told.0);
}
