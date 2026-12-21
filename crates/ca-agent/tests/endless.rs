//! A run that persists (`agent.persistence`: `-p`, a chat, the IDE, the web page) does not give up on its own while
//! work is left: at each point where a turn ended with work left it recovers (the model's context started afresh
//! with the task, the plan and the files written; a provider waited for; a blocker questioned once), goes past the
//! old limit, and ends once the work is done. With persistence off, each ends as it did. `unattended` below: nobody
//! can answer (`-p`); not: a chat, where the person can.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ca_agent::policy::Mode;
use common::*;
use serde_json::{Value, json};
use wiremock::{Mock, MockServer, Request as WireRequest, Respond, ResponseTemplate};

const AFRESH: &str = "(Code Arena: this run has nobody to answer and goes on until the work is done";
const AFRESH_CHAT: &str = "(Code Arena: this task goes on until the work is done";

/// The notes of a fresh start in a request, of either wording.
fn afresh_notes(r: &Value) -> Vec<String> {
    let mut n = notes_in(r, AFRESH);
    n.extend(notes_in(r, AFRESH_CHAT));
    n
}

fn tools() -> Vec<Arc<dyn ca_tools::Tool>> {
    let mut t = file_tools();
    t.push(Arc::new(ca_tools::plan::PlanTool));
    t
}

fn plan() -> String {
    call(
        1,
        "plan",
        json!({"title": "Two files", "steps": [
            {"title": "Make a.txt", "files": ["a.txt"]},
            {"title": "Make b.txt", "files": ["b.txt"]}]}),
    )
}

fn write(n: usize, name: &str) -> String {
    call(n, "write_file", json!({"path": name, "content": "x\n"}))
}

fn all_done(n: usize) -> String {
    call(n, "plan", json!({"steps": [{"number": 1, "status": "done"}, {"number": 2, "status": "done"}]}))
}

/// Words cut at the limit of one answer.
fn cut_say(text: &str) -> String {
    let event = json!({"choices": [{"delta": {"content": text}, "finish_reason": "length"}]});
    format!("data: {event}\n\ndata: [DONE]\n\n")
}

/// A call cut at the limit of one answer, its arguments half written.
fn cut_call(n: usize) -> String {
    let args = r#"{"path": "big.txt", "content": "the same long start"#;
    let event = json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": format!("k{n}"), "function": {"name": "write_file", "arguments": args}}]}, "finish_reason": "length"}]});
    format!("data: {event}\n\ndata: [DONE]\n\n")
}

/// An agent over `server` that persists as `persist` says, where nobody can answer when `unattended`; its waits
/// between recoveries are none.
fn agent_over(server: &MockServer, d: &tempfile::TempDir, persist: Option<bool>, unattended: bool) -> ca_agent::Agent {
    let mut a = agent(server, d.path(), tools(), ca_agent::Window::default(), Mode::Yolo, "sys");
    a.persist = persist;
    if unattended {
        a.gateway.unattended();
    }
    a.gateway.retry_delay = Duration::ZERO;
    a
}

async fn run(
    persist: Option<bool>,
    unattended: bool,
    answers: Vec<String>,
) -> (Result<ca_agent::TurnOutcome, ca_agent::TurnError>, Vec<Value>, tempfile::TempDir) {
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) = model(answers, "## Goal\nthe summary").await;
    let mut a = agent_over(&server, &d, persist, unattended);
    let out = a.turn("Make a.txt and b.txt.", &mut Quiet).await;
    (out, all_requests(&seen), d)
}

/// The first request after a fresh start: it holds the note, and not what was read and said before it.
fn after_afresh(reqs: &[Value]) -> (usize, &Value) {
    reqs.iter().enumerate().find(|(_, r)| !afresh_notes(r).is_empty()).expect("a request after a fresh start")
}

fn assert_afresh(req: &Value, why: &str) {
    let notes = afresh_notes(req);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains(why), "{}", notes[0]);
    let msgs = req["messages"].as_array().expect("messages");
    // The instructions, the task, the note: nothing of the turn's steps before it.
    assert_eq!(msgs.len(), 3, "{msgs:?}");
    assert_eq!(msgs[1]["content"], "Make a.txt and b.txt.");
    assert!(msgs.iter().all(|m| m["role"] != "tool"), "{msgs:?}");
}

#[tokio::test]
async fn sent_back_five_times_to_no_avail_it_starts_afresh_and_goes_on_until_the_plan_is_done() {
    let mut answers = vec![plan(), write(2, "a.txt")];
    // The plan keeper's own send-back, five persistence notes, and the sixth end: where it used to stop.
    answers.extend((0..7).map(|_| say("I will carry on with b.txt next.")));
    answers.extend([write(20, "b.txt"), all_done(21), say("Both files are made.")]);
    let (out, reqs, d) = run(Some(true), true, answers).await;
    let out = out.expect("turn");
    assert!(d.path().join("b.txt").exists());
    assert_eq!(out.unfinished, None, "the work got done");
    assert!(out.answer.ends_with("Both files are made."), "{}", out.answer);
    let (at, req) = after_afresh(&reqs);
    assert_eq!(at, 9, "past the old limit of nine requests");
    assert_afresh(req, "you ended your turn 5 times in a row after being sent back to work");
    let note = &afresh_notes(req)[0];
    assert!(note.contains("Files this turn wrote: a.txt.") && note.contains("Make b.txt"), "{note}");
    assert!(
        note.contains("mark each step done in the plan")
            && note.contains("begin a line of your answer with \"BLOCKED:\""),
        "it is told to mark steps done, and how to say a blocker: {note}"
    );
}

#[tokio::test]
async fn sent_back_again_and_again_with_no_file_written_it_starts_afresh_each_time_and_never_ends_on_its_own() {
    let mut answers = vec![plan(), write(2, "a.txt")];
    answers.extend((0..20).map(|_| say("I will carry on with b.txt next.")));
    answers.extend([write(40, "b.txt"), all_done(41), say("Done.")]);
    let (out, reqs, _d) = run(Some(true), true, answers).await;
    assert_eq!(out.expect("turn").unfinished, None);
    // Requests that end with the note: those right after a fresh start.
    let fresh = reqs
        .iter()
        .filter(|r| {
            r["messages"]
                .as_array()
                .and_then(|m| m.last())
                .is_some_and(|m| !afresh_notes(&json!({"messages": [m]})).is_empty())
        })
        .count();
    assert_eq!(fresh, 3, "every sixth end, three times");
}

