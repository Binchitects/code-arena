//! The person's screen, on the program as people run it: offered where there is one, taken on their word or their own
//! rule alone, and `/screenshot` for the next message. And what becomes of a picture, a tool's or a person's, by the way
//! it came: with an Arena whose list says that the model does not see, and with an engine that takes none. The desktop
//! is a stand-in: a display's name, and a `grim` of the test's own that gives a file; no real screen is ever looked at.
#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader, Read, Write};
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

/// A stand-in's program. A process of its own writes it: one this program had open could be held by a process another
/// test is starting, and running it then fails with "Text file busy".
fn program(path: &Path, text: &str) {
    let ok = std::process::Command::new("sh")
        .args(["-c", "printf %s \"$1\" > \"$2\" && chmod 755 \"$2\"", "sh", text])
        .arg(path)
        .status()
        .expect("sh");
    assert!(ok.success());
}

/// What llama.cpp without a projector says of a picture. Arena's own gateway hands it on as it came; one built on
/// another wraps it.
const NO_PROJECTOR: &str =
    "image input is not supported - hint: if this is unexpected, you may need to provide the mmproj";
const WRAPPED: &str = "litellm.InternalServerError: InternalServerError: OpenAIException - image input is not supported - hint: if this is unexpected, you may need to provide the mmproj. Received Model Group=m\nAvailable Model Group Fallbacks=None";

/// The call a message asks the stand-in's model for, while it has no result: a picture of the screen, or a file read.
fn asked_for(messages: &[Value]) -> Option<(&'static str, Value)> {
    let calls =
        [("take a screenshot", "screenshot", json!({})), ("read shot.png", "read_file", json!({"path": "shot.png"}))];
    let (at, name, args) = calls.into_iter().find_map(|(words, name, args)| {
        let at = messages.iter().rposition(|m| m["role"] == "user" && m["content"].to_string().contains(words))?;
        Some((at, name, args))
    })?;
    (!messages[at..].iter().any(|m| m["role"] == "tool")).then_some((name, args))
}

impl Place {
    /// A model that takes a picture of the screen, or reads one, when it is asked to, and says "Seen." once it has the
    /// result.
    async fn new(settings: Value) -> Place {
        Place::with(settings, None).await
    }

