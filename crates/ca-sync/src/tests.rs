use super::*;
use ca_core::Secret;
use ca_llm::{Message, ToolCall};
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

/// Arena's append: each message gets the id `a` + its ref, and the request is kept to be looked at.
struct Takes(Arc<Mutex<Vec<Value>>>);

impl Respond for Takes {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
        let ids: Vec<String> = body["messages"]
            .as_array()
            .map(|ms| ms.iter().map(|m| format!("a{}", m["ref"].as_str().unwrap_or_default())).collect())
            .unwrap_or_default();
        if let Ok(mut seen) = self.0.lock() {
            seen.push(body);
        }
        ResponseTemplate::new(200).set_body_json(json!({"ids": ids, "count": 0, "stamp": "s", "summarized": false}))
    }
}

async fn arena() -> (MockServer, Arc<Mutex<Vec<Value>>>) {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "chat-1", "created": true})))
        .expect(1)
        .mount(&server)
        .await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/messages"))
        .respond_with(Takes(Arc::clone(&seen)))
        .mount(&server)
        .await;
    (server, seen)
}

fn session(store: &Store) -> String {
    let id = store.create("/w", "qwen", "ask").expect("create");
    store.append(&id, &Message::user("read the parser"), true).expect("u");
    let mut a = Message::assistant("");
    a.tool_calls.push(ToolCall { id: "c1".into(), name: "read_file".into(), arguments: "{\"path\":\"p.rs\"}".into() });
    store.append(&id, &a, false).expect("call");
    store.append(&id, &Message::tool("c1", "fn parse() {}"), false).expect("result");
    store.append(&id, &Message::assistant("It parses."), false).expect("answer");
    id
}

fn sync(server: &MockServer, store: &Arc<Mutex<Store>>, id: &str) -> (Arc<ChatSync>, Arc<Mutex<Vec<String>>>) {
    let said = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&said);
    let notice: Notice = Arc::new(move |_, w| s2.lock().expect("said").push(w));
    let arena = ArenaClient::new(&server.uri(), Some(Secret::new("sk-test")), None).expect("client");
    (ChatSync::new(arena, Arc::clone(store), id.into(), "/w".into(), None, "qwen".into(), notice), said)
}

#[tokio::test]
async fn the_chat_is_made_and_each_message_goes_after_the_last_arena_has() {
    let (server, seen) = arena().await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    let (sync, _) = sync(&server, &store, &id);
    assert_eq!(sync.push().await, Pushed::Done);
    {
        let seen = seen.lock().expect("seen");
        let first = &seen[0];
        assert_eq!(first["parent"], Value::Null);
        assert_eq!(first["branch"], json!(false));
        let ms = first["messages"].as_array().expect("messages");
        assert_eq!(ms.len(), 4);
        assert_eq!(ms[0]["ref"], json!(format!("{id}:0")));
        assert_eq!(ms[1]["toolCalls"][0]["function"]["name"], json!("read_file"));
        assert_eq!(ms[2]["name"], json!("read_file"));
        assert_eq!(ms[2]["toolCallId"], json!("c1"));
        assert_eq!(ms[3]["model"], json!("qwen"));
    }
    store.lock().expect("store").append(&id, &Message::user("and the tests?"), true).expect("u");
    assert_eq!(sync.push().await, Pushed::Done);
    {
        let seen = seen.lock().expect("seen");
        assert_eq!(seen[1]["parent"], json!(format!("a{id}:3")));
        assert_eq!(seen[1]["messages"].as_array().map(Vec::len), Some(1));
    }
    assert_eq!(sync.pending(), 0);
    // Nothing new: nothing sent.
    assert_eq!(sync.push().await, Pushed::Done);
    assert_eq!(seen.lock().expect("seen").len(), 2);
    // Going back to before a turn Arena has: the next goes on a branch from what is left.
    store.lock().expect("store").truncate(&id, 4).expect("rewind");
    store.lock().expect("store").append(&id, &Message::user("another way"), true).expect("u");
    assert_eq!(sync.push().await, Pushed::Done);
    let seen = seen.lock().expect("seen");
    assert_eq!(seen[2]["parent"], json!(format!("a{id}:3")));
    assert_eq!(seen[2]["branch"], json!(true));
    assert!(sync.describe().contains("Arena has every message"), "{}", sync.describe());
}

#[tokio::test]
async fn a_held_session_makes_no_chat_and_once_a_project_is_chosen_its_chat_is_put_in_it_first() {
    let (server, _seen) = arena().await;
    Mock::given(method("PUT"))
        .and(path("/api/code-arena/chats/chat-1/project"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    let (sync, _) = sync(&server, &store, &id);
    let held = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let h = Arc::clone(&held);
    sync.hold_while(Some(Arc::new(move |model: &str| {
        (h.load(std::sync::atomic::Ordering::SeqCst) && model == "qwen").then(|| "Pick a project.".to_string())
    })));
    assert_eq!(sync.push().await, Pushed::Done);
    assert_eq!(sync.chat_for("read the parser").await, None);
    assert!(server.received_requests().await.unwrap_or_default().is_empty(), "nothing went to Arena");
    held.store(false, std::sync::atomic::Ordering::SeqCst);
    sync.put_in_on_make(Some("p-1".into()));
    assert_eq!(sync.push().await, Pushed::Done);
    let got: Vec<(String, String)> = server
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .map(|r| (r.method.to_string(), r.url.path().to_string()))
        .collect();
    let at = |m: &str, p: &str| got.iter().position(|g| g.0 == m && g.1 == p);
    let (made, put, sent) = (
        at("POST", "/api/code-arena/chats"),
        at("PUT", "/api/code-arena/chats/chat-1/project"),
        at("POST", "/api/code-arena/chats/chat-1/messages"),
    );
    assert!(made < put && put < sent && made.is_some(), "{got:?}");
}

#[tokio::test]
async fn a_chat_already_made_is_put_in_the_project_before_more_is_sent_and_nothing_goes_while_it_cannot_be() {
    let server = MockServer::start().await;
    let status = Arc::new(std::sync::atomic::AtomicU16::new(500));
    let st = Arc::clone(&status);
    Mock::given(method("PUT"))
        .and(path("/api/code-arena/chats/chat-1/project"))
        .respond_with(move |_: &Request| ResponseTemplate::new(st.load(std::sync::atomic::Ordering::SeqCst)))
        .mount(&server)
        .await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/messages"))
        .respond_with(Takes(Arc::clone(&seen)))
        .mount(&server)
        .await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    store.lock().expect("store").link_chat(&id, "chat-1").expect("linked");
    let (sync, _) = sync(&server, &store, &id);
    sync.put_in_on_make(Some("p-1".into()));
    // Arena does not take the move: nothing is sent to a chat outside its project.
    assert!(matches!(sync.push().await, Pushed::Retry(_)));
    assert!(seen.lock().expect("seen").is_empty());
    status.store(204, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(sync.push().await, Pushed::Done);
    assert_eq!(seen.lock().expect("seen").len(), 1);
    let puts = server.received_requests().await.unwrap_or_default().iter().filter(|r| r.method == "PUT").count();
    assert_eq!(puts, 2, "asked again until it took it, then not again");
    assert_eq!(sync.push().await, Pushed::Done);
    let puts = server.received_requests().await.unwrap_or_default().iter().filter(|r| r.method == "PUT").count();
    assert_eq!(puts, 2);
}

#[tokio::test]
async fn the_summary_goes_once_arena_has_what_it_covers() {
    let (server, seen) = arena().await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    store.lock().expect("store").compact(&id, 1, "## Goal\nread the parser").expect("compact");
    let (sync, _) = sync(&server, &store, &id);
    assert_eq!(sync.push().await, Pushed::Done);
    let seen = seen.lock().expect("seen");
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[1]["messages"], json!([]));
    assert_eq!(seen[1]["summary"], json!({"upTo": format!("a{id}:1"), "text": "## Goal\nread the parser"}));
    assert!(store.lock().expect("store").unsent_summary(&id).expect("summary").is_none());
}

#[tokio::test]
async fn what_the_web_added_stops_sending_until_it_is_taken_in() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "chat-1", "created": false})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/messages"))
        .respond_with(ResponseTemplate::new(409).set_body_json(json!({
            "id": "chat-1", "title": "t", "count": 5, "stamp": "w5", "base": null, "fork": false, "more": false,
            "summary": null, "status": "behind", "ids": ["w0"],
            "messages": [{"role": "user", "content": "from the web", "id": "w4"}]
        })))
        .expect(1)
        .mount(&server)
        .await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    let (sync, _) = sync(&server, &store, &id);
    assert_eq!(sync.push().await, Pushed::Behind);
    // Asked again before the take-in: nothing is sent.
    assert_eq!(sync.push().await, Pushed::Behind);
    // The first was there already (sent before, its answer lost): it is known by its ref.
    assert_eq!(store.lock().expect("store").last_sent(&id).expect("last"), Some((0, "w0".into())));
    let read = sync.take_behind().expect("what the web added");
    assert_eq!(read.messages[0].text(), "from the web");
}

