//! A long turn's requests, each as an engine's prefix cache sees it (the system prompt, the tools, then each message
//! in order): request n+1 starts with request n whole, except at the steps where Code Arena rewrites what it sent
//! before (a used result condensed, an old one cleared, the older part summarized). Each such step is counted and
//! named; a break that is none of them fails. A change that lowers the count lowers it here, on purpose.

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

/// The model's answers, one per request; every request is kept as it was sent.
struct Script {
    answers: Vec<String>,
    at: AtomicUsize,
    seen: Arc<Mutex<Vec<Value>>>,
}

impl Respond for Script {
    fn respond(&self, req: &WireRequest) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).expect("json");
        let summary = body["tool_choice"] == "none";
        self.seen.lock().expect("lock").push(body);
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
}

struct Quiet;
impl Events for Quiet {}

/// A file of `lines` lines of about 52 characters each.
fn lines(name: &str, lines: usize) -> String {
    (1..=lines).map(|i| format!("{name} line {i:04}: let value_{i} = compute({i}) + offset;\n")).collect()
}

/// Where request `b` stops being request `a` with more after it: none when it extends it; else the first message
/// that differs (0: the system prompt or the tools).
fn first_change(a: &Value, b: &Value) -> Option<usize> {
    if a["tools"] != b["tools"] {
        return Some(0);
    }
    let (ma, mb) = (a["messages"].as_array().expect("messages"), b["messages"].as_array().expect("messages"));
    (0..ma.len()).find(|&i| mb.get(i) != Some(&ma[i]))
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
        repo_key: None,
        hooks: Arc::default(),
        attached: Default::default(),
        tool_mode: ca_agent::code_mode::ToolMode::Direct,
        kernel: None,
        refused: vec![],
    };
    let out = agent.turn("Look through the code, make small() give 3, and tell me the answer.", &mut Quiet).await;
    let out = out.expect("the turn ends");
    assert_eq!(out.steps, 12, "every scripted step was asked");
    assert_eq!(std::fs::read_to_string(root.join("small.rs")).expect("read"), "fn small() -> u32 {\n    3\n}\n");

    let seen = seen.lock().expect("lock").clone();
    let main: Vec<&Value> = seen.iter().filter(|b| b["tool_choice"] != "none").collect();
    assert_eq!(main.len(), 12);
    // The three big reads are 5-16 KB each when first sent, whole (not cut to their head and tail).
    let result_of = |step: usize| {
        let ms = main[step]["messages"].as_array().expect("messages");
        ms.last().filter(|m| m["role"] == "tool").map(|m| m["content"].as_str().unwrap_or("").to_string())
    };
    for step in [1, 2, 6] {
        let r = result_of(step).expect("a result last");
        assert!((5_000..16_000).contains(&r.len()) && !r.starts_with("(Summarised"), "step {step}: {} B", r.len());
    }

    let mut breaks = Vec::new();
    for n in 1..main.len() {
        if let Some(at) = first_change(main[n - 1], main[n]) {
            let reason = if at == 0 { "prefix" } else { why(&main[n]["messages"][at]) };
            breaks.push((n + 1, reason));
        }
    }
    assert!(
        !breaks.iter().any(|(_, r)| *r == "unexplained" || *r == "prefix"),
        "a request rewrote what it sent before for no counted reason: {breaks:?}"
    );
    // The count at the baseline: each used result condensed in place, one step at a time, rewrites the request at
    // that step. A change that keeps more of the start of each request lowers it here.
    assert_eq!(
        breaks,
        vec![(4, "condensed"), (5, "condensed"), (6, "condensed"), (9, "condensed")],
        "the steps whose request does not extend the one before"
    );
}
