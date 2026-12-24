//! The built-in `explore` sub-agent and the limits every sub-agent works within: what it is given (only tools that
//! read, a prompt of its own), who may change the folder at once (one at a time), and the steps it may take before it
//! is made to report.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ca_agent::Window;
use ca_agent::library::Source;
use ca_agent::policy::{Mode, NoAsking, Policy, Rules};
use ca_agent::task::{Crew, TaskTool};
use ca_core::Secret;
use ca_llm::{Gateway, Thinking, ToolDef};
use ca_tools::{Context, Kind, Output, Tool};
use serde_json::{Value, json};
use wiremock::{Mock, MockServer, Request as WireRequest, Respond, ResponseTemplate};

const SESSION_PROMPT: &str = "SESSION-PROMPT-MARKER: the session's whole system prompt";

type Spans = Arc<Mutex<Vec<(Instant, Instant)>>>;

/// A tool that takes a while, and keeps when it ran.
struct Slow {
    name: &'static str,
    kind: Kind,
    spans: Spans,
}

#[async_trait::async_trait]
impl Tool for Slow {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: self.name.into(),
            description: "waits".into(),
            parameters: json!({"type": "object", "properties": {}}),
        }
    }
    fn kind(&self) -> Kind {
        self.kind
    }
    fn subject(&self, _args: &Value) -> String {
        self.name.into()
    }
    async fn run(&self, _args: Value, _ctx: &Context) -> Output {
        let start = Instant::now();
        // Slow for the first runs (what the timing tests measure), quick after.
        if self.spans.lock().expect("held").len() < 2 {
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        self.spans.lock().expect("held").push((start, Instant::now()));
        Output::ok("waited")
    }
}

/// The model, by what its first message (the task) says; every request is kept as sent.
struct Model {
    seen: Arc<Mutex<Vec<Value>>>,
    answered: AtomicUsize,
}

fn stream(delta: Value, finish: &str) -> ResponseTemplate {
    let event = json!({"choices": [{"delta": delta, "finish_reason": finish}], "usage": {"prompt_tokens": 10, "completion_tokens": 2}});
    ResponseTemplate::new(200).set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
}

fn calls(name: &str, args: Value, n: usize) -> ResponseTemplate {
    stream(
        json!({"tool_calls": [{"index": 0, "id": format!("c{n}"), "function": {"name": name, "arguments": args.to_string()}}]}),
        "tool_calls",
    )
}

fn says(text: &str) -> ResponseTemplate {
    stream(json!({"content": text}), "stop")
}

impl Respond for Model {
    fn respond(&self, req: &WireRequest) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).expect("json");
        self.seen.lock().expect("held").push(body.clone());
        let messages = body["messages"].as_array().cloned().unwrap_or_default();
        let task = messages
            .iter()
            .find(|m| m["role"] == "user")
            .and_then(|m| m["content"].as_str())
            .unwrap_or_default()
            .to_string();
        let results = messages.iter().filter(|m| m["role"] == "tool").count();
        let last_user = messages.iter().rev().find(|m| m["role"] == "user").and_then(|m| m["content"].as_str());
        let n = self.answered.fetch_add(1, Ordering::SeqCst);
        if task.contains("never answer") {
            return match last_user {
                Some(u) if u.contains("last step") => says("Looked at a lot; not finished; the rest is unread."),
                _ => calls("slow_read", json!({ "n": n }), n),
            };
        }
        if task.contains("answer at step 3") {
            return if results >= 2 { says("Found it at step 3.") } else { calls("slow_read", json!({}), n) };
        }
        if task.contains("write a file") {
            return if results == 0 {
                calls("write_file", json!({"path": "x.txt", "content": "hi"}), n)
            } else {
                says("Could not write.")
            };
        }
        if results == 0 {
            let tool = if task.contains("edit") { "slow_edit" } else { "slow_read" };
            return calls(tool, json!({}), n);
        }
        says("Done.")
    }
}

struct World {
    _server: MockServer,
    dir: tempfile::TempDir,
    tool: TaskTool,
    crew: Crew,
    seen: Arc<Mutex<Vec<Value>>>,
    reads: Spans,
    edits: Spans,
}