#[tokio::test]
async fn the_scope_the_chat_is_locked_to_is_kept_as_arena_says_it() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"id": "chat-1", "created": true, "scopeId": "sc1"})),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/messages"))
        .respond_with(Takes(Arc::new(Mutex::new(Vec::new()))))
        .mount(&server)
        .await;
    // Taken off on the web: no message moved, and the short answer says so.
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats/chat-1"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"unchanged": true, "stamp": "s", "scopeId": null})),
        )
        .mount(&server)
        .await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    let (sync, _) = sync(&server, &store, &id);
    let scope = sync.scope();
    assert_eq!(*scope.read().expect("scope"), None);
    // A session started in a project with a scope: its chat is made locked to it.
    assert_eq!(sync.push().await, Pushed::Done);
    assert_eq!(scope.read().expect("scope").as_deref(), Some("sc1"));
    sync.take_in().await;
    assert_eq!(*scope.read().expect("scope"), None);
}

#[tokio::test]
async fn a_chat_deleted_on_the_web_ends_the_sync() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "chat-1", "created": true})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/messages"))
        .respond_with(
            ResponseTemplate::new(404).set_body_json(json!({"status": "gone", "error": "That chat is not there."})),
        )
        .mount(&server)
        .await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    let (sync, said) = sync(&server, &store, &id);
    assert_eq!(sync.push().await, Pushed::Off);
    assert!(store.lock().expect("store").chat_link(&id).expect("link").off);
    assert!(said.lock().expect("said")[0].contains("deleted"));
    assert_eq!(sync.pending(), 0);
}

#[tokio::test]
async fn an_arena_out_of_reach_is_said_once_and_tried_again() {
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    // Nothing listens there, and nothing may: port 1 is the system's (binding it needs root), so no other test's
    // server can take it, as one can take a port just let go.
    let uri = "http://127.0.0.1:1".to_string();
    let said = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&said);
    let notice: Notice = Arc::new(move |_, w| s2.lock().expect("said").push(w));
    let arena = ArenaClient::new(&uri, Some(Secret::new("sk-test")), None).expect("client");
    let sync = ChatSync::new(arena, Arc::clone(&store), id, "/w".into(), None, "qwen".into(), notice);
    assert!(matches!(sync.push().await, Pushed::Retry(_)));
    assert!(matches!(sync.push().await, Pushed::Retry(_)));
    assert_eq!(said.lock().expect("said").len(), 1);
    assert_eq!(sync.pending(), 4);
    // A run's end does not wait for another try: the rest goes with the next run.
    let asked = std::time::Instant::now();
    assert!(!sync.flush(Duration::from_secs(5)).await);
    assert!(asked.elapsed() < Duration::from_secs(1), "{:?}", asked.elapsed());
}

#[tokio::test]
async fn a_check_of_an_arena_out_of_reach_is_said_as_a_failed_send_and_a_flush_does_not_wait() {
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    let said = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&said);
    let notice: Notice = Arc::new(move |_, w| s2.lock().expect("said").push(w));
    let arena = ArenaClient::new("http://127.0.0.1:1", Some(Secret::new("sk-test")), None).expect("client");
    let sync = ChatSync::new(arena, Arc::clone(&store), id, "/w".into(), None, "qwen".into(), notice);
    // Nothing is kept of a server out of reach: the file is neither read nor written.
    let caps = std::env::temp_dir().join(format!("ca-sync-{}-none", std::process::id())).join("caps.json");
    let asked = std::time::Instant::now();
    sync.start_checked(caps.clone());
    assert!(!sync.flush(Duration::from_secs(5)).await);
    assert!(asked.elapsed() < Duration::from_secs(4), "{:?}", asked.elapsed());
    assert_eq!(said.lock().expect("said").len(), 1, "said once");
    assert!(sync.pending() > 0, "kept for the next run");
    assert!(!caps.exists());
    // A turn begun meanwhile does not wait to make the chat.
    let taken = sync.begin_turn(None, "what files are here?").await;
    assert!(!taken.any() && sync.chat_id().is_none());
}

#[test]
fn the_webs_messages_come_back_as_the_model_reads_them() {
    let m = ca_arena::chats::SyncMessage {
        role: "assistant".into(),
        content: json!("checking"),
        tool_calls: Some(
            json!([{"id": "k1", "type": "function", "function": {"name": "web_search", "arguments": "{\"q\":\"x\"}"}}]),
        ),
        ..Default::default()
    };
    let back = from_arena(&m).expect("message");
    assert_eq!(back.tool_calls[0].name, "web_search");
    assert_eq!(back.tool_calls[0].arguments, "{\"q\":\"x\"}");
    assert!(from_arena(&ca_arena::chats::SyncMessage { role: "system".into(), ..Default::default() }).is_none());
}

/// A session Arena has whole: its four messages are `a{id}:0`…`a{id}:3` there.
async fn sent_session(server: &MockServer, store: &Arc<Mutex<Store>>) -> (String, Arc<ChatSync>) {
    let id = session(&store.lock().expect("store"));
    let (sync, _) = sync(server, store, &id);
    assert_eq!(sync.push().await, Pushed::Done);
    (id, sync)
}

