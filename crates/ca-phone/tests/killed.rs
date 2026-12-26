//! What is there after a hard kill at each named step. Android ends a process without a word and nothing runs then, so
//! what is to last is written before the step that needs it (the plan's table "When Android kills the process").
//!
//! The parent runs this program again as the child, which does its steps, says so in a line and waits; the parent kills
//! it on that line. No time is waited for. The child gets its folder by its standard input, and ends when that closes.
#![allow(clippy::unwrap_used)]

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use ca_phone::keep::{Answer, KeptThread, Queue, Stage, Waiting};
use ca_phone::{Engine, Keep};
use serde_json::{Value, json};

#[path = "stand_in/shell.rs"]
mod shell;

/// How long a child may take to come to its step.
const WAIT: Duration = Duration::from_secs(60);
const SAID: &str = "== the child: ";

/// The child's folder; none when nobody is there to kill it (somebody ran the ignored tests by hand).
fn folder() -> Option<PathBuf> {
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).ok()?;
    let line = line.trim();
    (!line.is_empty()).then(|| PathBuf::from(line))
}

/// The child says a line of its own.
fn say(what: &str) {
    println!("\n{SAID}{what}");
    std::io::stdout().flush().unwrap();
}

/// The child is where it was to come to: it waits to be killed, or for its parent's end.
fn stay() {
    say("here");
    let _ = std::io::stdin().lock().read_line(&mut String::new());
}

/// Runs the test `child` of this program on `folder` and kills it when it has said that it is there, `times` times.
fn killed(child: &str, folder: &Path, times: usize) {
    let mut run = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", child, "--ignored", "--nocapture", "--test-threads=1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = run.stdin.take().unwrap();
    writeln!(input, "{}", folder.display()).unwrap();
    let (tx, said) = channel();
    let out = BufReader::new(run.stdout.take().unwrap());
    let reader = std::thread::spawn(move || {
        for line in out.lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                return;
            }
        }
    });
    let mut seen = Vec::new();
    let mut left = times;
    while left > 0 {
        match said.recv_timeout(WAIT) {
            Ok(line) => {
                left -= usize::from(line == format!("{SAID}here"));
                seen.push(line);
            }
            Err(e) => {
                let _ = run.kill();
                let _ = run.wait();
                let why = if e == RecvTimeoutError::Timeout { "did not come there" } else { "ended before" };
                panic!("{child} {why}:\n{}", seen.join("\n"));
            }
        }
    }
    run.kill().unwrap();
    assert!(!run.wait().unwrap().success());
    drop(said);
    reader.join().unwrap();
    drop(input);
}

fn keep(folder: &Path) -> Keep {
    Keep::start(folder.join("kept.db"), || {}).unwrap()
}

fn answer(stage: Stage, text: &str) -> Answer {
    Answer {
        reference: "r-1".into(),
        row: "c:7".into(),
        stage,
        model: "qwen3".into(),
        question: "سه نام؟".into(),
        text: text.into(),
        began: 5,
    }
}

fn queue() -> Queue {
    let item = |id, text: &str, begun| Waiting { id, key: format!("k{id}"), text: text.into(), begun };
    Queue { held: None, items: vec![item(3, "second", true), item(1, "first", false), item(2, "third", false)] }
}

fn session() -> Value {
    json!({"id": "1", "session": "1", "kind": "chat", "state": "idle", "title": "A chat", "updated": 7, "chat": "7",
        "upto": "5", "follow": true, "write": true})
}

// ---- a question on its way to Arena ----

#[tokio::test]
#[ignore = "run by the test beside it, which kills it"]
async fn child_asks() {
    let Some(folder) = folder() else { return };
    let k = keep(&folder);
    k.set_answer(answer(Stage::Asked, "")).await.unwrap();
    stay();
}

#[tokio::test]
async fn a_question_on_its_way_is_there_with_its_ref() {
    let dir = tempfile::tempdir().unwrap();
    killed("child_asks", dir.path(), 1);
    assert_eq!(keep(dir.path()).answers().await.unwrap(), [answer(Stage::Asked, "")]);
}

// ---- an answer that comes ----

#[tokio::test]
#[ignore = "run by the test beside it, which kills it"]
async fn child_answers() {
    let Some(folder) = folder() else { return };
    let k = keep(&folder);
    k.set_answer(answer(Stage::Asked, "")).await.unwrap();
    k.set_answer(answer(Stage::Answering, "Drei")).await.unwrap();
    k.set_answer(answer(Stage::Answering, "Drei Namen")).await.unwrap();
    stay();
}

