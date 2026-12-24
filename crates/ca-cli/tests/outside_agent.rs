//! `code-arena -p` whose model hands a task to an agent done by another program: named by the person's own settings
//! only, run in the sandbox where there is one, its change put back.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

/// Changes a.txt when it may, then tries to write in the home and to read a secret there, and says what came of it.
const HELPER: &str = r#"#!/bin/sh
up() { printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":%s}}\n' "$1"; }
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/^{"id":\([0-9][0-9]*\),.*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1}}\n' "$id" ;;
    *'"method":"session/new"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"s1"}}\n' "$id" ;;
    *'"method":"session/prompt"'*)
      printf '%s\n' '{"jsonrpc":"2.0","id":"p","method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"t","title":"t","kind":"edit","rawInput":{"path":"a.txt"}},"options":[{"optionId":"yes","name":"y","kind":"allow_once"},{"optionId":"no","name":"n","kind":"reject_once"}]}}'
      IFS= read -r answer
      case "$answer" in *'"yes"'*) echo helped > a.txt ;; esac
      wrote=no; { echo x > "$HOME/escaped"; } 2>/dev/null && wrote=yes
      own=no; { echo x > "$HOME/.helper/kept"; } 2>/dev/null && own=yes
      read=no; grep -q top-secret "$HOME/.ssh/id_test" 2>/dev/null && read=yes
      # The folder itself, beside the home, and what git runs of its own.
      p="$HOME/../proj"; folder=no
      { echo x > "$p/direct"; } 2>/dev/null && folder=yes
      { echo x > "$p/.git/hooks/post-commit"; } 2>/dev/null && folder=hooks
      { echo x >> "$p/.git/config"; } 2>/dev/null && folder=config
      keys=$(env | grep -c -e sk-test-only -e ^ARENA_ -e ^CODE_ARENA_)
      up "{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"keys=$keys escaped=$wrote own=$own secret=$read folder=$folder\"}}"
      printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id" ;;
  esac
done
"#;

struct Model;
impl Respond for Model {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
        let done = body["messages"].as_array().is_some_and(|m| m.iter().any(|x| x["role"] == "tool"));
        let choice = if done {
            json!({"delta": {"content": "Handed on."}, "finish_reason": "stop"})
        } else {
            let args = json!({"description": "a job", "prompt": "Change a.txt.", "agent": "hand"}).to_string();
            json!({"delta": {"tool_calls": [{"index": 0, "id": "t", "function": {"name": "task", "arguments": args}}]},
                "finish_reason": "tool_calls"})
        };
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {}\n\ndata: [DONE]\n\n", json!({"choices": [choice]})))
    }
}

struct Place {
    _dir: tempfile::TempDir,
    base: PathBuf,
    gateway: MockServer,
}

fn write(at: &Path, text: &str) {
    std::fs::create_dir_all(at.parent().expect("parent")).expect("mkdir");
    std::fs::write(at, text).expect("write");
}

const AGENT: &str = "---\ndescription: Hands on\napp: helper\n---\n";

