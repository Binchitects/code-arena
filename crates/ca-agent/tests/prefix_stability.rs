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

/// The bytes of the system message and the tools in the first request of the long-turn test below, as they were
/// before this lane (`fd51dead`): the lane does not touch them. 1.8 raised it on purpose (3,704 to 4,271): read_file
/// takes tail, around and outline, grep shapes and invert, for big files, in place of new tools. 2.13 raised it
/// on purpose (to 4,282): read_file says that a picture is shown.
const PREFIX_BYTES: usize = 4_282;

/// The rewrites and the summaries of `forty_steps_at_32k` before the window set what is condensed and cleared.
const HEAD_REWRITES_32K: usize = 38;
const HEAD_REWRITING_REQUESTS_32K: usize = 38;
const HEAD_SUMMARIES_32K: usize = 0;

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
        goal_left: None,
        persist: None,
        system: "You are a coding agent. Work in small steps.".into(),
        history: vec![],
        call_ids: Default::default(),
        recorder: None,
        inbox: None,
        // A 131K window, where nothing is cleared or summarized in 12 steps.
        window: Window::new(Some(131_000), Some(32_768), Some(80), 25),
        aside: Some(Box::new(Kept::default())),
        notes: vec![],
        opening: vec![],
        plain_summary: None,
        skill_record: None,
        streamed: Default::default(),
        tags: vec![],
        skip: Arc::default(),
        second_reading: false,
        nothing_older_said: false,
        repo_key: None,
        hooks: Arc::default(),
        attached: Default::default(),
        by_itself: false,
        persons_part: None,
        prompt_checked: None,
        persons_words: true,
        tool_mode: ca_agent::code_mode::ToolMode::Direct,
        kernel: None,
        safe_code: Default::default(),
        refused: vec![],
        first_task: None,
        team: None,
        critic: None,
        apps: Default::default(),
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
    // The first request's prefix (the instructions and the tools, as sent) is the same bytes as before the lane.
    assert_eq!(rendered[0].system.len() + rendered[0].tools.len(), PREFIX_BYTES, "the first request's fixed prefix");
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
    // The count: a used result is condensed only once the request is past three fifths of where it compacts, and
    // 12 steps do not take a 131K window that far. Before, each used result was condensed in place, one step at a
    // time, and rewrote the request at that step: [(4, 2), (5, 4), (6, 6), (9, 12)], four messages. A change that
    // keeps more of the start of each request lowers it here.
    assert_eq!(breaks, vec![], "the messages each step's request rewrote");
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
        goal_left: None,
        persist: None,
        system: "You are a coding agent. Work in small steps.".into(),
        history: vec![],
        call_ids: Default::default(),
        recorder: None,
        inbox: None,
        window: Window::new(Some(20_000), Some(2_500), Some(80), 25),
        aside: Some(Box::new(Kept::default())),
        notes: vec![],
        opening: vec![],
        plain_summary: None,
        skill_record: None,
        streamed: Default::default(),
        tags: vec![],
        skip: Arc::default(),
        second_reading: false,
        nothing_older_said: false,
        repo_key: None,
        hooks: Arc::default(),
        attached: Default::default(),
        by_itself: false,
        persons_part: None,
        prompt_checked: None,
        persons_words: true,
        tool_mode: ca_agent::code_mode::ToolMode::Direct,
        kernel: None,
        safe_code: Default::default(),
        refused: vec![],
        first_task: None,
        team: None,
        critic: None,
        apps: Default::default(),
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