#[tokio::test]
async fn what_came_of_an_answer_is_there() {
    let dir = tempfile::tempdir().unwrap();
    killed("child_answers", dir.path(), 1);
    assert_eq!(keep(dir.path()).answers().await.unwrap(), [answer(Stage::Answering, "Drei Namen")]);
}

// ---- an answer that is whole and that Arena has not said it has ----

#[tokio::test]
#[ignore = "run by the test beside it, which kills it"]
async fn child_has_answered() {
    let Some(folder) = folder() else { return };
    let k = keep(&folder);
    k.set_answer(answer(Stage::Answering, "Drei")).await.unwrap();
    k.set_answer(answer(Stage::Answered, "Drei Namen.")).await.unwrap();
    stay();
}

#[tokio::test]
async fn a_whole_answer_arena_did_not_confirm_is_there_with_its_ref() {
    let dir = tempfile::tempdir().unwrap();
    killed("child_has_answered", dir.path(), 1);
    assert_eq!(keep(dir.path()).answers().await.unwrap(), [answer(Stage::Answered, "Drei Namen.")]);
}

// ---- words that wait in an Arena chat's queue ----

#[tokio::test]
#[ignore = "run by the test beside it, which kills it"]
async fn child_queues() {
    let Some(folder) = folder() else { return };
    keep(&folder).set_queue("c:7", queue()).await.unwrap();
    stay();
}

#[tokio::test]
async fn a_queue_is_there_in_its_order_with_what_had_begun() {
    let dir = tempfile::tempdir().unwrap();
    killed("child_queues", dir.path(), 1);
    let k = keep(dir.path());
    assert_eq!((k.queues().await.unwrap(), k.queue("c:7").await.unwrap()), (vec!["c:7".to_string()], queue()));
}

// ---- words that go to the computer ----

