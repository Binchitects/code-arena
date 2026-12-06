//! A long turn's requests, each as an engine's prefix cache sees it: the bytes sent, read as the system prompt, the
//! tools, then each message in order (and every other field beside them). Request n+1 starts with request n whole,
//! byte for byte, except where Code Arena rewrites what it sent before (a used result condensed, an old one cleared,
//! the older part summarized). Each message so rewritten is counted and named; one that is none of them fails, as
//! does any change to the tools or the other fields. A change that lowers the count lowers it here, on purpose.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ca_agent::policy::{Mode, NoAsking, Policy, Rules};
use ca_agent::{Agent, Aside, EARLIER_PART, Events, Window};
use ca_core::Secret;
use ca_llm::{Gateway, Thinking};
use ca_tools::{Context, Tool};
use serde_json::{Value, json};
use wiremock::{Mock, MockServer, Request as WireRequest, Respond, ResponseTemplate};

/// The model's answers, one per request; every request is kept as it was sent, its bytes and their reading.
struct Script {
    answers: Vec<String>,
    at: AtomicUsize,
    seen: Arc<Mutex<Vec<(String, Value)>>>,
}

impl Respond for Script {
    fn respond(&self, req: &WireRequest) -> ResponseTemplate {
        let raw = String::from_utf8(req.body.clone()).expect("utf-8");
        let body: Value = serde_json::from_str(&raw).expect("json");
        let summary = body["tool_choice"] == "none";
        self.seen.lock().expect("lock").push((raw, body));
        if summary {
            return ResponseTemplate::new(200).set_body_string(say("The work so far: files read, two edits made."));
        }
        let i = self.at.fetch_add(1, Ordering::SeqCst);
        match self.answers.get(i) {
            Some(a) => ResponseTemplate::new(200).set_body_string(a.clone()),
            None => ResponseTemplate::new(400).set_body_json(json!({"error": {"message": "past the script"}})),
        }
    }
}

fn call(n: usize, name: &str, args: Value) -> String {
    let event = json!({"choices": [{"delta": {"content": format!("Step {n}."), "tool_calls": [{"index": 0, "id": format!("c{n}"), "function": {"name": name, "arguments": args.to_string()}}]}, "finish_reason": "tool_calls"}]});
    format!("data: {event}\n\ndata: [DONE]\n\n")
}

fn say(text: &str) -> String {
    let event = json!({"choices": [{"delta": {"content": text}, "finish_reason": "stop"}]});
    format!("data: {event}\n\ndata: [DONE]\n\n")
}

/// Results kept aside by name, as the session keeps them.
#[derive(Default)]
struct Kept(Vec<String>);

impl Aside for Kept {
    fn keep(&mut self, text: &str) -> Option<String> {
        self.0.push(text.to_string());
        Some(format!("r{}", self.0.len()))
    }
    fn kept_len(&self, handle: &str) -> Option<usize> {
        let n: usize = handle.strip_prefix('r')?.parse().ok()?;
        self.0.get(n.checked_sub(1)?).map(String::len)
    }
}

struct Quiet;
impl Events for Quiet {}

/// A file of `lines` lines of about 52 characters each.
fn lines(name: &str, lines: usize) -> String {
    (1..=lines).map(|i| format!("{name} line {i:04}: let value_{i} = compute({i}) + offset;\n")).collect()
}

/// A request as an engine's prefix cache reads it, each part as the bytes it was sent as: the system prompt, the
/// tools, then each message; and apart, every other field with the order of all the top-level keys.
struct Rendered {
    system: String,
    tools: String,
    messages: Vec<String>,
    rest: String,
}

