//! What the agent's integration tests share: a scripted model that keeps every request it was sent, an agent
//! built over it, and the model's two kinds of answer (a call, words).
#![allow(dead_code)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ca_agent::policy::{Mode, NoAsking, Policy, Rules};
use ca_agent::{Agent, Aside, Events, Window};
use ca_core::Secret;
use ca_llm::{Gateway, Thinking};
use ca_tools::{Context, Tool};
use serde_json::{Value, json};
use wiremock::{Mock, MockServer, Request as WireRequest, Respond, ResponseTemplate};

/// The model's answers, one per request that is not a summary's; a summary request (`tool_choice: none` with no
/// scripted answer for it) is answered with `summary`. Every request is kept as it was sent.
pub struct Script {
    pub answers: Vec<String>,
    pub at: AtomicUsize,
    pub summary: String,
    /// Every request, as its bytes and as read.
    pub seen: Arc<Mutex<Vec<(String, Value)>>>,
}

impl Respond for Script {
    fn respond(&self, req: &WireRequest) -> ResponseTemplate {
        let raw = String::from_utf8(req.body.clone()).expect("utf-8");
        let body: Value = serde_json::from_str(&raw).expect("json");
        let none = body["tool_choice"] == "none";
        let asks_summary = none
            && body["messages"].as_array().and_then(|m| m.last()).and_then(|m| m["content"].as_str()).is_some_and(
                |c| c.starts_with("Summarize the conversation") || c.contains("summarize the steps above"),
            );
        self.seen.lock().expect("lock").push((raw, body));
        if asks_summary {
            return ResponseTemplate::new(200).set_body_string(say(&self.summary));
        }
        let i = self.at.fetch_add(1, Ordering::SeqCst);
        match self.answers.get(i) {
            Some(a) => ResponseTemplate::new(200).set_body_string(a.clone()),
            None => ResponseTemplate::new(400).set_body_json(json!({"error": {"message": "past the script"}})),
        }
    }
}

pub fn call(n: usize, name: &str, args: Value) -> String {
    let event = json!({"choices": [{"delta": {"content": format!("Step {n}."), "tool_calls": [{"index": 0, "id": format!("c{n}"), "function": {"name": name, "arguments": args.to_string()}}]}, "finish_reason": "tool_calls"}]});
    format!("data: {event}\n\ndata: [DONE]\n\n")
}

pub fn say(text: &str) -> String {
    let event = json!({"choices": [{"delta": {"content": text}, "finish_reason": "stop"}]});
    format!("data: {event}\n\ndata: [DONE]\n\n")
}

/// Results kept aside by name, as the session keeps them.
#[derive(Default)]
pub struct Kept(pub Vec<String>);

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

pub struct Quiet;
impl Events for Quiet {}

/// A scripted model's server, and the requests it is sent.
pub async fn model(answers: Vec<String>, summary: &str) -> (MockServer, Arc<Mutex<Vec<(String, Value)>>>) {
    let server = MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(Script { answers, at: AtomicUsize::new(0), summary: summary.into(), seen: seen.clone() })
        .mount(&server)
        .await;
    (server, seen)
}

/// An agent over `server` working in `root`, with `tools`, in `window`.
pub fn agent(
    server: &MockServer,
    root: &std::path::Path,
    tools: Vec<Arc<dyn Tool>>,
    window: Window,
    mode: Mode,
    system: &str,
) -> Agent {
    let ws = ca_workspace::Workspace::open(root, &[]).expect("ws");
    Agent {
        gateway: Gateway::new(&server.uri(), Secret::new("sk-test"), None).expect("gw"),
        model: "m".into(),
        thinking: Thinking::Default,
        max_tokens: None,
        tools,
        deferred: vec![],
        joins: None,
        ctx: Context::new(Arc::new(ws), None, Duration::from_secs(30)),
        policy: Policy::new(mode, Rules::default()),
        approver: Arc::new(NoAsking),
        step_budget: None,
        goal_left: None,
        persist: None,
        system: system.into(),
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

/// The tools of a plain coding run: read, write, edit, list, glob, grep.
pub fn file_tools() -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(ca_tools::ReadFile),
        Arc::new(ca_tools::WriteFile),
        Arc::new(ca_tools::EditFile),
        Arc::new(ca_tools::ListDir),
        Arc::new(ca_tools::Glob),
        Arc::new(ca_tools::Grep),
    ]
}

