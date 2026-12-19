//! With a Farzan (Arena) account, a session on Arena's models needs a Farzan project: until it has one, no path
//! (`-p`, a schedule, the terminal, the IDE) asks the model anything or makes a chat in Arena, and each asks for one.
//! A project picked is kept for the session and its folder, so the folder's next runs take it.

#![cfg(unix)]

use std::io::{BufRead, Read};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const NEEDED: &str = "Pick a Farzan project for this session first";

/// A model that answers every request with the same words.
async fn gateway() -> MockServer {
    let g = MockServer::start().await;
    let event = json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}]});
    Mock::given(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n")),
        )
        .mount(&g)
        .await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "qwen"}]})))
        .mount(&g)
        .await;
    g
}

/// Arena, with one project of the person's, and chats it makes (`c-1`) and puts in a project.
async fn arena() -> MockServer {
    let a = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/code-arena/projects"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"projects": [{"id": "p-1", "name": "Payments"}]})),
        )
        .mount(&a)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": "c-1", "created": true})))
        .mount(&a)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/code-arena/chats/c-1/project"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&a)
        .await;
    a
}

/// The bodies of the requests sent to `to` with `how`.
async fn sent(server: &MockServer, how: &str, to: &str) -> Vec<Value> {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.method == how && r.url.path() == to)
        .map(|r| serde_json::from_slice(&r.body).unwrap_or(Value::Null))
        .collect()
}

/// Nothing asked of the model, no chat made in Arena.
async fn nothing_went(g: &MockServer, a: &MockServer) {
    assert!(sent(g, "POST", "/v1/chat/completions").await.is_empty(), "the model was asked");
    assert!(sent(a, "POST", "/api/code-arena/chats").await.is_empty(), "a chat was made in Arena");
}

fn env(home: &Path, arena: &MockServer, gateway: &MockServer) -> Vec<(String, String)> {
    [
        ("CODE_ARENA_HOME", home.display().to_string()),
        ("NO_COLOR", "1".into()),
        ("NO_PROXY", "127.0.0.1,localhost".into()),
        ("ARENA_URL", arena.uri()),
        ("ARENA_API_KEY", "sk-test-only".into()),
        ("ARENA_GATEWAY_URL", gateway.uri()),
        ("ARENA_MODEL", "qwen".into()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

const OTHERS: &[&str] = &["ARENA_MCP_URL", "CODE_ARENA_MODE", "ARENA_PROJECT"];

fn code_arena(home: &Path, arena: &MockServer, gateway: &MockServer) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    for v in OTHERS {
        c.env_remove(v);
    }
    c.envs(env(home, arena, gateway));
    c
}

/// The person's settings: Arena's tools and the code tools off, so nothing else is asked at start.
fn quiet(home: &Path) {
    let config = home.join("config");
    std::fs::create_dir_all(&config).expect("config");
    let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "tools.sandbox": "off"});
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
}

#[tokio::test]
async fn a_run_nobody_watches_is_refused_without_a_project_and_runs_with_the_folders_or_the_settings() {
    let (g, a) = (gateway().await, arena().await);
    let home = tempfile::tempdir().expect("home");
    quiet(home.path());
    let folder = tempfile::tempdir().expect("folder");
    let run = |c: &mut Command| c.args(["-p", "hi", "-C"]).arg(folder.path()).output().expect("runs");
    let out = run(&mut code_arena(home.path(), &a, &g));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{stderr}");
    assert!(stderr.contains(NEEDED) && stderr.contains("ARENA_PROJECT"), "{stderr}");
    nothing_went(&g, &a).await;
    // Named by the person's setting: it runs, in that project.
    let out = run(code_arena(home.path(), &a, &g).env("ARENA_PROJECT", "p-1"));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let asked = sent(&g, "POST", "/v1/chat/completions").await;
    assert_eq!(asked.len(), 1);
    assert!(asked[0]["metadata"]["tags"].as_array().is_some_and(|t| t.contains(&json!("project:p-1"))), "{}", asked[0]);
    for put in sent(&a, "PUT", "/api/code-arena/chats/c-1/project").await {
        assert_eq!(put, json!({"projectId": "p-1"}));
    }
}