#[tokio::test]
async fn in_a_chat_it_goes_on_too_and_with_persistence_off_it_ends_as_before() {
    let mut answers = vec![plan(), write(2, "a.txt")];
    answers.extend((0..7).map(|_| say("I will carry on with b.txt next.")));
    answers.extend([write(20, "b.txt"), all_done(21), say("Both files are made.")]);
    // A chat that persists: past the five send-backs it starts afresh, in words true of a chat, and finishes.
    let (out, reqs, d) = run(Some(true), false, answers.clone()).await;
    let out = out.expect("turn");
    assert!(d.path().join("b.txt").exists());
    assert_eq!(out.unfinished, None);
    let (_, req) = after_afresh(&reqs);
    let note = &afresh_notes(req)[0];
    assert!(note.starts_with(AFRESH_CHAT) && !note.contains("nobody to answer"), "{note}");
    assert!(note.contains("ask it as a plain question"), "{note}");
    // Off, in a chat: five times in a row, then the turn ends and says why, as before.
    let (out, reqs, _d) = run(Some(false), false, answers.clone()).await;
    assert_eq!(out.expect("turn").unfinished, None);
    assert_eq!(reqs.len(), 4);
    let mut answers = vec![plan(), write(2, "a.txt")];
    answers.extend((0..8).map(|_| say("I will carry on with b.txt next.")));
    // Off, nobody to answer: the first answer with no tool call (after the plan keeper's own) ends it.
    let (out, reqs, _d) = run(Some(false), true, answers).await;
    assert_eq!(out.expect("turn").unfinished, None);
    assert_eq!(reqs.len(), 4);
}

#[tokio::test]
async fn a_blocker_is_questioned_once_and_another_way_found_ends_the_work_done() {
    let answers = vec![
        plan(),
        write(2, "a.txt"),
        say("BLOCKED: b.txt needs a tool I do not have."),
        write(4, "b.txt"),
        all_done(5),
        say("b.txt is made with write_file after all."),
    ];
    let (out, reqs, d) = run(Some(true), true, answers).await;
    let out = out.expect("turn");
    assert!(d.path().join("b.txt").exists());
    assert!(!out.blocked && out.unfinished.is_none(), "{out:?}");
    let asked = notes_in(&reqs[3], "(Code Arena: you said you are blocked: b.txt needs a tool I do not have.");
    assert_eq!(asked.len(), 1, "questioned once");
}

#[tokio::test]
async fn a_blocker_said_again_after_the_question_ends_the_turn_as_blocked() {
    let answers = vec![
        plan(),
        write(2, "a.txt"),
        say("BLOCKED: the disk is full."),
        call(4, "list_dir", json!({"path": "."})),
        say("I looked again.\nBLOCKED: the disk is still full."),
        say("never"),
    ];
    let (out, reqs, _d) = run(Some(true), true, answers).await;
    let out = out.expect("turn");
    assert!(out.blocked);
    let why = out.unfinished.expect("why");
    assert!(why.starts_with("stopped at a blocker the model reported: the disk is still full"), "{why}");
    assert_eq!(reqs.len(), 5);
    // In a chat that persists, a blocker is questioned once too, in words true of a chat, and said twice ends it.
    let answers = vec![
        plan(),
        write(2, "a.txt"),
        say("BLOCKED: the disk is full."),
        call(4, "list_dir", json!({"path": "."})),
        say("BLOCKED: the disk is still full."),
        say("never"),
    ];
    let (out, reqs, _d) = run(Some(true), false, answers).await;
    assert!(out.expect("turn").blocked);
    assert_eq!(reqs.len(), 5);
    let asked = notes_in(&reqs[3], "(Code Arena: you said you are blocked: the disk is full.");
    assert!(
        asked.len() == 1 && !asked[0].contains("nobody to answer") && asked[0].contains("ask them a plain question")
    );
}

#[tokio::test]
async fn the_repeat_guards_last_word_starts_it_afresh_with_what_it_said_and_it_goes_on() {
    let read = |n| call(n, "list_dir", json!({"path": "."}));
    let mut answers: Vec<String> = (1..=7).map(read).collect();
    answers.push(say("I listed the folder again and again; I should write the files instead."));
    answers.extend([plan(), write(20, "a.txt"), write(21, "b.txt"), all_done(22), say("Both made.")]);
    let (out, reqs, d) = run(Some(true), true, answers.clone()).await;
    let out = out.expect("turn");
    assert!(d.path().join("b.txt").exists());
    assert_eq!(out.unfinished, None);
    // Seven steps, then the request with no tool to call for its last word: where the turn used to end.
    assert_eq!(reqs[7]["tool_choice"], "none");
    let (at, req) = after_afresh(&reqs);
    assert_eq!(at, 8);
    assert_afresh(req, "you kept repeating yourself (the same call again: list_dir");
    assert!(afresh_notes(req)[0].contains("I should write the files instead"), "it is told what it said");
    // Off: the turn ends at that word, unfinished, as before.
    let (out, reqs, _d) = run(Some(false), true, answers).await;
    let why = out.expect("turn").unfinished.expect("why");
    assert!(why.contains("the repeat guard"), "{why}");
    assert_eq!(reqs.len(), 8);
}

#[tokio::test]
async fn an_answer_still_cut_after_forty_carries_starts_afresh_and_the_turn_ends_on_its_answer() {
    let mut answers: Vec<String> = (0..41).map(|i| cut_say(&format!("part {i} "))).collect();
    answers.push(say("Short now: nothing is left to do."));
    let (out, reqs, _d) = run(Some(true), true, answers.clone()).await;
    let out = out.expect("turn");
    assert_eq!(out.unfinished, None);
    assert!(out.answer.ends_with("Short now: nothing is left to do."), "{}", out.answer);
    let (at, req) = after_afresh(&reqs);
    assert_eq!(at, 41, "past the forty carries");
    assert_afresh(req, "your answer was cut off at the limit of one answer 40 times in a row");
    // Off, a chat ends unfinished there, as before.
    let (out, reqs, _d) = run(Some(false), false, answers).await;
    let why = out.expect("turn").unfinished.expect("why");
    assert!(why.contains("cut off at the limit of one answer"), "{why}");
    assert!(reqs.len() < 41, "{}", reqs.len());
}

