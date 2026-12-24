//! A chat whose model names a provider's app: its turn goes to the app (here a fake GitHub Copilot CLI, a shell
//! script that speaks the Agent Client Protocol), and each of the app's asks is decided by the session's mode, kept
//! rules and the person, as Code Arena's own calls are.
#![cfg(unix)]

mod common;

use std::sync::{Arc, Mutex};

use ca_agent::apps::{AppKind, Apps};
use ca_agent::policy::{Answer, Approver, Mode, Question, Rules};
use ca_agent::{Call, Events, Recorder, Window};
use ca_llm::Message;

/// A fake `copilot --acp`: it runs `cargo test` when allowed, and keeps every line it was sent in `./acp.log`.
const FAKE: &str = r#"#!/bin/sh
[ "$1" = "--acp" ] || exit 2
log=./acp.log
env | grep -c -i -e KEY -e TOKEN > ./acp.env
up() { printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":%s}}\n' "$1"; }
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$log"
  id=$(printf '%s' "$line" | sed -n 's/^{"id":\([0-9][0-9]*\),.*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"agentCapabilities":{}}}\n' "$id" ;;
    *'"method":"session/new"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"s1"}}\n' "$id" ;;
    *'"method":"session/prompt"'*'please wait'*)
      up '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Working"}}'
      IFS= read -r cancel
      printf '%s\n' "$cancel" >> "$log"
      printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"cancelled"}}\n' "$id" ;;
    *'"method":"session/prompt"'*'please hang'*)
      echo $$ > ./acp.pid
      up '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Working"}}'
      while IFS= read -r more; do printf '%s\n' "$more" >> "$log"; done
      sleep 60 ;;
    *'"method":"session/prompt"'*'then exit'*)
      up '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Bye."}}'
      printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id"
      exit 0 ;;
    *'"method":"session/prompt"'*'edit the key'*)
      printf '{"jsonrpc":"2.0","id":"e1","method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"t7","kind":"edit","locations":[{"path":"%s/secrets/key"}],"rawInput":{"path":"%s/secrets/key"}},"options":[{"optionId":"yes","name":"Allow","kind":"allow_once"},{"optionId":"no","name":"Deny","kind":"reject_once"}]}}\n' "$(pwd)" "$(pwd)"
      IFS= read -r answer
      printf '%s\n' "$answer" >> "$log"
      printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id" ;;
    *'"method":"session/prompt"'*'read outside'*)
      printf '%s\n' '{"jsonrpc":"2.0","id":"r1","method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"t9","kind":"read","locations":[{"path":"/etc/hosts"}]},"options":[{"optionId":"yes","name":"Allow","kind":"allow_once"},{"optionId":"no","name":"Deny","kind":"reject_once"}]}}'
      IFS= read -r answer
      printf '%s\n' "$answer" >> "$log"
      printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id" ;;
    *'"method":"session/prompt"'*'print the key'*)
      up '{"sessionUpdate":"tool_call","toolCallId":"t2","title":"Print","kind":"execute","status":"pending","rawInput":{"command":"env"}}'
      # In two parts, so that this file holds no text that looks like a token.
      up "$(printf '{"sessionUpdate":"tool_call_update","toolCallId":"t2","status":"completed","content":[{"type":"content","content":{"type":"text","text":"K=%s%s"}}]}' ghp_R7tQ2mZx9KpL 4vNc8WsB1dYf6HgJ3uTa5EoI)"
      printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id" ;;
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

