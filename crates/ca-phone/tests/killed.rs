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

#[path = "stand_in/computer.rs"]
mod computer;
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

// ---- a yes ----

const COMMAND: &str = "npm publish --a-mark-of-the-command";

fn question() -> Value {
    let body = json!({"v": 1, "id": "turn:7", "session": "a1", "computer": "SHOP-PC", "folder": "/shop", "from": "turn",
        "tool": "run_shell", "arguments": {"command": COMMAND}, "asked": 5});
    json!({"type": "phone_ask", "session": "a1", "id": "turn:7", "body": body.to_string()})
}

fn engine(at: &Path, s: &std::sync::Arc<shell::StandIn>) -> std::sync::Arc<Engine> {
    let setup = json!({"folder": at, "name": "Pixel 8", "app": "2.13.0"}).to_string();
    let e = std::sync::Arc::new(Engine::start(setup.as_bytes(), s.clone()).unwrap());
    s.give_to(&e);
    s.say_keys(&e);
    s.front(&e, true);
    e
}

/// Comes to the step the file `step` names: the sheet open, the fingerprint asked for, or the yes sent.
#[test]
#[ignore = "run by the test beside it, which kills it"]
fn child_allows() {
    let Some(folder) = folder() else { return };
    let read = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap();
    let s = shell::StandIn::kept(&folder.join("keystore"));
    let e = engine(&folder.join("engine"), &s);
    e.shell(json!({"type": "shell_code", "text": read("code")}).to_string().as_bytes(), None);
    let sheet = s.shell(|m| m["type"] == "show_sheet")["sheet"].as_u64().unwrap();
    s.press(&e, sheet, "allow");
    s.page(|m| m["type"] == "app_state" && m["computer"]["away"] == false);
    e.page(br#"{"type": "phone_follow", "row": "s:a1"}"#);
    s.page(|m| m["type"] == "phone_ask");
    e.page(br#"{"type": "page_open", "what": "ask", "row": "s:a1", "id": "turn:7"}"#);
    let sheet = s.shell(|m| m["kind"] == "ask" && m["allow"] == true)["sheet"].as_u64().unwrap();
    let step = read("step");
    if step != "open" {
        s.finger(if step == "signing" { shell::Finger::Waits } else { shell::Finger::Given });
        s.press(&e, sheet, "allow");
        s.shell(|m| m["state"] == step.as_str());
    }
    stay();
}

/// Killed with a question's sheet open, with the fingerprint asked for, or with the yes on its way: nothing of the
/// question is on the phone, no yes is said at the next start or after it, and the question is among what waits.
#[test]
fn a_kill_with_a_sheet_open_is_no_yes_and_leaves_nothing_of_the_question() {
    for step in ["open", "signing", "sent"] {
        let dir = tempfile::tempdir().unwrap();
        for sub in ["engine", "keystore"] {
            std::fs::create_dir(dir.path().join(sub)).unwrap();
        }
        let c = computer::Computer::start();
        c.welcome(json!({"can": ["find", "follow", "send", "answer"]}));
        std::fs::write(dir.path().join("code"), c.code()).unwrap();
        std::fs::write(dir.path().join("step"), step).unwrap();
        let answers = || c.names().iter().filter(|n| *n == "phone_answer").count();
        std::thread::scope(|all| {
            all.spawn(|| {
                c.heard(|m| m["type"] == "phone_follow");
                c.say(question());
            });
            killed("child_allows", dir.path(), 1);
        });
        c.ended(1);
        assert_eq!(answers(), usize::from(step == "sent"), "{step}");
        let at = dir.path().join("engine");
        assert!(!holds(&at, "a-mark-of-the-command"), "{step}");

        let s = shell::StandIn::kept(&dir.path().join("keystore"));
        let e = engine(&at, &s);
        c.signed_in(2);
        e.page(br#"{"type": "page_ready"}"#);
        let row = json!({"id": "a1", "session": "a1", "kind": "chat", "state": "waiting", "ask": "turn:7",
            "title": "A chat", "updated": 5, "follow": true, "write": true});
        c.say(json!({"type": "phone_list", "part": "first", "rows": [row], "at": 5}));
        let list = s.page(|m| m["type"] == "phone_list" && m.to_string().contains("turn:7"));
        assert_eq!((&list["rows"][0]["state"], &list["rows"][0]["ask"]), (&json!("waiting"), &json!("turn:7")));
        // Opened again it is fetched whole and can be allowed; nothing was before the person did.
        e.page(br#"{"type": "page_open", "what": "ask", "row": "s:a1", "id": "turn:7"}"#);
        let n = c.heard(|m| m["type"] == "phone_question")["n"].clone();
        let mut again = question();
        again["n"] = n;
        c.say(again);
        s.shell(|m| m["kind"] == "ask" && m["allow"] == true && m["state"] == "open");
        assert_eq!(answers(), usize::from(step == "sent"), "{step}");
        assert!(s.signs().iter().all(|(key, _)| *key == ca_phone::Key::Who));
    }
}

// ---- the computer works ----

/// Pairs, follows a session, and has heard half of its answer.
#[test]
#[ignore = "run by the test beside it, which kills it"]
fn child_follows() {
    let Some(folder) = folder() else { return };
    let s = shell::StandIn::kept(&folder.join("keystore"));
    let e = engine(&folder.join("engine"), &s);
    let code = std::fs::read_to_string(folder.join("code")).unwrap();
    e.shell(json!({"type": "shell_code", "text": code}).to_string().as_bytes(), None);
    let sheet = s.shell(|m| m["type"] == "show_sheet")["sheet"].as_u64().unwrap();
    s.press(&e, sheet, "allow");
    s.page(|m| m["type"] == "app_state" && m["computer"]["away"] == false);
    e.page(br#"{"type": "phone_follow", "row": "s:a1"}"#);
    s.page(|m| m["type"] == "text" && m["delta"] == "The coupon ");
    stay();
}

/// Killed while the computer works on an answer: it goes on there. The phone says nothing by itself at the next start,
/// neither a Stop nor the words, and gets the turn so far whole once the chat is opened.
#[test]
fn a_kill_while_the_computer_works_stops_nothing_and_the_turn_comes_whole() {
    let dir = tempfile::tempdir().unwrap();
    for sub in ["engine", "keystore"] {
        std::fs::create_dir(dir.path().join(sub)).unwrap();
    }
    let c = computer::Computer::start();
    std::fs::write(dir.path().join("code"), c.code()).unwrap();
    let half = |text: &str| {
        c.say(json!({"type": "turn_start", "session": "a1", "at": 7}));
        c.say(json!({"type": "text", "session": "a1", "delta": text}));
    };
    std::thread::scope(|all| {
        all.spawn(|| {
            c.heard(|m| m["type"] == "phone_follow");
            half("The coupon ");
        });
        killed("child_follows", dir.path(), 1);
    });
    c.ended(1);
    let s = shell::StandIn::kept(&dir.path().join("keystore"));
    let e = engine(&dir.path().join("engine"), &s);
    c.signed_in(2);
    e.page(br#"{"type": "phone_follow", "row": "s:a1"}"#);
    c.heard_so_many(2, |m| m["type"] == "phone_follow");
    c.say(json!({"type": "state", "session": "a1", "mode": "ask", "running": true, "turn_started_at": 7, "earlier": 0,
        "first_turn": 1, "messages": [{"role": "user", "text": "Why?", "turn": 1, "q": 1}]}));
    half("The coupon was taken off twice.");
    s.page(|m| m["type"] == "text" && m["delta"] == "The coupon was taken off twice.");
    assert!(!c.names().iter().any(|n| n == "phone_stop" || n == "phone_send"));
}

// ---- removed at the computer ----

/// What the phone had of the computer that removed it, by what each is.
const OF_IT: [&str; 4] = ["The till's code", "It is on the note", "A word for the till", "Words on their way"];

fn holds(folder: &Path, mark: &str) -> bool {
    let files = std::fs::read_dir(folder).unwrap().filter_map(|f| std::fs::read(f.unwrap().path()).ok());
    files.into_iter().any(|bytes| bytes.windows(mark.len()).any(|w| w == mark.as_bytes()))
}

/// Is told that it is removed, on its line or (`was-away`) as it dials again, while somebody else writes in the kept copy, so that it comes to the first step (the
/// computer is off `paired.json`) and not over the second (its rows and words off the disk).
#[test]
#[ignore = "run by the test beside it, which kills it"]
fn child_is_removed() {
    let Some(folder) = folder() else { return };
    let c = computer::Computer::start();
    let s = shell::StandIn::kept(&folder.join("keystore"));
    let (at, engine) = (folder.join("engine"), folder.join("engine/kept.db"));
    let setup = json!({"folder": at, "name": "Pixel 8", "app": "2.13.0"}).to_string();
    let e = std::sync::Arc::new(Engine::start(setup.as_bytes(), s.clone()).unwrap());
    let shell = |m: Value| e.shell(m.to_string().as_bytes(), None);
    let page = |m: Value| e.page(m.to_string().as_bytes());
    s.give_to(&e);
    s.say_keys(&e);
    s.front(&e, true);
    if folder.join("keep-nothing").exists() {
        shell(json!({"type": "shell_setting", "name": "keep", "on": false}));
    }
    shell(json!({"type": "shell_code", "text": c.code()}));
    let sheet = s.shell(|m| m["type"] == "show_sheet")["sheet"].as_u64().unwrap();
    s.press(&e, sheet, "allow");
    c.signed_in(1);
    page(json!({"type": "page_ready"}));
    let row = json!({"id": "a1", "session": "a1", "kind": "chat", "state": "idle", "title": OF_IT[0], "updated": 5,
        "follow": true, "write": true});
    c.say(json!({"type": "phone_list", "part": "first", "rows": [row], "at": 5}));
    s.page(|m| m["type"] == "phone_list" && m.to_string().contains("s:a1"));
    page(json!({"type": "page_draft", "row": "s:a1", "text": OF_IT[2]}));
    page(json!({"type": "page_draft", "row": "c:7", "text": "halb"}));
    page(json!({"type": "phone_send", "row": "s:a1", "key": "k1", "text": OF_IT[3], "when": "now"}));
    c.heard(|m| m["type"] == "phone_send");
    c.say(json!({"type": "state", "session": "a1", "mode": "ask", "running": false, "title": OF_IT[0], "earlier": 0,
        "first_turn": 1, "messages": [{"role": "user", "text": "What is it?", "turn": 1, "q": 1},
            {"role": "assistant", "text": OF_IT[1], "turn": 1}]}));
    let there = if folder.join("keep-nothing").exists() { &OF_IT[2..] } else { &OF_IT[..] };
    while !there.iter().all(|m| holds(&at, m)) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let writes = rusqlite::Connection::open(engine).unwrap();
    writes.execute_batch("BEGIN IMMEDIATE").unwrap();
    if folder.join("was-away").exists() {
        c.forget_phone();
        c.cut();
    } else {
        c.say(json!({"type": "phone_bye", "why": "removed"}));
    }
    while !std::fs::read_to_string(at.join("paired.json")).unwrap().contains("forgets") {
        std::thread::sleep(Duration::from_millis(5));
    }
    stay();
    drop(writes);
}

/// Killed in the middle of forgetting a computer that removed this phone: at the next start nothing of it is shown and
/// the rest goes, with "Keep nothing on this phone" too, when no row on the disk says whose the words are. What belongs
/// to a chat of Arena's stays.
#[test]
fn a_computer_that_removed_this_phone_is_forgotten_to_the_end_after_a_kill() {
    for (nothing, away) in [(false, false), (true, false), (false, true), (true, true)] {
        let dir = tempfile::tempdir().unwrap();
        for sub in ["engine", "keystore"] {
            std::fs::create_dir(dir.path().join(sub)).unwrap();
        }
        if nothing {
            std::fs::write(dir.path().join("keep-nothing"), "").unwrap();
        }
        if away {
            std::fs::write(dir.path().join("was-away"), "").unwrap();
        }
        killed("child_is_removed", dir.path(), 1);
        let at = dir.path().join("engine");
        assert!(holds(&at, OF_IT[2]), "it was gone already: nothing was killed in the middle");
        let paired = || std::fs::read_to_string(at.join("paired.json")).unwrap();
        assert!(serde_json::from_str::<Value>(&paired()).unwrap()["computers"] == json!([]));

        let s = shell::StandIn::kept(&dir.path().join("keystore"));
        let setup = json!({"folder": at, "name": "Pixel 8", "app": "2.13.0"}).to_string();
        let e = std::sync::Arc::new(Engine::start(setup.as_bytes(), s.clone()).unwrap());
        s.give_to(&e);
        s.say_keys(&e);
        e.page(br#"{"type": "page_ready"}"#);
        let list = s.page(|m| m["type"] == "phone_list" && m["part"] == "first");
        assert!(!list.to_string().contains("s:a1"), "{list}");
        assert_eq!(s.page(|m| m["type"] == "app_state")["computer"]["known"], false);
        let until = std::time::Instant::now() + WAIT;
        while paired().contains("forgets") {
            assert!(std::time::Instant::now() < until, "it is not gone on with: {}", paired());
            std::thread::sleep(Duration::from_millis(5));
        }
        for mark in OF_IT {
            assert!(!holds(&at, mark), "{mark} is still there (keep nothing: {nothing})");
        }
        e.page(br#"{"type": "phone_thread", "row": "c:7", "n": 3}"#);
        assert_eq!(s.page(|m| m["type"] == "app_draft")["text"], "halb");
    }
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