#[tokio::test]
async fn a_call_cut_four_times_in_the_same_place_starts_afresh_and_is_then_written_in_parts() {
    let mut answers: Vec<String> = (1..=4).map(cut_call).collect();
    answers.extend([
        call(10, "write_file", json!({"path": "big.txt", "content": "part one\n"})),
        call(11, "write_file", json!({"path": "big.txt", "content": "part two\n", "append": true})),
        say("big.txt is written in two parts."),
    ]);
    let (out, reqs, d) = run(Some(true), true, answers.clone()).await;
    let out = out.expect("turn");
    assert_eq!(std::fs::read_to_string(d.path().join("big.txt")).expect("big"), "part one\npart two\n");
    assert_eq!(out.unfinished, None);
    let (at, req) = after_afresh(&reqs);
    assert_eq!(at, 4, "where the fourth cut used to fail the turn");
    assert_afresh(req, "your write_file call was cut off at the limit of one answer 4 times in the same place");
    assert!(afresh_notes(req)[0].contains("first 100 lines"));
    // A chat goes on too.
    let (out, reqs, _d) = run(Some(true), false, answers.clone()).await;
    assert_eq!(out.expect("turn").unfinished, None);
    assert_eq!(after_afresh(&reqs).0, 4);
    // Off, it fails the turn there, as before.
    let (out, _reqs, _d) = run(Some(false), false, answers).await;
    assert!(matches!(out, Err(ca_agent::TurnError::Cut(_))), "{out:?}");
}

/// The first `fail` requests answered with `status`, the rest from the script.
struct Failing {
    fail: usize,
    status: u16,
    body: Value,
    at: AtomicUsize,
    answers: Vec<String>,
    asked: Arc<AtomicUsize>,
}

impl Respond for Failing {
    fn respond(&self, _req: &WireRequest) -> ResponseTemplate {
        self.asked.fetch_add(1, Ordering::SeqCst);
        let i = self.at.fetch_add(1, Ordering::SeqCst);
        if i < self.fail {
            return ResponseTemplate::new(self.status).set_body_json(self.body.clone());
        }
        match self.answers.get(i - self.fail) {
            Some(a) => ResponseTemplate::new(200).set_body_string(a.clone()),
            None => ResponseTemplate::new(400).set_body_json(json!({"error": {"message": "past the script"}})),
        }
    }
}

async fn failing(
    fail: usize,
    status: u16,
    body: Value,
    persist: Option<bool>,
) -> (Result<ca_agent::TurnOutcome, ca_agent::TurnError>, usize, Vec<String>) {
    failing_as(true, fail, status, body, persist).await
}

async fn failing_as(
    unattended: bool,
    fail: usize,
    status: u16,
    body: Value,
    persist: Option<bool>,
) -> (Result<ca_agent::TurnOutcome, ca_agent::TurnError>, usize, Vec<String>) {
    let server = MockServer::start().await;
    let asked = Arc::new(AtomicUsize::new(0));
    let answers = vec![write(1, "a.txt"), say("a.txt is made.")];
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(Failing { fail, status, body, at: AtomicUsize::new(0), answers, asked: asked.clone() })
        .mount(&server)
        .await;
    let d = tempfile::tempdir().expect("temp");
    let mut a = agent_over(&server, &d, persist, unattended);
    let mut told = Told::default();
    let out = a.turn("Make a.txt.", &mut told).await;
    (out, asked.load(Ordering::SeqCst), told.0.lock().expect("told").clone())
}

#[derive(Default)]
struct Told(Mutex<Vec<String>>);
impl ca_agent::Events for Told {
    fn notice(&mut self, text: &str) {
        self.0.lock().expect("told").push(text.to_string());
    }
}

#[tokio::test]
async fn a_provider_that_stays_away_past_the_gateways_tries_is_waited_for_and_the_work_gets_done() {
    let body = json!({"error": {"message": "service unavailable"}});
    // The gateway gives up after five tries; twenty failures are four of its giving up, each waited out.
    let (out, asked, told) = failing(20, 503, body.clone(), Some(true)).await;
    let out = out.expect("turn");
    assert_eq!((out.answer.as_str(), out.unfinished), ("a.txt is made.", None));
    assert_eq!(asked, 22);
    let waited = told.iter().filter(|t| t.contains("the task goes on until the work is done, so it waits")).count();
    assert_eq!(waited, 3, "{told:?}");
    // Off, the gateway's giving up ends the turn, as before.
    let (out, asked, _) = failing(20, 503, body, Some(false)).await;
    assert!(out.is_err());
    assert_eq!(asked, 6);
}

#[tokio::test]
async fn a_refusal_that_waiting_does_not_cure_ends_the_turn_at_once() {
    for status in [400u16, 401, 403] {
        let (out, asked, _) = failing(1, status, json!({"error": {"message": "bad request"}}), Some(true)).await;
        assert!(out.is_err(), "{status}");
        assert_eq!(asked, 1, "{status}");
    }
}

#[tokio::test]
async fn a_window_that_compacting_cannot_make_room_in_starts_afresh_once_and_ends_if_refused_again() {
    let overflow = json!({"error": {"message": "prompt is too long"}});
    // Refused, compacted (nothing older to summarize), refused again: started afresh, and answered.
    let (out, asked, told) = failing(2, 400, overflow.clone(), Some(true)).await;
    assert_eq!(out.expect("turn").answer, "a.txt is made.");
    assert_eq!(asked, 4);
    assert!(told.iter().any(|t| t.contains("the window refused the request even after compacting")), "{told:?}");
    // Refused again straight after the fresh start: nothing left to drop makes room, and the turn ends.
    let (out, asked, _) = failing(3, 400, overflow.clone(), Some(true)).await;
    assert!(matches!(out, Err(ca_agent::TurnError::Llm(ca_llm::LlmError::ContextOverflow { .. }))), "{out:?}");
    assert_eq!(asked, 3);
    // Off: refused twice ends it, as before.
    let (out, asked, _) = failing(2, 400, overflow, Some(false)).await;
    assert!(out.is_err());
    assert_eq!(asked, 2);
}

