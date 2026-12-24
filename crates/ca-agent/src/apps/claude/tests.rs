//! The Claude Code source against a scripted app speaking stream-json, with the control messages of its SDK
//! (`--permission-prompt-tool stdio`).

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::*;
use crate::apps::fake::{App, pair};
use crate::apps::peer::Wire;
use crate::apps::{AppKind, Tool};
use crate::policy::Mode;

fn settings(mode: Mode, model: Option<&str>, thinking: ca_llm::Thinking) -> TurnSettings {
    TurnSettings { model: model.map(str::to_string), thinking, mode, cwd: "/w".into() }
}

/// A source whose turns are each given the next of `apps`' peers; the arguments of each turn are kept.
type Apps = Arc<Mutex<Vec<App>>>;
type Argv = Arc<Mutex<Vec<Vec<String>>>>;

fn source(resume: Option<&str>) -> (Claude, Apps, Argv) {
    let apps = Arc::new(Mutex::new(Vec::new()));
    let argv = Arc::new(Mutex::new(Vec::new()));
    let (a, v) = (apps.clone(), argv.clone());
    let spawn: Spawn = Box::new(move |args: &[String]| {
        v.lock().expect("lock").push(args.to_vec());
        let (peer, app) = pair(Wire::Lines);
        a.lock().expect("lock").push(app);
        Ok(peer)
    });
    (Claude::with_spawn(spawn, resume.map(str::to_string)), apps, argv)
}

