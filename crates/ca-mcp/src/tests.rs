//! The HTTP client against fake servers in this process (wiremock): no network.

use std::sync::Mutex;

use super::*;
use tokio::sync::mpsc;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn body(r: &Request) -> Value {
    serde_json::from_slice(&r.body).unwrap_or(Value::Null)
}

fn header(r: &Request, name: &str) -> Option<String> {
    r.headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_string)
}

fn sse(events: &[Value]) -> ResponseTemplate {
    let text: String = events.iter().map(|v| format!("event: message\ndata: {v}\n\n")).collect();
    ResponseTemplate::new(200).set_body_raw(text, "text/event-stream")
}

fn answer(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn init_result(version: &str) -> Value {
    json!({"protocolVersion": version, "capabilities": {"tools": {}}, "serverInfo": {"name": "arena"}, "instructions": "Use web_search for news."})
}

/// Waits for what a fake server tells the test it saw (no sleeps: it says when it has).
async fn heard(rx: &mut mpsc::UnboundedReceiver<Value>) -> Value {
    tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.expect("in time").expect("a message")
}

/// A server that answers each request with its own id, as a real one does.
struct Server;

impl wiremock::Respond for Server {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let body = body(r);
        let id = body.get("id").cloned().unwrap_or(Value::Null);
        let with_session = header(r, "mcp-session-id").as_deref() == Some("s1");
        let version = header(r, "mcp-protocol-version");
        match body["method"].as_str() {
            // The version header comes only after the version is agreed.
            Some("initialize")
                if version.is_none() && body.pointer("/params/protocolVersion") == Some(&json!(LATEST)) =>
            {
                ResponseTemplate::new(200)
                    .insert_header("mcp-session-id", "s1")
                    .set_body_json(answer(&id, init_result("2025-06-18")))
            }
            _ if !with_session || version.as_deref() != Some("2025-06-18") => ResponseTemplate::new(400),
            Some("notifications/initialized") => ResponseTemplate::new(202),
            Some("tools/list") if body["params"].get("cursor").is_none() => sse(&[answer(
                &id,
                json!({"tools": [
                {"name": "web_search", "annotations": {"readOnlyHint": true}, "_meta": {"arena/timeoutSeconds": 900, "arena/tool": "web"}}
            ], "nextCursor": "p2"}),
            )]),
            Some("tools/list") => ResponseTemplate::new(200)
                .set_body_json(answer(&id, json!({"tools": [{"name": "make_image", "description": "Pictures"}]}))),
            Some("tools/call") => {
                let token = body.pointer("/params/_meta/progressToken").cloned();
                let progress = json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {"progressToken": token, "progress": 1, "total": 2, "message": "half way"}});
                let result = answer(
                    &id,
                    json!({"content": [
                        {"type": "text", "text": "found 3 pages"},
                        {"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo="}
                    ]}),
                );
                ResponseTemplate::new(200)
                    .set_body_string(format!("data: {progress}\n\ndata: {result}\n\n"))
                    .insert_header("content-type", "text/event-stream")
            }
            _ => ResponseTemplate::new(400),
        }
    }
}

#[tokio::test]
async fn live_headers_go_with_each_request_as_they_are_then() {
    let server = MockServer::start().await;
    Mock::given(method("POST")).respond_with(Server).mount(&server).await;
    let scope = Arc::new(Mutex::new(Some("shop".to_string())));
    let now = Arc::clone(&scope);
    let live: LiveHeaders = Arc::new(move || {
        now.lock().expect("scope").clone().map(|v| vec![("Core-Intel-Scope".to_string(), v)]).unwrap_or_default()
    });
    let mut m = Client::http_live(&server.uri(), Some(Secret::new("sk")), vec![], Some(live), None).expect("client");
    m.initialize().await.expect("init");
    *scope.lock().expect("scope") = None;
    m.list_tools().await.expect("tools");
    *scope.lock().expect("scope") = Some("v4".to_string());
    m.call_tool("web_search", json!({"q": "x"}), DEADLINE, &mut |_| {}).await.expect("call");
    let sent: Vec<(String, Option<String>)> = server
        .received_requests()
        .await
        .expect("requests")
        .iter()
        .map(|r| {
            let body: Value = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
            (body["method"].as_str().unwrap_or_default().to_string(), header(r, "core-intel-scope"))
        })
        .collect();
    let of = |name: &str| sent.iter().filter(|(m, _)| m == name).map(|(_, s)| s.clone()).collect::<Vec<_>>();
    assert_eq!(of("initialize"), vec![Some("shop".to_string())]);
    assert_eq!(of("tools/list"), vec![None, None]);
    assert_eq!(of("tools/call"), vec![Some("v4".to_string())]);
}

#[tokio::test]
async fn initialize_list_and_call_with_progress_and_a_picture() {
    let server = MockServer::start().await;
    Mock::given(method("POST")).respond_with(Server).mount(&server).await;
    let mut m = Client::new(&server.uri(), Some(Secret::new("sk")), None).expect("client");
    m.initialize().await.expect("init");
    assert_eq!(m.server_name.as_deref(), Some("arena"));
    assert_eq!(m.instructions.as_deref(), Some("Use web_search for news."));
    assert_eq!(m.protocol.as_deref(), Some("2025-06-18"));
    let tools = m.list_tools().await.expect("tools");
    assert_eq!(tools.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), vec!["web_search", "make_image"]);
    assert!(tools[0].read_only && !tools[1].read_only);
    assert_eq!(tools[0].timeout, Some(Duration::from_secs(900)));
    assert_eq!(tools[0].arena_tool.as_deref(), Some("web"));
    let mut said = Vec::new();
    let r = m.call_tool("web_search", json!({"q": "x"}), DEADLINE, &mut |p| said.push(p.clone())).await.expect("call");
    assert_eq!(said, vec![Report { progress: 1.0, total: Some(2.0), message: "half way".into() }]);
    assert_eq!(r.text, "found 3 pages");
    assert_eq!(r.media.len(), 1);
    assert_eq!(r.media[0].mime, "image/png");
    assert_eq!(&r.media[0].bytes[..4], &[0x89, b'P', b'N', b'G']);
}

#[tokio::test]
async fn no_endpoint_and_refusals_are_said() {
    let server = MockServer::start().await;
    Mock::given(method("POST")).respond_with(ResponseTemplate::new(404)).mount(&server).await;
    let mut m = Client::new(&server.uri(), None, None).expect("client");
    assert!(matches!(m.initialize().await, Err(McpError::NotThere { .. })));
}

/// A server that answers `initialize` as it is given, and says what came to it.
struct Script {
    init: Box<dyn Fn(&Value) -> ResponseTemplate + Send + Sync>,
    seen: mpsc::UnboundedSender<Value>,
}

