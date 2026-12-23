//! Workflow and Coding mode against the program as people run it: a switch while a turn runs leaves the turn to
//! end as it would, the jobs and the terminals as they were and what is open shared, each mode keeps its own layout,
//! and the look kept for a folder is read kindly: one kept before the modes is the coding layout, and one that is
//! broken or too large is moved aside, the defaults shown and the person told.

#![cfg(unix)]

use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The IDE started on a folder, and a page connected to it.
async fn ide(home: &Path, folder: &Path, gateway: &str) -> (Kill, Page) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    let mut child = c
        .args(["ide", "--no-open", "-C"])
        .arg(folder)
        .env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway)
        .env("ARENA_MODEL", "qwen")
        .stderr(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("runs");
    let stderr = child.stderr.take().expect("stderr");
    let child = Kill(child);
    let url = std::io::BufReader::new(stderr)
        .lines()
        .map_while(Result::ok)
        .find_map(|l| l.split("The IDE: ").nth(1).map(str::to_string))
        .expect("the address");
    let (base, key) = url.split_once("/?k=").expect("key in it");
    let host = base.trim_start_matches("http://");
    let mut r = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
        format!("ws://{host}/ws").as_str(),
    )
    .expect("request");
    r.headers_mut().insert("cookie", format!("code_arena={key}").parse().expect("h"));
    r.headers_mut().insert("origin", base.parse().expect("h"));
    let (page, _) = tokio_tungstenite::connect_async(r).await.expect("the page connects");
    (child, page)
}

/// The next message that is the one waited for; the others are passed over (and kept in `seen`, in order).
async fn until_seen(page: &mut Page, seen: &mut Vec<Value>, is: impl Fn(&Value) -> bool) -> Value {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(30), page.next())
            .await
            .expect("in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(t) = m {
            let v: Value = serde_json::from_str(t.as_str()).expect("json");
            seen.push(v.clone());
            if is(&v) {
                return v;
            }
        }
    }
}

async fn until(page: &mut Page, is: impl Fn(&Value) -> bool) -> Value {
    until_seen(page, &mut Vec::new(), is).await
}

async fn say(page: &mut Page, m: Value) {
    page.send(Message::text(m.to_string())).await.expect("send");
}

/// What the person's last message in a request said.
fn last_persons(body: &Value) -> String {
    let messages = body["messages"].as_array().cloned().unwrap_or_default();
    let Some(m) = messages.iter().rev().find(|m| m["role"] == "user") else { return String::new() };
    match &m["content"] {
        Value::String(s) => s.clone(),
        v => v.to_string(),
    }
}

/// A model that starts a command in the background when asked to start the job, runs one that waits for the gate
/// to open when asked to wait (each once: it is done when the command's result comes back), and says "Done." to
/// anything else.
struct Model;

impl wiremock::Respond for Model {
    fn respond(&self, req: &wiremock::Request) -> wiremock::ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).expect("json");
        let asked = last_persons(&body);
        let stream = |event: Value| {
            wiremock::ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
        };
        let answered = body["messages"].as_array().and_then(|m| m.last()).is_some_and(|m| m["role"] == "tool");
        let call = |command: &str, background: bool| {
            let call = json!([{"index": 0, "id": "c1", "function": {"name": "run_shell",
                "arguments": json!({"command": command, "background": background}).to_string()}}]);
            stream(json!({"choices": [{"delta": {"tool_calls": call}, "finish_reason": "tool_calls"}]}))
        };
        if asked.contains("start the job") && !answered {
            return call("sleep 40", true);
        }
        if asked.contains("wait for the gate") && !answered {
            return call("cat gate", false);
        }
        stream(json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}]}))
    }
}

/// A home whose settings let the session run commands at once, and a trusted folder.
fn setup() -> (tempfile::TempDir, tempfile::TempDir, PathBuf) {
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let settings = json!({"agent.mode": "yolo", "mcp.arenaTools": false, "mcp.coreIntelTools": false,
                          "arena.syncChats": false, "tools.sandbox": "off"});
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let data = home.path().join("data");
    std::fs::create_dir_all(&data).expect("data");
    let trust = json!({"folders": {root.display().to_string(): true}}).to_string();
    std::fs::write(data.join("trust.json"), trust).expect("trust");
    (home, folder, root)
}