fn read_answer(base: Option<String>, fork: bool, messages: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "id": "chat-1", "title": "t", "count": 9, "stamp": "web-1", "base": base, "fork": fork, "more": false,
        "summary": null, "messages": messages
    }))
}

#[tokio::test]
async fn what_the_web_added_comes_in_after_the_last_message_both_have() {
    let (server, _) = arena().await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let (id, sync) = sent_session(&server, &store).await;
    // Something of the session's that Arena does not have yet.
    store.lock().expect("store").append(&id, &Message::user("mine, not sent"), true).expect("u");
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats/chat-1"))
        .respond_with(read_answer(
            Some(format!("a{id}:3")),
            false,
            json!([{"role": "user", "content": "asked on the web", "id": "w1"},
                   {"role": "assistant", "content": "answered on the web", "id": "w2", "model": "qwen"}]),
        ))
        .mount(&server)
        .await;
    let taken = sync.take_in().await;
    assert_eq!(taken.added.len(), 2);
    assert!(taken.rebuilt, "the session's own message moved after the web's");
    assert_eq!(
        taken.said,
        vec!["From the web: asked on the web".to_string(), "Answered on the web:\nanswered on the web".to_string()]
    );
    let s = store.lock().expect("store");
    let all: Vec<String> =
        s.page(&id, 100, None).expect("page").messages.into_iter().map(|m| m.message.content).collect();
    assert_eq!(&all[4..], ["asked on the web", "answered on the web", "mine, not sent"]);
    assert_eq!(s.last_sent(&id).expect("last"), Some((5, "w2".into())));
    assert_eq!(s.unsent(&id, 10).expect("unsent").len(), 1);
    assert_eq!(s.chat_link(&id).expect("link").stamp.as_deref(), Some("web-1"));
}

#[tokio::test]
async fn when_the_web_went_another_way_the_session_follows_it() {
    let (server, _) = arena().await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let (id, sync) = sent_session(&server, &store).await;
    // The web wrote the first answer again: the branch on screen parts after the question.
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats/chat-1"))
        .respond_with(read_answer(
            Some(format!("a{id}:0")),
            true,
            json!([{"role": "assistant", "content": "another answer", "id": "w9"}]),
        ))
        .mount(&server)
        .await;
    let taken = sync.take_in().await;
    assert!(taken.rebuilt);
    let s = store.lock().expect("store");
    let all: Vec<String> =
        s.page(&id, 100, None).expect("page").messages.into_iter().map(|m| m.message.content).collect();
    assert_eq!(all, ["read the parser", "another answer"]);
    // Following the web is no branch of the session's own.
    assert!(!s.chat_link(&id).expect("link").branch);
    assert_eq!(s.last_sent(&id).expect("last"), Some((1, "w9".into())));
}

#[tokio::test]
async fn nothing_new_on_the_web_changes_nothing() {
    let (server, _) = arena().await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let (_id, sync) = sent_session(&server, &store).await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats/chat-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"unchanged": true, "stamp": "s"})))
        .mount(&server)
        .await;
    assert!(!sync.take_in().await.any());
}

/// How often the chat was read, and held.
async fn read_and_held(server: &MockServer) -> (usize, usize) {
    let reqs = server.received_requests().await.unwrap_or_default();
    let n = |m: &str, p: &str| reqs.iter().filter(|r| r.method.as_str() == m && r.url.path() == p).count();
    (n("GET", "/api/code-arena/chats/chat-1"), n("POST", "/api/code-arena/chats/chat-1/turn"))
}

#[tokio::test]
async fn an_arena_out_of_reach_a_moment_is_asked_again_at_a_later_turn_though_nothing_waits_to_go() {
    let (server, _) = arena().await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let (id, sync) = sent_session(&server, &store).await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats/chat-1"))
        .respond_with(read_answer(
            Some(format!("a{id}:3")),
            false,
            json!([{"role": "user", "content": "from the web", "id": "w4"}]),
        ))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/turn"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"until": "2026-11-26T10:00:00Z"})))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/api/code-arena/chats/chat-1/turn"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    // The start's check found Arena out of reach (as `start_checked` says it), and nothing waits to be sent, so no
    // send gets through to say Arena answers again.
    sync.failed_try("error sending request".into(), Some(Some(std::time::Instant::now())));
    assert!(sync.trouble().is_some());
    // A turn begun at once does not ask Arena.
    let taken = sync.begin_turn(None, "").await;
    assert!(!taken.any());
    assert_eq!(read_and_held(&server).await, (0, 0));
    sync.end_turn().await;
    // Arena answers again: a later turn takes in what the web added and holds the chat.
    tokio::time::sleep(UNREACHED_FOR + Duration::from_millis(100)).await;
    let taken = sync.begin_turn(None, "").await;
    assert_eq!(taken.added.iter().map(|m| m.content.as_str()).collect::<Vec<_>>(), ["from the web"]);
    assert_eq!(read_and_held(&server).await, (1, 1));
    assert!(!sync.out_of_reach());
    sync.end_turn().await;
}

#[tokio::test]
async fn an_arena_that_reads_and_holds_but_refuses_sends_is_read_and_held_at_each_turn_and_not_said_to_be_back() {
    let (server, _) = arena().await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    let (sync, said) = sync(&server, &store, &id);
    assert_eq!(sync.push().await, Pushed::Done);
    store.lock().expect("store").append(&id, &Message::user("mine, not sent"), true).expect("u");
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/messages"))
        .respond_with(ResponseTemplate::new(500).set_body_json(json!({"error": "Broken."})))
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats/chat-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"unchanged": true, "stamp": "s"})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/turn"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"until": "2026-11-26T10:00:00Z"})))
        .mount(&server)
        .await;
    // Arena answered the send with an error of its own: it is in reach, so a turn begun at once reads and holds the
    // chat, as each turn begun right after another refused send does.
    assert!(matches!(sync.push().await, Pushed::Retry(_)));
    assert!(!sync.out_of_reach());
    sync.begin_turn(None, "").await;
    assert_eq!(read_and_held(&server).await, (1, 1));
    assert!(matches!(sync.push().await, Pushed::Retry(_)));
    sync.begin_turn(None, "").await;
    assert_eq!(read_and_held(&server).await, (2, 2));
    assert!(matches!(sync.push().await, Pushed::Retry(_)));
    assert_eq!(said.lock().expect("said").len(), 1, "{:?}", said.lock().expect("said"));
    assert!(sync.trouble().is_some_and(|t| t.contains("500")), "{:?}", sync.trouble());
}

