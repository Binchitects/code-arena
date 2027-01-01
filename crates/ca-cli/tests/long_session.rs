//! A long session as the real binary runs it, at windows of 16,384, 32,768 and 131,072 tokens, with a server that has
//! long instructions and many tools, over a scripted model (nothing live). Every request stays within the window,
//! compactions are few and apart, what was found early and the files worked on are still there at the end, the
//! server's opening note is in every request, and between compactions a request begins with the one before it, byte
//! for byte, but for the old results Code Arena says it condensed or cleared. Run with `--nocapture` for the numbers.

use std::process::Command;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use wiremock::matchers::{any, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

/// The calls the model makes before it answers.
const STEPS: usize = 80;
const SERVER_TOOLS: usize = 200;
const NOTE: &str = "(Code Arena: stock joined.";
const FINDING: &str = "FINDING-7: the offset in the lexer is off by one";
const PLAN_STEP: &str = "Repair the span arithmetic";
/// The step that calls one of the server's tools, which loads it: the one change of the tools sent.
const LOADS_AT: usize = 4;

/// The model: a scripted step per request, and for a summary request a summary of what that request holds.
struct Model {
    window: u64,
    at: Mutex<usize>,
    seen: Arc<Mutex<Vec<(bool, String)>>>,
}

fn sse(delta: Value, finish: &str) -> ResponseTemplate {
    let event = json!({"choices": [{"delta": delta, "finish_reason": finish}]});
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
}

/// What the model says with a step: about a fortieth of the window, no two the same.
fn words(window: u64, step: usize) -> String {
    let most = (window as f64 * 3.5 / 40.0) as usize;
    let mut s = format!("Step {step}.");
    let mut i = 0;
    while s.len() < most {
        s.push_str(&format!(" w{step}x{i}"));
        i += 1;
    }
    s
}

fn call_of(step: usize) -> (&'static str, Value) {
    match step {
        0 => ("read_file", json!({"path": "finding.txt"})),
        1 => ("plan", json!({"title": "Lexer", "steps": [{"title": PLAN_STEP, "check": "read the spans"}]})),
        2 => ("write_file", json!({"path": "early_change.rs", "content": "pub fn early() {}\n"})),
        LOADS_AT => ("mcp__stock__stock_tool_007", json!({"shelf": "a"})),
        n if n % 17 == 0 => ("write_file", json!({"path": format!("out_{n}.txt"), "content": "done\n"})),
        n => (
            "read_file",
            json!({"path": format!("module_{}.rs", n % 8), "offset": 1 + (n % 7) * 30, "limit": 150 + n % 11}),
        ),
    }
}

impl Respond for Model {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let raw = String::from_utf8(r.body.clone()).expect("utf-8");
        let body: Value = serde_json::from_str(&raw).expect("json");
        let summary = body["tool_choice"] == "none";
        self.seen.lock().expect("lock").push((summary, raw));
        if summary {
            // As a model does: what it was given to summarize, kept by name. Nothing it was not given.
            let found = body["messages"]
                .as_array()
                .expect("messages")
                .iter()
                .filter_map(|m| m["content"].as_str())
                .any(|c| c.contains(FINDING));
            let kept = if found { format!("- {FINDING}\n") } else { String::new() };
            let text = format!(
                "## Next steps (in order)\n- read on\n## Critical context\n{kept}## Goal\n- repair the lexer\n## Progress\n{}",
                "- a module was read and noted\n".repeat(12)
            );
            return sse(json!({"content": text}), "stop");
        }
        let mut at = self.at.lock().expect("lock");
        let step = *at;
        *at += 1;
        if step >= STEPS {
            return sse(json!({"content": "The lexer is repaired."}), "stop");
        }
        let (name, args) = call_of(step);
        let mut text = words(self.window, step);
        if step == 3 {
            text = format!("I note it: {FINDING}.\n{text}");
        }
        let call =
            json!({"index": 0, "id": format!("c{step}"), "function": {"name": name, "arguments": args.to_string()}});
        sse(json!({"content": text, "tool_calls": [call]}), "tool_calls")
    }
}