#[tokio::test]
async fn a_schedule_without_a_project_asks_nothing_and_its_run_says_why() {
    let (g, a) = (gateway().await, arena().await);
    let home = tempfile::tempdir().expect("home");
    quiet(home.path());
    let folder = tempfile::tempdir().expect("folder");
    let add = code_arena(home.path(), &a, &g)
        .args(["schedule", "add", "nightly", "--every", "2h", "-C"])
        .arg(folder.path())
        .args(["look", "around"])
        .output()
        .expect("runs");
    assert!(add.status.success(), "{}", String::from_utf8_lossy(&add.stderr));
    let out = code_arena(home.path(), &a, &g).args(["schedule", "run", "nightly"]).output().expect("runs");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    // Each run's record names its log.
    let logs: String = std::fs::read_dir(home.path().join("config/schedules/nightly"))
        .map(|d| {
            d.flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
                .filter_map(|e| serde_json::from_str::<Value>(&std::fs::read_to_string(e.path()).ok()?).ok())
                .filter_map(|r| std::fs::read_to_string(r["log"].as_str()?).ok())
                .collect()
        })
        .unwrap_or_default();
    assert!(said.contains(NEEDED) || logs.contains(NEEDED), "{said}\n{logs}");
    nothing_went(&g, &a).await;
}

#[tokio::test]
async fn the_terminal_refuses_a_message_without_a_project_and_lists_them_to_pick_from() {
    let (g, a) = (gateway().await, arena().await);
    let home = tempfile::tempdir().expect("home");
    quiet(home.path());
    let folder = tempfile::tempdir().expect("folder");
    let program = Path::new(env!("CARGO_BIN_EXE_code-arena"));
    let args: Vec<String> =
        ["chat", "hi", "-C"].iter().map(|s| s.to_string()).chain([folder.path().display().to_string()]).collect();
    let mut pty = ca_pty::Pty::spawn_without(program, &args, folder.path(), &env(home.path(), &a, &g), OTHERS, 120, 40)
        .expect("pty");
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
    let mut shown = String::new();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !(shown.contains(NEEDED) && shown.contains("Payments")) && Instant::now() < deadline {
        if let Ok(part) = rx.recv_timeout(Duration::from_millis(200)) {
            shown.push_str(&part);
        }
    }
    pty.stop();
    assert!(shown.contains(NEEDED) && shown.contains("1. Payments"), "{shown}");
    nothing_went(&g, &a).await;
}

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn ide(home: &Path, folder: &Path, a: &MockServer, g: &MockServer) -> (Kill, Page) {
    let mut child = code_arena(home, a, g)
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
    let (base, key) = url.split_once("/?k=").expect("key in it");
    let host = base.trim_start_matches("http://");
    let mut r = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
        format!("ws://{host}/ws").as_str(),
    )
    .expect("request");
    r.headers_mut().insert("cookie", format!("code_arena={key}").parse().expect("h"));
    r.headers_mut().insert("origin", base.parse().expect("h"));
    let (page, _) = tokio_tungstenite::connect_async(r).await.expect("the page connects");
    (child, page)
}

