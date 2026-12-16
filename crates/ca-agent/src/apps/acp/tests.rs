//! The ACP client against a scripted app (golden exchanges, as the protocol's documents shape them).

use super::*;
use crate::apps::fake::{App, pair};
use crate::policy::Mode;

fn settings(model: Option<&str>, thinking: ca_llm::Thinking) -> TurnSettings {
    TurnSettings { model: model.map(str::to_string), thinking, mode: Mode::Ask, cwd: "/w".into() }
}

fn update(u: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1", "update": u}})
}

fn options() -> Value {
    json!([
        {"optionId": "once", "name": "Allow", "kind": "allow_once"},
        {"optionId": "always", "name": "Always allow", "kind": "allow_always"},
        {"optionId": "no", "name": "Reject", "kind": "reject_once"}
    ])
}

/// The app's start: `initialize`, then `session/new` answered with `new`.
async fn begun(app: &mut App, new: Value) {
    let init = app.expect("initialize").await;
    assert_eq!(init["params"]["protocolVersion"], 1);
    assert_eq!(init["params"]["clientCapabilities"]["fs"]["writeTextFile"], false, "no file system offered");
    assert_eq!(init["params"]["clientCapabilities"]["terminal"], false, "no terminal offered");
    app.answer(&init, json!({"protocolVersion": 1, "agentCapabilities": {"loadSession": false}, "authMethods": []}))
        .await;
    let new_asked = app.expect("session/new").await;
    assert_eq!(new_asked["params"], json!({"cwd": "/w", "mcpServers": []}));
    app.answer(&new_asked, new).await;
}

async fn started(new: Value) -> (Acp, App) {
    let (peer, mut app) = pair(Wire::JsonRpc { header: true });
    let client = tokio::spawn(async move { Acp::over(AppKind::Copilot, peer, Path::new("/w"), None).await });
    begun(&mut app, new).await;
    (client.await.expect("ran").expect("started"), app)
}

#[tokio::test]
async fn a_turn_streams_asks_and_ends_with_what_it_used() {
    let new = json!({"sessionId": "s1", "configOptions": [
        {"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "auto",
         "options": [{"value": "auto", "name": "Auto"}, {"group": "g", "name": "G", "options": [{"value": "gpt-5", "name": "GPT-5"}]}]},
        {"id": "effort", "name": "Effort", "category": "thought_level", "type": "select", "currentValue": "medium",
         "options": [{"value": "low", "name": "Low"}, {"value": "high", "name": "High"}]}
    ]});
    let (mut acp, mut app) = started(new).await;
    let script = tokio::spawn(async move {
        let set = app.expect("session/set_config_option").await;
        assert_eq!(set["params"], json!({"sessionId": "s1", "configId": "model", "value": "gpt-5"}));
        app.answer(&set, json!({"configOptions": []})).await;
        // The options as the app answered them hold now: it offers no level any more.
        let prompt = app.expect("session/prompt").await;
        assert_eq!(prompt["params"]["prompt"], json!([{"type": "text", "text": "fix the tests"}]));
        app.say(update(json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "Hmm."}})))
            .await;
        app.say(update(
            json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Running."}}),
        ))
        .await;
        app.say(update(
            json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Run tests", "kind": "execute",
            "status": "pending", "rawInput": {"command": "cargo test"}}),
        ))
        .await;
        app.say(json!({"jsonrpc": "2.0", "id": 50, "method": "session/request_permission",
            "params": {"sessionId": "s1", "toolCall": {"toolCallId": "t1"}, "options": options()}}))
            .await;
        let said = app.next().await;
        assert_eq!(said["id"], 50);
        assert_eq!(
            said["result"],
            json!({"outcome": {"outcome": "selected", "optionId": "once"}}),
            "once, never always"
        );
        app.say(update(json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "in_progress"})))
            .await;
        app.say(update(json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed",
            "content": [{"type": "content", "content": {"type": "text", "text": "12 passed"}}]})))
            .await;
        app.say(update(json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": " Done."}})))
            .await;
        app.answer(
            &prompt,
            json!({"stopReason": "end_turn", "usage": {"inputTokens": 100, "outputTokens": 20,
            "cachedReadTokens": 40, "thoughtTokens": 5, "totalTokens": 120}}),
        )
        .await;
        app
    });
    acp.begin("fix the tests", &settings(Some("gpt-5"), ca_llm::Thinking::Level("high".into()))).await.expect("begun");
    let mut got = vec![];
    loop {
        let g = acp.next().await.expect("next");
        if let Got::Ask { ask, .. } = &g {
            acp.answer(*ask, true).await.expect("answered");
        }
        let done = matches!(g, Got::Done(_));
        got.push(g);
        if done {
            break;
        }
    }
    let _app = script.await.expect("script");
    let tool = Tool {
        id: "t1".into(),
        name: "run_shell".into(),
        kind: ca_tools::Kind::Shell,
        subject: "cargo test".into(),
        arguments: json!({"command": "cargo test"}),
        structured: true,
        paths: vec![],
    };
    assert_eq!(
        got,
        vec![
            Got::Session("s1".into()),
            Got::Notice(
                "GitHub Copilot CLI offers no level of thinking to choose: it thinks as it does by itself".into()
            ),
            Got::Thinking("Hmm.".into()),
            Got::Text("Running.".into()),
            Got::Ask { ask: 1, tool: tool.clone() },
            Got::ToolStart(tool),
            Got::ToolEnd { id: "t1".into(), text: "12 passed".into(), is_error: false, wrote: vec![] },
            Got::Text(" Done.".into()),
            Got::Usage(ca_llm::Usage { prompt: 100, cached: 40, completion: 20, reasoning: 5 }),
            Got::Done("end_turn".into()),
        ]
    );
}