/// A server over HTTP with long instructions and many tools.
struct Mcp;

impl Respond for Mcp {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let b: Value = serde_json::from_slice(&r.body).unwrap_or(Value::Null);
        let answer = |result: Value| {
            ResponseTemplate::new(200).set_body_json(json!({"jsonrpc": "2.0", "id": b["id"], "result": result}))
        };
        match (r.method.as_str(), b["method"].as_str()) {
            ("POST", Some("initialize")) => {
                let rules: String = (1..=150)
                    .map(|i| format!("Rule {i:03}: ask the warehouse before you move stock, and write down why.\n\n"))
                    .collect();
                answer(json!({"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                    "serverInfo": {"name": "stock"}, "instructions": rules}))
            }
            ("POST", Some("tools/list")) => {
                let tools: Vec<Value> = (1..=SERVER_TOOLS)
                    .map(|i| json!({"name": format!("stock_tool_{i:03}"),
                        "description": format!("Moves the stock of shelf {i} from one warehouse to another and says what was moved."),
                        "inputSchema": {"type": "object", "properties": {"shelf": {"type": "string"}}}}))
                    .collect();
                answer(json!({"tools": tools}))
            }
            ("POST", Some("tools/call")) => answer(json!({"content": [{"type": "text", "text": "shelf a: 3 boxes"}]})),
            ("GET", _) => ResponseTemplate::new(405),
            _ => ResponseTemplate::new(202),
        }
    }
}

/// The tokens a request holds, counted as Code Arena counts them before an engine says otherwise.
fn tokens(body: &Value) -> u64 {
    let len = |v: &Value| v.as_str().map_or(0, str::len);
    let mut chars = 0;
    for (i, m) in body["messages"].as_array().expect("messages").iter().enumerate() {
        chars += len(&m["content"]);
        if i > 0 {
            chars += 12;
        }
        for c in m["tool_calls"].as_array().into_iter().flatten() {
            chars += len(&c["function"]["name"]) + len(&c["function"]["arguments"]) + 30;
        }
    }
    for t in body["tools"].as_array().into_iter().flatten() {
        let f = &t["function"];
        chars += len(&f["name"]) + len(&f["description"]) + f["parameters"].to_string().len() + 30;
    }
    (chars as f64 / 3.5).ceil() as u64
}

struct Run {
    /// (whether it asks for a summary, the bytes sent)
    requests: Vec<(bool, String)>,
}

/// The characters of what every request says of the system it runs on: its name, the shell and the project folder's
/// path. More than any system CI runs has of its own (Windows some 90, 33 of them the shell's path; macOS some 80), so
/// that a small window is measured alike on each. Measured on Linux at 16,384: 13 summaries up to 94, 14 at 99, 15 at
/// 109 to 139, 17 at 149.
const SAID_OF_THE_SYSTEM: usize = 100;

/// The name of a folder in `temp` whose path makes them that many.
fn filler(temp: &std::path::Path) -> String {
    let real = temp.canonicalize().expect("real");
    let path = real.to_string_lossy().trim_start_matches(r"\\?\").chars().count();
    let said = std::env::consts::OS.len() + ca_tools::shell_for(None).0.chars().count() + path + 1;
    "p".repeat(SAID_OF_THE_SYSTEM.saturating_sub(said).max(1))
}

async fn run(window: u64) -> Run {
    let server = MockServer::start().await;
    Mock::given(any()).respond_with(Mcp).mount(&server).await;
    let gateway = MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    Mock::given(path("/v1/chat/completions"))
        .respond_with(Model { window, at: Mutex::new(0), seen: seen.clone() })
        .mount(&gateway)
        .await;
    let home = tempfile::tempdir().expect("home");
    std::fs::create_dir_all(home.path().join("config")).expect("config");
    // No browser: its tools and their note are there only where one is installed, and the counts below are for the
    // same requests on every machine.
    let settings = json!({"agent.context": window, "agent.persistence": false, "mcp.coreIntelTools": false, "browser.enabled": false,
        "mcpServers": {"stock": {"url": server.uri()}}});
    std::fs::write(home.path().join("config/settings.json"), settings.to_string()).expect("settings");
    let temp = tempfile::tempdir().expect("project");
    let project = temp.path().join(filler(temp.path()));
    std::fs::create_dir_all(project.join(".git")).expect("a repository");
    std::fs::write(project.join("finding.txt"), format!("{FINDING}\n")).expect("a file");
    for n in 0..8 {
        let body: String =
            (1..=400).map(|i| format!("module {n} line {i:04}: let value_{i} = compute({i}) + offset;\n")).collect();
        std::fs::write(project.join(format!("module_{n}.rs")), body).expect("a file");
    }
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home.path()).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    let out = c
        .args(["-p", "repair the lexer", "--mode", "yolo", "--output", "json", "-C"])
        .arg(&project)
        // No screen of the person's, on any machine: `screenshot` is offered where there is one.
        .env("SSH_CONNECTION", "x")
        .env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway.uri())
        .env("ARENA_MODEL", "qwen")
        .output()
        .expect("runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{window}: {stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    assert!(stdout.contains("The lexer is repaired."), "{window}: {stdout}");
    let requests = seen.lock().expect("lock").clone();
    Run { requests }
}

/// Whether a message was rewritten in a way Code Arena says it does between compactions.
fn said_rewrite(now: &Value) -> bool {
    now["role"] == "tool"
        && now["content"].as_str().is_some_and(|c| c.starts_with("(Cleared") || c.starts_with("(Summarised"))
}

fn names(body: &Value) -> Vec<&str> {
    body["tools"].as_array().into_iter().flatten().filter_map(|t| t["function"]["name"].as_str()).collect()
}

/// All the checks of one window: `most` summaries at most, and `most_passes` requests at most that rewrite an older
/// result of the one before (each makes an engine read the request again from there).
async fn check(window: u64, most: usize, most_passes: usize) {
    let run = run(window).await;
    let reserve = 4_096.min(window / 8);
    let (mut main, mut summaries, mut rewrites, mut biggest, mut biggest_summary) = (0, 0, 0, 0, 0);
    let (mut since, mut gaps) = (0, Vec::new());
    // The farthest from the end of the request before that a rewrite began, in messages.
    let mut deepest = 0;
    let mut previous: Option<Value> = None;
    let mut last = Value::Null;
    // Across compactions too: the system prompt and the note never change, the tools only by the one loaded.
    let (mut systems, mut tool_blocks, mut said_notes) = (Vec::new(), Vec::new(), Vec::new());
    let keep = |all: &mut Vec<String>, one: String| {
        if !all.contains(&one) {
            all.push(one);
        }
    };
    for (summary, raw) in &run.requests {
        let body: Value = serde_json::from_str(raw).expect("json");
        assert_eq!(&serde_json::to_string(&body).expect("json"), raw, "read back, the bytes sent");
        let holds = tokens(&body);
        let answer = body["max_tokens"].as_u64().unwrap_or(0);
        if *summary {
            assert!(holds + answer <= window, "{window}: a summary request of {holds} + {answer} tokens");
            biggest_summary = biggest_summary.max(holds + answer);
            summaries += 1;
            gaps.push(since);
            since = 0;
            previous = None;
            continue;
        }
        assert!(holds <= window - reserve, "{window}: request {main} holds {holds}, past {}", window - reserve);
        assert!(holds + answer <= window, "{window}: request {main} holds {holds} + {answer}");
        biggest = biggest.max(holds);
        let messages = body["messages"].as_array().expect("messages");
        let notes = messages.iter().filter(|m| m["content"].as_str().is_some_and(|c| c.starts_with(NOTE))).count();
        assert_eq!(notes, 1, "{window}: request {main} has the server's note {notes} times");
        keep(&mut systems, messages[0].to_string());
        keep(&mut tool_blocks, body["tools"].to_string());
        assert_eq!(tool_blocks.len(), 1 + usize::from(main > LOADS_AT), "{window}: request {main}: the tools");
        for m in messages.iter().filter(|m| m["content"].as_str().is_some_and(|c| c.starts_with(NOTE))) {
            keep(&mut said_notes, m.to_string());
        }
        if let Some(prev) = &previous {
            let before = prev["messages"].as_array().expect("messages");
            assert_eq!(before[0], messages[0], "{window}: request {main}: the system prompt changed");
            if main == LOADS_AT + 1 {
                assert!(names(&body).contains(&"mcp__stock__stock_tool_007"), "{window}: loaded: {:?}", names(&body));
            } else {
                assert_eq!(prev["tools"].to_string(), body["tools"].to_string(), "{window}: request {main}: tools");
            }
            let rest = |v: &Value| {
                let mut v = v.clone();
                v["messages"] = Value::Null;
                v["tools"] = Value::Null;
                v.to_string()
            };
            assert_eq!(rest(prev), rest(&body), "{window}: request {main}: another field changed");
            assert!(messages.len() > before.len(), "{window}: request {main} is shorter with no compaction");
            let mut rewritten = false;
            for (i, (was, now)) in before.iter().zip(messages).enumerate() {
                if serde_json::to_string(was).ok() != serde_json::to_string(now).ok() {
                    assert!(said_rewrite(now), "{window}: request {main}, message {i}: {was}\nbecame {now}");
                    if !rewritten {
                        deepest = deepest.max(before.len() - i);
                    }
                    rewritten = true;
                }
            }
            rewrites += usize::from(rewritten);
        }
        previous = Some(body.clone());
        last = body;
        main += 1;
        since += 1;
    }
    let said: Vec<&str> =
        last["messages"].as_array().expect("messages").iter().skip(1).filter_map(|m| m["content"].as_str()).collect();
    let said = said.join("\n");
    println!(
        "window {window}: {main} requests, the biggest {biggest} tokens (limit {}); {summaries} summaries, the biggest {biggest_summary} tokens with its answer; requests between them {gaps:?}; {rewrites} passes of rewritten results, the farthest {deepest} messages from the end",
        window - reserve
    );
    // The calls, the answer, and the answer again after Code Arena asks for the plan left open.
    assert_eq!(main, STEPS + 2, "{window}");
    assert_eq!((systems.len(), said_notes.len()), (1, 1), "{window}: the system prompt and the note, byte for byte");
    assert!(summaries >= 1, "{window}: the session was long enough to compact");
    assert!(summaries <= most, "{window}: {summaries} summaries, over {most}");
    assert!(rewrites <= most_passes, "{window}: {rewrites} passes of rewritten results, over {most_passes}");
    // The first is the requests before the first summary; each after it, those between two.
    assert!(gaps.iter().skip(1).all(|&g| g >= 3), "{window}: compactions with hardly a step between: {gaps:?}");
    assert!(said.contains(FINDING), "{window}: what was found early: {said}");
    // The plan goes with the summary itself, not only with the reminders that follow.
    let summary = last["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .filter_map(|m| m["content"].as_str())
        .find(|c| c.contains("<read-files>"))
        .unwrap_or("");
    assert!(summary.contains(PLAN_STEP), "{window}: the plan with the summary: {summary}");
    let list = |open: &str, close: &str| {
        said.split_once(open).and_then(|(_, r)| r.split_once(close)).map_or("", |(l, _)| l).to_string()
    };
    let read = list("<read-files>", "</read-files>");
    let changed = list("<modified-files>", "</modified-files>");
    assert!(read.contains("finding.txt") && read.contains("module_"), "{window}: files read: {read}");
    assert!(changed.contains("early_change.rs"), "{window}: files changed: {changed}");
}

#[tokio::test]
async fn a_long_session_at_16k() {
    // 15 was measured, with no room to spare: the built-in `when-to-commit` skill's line in the system prompt (a few
    // tokens of a window this small) makes it 16; on Windows' runner, whose paths are longer, it is one more.
    check(16_384, if cfg!(windows) { 17 } else { 16 }, 30).await;
}

#[tokio::test]
async fn a_long_session_at_32k() {
    check(32_768, 7, 60).await;
}

#[tokio::test]
async fn a_long_session_at_131k() {
    check(131_072, 5, 32).await;
}