impl wiremock::Respond for Script {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let b = body(r);
        let _ = self.seen.send(json!({"http": r.method.as_str(), "body": b, "session": header(r, "mcp-session-id"), "version": header(r, "mcp-protocol-version")}));
        match b["method"].as_str() {
            Some("initialize") => (self.init)(&b),
            _ => ResponseTemplate::new(202),
        }
    }
}

async fn scripted(
    init: impl Fn(&Value) -> ResponseTemplate + Send + Sync + 'static,
) -> (MockServer, mpsc::UnboundedReceiver<Value>) {
    let server = MockServer::start().await;
    let (seen, rx) = mpsc::unbounded_channel();
    Mock::given(wiremock::matchers::any()).respond_with(Script { init: Box::new(init), seen }).mount(&server).await;
    (server, rx)
}

#[tokio::test]
async fn a_version_not_spoken_is_refused_and_its_session_ended() {
    let (server, mut seen) = scripted(|b| {
        ResponseTemplate::new(200)
            .insert_header("mcp-session-id", "s9")
            .set_body_json(answer(&b["id"], init_result("2099-01-01")))
    })
    .await;
    let mut m = Client::new(&server.uri(), None, None).expect("client");
    let e = m.initialize().await.expect_err("refused");
    assert!(matches!(&e, McpError::Version { theirs, .. } if theirs == "2099-01-01"), "{e}");
    assert!(e.to_string().contains("Code Arena speaks 2025-11-25, 2025-06-18"), "{e}");
    assert_eq!(heard(&mut seen).await["body"]["method"], "initialize");
    let delete = heard(&mut seen).await;
    assert_eq!((delete["http"].as_str(), delete["session"].as_str()), (Some("DELETE"), Some("s9")));
}

#[tokio::test]
async fn a_server_that_speaks_only_newer_versions_is_refused_with_them_named() {
    // A stateless (2026) server refuses a handshake with 400 and the versions it speaks.
    let (server, _seen) = scripted(|b| {
        ResponseTemplate::new(400).set_body_json(json!({"jsonrpc": "2.0", "id": b["id"], "error": {"code": -32022, "message": "Unsupported protocol version", "data": {"supported": ["2026-07-28"], "requested": LATEST}}}))
    })
    .await;
    let mut m = Client::new(&server.uri(), None, None).expect("client");
    let e = m.initialize().await.expect_err("refused");
    assert!(matches!(&e, McpError::Version { theirs, .. } if theirs == "2026-07-28"), "{e}");
}

#[tokio::test]
async fn a_server_that_names_an_older_version_it_speaks_is_asked_for_it() {
    let (server, mut seen) = scripted(|b| match b.pointer("/params/protocolVersion").and_then(Value::as_str) {
        Some("2025-06-18") => ResponseTemplate::new(200).set_body_json(answer(&b["id"], init_result("2025-06-18"))),
        _ => ResponseTemplate::new(200).set_body_json(json!({"jsonrpc": "2.0", "id": b["id"], "error": {"code": -32602, "message": "Unsupported protocol version", "data": {"supported": ["2024-01-01", "2025-06-18"]}}})),
    })
    .await;
    let mut m = Client::new(&server.uri(), None, None).expect("client");
    m.initialize().await.expect("init");
    assert_eq!(m.protocol.as_deref(), Some("2025-06-18"));
    assert_eq!(heard(&mut seen).await["body"]["params"]["protocolVersion"], LATEST);
    assert_eq!(heard(&mut seen).await["body"]["params"]["protocolVersion"], "2025-06-18");
    let initialized = heard(&mut seen).await;
    assert_eq!(initialized["body"]["method"], "notifications/initialized");
    assert_eq!(initialized["version"], "2025-06-18");
}

#[tokio::test]
async fn a_server_that_does_not_say_its_version_is_taken_and_sent_none() {
    let (server, mut seen) = scripted(|b| {
        ResponseTemplate::new(200).set_body_json(answer(&b["id"], json!({"serverInfo": {"name": "old"}})))
    })
    .await;
    let mut m = Client::new(&server.uri(), None, None).expect("client");
    m.initialize().await.expect("init");
    assert_eq!(m.protocol, None);
    heard(&mut seen).await;
    assert_eq!(heard(&mut seen).await["version"], Value::Null);
}

/// A server whose session ends after the first call: the call after it must begin a new one.
struct Sessions {
    inits: Mutex<u32>,
    ended: Mutex<bool>,
    seen: mpsc::UnboundedSender<Value>,
}

impl wiremock::Respond for Sessions {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let b = body(r);
        let session = header(r, "mcp-session-id");
        let _ = self.seen.send(json!({"http": r.method.as_str(), "method": b["method"], "session": session}));
        let Ok(mut inits) = self.inits.lock() else { return ResponseTemplate::new(500) };
        match b["method"].as_str() {
            Some("initialize") => {
                *inits += 1;
                ResponseTemplate::new(200)
                    .insert_header("mcp-session-id", format!("s{inits}"))
                    .set_body_json(answer(&b["id"], init_result(LATEST)))
            }
            Some("tools/call") if session.as_deref() == Some("s1") => {
                let Ok(mut ended) = self.ended.lock() else { return ResponseTemplate::new(500) };
                if *ended {
                    return ResponseTemplate::new(404);
                }
                *ended = true;
                ResponseTemplate::new(200)
                    .set_body_json(answer(&b["id"], json!({"content": [{"type": "text", "text": "one"}]})))
            }
            Some("tools/call") if session.as_deref() == Some("s2") => ResponseTemplate::new(200)
                .set_body_json(answer(&b["id"], json!({"content": [{"type": "text", "text": "two"}]}))),
            _ if r.method.as_str() == "DELETE" => ResponseTemplate::new(200),
            _ => ResponseTemplate::new(202),
        }
    }
}

#[tokio::test]
async fn an_ended_session_is_begun_again_once_and_the_call_sent_again_then_ended_at_close() {
    let server = MockServer::start().await;
    let (seen, mut rx) = mpsc::unbounded_channel();
    Mock::given(wiremock::matchers::any())
        .respond_with(Sessions { inits: Mutex::new(0), ended: Mutex::new(false), seen })
        .mount(&server)
        .await;
    let mut m = Client::new(&server.uri(), None, None).expect("client");
    m.initialize().await.expect("init");
    assert_eq!(m.call_tool("t", json!({}), DEADLINE, &mut |_| {}).await.expect("first").text, "one");
    assert_eq!(m.call_tool("t", json!({}), DEADLINE, &mut |_| {}).await.expect("again").text, "two");
    m.close().await;
    let got: Vec<(String, String, String)> = std::iter::from_fn(|| rx.try_recv().ok())
        .map(|v| {
            let s = |k: &str| v[k].as_str().unwrap_or("-").to_string();
            (s("http"), s("method"), s("session"))
        })
        .collect();
    let want: Vec<(String, String, String)> = [
        ("POST", "initialize", "-"),
        ("POST", "notifications/initialized", "s1"),
        ("POST", "tools/call", "s1"),
        ("POST", "tools/call", "s1"),
        // The new session is begun without the old one's id.
        ("POST", "initialize", "-"),
        ("POST", "notifications/initialized", "s2"),
        ("POST", "tools/call", "s2"),
        ("DELETE", "-", "s2"),
    ]
    .iter()
    .map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
    .collect();
    assert_eq!(got, want);
}