    /// The same; `blind`: its engine takes no pictures, and says this of one.
    async fn with(settings: Value, blind: Option<&'static str>) -> Place {
        let server = MockServer::start().await;
        let seen: Arc<Mutex<Vec<Value>>> = Arc::default();
        let to = seen.clone();
        Mock::given(wiremock::matchers::path("/v1/chat/completions"))
            .respond_with(move |r: &Request| {
                let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
                to.lock().expect("seen").push(body.clone());
                if let Some(words) = blind.filter(|_| pictures(&body) > 0) {
                    let refusal = json!({"error": {"code": 500, "message": words, "type": "server_error"}});
                    return ResponseTemplate::new(500).set_body_json(refusal);
                }
                let Some((name, args)) = asked_for(body["messages"].as_array().map_or(&[], Vec::as_slice)) else {
                    return event(&json!({"content": "Seen."}), "stop");
                };
                let call = json!({"index": 0, "id": "c1", "function": {"name": name, "arguments": args.to_string()}});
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
        let at = desk.path().display();
        let grim = format!("#!/bin/sh\necho ran >> '{at}/ran'\ncp '{at}/made.png' \"$1\"\n");
        program(&desk.path().join("grim"), &grim);
        Place { home, folder: tempfile::tempdir().expect("folder"), desk, server, seen }
    }

    /// The same signed in to an Arena, whose gateway's list says this of the model.
    async fn in_arena(says: Value, blind: Option<&'static str>) -> Place {
        let p =
            Place::with(json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false}), blind)
                .await;
        let info = json!({"data": [{"model_name": "m", "model_info": says}]});
        let file = json!({"id": "0b6f0a9e-1c1d-4d39-9f0e-2a4b6f1c9d11", "fileName": "shot.png", "size": PNG.len(),
            "kind": "image", "contentType": "image/png"});
        for (at, answer) in [("/v1/model/info", info), ("/api/chat/attachments", file)] {
            Mock::given(wiremock::matchers::path(at))
                .respond_with(ResponseTemplate::new(200).set_body_json(answer))
                .mount(&p.server)
                .await;
        }
        Mock::given(wiremock::matchers::path_regex("^/api/chat/attachments/.+/content$"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(PNG))
            .mount(&p.server)
            .await;
        std::fs::write(p.folder.path().join("shot.png"), PNG).expect("written");
        p
    }

    /// What the environment names of that Arena.
    fn arena(&self) -> Vec<(&'static str, String)> {
        vec![
            ("ARENA_URL", self.server.uri()),
            ("ARENA_GATEWAY_URL", self.server.uri()),
            ("ARENA_API_KEY", "sk-test-only".into()),
            ("ARENA_PROJECT", "p-test".into()),
            ("ARENA_MODEL", "m".into()),
        ]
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
    // By its whole name among those listed for later: where a browser is installed, `browser_screenshot` is one.
    let listed_in = |body: &Value| {
        let all = body["tools"].to_string();
        let names = all.split("Listed: ").nth(1).and_then(|l| l.split('.').next()).unwrap_or_default();
        names.split(", ").any(|n| n == "screenshot")
    };
    let with = first(&[]);
    let small = !tools(&with).contains(&"code_search".to_string());
    // A window nobody has said the size of is a small one or a large one by the model's list: either way it is found.
    assert!(if small { listed_in(&with) } else { has(&with) }, "{:?}", tools(&with));
    for elsewhere in [("SSH_CONNECTION", "10.0.0.1 1 10.0.0.2 22"), ("WAYLAND_DISPLAY", "")] {
        let without = first(&[elsewhere]);
        assert!(!has(&without) && !listed_in(&without), "{elsewhere:?}");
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

/// A window's driver in that Arena, once the model's list is read: `m` is sent pictures though nothing says that it
/// sees them (`doubted`: its list says that it does not).
async fn in_arena(p: &Place, doubted: bool) -> (Kill, Page) {
    let arena = p.arena();
    let env: Vec<(&str, &str)> = arena.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let (child, mut page) = ide(p, &[], &env).await;
    let read = async {
        loop {
            page.send(Message::text(json!({"type": "state"}).to_string())).await.expect("send");
            let state = until(&mut page, |v| v["model_info"].is_array()).await;
            let row = state["model_info"].as_array().into_iter().flatten().find(|m| m["id"] == "m").cloned();
            if let Some(m) = row {
                assert_eq!((&m["vision"], &m["vision_unsaid"]), (&json!(false), &json!(true)), "{m}");
                assert_eq!(m["vision_listed"] == false, doubted, "{m}");
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(60), read).await.expect("the list is read");
    (child, page)
}

/// A message sent and its turn to the end, each question answered with a yes: all that was said meanwhile.
async fn turn(page: &mut Page, message: Value) -> Vec<Value> {
    page.send(Message::text(message.to_string())).await.expect("send");
    let mut said = Vec::new();
    loop {
        let v = until(page, |_| true).await;
        if v["type"] == "ask" {
            let yes = json!({"type": "answer", "id": v["id"], "answer": "yes"});
            page.send(Message::text(yes.to_string())).await.expect("send");
        }
        let ended = v["type"] == "turn_end";
        said.push(v);
        if ended {
            assert_eq!(said.last().expect("the end")["ok"], true, "{said:?}");
            return said;
        }
    }
}

fn asks(text: &str) -> Value {
    json!({"type": "send", "text": text})
}

/// How many of the notices hold these words.
fn notices(said: &[Value], part: &'static str) -> usize {
    said.iter().filter(|v| notice(part)(v)).count()
}

const DOUBTED: &str = "m's list says it does not see images. They are sent to find out.";
const REFUSED: &str = "m refused the pictures";
const BLIND: &str = "m cannot see images: it gets their names only";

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
    let p = Place::new(json!({})).await;
    let mut t = Terminal::new(&p, &[]);
    t.until("/help");
    t.press("/screenshot\r");
    t.until("With your next message: ");
    t.press("/image\r");
    t.until("screen-");
    t.press("What is wrong here?\r");
    t.until("Seen.");
    assert_eq!((p.taken(), pictures(&p.requests()[0])), (1, 1));
}

/// The chat in a terminal, as a person has it.
struct Terminal {
    pty: ca_pty::Pty,
    keys: Box<dyn std::io::Write + Send>,
    said: std::sync::mpsc::Receiver<String>,
    /// All it showed, and how much of it was waited for.
    all: String,
    read: usize,
}

impl Terminal {
    fn new(p: &Place, env: &[(&str, String)]) -> Terminal {
        let mut command = p.command();
        command.envs(env.iter().map(|(k, v)| (k, v)));
        let own = |(k, v): (&std::ffi::OsStr, Option<&std::ffi::OsStr>)| {
            Some((k.to_string_lossy().into_owned(), v?.to_string_lossy().into_owned()))
        };
        let env: Vec<(String, String)> = command.get_envs().filter_map(own).collect();
        let gone: Vec<&str> = command.get_envs().filter(|(_, v)| v.is_none()).filter_map(|(k, _)| k.to_str()).collect();
        let args: Vec<String> = vec!["chat".into(), "-C".into(), p.folder.path().display().to_string()];
        let program = Path::new(env!("CARGO_BIN_EXE_code-arena"));
        let pty = ca_pty::Pty::spawn_without(program, &args, p.folder.path(), &env, &gone, 160, 40).expect("pty");
        let mut reader = pty.reader().expect("reader");
        let (tx, said) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || tx.send(String::from_utf8_lossy(&buf[..n]).into_owned()).is_err() {
                    break;
                }
            }
        });
        let keys = pty.writer().expect("writer");
        Terminal { pty, keys, said, all: String::new(), read: 0 }
    }

    fn until(&mut self, part: &str) {
        let deadline = std::time::Instant::now() + Duration::from_secs(90);
        while !self.all[self.read..].contains(part) {
            assert!(std::time::Instant::now() < deadline, "{part}: {}", self.all);
            if let Ok(more) = self.said.recv_timeout(Duration::from_millis(100)) {
                self.all.push_str(&more);
            }
        }
        self.read = self.all.len();
    }

    fn press(&mut self, text: &str) {
        self.keys.write_all(text.as_bytes()).and_then(|()| self.keys.flush()).expect("typed");
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.pty.stop();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn signed_in_to_arena_it_is_sent_up_there_as_an_attached_picture_is_and_goes_whatever_the_list_says() {
    let p = Place::in_arena(json!({"supports_vision": false}), None).await;
    let (_ide, mut page) = in_arena(&p, true).await;
    send(&mut page, "/screenshot").await;
    until(&mut page, notice("goes with your next message")).await;
    let said = turn(&mut page, asks("What is wrong here?")).await;
    let user = said.iter().find(|v| v["type"] == "user").expect("the message");
    assert_eq!(user["attachments"][0]["name"], "shot.png", "as Arena names what it was sent: {user}");
    assert_eq!((notices(&said, DOUBTED), notices(&said, BLIND)), (1, 0), "{said:?}");
    let up = p.server.received_requests().await.expect("kept");
    assert_eq!(up.iter().filter(|r| r.method.as_str() == "POST" && r.url.path() == "/api/chat/attachments").count(), 1);
    let all = p.requests();
    let asked = all.iter().find(|b| !tools(b).is_empty()).expect("the turn's request");
    assert_eq!((p.taken(), pictures(asked)), (1, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn with_an_arena_whose_list_is_wrong_or_silent_the_model_is_shown_the_screen_it_asked_for() {
    for (says, doubted) in [(json!({"supports_vision": false}), true), (json!({"supports_vision": null}), false)] {
        let p = Place::in_arena(says, None).await;
        let (_ide, mut page) = in_arena(&p, doubted).await;
        let said = turn(&mut page, asks("take a screenshot and say what you see")).await;
        assert_eq!(said.iter().filter(|v| v["type"] == "ask").count(), 1, "the person is asked");
        assert_eq!(p.taken(), 1);
        let all = p.requests();
        let last = all.iter().rfind(|b| !tools(b).is_empty()).expect("asked");
        assert_eq!(pictures(last), 1, "the request after the result has it: {}", last["messages"]);
        assert!(result(std::slice::from_ref(last)).contains("the picture is shown to you"), "{last}");
        assert_eq!(notices(&said, DOUBTED), usize::from(doubted), "{said:?}");
        assert_eq!(notices(&said, REFUSED) + notices(&said, BLIND), 0, "{said:?}");
        // It took it: nothing more is said of it, and the next goes too.
        let said = turn(&mut page, asks("Please take a screenshot again")).await;
        assert_eq!(notices(&said, DOUBTED), 0, "{said:?}");
        assert_eq!((p.taken(), pictures(p.requests().iter().rfind(|b| !tools(b).is_empty()).expect("asked"))), (2, 2));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_engine_without_its_projector_behind_arena_is_asked_once_more_and_sent_no_picture_again() {
    for words in [NO_PROJECTOR, WRAPPED] {
        a_picture_is_refused_once(words).await;
    }
}

async fn a_picture_is_refused_once(engine: &'static str) {
    let p = Place::in_arena(json!({}), Some(engine)).await;
    let (_ide, mut page) = in_arena(&p, false).await;
    let said = turn(&mut page, asks("take a screenshot and say what you see")).await;
    let all: Vec<Value> = p.requests().into_iter().filter(|b| !tools(b).is_empty()).collect();
    assert_eq!(all.iter().map(pictures).collect::<Vec<_>>(), [0, 1, 0], "one more request, without it");
    let words = result(&all);
    assert!(words.contains("this model cannot see pictures") && !words.contains("is shown to you"), "{words}");
    assert_eq!((notices(&said, REFUSED), notices(&said, "without them")), (1, 1), "told once: {said:?}");
    // Of the screen none is taken any more, nor is the person asked: it would be shown to nobody.
    let said = turn(&mut page, asks("Please take a screenshot again")).await;
    assert_eq!((p.taken(), notices(&said, REFUSED)), (1, 0), "{said:?}");
    assert!(!said.iter().any(|v| v["type"] == "ask"), "{said:?}");
    let last = p.requests().iter().rfind(|b| !tools(b).is_empty()).expect("asked")["messages"].to_string();
    assert!(last.contains("none was taken of the screen"), "{last}");
    // The person's next is not sent.
    let from = p.folder.path().join("shot.png");
    page.send(Message::text(json!({"type": "attach", "key": "a", "name": "shot.png", "from": from}).to_string()))
        .await
        .expect("send");
    let kept = until(&mut page, |v| v["type"] == "attached_file" && v["key"] == "a").await;
    let said = turn(&mut page, json!({"type": "send", "text": "And this?", "attachments": [kept["id"]]})).await;
    assert_eq!((notices(&said, BLIND), notices(&said, REFUSED)), (1, 0), "{said:?}");
    let all = p.requests();
    assert_eq!(all.iter().filter(|b| pictures(b) > 0).count(), 1, "of all that was asked, titles too");
    let last = all.iter().rfind(|b| !tools(b).is_empty()).expect("asked")["messages"].to_string();
    assert!(last.contains("And this?") && last.contains("shot.png"), "it has the name: {last}");
    // Chosen again by the person (a projector may have been added since), its server is asked anew: the menu no longer
    // says that it cannot see, and the next picture is sent, once.
    page.send(Message::text(json!({"type": "model", "model": "m"}).to_string())).await.expect("send");
    let told = until(&mut page, |v| v["type"] == "settings_changed" && v["model_info"].is_array()).await;
    let row = told["model_info"].as_array().into_iter().flatten().find(|m| m["id"] == "m").expect("its row");
    assert!(row["vision_learned"].is_null() && row["vision_unsaid"] == true, "{row}");
    page.send(Message::text(json!({"type": "attach", "key": "b", "name": "shot.png", "from": from}).to_string()))
        .await
        .expect("send");
    let kept = until(&mut page, |v| v["type"] == "attached_file" && v["key"] == "b").await;
    let said = turn(&mut page, json!({"type": "send", "text": "And now?", "attachments": [kept["id"]]})).await;
    assert_eq!((notices(&said, BLIND), notices(&said, REFUSED)), (0, 1), "{said:?}");
    assert_eq!(p.requests().iter().filter(|b| pictures(b) > 0).count(), 2, "asked with it once more");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_picture_the_model_reads_is_shown_to_it_and_one_its_engine_refuses_costs_one_request() {
    for (blind, want) in [(false, &[0, 1][..]), (true, &[0, 1, 0])] {
        let p = Place::in_arena(json!({"supports_vision": false}), blind.then_some(NO_PROJECTOR)).await;
        let mut c = p.command();
        let out = c.envs(p.arena()).args(["-p", "read shot.png and say what it shows", "-C"]).arg(p.folder.path());
        let out = out.output().expect("runs");
        let told = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("Seen."), "{told}");
        let all: Vec<Value> = p.requests().into_iter().filter(|b| !tools(b).is_empty()).collect();
        assert_eq!(all.iter().map(pictures).collect::<Vec<_>>(), want, "{told}");
        let words = result(&all);
        assert!(words.contains("shot.png is a picture (image/png)."), "{words}");
        assert_eq!(words.contains("the picture is shown to you"), !blind, "{words}");
        assert_eq!((told.matches(REFUSED).count(), p.taken()), (usize::from(blind), 0), "{told}");
    }
}

/// The window gives a file by its path, the page by its bytes.
#[tokio::test(flavor = "multi_thread")]
async fn an_attached_picture_reaches_a_model_arenas_list_is_wrong_of_in_the_windows_way_and_the_pages() {
    use base64::Engine;
    let p = Place::in_arena(json!({"supports_vision": false}), None).await;
    let (_ide, mut page) = in_arena(&p, true).await;
    let data = base64::engine::general_purpose::STANDARD.encode(PNG);
    let ways = [("from", json!(p.folder.path().join("shot.png"))), ("data", json!(data))];
    for (n, (way, given)) in ways.into_iter().enumerate() {
        let mut m = json!({"type": "attach", "key": way, "name": "shot.png"});
        m[way] = given;
        page.send(Message::text(m.to_string())).await.expect("send");
        let kept = until(&mut page, |v| v["type"] == "attached_file" && v["key"] == way).await;
        let said = turn(&mut page, json!({"type": "send", "text": "What is it?", "attachments": [kept["id"]]})).await;
        assert_eq!(notices(&said, DOUBTED), usize::from(n == 0), "{way}: {said:?}");
        let all = p.requests();
        assert_eq!(pictures(all.iter().rfind(|b| !tools(b).is_empty()).expect("asked")), n + 1, "{way}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_picture_added_in_the_terminal_reaches_a_model_arenas_list_is_wrong_of_and_the_person_is_told_once() {
    let p = Place::in_arena(json!({"supports_vision": false}), None).await;
    let mut t = Terminal::new(&p, &p.arena());
    t.until("/help");
    t.press("/image shot.png\r");
    t.until("With your next message: shot.png.");
    t.press("What is it?\r");
    t.until("Seen.");
    assert_eq!(t.all.matches("They are sent to find out").count(), 1, "{}", t.all);
    assert_eq!(pictures(&p.requests()[0]), 1);
}
