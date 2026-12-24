//! The two clients of `sdk/` against the program itself: a run is started, its events are read, the session is gone on
//! with, and a run is stopped. Their own tests have a stand-in for the program; here it is the lines as they really are.
//! Unix only: Python and Node are where the build image and CI have them, and a machine without one skips its half.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

/// Reads a file when it is asked to, then says what the person said; "wait" is answered after a long time.
struct Model;

impl Respond for Model {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
        let last = body["messages"].as_array().and_then(|m| m.last()).cloned().unwrap_or_default();
        let said = last["content"].as_str().unwrap_or_default();
        let ev = if last["role"] == "tool" {
            json!({"choices": [{"delta": {"content": "It says hi."}, "finish_reason": "stop"}]})
        } else if said.contains("make b.txt") {
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c2", "function": {
                "name": "write_file", "arguments": "{\"path\":\"b.txt\",\"content\":\"new\"}"}}]}, "finish_reason": "tool_calls"}]})
        } else if said.contains("read a.txt") {
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c1", "function": {
                "name": "read_file", "arguments": "{\"path\":\"a.txt\"}"}}]}, "finish_reason": "tool_calls"}]})
        } else {
            // The person's messages: where a browser is installed, a note of the program's own is among them.
            let persons = |m: &&Value| {
                m["role"] == "user" && !m["content"].as_str().is_some_and(|c| c.starts_with("(Code Arena:"))
            };
            let turns = body["messages"].as_array().map_or(0, |m| m.iter().filter(persons).count());
            json!({"choices": [{"delta": {"content": format!("Turn {turns}.")}, "finish_reason": "stop"}]})
        };
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {ev}\n\ndata: [DONE]\n\n"))
            .set_delay(if said.contains("wait") { Duration::from_secs(300) } else { Duration::ZERO })
    }
}

fn sdk(file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk").join(file)
}

/// Runs the same story with a client, and gives what it printed: one JSON object.
async fn story(mut client: Command) -> Value {
    let gateway = MockServer::start().await;
    Mock::given(path("/v1/chat/completions")).respond_with(Model).mount(&gateway).await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    std::fs::write(folder.path().join("a.txt"), "hi\n").expect("file");
    client
        .current_dir(folder.path())
        .env("CODE_ARENA_PROGRAM", env!("CARGO_BIN_EXE_code-arena"))
        .env("CODE_ARENA_HOME", home.path())
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway.uri())
        .env("ARENA_MODEL", "qwen")
        .env_remove("ARENA_MCP_URL")
        .env_remove("CODE_ARENA_MODE");
    let o = tokio::task::spawn_blocking(move || client.output()).await.expect("joined").expect("the client runs");
    let said = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(o.status.success(), "{said}\n{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(std::fs::read_to_string(folder.path().join("b.txt")).ok().as_deref(), Some("new"), "{said}");
    serde_json::from_str(said.trim()).expect("one object")
}