/// The app of the turn that is beginning, once it is started (ten seconds at most).
async fn started(apps: &Arc<Mutex<Vec<App>>>) -> App {
    for _ in 0..1000 {
        if let Some(a) = apps.lock().expect("lock").pop() {
            return a;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the app was never started")
}

/// The app's side of a turn's start: the SDK's `initialize`, answered, then the person's message.
async fn opened(app: &mut App) -> Value {
    let init = app.next().await;
    assert_eq!(
        (init["type"].as_str(), init["request"]["subtype"].as_str()),
        (Some("control_request"), Some("initialize"))
    );
    app.say(json!({"type": "control_response", "response": {"subtype": "success", "request_id": init["request_id"], "response": {}}}))
        .await;
    let user = app.next().await;
    assert_eq!(user["type"], "user");
    user
}

fn delta(kind: &str, field: &str, text: &str) -> Value {
    json!({"type": "stream_event", "uuid": "u", "session_id": "c1", "parent_tool_use_id": null,
        "event": {"type": "content_block_delta", "index": 0, "delta": {"type": kind, field: text}}})
}

async fn all(c: &mut Claude, allow: bool) -> Result<Vec<Got>, AppError> {
    let mut got = vec![];
    loop {
        let g = c.next().await?;
        if let Got::Ask { ask, .. } = &g {
            c.answer(*ask, allow).await?;
        }
        let done = matches!(g, Got::Done(_));
        got.push(g);
        if done {
            return Ok(got);
        }
    }
}

#[test]
fn a_turn_is_bounded_to_the_persons_own_settings_and_never_bare_or_bypassing() {
    let a = args(&settings(Mode::Yolo, Some("opus"), ca_llm::Thinking::Level("high".into())), Some("c1"));
    let joined = a.join(" ");
    for must in [
        "-p",
        "--output-format stream-json",
        "--input-format stream-json",
        "--verbose",
        "--include-partial-messages",
        "--permission-prompt-tool stdio",
        "--permission-mode default",
        "--setting-sources user",
        "--strict-mcp-config",
        "--model opus",
        "--effort high",
        "--resume c1",
    ] {
        assert!(joined.contains(must), "{must}: {joined}");
    }
    for never in ["--bare", "bypassPermissions", "--dangerously", "acceptEdits"] {
        assert!(!joined.contains(never), "{never}: {joined}");
    }
    let plan = args(&settings(Mode::Plan, None, ca_llm::Thinking::Off), None).join(" ");
    assert!(plan.contains("--permission-mode plan") && plan.contains("--thinking disabled"), "{plan}");
    assert!(!plan.contains("--resume") && !plan.contains("--model") && !plan.contains("--effort"), "{plan}");
    assert!(bounds_named(
        "  --setting-sources <sources>  ...\n  --strict-mcp-config  Only use MCP servers from --mcp-config"
    ));
    assert!(
        !bounds_named("  --mcp-config <configs...>\n  --permission-mode <mode>"),
        "an app that cannot keep a project's hooks out"
    );
}

#[tokio::test]
async fn a_turn_streams_asks_and_ends_with_its_session_and_usage() {
    let (mut c, apps, argv) = source(None);
    let begun = tokio::spawn(async move {
        c.begin("fix it", &settings(Mode::Ask, None, ca_llm::Thinking::Default)).await.map(|()| c)
    });
    // The app is started when the turn begins.
    let mut app = started(&apps).await;
    let user = opened(&mut app).await;
    assert_eq!(user["message"], json!({"role": "user", "content": [{"type": "text", "text": "fix it"}]}));
    let mut c = begun.await.expect("ran").expect("begun");
    let script = tokio::spawn(async move {
        app.say(
            json!({"type": "system", "subtype": "init", "session_id": "c1", "model": "m", "permissionMode": "default"}),
        )
        .await;
        app.say(delta("thinking_delta", "thinking", "Let me see.")).await;
        app.say(delta("text_delta", "text", "Running.")).await;
        app.say(json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "Running."},
            {"type": "tool_use", "id": "tu1", "name": "Bash", "input": {"command": "cargo test", "description": "tests"}}]}}))
            .await;
        app.say(json!({"type": "control_request", "request_id": "q1", "request": {"subtype": "can_use_tool",
            "tool_name": "Bash", "input": {"command": "cargo test", "description": "tests"}, "tool_use_id": "tu1"}}))
            .await;
        let said = app.next().await;
        assert_eq!(
            said,
            json!({"type": "control_response", "response": {"subtype": "success", "request_id": "q1",
                "response": {"behavior": "allow", "updatedInput": {"command": "cargo test", "description": "tests"}}}})
        );
        app.say(json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "tu1",
            "content": [{"type": "text", "text": "12 passed"}], "is_error": false}]}}))
            .await;
        app.say(json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "tu2", "name": "Read",
            "input": {"file_path": "/w/src/lib.rs"}}]}}))
            .await;
        app.say(json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "tu2", "content": "fn x() {}"}]}}))
            .await;
        app.say(json!({"type": "system", "subtype": "api_retry", "attempt": 1, "error": "rate_limit"})).await;
        app.say(json!({"type": "some_new_type", "x": 1})).await;
        app.say(delta("text_delta", "text", " Done.")).await;
        app.say(json!({"type": "assistant", "message": {"content": [{"type": "text", "text": " Done."}]}})).await;
        app.say(json!({"type": "result", "subtype": "success", "is_error": false, "duration_ms": 5, "num_turns": 2,
            "session_id": "c1", "result": "Running. Done.", "total_cost_usd": 0.5,
            "usage": {"input_tokens": 10, "cache_read_input_tokens": 90, "cache_creation_input_tokens": 5, "output_tokens": 20}}))
            .await;
        app
    });
    let got = all(&mut c, true).await.expect("turn");
    script.await.expect("script");
    let bash = Tool {
        id: "tu1".into(),
        name: "run_shell".into(),
        kind: ca_tools::Kind::Shell,
        subject: "cargo test".into(),
        arguments: json!({"command": "cargo test", "description": "tests"}),
        structured: true,
        paths: vec![],
    };
    let read = Tool {
        id: "tu2".into(),
        name: "read_file".into(),
        kind: ca_tools::Kind::Read,
        subject: "/w/src/lib.rs".into(),
        arguments: json!({"file_path": "/w/src/lib.rs"}),
        structured: true,
        paths: vec!["/w/src/lib.rs".into()],
    };
    assert_eq!(
        got,
        vec![
            Got::Session("c1".into()),
            Got::Thinking("Let me see.".into()),
            Got::Text("Running.".into()),
            Got::Ask { ask: 1, tool: bash.clone() },
            Got::ToolStart(bash),
            Got::ToolEnd { id: "tu1".into(), text: "12 passed".into(), is_error: false, wrote: vec![] },
            Got::ToolStart(read),
            Got::ToolEnd { id: "tu2".into(), text: "fn x() {}".into(), is_error: false, wrote: vec![] },
            Got::Notice("Claude Code is trying again (rate_limit)".into()),
            Got::Text(" Done.".into()),
            Got::Usage(ca_llm::Usage { prompt: 105, cached: 90, completion: 20, reasoning: 0 }),
            Got::Done("end_turn".into()),
        ]
    );
    assert_eq!(argv.lock().expect("lock").len(), 1);
}

