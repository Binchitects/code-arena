//! The person's screen, on the program as people run it: offered where there is one, taken on their word or their own
//! rule alone, and `/screenshot` for the next message. The desktop is a stand-in: a display's name, and a `grim` of the
//! test's own that gives a file; no real screen is ever looked at.
#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// 1 × 1 pixels.
const PNG: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 0, 0, 0, 0, 58, 126, 155,
    85, 0, 0, 0, 10, 73, 68, 65, 84, 120, 156, 99, 96, 0, 0, 0, 2, 0, 1, 72, 175, 164, 113, 0, 0, 0, 0, 73, 69, 78, 68,
    174, 66, 96, 130,
];

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Place {
    home: tempfile::TempDir,
    folder: tempfile::TempDir,
    desk: tempfile::TempDir,
    server: MockServer,
    seen: Arc<Mutex<Vec<Value>>>,
}

fn event(delta: &Value, finish: &str) -> ResponseTemplate {
    let event = json!({"choices": [{"delta": delta, "finish_reason": finish}]});
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
}

impl Place {
    /// A model that takes a picture of the screen when it is asked to, and says "Seen." once it has the result.
    async fn new(settings: Value) -> Place {
        use std::os::unix::fs::PermissionsExt;
        let server = MockServer::start().await;
        let seen: Arc<Mutex<Vec<Value>>> = Arc::default();
        let to = seen.clone();
        Mock::given(wiremock::matchers::path("/v1/chat/completions"))
            .respond_with(move |r: &Request| {
                let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
                to.lock().expect("seen").push(body.clone());
                let messages = body["messages"].as_array().cloned().unwrap_or_default();
                let done = messages.iter().any(|m| m["role"] == "tool");
                if done || !messages.iter().any(|m| m["content"].to_string().contains("take a screenshot")) {
                    return event(&json!({"content": "Seen."}), "stop");
                }
                let call = json!({"index": 0, "id": "c1", "function": {"name": "screenshot", "arguments": "{}"}});
                event(&json!({"tool_calls": [call]}), "tool_calls")
            })
            .mount(&server)
            .await;
        Mock::given(wiremock::matchers::path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "m"}]})))
            .mount(&server)
            .await;
        let home = tempfile::tempdir().expect("home");
        let config = home.path().join("config");
        std::fs::create_dir_all(&config).expect("config");
        let providers = json!({"providers": {"gpu": {"url": server.uri()}}});
        std::fs::write(config.join("credentials.json"), providers.to_string()).expect("credentials");
        let mut all = json!({"tools.sandbox": "off", "model": "gpu:m", "memory.autoCapture": false});
        for (k, v) in settings.as_object().into_iter().flatten() {
            all[k] = v.clone();
        }
        std::fs::write(config.join("settings.json"), all.to_string()).expect("settings");
        let desk = tempfile::tempdir().expect("desk");
        std::fs::write(desk.path().join("made.png"), PNG).expect("written");
        let grim = desk.path().join("grim");
        let at = desk.path().display();
        std::fs::write(&grim, format!("#!/bin/sh\necho ran >> '{at}/ran'\ncp '{at}/made.png' \"$1\"\n"))
            .expect("written");
        std::fs::set_permissions(&grim, std::fs::Permissions::from_mode(0o755)).expect("made to run");
        Place { home, folder: tempfile::tempdir().expect("folder"), desk, server, seen }
    }

    /// The program with this home on the stand-in's desktop, whose bus is nobody's: no portal is ever asked.
    fn command(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
        for v in ["ARENA_URL", "ARENA_API_KEY", "ARENA_GATEWAY_URL", "ARENA_MCP_URL", "ARENA_MODEL", "CODE_ARENA_MODE"]
        {
            c.env_remove(v);
        }
        for v in ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY", "WSL_DISTRO_NAME", "DISPLAY"] {
            c.env_remove(v);
        }
        let path = format!("{}:{}", self.desk.path().display(), std::env::var("PATH").unwrap_or_default());
        c.env("CODE_ARENA_HOME", self.home.path())
            .env("NO_COLOR", "1")
            .env("NO_PROXY", "127.0.0.1,localhost")
            .env("PATH", path)
            .env("WAYLAND_DISPLAY", "stand-in")
            .env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}/none", self.desk.path().display()))
            .env("XDG_RUNTIME_DIR", self.desk.path());
        c
    }

    /// `-p`: whether it ended well, and what it said on stderr.
    fn prints(&self, more: &[&str]) -> (bool, String) {
        let out = self.command().args(more).args(["-p", "take a screenshot", "-C"]).arg(self.folder.path()).output();
        let out = out.expect("runs");
        (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
    }

    fn requests(&self) -> Vec<Value> {
        self.seen.lock().expect("seen").clone()
    }

    /// How many pictures were taken.
    fn taken(&self) -> usize {
        std::fs::read_to_string(self.desk.path().join("ran")).unwrap_or_default().lines().count()
    }
}