/// The file tools and a shell.
pub fn shell_tools() -> Vec<Arc<dyn Tool>> {
    let mut t = file_tools();
    t.push(Arc::new(ca_tools::RunShell));
    t
}

/// Every request, as it was sent.
pub fn all_requests(seen: &Mutex<Vec<(String, Value)>>) -> Vec<Value> {
    seen.lock().expect("lock").iter().map(|(_, b)| b.clone()).collect()
}

/// The requests that are not a summary's, as they were sent.
pub fn main_requests(seen: &Mutex<Vec<(String, Value)>>) -> Vec<Value> {
    seen.lock().expect("lock").iter().filter(|(_, b)| b["tool_choice"] != "none").map(|(_, b)| b.clone()).collect()
}

/// The messages of a request that begin with `start` (Code Arena's own notes, as the model reads them).
pub fn notes_in(request: &Value, start: &str) -> Vec<String> {
    request["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .filter_map(|m| m["content"].as_str())
        .filter(|c| c.starts_with(start))
        .map(str::to_string)
        .collect()
}

/// A server of several models: each answers its own answers in turn, `Err(status)` a refusal, and one with none left (or
/// not named) is not there. Every request is kept as (its model, itself), in the order they came.
pub async fn models(said: &[(&str, Vec<Result<String, u16>>)]) -> (MockServer, Arc<Mutex<Vec<(String, Value)>>>) {
    let left: Mutex<std::collections::HashMap<String, std::collections::VecDeque<Result<String, u16>>>> =
        Mutex::new(said.iter().map(|(m, a)| (m.to_string(), a.clone().into())).collect());
    let seen: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    let kept = seen.clone();
    let answer = move |r: &WireRequest| {
        let body: Value = serde_json::from_slice(&r.body).expect("json");
        let model = body["model"].as_str().expect("a model").to_string();
        let next = left.lock().expect("lock").get_mut(&model).and_then(std::collections::VecDeque::pop_front);
        kept.lock().expect("lock").push((model, body));
        match next {
            Some(Ok(said)) => ResponseTemplate::new(200).set_body_string(said),
            Some(Err(status)) => ResponseTemplate::new(status).set_body_string("not now"),
            None => ResponseTemplate::new(404).set_body_json(json!({"error": {"message": "no such model"}})),
        }
    };
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::path("/v1/chat/completions")).respond_with(answer).mount(&server).await;
    (server, seen)
}

/// The models asked, in order.
pub fn asked(seen: &Mutex<Vec<(String, Value)>>) -> Vec<String> {
    seen.lock().expect("lock").iter().map(|(m, _)| m.clone()).collect()
}

/// The crew of `a`, as a session makes it.
pub fn crew_of(a: &Agent) -> ca_agent::task::Crew {
    ca_agent::task::Crew {
        gateway: a.gateway.clone(),
        model: a.model.clone(),
        thinking: a.thinking.clone(),
        ctx: a.ctx.clone(),
        policy: a.policy.clone(),
        approver: a.approver.clone(),
        system: a.system.clone(),
        tools: a.tools.clone(),
        deferred: a.deferred.clone(),
        library: Arc::default(),
        sources: vec![],
        hooks: a.hooks.clone(),
        window: a.window.clone(),
        say: Arc::new(|_| {}),
        watch: None,
        refused: Arc::default(),
        team: None,
        apps: a.apps.for_crew(),
    }
}

/// The notices of a turn.
#[derive(Default)]
pub struct Notices(pub Vec<String>);
impl Events for Notices {
    fn notice(&mut self, text: &str) {
        self.0.push(text.to_string());
    }
}
impl Notices {
    pub fn has(&self, part: &str) -> bool {
        self.0.iter().any(|n| n.contains(part))
    }
}