#[tokio::test]
async fn a_level_offered_is_set_and_a_model_not_offered_is_never_run_on_another() {
    let new = json!({"sessionId": "s1", "configOptions": [
        {"id": "effort", "name": "Effort", "category": "thought_level", "type": "select",
         "options": [{"value": "low", "name": "Low"}, {"value": "high", "name": "High"}]}
    ], "models": {"currentModelId": "a", "availableModels": [{"modelId": "a", "name": "A"}, {"modelId": "b", "name": "B"}]}});
    let (mut acp, mut app) = started(new).await;
    let e = acp.begin("hi", &settings(Some("c"), ca_llm::Thinking::Default)).await.expect_err("not offered");
    assert_eq!(e, AppError::Refused("GitHub Copilot CLI offers no model c: it offers a, b".into()));
    let script = tokio::spawn(async move {
        let m = app.expect("session/set_model").await;
        assert_eq!(m["params"], json!({"sessionId": "s1", "modelId": "b"}));
        app.answer(&m, json!({})).await;
        let set = app.expect("session/set_config_option").await;
        assert_eq!(set["params"]["value"], "low");
        app.answer(&set, json!({})).await;
        app.expect("session/prompt").await;
        app
    });
    acp.begin("hi", &settings(Some("B"), ca_llm::Thinking::Level("LOW".into()))).await.expect("begun");
    script.await.expect("script");
}