/// 40 steps of a model reading `per_read` lines of eight files of 14 KB, in a window: the requests, each as an engine's
/// cache sees it; the messages each request rewrote of what the one before sent, by why; and the summaries asked.
async fn forty_steps(window: Window, per_read: usize) -> (Vec<(usize, usize, &'static str)>, usize, usize) {
    let dir = tempfile::tempdir().expect("temp");
    let root = dir.path();
    for f in 0..8 {
        std::fs::write(root.join(format!("m{f}.rs")), lines(&format!("m{f}"), 270)).expect("write");
    }
    let mut answers: Vec<String> = (0..40)
        .map(|n| {
            call(
                n + 1,
                "read_file",
                json!({"path": format!("m{}.rs", n % 8), "offset": 1 + 5 * (n / 8), "limit": per_read}),
            )
        })
        .collect();
    answers.push(say("Read them all."));
    let server = MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(Script { answers, at: AtomicUsize::new(0), seen: seen.clone() })
        .mount(&server)
        .await;
    let ws = ca_workspace::Workspace::open(root, &[]).expect("ws");
    let mut agent = Agent {
        gateway: Gateway::new(&server.uri(), Secret::new("sk-test"), None).expect("gw"),
        model: "m".into(),
        thinking: Thinking::Default,
        max_tokens: None,
        tools: vec![Arc::new(ca_tools::ReadFile), Arc::new(ca_tools::ListDir), Arc::new(ca_tools::Grep)],
        deferred: vec![],
        joins: None,
        ctx: Context::new(Arc::new(ws), None, Duration::from_secs(30)),
        policy: Policy::new(Mode::Yolo, Rules::default()),
        approver: Arc::new(NoAsking),
        step_budget: None,
        goal_left: None,
        persist: None,
        system: "You are a coding agent. Work in small steps.".into(),
        history: vec![],
        call_ids: Default::default(),
        recorder: None,
        inbox: None,
        window,
        aside: Some(Box::new(Kept::default())),
        notes: vec![],
        opening: vec![],
        plain_summary: None,
        skill_record: None,
        streamed: Default::default(),
        tags: vec![],
        skip: Arc::default(),
        second_reading: false,
        nothing_older_said: false,
        repo_key: None,
        hooks: Arc::default(),
        attached: Default::default(),
        by_itself: false,
        persons_part: None,
        prompt_checked: None,
        persons_words: true,
        tool_mode: ca_agent::code_mode::ToolMode::Direct,
        kernel: None,
        safe_code: Default::default(),
        refused: vec![],
        first_task: None,
        team: None,
        critic: None,
        apps: Default::default(),
    };
    let out = agent.turn("Read every module, part by part.", &mut Quiet).await.expect("turn");
    assert_eq!(out.answer, "Read them all.");
    let seen = seen.lock().expect("lock").clone();
    let summaries = seen.iter().filter(|(_, b)| b["tool_choice"] == "none").count();
    let main: Vec<&(String, Value)> = seen.iter().filter(|(_, b)| b["tool_choice"] != "none").collect();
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
    (breaks, summaries, main.len())
}

#[tokio::test]
async fn a_long_turn_at_32k_rewrites_fewer_messages_and_asks_for_fewer_summaries_than_before() {
    let (breaks, summaries, requests) = forty_steps(Window::new(Some(32_768), Some(4_096), Some(80), 25), 100).await;
    let count = |why: &str| breaks.iter().filter(|(_, _, r)| *r == why).count();
    eprintln!(
        "32K, 40 steps: {requests} requests, {} rewrites ({} condensed, {} cleared, {} compacted), {summaries} summaries",
        breaks.len(),
        count("condensed"),
        count("cleared"),
        count("compacted")
    );
    let mut steps: Vec<usize> = breaks.iter().map(|(n, _, _)| *n).collect();
    steps.dedup();
    eprintln!("{} requests rewrote what the one before sent", steps.len());
    assert!(
        steps.len() < HEAD_REWRITING_REQUESTS_32K,
        "{} requests rewrote earlier messages, before {HEAD_REWRITING_REQUESTS_32K}",
        steps.len()
    );
    assert!(breaks.len() <= HEAD_REWRITES_32K, "{} rewrites, before there were {HEAD_REWRITES_32K}", breaks.len());
    assert_eq!(summaries, HEAD_SUMMARIES_32K, "condensing alone kept this turn under the threshold, as it did before");
}

/// The steps whose request rewrote what the one before sent, each once.
fn passes(breaks: &[(usize, usize, &'static str)], why: &str) -> Vec<usize> {
    let mut steps: Vec<usize> = breaks.iter().filter(|(_, _, r)| *r == why).map(|(n, _, _)| *n).collect();
    steps.dedup();
    steps
}

#[tokio::test]
async fn a_forty_step_turn_below_three_fifths_of_the_threshold_rewrites_nothing() {
    // 40 reads of 40 lines (2.3 KB) in a 131K window: 26K tokens of 105K.
    let (breaks, summaries, requests) = forty_steps(Window::new(Some(131_000), Some(32_768), Some(80), 25), 40).await;
    assert_eq!((requests, summaries), (41, 0));
    assert_eq!(breaks, vec![], "every request extends the one before it");
}

#[tokio::test]
async fn crossing_the_threshold_clears_results_in_passes_and_asks_for_no_summary() {
    let (breaks, summaries, requests) = forty_steps(Window::new(Some(24_000), Some(3_000), Some(80), 25), 100).await;
    eprintln!(
        "24K: condensed passes {:?}, cleared passes {:?}",
        passes(&breaks, "condensed"),
        passes(&breaks, "cleared")
    );
    eprintln!("24K: {summaries} summaries asked");
    assert_eq!((requests, summaries), (41, 0), "no request with tool_choice none: the clearing was enough");
    assert_eq!(
        passes(&breaks, "cleared"),
        vec![38],
        "one pass clears the older results, once the request is past the threshold"
    );
    assert_eq!(passes(&breaks, "compacted"), Vec::<usize>::new());
}

/// One `load_tools` load changes the tools the model is sent, once, at the request after it; nothing else does.
#[tokio::test]
async fn one_load_of_a_listed_tool_changes_the_tools_array_exactly_once() {
    let dir = tempfile::tempdir().expect("temp");
    std::fs::write(dir.path().join("notes.txt"), "the answer is 42\n").expect("write");
    let answers = vec![
        call(1, "load_tools", json!({"names": ["git"]})),
        call(2, "read_file", json!({"path": "notes.txt"})),
        call(3, "list_dir", json!({"path": "."})),
        say("It is 42."),
    ];
    let server = MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(Script { answers, at: AtomicUsize::new(0), seen: seen.clone() })
        .mount(&server)
        .await;
    let ws = ca_workspace::Workspace::open(dir.path(), &[]).expect("ws");
    let mut agent = Agent {
        gateway: Gateway::new(&server.uri(), Secret::new("sk-test"), None).expect("gw"),
        model: "m".into(),
        thinking: Thinking::Default,
        max_tokens: None,
        tools: vec![Arc::new(ca_tools::ReadFile), Arc::new(ca_tools::ListDir)],
        deferred: vec![Arc::new(ca_tools::Git)],
        joins: None,
        ctx: Context::new(Arc::new(ws), None, Duration::from_secs(30)),
        policy: Policy::new(Mode::Yolo, Rules::default()),
        approver: Arc::new(NoAsking),
        step_budget: None,
        goal_left: None,
        persist: None,
        system: "You are a coding agent.".into(),
        history: vec![],
        call_ids: Default::default(),
        recorder: None,
        inbox: None,
        window: Window::new(Some(131_000), Some(32_768), Some(80), 25),
        aside: Some(Box::new(Kept::default())),
        notes: vec![],
        opening: vec![],
        plain_summary: None,
        skill_record: None,
        streamed: Default::default(),
        tags: vec![],
        skip: Arc::default(),
        second_reading: false,
        nothing_older_said: false,
        repo_key: None,
        hooks: Arc::default(),
        attached: Default::default(),
        by_itself: false,
        persons_part: None,
        prompt_checked: None,
        persons_words: true,
        tool_mode: ca_agent::code_mode::ToolMode::Direct,
        kernel: None,
        safe_code: Default::default(),
        refused: vec![],
        first_task: None,
        team: None,
        critic: None,
        apps: Default::default(),
    };
    let out = agent.turn("What do the notes say?", &mut Quiet).await.expect("turn");
    assert_eq!(out.answer, "It is 42.");
    let seen = seen.lock().expect("lock").clone();
    let rendered: Vec<Rendered> = seen.iter().map(|(raw, body)| Rendered::of(raw, body)).collect();
    assert_eq!(rendered.len(), 4);
    let changed: Vec<usize> = (1..rendered.len()).filter(|&n| rendered[n].tools != rendered[n - 1].tools).collect();
    assert_eq!(changed, vec![1], "the tools changed at the request after the load, and no other");
    assert!(rendered[1].tools.contains("\"name\":\"git\"") && !rendered[0].tools.contains("\"name\":\"git\""));
    // The messages of each request still extend the one before, whatever the tools are.
    for n in 1..rendered.len() {
        assert!(rendered[n].messages.starts_with(&rendered[n - 1].messages), "request {n}");
    }
}

/// An agent over `server` in `root` with three file tools, in `window`.
fn small_agent(server: &MockServer, root: &std::path::Path, window: Window) -> Agent {
    let ws = ca_workspace::Workspace::open(root, &[]).expect("ws");
    Agent {
        gateway: Gateway::new(&server.uri(), Secret::new("sk-test"), None).expect("gw"),
        model: "m".into(),
        thinking: Thinking::Default,
        max_tokens: None,
        tools: vec![Arc::new(ca_tools::ReadFile), Arc::new(ca_tools::ListDir), Arc::new(ca_tools::Grep)],
        deferred: vec![],
        joins: None,
        ctx: Context::new(Arc::new(ws), None, Duration::from_secs(30)),
        policy: Policy::new(Mode::Yolo, Rules::default()),
        approver: Arc::new(NoAsking),
        step_budget: None,
        goal_left: None,
        persist: None,
        system: "You are a coding agent. Work in small steps.".into(),
        history: vec![],
        call_ids: Default::default(),
        recorder: None,
        inbox: None,
        window,
        aside: Some(Box::new(Kept::default())),
        notes: vec![],
        opening: vec![],
        plain_summary: None,
        skill_record: None,
        streamed: Default::default(),
        tags: vec![],
        skip: Arc::default(),
        second_reading: false,
        nothing_older_said: false,
        repo_key: None,
        hooks: Arc::default(),
        attached: Default::default(),
        by_itself: false,
        persons_part: None,
        prompt_checked: None,
        persons_words: true,
        tool_mode: ca_agent::code_mode::ToolMode::Direct,
        kernel: None,
        safe_code: Default::default(),
        refused: vec![],
        first_task: None,
        team: None,
        critic: None,
        apps: Default::default(),
    }
}

/// The request the model was sent before each summary request, and the summary request: for each, whether the
/// summary request starts with the bytes of the one before it up to where the kept part begins (the messages it
/// asks about: all but the system prompt and its own ask), and how many messages it asks about.
fn summaries_extend(seen: &[(String, Value)]) -> Vec<(bool, usize, String)> {
    let mut out = Vec::new();
    for (n, (raw, body)) in seen.iter().enumerate() {
        if body["tool_choice"] != "none" {
            continue;
        }
        let before = (0..n).rev().find(|&i| seen[i].1["tool_choice"] != "none").expect("a request before it");
        let (prev, ask) = (Rendered::of(&seen[before].0, &seen[before].1), Rendered::of(raw, body));
        let asked = ask.messages.len() - 1;
        // The messages it asks about that the request before it held too must be those bytes; the rest (the last
        // step's results and notes, which came after) follow them.
        let held = asked.min(prev.messages.len());
        let same =
            ask.system == prev.system && ask.tools == prev.tools && ask.messages[..held] == prev.messages[..held];
        let first: String = body["messages"].as_array().expect("m").last().expect("ask")["content"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(40)
            .collect();
        out.push((same && asked - held <= 3, asked, first));
    }
    out
}

async fn long_run(window: Window, steps: usize, per_read: usize, seed: bool) -> Vec<(String, Value)> {
    let dir = tempfile::tempdir().expect("temp");
    for f in 0..8 {
        std::fs::write(dir.path().join(format!("m{f}.rs")), lines(&format!("m{f}"), 270)).expect("write");
    }
    let mut answers: Vec<String> = (0..steps)
        .map(|n| {
            call(
                n + 1,
                "read_file",
                json!({"path": format!("m{}.rs", n % 8), "offset": 1 + 5 * (n / 8), "limit": per_read}),
            )
        })
        .collect();
    answers.push(say("Read them all."));
    let server = MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(Script { answers, at: AtomicUsize::new(0), seen: seen.clone() })
        .mount(&server)
        .await;
    let mut agent = small_agent(&server, dir.path(), window);
    if seed {
        agent.note(format!("{EARLIER_PART}, messages 1 to 4, is summarized here; every message is kept.)\n\n## Goal\nThey asked about the modules."));
    }
    agent.turn("Read every module, part by part.", &mut Quiet).await.expect("turn");
    let kept = seen.lock().expect("lock").clone();
    drop(agent);
    kept
}

/// Three turns of 12 reads each, one after the other in the same session.
async fn three_turns(window: Window, per_read: usize) -> Vec<(String, Value)> {
    let dir = tempfile::tempdir().expect("temp");
    for f in 0..8 {
        std::fs::write(dir.path().join(format!("m{f}.rs")), lines(&format!("m{f}"), 270)).expect("write");
    }
    let mut answers = Vec::new();
    for t in 0..3 {
        for n in 0..12 {
            let at = t * 12 + n;
            answers.push(call(
                at + 1,
                "read_file",
                json!({"path": format!("m{}.rs", at % 8), "offset": 1 + 5 * (at / 8), "limit": per_read}),
            ));
        }
        answers.push(say(&format!("Turn {t} done.")));
    }
    let server = MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(Script { answers, at: AtomicUsize::new(0), seen: seen.clone() })
        .mount(&server)
        .await;
    let mut agent = small_agent(&server, dir.path(), window);
    for t in 0..3 {
        agent.turn(&format!("Turn {t}: read the next modules."), &mut Quiet).await.expect("turn");
    }
    let kept = seen.lock().expect("lock").clone();
    drop(agent);
    kept
}

/// A summary request, on either path, is the request before it as it was sent, up to where the kept part begins,
/// and then its ask: the engine reads the cache it has up to there, not the whole prompt again.
#[tokio::test]
async fn a_summary_of_a_turns_steps_extends_the_request_before_it_with_a_summary_note_before_the_message() {
    let seen = long_run(Window::new(Some(8_000), Some(1_000), Some(80), 25), 60, 14, true).await;
    let r = summaries_extend(&seen);
    assert!(r.len() >= 2, "{r:?}");
    for (extends, asked, ask) in &r {
        assert!(*extends, "a summary request of {asked} messages does not extend the request before it");
        assert!(ask.starts_with("(Code Arena: summarize the steps above"), "{ask}");
    }
    // The note before the person's message is in what it asks about, where it was.
    let summary = seen.iter().find(|(_, b)| b["tool_choice"] == "none").expect("a summary request");
    assert!(
        summary.1["messages"][1]["content"].as_str().expect("t").starts_with(EARLIER_PART),
        "{}",
        summary.1["messages"][1]
    );
}

#[tokio::test]
async fn a_summary_of_earlier_turns_extends_the_request_before_it() {
    let seen = three_turns(Window::new(Some(8_000), Some(1_000), Some(80), 25), 14).await;
    let r = summaries_extend(&seen);
    assert!(!r.is_empty(), "the third turn compacts the first two");
    for (extends, asked, ask) in &r {
        assert!(*extends, "a summary request of {asked} messages does not extend the request before it");
        assert!(ask.starts_with("Summarize the conversation so far"), "{ask}");
    }
    // The first asks for a summary; the second, which begins with the first, asks for an update of it.
    let asks: Vec<String> = seen
        .iter()
        .filter(|(_, b)| b["tool_choice"] == "none")
        .map(|(_, b)| {
            b["messages"].as_array().expect("m").last().expect("ask")["content"].as_str().expect("t").to_string()
        })
        .collect();
    assert!(asks.len() >= 2, "{}", asks.len());
    assert!(asks[0].starts_with("Summarize the conversation so far for yourself"), "{}", asks[0]);
    assert!(
        asks[1].starts_with("Summarize the conversation so far again, as an update of the earlier summary"),
        "{}",
        asks[1]
    );
    let second = seen.iter().filter(|(_, b)| b["tool_choice"] == "none").nth(1).expect("second");
    assert!(
        second.1["messages"][1]["content"].as_str().expect("t").starts_with(EARLIER_PART),
        "it begins with the first summary"
    );
}

/// The paths between two tags of a summary note.
fn listed(note: &str, tag: &str) -> Vec<String> {
    let open = format!("<{tag}>\n");
    let Some((_, rest)) = note.split_once(&open) else { return vec![] };
    rest.split_once(&format!("\n</{tag}>")).expect("closed").0.lines().map(str::to_string).collect()
}

/// 45 steps over 45 files and two edits, in a window of 8K: the turn compacts its steps more than once.
#[tokio::test]
async fn the_second_summary_updates_the_first_and_lists_every_file_read_and_changed_most_recent_first() {
    let dir = tempfile::tempdir().expect("temp");
    for f in 0..45 {
        std::fs::write(dir.path().join(format!("f{f}.rs")), lines(&format!("f{f}"), 12)).expect("write");
    }
    let mut answers = Vec::new();
    for n in 0..45 {
        answers.push(call(n + 1, "read_file", json!({"path": format!("f{n}.rs")})));
        if n == 4 || n == 11 {
            let f = if n == 4 { 3 } else { 4 };
            answers.push(call(
                100 + n,
                "edit_file",
                json!({"path": format!("f{f}.rs"), "old_string": format!("f{f} line 0001"), "new_string": format!("f{f} LINE 0001")}),
            ));
        }
    }
    answers.push(say("Read them all."));
    let server = MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(Script { answers, at: AtomicUsize::new(0), seen: seen.clone() })
        .mount(&server)
        .await;
    let mut agent = small_agent(&server, dir.path(), Window::new(Some(8_000), Some(1_000), Some(80), 25));
    agent.tools.push(Arc::new(ca_tools::EditFile));
    agent.turn("Read every file and fix the first lines of f3 and f4.", &mut Quiet).await.expect("turn");
    let seen = seen.lock().expect("lock").clone();
    let asks: Vec<String> = seen
        .iter()
        .filter(|(_, b)| b["tool_choice"] == "none")
        .map(|(_, b)| {
            b["messages"].as_array().expect("m").last().expect("ask")["content"].as_str().expect("t").to_string()
        })
        .collect();
    assert!(asks.len() >= 2, "two compactions at least: {}", asks.len());
    assert!(
        asks[0].starts_with("(Code Arena: summarize the steps above, of the task this message gave you, for"),
        "{}",
        asks[0]
    );
    for later in &asks[1..] {
        assert!(
            later.starts_with(
                "(Code Arena: summarize the steps above again, of the task this message gave you, as an update"
            ),
            "{later}"
        );
    }
    // The second request asks about the first summary, which it begins with after the person's message.
    let second = seen.iter().filter(|(_, b)| b["tool_choice"] == "none").nth(1).expect("second");
    let ms = second.1["messages"].as_array().expect("m");
    assert!(
        ms[2]["content"].as_str().expect("t").contains("the earlier steps of this turn are summarized"),
        "{}",
        ms[2]
    );
    // The latest summary note carries every file the calls before it read, newest first, once, at most 30.
    let note = agent
        .history
        .iter()
        .rfind(|m| m.content.contains("the earlier steps of this turn are summarized"))
        .expect("a note")
        .content
        .clone();
    let read = listed(&note, "read-files");
    let nums: Vec<usize> =
        read.iter().map(|p| p.trim_start_matches('f').trim_end_matches(".rs").parse().expect("n")).collect();
    assert!(nums.len() > 10 && nums.len() <= 30, "{nums:?}");
    assert!(nums.windows(2).all(|w| w[0] > w[1]), "most recent first, each once: {nums:?}");
    assert!(*nums.first().expect("one") >= 20, "the later steps are in it: {nums:?}");
    assert_eq!(listed(&note, "modified-files"), vec!["f4.rs", "f3.rs"], "{note}");
    // The first note's lists go on in the second: every path of the first is in the second, or was pushed out by 30 newer.
    assert_eq!(note.matches("<read-files>").count(), 1, "one list, not two: {note}");
}
