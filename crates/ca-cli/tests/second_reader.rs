//! A second model that reads the work, against the program as people run it: the review after a turn in a `-p` run and
//! in a chat (with its settings changed in between), and the Review view's own choice of a model.

use std::io::BufRead;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A home whose settings keep Arena's tools and the chat's sync out of it, with `more` settings.
fn home(more: Value) -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let mut settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
                              "tools.sandbox": "off"});
    settings.as_object_mut().expect("object").extend(more.as_object().cloned().unwrap_or_default());
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
    home
}

/// The program on a home and a gateway, with nothing of this machine's own.
fn program(home: &Path, gateway: &str) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    c.env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway)
        .env("ARENA_MODEL", "qwen");
    c
}

/// The IDE started on a folder, and its address (with the run's key).
fn ide(home: &Path, folder: &Path, gateway: &str) -> (Kill, String) {
    let mut child = program(home, gateway)
        .args(["ide", "--no-open", "-C"])
        .arg(folder)
        .stderr(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("runs");
    let stderr = child.stderr.take().expect("stderr");
    let child = Kill(child);
    let url = std::io::BufReader::new(stderr)
        .lines()
        .map_while(Result::ok)
        .find_map(|l| l.split("The IDE: ").nth(1).map(str::to_string))
        .expect("the address");
    (child, url)
}

/// A page connected to the IDE at `url`.
async fn page(url: &str) -> Page {
    let (base, key) = url.split_once("/?k=").expect("key in it");
    let host = base.trim_start_matches("http://");
    let mut r = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
        format!("ws://{host}/ws").as_str(),
    )
    .expect("request");
    r.headers_mut().insert("cookie", format!("code_arena={key}").parse().expect("h"));
    r.headers_mut().insert("origin", base.parse().expect("h"));
    let (page, _) = tokio_tungstenite::connect_async(r).await.expect("the page connects");
    page
}

/// The messages up to the one waited for, that one last.
async fn until(page: &mut Page, is: impl Fn(&Value) -> bool) -> Vec<Value> {
    let mut seen = Vec::new();
    loop {
        let m = tokio::time::timeout(Duration::from_secs(30), page.next())
            .await
            .unwrap_or_else(|_| panic!("in time, after {seen:#?}"))
            .expect("open")
            .expect("ok");
        if let Message::Text(t) = m {
            let v: Value = serde_json::from_str(t.as_str()).expect("json");
            let done = is(&v);
            seen.push(v);
            if done {
                return seen;
            }
        }
    }
}

async fn say(page: &mut Page, m: Value) {
    page.send(Message::text(m.to_string())).await.expect("send");
}

/// The model `m` writes a.rs when it is told to and says "Done." after; `wise` finds one thing, after the time given. Every request's model is
/// kept.
struct Models(Arc<Mutex<Vec<String>>>, Duration);

impl wiremock::Respond for Models {
    fn respond(&self, req: &wiremock::Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).expect("json");
        let model = body["model"].as_str().unwrap_or_default().to_string();
        let last = body["messages"].as_array().and_then(|m| m.last()).cloned().unwrap_or_default();
        let mut all = self.0.lock().expect("lock");
        let n = all.len();
        let found = json!({"verdict": "changes", "summary": "s", "findings": [
            {"path": "a.rs", "line": 1, "severity": "error", "title": "Panics", "why": "It does.", "fix": ""}]});
        let event = if model == "wise" {
            json!({"choices": [{"delta": {"content": found.to_string()}, "finish_reason": "stop"}]})
        } else if last["role"] == "user" && last["content"].as_str().is_some_and(|t| t.contains("write it")) {
            let args = json!({"path": "a.rs", "content": format!("let a = {n};\n")});
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": format!("w{n}"), "function":
                   {"name": "write_file", "arguments": args.to_string()}}]}, "finish_reason": "tool_calls"}]})
        } else {
            json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}]})
        };
        let wait = if model == "wise" { self.1 } else { Duration::ZERO };
        all.push(model);
        ResponseTemplate::new(200)
            .set_delay(wait)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

async fn models() -> (MockServer, Arc<Mutex<Vec<String>>>) {
    models_with(Duration::ZERO).await
}

async fn models_with(wait: Duration) -> (MockServer, Arc<Mutex<Vec<String>>>) {
    let (gw, seen) = (MockServer::start().await, Arc::new(Mutex::new(Vec::new())));
    Mock::given(path("/v1/chat/completions")).respond_with(Models(seen.clone(), wait)).mount(&gw).await;
    (gw, seen)
}

fn count(seen: &Mutex<Vec<String>>, model: &str) -> usize {
    seen.lock().expect("lock").iter().filter(|m| *m == model).count()
}