impl Rendered {
    fn of(raw: &str, body: &Value) -> Rendered {
        // The parts are taken from the bytes sent: read and written again, the body must be those bytes exactly (in
        // the order its keys were sent), so a change in a key's order is a change here.
        assert_eq!(serde_json::to_string(body).expect("json"), raw, "a request read back is not the bytes sent");
        let part = |v: &Value| serde_json::to_string(v).expect("json");
        let ms = body["messages"].as_array().expect("messages");
        assert_eq!(ms[0]["role"], "system", "the system prompt first");
        // The other fields in the order they were sent, and where the messages and the tools were among them (by
        // their names only: they are read apart).
        let rest: serde_json::Map<String, Value> = body
            .as_object()
            .expect("object")
            .iter()
            .map(|(k, v)| (k.clone(), if k == "messages" || k == "tools" { Value::Null } else { v.clone() }))
            .collect();
        Rendered {
            system: part(&ms[0]),
            tools: part(&body["tools"]),
            messages: ms[1..].iter().map(part).collect(),
            rest: part(&Value::Object(rest)),
        }
    }

    /// The system prompt, the tools and the messages, one after the other.
    fn prefix(&self) -> String {
        let mut s = format!("{}\n{}", self.system, self.tools);
        for m in &self.messages {
            s.push('\n');
            s.push_str(m);
        }
        s
    }
}

/// Each message of `a` (by its index after the system prompt) that `b` does not send as the same bytes, with why;
/// none when `b` extends `a` byte for byte. The system prompt, the tools and the other fields must not change.
fn changes(a: &Rendered, b: &Rendered, b_body: &Value) -> Vec<(usize, &'static str)> {
    assert_eq!(a.system, b.system, "the system prompt changed");
    assert_eq!(a.tools, b.tools, "the tools changed");
    assert_eq!(a.rest, b.rest, "a field beside the messages changed");
    if b.prefix().starts_with(&a.prefix()) {
        return vec![];
    }
    let mut out = Vec::new();
    for (i, m) in a.messages.iter().enumerate() {
        if b.messages.get(i) == Some(m) {
            continue;
        }
        let reason = b.messages.get(i).map_or("dropped", |_| why(&b_body["messages"][i + 1]));
        out.push((i, reason));
        // What follows a summary is shifted: no message after it is read by its index.
        if reason == "compacted" {
            break;
        }
    }
    assert!(!out.is_empty(), "the bytes differ but no message does");
    out
}

/// Why a message was rewritten, by the words Code Arena rewrites it with.
fn why(m: &Value) -> &'static str {
    let text = m["content"].as_str().unwrap_or("");
    if text.starts_with("(Summarised") {
        "condensed"
    } else if text.starts_with("(Cleared") {
        "cleared"
    } else if text.contains(EARLIER_PART) || text.contains("the earlier steps of this turn are summarized") {
        "compacted"
    } else {
        "unexplained"
    }
}

