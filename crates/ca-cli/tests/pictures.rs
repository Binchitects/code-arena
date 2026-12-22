//! Pictures without Arena, on the program as people run it with a provider of their own: `-p` with a mention, and
//! the window's messages (`attach`, `attached_file`, `send{attachments}`).

use std::io::BufRead;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nbytes";

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn url() -> String {
    format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(PNG))
}

/// Code Arena with this home, and nothing of Arena.
fn code_arena(home: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_URL", "ARENA_API_KEY", "ARENA_GATEWAY_URL", "ARENA_MCP_URL", "ARENA_MODEL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    c
}

/// A provider that answers "Seen." and keeps every request, and a home that names it. Its list says nothing of what
/// `m` sees, and that `blind` takes words alone.
async fn provider() -> (MockServer, Arc<Mutex<Vec<Value>>>, tempfile::TempDir) {
    let server = MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let to = seen.clone();
    let event = json!({"choices": [{"delta": {"content": "Seen."}, "finish_reason": "stop"}]});
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(move |r: &Request| {
            to.lock().expect("seen").push(serde_json::from_slice(&r.body).unwrap_or_default());
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
        })
        .mount(&server)
        .await;
    let list = json!({"data": [{"id": "m"}, {"id": "blind", "architecture": {"input_modalities": ["text"]}}]});
    Mock::given(wiremock::matchers::path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(list))
        .mount(&server)
        .await;
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let providers = json!({"providers": {"gpu": {"url": server.uri()}}});
    std::fs::write(config.join("credentials.json"), providers.to_string()).expect("credentials");
    std::fs::write(config.join("settings.json"), json!({"tools.sandbox": "off", "model": "gpu:m"}).to_string())
        .expect("settings");
    (server, seen, home)
}

/// The pictures of a request, and all of its words.
fn pictures(body: &Value) -> Vec<String> {
    let parts = body["messages"].as_array().into_iter().flatten().filter_map(|m| m["content"].as_array()).flatten();
    parts.filter_map(|p| p.pointer("/image_url/url")?.as_str().map(str::to_string)).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_print_run_sends_the_picture_and_the_symbol_its_prompt_names_and_reads_no_address_here() {
    let (server, seen, home) = provider().await;
    let project = tempfile::tempdir().expect("project");
    std::fs::write(project.path().join("shot.png"), PNG).expect("write");
    std::fs::write(project.path().join("car.py"), "def park(n):\n    return n\n").expect("write");
    let page = format!("{}/page", server.uri());
    let out = code_arena(home.path())
        .args(["--mode", "yolo", "-p"])
        .arg(format!("Look at @shot.png and @sym:park, then @{page}"))
        .arg("-C")
        .arg(project.path())
        .output()
        .expect("runs");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("Seen."), "{stderr}");
    let seen = seen.lock().expect("seen").clone();
    assert_eq!(pictures(&seen[0]), [url()], "{stderr}");
    let words = seen[0]["messages"].to_string();
    assert!(words.contains("path=\\\"car.py\\\" lines=\\\"1-2\\\""), "{words}");
    // An address on this machine is refused as web_fetch refuses it, and the person is told.
    assert!(stderr.contains(&format!("@{page} was sent as typed")), "{stderr}");
    let asked = server.received_requests().await.expect("requests");
    assert!(asked.iter().all(|r| r.url.path() != "/page"));
}

/// The next message that is the one waited for; the others are passed over.
async fn until(page: &mut Page, is: impl Fn(&Value) -> bool) -> Value {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(60), page.next()).await.expect("in time");
        if let Message::Text(t) = m.expect("open").expect("ok") {
            let v: Value = serde_json::from_str(t.as_str()).expect("json");
            if is(&v) {
                return v;
            }
        }
    }
}

