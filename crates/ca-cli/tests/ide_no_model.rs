//! A message sent while the session has no model, against the program as people run it: why there is none is said as it
//! is, and the words go back into the box.

use std::io::BufRead;
use std::process::Command;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Ide {
    child: std::process::Child,
    page: Page,
    _dirs: (tempfile::TempDir, tempfile::TempDir),
}

impl Drop for Ide {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The IDE on a folder it trusts, signed in to `gateway`, and its page.
async fn ide(gateway: &str) -> Ide {
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    for d in ["config", "data"] {
        std::fs::create_dir(home.path().join(d)).expect("made");
    }
    let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
        "update.check": false});
    std::fs::write(home.path().join("config/settings.json"), settings.to_string()).expect("settings");
    std::fs::write(home.path().join("config/credentials.json"), "{}").expect("credentials");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let trust = json!({"folders": {root.display().to_string(): true}});
    std::fs::write(home.path().join("data/trust.json"), trust.to_string()).expect("trust");
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE", "ARENA_MODEL"] {
        c.env_remove(v);
    }
    c.args(["ide", "--no-open", "-C"]).arg(folder.path());
    c.env("CODE_ARENA_HOME", home.path()).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    c.env("ARENA_URL", "https://arena.example").env("ARENA_API_KEY", "sk-test-only").env("ARENA_PROJECT", "p-test");
    c.env("ARENA_GATEWAY_URL", gateway).stderr(std::process::Stdio::piped()).stdout(std::process::Stdio::null());
    let mut child = c.spawn().expect("runs");
    let url = std::io::BufReader::new(child.stderr.take().expect("stderr"))
        .lines()
        .map_while(Result::ok)
        .find_map(|l| l.split("The IDE: ").nth(1).map(str::to_string))
        .expect("the address");
    let (base, key) = url.split_once("/?k=").expect("key in it");
    let at = format!("ws://{}/ws", base.trim_start_matches("http://"));
    let mut r =
        tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(at.as_str()).expect("a request");
    r.headers_mut().insert("cookie", format!("code_arena={key}").parse().expect("a cookie"));
    r.headers_mut().insert("origin", base.parse().expect("an origin"));
    let (page, _) = tokio_tungstenite::connect_async(r).await.expect("the page connects");
    Ide { child, page, _dirs: (home, folder) }
}

impl Ide {
    async fn say(&mut self, v: Value) {
        self.page.send(Message::text(v.to_string())).await.expect("sent");
    }

    /// The next message that is the one waited for, and all the notices before it.
    async fn until(&mut self, is: impl Fn(&Value) -> bool) -> (Value, String) {
        let mut said = String::new();
        loop {
            let next = tokio::time::timeout(Duration::from_secs(60), self.page.next());
            let m = next.await.expect("in time").expect("open").expect("read");
            let Message::Text(t) = m else { continue };
            let v: Value = serde_json::from_str(t.as_str()).expect("json");
            if is(&v) {
                return (v, said);
            }
            if v["type"] == "notice" {
                said.push_str(v["text"].as_str().unwrap_or(""));
                said.push('\n');
            }
        }
    }
}

async fn answers_models(server: &MockServer, with: ResponseTemplate) {
    server.reset().await;
    Mock::given(path("/v1/models")).respond_with(with).mount(server).await;
}

fn kind(v: &Value) -> &str {
    v["type"].as_str().unwrap_or("")
}

fn no_model(v: &Value, begins: &str) -> bool {
    v["type"] == "status" && v["no_model_text"].as_str().is_some_and(|t| t.starts_with(begins))
}

#[tokio::test]
async fn a_message_with_nobody_to_say_the_models_asks_again_and_then_goes_back_into_the_box() {
    let server = MockServer::start().await;
    answers_models(&server, ResponseTemplate::new(502)).await;
    let mut ide = ide(&server.uri()).await;
    ide.say(json!({"type": "state"})).await;
    ide.until(|v| v["no_model"] == true && no_model(v, "The gateway could not be asked for its models")).await;
    ide.say(json!({"type": "send", "text": "look at this", "key": "k-1"})).await;
    // It waits while they are asked for again; still nobody says them: its words are given back, by its key. A face
    // forgets the words of a message once it was in the queue, or `took`: it is told neither.
    let (refused, said) = ide.until(|v| ["refused", "queued", "queue", "took"].contains(&kind(v))).await;
    assert_eq!((kind(&refused), &refused["of"], &refused["key"]), ("refused", &json!("send"), &json!("k-1")));
    assert!(said.contains("Your message waits for that.") && !said.contains("look at this"), "{said}");
    assert!(said.contains("The gateway could not be asked for its models"), "{said}");
    assert!(!said.contains("lists no model"), "{said}");
    // The browser's page gives no key: it cannot find the words again, and the notice has them.
    ide.say(json!({"type": "send", "text": "look at that"})).await;
    let (_, said) = ide.until(|v| kind(v) == "refused").await;
    assert!(said.contains("Not sent: look at that"), "{said}");
    // The network is back: sent again, it is answered by the model there is now.
    let list = json!({"data": [{"id": "qwen"}]});
    answers_models(&server, ResponseTemplate::new(200).set_body_json(list)).await;
    let answer = format!("data: {}\n\ndata: [DONE]\n\n", json!({"choices": [{"delta": {"content": "Done."}}]}));
    let stream = ResponseTemplate::new(200).insert_header("content-type", "text/event-stream").set_body_string(answer);
    Mock::given(path("/v1/chat/completions")).respond_with(stream).mount(&server).await;
    ide.say(json!({"type": "send", "text": "look at this", "key": "k-2"})).await;
    let (user, _) = ide.until(|v| v["type"] == "user" || v["type"] == "refused").await;
    assert_eq!((&user["type"], &user["text"]), (&json!("user"), &json!("look at this")), "{user}");
    ide.until(|v| v["type"] == "turn_end").await;
}

#[tokio::test]
async fn a_gateway_that_lists_none_is_said_to_and_the_words_are_given_back() {
    let server = MockServer::start().await;
    answers_models(&server, ResponseTemplate::new(200).set_body_json(json!({"data": []}))).await;
    let mut ide = ide(&server.uri()).await;
    ide.say(json!({"type": "state"})).await;
    ide.until(|v| no_model(v, "The gateway lists no model for your key")).await;
    ide.say(json!({"type": "send", "text": "hello", "key": "k-1"})).await;
    let (got, said) = ide.until(|v| ["refused", "took", "user"].contains(&kind(v))).await;
    assert_eq!((&got["type"], &got["of"], &got["key"]), (&json!("refused"), &json!("send"), &json!("k-1")));
    assert!(said.contains("The gateway lists no model for your key"), "{said}");
}

#[tokio::test]
async fn a_message_that_was_in_the_queue_for_the_first_answer_is_refused_with_its_words() {
    let server = MockServer::start().await;
    answers_models(&server, ResponseTemplate::new(502).set_delay(Duration::from_secs(2))).await;
    let mut ide = ide(&server.uri()).await;
    ide.until(|v| kind(v) == "state").await;
    ide.say(json!({"type": "send", "text": "look at this", "key": "k-1"})).await;
    ide.until(|v| kind(v) == "queued" && v["text"] == "look at this").await;
    let (_, said) = ide.until(|v| kind(v) == "refused").await;
    assert!(said.contains("Not sent: look at this"), "{said}");
}