async fn until(page: &mut Page, is: impl Fn(&Value) -> bool) -> Value {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(30), page.next())
            .await
            .expect("in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(t) = m {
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

#[tokio::test]
async fn the_ide_gives_a_message_back_and_opens_the_picker_and_a_project_picked_is_kept_for_the_folder() {
    let (g, a) = (gateway().await, arena().await);
    let home = tempfile::tempdir().expect("home");
    quiet(home.path());
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    {
        let (_child, mut page) = ide(home.path(), &root, &a, &g).await;
        let page = &mut page;
        until(page, |v| v["type"] == "state").await;
        say(page, json!({"type": "send", "text": "hi", "key": "w-1"})).await;
        let refused = until(page, |v| v["type"] == "refused" && v["of"] == "send").await;
        assert_eq!(refused["key"], "w-1");
        let needed = until(page, |v| v["type"] == "project_needed").await;
        assert!(needed["text"].as_str().is_some_and(|t| t.contains(NEEDED)), "{needed}");
        nothing_went(&g, &a).await;
        // Asking again is refused before anything is rewound: it would cut the conversation and put files back first.
        say(page, json!({"type": "again", "q": 1, "text": "hi"})).await;
        let refused = until(page, |v| v["type"] == "refused" && v["of"] == "again").await;
        assert!(refused["reason"].as_str().is_some_and(|t| t.contains(NEEDED)), "{refused}");
        nothing_went(&g, &a).await;
        // Typed, as a face with no picker of its own puts it, and from the picker.
        say(page, json!({"type": "send", "text": "/project Payments", "key": "w-3"})).await;
        let notice = until(page, |v| v["type"] == "notice" && v["of"] == "project_set").await;
        assert_eq!(notice["error"], false, "{notice}");
        nothing_went(&g, &a).await;
        say(page, json!({"type": "project_set", "id": "p-1"})).await;
        let notice = until(page, |v| v["type"] == "notice" && v["of"] == "project_set").await;
        assert_eq!(notice["error"], false, "{notice}");
        let listed = until(page, |v| v["type"] == "projects").await;
        assert_eq!(listed["current"], json!({"id": "p-1", "name": "Payments"}));
        say(page, json!({"type": "send", "text": "hi", "key": "w-2"})).await;
        until(page, |v| v["type"] == "turn_end").await;
        assert_eq!(sent(&g, "POST", "/v1/chat/completions").await.len(), 1);
        // A chat made in Arena is put in the project before anything is sent to it.
        let got: Vec<String> = a
            .received_requests()
            .await
            .unwrap_or_default()
            .iter()
            .map(|r| format!("{} {}", r.method, r.url.path()))
            .filter(|r| r.contains("/chats"))
            .collect();
        if let Some(made) = got.iter().position(|r| r == "POST /api/code-arena/chats") {
            let put = got.iter().position(|r| r == "PUT /api/code-arena/chats/c-1/project").expect("put in it");
            let first = got.iter().position(|r| r == "POST /api/code-arena/chats/c-1/messages");
            assert!(made < put && first.is_none_or(|f| put < f), "{got:?}");
        }
    }
    // The folder's next run takes the project picked there.
    let out = code_arena(home.path(), &a, &g).args(["-p", "again", "-C"]).arg(&root).output().expect("runs");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(sent(&g, "POST", "/v1/chat/completions").await.len(), 2);
}

/// What the editor's views read: the session's `state` says the rule (`project{needed, held, current}`), the status
/// after a change of model says whether that model is held, and the `projects` said after a pick says it is not.
#[tokio::test]
async fn the_ide_says_the_projects_rule_in_state_and_status_and_the_projects_after_a_pick() {
    let (g, a) = (gateway().await, arena().await);
    let provider = gateway().await;
    // Arena lets the person use their own providers.
    Mock::given(path("/api/code-arena/config"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"codeArenaProviders": true})))
        .mount(&a)
        .await;
    let home = tempfile::tempdir().expect("home");
    quiet(home.path());
    let credentials = json!({"providers": {"gpu": {"url": provider.uri(), "models": ["m1"]}}});
    std::fs::write(home.path().join("config/credentials.json"), credentials.to_string()).expect("credentials");
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let (_child, mut page) = ide(home.path(), &root, &a, &g).await;
    let page = &mut page;
    let state = until(page, |v| v["type"] == "state").await;
    assert_eq!(state["project"], json!({"needed": true, "held": true, "current": null}), "{state}");
    // A model of the person's own provider needs no project: the status that follows says it is not held. Until Arena
    // has answered the session's account ask the person's providers are held off (`ide_banners::took`), so a status
    // for the model sent before that answer says it held (as on a slow macOS runner); the answer gives the providers
    // back and a status follows it. So wait for the status that is not held, not the first one for the model.
    say(page, json!({"type": "model", "model": "gpu:m1"})).await;
    let status =
        until(page, |v| v["type"] == "status" && v["model"] == "gpu:m1" && v["project"]["held"] == false).await;
    assert_eq!(status["project"], json!({"needed": true, "held": false, "current": null}), "{status}");
    say(page, json!({"type": "model", "model": "qwen"})).await;
    let status = until(page, |v| v["type"] == "status" && v["model"] == "qwen").await;
    assert_eq!(status["project"]["held"], true, "{status}");
    say(page, json!({"type": "send", "text": "hi", "key": "w-1"})).await;
    until(page, |v| v["type"] == "project_needed").await;
    say(page, json!({"type": "project_set", "id": "p-1"})).await;
    let listed = until(page, |v| v["type"] == "projects").await;
    assert_eq!((&listed["held"], &listed["current"]["id"]), (&json!(false), &json!("p-1")), "{listed}");
    // The next status says it too, and a `projects` asked for in passing (no `held`) is the page's own to read.
    say(page, json!({"type": "model", "model": "qwen"})).await;
    let status = until(page, |v| v["type"] == "status" && v["model"] == "qwen").await;
    assert_eq!(
        status["project"],
        json!({"needed": true, "held": false, "current": {"id": "p-1", "name": "Payments"}}),
        "{status}"
    );
    nothing_went(&g, &a).await;
}

/// A project the session is to be in that Arena does not list (deleted on the web, a typo, its name given for its id)
/// is no project: Arena's models are asked nothing and no chat is made, and what is wrong is said.
#[tokio::test]
async fn a_project_arena_does_not_list_is_no_project_and_its_name_is_not_its_id() {
    let (g, a) = (gateway().await, arena().await);
    let home = tempfile::tempdir().expect("home");
    quiet(home.path());
    let folder = tempfile::tempdir().expect("folder");
    for (given, hint) in [("p-gone", ""), ("Payments", "p-1")] {
        let out = code_arena(home.path(), &a, &g)
            .env("ARENA_PROJECT", given)
            .args(["-p", "hi", "-C"])
            .arg(folder.path())
            .output()
            .expect("runs");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{given}: {stderr}");
        assert!(stderr.contains("is not the id of one of your Farzan projects") && stderr.contains(hint), "{stderr}");
        nothing_went(&g, &a).await;
    }
}