async fn once(settings: Value, more: &[&str]) -> (String, String, Vec<String>) {
    let (gw, seen) = models().await;
    let (home, folder) = (home(settings), tempfile::tempdir().expect("folder"));
    let mut c = program(home.path(), &gw.uri());
    c.args(["-p", "write it", "--mode", "yolo"]).args(more).arg("-C").arg(folder.path());
    c.stdin(std::process::Stdio::null());
    let o = tokio::task::spawn_blocking(move || c.output().expect("runs")).await.expect("joined");
    let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(o.status.success(), "{out}\n{err}");
    let seen = seen.lock().expect("lock").clone();
    (out.into_owned(), err.into_owned(), seen)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_with_nobody_there_says_the_findings_apart_from_its_answer_and_only_when_asked_to() {
    let route = json!({"review": {"model": "wise"}});
    let (out, err, seen) = once(json!({"agent.routes": route, "review.afterTurn": true}), &[]).await;
    assert!(out.contains("Done.") && !out.contains("Panics"), "{out}");
    assert!(err.contains("with wise") && err.contains("error a.rs:1  Panics"), "{err}");
    assert_eq!(seen, ["qwen", "qwen", "wise", "wise"]);
    // Handing back alone does nothing.
    let (_, err, seen) = once(json!({"agent.routes": route, "review.handBack": true}), &[]).await;
    assert!(!err.contains("Panics") && seen == ["qwen", "qwen"], "{seen:?} {err}");
    // A run whose requests are all used does not begin one.
    let on = json!({"agent.routes": route, "review.afterTurn": true});
    let (_, err, seen) = once(on, &["--max-turns", "2"]).await;
    assert!(!err.contains("Panics") && seen == ["qwen", "qwen"], "{seen:?} {err}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_takes_the_setting_as_it_is_changed_and_the_review_view_its_own_model() {
    let (gw, seen) = models().await;
    let (home, folder) = (home(json!({})), tempfile::tempdir().expect("folder"));
    let git = |args: &[&str]| {
        assert!(Command::new("git").args(args).current_dir(folder.path()).output().expect("git").status.success());
    };
    git(&["init", "-q"]);
    std::fs::write(folder.path().join("b.rs"), "let b = 1;\n").expect("write");
    let (_child, url) = ide(home.path(), folder.path(), &gw.uri());
    let mut page = page(&url).await;
    say(&mut page, json!({"type": "mode", "mode": "yolo"})).await;
    until(&mut page, |v| v["type"] == "status" && v["mode"] == "yolo").await;
    say(&mut page, json!({"type": "send", "text": "write it"})).await;
    until(&mut page, |v| v["type"] == "turn_end").await;
    assert_eq!(count(&seen, "wise"), 0);
    // The view's own choice, with no route set.
    say(&mut page, json!({"type": "review_start", "base": null, "model": "wise"})).await;
    let all = until(&mut page, |v| v["type"] == "review" && v["status"] == "done").await;
    let last = all.last().expect("the review");
    assert_eq!((&last["model"], &last["findings"][0]["title"]), (&json!("wise"), &json!("Panics")));
    assert_eq!(count(&seen, "wise"), 2);
    // Turned on while the session is open: its next turn is reviewed.
    let kept = std::fs::read_to_string(home.path().join("config").join("settings.json")).expect("settings");
    let mut settings: Value = serde_json::from_str(&kept).expect("json");
    settings["agent.routes"] = json!({"review": {"model": "wise"}});
    settings["review.afterTurn"] = json!(true);
    say(&mut page, json!({"type": "save_user", "name": "settings.json", "text": settings.to_string()})).await;
    until(&mut page, |v| v["type"] == "saved_user").await;
    // The session takes a saved setting a moment after the page is told of it, so a turn may still begin without it.
    for _ in 0..20 {
        say(&mut page, json!({"type": "send", "text": "write it"})).await;
        let turn = until(&mut page, |v| v["type"] == "turn_end").await;
        if turn.iter().any(|v| v["type"] == "notice" && v["text"].as_str().is_some_and(|t| t.contains("Panics"))) {
            return;
        }
    }
    panic!("no turn was reviewed: {:?}", seen.lock().expect("lock"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_persons_stop_ends_the_review_and_the_chat_goes_on_with_the_answer_kept() {
    let (gw, seen) = models_with(Duration::from_secs(600)).await;
    let on = json!({"agent.routes": {"review": {"model": "wise"}}, "review.afterTurn": true, "review.handBack": true});
    let (home, folder) = (home(on), tempfile::tempdir().expect("folder"));
    let (_child, url) = ide(home.path(), folder.path(), &gw.uri());
    let mut page = page(&url).await;
    say(&mut page, json!({"type": "mode", "mode": "yolo"})).await;
    until(&mut page, |v| v["type"] == "status" && v["mode"] == "yolo").await;
    say(&mut page, json!({"type": "send", "text": "write it"})).await;
    until(&mut page, |v| v["type"] == "notice" && v["text"].as_str().is_some_and(|t| t.contains("with wise"))).await;
    say(&mut page, json!({"type": "stop"})).await;
    let ended = until(&mut page, |v| v["type"] == "turn_end").await;
    assert!(!ended.iter().any(|v| v.to_string().contains("Panics")), "{ended:#?}");
    assert!(folder.path().join("a.rs").exists(), "what the turn did stays");
    // The next turn changes nothing, so nothing is reviewed, and the model has its own answer of before.
    say(&mut page, json!({"type": "send", "text": "thanks"})).await;
    until(&mut page, |v| v["type"] == "turn_end").await;
    assert_eq!(count(&seen, "qwen"), 3, "{:?}", seen.lock().expect("lock"));
    let sent = gw.received_requests().await.expect("kept");
    let last = String::from_utf8_lossy(&sent.last().expect("one").body).into_owned();
    assert!(last.contains("thanks") && last.matches("\"Done.").count() == 1, "{last}");
}
