//! `code-arena import legacy` as people run it: synthetic sessions of the older .NET Code Arena (hand-written, in
//! `fixtures/legacy/`, one for each form the program wrote over its releases) put where it kept them, in a temporary
//! home.

use std::path::{Path, PathBuf};
use std::process::Command;

use ca_session::Store;
use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

fn code_arena(home: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    // The person's own home is the temporary one too: the usual places of the old program are looked in, and the real
    // ones of whoever runs the tests are never touched.
    let person = home.join("person");
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    c.env("HOME", &person)
        .env("USERPROFILE", &person)
        .env("LOCALAPPDATA", person.join("local"))
        .env("APPDATA", person.join("roaming"));
    for v in [
        "ARENA_URL",
        "ARENA_API_KEY",
        "ARENA_GATEWAY_URL",
        "ARENA_MCP_URL",
        "ARENA_MODEL",
        "CODE_ARENA_MODE",
        "XDG_DATA_HOME",
    ] {
        c.env_remove(v);
    }
    c
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join("legacy")
}

/// A home with the old sessions where the old program kept them (its data folder's sessions/).
fn home_with_old_chats() -> (tempfile::TempDir, PathBuf) {
    let home = tempfile::tempdir().expect("home");
    let sessions = home.path().join("data").join("sessions");
    std::fs::create_dir_all(&sessions).expect("sessions");
    for f in std::fs::read_dir(fixtures()).expect("fixtures").flatten() {
        std::fs::copy(f.path(), sessions.join(f.file_name())).expect("copy");
    }
    (home, sessions)
}

fn run(home: &Path, args: &[&str]) -> (String, i32) {
    let o = code_arena(home).args(args).output().expect("run");
    (String::from_utf8_lossy(&o.stdout).into_owned(), o.status.code().unwrap_or(-1))
}

fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut all: Vec<_> = std::fs::read_dir(dir)
        .expect("dir")
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).expect("read")))
        .collect();
    all.sort();
    all
}

#[test]
fn old_chats_are_counted_brought_over_once_and_listed_with_their_whole_history() {
    let (home, sessions) = home_with_old_chats();
    let before = snapshot(&sessions);

    let (said, code) = run(home.path(), &["import", "legacy", "--dry-run"]);
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("Would bring over 4 chats (16 messages)"), "{said}");
    assert!(said.contains("1 chat with no message"), "{said}");
    assert!(said.contains("2 lines could not be read and 1 message left out, in 1 chat"), "{said}");
    assert!(
        !home.path().join("data").join("sessions.db").exists() || {
            let s = Store::open(&home.path().join("data").join("sessions.db")).expect("store");
            s.list("/synthetic/project-a", 10).expect("list").is_empty()
        }
    );

    let (said, code) = run(home.path(), &["import", "legacy"]);
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("Brought over 4 chats (16 messages)"), "{said}");
    for text in ["synthetic question", "Synthetic", "/synthetic", "synthetic-chat"] {
        assert!(!said.contains(text), "the report says no chat's words, folders or ids: {said}");
    }

    let store = Store::open(&home.path().join("data").join("sessions.db")).expect("store");
    let a = store.list("/synthetic/project-a", 10).expect("list a");
    let b = store.list("/synthetic/project-b", 10).expect("list b");
    assert_eq!((a.len(), b.len()), (2, 2), "listed under the folders they were in");
    // The newest first, by their own times.
    assert_eq!(a[0].id, "20261107-200000-b2b2b2");
    assert_eq!(a[0].messages, 5);
    assert_eq!(a[0].title, "Read the synthetic file.");
    let early = store.page("20261005-100000-a1a1a1", 10, None).expect("early");
    assert_eq!(early.messages.len(), 2);
    assert_eq!(early.messages[1].message.reasoning.as_deref(), Some("A synthetic thought."));
    // The rewound question is gone, the compaction stands, and the model reads from it.
    let rewound = store.page("20261120-090000-c3c3c3", 10, None).expect("rewound");
    let said: Vec<&str> = rewound.messages.iter().map(|m| m.message.content.as_str()).collect();
    assert_eq!(said.len(), 7);
    assert!(!said.contains(&"A question to be rewound."));
    let view = store.model_view("20261120-090000-c3c3c3").expect("view");
    assert_eq!((view.through, view.summary.as_deref()), (Some(3), Some("## Goal\nA synthetic goal.")));
    assert_eq!(view.messages.len(), 3);
    // The session that was in step with Arena is joined to no chat of it, and none of it is sent.
    let link = store.chat_link("20261107-200000-b2b2b2").expect("link");
    assert_eq!((link.chat.as_deref(), link.off), (None, true));
    assert_eq!(store.arena_id("20261107-200000-b2b2b2", 0).expect("id"), None);
    assert!(store.origin("20261005-100000-a1a1a1").expect("origin").is_some_and(|o| o == "dotnet 5.6.1"));

    // Twice makes no more.
    let (again, code) = run(home.path(), &["import", "legacy"]);
    assert_eq!(code, 0, "{again}");
    assert!(again.contains("Brought over 0 chats"), "{again}");
    assert!(again.contains("4 brought over before"), "{again}");
    let store = Store::open(&home.path().join("data").join("sessions.db")).expect("store");
    assert_eq!(store.list("/synthetic/project-a", 10).expect("list").len(), 2);

    assert_eq!(snapshot(&sessions), before, "the old files are as they were");
}