#[tokio::test]
async fn sent_back_a_hundred_times_with_tool_calls_between_it_starts_afresh_rather_than_going_round() {
    let mut answers = vec![plan(), write(2, "a.txt"), say("I will carry on with b.txt next.")];
    for i in 0..100 {
        answers.push(say("I will carry on with b.txt next."));
        answers.push(call(10 + i, "glob", json!({"pattern": format!("*.x{i}")})));
    }
    answers.extend([say("I will carry on with b.txt next."), write(300, "b.txt"), all_done(301), say("Done.")]);
    let (out, reqs, d) = run(Some(true), true, answers).await;
    assert_eq!(out.expect("turn").unfinished, None);
    assert!(d.path().join("b.txt").exists());
    let (at, req) = after_afresh(&reqs);
    assert_eq!(at, 3 + 200 + 1, "past the hundred send-backs of a turn");
    assert_afresh(req, "you ended your turn 100 times since you were last started afresh");
}

#[tokio::test]
async fn after_a_fresh_start_a_file_read_before_must_be_read_again_before_it_is_rewritten() {
    let d = tempfile::tempdir().expect("temp");
    std::fs::write(d.path().join("a.txt"), "old\n").expect("write");
    let rewrite = |n| call(n, "write_file", json!({"path": "a.txt", "content": "new\n"}));
    let mut answers = vec![plan(), call(2, "read_file", json!({"path": "a.txt"}))];
    answers.extend((0..7).map(|_| say("I will carry on with a.txt next.")));
    answers.extend([
        rewrite(20),
        call(21, "read_file", json!({"path": "a.txt"})),
        rewrite(22),
        write(23, "b.txt"),
        all_done(24),
        say("Done."),
    ]);
    let (server, seen) = model(answers, "unused").await;
    let mut a = agent_over(&server, &d, Some(true), true);
    let out = a.turn("Make a.txt and b.txt.", &mut Quiet).await.expect("turn");
    assert_eq!(out.unfinished, None);
    assert_eq!(std::fs::read_to_string(d.path().join("a.txt")).expect("a"), "new\n");
    let reqs = all_requests(&seen);
    let (at, _) = after_afresh(&reqs);
    // The rewrite after the fresh start was refused: its text was gone from what the model read.
    let last = |r: &Value| {
        r["messages"].as_array().and_then(|m| m.last()).and_then(|m| m["content"].as_str().map(str::to_string))
    };
    assert!(reqs[..at].iter().all(|r| !last(r).is_some_and(|c| c.contains("has not been read"))));
    assert!(reqs[at..].iter().any(|r| last(r).is_some_and(|c| c.contains("a.txt exists and has not been read"))));
}

#[tokio::test]
async fn a_session_taken_up_again_keeps_its_earlier_task_through_a_fresh_start() {
    let d = tempfile::tempdir().expect("temp");
    let mut answers = vec![plan(), write(2, "a.txt")];
    answers.extend((0..7).map(|_| say("I will carry on with b.txt next.")));
    answers.extend([write(20, "b.txt"), all_done(21), say("Done.")]);
    let (server, seen) = model(answers, "unused").await;
    let mut a = agent_over(&server, &d, Some(true), true);
    a.history.push(ca_llm::Message::user("Make a.txt and b.txt, each holding x."));
    a.history.push(ca_llm::Message::assistant("I will start on it."));
    a.notes = vec![false, false];
    let out = a.turn("Go on.", &mut Quiet).await.expect("turn");
    assert_eq!(out.unfinished, None);
    let reqs = all_requests(&seen);
    let (_, req) = after_afresh(&reqs);
    let msgs: Vec<&str> = req["messages"].as_array().expect("m").iter().filter_map(|m| m["content"].as_str()).collect();
    // What the model said before the turn is kept, as far as it is short: a fresh start does not make it forget it.
    assert_eq!(msgs[1..4], ["Make a.txt and b.txt, each holding x.", "I will start on it.", "Go on."], "{msgs:?}");
}

/// A model that never gets on, each answer counting 100 tokens.
fn stuck_with_usage() -> String {
    let event = json!({"choices": [{"delta": {"content": "I will carry on with b.txt next."}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 90, "completion_tokens": 10}});
    format!("data: {event}\n\ndata: [DONE]\n\n")
}

struct Fails;
#[async_trait::async_trait]
impl ca_agent::goal::Checker for Fails {
    async fn command(&self, _t: &str, _root: bool) -> (bool, String) {
        (false, "Exit code 1.".into())
    }
    async fn condition(&self, _t: &str, _persons: bool) -> (bool, String) {
        (false, "it does not hold".into())
    }
}

#[tokio::test]
async fn a_goals_tokens_end_a_turn_that_would_recover_forever_and_the_goal_ends_on_its_budget() {
    use ca_agent::goal::{BUDGET, Budget, Check, Goal, GoalBook, TurnSpent};
    let book = GoalBook::default();
    book.persist(Some(Duration::ZERO));
    let check = Check { kind: "command".into(), text: "false".into(), by: "person".into(), root: false };
    let budget = Budget { tokens: Some(1_000), until_met: false, ..Budget::default() };
    book.change(|g| g.set(Goal::new("make b.txt", Some(check), budget))).expect("set");
    let mut answers = vec![plan(), write(2, "a.txt")];
    answers.extend((0..40).map(|_| stuck_with_usage()));
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) = model(answers, "unused").await;
    let mut a = agent_over(&server, &d, Some(true), true);
    a.goal_left = book.get().current.and_then(|g| g.left());
    let out = a.turn("Make a.txt and b.txt.", &mut Quiet).await.expect("turn");
    assert!(out.budget_spent, "{out:?}");
    // The plan and the write count none; ten answers of 100 tokens use the 1,000.
    assert_eq!(all_requests(&seen).len(), 12);
    let spent = TurnSpent {
        steps: out.steps as u64,
        tokens: out.usage.prompt + out.usage.completion,
        ms: 1_000,
        tool_calls: out.tool_calls as u64,
        ..TurnSpent::default()
    };
    let said = ca_agent::goal::after_turn(&book, spent, &Fails).await;
    assert!(said.contains("tokens are used"), "{said}");
    assert_eq!(book.get().current.expect("goal").status, BUDGET);
}