/// The jobs as the driver lists them now, by id.
async fn jobs(page: &mut Page) -> Vec<Value> {
    say(page, json!({"type": "jobs"})).await;
    let all = until(page, |v| v["type"] == "jobs").await["items"].as_array().cloned().unwrap_or_default();
    all.into_iter().map(|j| json!({"id": j["id"], "kind": j["kind"], "title": j["title"]})).collect()
}

/// The terminals running, by id.
async fn terms(page: &mut Page) -> Vec<Value> {
    say(page, json!({"type": "terms"})).await;
    let all = until(page, |v| v["type"] == "terms").await["terms"].as_array().cloned().unwrap_or_default();
    all.into_iter().map(|t| t["id"].clone()).collect()
}

async fn state(page: &mut Page) -> Value {
    say(page, json!({"type": "state"})).await;
    until(page, |v| v["type"] == "state").await
}

#[tokio::test]
async fn a_switch_while_a_turn_runs_leaves_the_turn_the_jobs_and_the_terminals_and_each_mode_keeps_its_layout() {
    let gateway = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions")).respond_with(Model).mount(&gateway).await;
    let (home, _folder, root) = setup();
    nix::unistd::mkfifo(&root.join("gate"), nix::sys::stat::Mode::S_IRWXU).expect("the gate");
    let (_child, mut page) = ide(home.path(), &root, &gateway.uri()).await;
    let page = &mut page;
    let first = until(page, |v| v["type"] == "state").await;
    assert_eq!(first["workbench_mode"], "coding", "a folder's first mode");
    let permissions = first["mode"].clone();

    // The coding layout kept, a job started in the background and a terminal opened.
    let coding = json!({"editors": ["a.rs"], "tabs": ["a.rs"], "active": "a.rs", "draft": "next",
                        "dock": {"root": "coding"}, "hidden": [4], "sizes": {"2": 300.0}});
    say(page, json!({"type": "keep_view_state", "state": coding})).await;
    say(page, json!({"type": "send", "text": "start the job"})).await;
    until(page, |v| v["type"] == "turn_end").await;
    say(page, json!({"type": "term_open", "id": 1, "cols": 80, "rows": 24})).await;
    let background = |all: &[Value]| {
        all.iter()
            .filter(|j| j["kind"] == "shell" && j["title"].as_str().is_some_and(|t| t.contains("sleep 40")))
            .count()
    };

    // A turn that waits on the gate: the switch is answered while it runs.
    say(page, json!({"type": "send", "text": "wait for the gate"})).await;
    until(page, |v| v["type"] == "tool_start").await;
    let (jobs_before, terms_before) = (jobs(page).await, terms(page).await);
    assert_eq!(background(&jobs_before), 1, "{jobs_before:?}");
    assert_eq!(terms_before, vec![json!(1)]);
    say(page, json!({"type": "workbench_mode", "mode": "workflow"})).await;
    let mut seen = Vec::new();
    let told = until_seen(page, &mut seen, |v| v["type"] == "workbench_mode" || v["type"] == "turn_end").await;
    assert_eq!(told, json!({"type": "workbench_mode", "mode": "workflow"}), "told before the turn's end");
    assert_eq!(jobs(page).await, jobs_before, "the same jobs, none more");
    assert_eq!(terms(page).await, terms_before, "the same terminals");
    let flow = json!({"workbench_mode": "workflow", "editors": ["a.rs"], "tabs": ["a.rs"], "active": "a.rs",
                      "draft": "next", "dock": {"root": "workflow"}});
    say(page, json!({"type": "keep_view_state", "state": flow})).await;
    let mid = state(page).await;
    assert_eq!((mid["running"].as_bool(), mid["workbench_mode"].as_str()), (Some(true), Some("workflow")));
    assert_eq!(mid["mode"], permissions, "the permission mode is another thing");
    assert_eq!(mid["view_state"]["dock"], json!({"root": "workflow"}));
    assert_eq!(mid["view_layouts"]["coding"]["dock"], json!({"root": "coding"}), "coding's layout stays");
    std::fs::write(root.join("gate"), "open\n").expect("the gate opens");
    let mut seen = Vec::new();
    let end = until_seen(page, &mut seen, |v| v["type"] == "turn_end").await;
    assert_eq!((end["ok"].as_bool(), &end["stopped"]), (Some(true), &Value::Null), "{end}");
    assert_eq!(background(&jobs(page).await), 1, "the job of the turn before runs on, once");
    assert!(seen.iter().any(|v| v["type"] == "text" && v["delta"] == "Done."), "the turn ended as it would");

    // Back in coding: its layout, and what is open as both modes have it.
    say(page, json!({"type": "workbench_mode", "mode": "coding"})).await;
    until(page, |v| v["type"] == "workbench_mode").await;
    let back = state(page).await;
    assert_eq!(back["workbench_mode"], "coding");
    let shared = |v: &Value| json!([v["editors"], v["tabs"], v["active"], v["draft"]]);
    assert_eq!(shared(&back["view_state"]), shared(&coding));
    assert_eq!(back["view_state"]["dock"], coding["dock"]);
    assert_eq!(back["view_state"]["sizes"], coding["sizes"]);
    // No such mode: said, and the mode stays.
    say(page, json!({"type": "workbench_mode", "mode": "zen"})).await;
    let said = until(page, |v| v["type"] == "notice").await;
    assert!(said["text"].as_str().is_some_and(|t| t.contains("not a mode")), "{said}");
    assert_eq!(state(page).await["workbench_mode"], "coding");
}