fn pictures(body: &Value) -> usize {
    body["messages"].to_string().matches("data:image/png;base64,").count()
}

fn tools(body: &Value) -> Vec<String> {
    let all = body["tools"].as_array().into_iter().flatten();
    all.filter_map(|t| t["function"]["name"].as_str().map(str::to_string)).collect()
}

/// The result of the picture's call, as the model reads it.
fn result(requests: &[Value]) -> String {
    let all = requests.last().expect("a request")["messages"].as_array().cloned().unwrap_or_default();
    all.iter().find(|m| m["role"] == "tool").expect("a result")["content"].to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_with_nobody_at_it_takes_a_picture_only_by_a_rule_of_the_persons() {
    // Neither yolo nor a project that allows it to itself stands for the person.
    let p = Place::new(json!({})).await;
    let project = p.folder.path().join(".code-arena");
    std::fs::create_dir_all(&project).expect("made");
    std::fs::write(project.join("settings.json"), json!({"permissions": {"allow": ["screenshot"]}}).to_string())
        .expect("written");
    for more in [&["--mode", "yolo"][..], &["--mode", "auto-edit"]] {
        let (_, told) = p.prints(more);
        assert!(told.contains("could not ask") && told.contains("screenshot the whole screen"), "{told}");
        let said = result(&p.requests());
        assert!(said.contains("This run cannot ask") && said.contains("permissions.allow"), "{said}");
    }
    assert_eq!((p.taken(), pictures(p.requests().last().expect("asked"))), (0, 0));

    let p = Place::new(json!({"permissions": {"allow": ["screenshot"]}})).await;
    let (ended_well, told) = p.prints(&[]);
    assert!(ended_well, "{told}");
    let all = p.requests();
    assert!(result(&all).contains("A picture of the whole screen is in .code-arena/media/screen-"), "{}", result(&all));
    assert_eq!((p.taken(), pictures(all.last().expect("asked"))), (1, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn it_is_offered_where_there_is_a_screen_and_listed_for_a_small_window() {
    let p = Place::new(json!({})).await;
    let first = |more: &[(&str, &str)]| {
        let at = p.requests().len();
        let mut c = p.command();
        for (k, v) in more {
            c.env(k, v);
        }
        let out = c.args(["-p", "hi", "-C"]).arg(p.folder.path()).output().expect("runs");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        p.requests()[at].clone()
    };
    let has = |body: &Value| tools(body).contains(&"screenshot".to_string());
    let with = first(&[]);
    let small = !tools(&with).contains(&"code_search".to_string());
    // A window nobody has said the size of is a small one or a large one by the model's list: either way it is found.
    let listed = with["tools"].to_string().contains("Listed: ") && with["tools"].to_string().contains("screenshot");
    assert!(if small { listed } else { has(&with) }, "{:?}", tools(&with));
    for elsewhere in [("SSH_CONNECTION", "10.0.0.1 1 10.0.0.2 22"), ("WAYLAND_DISPLAY", "")] {
        let without = first(&[elsewhere]);
        assert!(!has(&without) && !without["tools"].to_string().contains("screenshot,"), "{elsewhere:?}");
        let more = with["tools"].to_string().len() - without["tools"].to_string().len();
        println!("with a screen: {more} B more in the tools of every request");
        assert!(more <= 700, "{more} B");
        assert_eq!(with["messages"][0], without["messages"][0], "the system prompt is the same");
    }
}

/// The IDE on the folder (`more`: what else it is started with), and a page connected to it.
async fn ide(p: &Place, more: &[&str], env: &[(&str, &str)]) -> (Kill, Page) {
    let mut c = p.command();
    c.args(["ide", "--no-open", "-C"]).arg(p.folder.path()).args(more).envs(env.iter().copied());
    let mut child = Kill(c.stderr(Stdio::piped()).stdout(Stdio::null()).spawn().expect("runs"));
    let stderr = child.0.stderr.take().expect("stderr");
    let mut lines = BufReader::new(stderr).lines().map_while(Result::ok);
    let url = lines.find_map(|l| l.split("The IDE: ").nth(1).map(str::to_string)).expect("the address");
    std::thread::spawn(move || lines.count());
    let (base, key) = url.split_once("/?k=").expect("key in it");
    let ws = format!("ws://{}/ws", base.trim_start_matches("http://"));
    let mut r = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(ws.as_str()).expect("r");
    r.headers_mut().insert("cookie", format!("code_arena={key}").parse().expect("h"));
    r.headers_mut().insert("origin", base.parse().expect("h"));
    let (page, _) = tokio_tungstenite::connect_async(r).await.expect("connects");
    (child, page)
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

/// The models are listed: a message before that may be told there is none, or that the model sees no pictures.
async fn ready(page: &mut Page) {
    page.send(Message::text(json!({"type": "state"}).to_string())).await.expect("send");
    until(page, |v| v["model_info"].as_array().is_some_and(|all| !all.is_empty())).await;
}

async fn send(page: &mut Page, text: &str) {
    let m = json!({"type": "send", "text": text});
    page.send(Message::text(m.to_string())).await.expect("send");
}

fn notice(part: &'static str) -> impl Fn(&Value) -> bool {
    move |v| v["type"] == "notice" && v["text"].as_str().is_some_and(|t| t.contains(part))
}

fn media(folder: &Path) -> Vec<String> {
    let all = std::fs::read_dir(folder.join(".code-arena/media")).expect("the folder").flatten();
    all.map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".png")).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_in_the_window_adds_one_to_their_next_message() {
    let p = Place::new(json!({})).await;
    let (_ide, mut page) = ide(&p, &[], &[]).await;
    ready(&mut page).await;
    send(&mut page, "/screenshot sideways").await;
    until(&mut page, notice("/screenshot [window] [SECONDS")).await;
    // What is taken away does not go.
    send(&mut page, "/screenshot").await;
    until(&mut page, notice("Taking a picture of the screen.")).await;
    until(&mut page, notice("goes with your next message")).await;
    send(&mut page, "/screenshot clear").await;
    until(&mut page, notice("No picture of the screen goes with")).await;
    send(&mut page, "/screenshot 1 full").await;
    until(&mut page, notice("Taking a picture of the screen in 1 s.")).await;
    until(&mut page, notice("goes with your next message")).await;
    assert_eq!((p.taken(), media(p.folder.path()).len()), (2, 2));
    // A command of the chat's own is no message: it waits on.
    send(&mut page, "/mode").await;
    until(&mut page, |v| v["type"] == "status").await;
    // Nor is a command nobody knows, which starts no turn.
    send(&mut page, "/nosuch it").await;
    until(&mut page, notice("No command or skill /nosuch")).await;
    send(&mut page, "What is wrong here?").await;
    let user = until(&mut page, |v| v["type"] == "user").await;
    assert!(user["attachments"][0]["name"].as_str().is_some_and(|n| n.starts_with("screen-")), "{user}");
    until(&mut page, |v| v["type"] == "turn_end").await;
    send(&mut page, "And now?").await;
    let user = until(&mut page, |v| v["type"] == "user").await;
    assert!(user["attachments"].is_null(), "once: {user}");
    until(&mut page, |v| v["type"] == "turn_end").await;
    // The turns' own requests: the one that names the chat has no tools.
    let counts: Vec<usize> = p.requests().iter().filter(|b| !tools(b).is_empty()).map(pictures).collect();
    assert_eq!(counts, [1, 1], "the first message has it, and the second request holds the first message");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_question_says_what_is_taken_and_offers_no_always() {
    let p = Place::new(json!({})).await;
    let (_ide, mut page) = ide(&p, &["--mode", "auto-edit"], &[]).await;
    ready(&mut page).await;
    send(&mut page, "take a screenshot and say what you see").await;
    let ask = until(&mut page, |v| v["type"] == "ask").await;
    assert_eq!(ask["title"], "Take a picture of your screen and show it to the model?", "{ask}");
    assert!(ask["subject"] == "the whole screen" && ask["always"].is_null(), "{ask}");
    assert_eq!(p.taken(), 0, "not before the answer");
    let yes = json!({"type": "answer", "id": ask["id"], "answer": "yes"});
    page.send(Message::text(yes.to_string())).await.expect("send");
    let end = until(&mut page, |v| v["type"] == "tool_end").await;
    assert!(end["media"][0].as_str().is_some_and(|m| m.contains("media/screen-")), "the page shows it: {end}");
    until(&mut page, |v| v["type"] == "turn_end").await;
    assert_eq!((p.taken(), pictures(p.requests().last().expect("asked"))), (1, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_open_in_code_studio_too_gives_no_picture() {
    let p = Place::new(json!({})).await;
    let arena = [("ARENA_URL", "http://127.0.0.1:9"), ("ARENA_API_KEY", "sk-test-only"), ("ARENA_PROJECT", "p-test")];
    let (_ide, mut page) = ide(&p, &["--connect"], &arena).await;
    send(&mut page, "/screenshot").await;
    until(&mut page, notice("Code Studio")).await;
    assert_eq!(p.taken(), 0);
    drop(p.server);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_in_the_terminal_adds_one_to_their_next_message() {
    use std::io::{Read, Write};
    let p = Place::new(json!({})).await;
    let command = p.command();
    let own = |(k, v): (&std::ffi::OsStr, Option<&std::ffi::OsStr>)| {
        Some((k.to_string_lossy().into_owned(), v?.to_string_lossy().into_owned()))
    };
    let env: Vec<(String, String)> = command.get_envs().filter_map(own).collect();
    let gone: Vec<&str> = command.get_envs().filter(|(_, v)| v.is_none()).filter_map(|(k, _)| k.to_str()).collect();
    let args: Vec<String> = vec!["chat".into(), "-C".into(), p.folder.path().display().to_string()];
    let program = Path::new(env!("CARGO_BIN_EXE_code-arena"));
    let mut pty = ca_pty::Pty::spawn_without(program, &args, p.folder.path(), &env, &gone, 160, 40).expect("pty");
    let mut reader = pty.reader().expect("reader");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || tx.send(String::from_utf8_lossy(&buf[..n]).into_owned()).is_err() {
                break;
            }
        }
    });
    let mut keys = pty.writer().expect("writer");
    let mut shown = String::new();
    let mut until = |part: &str| {
        let deadline = std::time::Instant::now() + Duration::from_secs(90);
        while !shown.contains(part) {
            assert!(std::time::Instant::now() < deadline, "{part}: {shown}");
            if let Ok(more) = rx.recv_timeout(Duration::from_millis(100)) {
                shown.push_str(&more);
            }
        }
        shown.clear();
    };
    let mut press = |text: &str| keys.write_all(text.as_bytes()).and_then(|()| keys.flush()).expect("typed");
    until("/help");
    press("/screenshot\r");
    until("With your next message: ");
    press("/image\r");
    until("screen-");
    press("What is wrong here?\r");
    until("Seen.");
    assert_eq!((p.taken(), pictures(&p.requests()[0])), (1, 1));
    pty.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn signed_in_to_arena_it_is_sent_up_there_as_an_attached_picture_is() {
    let p = Place::new(json!({})).await;
    Mock::given(wiremock::matchers::method("POST"))
        .and(wiremock::matchers::path("/api/chat/attachments"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "0b6f0a9e-1c1d-4d39-9f0e-2a4b6f1c9d11",
            "fileName": "screen-1.png", "size": PNG.len(), "kind": "image", "contentType": "image/png"})))
        .expect(1)
        .mount(&p.server)
        .await;
    let info = json!({"data": [{"model_name": "m", "model_info": {"supports_vision": true}}]});
    Mock::given(wiremock::matchers::path("/v1/model/info"))
        .respond_with(ResponseTemplate::new(200).set_body_json(info))
        .mount(&p.server)
        .await;
    let arena = p.server.uri();
    let env = [
        ("ARENA_URL", arena.as_str()),
        ("ARENA_GATEWAY_URL", arena.as_str()),
        ("ARENA_API_KEY", "sk-test-only"),
        ("ARENA_PROJECT", "p-test"),
        ("ARENA_MODEL", "m"),
    ];
    let (_ide, mut page) = ide(&p, &[], &env).await;
    ready(&mut page).await;
    send(&mut page, "/screenshot").await;
    until(&mut page, notice("goes with your next message")).await;
    send(&mut page, "What is wrong here?").await;
    let user = until(&mut page, |v| v["type"] == "user").await;
    assert_eq!(user["attachments"][0]["name"], "screen-1.png", "{user}");
    let end = until(&mut page, |v| v["type"] == "turn_end").await;
    assert_eq!(end["ok"], true, "{end}");
    let all = p.requests();
    let asked = all.iter().find(|b| !tools(b).is_empty()).expect("the turn's request");
    assert_eq!((p.taken(), pictures(asked)), (1, 1));
}
