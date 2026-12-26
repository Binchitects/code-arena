//! The engine from outside, with a stand-in shell: what goes in and what comes out, a fault, and what is left behind.
// A test is a program with an environment, which the engine is not.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ca_phone::{Calls, Engine, Key, No, Shell};
use serde_json::{Value, json};

#[path = "stand_in/shell.rs"]
mod shell;
use shell::StandIn;

fn setup(folder: &Path) -> Vec<u8> {
    json!({"folder": folder, "certs": [], "name": "Pixel 8", "app": "2.13.0", "android": "16"}).to_string().into_bytes()
}

fn started(folder: &Path) -> (Arc<Engine>, Arc<StandIn>) {
    let stand_in = StandIn::new();
    let engine = Arc::new(Engine::start(&setup(folder), stand_in.clone()).unwrap());
    stand_in.give_to(&engine);
    // As the Java shell does: its keys first.
    stand_in.say_keys(&engine);
    (engine, stand_in)
}

fn is(name: &'static str) -> impl Fn(&Value) -> bool {
    move |m| m["type"] == name
}

fn say(e: &Engine, m: Value) {
    e.page(m.to_string().as_bytes());
}

#[test]
fn it_says_how_things_stand_and_what_is_not_there_yet() {
    let dir = tempfile::tempdir().unwrap();
    let (e, s) = started(dir.path());
    say(&e, json!({"type": "page_ready"}));
    let state = s.page(is("app_state"));
    assert_eq!((&state["computer"]["known"], &state["arena"]["known"]), (&json!(false), &json!(false)));
    assert_eq!(state["version"], "2.13.0");
    say(&e, json!({"type": "phone_list", "n": 4}));
    let list = s.page(|m| m["type"] == "phone_list" && m["n"] == 4);
    assert_eq!(list["rows"], json!([]));
    say(&e, json!({"type": "phone_send", "row": "s:1", "text": "hallo", "key": "k1", "when": "now"}));
    let note = s.page(is("app_note"));
    assert_eq!((&note["of"], &note["key"], &note["row"]), (&json!("phone_send"), &json!("k1"), &json!("s:1")));
    assert!(note["text"].as_str().unwrap().contains("No computer is paired"));
    // The shell's screens are opened, and none of its buttons does more yet.
    say(&e, json!({"type": "page_open", "what": "pair"}));
    assert_eq!(s.shell(is("show_screen"))["what"], "pair");
    e.shell(br#"{"type":"shell_code","text":"CODEARENA1:x"}"#, None);
    assert_eq!(s.shell(is("show_pairing"))["state"], "failed");
    e.shell(br#"{"type":"shell_key","url":"llm.example"}"#, Some(ca_phone::Zeroizing::new(b"a mark".to_vec())));
    assert_eq!(s.shell(is("show_signin"))["state"], "failed");
    e.shell(br#"{"type":"shell_link","url":"codearena://row/s:1"}"#, None);
    assert_eq!(s.page(is("app_go"))["row"], "s:1");
}

#[test]
fn what_the_page_may_not_say_does_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (e, s) = started(dir.path());
    for m in [
        json!({"type": "phone_answer", "row": "s:1", "id": "turn:1", "answer": "yes"}),
        json!({"type": "shell_sheet", "sheet": 1, "press": "allow"}),
        json!({"type": "shell_forget", "what": "everything"}),
        json!({"type": "shell_signin", "url": "https://x.example", "user": "a"}),
        json!({"type": "phone_send", "row": "s:1", "text": 5, "key": "k", "when": "now"}),
        json!(["page_ready"]),
    ] {
        say(&e, m);
    }
    e.page(b"not json");
    say(&e, json!({"type": "page_ready"}));
    // `page_ready` is answered with how things stand and with the list, and nothing else was said.
    s.page(is("phone_list"));
    assert_eq!(s.pages().len(), 2, "{:?}", s.pages());
    assert_eq!(s.pages()[0]["type"], "app_state");
}

/// Words longer than a message may hold are the person's words all the same: they are not sent, and that is said with
/// their key, so that the page can put them back in the box. What the page says wrong in any other way does nothing.
#[test]
fn words_that_are_too_long_are_not_sent_and_the_page_is_told_so() {
    use ca_phone::wire::limits;
    let dir = tempfile::tempdir().unwrap();
    let (e, s) = started(dir.path());
    let long = "x".repeat(limits::TEXT + 1);
    say(&e, json!({"type": "phone_send", "n": 3, "row": "s:1", "text": long, "key": "k3", "when": "now"}));
    let note = s.page(is("app_note"));
    assert_eq!(note["text"], ca_phone::words::TOO_LONG);
    assert_eq!(
        (&note["of"], &note["n"], &note["row"], &note["key"]),
        (&json!("phone_send"), &json!(3), &json!("s:1"), &json!("k3"))
    );
    // Words inside an answer to a question, too.
    s.forget();
    let answers = json!([{"picked": [], "text": "y".repeat(limits::LINE_TO_ENGINE / 2)}]);
    say(&e, json!({"type": "question_answer", "n": 4, "row": "s:1", "id": 1, "answers": answers}));
    let note = s.page(is("app_note"));
    assert_eq!(
        (&note["text"], &note["of"], &note["n"]),
        (&json!(ca_phone::words::TOO_LONG), &json!("question_answer"), &json!(4))
    );
    // A word that is not one of its kind, or a text where a number belongs, is no word of the page's: nothing.
    s.forget();
    say(&e, json!({"type": "phone_send", "n": 5, "row": "s:1", "text": "Hi", "key": "k5", "when": "x".repeat(100)}));
    say(&e, json!({"type": "phone_send", "n": "x".repeat(100), "row": "s:1", "text": 5, "key": "k6", "when": "now"}));
    say(&e, json!({"type": "page_ready"}));
    s.page(is("phone_list"));
    assert!(!s.pages().iter().any(is("app_note")), "{:?}", s.pages());
}

/// A yes comes only for the sheet the person pressed Allow on, and once; a no and a fault come back as what they are.
#[tokio::test]
async fn the_shell_signs_a_yes_for_its_open_sheet_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (e, s) = started(dir.path());
    let calls: Arc<Calls> = e.calls();
    let text = b"code-arena phone 1 who\n".to_vec();
    let signed = calls.sign(Key::Who, 0, text.clone()).await.unwrap();
    ca_phone::wire::keys::check(&s.spki(Key::Who), &text, &signed).unwrap();
    assert_eq!(calls.sign(Key::Yes, 4, text.clone()).await, Err(No::Person));
    s.press(&e, 5, "allow");
    assert_eq!(calls.sign(Key::Yes, 4, text.clone()).await, Err(No::Person));
    s.press(&e, 4, "allow");
    let signed = calls.sign(Key::Yes, 4, text.clone()).await.unwrap();
    ca_phone::wire::keys::check(&s.spki(Key::Yes), &text, &signed).unwrap();
    assert_eq!(calls.sign(Key::Yes, 4, text.clone()).await, Err(No::Person));
    let key = ca_phone::Zeroizing::new(b"sk-mark".to_vec());
    let closed = calls.close(key.clone()).await.unwrap();
    assert_ne!(closed, *key);
    assert_eq!(calls.open(closed).await.unwrap(), key);
    // An answer nobody waits for is dropped.
    e.give(9999, None, "person");
}

/// A shell that panics where it is told to.
struct Breaks(Arc<StandIn>, AtomicBool);

impl Shell for Breaks {
    fn to_page(&self, lines: &str) {
        self.0.to_page(lines);
    }
    fn to_shell(&self, line: &str) {
        self.0.to_shell(line);
        assert!(!self.1.swap(false, Ordering::SeqCst), "somebody's words");
    }
    fn sign(&self, _: u64, _: Key, _: u64, _: &[u8]) {
        panic!("somebody's words");
    }
    fn wrap(&self, _: u64, _: bool, _: &[u8]) {}
}

#[tokio::test]
async fn after_a_fault_it_starts_once_more_and_after_a_second_one_waits_for_the_person() {
    let dir = tempfile::tempdir().unwrap();
    let s = StandIn::new();
    let shell = Arc::new(Breaks(s.clone(), AtomicBool::new(true)));
    let e = Engine::start(&setup(dir.path()), shell).unwrap();
    say(&e, json!({"type": "page_draft", "row": "s:1", "text": "halb"}));
    say(&e, json!({"type": "page_open", "what": "about"}));
    let fault = s.shell(is("show_fault"));
    assert_eq!(fault["down"], false);
    // What is kept of it says where, and none of anybody's words.
    let kept = std::fs::read_to_string(dir.path().join("last-fault.txt")).unwrap();
    assert!(kept.contains("engine.rs:") && kept.contains("phone-calls") && kept.contains("2.13.0"), "{kept}");
    assert!(!kept.contains("words"), "{kept}");
    say(&e, json!({"type": "page_ready"}));
    s.page(is("app_state"));
    // A panic is never a yes.
    s.forget();
    assert_eq!(e.calls().sign(Key::Yes, 1, vec![1]).await, Err(No::Fault));
    assert_eq!(s.shell(is("show_fault"))["down"], true);
    s.forget();
    e.shell(br#"{"type":"shell_again"}"#, None);
    // By itself: a page that was told that the engine stopped is told by this that it is there again.
    s.page(is("app_state"));
    say(&e, json!({"type": "page_ready"}));
    s.page(is("phone_list"));
}

/// The engine writes under its folder and nowhere else. A program of its own, as the home folder is a process's.
#[test]
fn it_leaves_nothing_in_a_home_folder() {
    const HERE: &str = "PHONE_ENGINE_HERE";
    if let Some(folder) = std::env::var_os(HERE) {
        let (e, s) = started(Path::new(&folder));
        say(&e, json!({"type": "page_draft", "row": "s:1", "text": "halb"}));
        say(&e, json!({"type": "page_ready"}));
        s.page(is("app_state"));
        return;
    }
    let (home, folder) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut run = Command::new(std::env::current_exe().unwrap());
    run.args(["--exact", "it_leaves_nothing_in_a_home_folder", "--nocapture"]).env(HERE, folder.path());
    for name in
        ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "TMPDIR", "TEMP", "TMP"]
    {
        run.env(name, home.path());
    }
    let out = run.output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let left: Vec<_> = std::fs::read_dir(home.path()).unwrap().map(|e| e.unwrap().path()).collect();
    assert!(left.is_empty(), "{left:?}");
    assert!(folder.path().join("kept.db").exists());
}