/// How a test answers a call.
type Answer = dyn Fn(&Request, &Value) -> ResponseTemplate + Send + Sync;

/// A server that answers its calls as a test says, after `initialize`.
struct Calls {
    call: Box<Answer>,
    seen: mpsc::UnboundedSender<Value>,
}

impl wiremock::Respond for Calls {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let b = body(r);
        let _ = self.seen.send(json!({"http": r.method.as_str(), "body": b, "last_event": header(r, "last-event-id")}));
        match b["method"].as_str() {
            Some("initialize") => ResponseTemplate::new(200).set_body_json(answer(&b["id"], init_result(LATEST))),
            Some("notifications/initialized") => ResponseTemplate::new(202),
            _ => (self.call)(r, &b),
        }
    }
}

async fn calls(
    call: impl Fn(&Request, &Value) -> ResponseTemplate + Send + Sync + 'static,
) -> (Client, MockServer, mpsc::UnboundedReceiver<Value>) {
    let server = MockServer::start().await;
    let (seen, mut rx) = mpsc::unbounded_channel();
    Mock::given(wiremock::matchers::any()).respond_with(Calls { call: Box::new(call), seen }).mount(&server).await;
    let mut m = Client::new(&server.uri(), None, None).expect("client");
    m.initialize().await.expect("init");
    heard(&mut rx).await;
    heard(&mut rx).await;
    (m, server, rx)
}

#[tokio::test]
async fn a_servers_own_requests_on_a_stream_are_answered() {
    let (mut m, _server, mut seen) = calls(|r, b| match b["method"].as_str() {
        Some("tools/call") => sse(&[
            json!({"jsonrpc": "2.0", "id": "srv-1", "method": "ping"}),
            json!({"jsonrpc": "2.0", "id": 7, "method": "sampling/createMessage", "params": {}}),
            json!({"jsonrpc": "2.0", "method": "notifications/message", "params": {"level": "info", "data": "a log"}}),
            answer(&b["id"], json!({"content": [{"type": "text", "text": "done"}]})),
        ]),
        _ if r.method.as_str() == "POST" => ResponseTemplate::new(202),
        _ => ResponseTemplate::new(405),
    })
    .await;
    assert_eq!(m.call_tool("t", json!({}), DEADLINE, &mut |_| {}).await.expect("call").text, "done");
    let mut replies = Vec::new();
    while replies.len() < 2 {
        let v = heard(&mut seen).await;
        if v["body"].get("method").is_none() {
            replies.push(v["body"].clone());
        }
    }
    let of = |id: Value| replies.iter().find(|r| r["id"] == id).cloned();
    assert_eq!(
        of(json!(7)),
        Some(
            json!({"jsonrpc": "2.0", "id": 7, "error": {"code": -32601, "message": "Method not found: sampling/createMessage"}})
        )
    );
    assert_eq!(of(json!("srv-1")), Some(json!({"jsonrpc": "2.0", "id": "srv-1", "result": {}})));
}