#[tokio::test]
async fn the_next_turn_resumes_the_apps_session_and_a_denied_call_says_why() {
    let (mut c, apps, argv) = source(Some("c0"));
    for (n, allow) in [(0, false), (1, true)] {
        let begun = tokio::spawn(async move {
            c.begin("go", &settings(Mode::Ask, None, ca_llm::Thinking::Default)).await.map(|()| c)
        });
        let mut app = started(&apps).await;
        opened(&mut app).await;
        c = begun.await.expect("ran").expect("begun");
        let script = tokio::spawn(async move {
            app.say(json!({"type": "system", "subtype": "init", "session_id": "c1", "permissionMode": "default"}))
                .await;
            app.say(json!({"type": "control_request", "request_id": "q9", "request": {"subtype": "mcp_message", "message": {}}})).await;
            let refused = app.next().await;
            assert_eq!(refused["response"]["subtype"], "error", "{refused}");
            app.say(json!({"type": "control_request", "request_id": "q2", "request": {"subtype": "can_use_tool",
                "tool_name": "Write", "input": {"file_path": "/w/a.txt", "content": "x"}, "tool_use_id": "tu3"}}))
                .await;
            let said = app.next().await;
            app.say(
                json!({"type": "result", "subtype": "success", "is_error": false, "session_id": "c1", "usage": {}}),
            )
            .await;
            said
        });
        let got = all(&mut c, allow).await.expect("turn");
        let said = script.await.expect("script");
        if n == 0 {
            assert_eq!(said["response"]["response"]["behavior"], "deny", "{said}");
            assert!(said["response"]["response"]["message"].as_str().is_some_and(|m| !m.is_empty()));
            let Some(Got::Ask { tool, .. }) = got.iter().find(|g| matches!(g, Got::Ask { .. })) else {
                panic!("asked")
            };
            assert_eq!(
                (tool.name.as_str(), tool.kind, tool.subject.as_str()),
                ("write_file", ca_tools::Kind::Edit, "/w/a.txt")
            );
        } else {
            assert_eq!(said["response"]["response"]["behavior"], "allow", "{said}");
        }
    }
    let argv = argv.lock().expect("lock").clone();
    let resumed = |a: &Vec<String>| a.windows(2).find(|w| w[0] == "--resume").map(|w| w[1].clone());
    assert_eq!((resumed(&argv[0]), resumed(&argv[1])), (Some("c0".into()), Some("c1".into())));
}

