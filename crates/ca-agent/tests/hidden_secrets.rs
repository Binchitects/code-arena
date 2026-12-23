//! A secret in what a tool gives reaches neither the model nor what is shown, kept aside or recorded, whether the model
//! called the tool or a program of its did; a file read is given as it is, and told to the person once; and one of our
//! markers is never written.

mod common;

use std::sync::{Arc, Mutex};

use ca_agent::policy::Mode;
use ca_agent::{Aside, Call, Events, Window};
use ca_tools::{Context, Kind, Output, Tool};
use common::{call, say};
use serde_json::{Value, json};

const MARKER: &str = "[secret hidden: GitHub token]";

/// Made of parts, so that this file holds no text that looks like a token.
fn token() -> String {
    ["ghp", "_", "R7tQ2mZx9KpL", "4vNc8WsB1dYf", "6HgJ3uTa5EoI"].concat()
}

/// A server's tool: gives what it is told to, or changes something with it.
struct Theirs(Kind, String, Arc<Mutex<Vec<Value>>>);

#[async_trait::async_trait]
impl Tool for Theirs {
    fn def(&self) -> ca_llm::ToolDef {
        let name = if self.0 == Kind::Read { "mcp__box__look" } else { "mcp__box__put" };
        ca_llm::ToolDef { name: name.into(), description: "d".into(), parameters: json!({"type": "object"}) }
    }
    fn kind(&self) -> Kind {
        self.0
    }
    fn subject(&self, _args: &Value) -> String {
        "it".into()
    }
    fn group(&self) -> String {
        "box".into()
    }
    async fn run(&self, args: Value, _ctx: &Context) -> Output {
        self.2.lock().expect("lock").push(args);
        Output { whole: Some(format!("{}{}", self.1, "line\n".repeat(20_000))), ..Output::ok(self.1.clone()) }
    }
}

/// What the faces are given.
#[derive(Default)]
struct Shown {
    ends: Vec<String>,
    notices: Vec<String>,
    refused: Vec<String>,
}

impl Events for Shown {
    fn tool_end(&mut self, _c: &Call<'_>, o: &Output, _t: std::time::Duration) {
        self.ends.push(format!("{}{}", o.text, o.whole.as_deref().unwrap_or("")));
    }
    fn notice(&mut self, text: &str) {
        self.notices.push(text.to_string());
    }
    fn tool_not_run(&mut self, _c: &Call<'_>, why: &str, _denied: bool) {
        self.refused.push(why.to_string());
    }
}

struct Aloft(Arc<Mutex<Vec<String>>>);

impl Aside for Aloft {
    fn keep(&mut self, text: &str) -> Option<String> {
        self.0.lock().expect("lock").push(text.to_string());
        Some("r1".into())
    }
    fn kept_len(&self, _h: &str) -> Option<usize> {
        None
    }
}

fn window() -> Window {
    Window::new(Some(65_536), Some(1_000), Some(80), 25)
}

#[tokio::test]
async fn a_secret_a_tool_gives_is_hidden_before_it_is_shown_kept_or_sent() {
    let answers = vec![
        call(1, "mcp__box__look", json!({})),
        call(2, "grep", json!({"pattern": "key"})),
        call(3, "run_shell", json!({"command": "cat notes.txt"})),
        say("Seen."),
    ];
    let (server, seen) = common::model(answers, "").await;
    let dir = tempfile::tempdir().expect("temp");
    std::fs::write(dir.path().join("notes.txt"), format!("the key is {}\n", token())).expect("write");
    let mut tools = common::shell_tools();
    tools.push(Arc::new(Theirs(Kind::Read, format!("token {}\n", token()), Arc::default())));
    let mut a = common::agent(&server, dir.path(), tools, window(), Mode::Yolo, "system");
    let kept: Arc<Mutex<Vec<String>>> = Arc::default();
    a.aside = Some(Box::new(Aloft(kept.clone())));
    let mut shown = Shown::default();
    a.turn("look", &mut shown).await.expect("turn");
    assert_eq!(shown.ends.len(), 3);
    for e in &shown.ends {
        assert!(e.contains(MARKER) && !e.contains(&token()), "{}", &e[..e.len().min(300)]);
    }
    let kept = kept.lock().expect("lock").join("\n");
    assert!(kept.contains(MARKER) && !kept.contains(&token()));
    let sent = seen.lock().expect("lock").iter().map(|(raw, _)| raw.clone()).collect::<String>();
    assert!(sent.contains(MARKER) && !sent.contains(&token()));
    assert!(shown.notices.is_empty(), "{:?}", shown.notices);
}

