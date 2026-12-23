//! Sub-agents in git worktrees of their own as people run them: `code-arena -p` whose model starts two at once, and
//! `code-arena worktrees`, which shows and removes one that was kept.

use std::path::Path;
use std::process::{Command, Output};

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

fn task(at: usize, prompt: &str) -> Value {
    let args = json!({"description": prompt, "prompt": prompt, "isolation": "worktree"}).to_string();
    json!({"index": at, "id": format!("t{at}"), "function": {"name": "task", "arguments": args}})
}

fn calls(list: Vec<Value>) -> Value {
    json!({"choices": [{"delta": {"tool_calls": list}, "finish_reason": "tool_calls"}]})
}

fn say(text: &str) -> Value {
    json!({"choices": [{"delta": {"content": text}, "finish_reason": "stop"}]})
}

/// Starts two sub-agents in one answer: the first writes one.txt and reports, the second writes two.txt and is then
/// refused by the gateway, for good.
struct Model;

impl Respond for Model {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
        let text = body.to_string();
        let done = body["messages"].as_array().map_or(0, |m| m.iter().filter(|x| x["role"] == "tool").count());
        let write = |file: &str| {
            let args = json!({"path": file, "content": "made\n"}).to_string();
            calls(vec![json!({"index": 0, "id": "w", "function": {"name": "write_file", "arguments": args}})])
        };
        let sub = text.contains("# You are a sub-agent");
        let event = match (sub, text.contains("JOB-ONE"), done) {
            (false, _, 0) => calls(vec![task(0, "JOB-ONE"), task(1, "JOB-TWO")]),
            (false, ..) => say("Both ended."),
            (true, true, 0) => write("one.txt"),
            (true, true, _) => say("Wrote one.txt."),
            (true, false, 0) => write("two.txt"),
            (true, false, _) => {
                return ResponseTemplate::new(400).set_body_json(json!({"error": {"message": "refused"}}));
            }
        };
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git").args(args).current_dir(dir).output().expect("git");
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

fn program(home: &Path, args: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    c.args(args).output().expect("runs")
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

#[tokio::test(flavor = "multi_thread")]
async fn one_is_put_back_and_one_that_failed_is_kept_shown_and_removed() {
    let project = tempfile::tempdir().expect("project");
    git(project.path(), &["init", "-q"]);
    git(project.path(), &["config", "user.email", "t@example.com"]);
    git(project.path(), &["config", "user.name", "T"]);
    std::fs::write(project.path().join("README.md"), "Two files.\n").expect("write");
    git(project.path(), &["add", "."]);
    git(project.path(), &["commit", "-qm", "start"]);
    let gateway = MockServer::start().await;
    Mock::given(path("/v1/chat/completions")).respond_with(Model).mount(&gateway).await;
    let home = tempfile::tempdir().expect("home");
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home.path()).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    let out = c
        .args(["-p", "make the two files", "--mode", "auto-edit", "-C"])
        .arg(project.path())
        .env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway.uri())
        .env("ARENA_MODEL", "qwen")
        .output()
        .expect("runs");
    assert!(text(&out).contains("Both ended."), "{}", text(&out));
    let asked = gateway.received_requests().await.expect("requests");
    let told = String::from_utf8_lossy(&asked.last().expect("asked").body).into_owned();
    assert!(told.contains("From its worktree 1 file was put back into the folder: one.txt."), "{told}");
    assert!(told.contains("What it changed is not in the folder. Its worktree is kept"), "{told}");
    assert!(project.path().join("one.txt").exists() && !project.path().join("two.txt").exists());

    // Kept under the one folder of a portable copy, where the program finds it again.
    let shown = text(&program(home.path(), &["worktrees"]));
    assert!(shown.contains("JOB-TWO") && !shown.contains("JOB-ONE"), "{shown}");
    assert!(shown.contains("Not in the folder as they are here: two.txt"), "{shown}");
    let tree = shown.lines().next().expect("a line").to_string();
    assert!(Path::new(&tree).join("two.txt").exists(), "{tree}");
    let refused = program(home.path(), &["worktrees", "remove", &tree]);
    assert!(!refused.status.success() && text(&refused).contains("as they are there: 1"), "{}", text(&refused));
    let removed = program(home.path(), &["worktrees", "remove", &tree, "--force"]);
    assert!(removed.status.success(), "{}", text(&removed));
    assert!(!Path::new(&tree).exists());
    let list = Command::new("git").args(["worktree", "list"]).current_dir(project.path()).output().expect("git");
    assert_eq!(String::from_utf8_lossy(&list.stdout).lines().count(), 1);
}