#[tokio::test]
async fn an_error_keeps_its_code_and_data_and_a_refusals_body_is_read() {
    let (mut m, _server, _seen) = calls(|_, b| match b["params"]["name"].as_str() {
        Some("rpc") => ResponseTemplate::new(200).set_body_json(json!({"jsonrpc": "2.0", "id": b["id"], "error": {"code": -32602, "message": "Unknown tool", "data": {"tool": "rpc"}}})),
        Some("bad") => ResponseTemplate::new(400).set_body_json(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32600, "message": "Bad request: no session"}})),
        _ => ResponseTemplate::new(429).insert_header("retry-after", "30").set_body_string("Too many\n requests"),
    })
    .await;
    let e = m.call_tool("rpc", json!({}), DEADLINE, &mut |_| {}).await.expect_err("error");
    let McpError::Rpc { error, .. } = &e else { panic!("{e}") };
    assert_eq!((error.code, error.data.clone()), (-32602, Some(json!({"tool": "rpc"}))));
    assert!(e.to_string().ends_with(r#"Unknown tool (error -32602); data: {"tool":"rpc"}"#), "{e}");
    let e = m.call_tool("bad", json!({}), DEADLINE, &mut |_| {}).await.expect_err("error");
    assert!(matches!(&e, McpError::Rpc { error, .. } if error.code == -32600), "{e}");
    let e = m.call_tool("busy", json!({}), DEADLINE, &mut |_| {}).await.expect_err("error");
    assert!(e.to_string().ends_with("answered 429: Too many requests (try again after 30 s)"), "{e}");
}

#[tokio::test]
async fn a_stream_closed_before_its_answer_is_resumed_from_its_last_event() {
    let (mut m, _server, mut seen) = calls(|r, b| match (r.method.as_str(), b["method"].as_str()) {
        // The server primes the stream, says how long to wait, and closes it.
        ("POST", Some("tools/call")) => {
            ResponseTemplate::new(200).set_body_raw("id: e1\nretry: 10\ndata:\n\n", "text/event-stream")
        }
        ("GET", _) => sse(&[answer(&json!(2), json!({"content": [{"type": "text", "text": "resumed"}]}))]),
        _ => ResponseTemplate::new(202),
    })
    .await;
    assert_eq!(m.call_tool("t", json!({}), DEADLINE, &mut |_| {}).await.expect("call").text, "resumed");
    assert_eq!(heard(&mut seen).await["body"]["method"], "tools/call");
    let get = heard(&mut seen).await;
    assert_eq!((get["http"].as_str(), get["last_event"].as_str()), (Some("GET"), Some("e1")));
}

#[tokio::test]
async fn a_batch_answer_is_read() {
    let (mut m, _server, _seen) = calls(|_, b| {
        ResponseTemplate::new(200).set_body_json(json!([
            {"jsonrpc": "2.0", "method": "notifications/progress", "params": {"progressToken": b["params"]["_meta"]["progressToken"], "progress": 5}},
            answer(&b["id"], json!({"content": [{"type": "text", "text": "batched"}]}))
        ]))
    })
    .await;
    let mut said = vec![];
    let r = m.call_tool("t", json!({}), DEADLINE, &mut |p| said.push(p.text())).await.expect("call");
    assert_eq!((r.text.as_str(), said), ("batched", vec!["5".to_string()]));
}

#[tokio::test]
async fn a_call_dropped_before_its_answer_is_told_to_the_server() {
    let (mut m, _server, mut seen) = calls(|_, b| match b["method"].as_str() {
        Some("tools/call") => ResponseTemplate::new(200)
            .set_body_json(answer(&b["id"], json!({"content": []})))
            .set_delay(Duration::from_secs(30)),
        _ => ResponseTemplate::new(202),
    })
    .await;
    let mut quiet = |_: &Report| {};
    {
        let call = m.call_tool("slow", json!({}), DEADLINE, &mut quiet);
        tokio::select! {
            _ = call => panic!("it should still run"),
            v = heard(&mut seen) => assert_eq!(v["body"]["method"], "tools/call"),
        }
    }
    let told = heard(&mut seen).await;
    assert_eq!(told["body"]["method"], "notifications/cancelled");
    assert_eq!(told["body"]["params"]["requestId"], 2);
}

#[tokio::test]
async fn a_server_that_tells_of_tool_changes_is_listened_to() {
    let server = MockServer::start().await;
    let (seen, mut rx) = mpsc::unbounded_channel();
    let call = |r: &Request, _: &Value| match r.method.as_str() {
        "GET" => ResponseTemplate::new(200).set_body_raw(
            format!(
                "retry: 60000\ndata: {}\n\ndata: {}\n\n",
                json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"}),
                json!({"jsonrpc": "2.0", "id": 41, "method": "ping"})
            ),
            "text/event-stream",
        ),
        _ => ResponseTemplate::new(202),
    };
    struct Listening(Calls);
    impl wiremock::Respond for Listening {
        fn respond(&self, r: &Request) -> ResponseTemplate {
            let b = body(r);
            if b["method"] == "initialize" {
                let _ = self.0.seen.send(json!({"http": "POST", "body": b}));
                return ResponseTemplate::new(200).set_body_json(answer(
                    &b["id"],
                    json!({"protocolVersion": LATEST, "capabilities": {"tools": {"listChanged": true}}}),
                ));
            }
            self.0.respond(r)
        }
    }
    Mock::given(wiremock::matchers::any())
        .respond_with(Listening(Calls { call: Box::new(call), seen }))
        .mount(&server)
        .await;
    let mut m = Client::new(&server.uri(), None, None).expect("client");
    let changed = Arc::new(Notify::new());
    m.on_tools_changed(changed.clone());
    m.initialize().await.expect("init");
    assert!(m.tells_tool_changes());
    tokio::time::timeout(Duration::from_secs(10), changed.notified()).await.expect("told");
    loop {
        let v = heard(&mut rx).await;
        if v["body"]["id"] == 41 {
            assert_eq!(v["body"], json!({"jsonrpc": "2.0", "id": 41, "result": {}}));
            break;
        }
    }
}

/// A server whose session ends while a call's stream is being resumed: the call must not run twice.
struct LostOnResume {
    inits: Mutex<u32>,
    seen: mpsc::UnboundedSender<Value>,
}

impl wiremock::Respond for LostOnResume {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let b = body(r);
        let _ = self
            .seen
            .send(json!({"http": r.method.as_str(), "method": b["method"], "session": header(r, "mcp-session-id")}));
        match (r.method.as_str(), b["method"].as_str()) {
            ("POST", Some("initialize")) => {
                let Ok(mut inits) = self.inits.lock() else { return ResponseTemplate::new(500) };
                *inits += 1;
                ResponseTemplate::new(200)
                    .insert_header("mcp-session-id", format!("s{inits}"))
                    .set_body_json(answer(&b["id"], init_result(LATEST)))
            }
            ("POST", Some("tools/call")) => {
                ResponseTemplate::new(200).set_body_raw("id: e1\nretry: 10\ndata:\n\n", "text/event-stream")
            }
            ("GET", _) => ResponseTemplate::new(404),
            _ => ResponseTemplate::new(202),
        }
    }
}

#[tokio::test]
async fn a_session_that_ends_while_a_call_runs_loses_its_answer_and_never_sends_it_again() {
    let server = MockServer::start().await;
    let (seen, mut rx) = mpsc::unbounded_channel();
    Mock::given(wiremock::matchers::any())
        .respond_with(LostOnResume { inits: Mutex::new(0), seen })
        .mount(&server)
        .await;
    let mut m = Client::new(&server.uri(), None, None).expect("client");
    m.initialize().await.expect("init");
    let e = m.call_tool("pay", json!({}), DEADLINE, &mut |_| {}).await.expect_err("lost");
    assert!(matches!(e, McpError::SessionLost { .. }), "{e}");
    let got: Vec<(String, String, String)> = std::iter::from_fn(|| rx.try_recv().ok())
        .map(|v| {
            let s = |k: &str| v[k].as_str().unwrap_or("-").to_string();
            (s("http"), s("method"), s("session"))
        })
        .collect();
    let calls = got.iter().filter(|g| g.1 == "tools/call").count();
    assert_eq!(calls, 1, "{got:?}");
    // A new session is begun for what comes next.
    assert_eq!(got.last().map(|g| (g.1.as_str(), g.2.as_str())), Some(("notifications/initialized", "s2")), "{got:?}");
}

/// A request as a server spoken to by hand read it: its method, its headers (named in lower case) and its body.
fn read_request(conn: &mut std::net::TcpStream) -> Option<Value> {
    use std::io::Read;
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if conn.read(&mut byte).ok()? == 0 {
            return None;
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).to_string();
    let mut lines = head.lines();
    let method = lines.next()?.split(' ').next()?.to_string();
    let headers: serde_json::Map<String, Value> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), json!(v.trim())))
        .collect();
    let len = headers.get("content-length").and_then(Value::as_str).and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut body = vec![0; len];
    conn.read_exact(&mut body).ok()?;
    Some(
        json!({"http": method, "headers": headers, "body": serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null)}),
    )
}

/// Writes a response's head (the connection closed after it, never kept for another request) and what follows.
fn write_head(conn: &mut std::net::TcpStream, status: &str, headers: &str) -> std::io::Result<()> {
    use std::io::Write;
    write!(conn, "HTTP/1.1 {status}\r\n{headers}Connection: close\r\n\r\n")
}

/// One chunk of a chunked body.
fn write_chunk(conn: &mut std::net::TcpStream, data: &str) -> std::io::Result<()> {
    use std::io::Write;
    write!(conn, "{:x}\r\n{data}\r\n", data.len())?;
    conn.flush()
}