#[tokio::test]
async fn a_long_turns_requests_extend_each_other_but_where_counted() {
    let dir = tempfile::tempdir().expect("temp");
    let root = dir.path();
    std::fs::write(root.join("alpha.rs"), lines("alpha", 110)).expect("write");
    std::fs::write(root.join("beta.rs"), lines("beta", 200)).expect("write");
    std::fs::write(root.join("gamma.rs"), lines("gamma", 280)).expect("write");
    std::fs::write(root.join("small.rs"), "fn small() -> u32 {\n    1\n}\n").expect("write");
    std::fs::write(root.join("notes.txt"), "the answer is 42\n").expect("write");

    let answers = vec![
        call(1, "read_file", json!({"path": "alpha.rs"})),
        call(2, "read_file", json!({"path": "beta.rs"})),
        call(3, "grep", json!({"pattern": "line 00[0-4]", "path": "."})),
        call(4, "read_file", json!({"path": "small.rs"})),
        call(5, "edit_file", json!({"path": "small.rs", "old_string": "    1\n", "new_string": "    2\n"})),
        call(6, "read_file", json!({"path": "gamma.rs"})),
        call(7, "list_dir", json!({"path": "."})),
        call(8, "edit_file", json!({"path": "small.rs", "old_string": "    2\n", "new_string": "    3\n"})),
        call(9, "read_file", json!({"path": "notes.txt"})),
        call(10, "glob", json!({"pattern": "*.rs"})),
        call(11, "read_file", json!({"path": "small.rs"})),
        say("Done: small() gives 3, and the answer is 42."),
    ];
    let server = MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(Script { answers, at: AtomicUsize::new(0), seen: seen.clone() })
        .mount(&server)
        .await;
    let ws = ca_workspace::Workspace::open(root, &[]).expect("ws");
    let tools: Vec<Arc<dyn Tool>> = vec![
        Arc::new(ca_tools::ReadFile),
        Arc::new(ca_tools::WriteFile),
        Arc::new(ca_tools::EditFile),
        Arc::new(ca_tools::ListDir),
        Arc::new(ca_tools::Glob),
        Arc::new(ca_tools::Grep),
    ];
    let mut agent = Agent {
        gateway: Gateway::new(&server.uri(), Secret::new("sk-test"), None).expect("gw"),
        model: "m".into(),
        thinking: Thinking::Default,
        max_tokens: None,
        tools,
        deferred: vec![],
        joins: None,
        ctx: Context::new(Arc::new(ws), None, Duration::from_secs(30)),
        policy: Policy::new(Mode::Yolo, Rules::default()),
        approver: Arc::new(NoAsking),
        step_budget: None,
        system: "You are a coding agent. Work in small steps.".into(),
        history: vec![],
        call_ids: Default::default(),
        recorder: None,
        inbox: None,
        // A 131K window, where nothing is cleared or summarized in 12 steps.
        window: Window::new(Some(131_000), Some(32_768), Some(80), 25),
        aside: Some(Box::new(Kept::default())),
        notes: vec![],
        streamed: Default::default(),
        tags: vec![],
        skip: Arc::default(),
        second_reading: false,
        nothing_older_said: false,
        repo_key: None,
        hooks: Arc::default(),
        attached: Default::default(),
        by_itself: false,
        tool_mode: ca_agent::code_mode::ToolMode::Direct,
        kernel: None,
        safe_code: Default::default(),
        refused: vec![],
    };
    let out = agent.turn("Look through the code, make small() give 3, and tell me the answer.", &mut Quiet).await;
    let out = out.expect("the turn ends");
    assert_eq!(out.steps, 12, "every scripted step was asked");
    assert_eq!(std::fs::read_to_string(root.join("small.rs")).expect("read"), "fn small() -> u32 {\n    3\n}\n");

    let seen = seen.lock().expect("lock").clone();
    let main: Vec<&(String, Value)> = seen.iter().filter(|(_, b)| b["tool_choice"] != "none").collect();
    assert_eq!(main.len(), 12);
    // The three big reads are 5-18 KB each when first sent, whole (not cut to their head and tail): a 131K window
    // lets a result be 45,850 characters.
    let result_of = |step: usize| {
        let ms = main[step].1["messages"].as_array().expect("messages");
        ms.last().filter(|m| m["role"] == "tool").map(|m| m["content"].as_str().unwrap_or("").to_string())
    };
    for step in [1, 2, 6] {
        let r = result_of(step).expect("a result last");
        assert!((5_000..20_000).contains(&r.len()) && !r.starts_with("(Summarised"), "step {step}: {} B", r.len());
    }

    let rendered: Vec<Rendered> = main.iter().map(|(raw, body)| Rendered::of(raw, body)).collect();
    // Each step whose request does not extend the one before, with every message it rewrote: (step, message, why).
    let mut breaks = Vec::new();
    for n in 1..main.len() {
        for (at, reason) in changes(&rendered[n - 1], &rendered[n], &main[n].1) {
            breaks.push((n + 1, at, reason));
        }
    }
    assert!(
        !breaks.iter().any(|(_, _, r)| *r == "unexplained" || *r == "dropped"),
        "a request rewrote what it sent before for no counted reason: {breaks:?}"
    );
    // The count at the baseline: each used result condensed in place, one step at a time, rewrites the request at
    // that step. A change that keeps more of the start of each request lowers it here.
    assert_eq!(
        breaks,
        vec![(4, 2, "condensed"), (5, 4, "condensed"), (6, 6, "condensed"), (9, 12, "condensed")],
        "the messages each step's request rewrote"
    );
}