#[test]
fn a_folder_named_by_from_is_read_and_one_with_no_chats_says_where_it_looked() {
    let home = tempfile::tempdir().expect("home");
    let (said, code) = run(home.path(), &["import", "legacy"]);
    assert_eq!(code, 0, "{said}");
    assert!(said.starts_with("No chats of the older Code Arena (.NET) were found. Looked in:"), "{said}");
    let (said, code) = run(home.path(), &["import", "legacy", "--from", fixtures().to_str().expect("path")]);
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("Brought over 4 chats (16 messages)"), "{said}");
    let (said, code) = run(home.path(), &["import", "legacy", "--from", "/no/such/folder-here"]);
    assert_eq!(code, 2, "{said}");
}

/// A model that answers every request the same, and keeps what each request held.
struct Echo(std::sync::Arc<std::sync::Mutex<Vec<Value>>>);

impl Respond for Echo {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        self.0.lock().expect("lock").push(serde_json::from_slice(&r.body).expect("json"));
        let event = json!({"choices": [{"delta": {"content": "Noted."}, "finish_reason": "stop"}]});
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

/// An old chat in a folder that exists (so that it is listed by the folder the program is opened in): a compaction
/// that stands for its first part, and an end on a tool call that never had its result (the old program was stopped).
fn resumable(folder: &Path) -> String {
    let cwd = std::fs::canonicalize(folder).expect("real folder").display().to_string();
    let line = |v: Value| format!("{v}\n");
    let summary = "[The conversation so far, summarized to fit the model's window]\n\n## Goal\nA synthetic goal.";
    [
        line(json!({"type": "session", "cwd": cwd, "model": "a-model-no-longer-listed", "created": "2026-11-07T10:00:00+00:00", "version": "7.8.3"})),
        line(json!({"type": "message", "at": "2026-11-07T10:00:01+00:00", "n": 0, "message": {"role": "user", "content": "First synthetic question."}})),
        line(json!({"type": "message", "at": "2026-11-07T10:00:02+00:00", "n": 1, "message": {"role": "assistant", "content": "First synthetic answer."}})),
        line(json!({"type": "message", "at": "2026-11-07T10:00:03+00:00", "n": 2, "message": {"role": "user", "content": "Second synthetic question."}})),
        line(json!({"type": "message", "at": "2026-11-07T10:00:04+00:00", "n": 3, "message": {"role": "assistant", "content": null,
            "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "read_file", "arguments": "{\"path\":\"a.txt\"}"}}]}})),
        line(json!({"type": "message", "at": "2026-11-07T10:00:05+00:00", "n": 4, "message": {"role": "tool", "tool_call_id": "call_1", "content": "synthetic file"}})),
        line(json!({"type": "message", "at": "2026-11-07T10:00:06+00:00", "n": 5, "message": {"role": "assistant", "content": "Second synthetic answer."}})),
        line(json!({"type": "compact", "from": 2, "messages": [
            {"role": "user", "content": summary}, {"role": "assistant", "content": "Understood: I have the summary and carry on from there."},
            {"role": "user", "content": "Second synthetic question."},
            {"role": "assistant", "content": null, "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "read_file", "arguments": "{}"}}]},
            {"role": "tool", "tool_call_id": "call_1", "content": "synthetic file"},
            {"role": "assistant", "content": "Second synthetic answer."}]})),
        line(json!({"type": "message", "at": "2026-11-07T10:00:07+00:00", "n": 6, "message": {"role": "user", "content": "Third synthetic question."}})),
        line(json!({"type": "message", "at": "2026-11-07T10:00:08+00:00", "n": 7, "message": {"role": "assistant", "content": null,
            "tool_calls": [{"id": "call_2", "type": "function", "function": {"name": "read_file", "arguments": "{\"path\":\"b.txt\"}"}}]}})),
    ]
    .concat()
}