#[tokio::test]
async fn a_flush_just_after_a_failed_send_sends_when_arena_answers_again() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "chat-1", "created": true})))
        .mount(&server)
        .await;
    // Arena fails the first send, and takes the next.
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/messages"))
        .respond_with(ResponseTemplate::new(503).set_body_json(json!({"error": "Restarting."})))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/messages"))
        .respond_with(Takes(Arc::clone(&seen)))
        .mount(&server)
        .await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    let (sync, _) = sync(&server, &store, &id);
    sync.start();
    tokio::time::timeout(Duration::from_secs(5), async {
        while sync.trouble().is_none() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the first send failed");
    assert_eq!(sync.pending(), 4);
    // The background waits a second before it tries again; the flush has it tried now, and waits for that try.
    assert!(sync.flush(Duration::from_secs(10)).await);
    assert_eq!(sync.pending(), 0);
    assert_eq!(seen.lock().expect("seen").len(), 1);
}

#[tokio::test]
async fn a_turn_holds_the_chat_takes_the_webs_queue_and_lets_it_go() {
    let (server, _) = arena().await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let (_id, sync) = sent_session(&server, &store).await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats/chat-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"unchanged": true, "stamp": "s"})))
        .mount(&server)
        .await;
    // The web chat is answering at first: the turn waits for it.
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/turn"))
        .respond_with(
            ResponseTemplate::new(409).set_body_json(json!({"status": "answering", "error": "The chat is answering."})),
        )
        .up_to_n_times(2)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/turn"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"until": "2026-11-26T10:00:00Z"})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/queue/take"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"messages": [{"id": "q1", "content": "also the docs"}]})),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/queue/take"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"messages": []})))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/code-arena/chats/chat-1/draft"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/api/code-arena/chats/chat-1/turn"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    let inbox = Arc::new(Mutex::new(Vec::new()));
    sync.begin_turn(Some(inbox.clone()), "").await;
    // What the person queued on the web joins the turn.
    let got = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(t) = inbox.lock().expect("inbox").first().cloned() {
                return t;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the queued message came");
    assert_eq!(got, "also the docs");
    // The answer being written reaches the web while the turn holds the chat.
    sync.draft("half an ans", "");
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let reqs = server.received_requests().await.unwrap_or_default();
            if reqs.iter().any(|r| r.method.as_str() == "PUT" && r.url.path().ends_with("/draft")) {
                return;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the draft was sent");
    sync.end_turn().await;
    let reqs = server.received_requests().await.expect("requests");
    assert_eq!(reqs.iter().filter(|r| r.method.as_str() == "DELETE").count(), 1);
}

#[tokio::test]
async fn the_webs_news_is_heard_by_asking_when_there_is_no_stream() {
    let (server, _) = arena().await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let (id, sync) = sent_session(&server, &store).await;
    // No /watch here (404): the chat is asked with its stamp instead.
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats/chat-1"))
        .respond_with(read_answer(
            Some(format!("a{id}:3")),
            false,
            json!([{"role": "user", "content": "hi", "id": "w1"}]),
        ))
        .mount(&server)
        .await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    sync.listen(tx);
    tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.expect("news came").expect("open");
    assert!(!sync.streaming());
}

#[tokio::test]
async fn the_webs_news_comes_from_the_stream_for_this_chat_only() {
    let (server, _) = arena().await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let (_id, sync) = sent_session(&server, &store).await;
    let body = "data: {\"type\":\"watching\"}\n\ndata: {\"type\":\"chat\",\"id\":\"other\",\"what\":\"messages\"}\n\ndata: {\"type\":\"chat\",\"id\":\"chat-1\",\"what\":\"messages\"}\n\n";
    Mock::given(method("GET"))
        .and(path("/api/code-arena/watch"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(body, "text/event-stream"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    sync.listen(tx);
    tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.expect("news came").expect("open");
    // One change of this chat's, none for the other's.
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn news_that_comes_as_a_turn_ends_is_told_once_it_has_ended() {
    let (server, _) = arena().await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let (_id, sync) = sent_session(&server, &store).await;
    let one = "data: {\"type\":\"chat\",\"id\":\"chat-1\",\"what\":\"messages\"}\n\n";
    Mock::given(method("GET"))
        .and(path("/api/code-arena/watch"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(one.repeat(2), "text/event-stream"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    sync.holding.store(true, std::sync::atomic::Ordering::SeqCst);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    sync.listen(tx);
    assert!(tokio::time::timeout(Duration::from_millis(500), rx.recv()).await.is_err(), "not during the turn");
    sync.holding.store(false, std::sync::atomic::Ordering::SeqCst);
    tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.expect("news came").expect("open");
    assert!(rx.try_recv().is_err(), "told once");
}

/// Arena's append, answered only when the test says: a send still on its way.
struct Slow(Arc<tokio::sync::Notify>, Arc<Mutex<Vec<Value>>>);

impl Respond for Slow {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
        let ids: Vec<String> = body["messages"]
            .as_array()
            .map(|ms| ms.iter().map(|m| format!("a{}", m["ref"].as_str().unwrap_or_default())).collect())
            .unwrap_or_default();
        self.1.lock().expect("seen").push(body);
        self.0.notify_one();
        ResponseTemplate::new(200)
            .set_delay(Duration::from_millis(300))
            .set_body_json(json!({"ids": ids, "count": 0, "stamp": "s", "summarized": false}))
    }
}

#[tokio::test]
async fn the_web_is_taken_in_only_once_a_send_on_its_way_has_landed() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "chat-1", "created": true})))
        .mount(&server)
        .await;
    let arrived = Arc::new(tokio::sync::Notify::new());
    let seen = Arc::new(Mutex::new(Vec::new()));
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/messages"))
        .respond_with(Slow(arrived.clone(), seen.clone()))
        .mount(&server)
        .await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    // The web's read names the session's last message, which Arena has, though its answer is still on its way.
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats/chat-1"))
        .respond_with(read_answer(
            Some(format!("a{id}:3")),
            false,
            json!([{"role": "user", "content": "web", "id": "w1"}]),
        ))
        .mount(&server)
        .await;
    let (sync, _) = sync(&server, &store, &id);
    let pushing = {
        let s = Arc::clone(&sync);
        tokio::spawn(async move { s.push().await })
    };
    arrived.notified().await;
    let taken = sync.take_in().await;
    assert_eq!(pushing.await.expect("pushed"), Pushed::Done);
    assert_eq!(taken.added.len(), 1);
    assert!(!taken.rebuilt);
    let s = store.lock().expect("store");
    let all: Vec<(String, Option<String>)> = s
        .page(&id, 100, None)
        .expect("page")
        .messages
        .iter()
        .map(|m| (m.message.content.clone(), s.arena_id(&id, m.seq).expect("id")))
        .collect();
    assert_eq!(all[0], ("read the parser".to_string(), Some(format!("a{id}:0"))));
    assert_eq!(all[4], ("web".to_string(), Some("w1".to_string())));
    assert_eq!(all.len(), 5);
    assert_eq!(seen.lock().expect("seen").len(), 1, "nothing was sent twice");
}

#[tokio::test]
async fn a_read_whose_base_the_session_does_not_know_changes_nothing() {
    let (server, _) = arena().await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let (id, sync) = sent_session(&server, &store).await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats/chat-1"))
        .respond_with(read_answer(
            Some("not-here".into()),
            false,
            json!([{"role": "user", "content": "x", "id": "w1"}]),
        ))
        .mount(&server)
        .await;
    assert!(!sync.take_in().await.any());
    assert_eq!(store.lock().expect("store").summary(&id).expect("s").messages, 4);
}

#[tokio::test]
async fn the_plan_goes_whole_to_the_chats_plans_board() {
    let (server, _) = arena().await;
    Mock::given(method("PUT"))
        .and(path("/api/code-arena/chats/chat-1/plan"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"link": "/plans/p1"})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/api/code-arena/chats/chat-1/plan"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let (id, sync) = sent_session(&server, &store).await;
    let plan = json!({"title": "Fix it", "steps": [{"number": 1, "title": "test", "status": "todo"}]}).to_string();
    store.lock().expect("store").set_plan(&id, Some(&plan)).expect("plan");
    assert_eq!(sync.pending(), 1);
    assert_eq!(sync.push().await, Pushed::Done);
    assert_eq!(sync.pending(), 0);
    let reqs = server.received_requests().await.expect("requests");
    let put = reqs.iter().find(|r| r.method.as_str() == "PUT").expect("put");
    let body: Value = serde_json::from_slice(&put.body).expect("json");
    assert_eq!(body["title"], "Fix it");
    assert_eq!(body["place"], "/w");
    assert_eq!(body["steps"][0]["number"], 1);
    // Cleared: taken off the board.
    store.lock().expect("store").set_plan(&id, None).expect("cleared");
    assert_eq!(sync.push().await, Pushed::Done);
    assert_eq!(sync.pending(), 0);
}

/// Arena keeps what is sent, but its answer is lost on the way (502).
struct KeptButLost(Arc<Mutex<Vec<Value>>>);

impl Respond for KeptButLost {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
        self.0.lock().expect("kept").extend(body["messages"].as_array().cloned().unwrap_or_default());
        ResponseTemplate::new(502)
    }
}

#[tokio::test]
async fn messages_arena_kept_whose_answer_was_lost_are_known_by_their_ref_not_taken_in_twice() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "chat-1", "created": true})))
        .mount(&server)
        .await;
    let kept = Arc::new(Mutex::new(Vec::new()));
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/messages"))
        .respond_with(KeptButLost(kept.clone()))
        .mount(&server)
        .await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    let (sync, _) = sync(&server, &store, &id);
    assert!(matches!(sync.push().await, Pushed::Retry(_)));
    // The web's read gives them back, with Arena's ids and the session's refs, and one of the web's after them.
    let mut given: Vec<Value> = kept
        .lock()
        .expect("kept")
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let mut m = m.clone();
            m["id"] = json!(format!("k{i}"));
            m
        })
        .collect();
    given.push(json!({"role": "user", "content": "asked on the web", "id": "w9"}));
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats/chat-1"))
        .respond_with(read_answer(None, false, json!(given)))
        .mount(&server)
        .await;
    let taken = sync.take_in().await;
    assert_eq!(taken.added.len(), 1, "only the web's own: {:?}", taken.added);
    assert!(!taken.said.iter().any(|s| s.contains("read the parser")), "{:?}", taken.said);
    let s = store.lock().expect("store");
    let all: Vec<String> =
        s.page(&id, 100, None).expect("page").messages.into_iter().map(|m| m.message.content).collect();
    assert_eq!(all.len(), 5, "{all:?}");
    assert_eq!(all[4], "asked on the web");
    assert!(s.unsent(&id, 10).expect("unsent").is_empty(), "nothing is sent again");
    assert_eq!(s.arena_id(&id, 0).expect("id").as_deref(), Some("k0"));
}