async fn say(page: &mut Page, m: Value) {
    page.send(Message::text(m.to_string())).await.expect("send");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_window_attaches_pictures_without_arena_and_says_that_other_files_need_it() {
    let (_server, seen, home) = provider().await;
    let project = tempfile::tempdir().expect("project");
    // Known by its bytes: its name says something else.
    let shot = project.path().join("shot.dat");
    std::fs::write(&shot, PNG).expect("write");
    std::fs::write(project.path().join("notes.png"), "words").expect("write");
    let mut child = code_arena(home.path())
        .args(["ide", "--no-open", "-C"])
        .arg(project.path())
        .stderr(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("runs");
    let stderr = child.stderr.take().expect("stderr");
    let _child = Kill(child);
    let address = std::io::BufReader::new(stderr)
        .lines()
        .map_while(Result::ok)
        .find_map(|l| l.split("The IDE: ").nth(1).map(str::to_string))
        .expect("the address");
    let (base, key) = address.split_once("/?k=").expect("key in it");
    let ws = format!("ws://{}/ws", base.trim_start_matches("http://"));
    let mut r = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(ws.as_str()).expect("r");
    r.headers_mut().insert("cookie", format!("code_arena={key}").parse().expect("h"));
    r.headers_mut().insert("origin", base.parse().expect("h"));
    let (mut page, _) = tokio_tungstenite::connect_async(r).await.expect("connects");

    say(&mut page, json!({"type": "state"})).await;
    let state = until(&mut page, |v| v["type"] == "state" && v["attach"].is_object()).await;
    assert_eq!(state["attach"], json!({"arena": false, "most_bytes": 5 * 1024 * 1024, "pictures": true}));

    let from = |p: &Path| p.to_string_lossy().into_owned();
    say(&mut page, json!({"type": "attach", "key": "a", "name": "shot.dat", "from": from(&shot)})).await;
    let kept = until(&mut page, |v| v["type"] == "attached_file" && v["key"] == "a").await;
    assert_eq!((kept["kind"].as_str(), kept["content_type"].as_str()), (Some("image"), Some("image/png")), "{kept}");
    let notes = from(&project.path().join("notes.png"));
    say(&mut page, json!({"type": "attach", "key": "b", "name": "notes.png", "from": notes})).await;
    let no = until(&mut page, |v| v["type"] == "attached_file" && v["key"] == "b").await;
    assert!(no["error"].as_str().is_some_and(|e| e.contains("without Arena: sign in")), "{no}");
    let data = base64::engine::general_purpose::STANDARD.encode(PNG);
    say(&mut page, json!({"type": "attach", "key": "c", "name": "pasted.png", "data": data})).await;
    let pasted = until(&mut page, |v| v["type"] == "attached_file" && v["key"] == "c").await;
    assert_ne!(kept["id"], pasted["id"]);

    say(&mut page, json!({"type": "send", "text": "What is it?", "attachments": [kept["id"], pasted["id"]]})).await;
    let user = until(&mut page, |v| v["type"] == "user").await;
    assert_eq!(user["attachments"][0]["name"], "shot.dat", "{user}");
    until(&mut page, |v| v["type"] == "turn_end").await;
    assert_eq!(pictures(&seen.lock().expect("seen")[0]), [url(), url()]);

    // A command nobody knows is said to be taken with no question, so that a face gives back what it sent with it.
    say(&mut page, json!({"type": "send", "text": "/nosuch it", "attachments": [kept["id"]], "key": "k-1"})).await;
    let took = until(&mut page, |v| v["type"] == "took").await;
    assert_eq!(took["key"], "k-1");

    // Asked again as it was, it has its pictures again, each once.
    let asked = |of: &str| seen.lock().expect("seen").iter().rfind(|b| b["model"] == of).cloned().expect("asked of it");
    say(&mut page, json!({"type": "again", "q": 1})).await;
    until(&mut page, |v| v["type"] == "turn_end").await;
    assert_eq!(pictures(&asked("m")), [url(), url()]);
    assert_eq!(asked("m").to_string().matches("<uploaded>").count(), 1);
    // In new words too.
    say(&mut page, json!({"type": "again", "q": 1, "text": "And what colour?"})).await;
    until(&mut page, |v| v["type"] == "turn_end").await;
    assert_eq!(pictures(&asked("m")), [url(), url()]);

    // Asked again of a model that takes words alone: it is that model's list that counts, and the person is told.
    say(&mut page, json!({"type": "again", "q": 1, "model": "gpu:blind"})).await;
    let told = until(&mut page, |v| v.to_string().contains("does not see pictures")).await;
    assert!(told.to_string().contains("gpu:blind"), "{told}");
    until(&mut page, |v| v["type"] == "turn_end").await;
    let again = asked("blind");
    assert!(pictures(&again).is_empty() && again.to_string().contains("shot.dat"), "{again}");
    assert!(again.to_string().contains(ca_agent::pictures::UNSEEN), "{again}");

    // What goes with the words is not the person's words: a mention in it sends nothing.
    std::fs::write(project.path().join("kept.txt"), "the secret line").expect("write");
    std::fs::write(project.path().join("page.md"), "see @kept.txt and @shot.dat").expect("write");
    say(&mut page, json!({"type": "send", "text": "Read @page.md"})).await;
    until(&mut page, |v| v["type"] == "turn_end").await;
    say(&mut page, json!({"type": "again", "q": 2})).await;
    until(&mut page, |v| v["type"] == "turn_end").await;
    let again = asked("m")["messages"].as_array().and_then(|m| m.last().cloned()).expect("a question").to_string();
    assert!(again.contains("see @kept.txt") && !again.contains("the secret line"), "{again}");
    assert!(!again.contains("image_url"), "{again}");

    // Nor when it goes with a command, whose own words are read for mentions.
    let commands = home.path().join("config/commands");
    std::fs::create_dir_all(&commands).expect("commands");
    std::fs::write(commands.join("sum.md"), "Sum up $ARGUMENTS beside @page.md").expect("write");
    let piece = json!({"path": "page.md", "start": 1, "end": 1, "text": "PIECE @kept.txt"});
    say(&mut page, json!({"type": "send", "text": "/sum this", "context": [piece]})).await;
    until(&mut page, |v| v["type"] == "turn_end").await;
    let sent = asked("m")["messages"].as_array().and_then(|m| m.last().cloned()).expect("a question").to_string();
    assert!(sent.contains("PIECE @kept.txt") && sent.contains("see @kept.txt"), "{sent}");
    assert!(!sent.contains("the secret line"), "{sent}");
}
