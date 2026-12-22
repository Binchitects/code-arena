//! A model whose engine did not parse its tool call answers with the markup as text: the turn runs the call, and
//! the next request carries its result. An answer that only quotes the markup ends the turn as any answer does.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ca_agent::policy::{Mode, NoAsking, Policy, Rules};
use ca_agent::{Agent, Events, Window};
use ca_core::Secret;
use ca_llm::{Gateway, Thinking};
use ca_tools::{Context, Tool};
use serde_json::{Value, json};
use wiremock::{Mock, MockServer, Request as WireRequest, Respond, ResponseTemplate};

struct Script {
    answers: Vec<String>,
    at: AtomicUsize,
    seen: Arc<Mutex<Vec<Value>>>,
}

impl Respond for Script {
    fn respond(&self, req: &WireRequest) -> ResponseTemplate {
        self.seen.lock().expect("lock").push(serde_json::from_slice(&req.body).expect("json"));
        let i = self.at.fetch_add(1, Ordering::SeqCst);
        match self.answers.get(i) {
            Some(a) => ResponseTemplate::new(200).set_body_string(say(a)),
            None => ResponseTemplate::new(400).set_body_json(json!({"error": {"message": "past the script"}})),
        }
    }
}

/// An answer with a plain `stop` finish and no structured call: what an engine whose parser missed sends.
fn say(text: &str) -> String {
    let event = json!({"choices": [{"delta": {"content": text}, "finish_reason": "stop"}]});
    format!("data: {event}\n\ndata: [DONE]\n\n")
}

struct Quiet;
impl Events for Quiet {}

async fn run(answers: Vec<&str>) -> (ca_agent::TurnOutcome, Vec<Value>) {
    let dir = tempfile::tempdir().expect("temp");
    let root = dir.path();
    std::fs::write(root.join("notes.txt"), "the answer is 42\n").expect("write");
    let server = MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let answers = answers.into_iter().map(str::to_string).collect();
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(Script { answers, at: AtomicUsize::new(0), seen: seen.clone() })
        .mount(&server)
        .await;
    let ws = ca_workspace::Workspace::open(root, &[]).expect("ws");
    let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(ca_tools::ReadFile), Arc::new(ca_tools::WriteFile)];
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
        system: "You are a coding agent.".into(),
        history: vec![],
        call_ids: Default::default(),
        recorder: None,
        inbox: None,
        window: Window::new(Some(131_000), Some(32_768), Some(80), 25),
        aside: None,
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
    let out = agent.turn("What does notes.txt say?", &mut Quiet).await.expect("the turn ends");
    let seen = seen.lock().expect("lock").clone();
    (out, seen)
}

#[tokio::test]
async fn a_call_written_as_text_is_run_and_its_result_goes_in_the_next_request() {
    let (out, seen) = run(vec![
        "I will read it.\n<tool_call>\n{\"name\": \"read_file\", \"arguments\": {\"path\": \"notes.txt\"}}\n</tool_call>",
        "It says: the answer is 42.",
    ])
    .await;
    assert_eq!((out.steps, out.tool_calls), (2, 1));
    assert_eq!(out.answer, "It says: the answer is 42.");
    let second = seen[1]["messages"].as_array().expect("messages");
    let last = second.last().expect("a message");
    assert_eq!(last["role"], "tool");
    assert!(last["content"].as_str().unwrap_or("").contains("the answer is 42"), "{last}");
    // The call as it was stored: structured, and the markup cut from the words.
    let assistant = &second[second.len() - 2];
    assert_eq!(assistant["role"], "assistant");
    assert_eq!(assistant["tool_calls"][0]["function"]["name"], "read_file");
    assert_eq!(assistant["content"], "I will read it.");
    assert_eq!(last["tool_call_id"], assistant["tool_calls"][0]["id"]);
}

#[tokio::test]
async fn the_qwen_coder_markup_runs_too() {
    let (out, seen) = run(vec![
        "<tool_call>\n<function=read_file>\n<parameter=path>\nnotes.txt\n</parameter>\n</function>\n</tool_call>",
        "done",
    ])
    .await;
    assert_eq!(out.tool_calls, 1);
    let last = seen[1]["messages"].as_array().expect("messages").last().expect("a message").clone();
    assert!(last["content"].as_str().unwrap_or("").contains("the answer is 42"), "{last}");
}

#[tokio::test]
async fn an_answer_that_quotes_a_call_does_not_run_it() {
    let quoted = "A call looks like <tool_call>{\"name\": \"write_file\", \"arguments\": {\"path\": \"x\", \"content\": \"y\"}}</tool_call> in the engine's template, and the engine runs it.";
    let (out, seen) = run(vec![quoted]).await;
    assert_eq!((out.steps, out.tool_calls), (1, 0));
    assert_eq!(out.answer, quoted);
    assert_eq!(seen.len(), 1);
}