#[tokio::test]
async fn a_first_turn_makes_the_chat_and_holds_it() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "chat-1", "created": true})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/turn"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"until": "x"})))
        .expect(1)
        .mount(&server)
        .await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = store.lock().expect("store").create("/w", "qwen", "ask").expect("create");
    let (sync, _) = sync(&server, &store, &id);
    // Nothing kept yet: the question is the turn's own, and the chat is named by it.
    sync.begin_turn(None, "what files are here?").await;
    let reqs = server.received_requests().await.expect("requests");
    let made: Value = serde_json::from_slice(&reqs[0].body).expect("json");
    assert_eq!(made["title"], "what files are here?");
    assert!(reqs.iter().any(|r| r.url.path().ends_with("/turn")), "the first turn holds the chat");
}

/// Where Arena keeps the rating of the session's answer at `seq` (each message's id there is `a` + its ref).
fn feedback(id: &str, seq: i64) -> String {
    format!("/api/code-arena/chats/chat-1/messages/a{id}:{seq}/feedback")
}

#[tokio::test]
async fn a_rating_given_while_the_chat_was_kept_here_goes_once_it_is_sent_again_and_only_once() {
    let (server, _) = arena().await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    let (sync, _) = sync(&server, &store, &id);
    sync.set_on(false);
    let down = json!({"up": false, "reason": "wrong"});
    store.lock().expect("store").set_rating(&id, 3, Some(&down)).expect("rate");
    Mock::given(method("PUT"))
        .and(path(feedback(&id, 3)))
        .and(wiremock::matchers::body_json(&down))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"up": false})))
        .expect(1)
        .mount(&server)
        .await;
    assert_eq!(sync.push().await, Pushed::Off);
    assert_eq!(sync.pending(), 0, "nothing waits while it is kept here");
    sync.set_on(true);
    // The answer goes first, then its rating; pushed again, nothing more is sent.
    assert_eq!(sync.push().await, Pushed::Done);
    assert_eq!(sync.pending(), 0);
    assert_eq!(sync.push().await, Pushed::Done);
}

#[tokio::test]
async fn a_rating_arena_could_not_take_now_is_sent_again_then_taken_back_there() {
    let (server, _) = arena().await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    let (sync, _) = sync(&server, &store, &id);
    assert_eq!(sync.push().await, Pushed::Done);
    let up = json!({"up": true});
    Mock::given(method("PUT"))
        .and(path(feedback(&id, 3)))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(feedback(&id, 3)))
        .and(wiremock::matchers::body_json(&up))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"up": true})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(feedback(&id, 3)))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    store.lock().expect("store").set_rating(&id, 3, Some(&up)).expect("rate");
    assert!(matches!(sync.push().await, Pushed::Retry(_)), "Arena out of reach: tried again later");
    assert_eq!(sync.pending(), 1, "the rating waits");
    waited(&sync);
    assert_eq!(sync.push().await, Pushed::Done);
    assert_eq!(sync.pending(), 0);
    store.lock().expect("store").set_rating(&id, 3, None).expect("take back");
    assert_eq!(sync.push().await, Pushed::Done);
    assert_eq!(sync.push().await, Pushed::Done, "taken back once");
}

/// Arena's feedback, taken while the person changes the rating: what was sent is what Arena has.
struct ChangedMeanwhile(Arc<Mutex<Store>>, String, Arc<Mutex<Vec<Value>>>);