fn install(bin: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let p = bin.join("copilot");
    std::fs::write(&p, FAKE).expect("write");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

/// What the turn showed.
#[derive(Default)]
struct Seen(Vec<String>);

impl Events for Seen {
    fn text(&mut self, d: &str) {
        self.0.push(format!("text {d}"));
    }
    fn tool_waiting(&mut self, c: &Call<'_>) {
        self.0.push(format!("waiting {} {}", c.name, c.subject));
    }
    fn tool_start(&mut self, c: &Call<'_>) {
        self.0.push(format!("start {} {}", c.name, c.subject));
    }
    fn tool_end(&mut self, c: &Call<'_>, o: &ca_tools::Output, _took: std::time::Duration) {
        self.0.push(format!("end {} {}", c.name, o.text));
    }
    fn notice(&mut self, n: &str) {
        self.0.push(format!("notice {n}"));
    }
    fn tool_not_run(&mut self, c: &Call<'_>, _why: &str, denied: bool) {
        self.0.push(format!("not run {} denied={denied}", c.name));
    }
}

struct Says(Answer, Arc<Mutex<Vec<String>>>);

#[async_trait::async_trait]
impl Approver for Says {
    async fn ask(&self, q: &Question<'_>) -> Option<Answer> {
        self.1.lock().expect("lock").push(format!("{} {}", q.tool, q.subject));
        Some(self.0)
    }
}

/// What the session keeps.
#[derive(Clone, Default)]
struct Kept(Arc<Mutex<Vec<String>>>);

impl Recorder for Kept {
    fn record(&mut self, m: &Message, _begins: bool) -> Option<i64> {
        let mut k = self.0.lock().expect("lock");
        k.push(format!("{:?}: {}", m.role, m.content));
        Some(k.len() as i64)
    }
    fn app_session(&mut self, app: &str, id: &str) {
        self.0.lock().expect("lock").push(format!("session {app} {id}"));
    }
}

async fn agent_for(
    mode: Mode,
    approver: Arc<dyn Approver>,
    rules: Rules,
) -> (ca_agent::Agent, tempfile::TempDir, tempfile::TempDir, Kept) {
    let (server, _seen) = common::model(vec![], "").await;
    let work = tempfile::tempdir().expect("work");
    let bin = tempfile::tempdir().expect("bin");
    install(bin.path());
    let mut a = common::agent(&server, work.path(), vec![], Window::new(None, None, None, 0), mode, "sys");
    a.model = "copilot".into();
    a.approver = approver;
    a.policy = ca_agent::policy::Policy::new(mode, rules);
    a.apps = Apps::from_names(&["copilot".into()]);
    a.apps.path = Some(bin.path().as_os_str().to_owned());
    a.apps.env = Some(vec![("PATH".into(), "/usr/bin:/bin".into())]);
    let kept = Kept::default();
    a.recorder = Some(Box::new(kept.clone()));
    (a, work, bin, kept)
}

fn log(work: &std::path::Path) -> String {
    std::fs::read_to_string(work.join("acp.log")).unwrap_or_default()
}

#[tokio::test]
async fn the_apps_command_asks_the_person_and_runs_once_they_say_yes() {
    let asked = Arc::new(Mutex::new(vec![]));
    let (mut a, work, _bin, kept) =
        agent_for(Mode::Ask, Arc::new(Says(Answer::Yes, asked.clone())), Rules::default()).await;
    let mut seen = Seen::default();
    let out = a.turn("run the tests", &mut seen).await.expect("turn");
    assert_eq!(out.answer, "Running the tests. All passed.");
    assert_eq!((out.usage.prompt, out.usage.completion, out.tool_calls), (30, 7, 1));
    assert_eq!(*asked.lock().expect("lock"), ["run_shell cargo test"]);
    assert_eq!(
        seen.0,
        [
            "text Running the tests.",
            "waiting run_shell cargo test",
            "start run_shell cargo test",
            "end run_shell 12 passed",
            "text  All passed."
        ]
    );
    let sent = log(work.path());
    assert!(sent.contains(r#""optionId":"yes""#), "{sent}");
    assert!(sent.contains(r#""text":"run the tests""#), "{sent}");
    let kept = kept.0.lock().expect("lock").clone();
    assert_eq!(kept, ["User: run the tests", "session copilot s1", "Assistant: Running the tests. All passed."]);
    // The next turn goes to the same app, in the same session.
    let out = a.turn("again", &mut Seen::default()).await.expect("turn 2");
    assert_eq!(out.answer, "Running the tests. All passed.");
    assert_eq!(log(work.path()).matches("\"method\":\"initialize\"").count(), 1, "one app for the session");
}

#[tokio::test]
async fn a_secret_in_what_the_apps_tool_gave_is_hidden_as_it_is_shown() {
    let (mut a, _work, _bin, _kept) = agent_for(Mode::Yolo, Arc::new(ca_agent::NoAsking), Rules::default()).await;
    let mut seen = Seen::default();
    a.turn("print the key", &mut seen).await.expect("turn");
    assert!(seen.0.contains(&"end run_shell K=[secret hidden: GitHub token]".to_string()), "{:?}", seen.0);
}

#[tokio::test]
async fn a_run_that_cannot_ask_refuses_the_apps_command_and_says_so() {
    let (mut a, work, _bin, _kept) = agent_for(Mode::Ask, Arc::new(ca_agent::NoAsking), Rules::default()).await;
    let mut seen = Seen::default();
    let out = a.turn("run the tests", &mut seen).await.expect("turn");
    assert_eq!(out.answer, "Running the tests. Not allowed.");
    assert!(seen.0.contains(&"not run run_shell denied=true".to_string()), "{:?}", seen.0);
    assert!(!seen.0.iter().any(|s| s.starts_with("start")), "{:?}", seen.0);
    assert_eq!(out.refused.len(), 1, "it waits for a decision");
    assert!(log(work.path()).contains(r#""optionId":"no""#));
}

#[tokio::test]
async fn a_kept_deny_rule_and_plan_mode_hold_for_the_apps_commands_in_every_mode() {
    let asked = Arc::new(Mutex::new(vec![]));
    let rules = Rules::from_setting(&serde_json::json!({"deny": ["run_shell(cargo *)"]}));
    let (mut a, work, _bin, _kept) = agent_for(Mode::Yolo, Arc::new(Says(Answer::Yes, asked.clone())), rules).await;
    let out = a.turn("run the tests", &mut Seen::default()).await.expect("turn");
    assert_eq!(out.answer, "Running the tests. Not allowed.");
    assert!(asked.lock().expect("lock").is_empty(), "refused without asking");
    assert!(log(work.path()).contains(r#""optionId":"no""#));

    let (mut a, work, _bin, _kept) =
        agent_for(Mode::Plan, Arc::new(Says(Answer::Yes, asked.clone())), Rules::default()).await;
    let out = a.turn("run the tests", &mut Seen::default()).await.expect("turn");
    assert_eq!(out.answer, "Running the tests. Not allowed.");
    assert!(log(work.path()).contains(r#""optionId":"no""#));
}

#[tokio::test]
async fn an_app_not_turned_on_or_not_installed_is_said_and_never_started() {
    let (mut a, work, _bin, _kept) = agent_for(Mode::Yolo, Arc::new(ca_agent::NoAsking), Rules::default()).await;
    a.apps.enabled.clear();
    let e = a.turn("hi", &mut Seen::default()).await.expect_err("off");
    assert!(e.to_string().contains("\"apps.enabled\": [\"copilot\"]"), "{e}");
    assert_eq!(log(work.path()), "", "never started");
    a.apps.enabled = vec![AppKind::Copilot];
    a.apps.path = Some(std::ffi::OsString::from("/nonexistent"));
    let e = a.turn("hi", &mut Seen::default()).await.expect_err("missing");
    assert!(e.to_string().contains("not installed"), "{e}");
}

/// Waits up to five seconds for `what` to hold.
async fn soon(what: impl Fn() -> bool) -> bool {
    for _ in 0..250 {
        if what() {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    false
}

#[tokio::test]
async fn a_turn_stopped_is_cancelled_in_the_app_and_the_next_goes_on_in_the_same_session() {
    let (mut a, work, _bin, _kept) = agent_for(Mode::Yolo, Arc::new(ca_agent::NoAsking), Rules::default()).await;
    let mut seen = Seen::default();
    // The person stops the turn: its future is dropped where it is.
    let stopped = tokio::time::timeout(std::time::Duration::from_millis(1500), a.turn("please wait", &mut seen)).await;
    assert!(stopped.is_err(), "still working when stopped");
    assert_eq!(seen.0, ["text Working"]);
    assert!(a.keep_cut_answer(), "what it said is kept");
    // Told at once, not at the next message: nothing more runs in the app meanwhile.
    assert!(soon(|| log(work.path()).contains(r#""method":"session/cancel""#)).await, "{}", log(work.path()));
    let out = a.turn("run the tests", &mut Seen::default()).await.expect("turn 2");
    assert_eq!(out.answer, "Running the tests. All passed.");
    let sent = log(work.path());
    assert!(sent.contains(r#""method":"session/cancel""#), "{sent}");
    assert_eq!(sent.matches("\"method\":\"initialize\"").count(), 1, "the same app, its session going on");
}

#[tokio::test]
async fn a_read_outside_the_sessions_folders_asks_whatever_the_mode() {
    let (mut a, work, _bin, _kept) = agent_for(Mode::Ask, Arc::new(ca_agent::NoAsking), Rules::default()).await;
    let out = a.turn("read outside", &mut Seen::default()).await.expect("turn");
    assert_eq!(out.refused.len(), 1, "it asked, and nobody could answer");
    assert_eq!(out.refused[0].subject, "/etc/hosts");
    assert!(log(work.path()).contains(r#""optionId":"no""#));
}

/// Who decided each of an app's calls, and whether it ran.
#[derive(Default)]
struct Decisions(Vec<String>);

impl Events for Decisions {
    fn tool_decided(&mut self, c: &Call<'_>, d: &ca_agent::Decided) {
        self.0.push(format!("{} {}: {}", c.name, d.word(), d.line()));
    }
    fn tool_start(&mut self, c: &Call<'_>) {
        self.0.push(format!("start {}", c.name));
    }
    fn tool_not_run(&mut self, c: &Call<'_>, _why: &str, _denied: bool) {
        self.0.push(format!("not run {}", c.name));
    }
}

/// Each ask of an app's is told of once, by what decided it; what asks about an app's calls alone is not said to be a
/// hook of the person's.
#[tokio::test]
async fn an_apps_ask_is_told_of_once_with_who_decided_it() {
    let deny = || Rules::from_setting(&serde_json::json!({"deny": ["run_shell(cargo *)"]}));
    let own = "what is held of a coding app's calls: this one is asked about in every mode";
    let said = |words: &str| format!("{words} (asked by {own})");
    let cases = [
        (Mode::Yolo, "run the tests", Rules::default(), None, "run_shell mode: yolo mode".to_string(), "start"),
        (
            Mode::Yolo,
            "run the tests",
            deny(),
            None,
            "run_shell deny-rule: your rule run_shell(cargo *)".to_string(),
            "not run",
        ),
        (
            Mode::Yolo,
            "read outside",
            Rules::default(),
            Some(Answer::Yes),
            format!("read_file person: {}", said("you, who said yes")),
            "start",
        ),
        (
            Mode::Yolo,
            "read outside",
            Rules::default(),
            None,
            format!("read_file nobody: {}", said("nobody: no one can be asked in this run")),
            "not run",
        ),
    ];
    for (mode, prompt, rules, answer, decided, then) in cases {
        let person: Arc<dyn Approver> = match answer {
            Some(a) => Arc::new(Says(a, Arc::default())),
            None => Arc::new(ca_agent::NoAsking),
        };
        let (mut a, _work, _bin, _kept) = agent_for(mode, person, rules).await;
        let mut told = Decisions::default();
        a.turn(prompt, &mut told).await.expect("turn");
        let tool = decided.split(' ').next().unwrap_or_default().to_string();
        assert_eq!(told.0, [decided, format!("{then} {tool}")], "{prompt}");
    }
}

/// A fake `claude`: its `--help` names the flags that bound it (unless told not to), it keeps its arguments and what
/// it was sent, and runs `cargo test` when allowed.
fn fake_claude(bin: &std::path::Path, help: &str) {
    use std::os::unix::fs::PermissionsExt;
    let script = format!(
        r#"#!/bin/sh
if [ "$1" = "--help" ]; then printf '%s\n' '{help}'; exit 0; fi
printf '%s\n' "$*" > ./claude.args
log=./claude.log
IFS= read -r init; printf '%s\n' "$init" >> "$log"
rid=$(printf '%s' "$init" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
printf '{{"type":"control_response","response":{{"subtype":"success","request_id":"%s","response":{{}}}}}}\n' "$rid"
IFS= read -r user; printf '%s\n' "$user" >> "$log"
echo '{{"type":"system","subtype":"init","session_id":"c1","permissionMode":"default"}}'
echo '{{"type":"stream_event","parent_tool_use_id":null,"event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":"Testing."}}}}}}'
echo '{{"type":"assistant","parent_tool_use_id":null,"message":{{"content":[{{"type":"tool_use","id":"tu1","name":"Bash","input":{{"command":"cargo test"}}}}]}}}}'
echo '{{"type":"control_request","request_id":"q1","request":{{"subtype":"can_use_tool","tool_name":"Bash","input":{{"command":"cargo test"}},"tool_use_id":"tu1"}}}}'
IFS= read -r answer; printf '%s\n' "$answer" >> "$log"
echo '{{"type":"user","parent_tool_use_id":null,"message":{{"content":[{{"type":"tool_result","tool_use_id":"tu1","content":"ok"}}]}}}}'
echo '{{"type":"result","subtype":"success","is_error":false,"session_id":"c1","usage":{{"input_tokens":3,"output_tokens":4}}}}'
IFS= read -r rest
"#
    );
    let p = bin.join("claude");
    std::fs::write(&p, script).expect("write");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

#[tokio::test]
async fn claude_code_runs_bounded_to_the_persons_settings_and_its_asks_are_the_sessions() {
    let (mut a, work, bin, kept) = agent_for(Mode::Yolo, Arc::new(ca_agent::NoAsking), Rules::default()).await;
    fake_claude(bin.path(), "--setting-sources <sources> --strict-mcp-config");
    a.model = "claude-code:opus".into();
    a.apps.enabled = vec![AppKind::ClaudeCode];
    let out = a.turn("run the tests", &mut Seen::default()).await.expect("turn");
    assert_eq!((out.answer.as_str(), out.tool_calls, out.usage.completion), ("Testing.", 1, 4));
    let args = std::fs::read_to_string(work.path().join("claude.args")).expect("args");
    for must in ["--setting-sources user", "--strict-mcp-config", "--permission-prompt-tool stdio", "--model opus"] {
        assert!(args.contains(must), "{must}: {args}");
    }
    assert!(!args.contains("--bare") && !args.contains("--resume"), "{args}");
    let sent = std::fs::read_to_string(work.path().join("claude.log")).expect("log");
    assert!(sent.contains(r#""behavior":"allow""#), "{sent}");
    assert!(kept.0.lock().expect("lock").contains(&"session claude-code c1".to_string()));
    // The next turn takes up the app's session.
    a.turn("again", &mut Seen::default()).await.expect("turn 2");
    let args = std::fs::read_to_string(work.path().join("claude.args")).expect("args");
    assert!(args.contains("--resume c1"), "{args}");
}

#[tokio::test]
async fn a_claude_code_that_cannot_keep_a_projects_hooks_out_is_not_used() {
    let (mut a, work, bin, _kept) = agent_for(Mode::Yolo, Arc::new(ca_agent::NoAsking), Rules::default()).await;
    fake_claude(bin.path(), "--mcp-config <configs>");
    a.model = "claude-code".into();
    a.apps.enabled = vec![AppKind::ClaudeCode];
    let e = a.turn("hi", &mut Seen::default()).await.expect_err("refused");
    assert!(e.to_string().contains("--setting-sources"), "{e}");
    assert!(!work.path().join("claude.args").exists(), "never given a turn");
}

/// A fake `codex`: an app-server that keeps what it was sent and asks before `cargo test`.
fn fake_codex(bin: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let script = r#"#!/bin/sh
[ "$1" = "app-server" ] || exit 2
log=./codex.log
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$log"
  id=$(printf '%s' "$line" | sed -n 's/^{"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) printf '{"id":%s,"result":{}}\n' "$id" ;;
    *'"method":"account/read"'*) printf '{"id":%s,"result":{"account":{"type":"chatgpt"},"requiresOpenaiAuth":true}}\n' "$id" ;;
    *'"method":"thread/start"'*) printf '{"id":%s,"result":{"thread":{"id":"th1"}}}\n' "$id" ;;
    *'"method":"turn/start"'*)
      printf '{"id":%s,"result":{"turn":{"id":"tu1"}}}\n' "$id"
      echo '{"method":"item/agentMessage/delta","params":{"itemId":"m1","delta":"Testing."}}'
      echo '{"method":"item/started","params":{"item":{"type":"commandExecution","id":"c1","command":"cargo test","status":"inProgress"}}}'
      echo '{"id":70,"method":"item/commandExecution/requestApproval","params":{"itemId":"c1","threadId":"th1","turnId":"tu1"}}'
      IFS= read -r answer; printf '%s\n' "$answer" >> "$log"
      echo '{"method":"item/completed","params":{"item":{"type":"commandExecution","id":"c1","command":"cargo test","status":"completed","aggregatedOutput":"ok","exitCode":0}}}'
      echo '{"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"last":{"inputTokens":3,"outputTokens":4}}}}'
      echo '{"method":"turn/completed","params":{"turn":{"id":"tu1","status":"completed"}}}' ;;
  esac
done
"#;
    let p = bin.join("codex");
    std::fs::write(&p, script).expect("write");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

#[tokio::test]
async fn codex_runs_its_app_server_in_a_sandbox_by_the_mode_and_its_asks_are_the_sessions() {
    let (mut a, work, bin, kept) = agent_for(Mode::Ask, Arc::new(ca_agent::NoAsking), Rules::default()).await;
    fake_codex(bin.path());
    a.model = "codex".into();
    a.apps.enabled = vec![AppKind::Codex];
    let mut seen = Seen::default();
    let out = a.turn("run the tests", &mut seen).await.expect("turn");
    assert_eq!(out.refused.len(), 1, "ask mode, and nobody to answer: refused");
    assert_eq!(out.refused[0].subject, "cargo test");
    assert_eq!(
        seen.0,
        ["text Testing.", "waiting run_shell cargo test", "not run run_shell denied=true"],
        "never shown begun"
    );
    assert_eq!(out.tool_calls, 0);
    let sent = std::fs::read_to_string(work.path().join("codex.log")).expect("log");
    assert!(sent.contains(r#""decision":"decline""#), "{sent}");
    assert!(sent.contains(r#""sandbox":"read-only""#) && sent.contains(r#""approvalPolicy":"untrusted""#), "{sent}");
    assert!(!sent.contains("\"jsonrpc\""), "{sent}");
    assert!(kept.0.lock().expect("lock").contains(&"session codex th1".to_string()));
    // Yolo: it runs, in a sandbox that writes to the folder only.
    a.policy = ca_agent::policy::Policy::new(Mode::Yolo, Rules::default());
    let out = a.turn("again", &mut Seen::default()).await.expect("turn 2");
    assert_eq!((out.answer.as_str(), out.tool_calls, out.usage.completion), ("Testing.", 1, 4));
    let sent = std::fs::read_to_string(work.path().join("codex.log")).expect("log");
    assert!(sent.contains(r#""decision":"accept""#) && sent.contains("workspaceWrite"), "{sent}");
    assert_eq!(sent.matches(r#""method":"initialize""#).count(), 1, "the same app-server");
}

#[cfg(target_os = "linux")]
fn alive_now(pid: i32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(s) => !s.rsplit(')').next().is_some_and(|rest| rest.trim_start().starts_with('Z')),
        Err(_) => false,
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_app_that_does_not_end_its_stopped_turn_in_time_is_ended() {
    let (mut a, work, _bin, _kept) = agent_for(Mode::Yolo, Arc::new(ca_agent::NoAsking), Rules::default()).await;
    a.apps.settle = Some(std::time::Duration::from_millis(300));
    let stopped =
        tokio::time::timeout(std::time::Duration::from_millis(1500), a.turn("please hang", &mut Seen::default())).await;
    assert!(stopped.is_err(), "still working when stopped");
    let pid: i32 = std::fs::read_to_string(work.path().join("acp.pid")).expect("pid").trim().parse().expect("a pid");
    assert!(soon(|| !alive_now(pid)).await, "ended, with no next message");
    assert!(log(work.path()).contains(r#""method":"session/cancel""#));
}

#[tokio::test]
async fn an_app_that_ended_between_turns_is_started_again_for_the_next() {
    let (mut a, work, _bin, _kept) = agent_for(Mode::Yolo, Arc::new(ca_agent::NoAsking), Rules::default()).await;
    let out = a.turn("then exit", &mut Seen::default()).await.expect("turn 1");
    assert_eq!(out.answer, "Bye.");
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let out = a.turn("run the tests", &mut Seen::default()).await.expect("turn 2, on the app started again");
    assert_eq!(out.answer, "Running the tests. All passed.");
    assert_eq!(log(work.path()).matches("\"method\":\"initialize\"").count(), 2);
}

#[tokio::test]
async fn a_deny_rule_written_for_the_folder_holds_for_the_apps_whole_paths() {
    let rules = Rules::from_setting(&serde_json::json!({"deny": ["edit_file(secrets/*)"]}));
    let (mut a, work, _bin, _kept) = agent_for(Mode::Yolo, Arc::new(ca_agent::NoAsking), rules).await;
    std::fs::create_dir(work.path().join("secrets")).expect("mkdir");
    let mut seen = Seen::default();
    a.turn("edit the key", &mut seen).await.expect("turn");
    assert!(log(work.path()).contains(r#""optionId":"no""#), "{}", log(work.path()));
    assert!(seen.0.contains(&"not run edit_file denied=true".to_string()), "{:?}", seen.0);

    // A rule written whole holds too.
    let (mut a, work, _bin, _kept) = agent_for(Mode::Yolo, Arc::new(ca_agent::NoAsking), Rules::default()).await;
    let root = std::fs::canonicalize(work.path()).expect("real");
    let whole = format!("edit_file({}/secrets/*)", root.display());
    a.policy = ca_agent::policy::Policy::new(Mode::Yolo, Rules::from_setting(&serde_json::json!({ "deny": [whole] })));
    std::fs::create_dir(work.path().join("secrets")).expect("mkdir");
    a.turn("edit the key", &mut Seen::default()).await.expect("turn");
    assert!(log(work.path()).contains(r#""optionId":"no""#), "{}", log(work.path()));
}

#[tokio::test]
async fn a_mode_made_stricter_during_an_apps_turn_stops_it() {
    let (mut a, work, _bin, _kept) = agent_for(Mode::Yolo, Arc::new(ca_agent::NoAsking), Rules::default()).await;
    let live = ca_agent::LiveMode::new(Mode::Yolo);
    a.policy.follow(live.clone());
    let tighten = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        live.set(Mode::Plan);
    });
    let mut seen = Seen::default();
    let out = tokio::time::timeout(std::time::Duration::from_secs(10), a.turn("please wait", &mut seen))
        .await
        .expect("it ended, not waited on")
        .expect("turn");
    tighten.await.expect("set");
    assert_eq!(out.answer, "Working");
    assert!(log(work.path()).contains(r#""method":"session/cancel""#));
    assert!(seen.0.iter().any(|s| s.contains("plan")), "{:?}", seen.0);
}