/// Arena says it has these features.
async fn keeps(a: &MockServer, features: &[&str]) {
    Mock::given(path("/api/code-arena/capabilities"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "features": features })))
        .mount(a)
        .await;
}

/// Every request's body sent to these servers, as text.
async fn bodies(servers: &[&MockServer]) -> String {
    let mut all = String::new();
    for s in servers {
        for r in s.received_requests().await.unwrap_or_default() {
            all.push_str(&format!("{} {} {}\n", r.method, r.url, String::from_utf8_lossy(&r.body)));
        }
    }
    all
}

/// A message a prompt hook blocks is not sent anywhere: not to Arena's recall, not as a chat's title.
#[tokio::test]
async fn a_message_a_prompt_hook_blocks_leaves_for_nowhere() {
    let (g, a) = (gateway().await, arena().await);
    // An Arena that keeps chats and memories: what the session sends it, it sends.
    keeps(&a, &["chat_sync", "memory", "projects"]).await;
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "tools.sandbox": "off",
        "hooks": {"UserPromptSubmit": [{"hooks": [{"type": "command", "command": "grep -q hush && { echo 'not that' >&2; exit 2; } || exit 0"}]}]}});
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let (_child, mut page) = ide(home.path(), &root, &a, &g).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;
    say(page, json!({"type": "project_set", "id": "p-1"})).await;
    until(page, |v| v["type"] == "notice" && v["of"] == "project_set").await;
    say(page, json!({"type": "send", "text": "hush-4711 words", "key": "w-1"})).await;
    until(page, |v| v["type"] == "turn_end").await;
    // A message the hook lets through goes as ever, after it.
    say(page, json!({"type": "send", "text": "fine words", "key": "w-2"})).await;
    until(page, |v| v["type"] == "turn_end").await;
    let all = bodies(&[&g, &a]).await;
    assert!(all.contains("fine words"), "{all}");
    assert!(!all.contains("hush-4711"), "{all}");
}

/// The terminal with these first words, until what it shows passes `done` (a minute at most).
fn terminal(
    home: &Path,
    folder: &Path,
    a: &MockServer,
    g: &MockServer,
    words: &str,
    done: impl Fn(&str) -> bool,
) -> String {
    let program = Path::new(env!("CARGO_BIN_EXE_code-arena"));
    let args: Vec<String> = vec!["chat".into(), words.into(), "-C".into(), folder.display().to_string()];
    let mut pty = ca_pty::Pty::spawn_without(program, &args, folder, &env(home, a, g), OTHERS, 120, 40).expect("pty");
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
    let mut shown = String::new();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done(&shown) && Instant::now() < deadline {
        if let Ok(part) = rx.recv_timeout(Duration::from_millis(200)) {
            shown.push_str(&part);
        }
    }
    pty.stop();
    shown
}

/// Without a project, `/context` counts with no help from Arena's tokenizer, and `/sync all` sends no session of the
/// folder that has none to Arena.
#[tokio::test]
async fn context_and_sync_all_send_nothing_to_arena_without_a_project() {
    let g = gateway().await;
    let home = tempfile::tempdir().expect("home");
    quiet(home.path());
    let folder = tempfile::tempdir().expect("folder");
    // An earlier run, its chat not made (Arena refused it): its messages wait to be sent.
    let earlier = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/chats"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&earlier)
        .await;
    keeps(&earlier, &["chat_sync", "projects"]).await;
    let out = code_arena(home.path(), &earlier, &g)
        .env("ARENA_PROJECT", "p-1")
        .args(["-p", "earlier words", "-C"])
        .arg(folder.path())
        .output()
        .expect("runs");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let a = arena().await;
    // Arena has projects (a session on its models waits for one) and keeps chats.
    keeps(&a, &["chat_sync", "projects"]).await;
    Mock::given(method("POST"))
        .and(path("/api/code-arena/tokenize"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"counts": [1, 1, 1, 1, 1, 1]})))
        .mount(&a)
        .await;
    let shown = terminal(home.path(), folder.path(), &a, &g, "/context", |s| s.contains("tool results"));
    assert!(shown.contains("tool results"), "{shown}");
    assert!(sent(&a, "POST", "/api/code-arena/tokenize").await.is_empty(), "the context went to Arena");
    let shown = terminal(home.path(), folder.path(), &a, &g, "/sync all", |s| {
        s.contains("Sent ") || s.contains("every session") || s.contains("wait for a Farzan project")
    });
    assert!(shown.contains("wait for a Farzan project"), "{shown}");
    assert!(sent(&a, "POST", "/api/code-arena/chats").await.is_empty(), "a chat was made in Arena");
}
