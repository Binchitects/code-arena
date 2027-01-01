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
/// `m` sees, and that `listed` and `blind` take words alone: `blind`'s engine says so too.
async fn provider() -> (MockServer, Arc<Mutex<Vec<Value>>>, tempfile::TempDir) {
    let server = MockServer::start().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let to = seen.clone();
    let event = json!({"choices": [{"delta": {"content": "Seen."}, "finish_reason": "stop"}]});
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(move |r: &Request| {
            let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
            let blind = body["model"] == "blind" && !pictures(&body).is_empty();
            to.lock().expect("seen").push(body);
            if blind {
                let words =
                    "image input is not supported - hint: if this is unexpected, you may need to provide the mmproj";
                return ResponseTemplate::new(500).set_body_json(json!({"error": {"code": 500, "message": words}}));
            }
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
        })
        .mount(&server)
        .await;
    let words = json!({"input_modalities": ["text"]});
    let list =
        json!({"data": [{"id": "m"}, {"id": "listed", "architecture": words}, {"id": "blind", "architecture": words}]});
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

/// The driver of a window on this project, started by `c`, and a page of it.
async fn window(mut c: Command, project: &Path) -> (Kill, Page) {
    let mut child = c
        .args(["ide", "--no-open", "-C"])
        .arg(project)
        .stderr(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("runs");
    let stderr = child.stderr.take().expect("stderr");
    let child = Kill(child);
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
    let (page, _) = tokio_tungstenite::connect_async(r).await.expect("connects");
    (child, page)
}

/// The next message that is the one waited for; the others are passed over.
async fn until(page: &mut Page, is: impl Fn(&Value) -> bool) -> Value {
    // What did come is said when the one waited for does not: a wait that hangs on one machine alone is found by it.
    let mut came = Vec::new();
    loop {
        let m = tokio::time::timeout(Duration::from_secs(60), page.next()).await;
        let m = m.unwrap_or_else(|_| panic!("not in time; before it came: {came:?}"));
        if let Message::Text(t) = m.expect("open").expect("ok") {
            let v: Value = serde_json::from_str(t.as_str()).expect("json");
            if is(&v) {
                return v;
            }
            came.push(format!("{} {}", v["type"], v["text"]));
        }
    }
}

async fn say(page: &mut Page, m: Value) {
    page.send(Message::text(m.to_string())).await.expect("send");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_window_attaches_pictures_without_arena_and_says_that_other_binary_files_need_it() {
    let (_server, seen, home) = provider().await;
    let project = tempfile::tempdir().expect("project");
    // Known by its bytes: its name says something else.
    let shot = project.path().join("shot.dat");
    std::fs::write(&shot, PNG).expect("write");
    std::fs::write(project.path().join("notes.png"), b"\x00\x01not a picture").expect("write");
    let (_child, mut page) = window(code_arena(home.path()), project.path()).await;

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
    assert!(no["error"].as_str().is_some_and(|e| e.contains("and text files are attached: sign in")), "{no}");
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

    // What was learned of the model is told: it took them.
    say(&mut page, json!({"type": "state"})).await;
    let state = until(&mut page, |v| v["type"] == "state" && v["model_info"].is_array()).await;
    let info = |v: &Value, id: &str| {
        let rows = v["model_info"].as_array().expect("rows");
        rows.iter().find(|m| m["id"] == id).cloned().unwrap_or_else(|| panic!("no {id}: {v}"))
    };
    let sight = |m: &Value| ["vision", "vision_unsaid", "vision_listed", "vision_learned"].map(|k| m[k].as_bool());
    assert_eq!(sight(&info(&state, "gpu:m")), [Some(true), None, None, Some(true)]);
    for m in ["gpu:listed", "gpu:blind"] {
        assert_eq!(sight(&info(&state, m)), [Some(false), Some(true), Some(false), None], "{m}");
    }

    // Asked again of a model whose list says that it takes words alone: it is sent them, and the person is told.
    say(&mut page, json!({"type": "again", "q": 1, "model": "gpu:listed"})).await;
    until(&mut page, |v| v.to_string().contains("gpu:listed's list says it does not see images. They are sent")).await;
    let learned = until(&mut page, |v| v["type"] == "settings_changed").await;
    assert_eq!(sight(&info(&learned, "gpu:listed")), [Some(true), None, None, Some(true)]);
    assert_eq!(pictures(&asked("listed")), [url(), url()]);

    // One that takes none: its refusal costs one request, and the question is answered.
    let before = seen.lock().expect("seen").len();
    say(&mut page, json!({"type": "again", "q": 1, "model": "gpu:blind"})).await;
    until(&mut page, |v| v.to_string().contains("gpu:blind refused the pictures")).await;
    let learned = until(&mut page, |v| v["type"] == "settings_changed").await;
    assert_eq!(sight(&info(&learned, "gpu:blind")), [Some(false), None, None, Some(false)]);
    assert_eq!(seen.lock().expect("seen").iter().skip(before).filter(|b| b["model"] == "blind").count(), 2);
    let again = asked("blind");
    assert!(pictures(&again).is_empty() && again.to_string().contains("shot.dat"), "{again}");
    // From then on it is given the names, and the person is told that.
    say(&mut page, json!({"type": "again", "q": 1, "model": "gpu:blind"})).await;
    until(&mut page, |v| v.to_string().contains("gpu:blind cannot see images: it gets their names only")).await;
    until(&mut page, |v| v["type"] == "turn_end").await;
    let again = asked("blind");
    assert!(pictures(&again).is_empty() && again.to_string().contains(ca_agent::pictures::UNSEEN), "{again}");
    assert_eq!(seen.lock().expect("seen").iter().skip(before).filter(|b| b["model"] == "blind").count(), 3);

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

/// Without Arena a text file is attached too (a paste, a drop or a path): the model reads its words after the message.
#[tokio::test(flavor = "multi_thread")]
async fn the_window_attaches_a_text_file_without_arena_and_the_model_reads_its_words() {
    let (_server, seen, home) = provider().await;
    let project = tempfile::tempdir().expect("project");
    let notes = project.path().join("notes.md");
    std::fs::write(&notes, "# Plan\nthe blue door opens at nine").expect("write");
    std::fs::write(project.path().join("big.txt"), "x".repeat(300_000)).expect("write");
    let (_child, mut page) = window(code_arena(home.path()), project.path()).await;

    say(&mut page, json!({"type": "attach", "key": "a", "name": "notes.md", "from": notes.to_string_lossy()})).await;
    let kept = until(&mut page, |v| v["type"] == "attached_file" && v["key"] == "a").await;
    assert_eq!((kept["kind"].as_str(), kept["content_type"].as_str()), (Some("text"), Some("text/markdown")), "{kept}");
    let data = base64::engine::general_purpose::STANDARD.encode("pasted words: green key");
    say(&mut page, json!({"type": "attach", "key": "b", "name": "pasted.txt", "data": data})).await;
    let pasted = until(&mut page, |v| v["type"] == "attached_file" && v["key"] == "b").await;
    assert_eq!(pasted["kind"], "text", "{pasted}");
    let big = project.path().join("big.txt");
    say(&mut page, json!({"type": "attach", "key": "c", "name": "big.txt", "from": big.to_string_lossy()})).await;
    let no = until(&mut page, |v| v["type"] == "attached_file" && v["key"] == "c").await;
    assert!(no["error"].as_str().is_some_and(|e| e.contains("text file may hold")), "{no}");

    say(&mut page, json!({"type": "send", "text": "What do they say?", "attachments": [kept["id"], pasted["id"]]}))
        .await;
    let user = until(&mut page, |v| v["type"] == "user").await;
    assert_eq!(user["attachments"][1]["name"], "pasted.txt", "{user}");
    until(&mut page, |v| v["type"] == "turn_end").await;
    let body = seen.lock().expect("seen")[0].to_string();
    assert!(body.contains("the blue door opens at nine") && body.contains("pasted words: green key"), "{body}");
    assert!(body.contains("kind=\\\"text\\\""), "{body}");
}

/// Signed in to Arena, whose gateway says of the model that it sees no images though its engine takes them.
#[tokio::test(flavor = "multi_thread")]
async fn a_picture_attached_with_arena_goes_to_a_model_its_gateway_says_does_not_see() {
    let (server, seen, _) = provider().await;
    let json = |v: Value| ResponseTemplate::new(200).set_body_json(v);
    let get = |at: &str| Mock::given(wiremock::matchers::path(at.to_string()));
    let info = json!({"data": [{"model_name": "m", "model_info": {"supports_vision": false}}]});
    get("/v1/model/info").respond_with(json(info)).mount(&server).await;
    let file =
        json!({"id": "f-1", "fileName": "shot.png", "size": PNG.len(), "kind": "image", "contentType": "image/png"});
    get("/api/chat/attachments").respond_with(json(file)).mount(&server).await;
    get("/api/chat/attachments/f-1/content")
        .respond_with(ResponseTemplate::new(200).set_body_bytes(PNG))
        .mount(&server)
        .await;
    let home = tempfile::tempdir().expect("home");
    std::fs::create_dir_all(home.path().join("config")).expect("config");
    let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
        "tools.sandbox": "off"});
    std::fs::write(home.path().join("config/settings.json"), settings.to_string()).expect("settings");
    let project = tempfile::tempdir().expect("project");
    let mut c = code_arena(home.path());
    c.env("ARENA_URL", server.uri()).env("ARENA_GATEWAY_URL", server.uri());
    c.env("ARENA_API_KEY", "sk-test-only").env("ARENA_MODEL", "m").env("ARENA_PROJECT", "p-test");
    let (_child, mut page) = window(c, project.path()).await;

    // The list is read beside the start: what it says of the model is waited for.
    let listed = async {
        loop {
            say(&mut page, json!({"type": "state"})).await;
            let state = until(&mut page, |v| v["model_info"].is_array()).await;
            let row = state["model_info"].as_array().into_iter().flatten().find(|m| m["id"] == "m").cloned();
            if let Some(told) = row.filter(|m| m["vision_listed"] == false) {
                return told;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let told = tokio::time::timeout(Duration::from_secs(60), listed).await.expect("the list is read");
    assert_eq!((&told["vision"], &told["vision_unsaid"]), (&json!(false), &json!(true)), "{told}");
    let data = base64::engine::general_purpose::STANDARD.encode(PNG);
    say(&mut page, json!({"type": "attach", "key": "a", "name": "shot.png", "data": data})).await;
    let kept = until(&mut page, |v| v["type"] == "attached_file" && v["key"] == "a").await;
    say(&mut page, json!({"type": "send", "text": "What is it?", "attachments": [kept["id"]]})).await;
    until(&mut page, |v| v.to_string().contains("m's list says it does not see images. They are sent")).await;
    until(&mut page, |v| v["type"] == "turn_end").await;
    let first = seen.lock().expect("seen")[0].clone();
    assert_eq!(pictures(&first), [url()], "{first}");
}
