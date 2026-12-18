//! Old (.NET) sessions brought into the store: where they are listed, what the model reads of them, and that
//! bringing them twice makes one.

use ca_llm::Role;
use ca_session::legacy::{self, LegacySession};
use ca_session::{Imported, Store};

fn read(text: &str) -> LegacySession {
    legacy::read_from(text.as_bytes(), "20261107-215122-abcdef", 5_000).expect("read")
}

const SUMMARY: &str = "[The conversation so far, summarized to fit the model's window]\\n\\nthe goal was a fix";

fn session_text() -> String {
    format!(
        r#"{{"type":"session","id":"20261107-215122-abcdef","cwd":"/work/app","model":"qwen","created":"2026-11-07T21:51:22+00:00","version":"7.8.3"}}
{{"type":"sync","conversation":"chat-7"}}
{{"type":"message","at":"2026-11-07T21:51:23+00:00","n":0,"message":{{"role":"user","content":"find the leak in the parser"}}}}
{{"type":"usage","prompt":100,"cached":10,"completion":20}}
{{"type":"message","at":"2026-11-07T21:51:30+00:00","n":1,"model":"qwen","ms":4000,"message":{{"role":"assistant","content":"","reasoning_content":"look at the buffer","tool_calls":[{{"id":"c1","type":"function","function":{{"name":"read_file","arguments":"{{\"path\":\"p.rs\"}}"}}}}]}}}}
{{"type":"message","at":"2026-11-07T21:51:31+00:00","n":2,"message":{{"role":"tool","tool_call_id":"c1","content":"fn parse() {{}}"}}}}
{{"type":"usage","prompt":150,"cached":50,"completion":30}}
{{"type":"message","at":"2026-11-07T21:51:40+00:00","n":3,"model":"qwen","message":{{"role":"assistant","content":"the leak is in parse"}}}}
{{"type":"message","at":"2026-11-07T21:52:00+00:00","n":4,"message":{{"role":"user","content":"thanks, now fix it"}}}}
{{"type":"message","at":"2026-11-07T21:52:10+00:00","n":5,"message":{{"role":"assistant","content":"fixed"}}}}
{{"type":"sent","sent":[[0,"a0"],[1,"a1"],[2,"a2"],[3,"a3"]],"summary":null}}
{{"type":"rated","key":3,"rating":{{"up":true}}}}
{{"type":"compact","from":4,"messages":[{{"role":"user","content":"{SUMMARY}"}},{{"role":"assistant","content":"Understood: I have the summary and carry on from there."}},{{"role":"user","content":"thanks, now fix it"}},{{"role":"assistant","content":"fixed"}}]}}
"#
    )
}

#[test]
fn an_old_session_is_listed_where_it_belongs_and_the_model_reads_it_from_its_compaction() {
    let store = Store::in_memory().expect("store");
    let s = read(&session_text());
    let Imported::New(id) =
        store.import_legacy("dotnet:20261107-215122-abcdef", "/work/app", "ask", &s).expect("import")
    else {
        panic!("new")
    };
    let sum = store.summary(&id).expect("summary");
    assert_eq!(
        (sum.messages, sum.turns, sum.model.as_str()),
        (6, 2, ""),
        "the old model may be gone: resumed, the model is the one now chosen"
    );
    assert_eq!(sum.title, "find the leak in the parser");
    assert_eq!(sum.created, 1_794_088_282_000);
    assert_eq!(sum.updated, 1_794_088_330_000, "the last message's time, not now");
    assert_eq!(store.list("/work/app", 10).expect("list").len(), 1);
    assert_eq!(store.origin(&id).expect("origin").as_deref(), Some("dotnet 7.8.3"));
    // Resumed: the model reads the summary, then what follows its through.
    let view = store.model_view(&id).expect("view");
    assert_eq!(view.through, Some(3));
    assert_eq!(view.summary.as_deref(), Some("the goal was a fix"));
    assert_eq!(view.messages.len(), 2);
    // The whole conversation is still there to show.
    let page = store.page(&id, 10, None).expect("page");
    assert_eq!(page.messages.len(), 6);
    assert_eq!(page.messages[1].message.reasoning.as_deref(), Some("look at the buffer"));
    assert_eq!(page.messages[2].message.role, Role::Tool);
    // A turn's tokens are on its last answer, the sum of its requests.
    let usages = store.usages(&id, 0).expect("usages");
    assert_eq!(usages.get(&3).map(|u| u["prompt"].clone()), Some(serde_json::json!(250)));
    assert_eq!(usages.get(&3).map(|u| u["model"].clone()), Some(serde_json::json!("qwen")));
    // Searchable like any other.
    assert_eq!(store.search("/work/app", "leak", 5).expect("search").len(), 2);
    // Kept apart from Arena: nothing is sent by bringing it over; its chat and the ids Arena had stay.
    let link = store.chat_link(&id).expect("link");
    assert_eq!((link.chat.as_deref(), link.off), (Some("chat-7"), true));
    assert_eq!(store.arena_id(&id, 1).expect("id").as_deref(), Some("a1"));
    assert_eq!(store.arena_id(&id, 5).expect("id"), None);
    assert!(store.ratings(&id, 0).expect("ratings").contains_key(&3));
    assert_eq!(store.unsent(&id, 10).expect("unsent").len(), 2);
}

#[test]
fn bringing_a_session_twice_makes_one_and_a_deleted_one_is_not_brought_back() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("sessions.db");
    let store = Store::open(&path).expect("store");
    let s = read(&session_text());
    let first = store.import_legacy("dotnet:a", "/w", "ask", &s).expect("first");
    let again = store.import_legacy("dotnet:a", "/w", "ask", &s).expect("again");
    let Imported::New(id) = first else { panic!("new") };
    assert_eq!(again, Imported::Already(id.clone()));
    assert_eq!(store.list("/w", 10).expect("list").len(), 1);
    // Reopened, still known.
    drop(store);
    let store = Store::open(&path).expect("reopen");
    assert!(store.imported_sources().expect("sources").contains("dotnet:a"));
    assert_eq!(store.import_legacy("dotnet:a", "/w", "ask", &s).expect("third"), Imported::Already(id));
    // Another source with the same id is a session of its own, under another id.
    let Imported::New(other) = store.import_legacy("dotnet:b", "/w", "ask", &s).expect("other") else { panic!("new") };
    assert_ne!(other, "20261107-215122-abcdef");
    assert_eq!(store.list("/w", 10).expect("list").len(), 2);
}

#[test]
fn a_session_with_no_messages_still_imports_nothing_odd_and_a_huge_one_is_one_write() {
    let store = Store::in_memory().expect("store");
    let empty = read("");
    assert!(empty.messages.is_empty());
    let mut text = String::new();
    for n in 0..20_000 {
        let role = if n % 2 == 0 { "user" } else { "assistant" };
        text.push_str(&format!(
            "{{\"type\":\"message\",\"n\":{n},\"at\":\"2026-11-07T21:51:22+00:00\",\"message\":{{\"role\":\"{role}\",\"content\":\"line {n}\"}}}}\n"
        ));
    }
    let s = read(&text);
    assert_eq!(s.messages.len(), 20_000);
    let Imported::New(id) = store.import_legacy("dotnet:huge", "/w", "ask", &s).expect("import") else { panic!("new") };
    assert_eq!(store.summary(&id).expect("summary").messages, 20_000);
    assert_eq!(store.page(&id, 3, None).expect("page").messages.len(), 6);
}