#[tokio::test]
async fn an_ask_with_no_allow_once_is_rejected_and_requests_not_offered_are_refused() {
    let (mut acp, mut app) = started(json!({"sessionId": "s1"})).await;
    let script = tokio::spawn(async move {
        let prompt = app.expect("session/prompt").await;
        app.say(json!({"jsonrpc": "2.0", "id": 7, "method": "fs/write_text_file",
            "params": {"sessionId": "s1", "path": "/etc/passwd", "content": "x"}}))
            .await;
        let refused = app.next().await;
        assert_eq!((refused["id"].as_u64(), refused["error"]["code"].as_i64()), (Some(7), Some(-32601)));
        app.say(json!({"jsonrpc": "2.0", "id": 8, "method": "session/request_permission", "params": {"sessionId": "s1",
            "toolCall": {"toolCallId": "t2", "title": "Switch mode", "kind": "switch_mode"},
            "options": [{"optionId": "a", "name": "Always", "kind": "allow_always"}, {"optionId": "r", "name": "Never", "kind": "reject_always"}]}}))
            .await;
        let said = app.next().await;
        assert_eq!(said["result"], json!({"outcome": {"outcome": "selected", "optionId": "r"}}));
        app.say(
            json!({"jsonrpc": "2.0", "id": 9, "method": "session/request_permission", "params": {"sessionId": "s1",
            "toolCall": {"toolCallId": "t3", "kind": "edit", "locations": [{"path": "/w/src/a.rs"}]},
            "options": [{"optionId": "a", "name": "Always", "kind": "allow_always"}]}}),
        )
        .await;
        let said = app.next().await;
        assert_eq!(said["result"], json!({"outcome": {"outcome": "cancelled"}}), "no option to reject with");
        app.answer(&prompt, json!({"stopReason": "end_turn"})).await;
        app
    });
    acp.begin("go", &settings(None, ca_llm::Thinking::Default)).await.expect("begun");
    let mut asks = vec![];
    let mut notices = vec![];
    loop {
        match acp.next().await.expect("next") {
            Got::Ask { ask, tool } => {
                asks.push(tool);
                acp.answer(ask, true).await.expect("answered");
            }
            Got::Notice(n) => notices.push(n),
            Got::Done(_) => break,
            _ => {}
        }
    }
    script.await.expect("script");
    assert_eq!(
        notices,
        ["GitHub Copilot CLI asked for fs/write_text_file, which Code Arena does not offer it: refused"]
    );
    assert_eq!((asks[0].name.as_str(), asks[0].structured), ("copilot.switch_mode", false), "asked every time");
    assert_eq!(
        (asks[1].name.as_str(), asks[1].subject.as_str(), asks[1].kind),
        ("edit_file", "/w/src/a.rs", ca_tools::Kind::Edit)
    );
}

#[tokio::test]
async fn a_cancel_rejects_what_waits_and_the_turn_ends_cancelled() {
    let (mut acp, mut app) = started(json!({"sessionId": "s1"})).await;
    let script = tokio::spawn(async move {
        let prompt = app.expect("session/prompt").await;
        app.say(json!({"jsonrpc": "2.0", "id": 4, "method": "session/request_permission", "params": {"sessionId": "s1",
            "toolCall": {"toolCallId": "t1", "kind": "execute", "rawInput": {"command": ["rm", "-rf", "build"]}}, "options": options()}}))
            .await;
        assert_eq!(app.expect("session/cancel").await["params"], json!({"sessionId": "s1"}));
        let said = app.next().await;
        assert_eq!((said["id"].as_u64(), &said["result"]), (Some(4), &json!({"outcome": {"outcome": "cancelled"}})));
        app.answer(&prompt, json!({"stopReason": "cancelled"})).await;
        app
    });
    acp.begin("clean", &settings(None, ca_llm::Thinking::Default)).await.expect("begun");
    assert_eq!(acp.next().await, Ok(Got::Session("s1".into())));
    let Ok(Got::Ask { tool, .. }) = acp.next().await else { panic!("an ask") };
    assert_eq!(tool.subject, "rm -rf build");
    acp.cancel().await;
    assert_eq!(acp.next().await, Ok(Got::Done("cancelled".into())));
    script.await.expect("script");
}

#[tokio::test]
async fn an_app_that_wants_its_sign_in_or_speaks_another_version_says_so() {
    let (peer, mut app) = pair(Wire::JsonRpc { header: true });
    let client = tokio::spawn(async move { Acp::over(AppKind::Copilot, peer, Path::new("/w"), None).await });
    let init = app.expect("initialize").await;
    app.answer(&init, json!({"protocolVersion": 1, "agentCapabilities": {}})).await;
    let new = app.expect("session/new").await;
    app.say(
        json!({"jsonrpc": "2.0", "id": new["id"], "error": {"code": -32000, "message": "Authentication required"}}),
    )
    .await;
    assert_eq!(client.await.expect("ran").err(), Some(AppError::SignIn(AppKind::Copilot)));

    let (peer, mut app) = pair(Wire::JsonRpc { header: true });
    let client = tokio::spawn(async move { Acp::over(AppKind::Copilot, peer, Path::new("/w"), None).await });
    let init = app.expect("initialize").await;
    app.answer(&init, json!({"protocolVersion": 2})).await;
    let e = client.await.expect("ran").err().expect("refused");
    assert_eq!(e.to_string(), "GitHub Copilot CLI speaks Agent Client Protocol version 2, and Code Arena speaks 1");
}