#[tokio::test]
async fn the_engines_shared_cache_full_again_and_again_is_waited_out_without_a_fresh_start() {
    let full = json!({"error": {"message": "Context size has been exceeded."}});
    let (out, asked, told) = failing(4, 400, full, Some(true)).await;
    assert_eq!(out.expect("turn").answer, "a.txt is made.");
    assert_eq!(asked, 6);
    assert!(told.iter().all(|t| !t.contains("started afresh") && !t.contains("compacting")), "{told:?}");
    assert_eq!(told.iter().filter(|t| t.contains("shared cache is still full")).count(), 3, "{told:?}");
}

/// The engine's shared cache full for every request until the run's own is small: one made after a fresh start.
struct FullUntilSmall {
    asked: Arc<AtomicUsize>,
}

impl Respond for FullUntilSmall {
    fn respond(&self, req: &WireRequest) -> ResponseTemplate {
        let n = self.asked.fetch_add(1, Ordering::SeqCst);
        let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
        if n == 0 {
            return ResponseTemplate::new(200).set_body_string(write(1, "a.txt"));
        }
        if afresh_notes(&body).is_empty() {
            return ResponseTemplate::new(400)
                .set_body_json(json!({"error": {"message": "Context size has been exceeded."}}));
        }
        ResponseTemplate::new(200).set_body_string(say("a.txt is made."))
    }
}

#[tokio::test]
async fn a_shared_cache_its_own_request_fills_is_compacted_for_and_started_afresh_after_a_few_waits() {
    let server = MockServer::start().await;
    let asked = Arc::new(AtomicUsize::new(0));
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(FullUntilSmall { asked: asked.clone() })
        .mount(&server)
        .await;
    let d = tempfile::tempdir().expect("temp");
    let mut a = agent_over(&server, &d, Some(true), true);
    let mut told = Told::default();
    let out = a.turn("Make a.txt.", &mut told).await.expect("turn");
    assert_eq!(out.answer, "a.txt is made.");
    let told = told.0.lock().expect("told").clone();
    // The first wait, three more, the compaction, then the fresh start that clears it.
    assert_eq!(told.iter().filter(|t| t.contains("shared cache is still full")).count(), 3, "{told:?}");
    assert!(told.iter().any(|t| t.contains("compacting")), "{told:?}");
    assert!(told.iter().any(|t| t.contains("started afresh")), "{told:?}");
    assert_eq!(asked.load(Ordering::SeqCst), 1 + 1 + 3 + 1 + 1 + 1, "{told:?}");
}

/// The goal's check: the file is there.
struct Exists(std::path::PathBuf);
#[async_trait::async_trait]
impl ca_agent::goal::Checker for Exists {
    async fn command(&self, _t: &str, _root: bool) -> (bool, String) {
        let there = self.0.exists();
        (there, if there { "Exit code 0.".into() } else { "Exit code 1.\nno b.txt".into() })
    }
    async fn condition(&self, t: &str, _persons: bool) -> (bool, String) {
        self.command(t, false).await
    }
}

#[tokio::test]
async fn a_goal_whose_turns_do_nothing_goes_past_the_old_stuck_end_and_is_met_once_the_work_is_done() {
    use ca_agent::goal::{Budget, Check, Goal, GoalBook, MET, TurnSpent};
    let d = tempfile::tempdir().expect("temp");
    let book = GoalBook::default();
    book.persist(Some(Duration::ZERO));
    let check = Check { kind: "command".into(), text: "test -f b.txt".into(), by: "person".into(), root: false };
    book.change(|g| g.set(Goal::new("make b.txt", Some(check), Budget::default()))).expect("set");
    let mut answers: Vec<String> = (0..4).map(|_| say("I am thinking about b.txt.")).collect();
    answers.extend([write(5, "b.txt"), say("b.txt is made.")]);
    let (server, seen) = model(answers, "unused").await;
    let mut a = agent_over(&server, &d, Some(true), true);
    let checker = Exists(d.path().join("b.txt"));
    let mut said = vec![];
    while let Some(prompt) = book.get().prompt() {
        let out = a.turn(&prompt, &mut Quiet).await.expect("turn");
        let spent =
            TurnSpent { steps: out.steps as u64, ms: 10, tool_calls: out.tool_calls as u64, ..TurnSpent::default() };
        said.push(ca_agent::goal::after_turn(&book, spent, &checker).await);
        assert!(said.len() < 10, "{said:?}");
    }
    let goal = book.get().current.expect("goal");
    assert_eq!(goal.status, MET, "{said:?}");
    // Three turns that did nothing, where the goal used to end as stuck, and a fourth: then the work.
    assert_eq!(said.len(), 5, "{said:?}");
    assert!(said[2].contains("told to go another way") && said[3].contains("told to go another way"), "{said:?}");
    let reqs = all_requests(&seen);
    let fourth = reqs[3]["messages"].as_array().expect("m").last().expect("last")["content"].as_str().expect("s");
    assert!(fourth.contains("You ended 3 turns in a row without a tool call"), "{fourth}");
}

#[tokio::test]
async fn calls_refused_again_and_again_because_nobody_can_ask_end_the_turn_for_the_person_not_a_fresh_start() {
    let d = tempfile::tempdir().expect("temp");
    let mut answers: Vec<String> = (1..=7).map(|n| write(n, "a.txt")).collect();
    answers.push(say("The write of a.txt is refused each time."));
    answers.push(say("never"));
    let (server, seen) = model(answers, "unused").await;
    let mut a = agent_over(&server, &d, Some(true), true);
    a.policy = ca_agent::policy::Policy::new(Mode::Ask, ca_agent::policy::Rules::default());
    let out = a.turn("Make a.txt.", &mut Quiet).await.expect("turn");
    assert!(!out.refused.is_empty());
    let why = out.unfinished.expect("why");
    assert!(why.starts_with("stopped because what is left waits for the person"), "{why}");
    let reqs = all_requests(&seen);
    assert_eq!(reqs.len(), 8, "the repeat guard's last word ends it");
    assert!(reqs.iter().all(|r| afresh_notes(r).is_empty()), "never started afresh");
}