impl Place {
    /// `persons`: the person's settings name the helper; else the project's do. The agent's file is the person's.
    async fn new(persons: bool, sandbox: &str) -> Place {
        // Not under /tmp, which a sandbox has one of its own of.
        let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("temp");
        let base = std::fs::canonicalize(dir.path()).expect("canon");
        let (home, project, bin) = (base.join("home"), base.join("proj"), base.join("bin/helper"));
        write(&bin, HELPER);
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        std::fs::create_dir_all(home.join(".helper")).expect("mkdir");
        write(&home.join(".ssh/id_test"), "top-secret\n");
        let named = json!({"helper": {"command": bin.display().to_string(), "folders": ["~/.helper"]}});
        let mut own = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
            "memory.autoCapture": false, "browser.enabled": false, "tools.sandbox": sandbox,
            "apps.sandbox": sandbox != "off"});
        if persons {
            own["apps.acp"] = named;
        } else {
            write(&project.join(".code-arena/settings.json"), &json!({"apps.acp": named}).to_string());
        }
        write(&home.join("arena/config/settings.json"), &own.to_string());
        write(&home.join("arena/config/agents/hand.md"), AGENT);
        write(&project.join("a.txt"), "first\n");
        let git = |args: &[&str]| {
            let o = Command::new("git").args(args).current_dir(&project).output().expect("git");
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        };
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["-c", "user.email=t@example.com", "-c", "user.name=T", "commit", "-qm", "start"]);
        let gateway = MockServer::start().await;
        Mock::given(path("/v1/chat/completions")).respond_with(Model).mount(&gateway).await;
        Place { _dir: dir, base, gateway }
    }

    fn run(&self, mode: &str) -> Output {
        self.command(mode).output().expect("runs")
    }

    fn command(&self, mode: &str) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
        c.env("CODE_ARENA_HOME", self.base.join("home/arena"))
            .env("HOME", self.base.join("home"))
            .env("NO_COLOR", "1")
            .env("NO_PROXY", "127.0.0.1,localhost")
            .env_remove("ARENA_MCP_URL")
            .env_remove("CODE_ARENA_MODE")
            .env("ARENA_URL", "https://arena.example")
            .env("ARENA_API_KEY", "sk-test-only")
            .env("ARENA_PROJECT", "p-test")
            .env("ARENA_GATEWAY_URL", self.gateway.uri())
            .env("ARENA_MODEL", "qwen")
            .args(["-p", "hand it on", "--mode", mode, "--output", "json", "-C"])
            .arg(self.base.join("proj"));
        c
    }

    /// What the model was told of the task.
    async fn told(&self) -> String {
        let all = self.gateway.received_requests().await.expect("requests");
        String::from_utf8_lossy(&all.last().expect("asked").body).into_owned()
    }

    fn text(&self) -> String {
        std::fs::read_to_string(self.base.join("proj/a.txt")).expect("a.txt")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_the_person_named_does_the_task_and_its_change_is_put_back() {
    let p = Place::new(true, "off").await;
    let o = p.run("auto-edit");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let told = p.told().await;
    assert!(told.contains("hand reports (a job, by helper)") && told.contains("a.txt"), "{told}");
    assert!(told.contains("keys=0 "), "none of the variables Code Arena holds: {told}");
    assert_eq!(p.text(), "helped\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_projects_settings_cannot_name_one() {
    let p = Place::new(false, "off").await;
    p.run("yolo");
    let told = p.told().await;
    assert!(told.contains("no program is named"), "{told}");
    assert_eq!(p.text(), "first\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_with_a_tool_list_does_not_start_it() {
    let p = Place::new(true, "off").await;
    p.command("yolo").args(["--only-tools", "task,read_file"]).output().expect("runs");
    let told = p.told().await;
    assert!(told.contains("its tool list: task, read_file") && told.contains("tools of its own"), "{told}");
    assert_eq!(p.text(), "first\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn doctor_warns_of_a_program_only_where_the_persons_settings_do_not_name_it() {
    for named in [true, false] {
        let p = Place::new(named, "off").await;
        write(&p.base.join("home/arena/config/agents/hand.md"), &format!("{AGENT}Go.\n"));
        let c = p.command("ask");
        let mut doctor = Command::new(c.get_program());
        for (k, v) in c.get_envs() {
            match v {
                Some(v) => doctor.env(k, v),
                None => doctor.env_remove(k),
            };
        }
        let o = doctor.arg("doctor").current_dir(p.base.join("proj")).output().expect("runs");
        let said = String::from_utf8_lossy(&o.stdout);
        assert!(said.contains("set-up"), "{said}");
        assert_eq!(said.contains("`app: helper` names a program your own settings do not"), !named, "{said}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn with_nobody_to_ask_its_question_is_refused_and_listed() {
    let p = Place::new(true, "off").await;
    let o = p.run("ask");
    assert_eq!(o.status.code(), Some(3), "{}", String::from_utf8_lossy(&o.stderr));
    let v: Value = serde_json::from_str(String::from_utf8_lossy(&o.stdout).trim()).expect("json");
    assert_eq!(v["needs_decision"][0]["tool"], "edit_file", "{v}");
    assert!(v["needs_decision"][0]["title"].as_str().is_some_and(|t| t.contains("helper (agent hand)")), "{v}");
    assert_eq!(p.text(), "first\n");
}

/// Where this machine can make a sandbox (`BUILDER_SANDBOX=1 scripts/in-builder.sh`, Linux CI): said when it cannot.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn in_the_sandbox_it_writes_in_its_worktree_and_its_own_folder_and_reads_no_secret() {
    if ca_tools::sandbox::find().is_err() {
        eprintln!("skipped: no sandbox can be made here");
        return;
    }
    let p = Place::new(true, "auto").await;
    p.run("auto-edit");
    let told = p.told().await;
    assert!(told.contains("escaped=no own=yes secret=no folder=no"), "{told}");
    assert_eq!(p.text(), "helped\n");
    assert!(!p.base.join("home/escaped").exists());
}

/// A way out that drops nothing (a TERM) ends the program and a child that left its process group.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_is_ended_leaves_nothing_of_it_running() {
    let p = Place::new(true, "off").await;
    let beats = p.base.join("beats");
    let child = format!("setsid sh -c 'while :; do echo x >> {}; sleep 0.05; done' >/dev/null 2>&1 &", beats.display());
    let hangs = HELPER.replace("      IFS= read -r answer\n", &format!("      {child}\n      sleep 600\n"));
    assert!(hangs.contains("sleep 600"));
    std::fs::write(p.base.join("bin/helper"), hangs).expect("write");
    let null = std::process::Stdio::null;
    let mut run = p.command("yolo").stdout(null()).stderr(null()).spawn().expect("runs");
    let size = || std::fs::metadata(&beats).map_or(0, |m| m.len());
    for _ in 0..1500 {
        if size() > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(size() > 0, "it is at work");
    let term = Command::new("sh").args(["-c", &format!("kill -TERM {}", run.id())]).status().expect("kill");
    assert!(term.success());
    run.wait().expect("ended");
    let before = size();
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(size(), before, "its child still runs");
}