async fn world(sources: Vec<Source>) -> World {
    let server = MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(Model { seen: seen.clone(), answered: AtomicUsize::new(0) })
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().expect("temp");
    let ws = ca_workspace::Workspace::open(dir.path(), &[]).expect("ws");
    let (reads, edits): (Spans, Spans) = Default::default();
    let mut tools: Vec<Arc<dyn Tool>> = ca_tools::builtin();
    tools.push(Arc::new(Slow { name: "slow_read", kind: Kind::Read, spans: reads.clone() }));
    tools.push(Arc::new(Slow { name: "slow_edit", kind: Kind::Edit, spans: edits.clone() }));
    let crew = Crew {
        gateway: Gateway::new(&server.uri(), Secret::new("sk-test"), None).expect("gateway"),
        model: "m".into(),
        thinking: Thinking::Default,
        ctx: Context::new(Arc::new(ws), None, Duration::from_secs(30)),
        policy: Policy::new(Mode::Yolo, Rules::default()),
        approver: Arc::new(NoAsking),
        system: SESSION_PROMPT.into(),
        tools,
        deferred: vec![],
        library: Arc::new(ca_agent::library::load(&sources)),
        sources,
        hooks: Arc::default(),
        window: Window::default(),
        say: Arc::new(|_| {}),
        watch: None,
        refused: Arc::default(),
        team: None,
        apps: Default::default(),
    };
    let tool = TaskTool::new(Arc::new(Mutex::new(Some(crew.clone()))));
    World { _server: server, dir, tool, crew, seen, reads, edits }
}

impl World {
    fn ctx(&self) -> Context {
        self.crew.ctx.clone()
    }

    async fn task(&self, agent: Option<&str>, prompt: &str) -> Output {
        let mut a = json!({"description": "a job", "prompt": prompt});
        if let Some(n) = agent {
            a["agent"] = json!(n);
        }
        self.tool.run(a, &self.ctx()).await
    }

    /// The requests that carried this task.
    fn requests(&self, task: &str) -> Vec<Value> {
        self.seen
            .lock()
            .expect("held")
            .iter()
            .filter(|b| {
                b["messages"].as_array().is_some_and(|m| {
                    m.iter().any(|x| x["role"] == "user" && x["content"].as_str().is_some_and(|c| c.contains(task)))
                })
            })
            .cloned()
            .collect()
    }
}

fn tool_names(body: &Value) -> Vec<String> {
    body["tools"]
        .as_array()
        .map(|t| t.iter().filter_map(|d| d["function"]["name"].as_str().map(String::from)).collect())
        .unwrap_or_default()
}

fn system_of(body: &Value) -> String {
    body["messages"][0]["content"].as_str().unwrap_or_default().to_string()
}

fn overlap(spans: &Spans) -> bool {
    let s = spans.lock().expect("held");
    assert_eq!(s.len(), 2, "both ran");
    s[0].0 < s[1].1 && s[1].0 < s[0].1
}

#[tokio::test]
async fn explore_has_only_tools_that_read_and_a_write_inside_it_is_refused() {
    let w = world(vec![]).await;
    let out = w.task(Some("explore"), "write a file x.txt please").await;
    assert!(!out.is_error, "{}", out.text);
    assert!(out.text.starts_with("explore reports"), "{}", out.text);
    assert!(!w.dir.path().join("x.txt").exists(), "nothing was written");
    let reqs = w.requests("write a file");
    assert_eq!(reqs.len(), 2);
    let names = tool_names(&reqs[0]);
    assert!(names.iter().any(|n| n == "read_file"), "{names:?}");
    for n in &names {
        let t = w.crew.tools.iter().find(|t| t.def().name == *n).expect("a crew tool");
        assert_eq!(t.kind(), Kind::Read, "{n} reads");
    }
    for no in ["write_file", "edit_file", "run_shell", "task", "slow_edit"] {
        assert!(!names.iter().any(|n| n == no), "{no} is not in explore's tools");
    }
    // The call of a tool it was not given is answered with an error, not run.
    let result =
        reqs[1]["messages"].as_array().expect("messages").iter().rev().find(|m| m["role"] == "tool").expect("a result");
    let text = result["content"].as_str().unwrap_or_default().to_lowercase();
    assert!(text.contains("there is no tool named write_file"), "{text}");
}