#[tokio::test]
async fn a_plan_left_with_only_blocked_steps_is_questioned_once_and_then_ends_as_blocked() {
    let block = |n| {
        call(
            n,
            "plan",
            json!({"steps": [{"number": 1, "status": "done"}, {"number": 2, "status": "blocked", "notes": "no tool for it"}]}),
        )
    };
    let answers = vec![
        plan(),
        write(2, "a.txt"),
        block(3),
        say("a.txt is made; b.txt is blocked."),
        say("I looked again: b.txt is still blocked."),
        say("never"),
    ];
    let (out, reqs, _d) = run(Some(true), true, answers.clone()).await;
    let out = out.expect("turn");
    assert!(out.blocked, "{out:?}");
    let why = out.unfinished.expect("why");
    assert!(why.starts_with("stopped at plan steps marked blocked: 2 Make b.txt (no tool for it)"), "{why}");
    assert_eq!(reqs.len(), 5);
    assert_eq!(notes_in(&reqs[4], "(Code Arena: you said you are blocked: plan steps marked blocked").len(), 1);
    // Another way found after the question: the work gets done.
    let answers = vec![
        plan(),
        write(2, "a.txt"),
        block(3),
        say("b.txt is blocked."),
        write(5, "b.txt"),
        all_done(6),
        say("Both made after all."),
    ];
    let (out, _reqs, d) = run(Some(true), true, answers).await;
    let out = out.expect("turn");
    assert!(!out.blocked && out.unfinished.is_none() && d.path().join("b.txt").exists(), "{out:?}");
    // In a chat, the plan this turn made and left blocked is questioned once too, then ends it.
    let (out, reqs, _d) =
        run(Some(true), false, vec![plan(), write(2, "a.txt"), block(3), say("Blocked."), say("x")]).await;
    assert!(out.expect("turn").blocked);
    assert_eq!(reqs.len(), 5);
    // Off, it ends the turn as before.
    let (out, reqs, _d) =
        run(Some(false), false, vec![plan(), write(2, "a.txt"), block(3), say("Blocked."), say("x")]).await;
    assert!(!out.expect("turn").blocked);
    assert_eq!(reqs.len(), 4);
}

#[tokio::test]
async fn a_long_task_is_kept_whole_through_a_fresh_start() {
    let task = format!("Make a.txt and b.txt. {} The last requirement: b.txt holds x.", "Detail. ".repeat(2_000));
    assert!(task.chars().count() > 8_000);
    let d = tempfile::tempdir().expect("temp");
    let mut answers = vec![plan(), write(2, "a.txt")];
    answers.extend((0..7).map(|_| say("I will carry on with b.txt next.")));
    answers.extend([write(20, "b.txt"), all_done(21), say("Done.")]);
    let (server, seen) = model(answers, "unused").await;
    let mut a = agent_over(&server, &d, Some(true), true);
    a.turn(&task, &mut Quiet).await.expect("turn");
    let reqs = all_requests(&seen);
    let (_, req) = after_afresh(&reqs);
    assert_eq!(req["messages"][1]["content"], task.as_str(), "whole, its last requirement too");
}

#[tokio::test]
async fn a_goals_first_prompt_is_kept_through_a_fresh_start_in_a_later_turn_and_its_next_prompts_are_not() {
    let d = tempfile::tempdir().expect("temp");
    let first = format!("(Code Arena) Goal: make b.txt\n\nThe spec: {} b.txt holds x.", "Detail. ".repeat(1_200));
    let mut answers = vec![say("Turn one."), say("Turn two.")];
    answers.extend([plan(), write(4, "a.txt")]);
    answers.extend((0..7).map(|_| say("I will carry on with b.txt next.")));
    answers.extend([write(20, "b.txt"), all_done(21), say("Done.")]);
    let (server, seen) = model(answers, "unused").await;
    let mut a = agent_over(&server, &d, Some(true), true);
    a.turn(&first, &mut Quiet).await.expect("turn 1");
    a.turn("(Code Arena) Goal (turn 2): make b.txt\n\nThe goal is not met yet.", &mut Quiet).await.expect("turn 2");
    let third = "(Code Arena) Goal (turn 3): make b.txt\n\nThe goal is not met yet.";
    a.turn(third, &mut Quiet).await.expect("turn 3");
    let reqs = all_requests(&seen);
    let (_, req) = after_afresh(&reqs);
    let msgs: Vec<&str> = req["messages"].as_array().expect("m").iter().filter_map(|m| m["content"].as_str()).collect();
    assert_eq!(msgs[1], first.as_str(), "the first prompt, whole");
    // The model's earlier replies are kept; the goal's own next prompts are not.
    assert_eq!(msgs[2..5], ["Turn one.", "Turn two.", third], "{msgs:?}");
    assert!(!msgs.iter().any(|m| m.starts_with("(Code Arena) Goal (turn 2)")), "{msgs:?}");
}

#[tokio::test]
async fn a_goal_whose_turn_ends_blocked_with_nothing_written_stops_for_the_person() {
    use ca_agent::goal::{Budget, Check, Goal, GoalBook, STUCK, TurnSpent};
    let d = tempfile::tempdir().expect("temp");
    let book = GoalBook::default();
    book.persist(Some(Duration::ZERO));
    let check = Check { kind: "command".into(), text: "test -f b.txt".into(), by: "person".into(), root: false };
    book.change(|g| g.set(Goal::new("make b.txt", Some(check), Budget::default()))).expect("set");
    let answers = vec![
        say("BLOCKED: b.txt needs a key I do not have."),
        call(2, "list_dir", json!({"path": "."})),
        say("BLOCKED: still no key."),
        say("never"),
    ];
    let (server, _seen) = model(answers, "unused").await;
    let mut a = agent_over(&server, &d, Some(true), true);
    let checker = Exists(d.path().join("b.txt"));
    let mut said = vec![];
    while let Some(prompt) = book.get().prompt() {
        let out = a.turn(&prompt, &mut Quiet).await.expect("turn");
        let spent = TurnSpent {
            steps: out.steps as u64,
            tool_calls: out.tool_calls as u64,
            blocked: out.blocked,
            refused: !out.refused.is_empty(),
            wrote: out.wrote.len() as u64,
            ..TurnSpent::default()
        };
        said.push(ca_agent::goal::after_turn(&book, spent, &checker).await);
        assert!(said.len() < 5, "{said:?}");
    }
    assert_eq!(book.get().current.expect("goal").status, STUCK, "{said:?}");
    assert_eq!(said.len(), 1);
    assert!(said[0].contains("the agent is blocked"), "{said:?}");
}