/// A server spoken to by hand, for what wiremock cannot do (a body cut short, a stream that trickles): `initialize`
/// and notifications answered as any server does, the rest by `answer`, each connection closed after one request.
/// Every request is told to the test.
fn by_hand(
    answer: impl Fn(&Value, &mut std::net::TcpStream) -> std::io::Result<()> + Send + Sync + 'static,
) -> (String, mpsc::UnboundedReceiver<Value>) {
    by_hand_saying(init_result(LATEST), answer)
}

/// [`by_hand`], its `initialize` answered with `init`.
fn by_hand_saying(
    init: Value,
    answer: impl Fn(&Value, &mut std::net::TcpStream) -> std::io::Result<()> + Send + Sync + 'static,
) -> (String, mpsc::UnboundedReceiver<Value>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let (seen, rx) = mpsc::unbounded_channel();
    let answer = Arc::new(answer);
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut conn) = conn else { return };
            let (answer, seen, init) = (answer.clone(), seen.clone(), init.clone());
            std::thread::spawn(move || {
                let Some(req) = read_request(&mut conn) else { return };
                let _ = seen.send(req.clone());
                let _ = match req["body"]["method"].as_str() {
                    Some("initialize") => {
                        let body = answer_text(&req["body"]["id"], init);
                        write_head(
                            &mut conn,
                            "200 OK",
                            &format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len()),
                        )
                        .and_then(|()| std::io::Write::write_all(&mut conn, body.as_bytes()))
                    }
                    Some(m) if m.starts_with("notifications/") => {
                        write_head(&mut conn, "202 Accepted", "Content-Length: 0\r\n")
                    }
                    _ => answer(&req, &mut conn),
                };
            });
        }
    });
    (url, rx)
}

fn answer_text(id: &Value, result: Value) -> String {
    answer(id, result).to_string()
}

const STREAM: &str = "Content-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n";

/// What came to a server spoken to by hand, once the client is done.
fn requests(rx: &mut mpsc::UnboundedReceiver<Value>) -> Vec<Value> {
    std::iter::from_fn(|| rx.try_recv().ok()).collect()
}

#[tokio::test]
async fn a_stream_that_breaks_under_a_call_is_resumed_and_the_call_never_sent_again() {
    let (url, mut seen) = by_hand(|req, conn| match req["http"].as_str() {
        // The call's stream gives its first event and breaks: no end to its body.
        Some("POST") => {
            write_head(conn, "200 OK", STREAM).and_then(|()| write_chunk(conn, "id: e1\nretry: 10\ndata:\n\n"))
        }
        _ => {
            let done = answer_text(&json!(2), json!({"content": [{"type": "text", "text": "resumed"}]}));
            write_head(conn, "200 OK", STREAM)
                .and_then(|()| write_chunk(conn, &format!("id: e2\ndata: {done}\n\n")))
                .and_then(|()| std::io::Write::write_all(conn, b"0\r\n\r\n"))
        }
    });
    let mut m = Client::new(&url, None, None).expect("client");
    m.initialize().await.expect("init");
    assert_eq!(m.call_tool("pay", json!({}), DEADLINE, &mut |_| {}).await.expect("call").text, "resumed");
    let got = requests(&mut seen);
    let calls = got.iter().filter(|r| r["body"]["method"] == "tools/call").count();
    let resumed =
        got.iter().filter(|r| r["http"] == "GET").map(|r| r["headers"]["last-event-id"].clone()).collect::<Vec<_>>();
    assert_eq!((calls, resumed), (1, vec![json!("e1")]));
}

#[tokio::test]
async fn an_answer_cut_short_with_nothing_to_resume_from_is_lost_and_said_so() {
    for body in [
        "data: {\"jsonrpc\": \"2.0\", \"method\": \"notifications/message\"}\n\n",
        "{\"jsonrpc\": \"2.0\", \"id\": 2, \"re",
    ] {
        let (url, mut seen) =
            by_hand(move |_, conn| write_head(conn, "200 OK", STREAM).and_then(|()| write_chunk(conn, body)));
        let mut m = Client::new(&url, None, None).expect("client");
        m.initialize().await.expect("init");
        let e = m.call_tool("pay", json!({}), DEADLINE, &mut |_| {}).await.expect_err("lost");
        assert!(matches!(e, McpError::Lost { .. }) && e.gone() && !e.untaken(), "{e}");
        assert_eq!(requests(&mut seen).iter().filter(|r| r["body"]["method"] == "tools/call").count(), 1);
    }
}

#[tokio::test]
async fn keep_alives_do_not_keep_a_quiet_call_waiting() {
    let (url, _seen) = by_hand(|_, conn| {
        write_head(conn, "200 OK", STREAM)?;
        // A comment every 200 ms for a minute, and never a message.
        for _ in 0..300 {
            write_chunk(conn, ": ping\n\n")?;
            std::thread::sleep(Duration::from_millis(200));
        }
        Ok(())
    });
    let mut m = Client::new(&url, None, None).expect("client");
    m.initialize().await.expect("init");
    let started = std::time::Instant::now();
    let e = m.call_tool("slow", json!({}), Duration::from_secs(1), &mut |_| {}).await.expect_err("quiet");
    assert!(matches!(e, McpError::Timeout(1)), "{e}");
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
}

/// A server whose every resumed stream is primed and closed: a call to it ends when it has been quiet too long.
#[tokio::test]
async fn a_call_whose_resumed_streams_bring_nothing_ends_when_quiet_too_long_and_the_server_is_told() {
    let (mut m, _server, mut seen) = calls(|r, b| match (r.method.as_str(), b["method"].as_str()) {
        ("POST", Some("tools/call")) => {
            ResponseTemplate::new(200).set_body_raw("id: e1\nretry: 10\ndata:\n\n", "text/event-stream")
        }
        ("GET", _) => ResponseTemplate::new(200).set_body_raw("id: e2\nretry: 10\ndata:\n\n", "text/event-stream"),
        _ => ResponseTemplate::new(202),
    })
    .await;
    let e = m.call_tool("t", json!({}), Duration::from_secs(2), &mut |_| {}).await.expect_err("quiet");
    assert!(matches!(e, McpError::Timeout(2)), "{e}");
    loop {
        let v = heard(&mut seen).await;
        if v["body"]["method"] == "notifications/cancelled" {
            break;
        }
    }
}