#[tokio::test]
async fn a_bypassing_app_a_sign_in_wanted_and_a_cancel_each_end_the_turn_as_they_should() {
    // An app that says it runs without asking is not used.
    let (mut c, apps, _) = source(None);
    let begun =
        tokio::spawn(
            async move { c.begin("go", &settings(Mode::Ask, None, ca_llm::Thinking::Default)).await.map(|()| c) },
        );
    let mut app = started(&apps).await;
    opened(&mut app).await;
    let mut c = begun.await.expect("ran").expect("begun");
    app.say(json!({"type": "system", "subtype": "init", "session_id": "c1", "permissionMode": "bypassPermissions"}))
        .await;
    let e = all(&mut c, true).await.expect_err("refused");
    assert!(e.to_string().contains("without asking"), "{e}");

    // Not signed in: said as the app's own sign-in.
    let begun =
        tokio::spawn(
            async move { c.begin("go", &settings(Mode::Ask, None, ca_llm::Thinking::Default)).await.map(|()| c) },
        );
    let mut app = started(&apps).await;
    opened(&mut app).await;
    let mut c = begun.await.expect("ran").expect("begun");
    app.say(json!({"type": "result", "subtype": "success", "is_error": true, "session_id": "c1",
        "result": "Invalid API key · Please run /login"}))
        .await;
    assert_eq!(all(&mut c, true).await.expect_err("signed out"), AppError::SignIn(AppKind::ClaudeCode.into()));

    // A cancel interrupts it, and the turn ends cancelled.
    let begun =
        tokio::spawn(
            async move { c.begin("go", &settings(Mode::Ask, None, ca_llm::Thinking::Default)).await.map(|()| c) },
        );
    let mut app = started(&apps).await;
    opened(&mut app).await;
    let mut c = begun.await.expect("ran").expect("begun");
    c.cancel().await;
    let interrupt = app.next().await;
    assert_eq!(interrupt["request"]["subtype"], "interrupt");
    app.say(json!({"type": "result", "subtype": "error_during_execution", "is_error": true, "session_id": "c1"})).await;
    assert_eq!(c.next().await, Ok(Got::Done("cancelled".into())));
}

#[tokio::test]
async fn a_kept_session_the_app_cannot_take_up_is_begun_anew_once_and_said() {
    // The run given the kept session ends before it answers its start; then one that refuses the session at once.
    for refuses_late in [false, true] {
        let (mut c, apps, argv) = source(Some("gone"));
        let begun = tokio::spawn(async move {
            c.begin("go on", &settings(Mode::Ask, None, ca_llm::Thinking::Default)).await.map(|()| c)
        });
        let mut app = started(&apps).await;
        if refuses_late {
            opened(&mut app).await;
            app.say(json!({"type": "result", "subtype": "error_during_execution", "is_error": true,
                "result": "No conversation found with session ID: gone"}))
                .await;
        } else {
            // It ends with no word of why: judged by where it ended, not by its words.
            app.next().await;
        }
        drop(app);
        let script = tokio::spawn(async move {
            let mut app = started(&apps).await;
            let user = opened(&mut app).await;
            app.say(json!({"type": "system", "subtype": "init", "session_id": "c2", "permissionMode": "default"}))
                .await;
            app.say(json!({"type": "result", "subtype": "success", "is_error": false, "session_id": "c2"})).await;
            user
        });
        let mut c = begun.await.expect("ran").expect("begun");
        let got = all(&mut c, true).await.expect("turn");
        let user = script.await.expect("script");
        assert_eq!(user["message"]["content"][0]["text"], "go on", "the person's words, given again");
        assert!(got.iter().any(|g| matches!(g, Got::Notice(n) if n.contains("could not take up"))), "{got:?}");
        assert!(got.contains(&Got::Session("c2".into())));
        let argv = argv.lock().expect("lock").clone();
        assert_eq!(argv.len(), 2);
        assert!(argv[0].contains(&"--resume".to_string()) && !argv[1].contains(&"--resume".to_string()));
    }
}

#[test]
fn a_search_whose_pattern_leads_out_of_the_folders_asks() {
    for input in [
        json!({"pattern": "/home/u/.ssh/*"}),
        json!({"pattern": "~/.ssh/*"}),
        json!({"pattern": "../../secrets/**"}),
        json!({"pattern": "fn main", "glob": "/etc/**"}),
    ] {
        let t = tool_of("t1", "Glob", &input);
        assert!(!t.structured, "{input}");
    }
    assert!(!tool_of("t1", "Grep", &json!({"pattern": "fn main", "glob": "/etc/**"})).structured);
    assert!(
        tool_of("t1", "Grep", &json!({"pattern": "/usr/bin/env", "glob": "*.sh"})).structured,
        "a search, not a place"
    );
    assert!(tool_of("t1", "Glob", &json!({"pattern": "src/**/*.rs"})).structured);
}