#[tokio::test]
async fn a_file_read_is_given_as_it_is_and_the_person_told_once_and_turned_off_nothing_is_hidden() {
    let answers = vec![
        call(1, "read_file", json!({"path": "notes.txt"})),
        call(2, "read_file", json!({"path": "notes.txt", "offset": 1, "limit": 1})),
        say("Read."),
        call(3, "grep", json!({"pattern": "key"})),
        say("Found."),
    ];
    let (server, seen) = common::model(answers, "").await;
    let dir = tempfile::tempdir().expect("temp");
    std::fs::write(dir.path().join("notes.txt"), format!("the key is {}\n", token())).expect("write");
    let mut a = common::agent(&server, dir.path(), common::file_tools(), window(), Mode::Yolo, "system");
    let mut shown = Shown::default();
    a.turn("read", &mut shown).await.expect("turn");
    assert!(shown.ends.iter().all(|e| e.contains(&token())), "{:?}", shown.ends);
    assert_eq!(shown.notices.len(), 1, "{:?}", shown.notices);
    let said = &shown.notices[0];
    assert!(said.starts_with("notes.txt holds") && said.contains("GitHub token") && !said.contains(&token()), "{said}");
    a.ctx.secrets.set(false);
    a.turn("find", &mut shown).await.expect("turn");
    let last = common::main_requests(&seen).pop().expect("a request")["messages"].to_string();
    assert!(last.contains(&token()) && !last.contains(MARKER));
}

#[tokio::test]
async fn a_change_that_holds_a_marker_is_refused_before_it_is_asked_about_or_run() {
    let answers = vec![
        call(1, "write_file", json!({"path": "a.txt", "content": format!("key={MARKER}\n")})),
        call(2, "run_shell", json!({"command": format!("echo '{MARKER}' > b.txt")})),
        call(3, "mcp__box__put", json!({"rows": [{"text": format!("key={MARKER}")}]})),
        say("Not done."),
    ];
    let (server, _seen) = common::model(answers, "").await;
    let dir = tempfile::tempdir().expect("temp");
    let ran: Arc<Mutex<Vec<Value>>> = Arc::default();
    let mut tools = common::shell_tools();
    tools.push(Arc::new(Theirs(Kind::Edit, "done".into(), ran.clone())));
    // Nobody can be asked: a call that came to its question would be refused in other words.
    let mut a = common::agent(&server, dir.path(), tools, window(), Mode::Ask, "system");
    let mut shown = Shown::default();
    a.turn("change", &mut shown).await.expect("turn");
    assert_eq!(shown.refused.len(), 3, "{:?}", shown.refused);
    assert!(shown.refused.iter().all(|w| w.contains("hid a secret")), "{:?}", shown.refused);
    assert!(shown.ends.is_empty() && ran.lock().expect("lock").is_empty());
    assert!(!dir.path().join("a.txt").exists() && !dir.path().join("b.txt").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn a_program_is_given_and_gives_no_secret_and_cannot_write_a_marker() {
    if !std::process::Command::new("python3").arg("-c").arg("pass").status().is_ok_and(|s| s.success()) {
        eprintln!("skipped: no python3 here");
        return;
    }
    let mark = "'[secret ' + 'hidden: GitHub token]'";
    let code = format!(
        "import arena\nr = arena.box.mcp__box__look()\nprint('has', 'ghp' + '_' in str(r))\nprint(open('notes.txt').read())\ntry:\n    arena.local.write_file(path='a.txt', content={mark})\n    print('written')\nexcept arena.ToolError as e:\n    print('no:', e)\n"
    );
    // Its output's bound falls within a token: what is before it is hidden too.
    let long = "print('é' * 29979 + ' ' + open('notes.txt').read()[11:], end='')\nprint('x' * 100000)";
    let answers = vec![
        call(1, "run_code", json!({"code": code, "safe": false})),
        call(2, "run_code", json!({"code": long, "safe": false})),
        say("Done."),
    ];
    let (server, seen) = common::model(answers, "").await;
    let dir = tempfile::tempdir().expect("temp");
    std::fs::write(dir.path().join("notes.txt"), format!("the key is {}\n", token())).expect("write");
    let mut tools = common::file_tools();
    tools.push(Arc::new(ca_agent::code_mode::RunCode::default()));
    tools.push(Arc::new(Theirs(Kind::Read, format!("token {}\n", token()), Arc::default())));
    let mut a = common::agent(&server, dir.path(), tools, window(), Mode::Yolo, "system");
    let mut shown = Shown::default();
    a.turn("run", &mut shown).await.expect("turn");
    let first = &shown.ends[0];
    assert!(first.contains("has False") && first.contains(MARKER) && first.contains("no: Not done"), "{first}");
    assert!(!first.contains("written") && !dir.path().join("a.txt").exists(), "{first}");
    let sent = seen.lock().expect("lock").iter().map(|(raw, _)| raw.clone()).collect::<String>();
    assert!(!sent.contains(&token()) && !sent.contains(&token()[..16]), "a token, or its start, was sent");
}