#[tokio::test]
async fn a_look_kept_before_the_modes_is_coding_and_a_broken_or_huge_one_is_moved_aside_and_said() {
    let gateway = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions")).respond_with(Model).mount(&gateway).await;
    let (home, _folder, root) = setup();
    // Where the folder's look is kept: the one file a keep makes.
    let file = {
        let (_child, mut page) = ide(home.path(), &root, &gateway.uri()).await;
        until(&mut page, |v| v["type"] == "state").await;
        say(&mut page, json!({"type": "keep_view_state", "state": {"draft": "x"}})).await;
        state(&mut page).await;
        let dir = home.path().join("data").join("ide");
        let kept = || -> Vec<PathBuf> {
            let all = std::fs::read_dir(&dir).into_iter().flatten().map_while(Result::ok);
            all.map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect()
        };
        // A folder listed while a file in it is replaced may show neither the old one nor the new.
        let end = std::time::Instant::now() + Duration::from_secs(30);
        while kept().is_empty() && std::time::Instant::now() < end {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let files = kept();
        assert_eq!(files.len(), 1, "{files:?}");
        files[0].clone()
    };
    let bad = file.with_extension("json.bad");
    let first_state = async || {
        let (child, mut page) = ide(home.path(), &root, &gateway.uri()).await;
        let v = until(&mut page, |v| v["type"] == "state").await;
        (child, v)
    };

    // Kept before the modes: flat, no version. It is the coding layout, and nothing is said.
    let old = json!({"editors": ["a.rs"], "dock": {"root": 1}, "hidden": [2], "sizes": {"5": 400.0}});
    std::fs::write(&file, old.to_string()).expect("old");
    let (child, v) = first_state().await;
    assert_eq!((v["workbench_mode"].as_str(), &v["view_state"]), (Some("coding"), &old));
    assert_eq!(v["view_state_problem"], Value::Null);
    drop(child);

    // Broken, and too large (valid, over 1 MiB): moved aside, the defaults shown, and said.
    let huge = json!({"version": 1, "mode": "workflow", "shared": {"draft": "x".repeat(1 << 20)}}).to_string();
    for (text, why) in [("{\"dock\": [", "could not be used"), (huge.as_str(), "larger than 1024 KiB")] {
        std::fs::write(&file, text).expect("kept");
        let (_child, v) = first_state().await;
        assert_eq!((v["workbench_mode"].as_str(), &v["view_state"]), (Some("coding"), &json!({})));
        let said = v["view_state_problem"].as_str().unwrap_or_default();
        assert!(said.contains(why) && said.contains(&bad.display().to_string()), "{said}");
        assert!(!file.exists(), "moved");
        assert_eq!(std::fs::read_to_string(&bad).expect("aside").len(), text.len());
    }
}
