//! What memory costs and does, as the real binary shows it, against a scripted gateway and a fake Arena (no
//! network): what a decision kept in one session gives the next, how long a message waits for recall, what is
//! injected per message, and how well recall picks. Run with `--nocapture` for the table.
//!
//! The scripted gateway measures plumbing, not what a model does with the memory: the live task t11-memory-topic and
//! t11-memory-auto (scripts/quality/tasks.py) are that.

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

fn code_arena(home: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_URL", "ARENA_API_KEY", "ARENA_GATEWAY_URL", "ARENA_MCP_URL", "ARENA_MODEL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    c
}

fn sse(event: Value) -> String {
    format!("data: {event}\n\ndata: [DONE]\n\n")
}

fn say(text: &str) -> String {
    sse(
        json!({"choices": [{"delta": {"content": text}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 1, "completion_tokens": 1}}),
    )
}

fn call(name: &str, args: Value) -> String {
    sse(
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c1", "function": {"name": name, "arguments": args.to_string()}}]}, "finish_reason": "tool_calls"}]}),
    )
}

/// A model that answers one scripted stream per request and notes when each request came and what it held.
struct Model {
    answers: Vec<String>,
    next: AtomicUsize,
    seen: Arc<Mutex<Vec<(Instant, Value)>>>,
}

impl Respond for Model {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let at = Instant::now();
        if let Ok(body) = serde_json::from_slice::<Value>(&r.body) {
            self.seen.lock().expect("seen").push((at, body));
        }
        let i = self.next.fetch_add(1, Ordering::SeqCst);
        let body = self.answers.get(i).cloned().unwrap_or_else(|| say("ok"));
        ResponseTemplate::new(200).insert_header("content-type", "text/event-stream").set_body_string(body)
    }
}

/// An answer that cannot come while a test runs: what waits for it is seen without a clock's help.
const NEVER: Duration = Duration::from_secs(300);

/// A message with words enough to look something up by.
const ASKS: &str = "how do we cut a release of the shop app?";

/// A fake Arena that holds memories (one that holds none is not asked to recall), whose memory answers take `start_delay` (the list a session starts with) and `recall_delay`.
async fn arena(start_delay: Duration, recall_delay: Duration) -> MockServer {
    let arena = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/memories"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(start_delay)
                .set_body_json(json!({"on": true, "note": "- The person likes short answers.", "inNote": ["m1"],
                "memories": [{"id": "m1", "text": "The person likes short answers."}]})),
        )
        .mount(&arena)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/memories/recall"))
        .respond_with(ResponseTemplate::new(200).set_delay(recall_delay).set_body_json(json!({
            "note": "(Memories that may matter to this question; use them where they help:\n- Releases are cut from main.)",
            "memories": [{"id": "m2", "text": "Releases are cut from main."}]
        })))
        .mount(&arena)
        .await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_body_json(json!([]))).mount(&arena).await;
    Mock::given(method("POST")).respond_with(ResponseTemplate::new(200).set_body_json(json!({}))).mount(&arena).await;
    arena
}

/// One `-p` session: what the model was asked, when the first request came, and how long the run took.
struct Session {
    requests: Vec<Value>,
    to_first_request: Duration,
    total: Duration,
}

async fn session(
    project: &Path,
    home: &Path,
    prompt: &str,
    answers: Vec<String>,
    arena: Option<&MockServer>,
) -> Session {
    let gateway = MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    Mock::given(path("/v1/chat/completions"))
        .respond_with(Model { answers, next: AtomicUsize::new(0), seen: seen.clone() })
        .mount(&gateway)
        .await;
    let mut c = code_arena(home);
    c.args(["-p", prompt, "--mode", "yolo", "-C"])
        .arg(project)
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway.uri())
        .env("ARENA_MODEL", "qwen");
    match arena {
        Some(a) => c.env("ARENA_URL", a.uri()),
        None => c.env("ARENA_URL", "http://127.0.0.1:9"),
    };
    let began = Instant::now();
    let out = c.output().expect("runs");
    let total = began.elapsed();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let seen = seen.lock().expect("seen");
    Session {
        to_first_request: seen.first().map(|(at, _)| at.duration_since(began)).expect("a request"),
        requests: seen.iter().map(|(_, b)| b.clone()).collect(),
        total,
    }
}

fn project() -> tempfile::TempDir {
    let p = tempfile::tempdir().expect("project");
    std::fs::create_dir(p.path().join(".git")).expect("a repository");
    p
}

/// The system message's text, and the bytes of every other message (what a recall or a note adds to a request).
fn system(request: &Value) -> String {
    let m = request["messages"].as_array().expect("messages");
    m.iter().find(|m| m["role"] == "system").map(|m| m["content"].to_string()).unwrap_or_default()
}

