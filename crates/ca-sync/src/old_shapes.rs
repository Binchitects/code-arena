//! Chats as an older Arena (8.0 on) gives them: pages of 200 that an Arena answers "nothing moved" to by the stamp
//! (as its `ReadAsync` does, whatever `since` says), nulls where today's has text, ids that are numbers, messages
//! that are no messages. Each of these ended a take-in short, silently, before.

use super::*;
use ca_core::Secret;
use ca_llm::Message;
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

/// A web chat of `n` messages (`w0`…), read as Arena's `ReadAsync` reads it: at most `limit` after `since`, `more`
/// while some are left, and `{"unchanged": true}` when the stamp given is the chat's own, before anything else.
struct Web {
    n: usize,
    /// Messages that are given as something no message (a string), at these places.
    broken: Vec<usize>,
    reads: Arc<Mutex<Vec<String>>>,
}

impl Respond for Web {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let q: std::collections::HashMap<String, String> =
            r.url.query_pairs().map(|(k, v)| (k.into(), v.into())).collect();
        if let Ok(mut seen) = self.reads.lock() {
            seen.push(r.url.query().unwrap_or_default().to_string());
        }
        let stamp = format!("leaf-w{}", self.n - 1);
        if q.get("stamp") == Some(&stamp) {
            return ResponseTemplate::new(200).set_body_json(json!({"unchanged": true, "stamp": stamp}));
        }
        let limit: usize = q.get("limit").and_then(|l| l.parse().ok()).unwrap_or(200).min(500);
        let start =
            q.get("since").and_then(|s| s.strip_prefix('w')).and_then(|n| n.parse::<usize>().ok()).map_or(0, |n| n + 1);
        let end = (start + limit).min(self.n);
        let messages: Vec<Value> = (start..end)
            .map(|i| {
                if self.broken.contains(&i) {
                    return json!("not a message");
                }
                let role = if i % 2 == 0 { "user" } else { "assistant" };
                json!({"role": role, "content": format!("m{i}"), "id": format!("w{i}"), "reasoning": null, "toolCalls": null})
            })
            .collect();
        ResponseTemplate::new(200).set_body_json(json!({
            "id": "chat-1", "title": null, "count": self.n, "stamp": stamp,
            "base": if start > 0 { json!(format!("w{}", start - 1)) } else { Value::Null },
            "fork": false, "more": end < self.n, "summary": null, "messages": messages
        }))
    }
}

async fn web(n: usize, broken: Vec<usize>) -> (MockServer, Arc<Mutex<Vec<String>>>) {
    let server = MockServer::start().await;
    let reads = Arc::new(Mutex::new(Vec::new()));
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats/chat-1"))
        .respond_with(Web { n, broken, reads: Arc::clone(&reads) })
        .mount(&server)
        .await;
    (server, reads)
}

type Linked = (Arc<Mutex<Store>>, String, Arc<ChatSync>, Arc<Mutex<Vec<String>>>);

fn linked(server: &MockServer) -> Linked {
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = store.lock().expect("store").create("/w", "qwen", "ask").expect("create");
    store.lock().expect("store").link_chat(&id, "chat-1").expect("link");
    let said = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&said);
    let notice: Notice = Arc::new(move |_, w| s2.lock().expect("said").push(w));
    let arena = ArenaClient::new(&server.uri(), Some(Secret::new("sk-test")), None).expect("client");
    let sync = ChatSync::new(arena, Arc::clone(&store), id.clone(), "/w".into(), None, "qwen".into(), notice);
    (store, id, sync, said)
}

fn contents(store: &Arc<Mutex<Store>>, id: &str) -> Vec<String> {
    store
        .lock()
        .expect("store")
        .page(id, 1000, None)
        .expect("page")
        .messages
        .into_iter()
        .map(|m| m.message.content)
        .collect()
}

#[tokio::test]
async fn a_chat_of_more_than_one_page_comes_in_whole() {
    let (server, reads) = web(450, vec![]).await;
    let (store, id, sync, _) = linked(&server);
    let taken = sync.take_in().await;
    assert_eq!(taken.added.len(), 450, "{:?}", reads.lock().expect("reads"));
    assert_eq!(contents(&store, &id).len(), 450);
    // Whole now: its stamp is kept, and the next read is answered "nothing moved".
    assert_eq!(store.lock().expect("store").chat_link(&id).expect("link").stamp.as_deref(), Some("leaf-w449"));
    assert!(!sync.take_in().await.any());
}