#[test]
#[ignore = "run by the test beside it, which kills it"]
fn child_writes_in_a_box() {
    let Some(folder) = folder() else { return };
    let s = shell::StandIn::new();
    let setup = json!({"folder": folder, "name": "Pixel 8", "app": "2.13.0"}).to_string();
    let e = Engine::start(setup.as_bytes(), s.clone()).unwrap();
    e.page(br#"{"type": "page_draft", "row": "s:1", "text": "And the empty ba"}"#);
    // The lines are taken in their order: when this is answered, that one was.
    e.page(br#"{"type": "phone_list", "n": 1}"#);
    s.page(|m| m["type"] == "phone_list");
    stay();
}

#[tokio::test]
async fn what_stood_in_a_box_is_there() {
    let dir = tempfile::tempdir().unwrap();
    killed("child_writes_in_a_box", dir.path(), 1);
    assert_eq!(keep(dir.path()).draft("s:1").await.unwrap().as_deref(), Some("And the empty ba"));
}

#[tokio::test]
#[ignore = "run by the test beside it, which kills it"]
async fn child_sends() {
    let Some(folder) = folder() else { return };
    let k = keep(&folder);
    k.set_draft("s:1", "And the empty basket?").await.unwrap();
    k.set_sending("s:1", "k7", "And the empty basket?").await.unwrap();
    stay();
}

/// Sent once more under the same key they are taken once.
#[tokio::test]
async fn words_on_their_way_to_the_computer_are_there_with_their_key() {
    let dir = tempfile::tempdir().unwrap();
    killed("child_sends", dir.path(), 1);
    let k = keep(dir.path());
    assert_eq!(k.draft("s:1").await.unwrap().as_deref(), Some("And the empty basket?"));
    assert_eq!(k.sending("s:1").await.unwrap(), [("k7".to_string(), "And the empty basket?".to_string())]);
    k.drop_sending("k7").await.unwrap();
    assert!(k.sending("s:1").await.unwrap().is_empty());
}

// ---- a chat that gets a session, with something under way in it ----

#[tokio::test]
#[ignore = "run by the test beside it, which kills it"]
async fn child_joins() {
    let Some(folder) = folder() else { return };
    let k = keep(&folder);
    k.set_draft("c:7", "halb").await.unwrap();
    k.set_answer(answer(Stage::Answering, "Drei")).await.unwrap();
    k.set_queue("c:7", queue()).await.unwrap();
    // The computer tells that it has a session of the chat: killed before the page hears of the new name.
    k.set_rows("aa11", true, vec![session()], vec![]).await.unwrap();
    stay();
}

#[tokio::test]
async fn what_was_under_way_in_a_chat_has_its_sessions_name() {
    let dir = tempfile::tempdir().unwrap();
    killed("child_joins", dir.path(), 1);
    let k = keep(dir.path());
    assert_eq!(k.draft("s:1").await.unwrap().as_deref(), Some("halb"));
    assert_eq!(k.answers().await.unwrap(), [Answer { row: "s:1".into(), ..answer(Stage::Answering, "Drei") }]);
    assert_eq!((k.queues().await.unwrap(), k.queue("s:1").await.unwrap()), (vec!["s:1".to_string()], queue()));
}

// ---- everything forgotten ----

#[tokio::test]
#[ignore = "run by the test beside it, which kills it"]
async fn child_forgets() {
    let Some(folder) = folder() else { return };
    let k = keep(&folder);
    k.set_answer(answer(Stage::Answered, "Drei")).await.unwrap();
    k.set_rows("aa11", true, vec![session()], vec![]).await.unwrap();
    k.forget(None).await.unwrap();
    stay();
}

#[tokio::test]
async fn what_was_forgotten_does_not_come_back() {
    let dir = tempfile::tempdir().unwrap();
    killed("child_forgets", dir.path(), 1);
    for f in std::fs::read_dir(dir.path()).unwrap() {
        let f = f.unwrap();
        let bytes = std::fs::read(f.path()).unwrap();
        assert!(!bytes.windows(4).any(|w| w == b"Drei" || w == b"qwen"), "{:?}", f.file_name());
    }
    let k = keep(dir.path());
    assert!(k.answers().await.unwrap().is_empty() && k.rows("aa11").await.unwrap().is_empty());
}

// ---- in the middle of writing ----

/// Writes without an end: where in it the kill comes is not known, and nothing of what is looked at depends on it.
#[tokio::test]
#[ignore = "run by the test beside it, which kills it"]
async fn child_writes_on() {
    let Some(folder) = folder() else { return };
    let k = keep(&folder);
    k.set_draft("c:7", "halb").await.unwrap();
    for n in 0..i64::MAX {
        // Every message of a page says which writing it is of.
        let messages = (0..40).map(|_| json!({"role": "user", "text": format!("round{n}")})).collect();
        let row = "c:9".to_string();
        k.set_thread(KeptThread { row, facts: json!({"n": n}), first: 0, messages, read: n }).await.unwrap();
        // The same of a page as Arena gives it, another branch each time.
        let page = (0..40).map(|m| json!({"role": "user", "text": format!("page{n}"), "arena": format!("{n}-{m}")}));
        k.set_page("c:8", None, true, json!({"n": n}), page.collect(), n).await.unwrap();
        k.set_rows("aa11", true, vec![session()], vec![]).await.unwrap();
        k.set_answer(answer(Stage::Answering, &format!("round{n}"))).await.unwrap();
        say("here");
    }
}

#[tokio::test]
async fn a_kill_in_the_middle_of_writing_leaves_each_thing_whole() {
    let dir = tempfile::tempdir().unwrap();
    // Killed three times at three places, each time on what the kill before left.
    for times in [1, 4, 9] {
        killed("child_writes_on", dir.path(), times);
        assert!(!dir.path().join("kept.db.broken").exists());
        let k = keep(dir.path());
        assert_eq!(k.draft("s:1").await.unwrap().as_deref(), Some("halb"));
        let page = k.thread("c:9", None, 100).await.unwrap().unwrap();
        let round = format!("round{}", page.facts["n"]);
        assert_eq!(page.messages.len(), 40);
        assert!(page.messages.iter().all(|m| m["text"] == round.as_str()), "a page of two writings");
        assert_eq!(k.find(&round, 0).await.unwrap().len(), 40, "the search has another page than the thread");
        let page = k.thread("c:8", None, 100).await.unwrap().unwrap();
        let round = format!("page{}", page.facts["n"]);
        assert_eq!(page.messages.iter().filter(|m| m["text"] == round.as_str()).count(), 40);
        assert_eq!((page.messages.len(), k.find(&round, 0).await.unwrap().len()), (40, 40));
        assert_eq!(k.answers().await.unwrap().len(), 1);
    }
}