impl Respond for ChangedMeanwhile {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
        let mut seen = self.2.lock().expect("seen");
        if seen.is_empty() {
            let s = self.0.lock().expect("store");
            s.set_rating(&self.1, 3, Some(&json!({"up": false, "reason": "incomplete"}))).expect("rate");
        }
        seen.push(body);
        ResponseTemplate::new(200).set_body_json(json!({}))
    }
}

#[tokio::test]
async fn a_rating_changed_while_it_was_sent_is_sent_again_as_it_is_now() {
    let (server, _) = arena().await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    let (sync, _) = sync(&server, &store, &id);
    assert_eq!(sync.push().await, Pushed::Done);
    let seen = Arc::new(Mutex::new(Vec::new()));
    Mock::given(method("PUT"))
        .and(path(feedback(&id, 3)))
        .respond_with(ChangedMeanwhile(Arc::clone(&store), id.clone(), Arc::clone(&seen)))
        .expect(2)
        .mount(&server)
        .await;
    store.lock().expect("store").set_rating(&id, 3, Some(&json!({"up": true}))).expect("rate");
    assert_eq!(sync.push().await, Pushed::Done);
    assert_eq!(sync.pending(), 1, "changed while it was on its way");
    assert_eq!(sync.push().await, Pushed::Done);
    assert_eq!(sync.push().await, Pushed::Done);
    let seen = seen.lock().expect("seen").clone();
    assert_eq!(seen, [json!({"up": true}), json!({"up": false, "reason": "incomplete"})]);
}

#[tokio::test]
async fn a_rating_taken_back_before_it_was_sent_is_not_sent_and_one_arena_refuses_is_not_tried_again() {
    let (server, _) = arena().await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    let (sync, said) = sync(&server, &store, &id);
    Mock::given(method("DELETE"))
        .and(path(feedback(&id, 3)))
        .respond_with(ResponseTemplate::new(204))
        .expect(0)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(feedback(&id, 3)))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({"status": "bad", "error": "No such reason."})))
        .expect(1)
        .mount(&server)
        .await;
    {
        let s = store.lock().expect("store");
        s.set_rating(&id, 3, Some(&json!({"up": true}))).expect("rate");
        s.set_rating(&id, 3, None).expect("take back");
    }
    assert_eq!(sync.push().await, Pushed::Done);
    store.lock().expect("store").set_rating(&id, 3, Some(&json!({"up": false}))).expect("rate");
    assert_eq!(sync.push().await, Pushed::Done);
    assert_eq!(sync.push().await, Pushed::Done);
    assert_eq!(sync.pending(), 0);
    assert!(said.lock().expect("said").iter().any(|w| w.contains("did not take the rating: No such reason.")));
}

/// Each refused rating's wait gone by, as if that time had passed.
fn waited(sync: &ChatSync) {
    for r in sync.state.lock().expect("state").rating_refused.values_mut() {
        r.at = r.at.checked_sub(r.due() - r.at).expect("the clock goes back that far");
    }
}

/// A push that waits on a refused rating: how long until it is sent again.
async fn waits(sync: &ChatSync) -> Duration {
    match sync.push().await {
        Pushed::Retry(after) => after,
        other => panic!("{other:?}: refused for now, it is tried again later"),
    }
}

#[tokio::test]
async fn a_rating_refused_while_the_account_may_not_or_arena_is_busy_is_sent_again_in_time_and_not_lost() {
    let (server, _) = arena().await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    let (sync, _) = sync(&server, &store, &id);
    assert_eq!(sync.push().await, Pushed::Done);
    let up = json!({"up": true});
    for status in [403, 409, 429, 503] {
        Mock::given(method("PUT"))
            .and(path(feedback(&id, 3)))
            .respond_with(ResponseTemplate::new(status).set_body_json(json!({"status": "no", "error": "Not now."})))
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;
    }
    Mock::given(method("PUT"))
        .and(path(feedback(&id, 3)))
        .and(wiremock::matchers::body_json(&up))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"up": true})))
        .expect(1)
        .mount(&server)
        .await;
    store.lock().expect("store").set_rating(&id, 3, Some(&up)).expect("rate");
    for wait in [1, 2, 4, 8] {
        assert!(waits(&sync).await > Duration::from_millis(wait * 1000 - 500), "a second, doubled at each refusal");
        // Pokes meanwhile (a busy turn's messages) send it no sooner, and use none of its tries.
        for _ in 0..10 {
            assert!(waits(&sync).await > Duration::ZERO);
        }
        assert_eq!(sync.pending(), 1, "the rating waits");
        waited(&sync);
    }
    assert_eq!(sync.push().await, Pushed::Done, "taken in the end");
    assert_eq!(sync.pending(), 0);
}

#[tokio::test]
async fn a_rating_arena_keeps_refusing_is_tried_a_few_times_said_once_and_holds_back_neither_the_chat_nor_others() {
    let (server, _) = arena().await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    {
        let s = store.lock().expect("store");
        s.append(&id, &Message::user("and the tests?"), true).expect("u");
        s.append(&id, &Message::assistant("They pass."), false).expect("answer");
    }
    let (sync, said) = sync(&server, &store, &id);
    assert_eq!(sync.push().await, Pushed::Done);
    Mock::given(method("PUT"))
        .and(path(feedback(&id, 3)))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({"status": "no", "error": "Not for you."})))
        .up_to_n_times(u64::from(RATING_TRIES))
        .expect(u64::from(RATING_TRIES))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(feedback(&id, 3)))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"up": true})))
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(feedback(&id, 5)))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"up": true})))
        .expect(1)
        .mount(&server)
        .await;
    {
        let s = store.lock().expect("store");
        s.set_rating(&id, 3, Some(&json!({"up": false}))).expect("rate");
        s.set_rating(&id, 5, Some(&json!({"up": true}))).expect("rate");
    }
    for _ in 1..RATING_TRIES {
        waits(&sync).await;
        assert!(sync.trouble().is_none(), "the chat is kept up all the same");
        waited(&sync);
    }
    assert_eq!(sync.pending(), 1, "the other answer's rating went meanwhile");
    assert_eq!(sync.push().await, Pushed::Done);
    assert_eq!(sync.pending(), 0, "left until it changes");
    // Later messages go as before, the refused rating not tried again and nothing said of the chat.
    store.lock().expect("store").append(&id, &Message::user("thanks"), true).expect("u");
    assert_eq!(sync.push().await, Pushed::Done);
    let said = said.lock().expect("said").clone();
    assert_eq!(said.iter().filter(|w| w.contains("did not take the rating: Not for you.")).count(), 1, "{said:?}");
    assert!(!said.iter().any(|w| w.contains("not kept up") || w.contains("reached again")), "{said:?}");
    // Changed and taken, then given again as it was refused: tried again, as Arena has another now.
    for up in [true, false] {
        store.lock().expect("store").set_rating(&id, 3, Some(&json!({"up": up}))).expect("rate");
        assert_eq!(sync.push().await, Pushed::Done);
    }
    assert_eq!(store.lock().expect("store").ratings_unsent(&id).expect("unsent"), [], "sent");
}