#[tokio::test]
async fn a_session_that_stopped_after_its_first_page_goes_on_where_it_stopped() {
    let (server, _) = web(450, vec![]).await;
    let (store, id, sync, _) = linked(&server);
    // As an older Code Arena left it: 200 messages and the chat's stamp, which Arena answers "unchanged" to.
    {
        let s = store.lock().expect("store");
        for i in 0..200 {
            let m = if i % 2 == 0 { Message::user(format!("m{i}")) } else { Message::assistant(format!("m{i}")) };
            s.append_from_arena(&id, &m, &format!("w{i}"), i % 2 == 0).expect("kept");
        }
        s.set_chat_stamp(&id, Some("leaf-w449")).expect("stamp");
    }
    assert_eq!(sync.take_in().await.added.len(), 250);
    assert_eq!(contents(&store, &id).len(), 450);
}

#[tokio::test]
async fn an_arena_that_says_more_and_gives_nothing_is_not_asked_for_ever() {
    let server = MockServer::start().await;
    let hits = Arc::new(Mutex::new(0usize));
    let h = Arc::clone(&hits);
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats/chat-1"))
        .respond_with(move |_: &Request| {
            *h.lock().expect("hits") += 1;
            ResponseTemplate::new(200).set_body_json(json!({
                "id": "chat-1", "stamp": "s", "base": null, "fork": false, "more": true, "messages": [
                    {"role": "system", "content": "not read", "id": "w0"}]}))
        })
        .mount(&server)
        .await;
    let (_store, _id, sync, _) = linked(&server);
    let taken = tokio::time::timeout(Duration::from_secs(5), sync.take_in()).await.expect("ends");
    assert!(!taken.any());
    assert!(*hits.lock().expect("hits") <= 2, "asked {} times", hits.lock().expect("hits"));
}

#[tokio::test]
async fn one_message_that_is_no_message_leaves_the_rest_and_is_said_once() {
    let (server, _) = web(10, vec![3]).await;
    let (store, id, sync, said) = linked(&server);
    let taken = sync.take_in().await;
    assert_eq!(taken.added.len(), 9);
    assert_eq!(taken.skipped, 1);
    assert_eq!(contents(&store, &id).len(), 9);
    assert_eq!(
        said.lock().expect("said").as_slice(),
        ["1 message of this web chat could not be shown here: the rest is."]
    );
    // Said once for the session, not at every read.
    store.lock().expect("store").truncate(&id, 0).expect("back");
    sync.take_in().await;
    assert_eq!(said.lock().expect("said").len(), 1);
}

#[tokio::test]
async fn nulls_where_text_is_and_ids_that_are_numbers_read_as_today() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats/chat-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 7, "title": null, "model": null, "count": null, "stamp": null, "base": null, "fork": null,
            "more": null, "summary": null, "messages": [
              {"role": "User", "content": "asked", "id": 41, "attachments": [{"id": 9, "name": null, "kind": "text", "contentType": null}]},
              {"role": "assistant", "content": null, "id": 42, "toolCalls": [
                  {"type": "function", "function": {"name": "read_file", "arguments": {"path": "p.rs"}}}]},
              {"role": "tool", "content": "fn parse() {}", "id": 43, "toolCallId": "call_0_0", "name": "read_file"},
              {"role": "assistant", "content": [{"type": "text", "text": "It parses."}], "id": 44, "promptTokens": 5.0}]
        })))
        .mount(&server)
        .await;
    let (store, id, sync, said) = linked(&server);
    let taken = sync.take_in().await;
    assert_eq!(taken.added.len(), 4, "{:?}", taken.problem);
    assert!(taken.problem.is_none() && said.lock().expect("said").is_empty());
    let kept = store.lock().expect("store").page(&id, 10, None).expect("page").messages;
    assert_eq!(kept[0].message.content, "asked");
    assert_eq!(kept[1].message.tool_calls[0].name, "read_file");
    assert_eq!(kept[1].message.tool_calls[0].arguments, "{\"path\":\"p.rs\"}");
    assert!(!kept[1].message.tool_calls[0].id.is_empty());
    assert_eq!(kept[3].message.content, "It parses.");
    assert_eq!(store.lock().expect("store").seq_by_arena(&id, "44").expect("by id"), Some(3));
}