/// A server that answers a call after more polls than a count would allow, each poll bringing progress.
#[tokio::test]
async fn a_call_polled_many_times_with_progress_each_time_is_answered() {
    let polls = Arc::new(Mutex::new(0u32));
    let n = polls.clone();
    let (mut m, _server, _seen) = calls(move |r, b| match (r.method.as_str(), b["method"].as_str()) {
        ("POST", Some("tools/call")) => {
            ResponseTemplate::new(200).set_body_raw("id: e0\nretry: 1\ndata:\n\n", "text/event-stream")
        }
        ("GET", _) => {
            let Ok(mut n) = n.lock() else { return ResponseTemplate::new(500) };
            *n += 1;
            let said = if *n > 120 {
                answer(&json!(2), json!({"content": [{"type": "text", "text": "done"}]}))
            } else {
                json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {"progressToken": "p2", "progress": *n}})
            };
            ResponseTemplate::new(200).set_body_raw(format!("id: e{n}\nretry: 1\ndata: {said}\n\n"), "text/event-stream")
        }
        _ => ResponseTemplate::new(202),
    })
    .await;
    let r = m.call_tool("t", json!({}), Duration::from_secs(20), &mut |_| {}).await.expect("call");
    assert_eq!(r.text, "done");
    assert_eq!(*polls.lock().expect("polls"), 121);
}

/// A stream that closed in the middle of an event: what it left is not glued to the resumed stream's first event.
#[tokio::test]
async fn a_resumed_stream_is_read_apart_from_what_the_closed_one_left() {
    let (mut m, _server, _seen) = calls(|r, b| match (r.method.as_str(), b["method"].as_str()) {
        ("POST", Some("tools/call")) => ResponseTemplate::new(200).set_body_raw(
            "id: e1\nretry: 10\ndata:\n\ndata: {\"jsonrpc\": \"2.0\", \"id\": 2, \"res\n",
            "text/event-stream",
        ),
        ("GET", _) if header(r, "last-event-id").as_deref() == Some("e1") => {
            let done = answer(&json!(2), json!({"content": [{"type": "text", "text": "resumed"}]}));
            ResponseTemplate::new(200).set_body_raw(format!("id: e2\ndata: {done}\n\n"), "text/event-stream")
        }
        // Past the answer: it is never sent again.
        ("GET", _) => ResponseTemplate::new(200).set_body_raw("retry: 10\n\n", "text/event-stream"),
        _ => ResponseTemplate::new(202),
    })
    .await;
    let r = m.call_tool("t", json!({}), Duration::from_secs(3), &mut |_| {}).await.expect("call");
    assert_eq!(r.text, "resumed");
}

/// A stream that closed after an event's lines but before its blank line: the event is read once, and the stream
/// resumed after it, as a server that replays from the id named would not bring it again.
#[tokio::test]
async fn an_event_whose_blank_line_was_cut_is_read_once_and_resumed_after() {
    let progress = |n: u32| json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {"progressToken": "p2", "progress": n}});
    let (mut m, _server, mut seen) = calls(move |r, b| match (r.method.as_str(), b["method"].as_str()) {
        ("POST", Some("tools/call")) => ResponseTemplate::new(200)
            .set_body_raw(format!("id: e1\nretry: 10\ndata:\n\nid: e2\ndata: {}\n", progress(1)), "text/event-stream"),
        // A server that replays what came after the id named.
        ("GET", _) => {
            let done = answer(&json!(2), json!({"content": [{"type": "text", "text": "done"}]}));
            let replay = match header(r, "last-event-id").as_deref() {
                Some("e1") => format!("id: e2\ndata: {}\n\n", progress(1)),
                _ => String::new(),
            };
            ResponseTemplate::new(200).set_body_raw(format!("{replay}id: e3\ndata: {done}\n\n"), "text/event-stream")
        }
        _ => ResponseTemplate::new(202),
    })
    .await;
    let mut said = Vec::new();
    let r = m.call_tool("t", json!({}), Duration::from_secs(5), &mut |p| said.push(p.progress)).await.expect("call");
    assert_eq!((r.text.as_str(), said), ("done", vec![1.0]));
    assert_eq!(heard(&mut seen).await["body"]["method"], "tools/call");
    assert_eq!(heard(&mut seen).await["last_event"], "e2");
}

/// A stream that closed in the middle of its answer's only line, after the answer's last byte: the answer is read.
#[tokio::test]
async fn an_answer_whose_line_was_never_ended_is_read() {
    let (mut m, _server, _seen) = calls(|r, b| match (r.method.as_str(), b["method"].as_str()) {
        ("POST", Some("tools/call")) => {
            let done = answer(&json!(2), json!({"content": [{"type": "text", "text": "done"}]}));
            ResponseTemplate::new(200).set_body_raw(format!("data: {done}"), "text/event-stream")
        }
        _ => ResponseTemplate::new(202),
    })
    .await;
    let r = m.call_tool("t", json!({}), Duration::from_secs(3), &mut |_| {}).await.expect("call");
    assert_eq!(r.text, "done");
}

/// A stream that closed after the first of an event's two data lines: the event is not whole, so its id is not
/// taken, and the resumed stream brings it whole.
#[tokio::test]
async fn an_event_cut_between_its_data_lines_is_brought_whole_by_the_resumed_stream() {
    let (mut m, _server, mut seen) = calls(|r, b| match (r.method.as_str(), b["method"].as_str()) {
        ("POST", Some("tools/call")) => ResponseTemplate::new(200).set_body_raw(
            "id: e1\nretry: 10\ndata:\n\nid: e2\ndata: {\"jsonrpc\": \"2.0\", \"id\": 2,\n",
            "text/event-stream",
        ),
        ("GET", _) if header(r, "last-event-id").as_deref() == Some("e1") => ResponseTemplate::new(200).set_body_raw(
            "id: e2\ndata: {\"jsonrpc\": \"2.0\", \"id\": 2,\ndata: \"result\": {\"content\": [{\"type\": \"text\", \"text\": \"whole\"}]}}\n\n",
            "text/event-stream",
        ),
        // Past the event: its answer is never brought again.
        ("GET", _) => ResponseTemplate::new(200).set_body_raw("retry: 10\n\n", "text/event-stream"),
        _ => ResponseTemplate::new(202),
    })
    .await;
    let r = m.call_tool("t", json!({}), Duration::from_secs(3), &mut |_| {}).await.expect("call");
    assert_eq!(r.text, "whole");
    assert_eq!(heard(&mut seen).await["body"]["method"], "tools/call");
    assert_eq!(heard(&mut seen).await["last_event"], "e1");
}

/// A transport whose requests never come back, and which says what it was asked to send.
struct Silent {
    told: Arc<Mutex<Vec<String>>>,
}