#[tokio::test]
async fn a_goals_first_prompt_a_compaction_folded_away_is_still_kept_whole_through_a_fresh_start() {
    let d = tempfile::tempdir().expect("temp");
    let first = format!("(Code Arena) Goal: make b.txt\n\nThe spec: {} b.txt holds x.", "Detail. ".repeat(1_200));
    let mut answers = vec![say("Turn one.")];
    answers.extend([plan(), write(4, "a.txt")]);
    answers.extend((0..7).map(|_| say("I will carry on with b.txt next.")));
    answers.extend([write(20, "b.txt"), all_done(21), say("Done.")]);
    let (server, seen) = model(answers, "unused").await;
    let mut a = agent_over(&server, &d, Some(true), true);
    a.turn(&first, &mut Quiet).await.expect("turn 1");
    // As a compaction leaves it: the first prompt folded into a summary, gone from the history as it was.
    a.history = vec![ca_llm::Message::user("(Code Arena: the earlier part, summarized: a goal about b.txt)")];
    a.notes = vec![true];
    let next = "(Code Arena) Goal (turn 2): make b.txt\n\nThe goal is not met yet.";
    a.turn(next, &mut Quiet).await.expect("turn 2");
    let reqs = all_requests(&seen);
    let (_, req) = after_afresh(&reqs);
    let msgs: Vec<&str> = req["messages"].as_array().expect("m").iter().filter_map(|m| m["content"].as_str()).collect();
    assert_eq!(msgs[1], first.as_str(), "the first prompt, whole: {msgs:?}");
    assert_eq!(msgs[msgs.len() - 2], next, "{msgs:?}");
}

#[tokio::test]
async fn in_a_chat_a_provider_that_stays_away_is_waited_for_with_a_notice_and_the_work_gets_done() {
    let body = json!({"error": {"message": "service unavailable"}});
    let (out, asked, told) = failing_as(false, 20, 503, body.clone(), Some(true)).await;
    let out = out.expect("turn");
    assert_eq!((out.answer.as_str(), out.unfinished), ("a.txt is made.", None));
    assert_eq!(asked, 22);
    let waited: Vec<&String> =
        told.iter().filter(|t| t.contains("the task goes on until the work is done, so it waits")).collect();
    assert_eq!(waited.len(), 3, "{told:?}");
    assert!(
        waited.iter().all(|t| t.contains("service unavailable") && t.contains("Stop")),
        "reason and Stop: {waited:?}"
    );
    // Off, a chat gives up as before.
    let (out, asked, _) = failing_as(false, 20, 503, body, Some(false)).await;
    assert!(out.is_err());
    assert_eq!(asked, 6);
}

#[tokio::test]
async fn stop_ends_a_chats_wait_for_a_provider_and_its_wait_between_recoveries_at_once() {
    // The gateway's own wait for a provider: a chat's turn, dropped (what Stop and Ctrl+C do) in the middle of a minute's wait.
    let server = MockServer::start().await;
    let asked = Arc::new(AtomicUsize::new(0));
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(Failing {
            fail: 100,
            status: 503,
            body: json!({"error": {"message": "away"}}),
            at: AtomicUsize::new(0),
            answers: vec![],
            asked,
        })
        .mount(&server)
        .await;
    let d = tempfile::tempdir().expect("temp");
    let mut a = agent_over(&server, &d, Some(true), false);
    a.gateway.retry_delay = Duration::from_secs(60);
    let told = Arc::new(Mutex::new(Vec::new()));
    struct Shared(Arc<Mutex<Vec<String>>>);
    impl ca_agent::Events for Shared {
        fn notice(&mut self, text: &str) {
            self.0.lock().expect("told").push(text.to_string());
        }
    }
    let begun = std::time::Instant::now();
    let r = tokio::time::timeout(Duration::from_secs(8), a.turn("Make a.txt.", &mut Shared(told.clone()))).await;
    assert!(r.is_err(), "still waiting when dropped");
    assert!(begun.elapsed() < Duration::from_secs(30));
    assert!(told.lock().expect("told").iter().any(|t| t.contains("trying again in 60 s")), "{:?}", told.lock());
    // The wait between recoveries that get nowhere.
    let mut answers = vec![plan(), write(2, "a.txt")];
    answers.extend((0..30).map(|_| say("I will carry on with b.txt next.")));
    let (server, _seen) = model(answers, "unused").await;
    let mut a = agent_over(&server, &d, Some(true), false);
    a.gateway.retry_delay = Duration::from_secs(60);
    told.lock().expect("told").clear();
    let begun = std::time::Instant::now();
    let r =
        tokio::time::timeout(Duration::from_secs(8), a.turn("Make a.txt and b.txt.", &mut Shared(told.clone()))).await;
    assert!(r.is_err(), "still waiting when dropped");
    assert!(begun.elapsed() < Duration::from_secs(30));
    assert!(told.lock().expect("told").iter().any(|t| t.contains("the task waits 60 s first")), "{:?}", told.lock());
}

/// What a session keeps: every message the agent adds, as `record` is told of them.
struct Keeps(Arc<Mutex<Vec<ca_llm::Message>>>);
impl ca_agent::Recorder for Keeps {
    fn record(&mut self, message: &ca_llm::Message, _begins_turn: bool) -> Option<i64> {
        let mut m = self.0.lock().expect("kept");
        m.push(message.clone());
        Some(m.len() as i64)
    }
}