fn holds(v: &Value) {
    let kinds: Vec<&str> = v["kinds"].as_array().expect("kinds").iter().filter_map(Value::as_str).collect();
    assert_eq!(kinds.first(), Some(&"start"), "{v}");
    for kind in ["tool_start", "tool_end", "text", "step_end"] {
        assert!(kinds.contains(&kind), "{kind}: {v}");
    }
    assert_eq!((&v["format"], &v["tool"]), (&json!(1), &json!("read_file a.txt")), "{v}");
    assert_eq!(v["first"], json!(["completed", 0, "It says hi."]), "{v}");
    assert_eq!(v["second"], json!(["completed", 0, "Turn 2."]), "the session goes on: {v}");
    assert_eq!(v["same"], json!(true), "{v}");
    assert_eq!(v["asks"], json!(["needs_decision", 3, "write_file b.txt"]), "{v}");
    assert_eq!(v["allowed"], json!(["completed", 0]), "the call that was allowed once runs: {v}");
    assert_eq!(v["all"], json!(["completed", 0, "Turn 1."]), "the program takes the options: {v}");
    assert_eq!(v["stopped"], json!(["stopped", 143]), "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_python_client_follows_a_session_of_the_program_and_stops_a_run() {
    if !Command::new("python3").arg("--version").output().is_ok_and(|o| o.status.success()) {
        eprintln!("skipped: no python3 here");
        return;
    }
    let code = r#"
import json, tempfile
import code_arena as c
kinds = {c.Start: "start", c.Text: "text", c.ToolStart: "tool_start", c.ToolEnd: "tool_end", c.StepEnd: "step_end"}
talk = c.Session(mode="plan")
run = talk.start("read a.txt")
events = list(run)
first = run.wait()
second = talk.start("and again").wait()
asks = c.start("make b.txt", mode="ask")
asks = asks.wait()
call = asks.needs_decision[0]
allowed = c.start("make b.txt", mode="ask", resume=asks.session, allow_once=call).wait()
every = c.start("hello", folder=".", add_dirs=[tempfile.gettempdir()], mode="plan", model="qwen", thinking="off",
    only_tools=["read_file", "grep"], max_turns=5, max_seconds=100).wait()
halt = talk.start("wait")
next(iter(halt))
halt.stop()
last = halt.wait()
print(json.dumps({
    "kinds": [kinds.get(type(e), "other") for e in events], "format": events[0].format,
    "tool": next(e.name + " " + e.subject for e in events if isinstance(e, c.ToolEnd)),
    "first": [first.exit_reason, first.code, first.result], "second": [second.exit_reason, second.code, second.result],
    "same": first.session == second.session == talk.id, "stopped": [last.exit_reason, last.code],
    "asks": [asks.exit_reason, asks.code, call.tool + " " + call.subject], "allowed": [allowed.exit_reason, allowed.code],
    "all": [every.exit_reason, every.code, every.result]}))
"#;
    let mut c = Command::new("python3");
    c.args(["-B", "-c", code]).env("PYTHONPATH", sdk("python"));
    holds(&story(c).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_typescript_client_follows_a_session_of_the_program_and_stops_a_run() {
    // Whether this Node reads TypeScript as it is.
    let reads = Command::new("node")
        .args(["-e", "process.exit(process.features.typescript ? 0 : 1)"])
        .output()
        .is_ok_and(|o| o.status.success());
    if !reads {
        eprintln!("skipped: no Node here that reads TypeScript");
        return;
    }
    let code = r#"
const { Session, start } = await import(process.env.CLIENT);
const talk = new Session({ mode: "plan" });
const run = talk.start("read a.txt");
const events = [];
for await (const e of run) events.push(e);
const first = await run.end();
const second = await talk.start("and again").end();
const asks = await start("make b.txt", { mode: "ask" }).end();
const call = asks.needsDecision[0];
const allowed = await start("make b.txt", { mode: "ask", resume: asks.session, allowOnce: call }).end();
const every = await start("hello", { folder: ".", addDirs: [process.env.CODE_ARENA_HOME], mode: "plan", model: "qwen",
  thinking: "off", onlyTools: ["read_file", "grep"], maxTurns: 5, maxSeconds: 100 }).end();
const halt = talk.start("wait");
for await (const _ of halt) break;
await halt.stop();
const last = await halt.end();
const tool = events.find((e) => e.type === "tool_end");
console.log(JSON.stringify({
  kinds: events.map((e) => e.type), format: events[0].format, tool: `${tool.name} ${tool.subject}`,
  first: [first.exitReason, first.code, first.result], second: [second.exitReason, second.code, second.result],
  same: first.session === second.session && talk.id === first.session, stopped: [last.exitReason, last.code],
  asks: [asks.exitReason, asks.code, `${call.tool} ${call.subject}`], allowed: [allowed.exitReason, allowed.code],
  all: [every.exitReason, every.code, every.result],
}));
"#;
    let mut c = Command::new("node");
    c.args(["--disable-warning=ExperimentalWarning", "--input-type=module", "-e", code]);
    c.env("CLIENT", sdk("typescript/code-arena.ts").canonicalize().expect("the client"));
    holds(&story(c).await);
}