#[async_trait::async_trait]
impl Transport for Silent {
    async fn request(
        &mut self,
        _: u64,
        _: &Value,
        idle: Duration,
        _: &mut u64,
        _: Progress<'_>,
    ) -> Result<Value, McpError> {
        Err(McpError::Timeout(idle.as_secs()))
    }

    async fn notify(&mut self, message: &Value) -> Result<(), McpError> {
        self.told.lock().expect("told").push(format!("waited on {}", message["method"]));
        // A server that does not answer does not answer this either.
        std::future::pending().await
    }

    fn describe(&self) -> String {
        "silent".into()
    }

    fn canceller(&self) -> Canceller {
        let told = self.told.clone();
        Arc::new(move |_, msg| told.lock().expect("told").push(format!("sent {}", msg["method"])))
    }

    fn hub(&self) -> Arc<Hub> {
        Arc::default()
    }
}

#[tokio::test]
async fn a_call_given_up_is_told_without_waiting_and_initialize_never() {
    let told = Arc::new(Mutex::new(Vec::new()));
    let mut m = Client::over(Box::new(Silent { told: told.clone() }));
    let r = tokio::time::timeout(Duration::from_secs(5), m.initialize()).await.expect("at once");
    assert!(matches!(r, Err(McpError::Timeout(_))), "{r:?}");
    assert!(told.lock().expect("told").is_empty());
    let r = tokio::time::timeout(Duration::from_secs(5), m.call_tool("t", json!({}), DEADLINE, &mut |_| {}))
        .await
        .expect("at once");
    assert!(matches!(r, Err(McpError::Timeout(600))), "{r:?}");
    assert_eq!(*told.lock().expect("told"), vec!["sent \"notifications/cancelled\"".to_string()]);
}

/// A server that tells of its tools' changes, its GET stream answered by `get` with how many GETs came so far: the
/// client listening to it, the count, and what wakes when it says its tools changed.
async fn listening(
    get: impl Fn(u32) -> ResponseTemplate + Send + Sync + 'static,
) -> (Client, MockServer, Arc<Mutex<u32>>, Arc<Notify>) {
    let server = MockServer::start().await;
    let (seen, _rx) = mpsc::unbounded_channel();
    let gets = Arc::new(Mutex::new(0u32));
    let n = gets.clone();
    let call = move |r: &Request, _: &Value| match r.method.as_str() {
        "GET" => {
            let Ok(mut n) = n.lock() else { return ResponseTemplate::new(500) };
            *n += 1;
            get(*n)
        }
        _ => ResponseTemplate::new(202),
    };
    struct Listening(Calls);
    impl wiremock::Respond for Listening {
        fn respond(&self, r: &Request) -> ResponseTemplate {
            let b = body(r);
            if b["method"] == "initialize" {
                return ResponseTemplate::new(200).set_body_json(answer(
                    &b["id"],
                    json!({"protocolVersion": LATEST, "capabilities": {"tools": {"listChanged": true}}}),
                ));
            }
            self.0.respond(r)
        }
    }
    Mock::given(wiremock::matchers::any())
        .respond_with(Listening(Calls { call: Box::new(call), seen }))
        .mount(&server)
        .await;
    let mut m = Client::new(&server.uri(), None, None).expect("client");
    let changed = Arc::new(Notify::new());
    m.on_tools_changed(changed.clone());
    m.initialize().await.expect("init");
    (m, server, gets, changed)
}

#[tokio::test]
async fn a_listening_stream_refused_for_now_is_opened_again() {
    // Too many requests, and credentials refused for a while (a key or a header that changes as the client lives).
    for refused in [429, 401, 403] {
        let (_m, _server, gets, changed) = listening(move |n| {
            if n == 1 {
                return ResponseTemplate::new(refused);
            }
            ResponseTemplate::new(200).set_body_raw(
                format!(
                    "retry: 60000\ndata: {}\n\n",
                    json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"})
                ),
                "text/event-stream",
            )
        })
        .await;
        tokio::time::timeout(Duration::from_secs(10), changed.notified()).await.expect("told");
        assert_eq!(*gets.lock().expect("gets"), 2, "after {refused}");
    }
}

#[tokio::test]
async fn a_listening_stream_that_brings_nothing_for_too_long_is_opened_again_from_its_last_event() {
    let init = json!({"protocolVersion": LATEST, "capabilities": {"tools": {"listChanged": true}}});
    let (url, mut seen) = by_hand_saying(init, |req, conn| match req["http"].as_str() {
        Some("GET") => {
            write_head(conn, "200 OK", STREAM)?;
            if req["headers"]["last-event-id"] == "a" {
                let changed = json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"});
                write_chunk(conn, &format!("id: b\ndata: {changed}\n\n"))?;
            } else {
                write_chunk(conn, "id: a\ndata:\n\n")?;
            }
            // Then nothing, its connection open: as one that died without a word.
            std::thread::sleep(Duration::from_secs(30));
            Ok(())
        }
        _ => write_head(conn, "202 Accepted", "Content-Length: 0\r\n"),
    });
    let t = http::HttpTransport::new(&url, None, vec![], None, None)
        .expect("transport")
        .listening_idle(Duration::from_millis(500));
    let mut m = Client::over(Box::new(t));
    let changed = Arc::new(Notify::new());
    m.on_tools_changed(changed.clone());
    m.initialize().await.expect("init");
    tokio::time::timeout(Duration::from_secs(10), changed.notified()).await.expect("told");
    let gets: Vec<Value> = requests(&mut seen)
        .into_iter()
        .filter(|r| r["http"] == "GET")
        .map(|r| r["headers"]["last-event-id"].clone())
        .collect();
    // Opened first from nothing, and again from its last event once it had brought nothing too long.
    assert!(gets.first() == Some(&Value::Null) && gets.contains(&json!("a")), "{gets:?}");
}

#[tokio::test]
async fn a_listening_stream_that_closes_at_once_asking_no_wait_is_not_opened_again_at_once() {
    let (_m, _server, gets, _changed) =
        listening(|_| ResponseTemplate::new(200).set_body_raw("retry: 0\n\n", "text/event-stream")).await;
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let n = *gets.lock().expect("gets");
    // Opened at once, then after a second's floor doubled: never ten times a second.
    assert!((1..=3).contains(&n), "{n} GETs in 2.5 s");
}

