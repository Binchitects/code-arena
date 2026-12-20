//! Steps run at once (`run_steps`) as people run them: a worker's check runs only once the session's policy and the
//! person allow it, and the git calls that make its worktree run none of the repository's hooks. Unix only: the checks
//! and the hook are shell commands.
#![cfg(unix)]

use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

fn sse(event: Value) -> String {
    format!("data: {event}\n\ndata: [DONE]\n\n")
}

fn call(id: &str, name: &str, args: Value) -> Value {
    json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": id, "function": {"name": name, "arguments": args.to_string()}}]}, "finish_reason": "tool_calls"}]})
}

fn say(text: &str) -> Value {
    json!({"choices": [{"delta": {"content": text}, "finish_reason": "stop"}]})
}

/// A model that plans a step to read and a step that makes b.txt with `check`, runs them at once, and whose worker
/// writes b.txt and then runs the check.
struct Model {
    check: String,
}

impl Respond for Model {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
        let text = body.to_string();
        let tools_done =
            body["messages"].as_array().map(|m| m.iter().filter(|x| x["role"] == "tool").count()).unwrap_or(0);
        let ev = if text.contains("# You are a sub-agent") && text.contains("Carry out step 1") {
            say("Step 1: the README names b.txt.")
        } else if text.contains("# You are a sub-agent") {
            match tools_done {
                0 => call("w", "write_file", json!({"path": "b.txt", "content": "made by the worker\n"})),
                1 => call("c", "run_shell", json!({"command": self.check})),
                _ => say("Wrote b.txt; its check ran."),
            }
        } else {
            match tools_done {
                0 => call(
                    "p",
                    "plan",
                    json!({"title": "Two", "steps": [{"title": "Read the README"}, {"title": "Make b.txt", "files": ["b.txt"], "check": self.check}]}),
                ),
                1 => call("r", "run_steps", json!({"steps": [1, 2]})),
                _ => say("The steps ran."),
            }
        };
        ResponseTemplate::new(200).insert_header("content-type", "text/event-stream").set_body_string(sse(ev))
    }
}

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git").args(args).current_dir(dir).output().expect("git");
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

/// A repository with one commit.
fn project() -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("project");
    git(project.path(), &["init", "-q"]);
    git(project.path(), &["config", "user.email", "t@example.com"]);
    git(project.path(), &["config", "user.name", "T"]);
    std::fs::write(project.path().join("README.md"), "Make b.txt.\n").expect("w");
    git(project.path(), &["add", "."]);
    git(project.path(), &["commit", "-qm", "start"]);
    project
}

/// `code-arena -p` in `mode`, with the person's kept rules: what it printed, and what the gateway was asked. `code`:
/// the exit code it must end with (0, or 5 where a step is left blocked: a run nobody answers questions a plan left
/// with only blocked steps once, and then ends at them as blocked).
async fn run(project: &Path, mode: &str, check: &str, permissions: Value, code: i32) -> (String, Vec<String>) {
    let gateway = MockServer::start().await;
    Mock::given(path("/v1/chat/completions")).respond_with(Model { check: check.into() }).mount(&gateway).await;
    let home = tempfile::tempdir().expect("home");
    std::fs::create_dir_all(home.path().join("config")).expect("config");
    std::fs::write(home.path().join("config/settings.json"), json!({"permissions": permissions}).to_string())
        .expect("settings");
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home.path()).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    let out = c
        .args(["-p", "do the two steps", "--mode", mode, "-C"])
        .arg(project)
        .env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway.uri())
        .env("ARENA_MODEL", "qwen")
        .output()
        .expect("runs");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(out.status.code(), Some(code), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    let asked = gateway.received_requests().await.expect("requests");
    (stdout, asked.iter().map(|r| String::from_utf8_lossy(&r.body).to_string()).collect())
}

fn no_worktree_but_the_project(project: &Path) {
    let wt = Command::new("git").args(["worktree", "list"]).current_dir(project).output().expect("git");
    assert_eq!(String::from_utf8_lossy(&wt.stdout).lines().count(), 1, "{}", String::from_utf8_lossy(&wt.stdout));
}

// In auto-edit a command asks, and `-p` cannot ask: the check is not run, its worker never starts, and the step is
// blocked with why.
#[tokio::test]
async fn in_auto_edit_with_no_rule_a_check_that_cannot_be_asked_about_never_runs() {
    let project = project();
    let marker = project.path().join("ran");
    let check = format!("touch {}", marker.display());
    let (stdout, asked) = run(project.path(), "auto-edit", &check, json!({"allow": [], "deny": []}), 5).await;
    assert!(stdout.contains("The steps ran."), "{stdout}");
    assert!(!marker.exists(), "the check ran");
    assert!(!project.path().join("b.txt").exists(), "nothing was merged");
    assert!(!asked.iter().any(|b| b.contains("Carry out step 2")), "the worker started");
    let told = asked.last().expect("last");
    assert!(
        told.contains(&format!(
            "Step 2 (Make b.txt): blocked. Its check `{check}` was not run: this run cannot ask, and run_shell asks in auto-edit mode"
        )),
        "{told}"
    );
    assert!(told.contains("Step 1 (Read the README): done."), "{told}");
    no_worktree_but_the_project(project.path());
}

// Yolo runs commands unasked, but not past a kept deny rule: not by the worker, and not by the check's run again on
// what the worker left.
#[tokio::test]
async fn a_check_a_kept_rule_refuses_never_runs_even_in_yolo() {
    let project = project();
    let marker = project.path().join("ran");
    let check = format!("touch {}", marker.display());
    let (_, asked) = run(project.path(), "yolo", &check, json!({"allow": [], "deny": ["run_shell(touch *)"]}), 5).await;
    assert!(!marker.exists(), "the check ran");
    assert!(!asked.iter().any(|b| b.contains("Carry out step 2")), "the worker started");
    let told = asked.last().expect("last");
    assert!(told.contains(&format!("Its check `{check}` was not run: a kept rule refuses it")), "{told}");
    no_worktree_but_the_project(project.path());
}

// A check a kept rule allows runs, its change merges, and making and removing its worktree ran no hook of the
// repository's.
#[tokio::test]
async fn an_allowed_check_runs_and_the_worktree_runs_no_hook() {
    let project = project();
    let hooked = project.path().join("hooked");
    let hook = project.path().join(".git/hooks/post-checkout");
    std::fs::write(&hook, format!("#!/bin/sh\ntouch {}\n", hooked.display())).expect("hook");
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    let (_, asked) = run(
        project.path(),
        "auto-edit",
        "test -f b.txt",
        json!({"allow": ["run_shell(test -f b.txt)"], "deny": []}),
        0,
    )
    .await;
    assert_eq!(std::fs::read_to_string(project.path().join("b.txt")).expect("merged"), "made by the worker\n");
    let told = asked.last().expect("last");
    assert!(told.contains("its check `test -f b.txt` passed, and merged"), "{told}");
    assert!(!hooked.exists(), "the post-checkout hook ran");
    no_worktree_but_the_project(project.path());
}