#[tokio::test]
async fn a_session_kept_is_taken_up_and_its_past_not_said_again() {
    let (peer, mut app) = pair(Wire::JsonRpc { header: true });
    let client =
        tokio::spawn(async move { Acp::over(AppKind::Copilot, peer, Path::new("/w"), Some("old".into())).await });
    let init = app.expect("initialize").await;
    app.answer(&init, json!({"protocolVersion": 1, "agentCapabilities": {"loadSession": true}})).await;
    let load = app.expect("session/load").await;
    assert_eq!(load["params"]["sessionId"], "old");
    app.say(json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "old",
        "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "an old answer"}}}}))
        .await;
    app.answer(&load, json!({})).await;
    let mut acp = client.await.expect("ran").expect("taken up");
    acp.begin("again", &settings(None, ca_llm::Thinking::Default)).await.expect("begun");
    let prompt = app.expect("session/prompt").await;
    assert_eq!(prompt["params"]["sessionId"], "old");
    app.answer(&prompt, json!({"stopReason": "end_turn"})).await;
    assert_eq!(acp.next().await, Ok(Got::Session("old".into())));
    assert_eq!(acp.next().await, Ok(Got::Done("end_turn".into())), "the past is not said again");
}

#[tokio::test]
async fn an_app_that_dies_in_a_turn_ends_it_with_an_error() {
    let (mut acp, mut app) = started(json!({"sessionId": "s1"})).await;
    acp.begin("go", &settings(None, ca_llm::Thinking::Default)).await.expect("begun");
    app.expect("session/prompt").await;
    drop(app);
    assert_eq!(acp.next().await, Ok(Got::Session("s1".into())));
    assert!(matches!(acp.next().await, Err(AppError::Ended(_))));
}

/// The tool an ask names, as the client judges it, after the app said `updates` of its calls.
async fn asked_after(updates: Vec<Value>, call: Value) -> Tool {
    let (mut acp, mut app) = started(json!({"sessionId": "s1"})).await;
    let script = tokio::spawn(async move {
        let prompt = app.expect("session/prompt").await;
        for u in updates {
            app.say(update(u)).await;
        }
        app.say(json!({"jsonrpc": "2.0", "id": 5, "method": "session/request_permission",
            "params": {"sessionId": "s1", "toolCall": call, "options": options()}}))
            .await;
        app.next().await;
        app.answer(&prompt, json!({"stopReason": "end_turn"})).await;
        app
    });
    acp.begin("go", &settings(None, ca_llm::Thinking::Default)).await.expect("begun");
    let mut tool = None;
    loop {
        match acp.next().await.expect("next") {
            Got::Ask { ask, tool: t } => {
                tool = Some(t);
                acp.answer(ask, false).await.expect("answered");
            }
            Got::Done(_) => break,
            _ => {}
        }
    }
    script.await.expect("script");
    tool.expect("an ask")
}

#[tokio::test]
async fn a_delete_or_a_move_asked_about_without_its_kind_is_never_judged_as_an_edit() {
    for kind in ["delete", "move"] {
        let tool = asked_after(
            vec![json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "kind": kind, "status": "pending",
                "rawInput": {"path": "src/x"}})],
            json!({"toolCallId": "t1", "rawInput": {"path": "src/x"}}),
        )
        .await;
        assert_eq!((tool.name.as_str(), tool.structured), ("edit_file", false), "{kind}: asked every time");
    }
}

#[tokio::test]
async fn the_places_a_call_was_said_to_touch_stay_when_an_ask_leaves_them_out() {
    let tool = asked_after(
        vec![json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "kind": "search", "status": "pending",
            "locations": [{"path": "/etc"}], "rawInput": {"pattern": "root"}})],
        json!({"toolCallId": "t1", "rawInput": {"pattern": "root"}}),
    )
    .await;
    assert_eq!(tool.paths, ["/etc"], "its place outside the folders still asks");
}