/// Arena's chats: each made is a new one (`chat-1`, then `chat-2`).
struct NewChats(std::sync::atomic::AtomicUsize);

impl Respond for NewChats {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        let n = self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        ResponseTemplate::new(200).set_body_json(json!({"id": format!("chat-{n}"), "created": true}))
    }
}

#[tokio::test]
async fn a_rating_arena_had_goes_again_to_the_chat_made_after_its_chat_was_deleted() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats"))
        .respond_with(NewChats(Default::default()))
        .expect(2)
        .mount(&server)
        .await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    // The first chat takes the session, then is deleted on the web; the second takes it again.
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/messages"))
        .respond_with(Takes(Arc::clone(&seen)))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/messages"))
        .respond_with(
            ResponseTemplate::new(404).set_body_json(json!({"status": "gone", "error": "That chat is not there."})),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-2/messages"))
        .respond_with(Takes(Arc::clone(&seen)))
        .mount(&server)
        .await;
    let up = json!({"up": true, "share": false});
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    for chat in ["chat-1", "chat-2"] {
        Mock::given(method("PUT"))
            .and(path(format!("/api/code-arena/chats/{chat}/messages/a{id}:3/feedback")))
            .and(wiremock::matchers::body_json(&up))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .named(chat)
            .mount(&server)
            .await;
    }
    let (sync, said) = sync(&server, &store, &id);
    store.lock().expect("store").set_rating(&id, 3, Some(&up)).expect("rate");
    assert_eq!(sync.push().await, Pushed::Done);
    assert_eq!(sync.pending(), 0, "the answer and its rating are in the first chat");
    store.lock().expect("store").append(&id, &Message::user("and the lexer?"), true).expect("user");
    assert_eq!(sync.push().await, Pushed::Off);
    assert!(said.lock().expect("said").iter().any(|w| w.contains("deleted")));
    // `/sync on`: a new chat, all of the session again, its rating with it.
    sync.set_on(true);
    assert_eq!(sync.push().await, Pushed::Done);
    assert_eq!(sync.pending(), 0);
}

#[tokio::test]
async fn where_it_stands_is_said_without_taking_what_waits() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    let (sync, _) = sync(&server, &store, &id);
    assert_eq!((sync.behind(), sync.trouble(), sync.kept_here()), (false, None, false));
    assert!(matches!(sync.push().await, Pushed::Retry(_)));
    assert!(sync.trouble().is_some(), "Arena out of reach is said until a send gets through");
    sync.set_on(false);
    assert!(sync.kept_here());
}

#[tokio::test]
async fn a_flush_does_not_wait_for_a_refused_rating_but_sends_the_rest() {
    let (server, _) = arena().await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    let (sync, _) = sync(&server, &store, &id);
    assert_eq!(sync.push().await, Pushed::Done);
    Mock::given(method("PUT"))
        .and(path(feedback(&id, 3)))
        .respond_with(ResponseTemplate::new(503).set_body_json(json!({"status": "no", "error": "Busy."})))
        .expect(1)
        .mount(&server)
        .await;
    store.lock().expect("store").set_rating(&id, 3, Some(&json!({"up": true}))).expect("rate");
    waits(&sync).await;
    assert!(sync.waits_only(), "only the refused rating waits");
    // Its time is well within the flush's: the flush ends at once all the same, the rating left for the next run.
    let at = tokio::time::Instant::now();
    assert!(!sync.flush(Duration::from_secs(5)).await);
    assert!(at.elapsed() < Duration::from_millis(200), "{:?}", at.elapsed());
    // A message to send is not held back by it: it goes, and the flush ends without waiting for the rating.
    store.lock().expect("store").append(&id, &Message::user("thanks"), true).expect("u");
    assert!(!sync.waits_only());
    let _run = sync.start();
    let at = tokio::time::Instant::now();
    assert!(!sync.flush(Duration::from_secs(5)).await);
    assert!(at.elapsed() < Duration::from_millis(500), "{:?}", at.elapsed());
    assert_eq!(sync.pending(), 1, "only the rating is left");
    assert!(store.lock().expect("store").unsent(&id, BATCH).expect("unsent").is_empty(), "the message went");
}

/// An Arena that makes chats and holds turns, each after its delay.
async fn slow_arena(make: Duration, hold: Duration) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"id": "chat-1", "created": true})).set_delay(make),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/turn"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})).set_delay(hold))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/api/code-arena/chats/chat-1/turn"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats/chat-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"unchanged": true, "stamp": "s"})))
        .mount(&server)
        .await;
    server
}

/// The holds and the lettings go Arena got, in order.
async fn holds(server: &MockServer) -> Vec<String> {
    let reqs = server.received_requests().await.unwrap_or_default();
    reqs.iter().filter(|r| r.url.path() == "/api/code-arena/chats/chat-1/turn").map(|r| r.method.to_string()).collect()
}

fn new_session(server: &MockServer) -> Arc<ChatSync> {
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = store.lock().expect("store").create("/w", "qwen", "ask").expect("create");
    sync(server, &store, &id).0
}

#[tokio::test]
async fn a_new_sessions_first_turn_does_not_wait_for_a_slow_arena_to_make_its_chat() {
    let server = slow_arena(Duration::from_secs(2), Duration::ZERO).await;
    let sync = new_session(&server);
    let began = std::time::Instant::now();
    sync.begin_turn(None, "hello").await;
    assert!(began.elapsed() < Duration::from_secs(1), "{:?}", began.elapsed());
    // The turn is over before the chat is made: it is not held after its end.
    sync.end_turn().await;
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    assert_eq!(sync.chat_id().as_deref(), Some("chat-1"));
    assert_eq!(holds(&server).await, Vec::<String>::new());
}

#[tokio::test]
async fn a_first_turn_that_goes_on_is_held_once_its_chat_is_made() {
    let server = slow_arena(Duration::from_millis(600), Duration::ZERO).await;
    let sync = new_session(&server);
    sync.begin_turn(None, "hello").await;
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    sync.end_turn().await;
    assert_eq!(holds(&server).await, ["POST", "DELETE"]);
}

#[tokio::test]
async fn a_turn_ended_while_its_hold_is_on_the_way_lets_the_chat_go_after_it() {
    let server = slow_arena(Duration::ZERO, Duration::from_millis(800)).await;
    let sync = new_session(&server);
    let began = std::time::Instant::now();
    sync.begin_turn(None, "hello").await;
    assert!(began.elapsed() < Duration::from_millis(700), "{:?}", began.elapsed());
    sync.end_turn().await;
    assert_eq!(holds(&server).await, ["POST", "DELETE"]);
}

#[tokio::test]
async fn a_chat_that_is_there_already_is_held_before_its_turn_starts() {
    let server = slow_arena(Duration::ZERO, Duration::from_millis(600)).await;
    let sync = new_session(&server);
    sync.begin_turn(None, "hello").await;
    sync.end_turn().await;
    let began = std::time::Instant::now();
    sync.begin_turn(None, "again").await;
    assert!(began.elapsed() >= Duration::from_millis(600), "{:?}", began.elapsed());
    sync.end_turn().await;
}