#[tokio::test]
async fn an_imported_chat_is_continued_in_its_folder_with_a_model_of_today_and_the_model_reads_its_summary() {
    let gateway = MockServer::start().await;
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    Mock::given(path("/v1/chat/completions")).respond_with(Echo(seen.clone())).mount(&gateway).await;
    let home = tempfile::tempdir().expect("home");
    let folder = tempfile::tempdir().expect("folder");
    let sessions = home.path().join("data").join("sessions");
    std::fs::create_dir_all(&sessions).expect("sessions");
    std::fs::write(sessions.join("20261107-100000-aaaaaa.jsonl"), resumable(folder.path())).expect("old chat");
    let run = |args: &[&str]| {
        code_arena(home.path())
            .args(args)
            .arg("-C")
            .arg(folder.path())
            .env("ARENA_URL", "https://arena.example")
            .env("ARENA_API_KEY", "sk-test-only")
            .env("ARENA_PROJECT", "p-test")
            .env("ARENA_GATEWAY_URL", gateway.uri())
            .env("ARENA_MODEL", "qwen")
            .output()
            .expect("runs")
    };
    let said = run(&["import", "legacy"]);
    assert!(
        String::from_utf8_lossy(&said.stdout).contains("Brought over 1 chat (8 messages)"),
        "{}",
        String::from_utf8_lossy(&said.stdout)
    );

    // Continued by the folder it is in: listed there, and goes on with the model of today.
    let out = run(&["-p", "and then?", "--continue", "--output", "json"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let session =
        serde_json::from_slice::<Value>(&out.stdout).expect("json")["session"].as_str().expect("id").to_string();
    assert_eq!(session, "20261107-100000-aaaaaa", "the imported chat, not a new one");
    let requests = seen.lock().expect("lock");
    assert_eq!(requests[0]["model"], "qwen");
    let messages = requests[0]["messages"].as_array().expect("messages");
    let all: Vec<String> = messages.iter().map(|m| m.to_string()).collect();
    let joined = all.join("\n");
    // The summary stands for the first question; what follows it, and the new question, are read.
    assert!(joined.contains("A synthetic goal."), "{joined}");
    assert!(!joined.contains("First synthetic question."), "{joined}");
    assert!(joined.contains("Second synthetic question.") && joined.contains("Third synthetic question."), "{joined}");
    assert!(joined.contains("and then?"), "{joined}");
    // Every call the model made has its result, or the request would be refused by the model's server.
    let calls: Vec<&str> = messages
        .iter()
        .flat_map(|m| m["tool_calls"].as_array().into_iter().flatten())
        .filter_map(|c| c["id"].as_str())
        .collect();
    let results: Vec<&str> =
        messages.iter().filter(|m| m["role"] == "tool").filter_map(|m| m["tool_call_id"].as_str()).collect();
    for c in &calls {
        assert!(results.contains(c), "the call {c} has no result: {joined}");
    }
    // Resumed by its id too, and the whole history is still in the store.
    drop(requests);
    let again = run(&["-p", "once more", "--resume", &session, "--output", "json"]);
    assert!(again.status.success(), "{}", String::from_utf8_lossy(&again.stderr));
    let store = Store::open(&home.path().join("data").join("sessions.db")).expect("store");
    // The 8 of the old chat, the turn's question and answer twice, and the one result the stopped call was given.
    assert_eq!(store.summary(&session).expect("summary").messages, 8 + 2 + 2 + 1);
}

#[test]
fn import_with_no_word_still_lists_the_editors_setup_and_legacy_has_its_own_help() {
    let home = tempfile::tempdir().expect("home");
    // The setup import is as it was: an editor that is not known is refused in words, nothing is brought over.
    let (said, code) = run(home.path(), &["import", "--from", "no-such-editor"]);
    assert_ne!(code, 99, "{said}");
    assert!(!said.contains("Brought over"), "{said}");
    let (help, code) = run(home.path(), &["import", "legacy", "--help"]);
    assert_eq!(code, 0, "{help}");
    for word in ["--from", "--dry-run", "LOCALAPPDATA", "CODE_ARENA_HOME"] {
        assert!(help.contains(word), "{word} not in: {help}");
    }
    // The two do not mix: the setup's words do not go with the legacy word.
    let (_said, code) = run(home.path(), &["import", "--take", "all", "legacy"]);
    assert_ne!(code, 0);
}