#[tokio::test]
async fn an_answer_that_is_no_chat_is_said_in_words_not_lost() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats/chat-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!(["not", "a", "chat"])))
        .mount(&server)
        .await;
    let (_store, _id, sync, _) = linked(&server);
    let taken = sync.take_in().await;
    assert!(!taken.any());
    // Plain words for the person, with nothing of the parser in them; the exact words are kept apart.
    let p = taken.problem.as_deref().expect("a problem");
    assert!(p.contains("could not read as a chat") && !p.contains("expected") && !p.contains("invalid"), "{p}");
    assert!(taken.detail.is_some(), "the parser's own words are kept for a log");
}

#[test]
fn a_call_without_an_id_or_with_a_single_object_is_still_a_call() {
    use ca_arena::chats::SyncMessage;
    let one = SyncMessage {
        role: "assistant".into(),
        id: Some("w5".into()),
        tool_calls: Some(json!({"function": {"name": "grep", "arguments": "{}"}})),
        ..Default::default()
    };
    let m = from_arena(&one).expect("message");
    assert_eq!(
        (m.tool_calls.len(), m.tool_calls[0].name.as_str(), m.tool_calls[0].id.as_str()),
        (1, "grep", "call_w5_0")
    );
    let text = SyncMessage {
        role: "assistant".into(),
        tool_calls: Some(json!("[{\"id\":\"k\",\"function\":{\"name\":\"ls\",\"arguments\":\"{}\"}}]")),
        ..Default::default()
    };
    assert_eq!(from_arena(&text).expect("message").tool_calls[0].id, "k");
    let old = SyncMessage { role: "Function".into(), tool_call_id: Some("k".into()), ..Default::default() };
    assert_eq!(from_arena(&old).expect("message").role, ca_llm::Role::Tool);
}

#[tokio::test]
async fn a_first_read_that_failed_leaves_the_next_one_still_the_first_so_a_stopped_session_heals() {
    let (server, reads) = web(450, vec![]).await;
    // The first request of the run fails (a plain 404, not the chat's "gone"); the next ones are Arena's.
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats/chat-1"))
        .respond_with(ResponseTemplate::new(404))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    let (store, id, sync, _) = linked(&server);
    {
        let s = store.lock().expect("store");
        for i in 0..200 {
            let m = if i % 2 == 0 { Message::user(format!("m{i}")) } else { Message::assistant(format!("m{i}")) };
            s.append_from_arena(&id, &m, &format!("w{i}"), i % 2 == 0).expect("kept");
        }
        s.set_chat_stamp(&id, Some("leaf-w449")).expect("stamp");
    }
    assert!(!sync.take_in().await.any(), "the first read failed");
    // Had the failed read spent the first one, this read would carry the stamp and be answered "nothing moved".
    assert_eq!(sync.take_in().await.added.len(), 250, "{:?}", reads.lock().expect("reads"));
    assert_eq!(contents(&store, &id).len(), 450);
}

#[tokio::test]
async fn a_page_none_of_whose_messages_can_be_kept_is_said_once_with_its_count() {
    // The whole first page (200) is no messages; Arena has 250 more after it.
    let (server, reads) = web(450, (0..200).collect()).await;
    let (store, id, sync, said) = linked(&server);
    let taken = tokio::time::timeout(Duration::from_secs(5), sync.take_in()).await.expect("ends");
    assert!(!taken.any());
    assert_eq!(taken.cut, Some(200));
    assert_eq!(reads.lock().expect("reads").len(), 1, "the rest is not asked for");
    assert_eq!(contents(&store, &id).len(), 0);
    let said_now = said.lock().expect("said").clone();
    assert!(
        said_now.iter().any(|w| w.starts_with("200 messages of this web chat could not be kept here")),
        "{said_now:?}"
    );
    // Said once for the session.
    sync.take_in().await;
    let n = said.lock().expect("said").iter().filter(|w| w.contains("could not be kept here")).count();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn a_page_the_session_has_already_is_not_said_to_be_lost() {
    let (server, _) = web(450, vec![]).await;
    let (_store, _id, sync, said) = linked(&server);
    sync.take_in().await;
    let before = said.lock().expect("said").len();
    sync.take_in().await;
    assert_eq!(said.lock().expect("said").len(), before);
    assert!(said.lock().expect("said").iter().all(|w| !w.contains("could not be kept")));
}