#[tokio::test]
async fn a_resumed_stream_whose_request_fails_loses_the_call_and_never_sends_it_again() {
    let (url, mut seen) = by_hand(|req, conn| match req["http"].as_str() {
        // The call's stream gives its first event and ends.
        Some("POST") => write_head(conn, "200 OK", STREAM)
            .and_then(|()| write_chunk(conn, "id: e1\nretry: 10\ndata:\n\n"))
            .and_then(|()| std::io::Write::write_all(conn, b"0\r\n\r\n")),
        // Its resumption is taken and closed with no answer.
        _ => Ok(()),
    });
    let mut m = Client::new(&url, None, None).expect("client");
    m.initialize().await.expect("init");
    let e = m.call_tool("pay", json!({}), DEADLINE, &mut |_| {}).await.expect_err("lost");
    assert!(matches!(e, McpError::Lost { in_call: true, .. }) && e.gone() && !e.untaken(), "{e}");
    assert!(e.to_string().ends_with("while the call ran: its answer is lost, and the call was not sent again"), "{e}");
    let got = requests(&mut seen);
    let calls = got.iter().filter(|r| r["body"]["method"] == "tools/call").count();
    let resumed = got.iter().filter(|r| r["http"] == "GET").count();
    assert_eq!((calls, resumed), (1, 1));
}

#[tokio::test]
async fn a_call_whose_connection_closes_before_an_answer_is_lost_and_never_sent_again() {
    // The call is read whole, and its connection closed with no response.
    let (url, mut seen) = by_hand(|_, _| Ok(()));
    let mut m = Client::new(&url, None, None).expect("client");
    m.initialize().await.expect("init");
    let e = m.call_tool("pay", json!({}), DEADLINE, &mut |_| {}).await.expect_err("lost");
    assert!(matches!(e, McpError::Lost { in_call: true, .. }) && e.gone() && !e.untaken(), "{e}");
    assert_eq!(requests(&mut seen).iter().filter(|r| r["body"]["method"] == "tools/call").count(), 1);
}

#[tokio::test]
async fn a_listing_whose_connection_closes_before_an_answer_speaks_of_no_call() {
    let (url, _seen) = by_hand(|_, _| Ok(()));
    let mut m = Client::new(&url, None, None).expect("client");
    m.initialize().await.expect("init");
    let e = m.list_tools().await.expect_err("lost");
    assert!(matches!(e, McpError::Lost { in_call: false, .. }) && e.gone(), "{e}");
    let said = e.to_string();
    assert!(said.contains("the connection was lost") && said.ends_with("before it answered"), "{said}");
}

/// A server that keeps a session, tells of its tools' changes, and resumes and cancels calls: it says the headers
/// of every request that came to it.
struct Headers {
    seen: mpsc::UnboundedSender<Value>,
}

impl wiremock::Respond for Headers {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let b = body(r);
        let h = |n: &str| header(r, n);
        let _ = self.seen.send(json!({
            "http": r.method.as_str(), "method": b["method"], "name": b["params"]["name"], "last_event": h("last-event-id"),
            "scope": h("core-intel-scope"), "session": h("mcp-session-id"), "version": h("mcp-protocol-version"),
        }));
        match (r.method.as_str(), b["method"].as_str(), b["params"]["name"].as_str()) {
            ("POST", Some("initialize"), _) => {
                ResponseTemplate::new(200).insert_header("mcp-session-id", "s1").set_body_json(answer(
                    &b["id"],
                    json!({"protocolVersion": LATEST, "capabilities": {"tools": {"listChanged": true}}}),
                ))
            }
            ("POST", Some("tools/call"), Some("resumed")) => {
                ResponseTemplate::new(200).set_body_raw("id: e1\nretry: 10\ndata:\n\n", "text/event-stream")
            }
            ("POST", Some("tools/call"), _) => ResponseTemplate::new(200)
                .set_body_json(answer(&b["id"], json!({"content": []})))
                .set_delay(Duration::from_secs(30)),
            ("GET", _, _) if h("last-event-id").is_some() => {
                sse(&[answer(&json!(2), json!({"content": [{"type": "text", "text": "resumed"}]}))])
            }
            ("GET", _, _) => ResponseTemplate::new(405),
            _ => ResponseTemplate::new(202),
        }
    }
}

/// Waits until what a fake server saw has a request that `is` says, keeping every one it saw in `got`.
async fn heard_until(rx: &mut mpsc::UnboundedReceiver<Value>, got: &mut Vec<Value>, is: impl Fn(&Value) -> bool) {
    while !got.iter().any(&is) {
        got.push(heard(rx).await);
    }
}

#[tokio::test]
async fn live_headers_the_session_and_the_version_go_with_every_kind_of_request() {
    let server = MockServer::start().await;
    let (seen, mut rx) = mpsc::unbounded_channel();
    Mock::given(wiremock::matchers::any()).respond_with(Headers { seen }).mount(&server).await;
    let live: LiveHeaders = Arc::new(|| vec![("Core-Intel-Scope".to_string(), "shop".to_string())]);
    let mut m = Client::http_live(&server.uri(), None, vec![], Some(live), None).expect("client");
    m.initialize().await.expect("init");
    assert_eq!(m.call_tool("resumed", json!({}), DEADLINE, &mut |_| {}).await.expect("call").text, "resumed");
    let mut got = Vec::new();
    {
        // A call the server holds, dropped once it came: the server is told it was given up.
        let mut quiet = |_: &Report| {};
        let call = m.call_tool("slow", json!({}), DEADLINE, &mut quiet);
        tokio::pin!(call);
        loop {
            tokio::select! {
                biased;
                _ = &mut call => panic!("it should still run"),
                v = heard(&mut rx) => {
                    let slow = v["name"] == "slow";
                    got.push(v);
                    if slow {
                        break;
                    }
                }
            }
        }
    }
    heard_until(&mut rx, &mut got, |v| v["method"] == "notifications/cancelled").await;
    heard_until(&mut rx, &mut got, |v| v["http"] == "GET" && v["last_event"].is_null()).await;
    m.close().await;
    got.extend(std::iter::from_fn(|| rx.try_recv().ok()));
    let mut kinds = std::collections::BTreeSet::new();
    for v in got {
        if v["method"] == "initialize" {
            continue;
        }
        assert_eq!(
            (v["scope"].as_str(), v["session"].as_str(), v["version"].as_str()),
            (Some("shop"), Some("s1"), Some(LATEST)),
            "{v}"
        );
        let kind = match (v["http"].as_str(), v["method"].as_str(), v["last_event"].is_string()) {
            (Some("GET"), _, false) => "GET listen",
            (Some("GET"), _, true) => "GET resume",
            (Some("POST"), Some("notifications/cancelled"), _) => "POST notifications/cancelled",
            (Some("POST"), Some(m), _) => m,
            (Some("DELETE"), _, _) => "DELETE",
            _ => continue,
        };
        kinds.insert(kind.to_string());
    }
    assert_eq!(
        kinds.into_iter().collect::<Vec<_>>(),
        [
            "DELETE",
            "GET listen",
            "GET resume",
            "POST notifications/cancelled",
            "notifications/initialized",
            "tools/call"
        ]
    );
}