fn outside_system(request: &Value) -> usize {
    request["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .filter(|m| m["role"] != "system")
        .map(|m| m["content"].to_string().len())
        .sum()
}

fn arena_calls(requests: &[wiremock::Request], to: &str) -> usize {
    requests.iter().filter(|r| r.url.path() == to).count()
}

fn row(name: &str, cells: &[(&str, String)]) {
    let cells: Vec<String> = cells.iter().map(|(k, v)| format!("{k} {v}")).collect();
    println!("memory_eval | {name:<44} | {}", cells.join(" | "));
}

// (a) A decision kept with remember_project in one session is in the next session's prompt, with no tool call.
#[tokio::test]
async fn a_decision_kept_in_one_session_is_in_the_next_sessions_prompt() {
    let home = tempfile::tempdir().expect("home");
    let project = project();
    let decision = "We chose Postgres 16 for jsonb support; do not use SQLite.";
    let a = session(
        project.path(),
        home.path(),
        "we decided on a database",
        vec![call("remember_project", json!({"section": "Decisions", "text": decision})), say("Kept.")],
        None,
    )
    .await;
    assert_eq!(a.requests.len(), 2, "session A: the call, then the answer");
    assert!(project.path().join(".remember/MEMORY.md").is_file(), "the project's memory was started");

    let b = session(project.path(), home.path(), "hi", vec![say("hello")], None).await;
    assert_eq!(b.requests.len(), 1, "session B answers at once: no tool call to find the decision");
    let prompt = system(&b.requests[0]);
    assert!(prompt.contains("Postgres 16 for jsonb"), "{prompt}");
    row(
        "a: decision in the next session's prompt",
        &[
            ("memory chars in system", prompt.split("# Project memory").nth(1).map_or(0, str::len).to_string()),
            ("injected per message", outside_system(&b.requests[0]).to_string()),
            ("ms to first request", b.to_first_request.as_millis().to_string()),
        ],
    );
}

// The baseline at the head, with an Arena that answers at once: what a message and a start cost in plumbing.
#[tokio::test]
async fn baseline_table_with_an_arena_that_answers_at_once() {
    let home = tempfile::tempdir().expect("home");
    let project = project();
    let arena = arena(Duration::ZERO, Duration::ZERO).await;
    let s = session(project.path(), home.path(), ASKS, vec![say("From main.")], Some(&arena)).await;
    let seen = arena.received_requests().await.expect("arena requests");
    let first = &s.requests[0];
    assert!(system(first).contains("The person likes short answers."), "Arena's note starts the session");
    assert_eq!(arena_calls(&seen, "/api/code-arena/memories/recall"), 1, "a message that asks something looks it up");
    row(
        "baseline: Arena answers at once",
        &[
            ("system bytes", system(first).len().to_string()),
            ("injected per message", outside_system(first).to_string()),
            ("recall calls", arena_calls(&seen, "/api/code-arena/memories/recall").to_string()),
            ("ms to first request", s.to_first_request.as_millis().to_string()),
            ("ms run", s.total.as_millis().to_string()),
        ],
    );
}

// (b) A message does not wait until a recall has its answer: it goes to the model without it.
#[tokio::test]
async fn a_slow_recall_does_not_hold_the_message() {
    let project = project();
    let arena = arena(Duration::ZERO, NEVER).await;
    // It is asked only by a session that has Arena's list, which a busy machine may give it too late: then once more.
    for _ in 0..20 {
        let home = tempfile::tempdir().expect("home");
        let s = session(project.path(), home.path(), ASKS, vec![say("From main.")], Some(&arena)).await;
        row("b: recall that does not answer", &[("ms to first request", s.to_first_request.as_millis().to_string())]);
        assert!(s.to_first_request < NEVER && !s.requests[0].to_string().contains("Releases are cut from main"));
        if system(&s.requests[0]).contains("The person likes short answers.") {
            break;
        }
    }
    let seen = arena.received_requests().await.expect("arena requests");
    assert!(arena_calls(&seen, "/api/code-arena/memories/recall") > 0, "it was asked");
}

// (c) A message that asks nothing ('yes, continue') makes no request to Arena's recall.
#[tokio::test]
async fn a_yes_continue_makes_no_recall_request() {
    let home = tempfile::tempdir().expect("home");
    let project = project();
    let arena = arena(Duration::ZERO, Duration::ZERO).await;
    session(project.path(), home.path(), "yes, continue", vec![say("ok")], Some(&arena)).await;
    let seen = arena.received_requests().await.expect("arena requests");
    let n = arena_calls(&seen, "/api/code-arena/memories/recall");
    row("c: 'yes, continue'", &[("recall calls", n.to_string())]);
    assert_eq!(n, 0, "'yes, continue' asked Arena to recall");
}

// (d) A session does not wait until Arena has given its memory: it starts without it.
#[tokio::test]
async fn a_slow_start_does_not_hold_the_session() {
    let home = tempfile::tempdir().expect("home");
    let project = project();
    let arena = arena(NEVER, Duration::ZERO).await;
    let s = session(project.path(), home.path(), "hi", vec![say("hello")], Some(&arena)).await;
    row(
        "d: start with an Arena that does not answer",
        &[("ms to first request", s.to_first_request.as_millis().to_string())],
    );
    assert!(s.to_first_request < NEVER && !system(&s.requests[0]).contains("The person likes short answers."));
    let seen = arena.received_requests().await.expect("arena requests");
    assert!(arena_calls(&seen, "/api/code-arena/memories") > 0, "it was asked");
}

/// The fixture's sections: a tag each (the sentence that names it is in the section only) and a heading.
const SECTIONS: &[(&str, &str, &str)] = &[
    ("db", "Database", "TAG-db: the database is Postgres 16; migrations run with sqlx and live in db/migrations."),
    (
        "release",
        "Releases",
        "TAG-release: releases are cut from main by tagging vX.Y.Z; the changelog is edited by hand.",
    ),
    ("tests", "Testing", "TAG-tests: run the suite with cargo nextest run; integration tests need docker compose up."),
    ("auth", "Authentication", "TAG-auth: sign-in uses OIDC with PKCE; session cookies are httpOnly and last 8 hours."),
    (
        "deploy",
        "Deployment",
        "TAG-deploy: deploys go to staging first, then production by a manual approval in the pipeline.",
    ),
    ("log", "Logging", "TAG-log: logs are JSON lines through tracing; never log tokens or email addresses."),
    ("cache", "Caching", "TAG-cache: responses are cached in Redis for 60 seconds, keyed by user and route."),
    ("ui", "Frontend", "TAG-ui: the web app is React with Vite; components live in web/src/components."),
    (
        "ci",
        "Continuous integration",
        "TAG-ci: CI runs fmt, clippy and the tests on every push; a red main blocks merges.",
    ),
    ("style", "Code style", "TAG-style: rustfmt with the repository's config; no unwrap outside tests."),
];

/// 20 queries, two for each section, each labelled with the tag of the section that answers it.
const QUERIES: &[(&str, &str)] = &[
    ("which database engine do we use and where do the migrations go", "db"),
    ("how do I add a schema migration", "db"),
    ("how do we cut a release and tag it", "release"),
    ("who edits the changelog before a release", "release"),
    ("how do I run the test suite", "tests"),
    ("why do the integration tests fail without docker", "tests"),
    ("how does sign-in work and how long does a session last", "auth"),
    ("what protocol does login use", "auth"),
    ("what is the path from staging to production", "deploy"),
    ("who approves a production deploy", "deploy"),
    ("in what format are logs written", "log"),
    ("may I log the user's email address", "log"),
    ("how long are responses cached and where", "cache"),
    ("what keys does the redis cache use", "cache"),
    ("which framework is the web app built with", "ui"),
    ("where do the frontend components live", "ui"),
    ("what checks run on every push", "ci"),
    ("what happens when main is red", "ci"),
    ("is unwrap allowed in the code", "style"),
    ("which formatter settings does the repository use", "style"),
];

/// The sections in a topic file: a MEMORY.md that fits is in the system message whole, and is not given a second time.
fn fixture_memory(project: &Path) {
    let dir = project.join(".remember");
    std::fs::create_dir_all(&dir).expect("folder");
    std::fs::write(dir.join("MEMORY.md"), "# shop\n\nA small service.\n").expect("memory");
    let mut text = String::from("# shop\n");
    for (_, heading, body) in SECTIONS {
        text.push_str(&format!("\n## {heading}\n\n{body}\n"));
    }
    std::fs::write(dir.join("service.md"), text).expect("memory");
}

// (e) Precision at 3 on 20 labelled queries: for how many the section that answers is among the first three that recall
// puts into the message (outside the system message).
#[tokio::test]
async fn recall_picks_the_right_section_for_labelled_queries() {
    let home = tempfile::tempdir().expect("home");
    let project = project();
    fixture_memory(project.path());
    let (mut hits, mut shown, mut chars) = (0usize, 0usize, 0usize);
    let mut at_one = 0usize;
    for (query, want) in QUERIES {
        let s = session(project.path(), home.path(), query, vec![say("ok")], None).await;
        let request = &s.requests[0];
        let injected: String = request["messages"]
            .as_array()
            .expect("messages")
            .iter()
            .filter(|m| m["role"] != "system")
            .map(|m| m["content"].as_str().unwrap_or_default().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        chars += injected.len().saturating_sub(query.len());
        // The tags in the order they appear, the first three.
        let mut found: Vec<(usize, &str)> = SECTIONS
            .iter()
            .filter_map(|(tag, _, _)| injected.find(&format!("TAG-{tag}:")).map(|at| (at, *tag)))
            .collect();
        found.sort();
        let top: Vec<&str> = found.iter().take(3).map(|(_, t)| *t).collect();
        shown += top.len().max(1);
        hits += usize::from(top.contains(want));
        at_one += usize::from(top.first() == Some(want));
    }
    let n = QUERIES.len();
    row(
        "e: precision at 3 over 20 queries",
        &[
            ("queries answered in top 3", format!("{hits}/{n}")),
            ("right section first", format!("{at_one}/{n}")),
            ("sections shown per message", format!("{:.1}", shown as f64 / n as f64)),
            ("injected chars per message", (chars / n).to_string()),
        ],
    );
    assert!(hits * 10 >= n * 8, "the right section was in the top 3 for {hits} of {n} queries; 80% is the aim");
}
