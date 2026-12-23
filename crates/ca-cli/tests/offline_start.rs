//! A start while the gateway lists no model (it is down, or the network is) takes the list kept from the last time.

use std::process::Command;

use serde_json::json;
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test(flavor = "multi_thread")]
async fn a_run_with_no_model_named_takes_the_kept_list_when_none_can_be_listed() {
    let home = tempfile::tempdir().expect("home");
    let folder = tempfile::tempdir().expect("folder");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "tools.sandbox": "off",
        "memory.autoCapture": false, "arena.syncChats": false});
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    let gateway = MockServer::start().await;
    let answer = json!({"choices": [{"delta": {"content": "Said."}, "finish_reason": "stop"}]});
    let chat = || {
        Mock::given(path("/v1/chat/completions")).respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(format!("data: {answer}\n\ndata: [DONE]\n\n")),
        )
    };
    let run = || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
        c.env_remove("ARENA_MCP_URL").env_remove("CODE_ARENA_MODE").env_remove("ARENA_MODEL");
        c.env("CODE_ARENA_HOME", home.path()).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
        c.env("ARENA_URL", "http://127.0.0.1:9").env("ARENA_API_KEY", "sk-test-only").env("ARENA_PROJECT", "p-test");
        c.env("ARENA_GATEWAY_URL", gateway.uri());
        c.args(["-p", "say it", "-C"]).arg(folder.path());
        c.output().expect("runs")
    };
    chat().mount(&gateway).await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "qwen"}]})))
        .mount(&gateway)
        .await;
    let first = run();
    assert!(first.status.success(), "{}", String::from_utf8_lossy(&first.stderr));
    // The listing fails from here on; the model itself answers.
    gateway.reset().await;
    chat().mount(&gateway).await;
    let second = run();
    let said = String::from_utf8_lossy(&second.stderr);
    assert!(second.status.success(), "{said}");
    assert!(said.contains("the list kept from the last time"), "{said}");
    assert!(String::from_utf8_lossy(&second.stdout).contains("Said."));
}