#[tokio::test]
async fn explore_starts_from_a_short_prompt_of_its_own_not_the_sessions() {
    let w = world(vec![]).await;
    w.task(Some("explore"), "look around").await;
    let reqs = w.requests("look around");
    let sys = system_of(&reqs[0]);
    assert!(sys.contains("Report in under 300 words: the answer, files read as path:line, open questions."), "{sys}");
    assert!(!sys.contains("SESSION-PROMPT-MARKER"), "{sys}");
    assert!(
        sys.ends_with(&format!("Working folder: {}", w.dir.path().display())) || sys.contains("Working folder: "),
        "{sys}"
    );
    assert!(sys.len() < 900, "{} B", sys.len());
    // A general sub-agent still starts from the session's.
    w.task(None, "look elsewhere").await;
    assert!(system_of(&w.requests("look elsewhere")[0]).starts_with(SESSION_PROMPT));
}

#[tokio::test]
async fn edit_capable_sub_agents_run_one_after_the_other_and_explorers_together() {
    let w = world(vec![]).await;
    let (a, b) = tokio::join!(w.task(None, "edit one"), w.task(None, "edit two"));
    assert!(!a.is_error && !b.is_error, "{} / {}", a.text, b.text);
    assert!(!overlap(&w.edits), "two edit-capable sub-agents never changed the folder at once");
    let (a, b) = tokio::join!(w.task(Some("explore"), "read one"), w.task(Some("explore"), "read two"));
    assert!(!a.is_error && !b.is_error, "{} / {}", a.text, b.text);
    assert!(overlap(&w.reads), "two explorers read at once");
}

#[tokio::test]
async fn a_sub_agent_of_the_persons_named_explore_wins_and_is_not_made_read_only() {
    let d = tempfile::tempdir().expect("temp");
    std::fs::create_dir_all(d.path().join("agents")).expect("mkdir");
    std::fs::write(d.path().join("agents/explore.md"), "---\ndescription: Mine\n---\nMINE-INSTRUCTIONS")
        .expect("write");
    let w = world(vec![Source { label: "yours".into(), dir: d.path().to_path_buf() }]).await;
    let def = w.tool.def();
    assert!(def.description.contains("explore: Mine"), "{}", def.description);
    assert_eq!(def.description.matches("explore: ").count(), 1, "{}", def.description);
    w.task(Some("explore"), "edit things").await;
    let reqs = w.requests("edit things");
    let sys = system_of(&reqs[0]);
    assert!(sys.starts_with(SESSION_PROMPT) && sys.contains("MINE-INSTRUCTIONS"), "{sys}");
    assert!(tool_names(&reqs[0]).iter().any(|n| n == "slow_edit"));
}

#[tokio::test]
async fn a_sub_agent_that_never_answers_is_stopped_at_its_steps_and_made_to_report() {
    for (agent, limit) in [(None, 40usize), (Some("explore"), 25)] {
        let w = world(vec![]).await;
        let out = w.task(agent, "never answer").await;
        assert!(!out.is_error, "{}", out.text);
        assert!(out.text.contains("Looked at a lot; not finished; the rest is unread."), "{}", out.text);
        assert!(out.text.contains(&format!("{} steps", limit + 1)), "{}", out.text);
        assert!(out.text.contains(&format!("limit of {limit} steps")), "{}", out.text);
        let reqs = w.requests("never answer");
        assert_eq!(reqs.len(), limit + 1, "the steps, and the one to report");
        assert!(tool_names(&reqs[limit - 1]).len() > 1, "its tools to the end");
        let last = &reqs[limit];
        assert!(tool_names(last).is_empty(), "no tools in the last step");
        let said = last["messages"].as_array().expect("m").last().expect("last")["content"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            said,
            "(Code Arena: this is your last step, and you have no tools now: say what is done and what is left.)"
        );
    }
}

#[tokio::test]
async fn a_sub_agent_that_answers_early_is_untouched() {
    let w = world(vec![]).await;
    let out = w.task(None, "answer at step 3").await;
    assert!(out.text.starts_with("sub-agent reports (a job, 3 steps):\nFound it at step 3."), "{}", out.text);
    assert_eq!(w.requests("answer at step 3").len(), 3);
}