#[tokio::test]
async fn a_chat_started_afresh_keeps_its_session_whole_and_the_session_taken_up_again_goes_on() {
    let d = tempfile::tempdir().expect("temp");
    let mut answers = vec![plan(), write(2, "a.txt")];
    answers.extend((0..7).map(|_| say("I will carry on with b.txt next.")));
    answers.extend([write(20, "b.txt"), all_done(21), say("Both files are made.")]);
    let (server, seen) = model(answers, "unused").await;
    let kept = Arc::new(Mutex::new(Vec::new()));
    let mut a = agent_over(&server, &d, Some(true), false);
    a.recorder = Some(Box::new(Keeps(kept.clone())));
    a.history.push(ca_llm::Message::user("Earlier: name the project."));
    a.history.push(ca_llm::Message::assistant("It is called arena."));
    a.notes = vec![false, false];
    let out = a.turn("Make a.txt and b.txt.", &mut Quiet).await.expect("turn");
    assert_eq!(out.unfinished, None);
    assert!(after_afresh(&all_requests(&seen)).0 > 0);
    // The session holds the person's message, every step and every answer: none of the fresh start's own notes, and
    // no message dropped from it.
    let kept_now = kept.lock().expect("kept").clone();
    assert!(kept_now.iter().all(|m| !m.content.starts_with("(Code Arena: this task goes on")), "{kept_now:?}");
    assert_eq!(kept_now[0].content, "Make a.txt and b.txt.");
    assert!(kept_now.iter().filter(|m| m.content.contains("I will carry on with b.txt next.")).count() >= 7);
    assert_eq!(kept_now.last().expect("last").content, "Both files are made.");
    // Taken up again from what the session holds (as `--resume` does): the model reads the task and the work.
    let (server2, seen2) = model(vec![say("Seen.")], "unused").await;
    let mut b = agent_over(&server2, &d, Some(true), false);
    b.notes = vec![false; kept_now.len()];
    b.history = kept_now;
    b.turn("Check the files.", &mut Quiet).await.expect("resumed turn");
    let reqs = all_requests(&seen2);
    let msgs = reqs[0]["messages"].as_array().expect("m");
    assert_eq!(msgs[1]["content"], "Make a.txt and b.txt.");
    assert_eq!(msgs.last().expect("last")["content"], "Check the files.");
    assert!(msgs.iter().any(|m| m["role"] == "tool"), "the steps the fresh start dropped are back in what it reads");
    // And the same agent's next turn goes on from its short context, the first task kept.
    let (server3, seen3) = model(vec![say("Fine.")], "unused").await;
    let mut a = a;
    a.gateway = agent_over(&server3, &d, Some(true), false).gateway;
    a.turn("Is it right?", &mut Quiet).await.expect("next turn");
    let reqs = all_requests(&seen3);
    let msgs: Vec<&str> =
        reqs[0]["messages"].as_array().expect("m").iter().filter_map(|m| m["content"].as_str()).collect();
    assert!(msgs.contains(&"Make a.txt and b.txt.") && msgs.last() == Some(&"Is it right?"), "{msgs:?}");
}

#[tokio::test]
async fn a_chat_that_says_done_with_a_step_open_is_sent_back_then_started_afresh_visibly_and_never_silently() {
    // The model says the work is done five times while step 2 stays open, then makes the file.
    let mut answers = vec![plan(), write(2, "a.txt")];
    answers.extend((0..7).map(|_| say("Both files are made, the work is done.")));
    answers.extend([write(20, "b.txt"), all_done(21), say("b.txt is made.")]);
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) = model(answers, "unused").await;
    let mut a = agent_over(&server, &d, Some(true), false);
    let mut told = Told::default();
    let out = a.turn("Make a.txt and b.txt.", &mut told).await.expect("turn");
    assert_eq!(out.unfinished, None);
    assert!(d.path().join("b.txt").exists());
    let told = told.0.lock().expect("told").clone();
    // Each send-back and the fresh start are told, with their reason.
    assert!(told.iter().filter(|t| t.contains("the model is sent back to work")).count() >= 5, "{told:?}");
    assert!(told.iter().any(|t| t.contains("The task goes on until the work is done")), "{told:?}");
    assert!(all_requests(&seen).len() >= 10);
}

#[tokio::test]
async fn a_goals_wait_after_idle_turns_is_said_before_it_begins() {
    use ca_agent::goal::{Budget, Check, Goal, GoalBook, TurnSpent};
    let book = GoalBook::default();
    book.persist(Some(Duration::from_secs(1)));
    let check = Check { kind: "command".into(), text: "test -f b.txt".into(), by: "person".into(), root: false };
    book.change(|g| g.set(Goal::new("make b.txt", Some(check), Budget::default()))).expect("set");
    let spent = TurnSpent { steps: 1, ms: 10, tool_calls: 0, ..TurnSpent::default() };
    let told = std::sync::Mutex::new(Vec::<String>::new());
    let mut texts = vec![];
    for _ in 0..4 {
        texts.push(
            ca_agent::goal::after_turn_saying(&book, spent, &Fails, &|t| told.lock().expect("told").push(t.into()))
                .await,
        );
    }
    // The first three idle turns do not wait; the fourth does, and says so as it begins (the text comes after).
    let told = told.into_inner().expect("told");
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("waiting 1 s before the next goal turn") && told[0].contains("Stop"), "{told:?}");
    assert!(texts[3].contains("told to go another way"), "{texts:?}");
}

/// An approver whose person says no to every call.
struct SaysNo;
#[async_trait::async_trait]
impl ca_agent::policy::Approver for SaysNo {
    async fn ask(&self, _q: &ca_agent::policy::Question<'_>) -> Option<ca_agent::policy::Answer> {
        Some(ca_agent::policy::Answer::No)
    }
}

#[tokio::test]
async fn in_a_chat_a_call_the_person_said_no_to_ends_the_turn_for_their_word_not_a_send_back() {
    let answers = vec![plan(), write(2, "a.txt"), say("I will carry on with b.txt next."), say("Still going on.")];
    let d = tempfile::tempdir().expect("temp");
    let (server, seen) = model(answers, "unused").await;
    let mut a = agent_over(&server, &d, Some(true), false);
    a.policy = ca_agent::policy::Policy::new(Mode::Ask, ca_agent::policy::Rules::default());
    a.approver = Arc::new(SaysNo);
    let mut told = Told::default();
    let out = a.turn("Make a.txt and b.txt.", &mut told).await.expect("turn");
    assert!(!d.path().join("a.txt").exists());
    assert!(out.unfinished.as_deref().is_some_and(|u| u.contains("said no")), "{:?}", out.unfinished);
    // Not sent back to get round the person's no: the plan, the refused write, the model's words.
    assert_eq!(all_requests(&seen).len(), 3);
    let told = told.0.lock().expect("told").clone();
    assert!(told.iter().all(|t| !t.contains("sent back to work")), "{told:?}");
}