/// The reading above sees what a byte prefix cache sees: the same message with its keys in another order is a
/// change, as is a change in a field beside the messages, and every changed message is named, not the first only.
#[test]
fn a_change_of_bytes_is_seen_where_values_are_equal() {
    let read = |raw: &str| Rendered::of(raw, &serde_json::from_str(raw).expect("json"));
    let a =
        read(r#"{"model":"m","messages":[{"role":"system","content":"s"},{"role":"user","content":"u"}],"tools":[]}"#);
    let swapped =
        r#"{"model":"m","messages":[{"role":"system","content":"s"},{"content":"u","role":"user"}],"tools":[]}"#;
    let b = read(swapped);
    let b_body: Value = serde_json::from_str(swapped).expect("json");
    assert_eq!(a.messages[0].len(), b.messages[0].len());
    assert_eq!(changes(&a, &b, &b_body), vec![(0, "unexplained")]);
    let more = read(
        r#"{"model":"m","messages":[{"role":"system","content":"s"},{"role":"user","content":"u"},{"role":"assistant","content":"a"}],"tools":[]}"#,
    );
    assert_eq!(changes(&a, &more, &Value::Null), vec![], "one that only adds extends");
    let other = read(
        r#"{"model":"m","max_tokens":9,"messages":[{"role":"system","content":"s"},{"role":"user","content":"u"}],"tools":[]}"#,
    );
    assert!(std::panic::catch_unwind(|| changes(&a, &other, &Value::Null)).is_err(), "a field beside them changed");
    let moved =
        read(r#"{"model":"m","tools":[],"messages":[{"role":"system","content":"s"},{"role":"user","content":"u"}]}"#);
    assert_eq!(a.prefix(), moved.prefix(), "the same parts");
    assert!(std::panic::catch_unwind(|| changes(&a, &moved, &Value::Null)).is_err(), "the tools sent first");
    // Two rewrites in one request are both named.
    let two = r#"{"model":"m","messages":[{"role":"system","content":"s"},{"role":"tool","content":"x"},{"role":"tool","content":"y"}],"tools":[]}"#;
    let condensed = r#"{"model":"m","messages":[{"role":"system","content":"s"},{"role":"tool","content":"(Summarised x)"},{"role":"tool","content":"z"}],"tools":[]}"#;
    let c_body: Value = serde_json::from_str(condensed).expect("json");
    assert_eq!(changes(&read(two), &read(condensed), &c_body), vec![(0, "condensed"), (1, "unexplained")]);
}

/// With a plan open, its reminders go after the results of every third step and in no other place: over two turns,
/// big results condensed among them, each request still extends the one before but where a result was condensed.
#[tokio::test]
async fn a_plans_reminders_only_add_to_what_was_sent() {
    let dir = tempfile::tempdir().expect("temp");
    let root = dir.path();
    std::fs::write(root.join("alpha.rs"), lines("alpha", 110)).expect("write");
    std::fs::write(root.join("beta.rs"), lines("beta", 200)).expect("write");
    std::fs::write(root.join("gamma.rs"), lines("gamma", 280)).expect("write");
    std::fs::write(root.join("notes.txt"), "the answer is 42\n").expect("write");
    let plan = json!({"title": "Read the code", "steps": [
        {"title": "Read alpha and beta", "status": "doing"}, {"title": "Read gamma"}, {"title": "Say the answer"}]});
    let answers = vec![
        call(1, "plan", plan),
        call(2, "read_file", json!({"path": "alpha.rs"})),
        call(3, "read_file", json!({"path": "beta.rs"})),
        call(4, "grep", json!({"pattern": "line 00[0-4]", "path": "."})),
        call(5, "read_file", json!({"path": "gamma.rs"})),
        call(6, "list_dir", json!({"path": "."})),
        call(7, "read_file", json!({"path": "notes.txt"})),
        call(8, "plan", json!({"steps": [{"number": 1, "status": "done"}, {"number": 2, "status": "done"}]})),
        say("Read: the answer is 42; step 3 is next."),
        // The next turn, the person's: still one step open.
        call(9, "read_file", json!({"path": "alpha.rs"})),
        call(10, "glob", json!({"pattern": "*.rs"})),
        call(11, "read_file", json!({"path": "beta.rs"})),
        call(12, "list_dir", json!({"path": "."})),
        say("The answer is 42."),
    ];
    let server = MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(Script { answers, at: AtomicUsize::new(0), seen: seen.clone() })
        .mount(&server)
        .await;
    let ws = ca_workspace::Workspace::open(root, &[]).expect("ws");
    let tools: Vec<Arc<dyn Tool>> = vec![
        Arc::new(ca_tools::ReadFile),
        Arc::new(ca_tools::ListDir),
        Arc::new(ca_tools::Glob),
        Arc::new(ca_tools::Grep),
        Arc::new(ca_tools::plan::PlanTool),
    ];
    let mut agent = Agent {
        gateway: Gateway::new(&server.uri(), Secret::new("sk-test"), None).expect("gw"),
        model: "m".into(),
        thinking: Thinking::Default,
        max_tokens: None,
        tools,
        deferred: vec![],
        joins: None,
        // The session's own agent (the context's owner by default), so it keeps the plan.
        ctx: Context::new(Arc::new(ws), None, Duration::from_secs(30)),
        policy: Policy::new(Mode::Yolo, Rules::default()),
        approver: Arc::new(NoAsking),
        step_budget: None,
        system: "You are a coding agent. Work in small steps.".into(),
        history: vec![],
        call_ids: Default::default(),
        recorder: None,
        inbox: None,
        window: Window::new(Some(131_000), Some(32_768), Some(80), 25),
        aside: Some(Box::new(Kept::default())),
        notes: vec![],
        streamed: Default::default(),
        tags: vec![],
        skip: Arc::default(),
        second_reading: false,
        nothing_older_said: false,
        repo_key: None,
        hooks: Arc::default(),
        attached: Default::default(),
        by_itself: false,
        tool_mode: ca_agent::code_mode::ToolMode::Direct,
        kernel: None,
        safe_code: Default::default(),
        refused: vec![],
    };
    agent.turn("Read the code and plan it.", &mut Quiet).await.expect("the first turn ends");
    agent.turn("Go on.", &mut Quiet).await.expect("the second turn ends");

    let seen = seen.lock().expect("lock").clone();
    let main: Vec<&(String, Value)> = seen.iter().filter(|(_, b)| b["tool_choice"] != "none").collect();
    assert_eq!(main.len(), 14, "every scripted step was asked, none sent back");
    let reminded: Vec<usize> = main
        .iter()
        .enumerate()
        .filter(|(_, (_, b))| {
            let last = b["messages"].as_array().and_then(|m| m.last()).cloned().unwrap_or_default();
            last["role"] == "user" && last["content"].as_str().unwrap_or("").starts_with(ca_agent::keep_plan::REMINDER)
        })
        .map(|(i, _)| i + 1)
        .collect();
    // Three steps after the plan was shown (steps 2-4), three more (5-7); then the plan changed (8) and the second
    // turn's third step (12).
    assert_eq!(reminded, vec![5, 8, 13], "the requests (by step) that end with a reminder");

    let rendered: Vec<Rendered> = main.iter().map(|(raw, body)| Rendered::of(raw, body)).collect();
    let mut breaks = Vec::new();
    for n in 1..main.len() {
        for (at, reason) in changes(&rendered[n - 1], &rendered[n], &main[n].1) {
            breaks.push((n + 1, at, reason));
        }
    }
    assert!(
        !breaks.iter().any(|(_, _, r)| *r == "unexplained" || *r == "dropped"),
        "a request rewrote what it sent before for no counted reason: {breaks:?}"
    );
    assert!(breaks.iter().any(|(_, _, r)| *r == "condensed"), "the big reads were condensed among the reminders");
}
