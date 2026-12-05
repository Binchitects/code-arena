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
