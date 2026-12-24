//! `-p` with a model that names a provider's app: the turn is the app's (a fake GitHub Copilot CLI that speaks the
//! Agent Client Protocol), turned on only by the person's own settings, with no Arena and no key of Code Arena's.
#![cfg(unix)]

use std::process::Command;

/// A fake `copilot --acp`: it runs `cargo test` when allowed, and keeps every line it was sent in `./acp.log`.
const FAKE: &str = r#"#!/bin/sh
[ "$1" = "--acp" ] || exit 2
log=./acp.log
# The names alone: a temporary folder in a value may hold "key" by chance.
env | sed "s/=.*//" | grep -c -i -e KEY -e TOKEN > ./acp.env
up() { printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":%s}}\n' "$1"; }
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$log"
  id=$(printf '%s' "$line" | sed -n 's/^{"id":\([0-9][0-9]*\),.*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true}}}\n' "$id" ;;
    *'"method":"session/load"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id" ;;
    *'"method":"session/new"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"s1"}}\n' "$id" ;;
    *'"method":"session/prompt"'*)
      up '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Running the tests."}}'
      up '{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Run tests","kind":"execute","status":"pending","rawInput":{"command":"cargo test"}}'
      printf '%s\n' '{"jsonrpc":"2.0","id":"p1","method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"t1"},"options":[{"optionId":"yes","name":"Allow","kind":"allow_once"},{"optionId":"always","name":"Always","kind":"allow_always"},{"optionId":"no","name":"Deny","kind":"reject_once"}]}}'
      IFS= read -r answer
      printf '%s\n' "$answer" >> "$log"
      case "$answer" in
        *'"optionId":"yes"'*)
          up '{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed","content":[{"type":"content","content":{"type":"text","text":"12 passed"}}]}'
          up '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":" All passed."}}' ;;
        *)
          up '{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"failed"}'
          up '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":" Not allowed."}}' ;;
      esac
      printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn","usage":{"inputTokens":30,"outputTokens":7}}}\n' "$id" ;;
  esac
done
"#;

struct Setup {
    home: tempfile::TempDir,
    bin: tempfile::TempDir,
    project: tempfile::TempDir,
}

fn setup(persons: &str, projects: Option<&str>) -> Setup {
    use std::os::unix::fs::PermissionsExt;
    let s = Setup {
        home: tempfile::tempdir().expect("home"),
        bin: tempfile::tempdir().expect("bin"),
        project: tempfile::tempdir().expect("project"),
    };
    let p = s.bin.path().join("copilot");
    std::fs::write(&p, FAKE).expect("write");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    std::fs::create_dir_all(s.home.path().join("config")).expect("mkdir");
    std::fs::write(s.home.path().join("config/settings.json"), persons).expect("settings");
    if let Some(theirs) = projects {
        std::fs::create_dir_all(s.project.path().join(".code-arena")).expect("mkdir");
        std::fs::write(s.project.path().join(".code-arena/settings.json"), theirs).expect("settings");
    }
    s
}

fn run(s: &Setup, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_code-arena"))
        .env("CODE_ARENA_HOME", s.home.path())
        .env("NO_COLOR", "1")
        .env("PATH", format!("{}:/usr/bin:/bin", s.bin.path().display()))
        .env("ARENA_API_KEY", "ak-never-given-to-the-app")
        .env_remove("ARENA_URL")
        .current_dir(s.project.path())
        .args(args)
        .output()
        .expect("runs")
}

fn log(s: &Setup) -> String {
    std::fs::read_to_string(s.project.path().join("acp.log")).unwrap_or_default()
}

#[test]
fn a_run_on_an_app_turned_on_goes_to_the_app_and_its_command_runs_in_yolo() {
    let s = setup(r#"{"apps.enabled": ["copilot"]}"#, None);
    let out = run(&s, &["-p", "run the tests", "--model", "copilot", "--mode", "yolo", "--output", "json"]);
    let said = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said}\n{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_str(said.trim()).expect("json");
    assert_eq!(v["result"], "Running the tests. All passed.");
    assert_eq!(v["model"], "copilot");
    assert_eq!(v["usage"]["input_tokens"], 30);
    assert!(log(&s).contains(r#""optionId":"yes""#));
    let keys = std::fs::read_to_string(s.project.path().join("acp.env")).expect("env kept");
    assert_eq!(keys.trim(), "0", "the app gets no key or token of Code Arena's");
}

#[test]
fn a_run_that_cannot_ask_leaves_the_apps_command_waiting_for_a_decision() {
    let s = setup(r#"{"apps.enabled": ["copilot"]}"#, None);
    let out = run(&s, &["-p", "run the tests", "--model", "copilot", "--output", "json"]);
    let said = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(3), "{said}\n{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_str(said.trim()).expect("json");
    assert_eq!(v["needs_decision"][0]["tool"], "run_shell");
    assert_eq!(v["needs_decision"][0]["subject"], "cargo test");
    assert!(log(&s).contains(r#""optionId":"no""#));
}

#[test]
fn a_projects_settings_cannot_turn_an_app_on() {
    let s = setup("{}", Some(r#"{"apps.enabled": ["copilot"]}"#));
    let out = run(&s, &["-p", "run the tests", "--model", "copilot", "--mode", "yolo"]);
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("GitHub Copilot CLI is off") && err.contains("a project's settings cannot"), "{err}");
    assert_eq!(log(&s), "", "never started");
}

#[test]
fn a_run_with_a_tool_list_does_not_start_the_app_whose_own_tools_the_list_cannot_hold() {
    let s = setup(r#"{"apps.enabled": ["copilot"]}"#, None);
    for list in ["read_file", "read_file,run_shell"] {
        let out = run(&s, &["-p", "run the tests", "--model", "copilot", "--mode", "yolo", "--only-tools", list]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{err}");
        assert!(err.contains("its tool list: read_file") && err.contains("tools of its own"), "{err}");
        assert_eq!(log(&s), "", "never started");
    }
}

#[test]
fn a_run_taken_up_again_goes_on_in_the_apps_own_session() {
    let s = setup(r#"{"apps.enabled": ["copilot"]}"#, None);
    let out = run(&s, &["-p", "run the tests", "--model", "copilot", "--mode", "yolo", "--output", "json"]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_str(String::from_utf8_lossy(&out.stdout).trim()).expect("json");
    let session = v["session"].as_str().expect("session").to_string();
    assert!(!log(&s).contains("session/load"), "a new session at first");
    let out = run(&s, &["-p", "and again", "--resume", &session, "--mode", "yolo", "--output", "json"]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let sent = log(&s);
    let load = sent.lines().find(|l| l.contains(r#""method":"session/load""#)).expect("taken up");
    assert!(load.contains(r#""sessionId":"s1""#), "{load}");
}