#[tokio::test]
async fn an_arena_another_part_found_silent_is_not_waited_for_again() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats/chat-1"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(20)))
        .mount(&server)
        .await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    store.lock().expect("store").link_chat(&id, "chat-1").expect("link");
    let (sync, _) = sync(&server, &store, &id);
    // Found out while the turn's start waits: its wait ends with that one.
    let began = std::time::Instant::now();
    let other = sync.arena().clone();
    let found = async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        other.within(Duration::from_millis(1), std::future::pending::<()>()).await;
    };
    tokio::join!(sync.begin_turn(None, ""), found);
    assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
    // And a later start does not ask it at all.
    let asked = server.received_requests().await.unwrap_or_default().len();
    sync.begin_turn(None, "").await;
    assert_eq!(server.received_requests().await.unwrap_or_default().len(), asked);
    // Answered again: a later test may be given this address.
    server.reset().await;
    let _ = sync.arena().config().await;
}

#[tokio::test]
async fn a_hold_that_lands_after_its_turn_stopped_waiting_leaves_a_later_turns_hold_alone() {
    let server = MockServer::start().await;
    // The first hold is slow (longer than its turn's end waits for it); the next ones answer at once.
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/turn"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})).set_delay(Duration::from_secs(4)))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "chat-1", "created": true})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/turn"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/chats/chat-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"unchanged": true, "stamp": "s"})))
        .mount(&server)
        .await;
    let sync = new_session(&server);
    sync.begin_turn(None, "hello").await;
    sync.end_turn().await;
    sync.begin_turn(None, "again").await;
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    assert_eq!(holds(&server).await, ["POST", "POST"], "the running turn keeps its hold");
    sync.end_turn().await;
    assert_eq!(holds(&server).await, ["POST", "POST", "DELETE"]);
}

#[tokio::test]
async fn a_hold_that_lands_after_its_turn_was_ended_twice_is_still_let_go() {
    let server = slow_arena(Duration::ZERO, Duration::from_secs(5)).await;
    let sync = new_session(&server);
    sync.begin_turn(None, "hello").await;
    // As a chat that is left does: the turn's end, then another on the way out.
    sync.end_turn().await;
    sync.end_turn().await;
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert_eq!(holds(&server).await, ["POST", "DELETE"]);
}

#[tokio::test]
async fn a_session_to_share_is_sent_whole_and_its_page_is_said() {
    let (server, seen) = arena().await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    let (sync, _) = sync(&server, &store, &id);
    let sending = sync.start();
    let got = sync.share(Duration::from_secs(20)).await;
    assert_eq!(got, Share::At { address: format!("{}/chat/chat-1", server.uri()), lacking: 0, why: None });
    assert_eq!(seen.lock().expect("seen").len(), 1, "what Arena lacked went once");
    sending.abort();
    // Kept here only: nothing is sent, and no page is named though there is one.
    sync.set_on(false);
    assert_eq!(sync.share(Duration::from_secs(20)).await, Share::KeptHere);
}

#[tokio::test]
async fn a_session_with_no_chat_says_why_there_is_none_to_share() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(503).set_body_json(json!({"error": "not now"})))
        .mount(&server)
        .await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let empty = store.lock().expect("store").create("/w", "qwen", "ask").expect("create");
    let (nothing, _) = sync(&server, &store, &empty);
    assert!(
        matches!(nothing.share(Duration::from_secs(5)).await, Share::NoChat(why) if why.contains("nothing has been said"))
    );
    let id = session(&store.lock().expect("store"));
    let (sync, _) = sync(&server, &store, &id);
    sync.hold_while(Some(Arc::new(|_: &str| Some("Pick a project.".to_string()))));
    assert_eq!(sync.share(Duration::from_secs(5)).await, Share::NoChat("Pick a project.".into()));
    sync.hold_while(None);
    let sending = sync.start();
    assert!(matches!(sync.share(Duration::from_secs(5)).await, Share::NoChat(_)));
    sending.abort();
}

/// A chat of a session on a model of the person's own provider (`anthropic:claude-...`) is made and sent like any other:
/// where the list of chats on this machine shows it, Arena's shows it too, and it does not wait for the model to be one
/// of Arena's.
#[tokio::test]
async fn a_chat_on_a_providers_model_is_made_and_sent_like_any_other() {
    let (server, seen) = arena().await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = store.lock().expect("store").create("/w", "anthropic:claude-sonnet-5-6", "ask").expect("create");
    {
        let s = store.lock().expect("store");
        s.append(&id, &Message::user("read the parser"), true).expect("u");
        s.append(&id, &Message::assistant("It parses."), false).expect("a");
    }
    let said = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&said);
    let notice: Notice = Arc::new(move |_, w| s2.lock().expect("said").push(w));
    let arena = ArenaClient::new(&server.uri(), Some(Secret::new("sk-test")), None).expect("client");
    let sync = ChatSync::new(
        arena,
        Arc::clone(&store),
        id.clone(),
        "/w".into(),
        None,
        "anthropic:claude-sonnet-5-6".into(),
        notice,
    );
    assert_eq!(sync.push().await, Pushed::Done);
    assert_eq!(store.lock().expect("store").chat_link(&id).expect("link").chat.as_deref(), Some("chat-1"));
    let seen = seen.lock().expect("seen");
    assert_eq!(seen[0]["messages"].as_array().map(Vec::len), Some(2));
    assert_eq!(seen[0]["messages"][1]["model"], json!("anthropic:claude-sonnet-5-6"));
    assert!(said.lock().expect("said").is_empty(), "{:?}", said.lock().expect("said"));
}

/// A chat is its account's alone: one made with another account's key is "not found" to this key, and the session says
/// whose it is instead of that it was deleted.
#[tokio::test]
async fn a_chat_of_another_account_is_said_to_be_theirs_and_not_deleted() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/me"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"userName": "admin"})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats/chat-1/messages"))
        .respond_with(
            ResponseTemplate::new(404).set_body_json(json!({"status": "gone", "error": "not yours or deleted"})),
        )
        .mount(&server)
        .await;
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    {
        let s = store.lock().expect("store");
        s.link_chat(&id, "chat-1").expect("link");
        s.set_chat_account(&id, "test").expect("account");
    }
    let (sync, said) = sync(&server, &store, &id);
    assert_eq!(sync.push().await, Pushed::Off);
    let said = said.lock().expect("said")[0].clone();
    assert!(said.contains("`test`") && said.contains("`admin`") && !said.contains("deleted in Arena"), "{said}");
    // A chat made here is marked with the account that made it.
    let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
    let id = session(&store.lock().expect("store"));
    let (server, _) = arena().await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/me"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"userName": "admin"})))
        .mount(&server)
        .await;
    let (sync, _) = self::sync(&server, &store, &id);
    assert_eq!(sync.push().await, Pushed::Done);
    assert_eq!(store.lock().expect("store").chat_account(&id).expect("account").as_deref(), Some("admin"));
}