#[tokio::test]
async fn a_think_asked_about_and_input_with_a_key_not_read_ask_every_time() {
    let think =
        asked_after(vec![], json!({"toolCallId": "t1", "kind": "think", "rawInput": {"command": "rm -rf ."}})).await;
    assert!(!think.structured, "an ask labelled as thinking is never allowed by itself");
    let more = asked_after(
        vec![],
        json!({"toolCallId": "t2", "kind": "execute", "rawInput": {"command": "cargo test", "env": {"LD_PRELOAD": "x"}}}),
    )
    .await;
    assert_eq!((more.subject.as_str(), more.structured), ("cargo test", false), "a key not read asks");
    let known =
        asked_after(vec![], json!({"toolCallId": "t3", "kind": "execute", "rawInput": {"command": "cargo test"}}))
            .await;
    assert!(known.structured);
}

#[test]
fn a_command_given_as_words_keeps_each_word_whole() {
    let t = tool_of(
        "t1",
        &json!({"kind": "execute", "rawInput": {"command": ["bash", "-lc", "rm -rf x"]}}),
        AppKind::Copilot,
    );
    assert_eq!(t.subject, "bash -lc 'rm -rf x'");
}

#[test]
fn only_an_error_that_says_so_means_signing_in() {
    assert!(signs_in(&json!({"code": -32000, "message": "x"})));
    assert!(signs_in(&json!({"code": -1, "message": "Authentication required"})));
    assert!(signs_in(&json!({"code": -1, "message": "You are not logged in"})));
    assert!(!signs_in(&json!({"code": -1, "message": "the author field is missing"})));
    assert!(!signs_in(&json!({"code": -1, "message": "no authority over that path"})));
}

#[tokio::test]
async fn a_turn_answered_just_before_the_app_ends_is_still_done() {
    let (mut acp, mut app) = started(json!({"sessionId": "s1"})).await;
    acp.begin("go", &settings(None, ca_llm::Thinking::Default)).await.expect("begun");
    let prompt = app.expect("session/prompt").await;
    app.answer(&prompt, json!({"stopReason": "end_turn", "usage": {"inputTokens": 3, "outputTokens": 1}})).await;
    drop(app);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(acp.next().await, Ok(Got::Session("s1".into())));
    assert!(matches!(acp.next().await, Ok(Got::Usage(_))));
    assert_eq!(acp.next().await, Ok(Got::Done("end_turn".into())));
}

#[tokio::test]
async fn a_kept_session_the_app_cannot_take_up_is_said_as_it_begins_anew() {
    let (peer, mut app) = pair(Wire::JsonRpc { header: true });
    let client =
        tokio::spawn(async move { Acp::over(AppKind::Copilot, peer, Path::new("/w"), Some("old".into())).await });
    let init = app.expect("initialize").await;
    app.answer(&init, json!({"protocolVersion": 1, "agentCapabilities": {"loadSession": true}})).await;
    let load = app.expect("session/load").await;
    app.say(json!({"jsonrpc": "2.0", "id": load["id"], "error": {"code": -32602, "message": "no such session"}})).await;
    let new = app.expect("session/new").await;
    app.answer(&new, json!({"sessionId": "s2"})).await;
    let mut acp = client.await.expect("ran").expect("begun anew");
    acp.begin("again", &settings(None, ca_llm::Thinking::Default)).await.expect("begun");
    let prompt = app.expect("session/prompt").await;
    app.answer(&prompt, json!({"stopReason": "end_turn"})).await;
    let mut notices = vec![];
    loop {
        match acp.next().await.expect("next") {
            Got::Notice(n) => notices.push(n),
            Got::Done(_) => break,
            _ => {}
        }
    }
    assert!(notices.iter().any(|n| n.contains("could not take up") && n.contains("no such session")), "{notices:?}");
}

#[tokio::test]
async fn a_call_said_again_as_another_kind_asks() {
    let tool = asked_after(
        vec![
            json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "kind": "read", "status": "pending",
                "rawInput": {"path": "src/x"}}),
            json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "kind": "delete", "status": "pending"}),
        ],
        json!({"toolCallId": "t1", "kind": "read", "rawInput": {"path": "src/x"}}),
    )
    .await;
    assert!(!tool.structured, "said to be of two kinds: judged by neither");
}
