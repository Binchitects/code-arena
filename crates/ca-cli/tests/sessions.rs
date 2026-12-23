//! The list of all sessions against the program as people run it: what each running one does is told by itself, one
//! that was killed is seen as interrupted at once, and a page is shown its own folder's sessions only.

use std::io::BufRead;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Kill(std::process::Child);

impl Kill {
    fn now(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Kill {
    fn drop(&mut self) {
        self.now();
    }
}

/// A home with nothing of Arena's in it.
fn home() -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
                          "tools.sandbox": "off"});
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
    home
}

fn program(home: &Path, gateway: &str) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE", "DISPLAY", "WAYLAND_DISPLAY", "WSL_DISTRO_NAME"] {
        c.env_remove(v);
    }
    c.env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway)
        .env("ARENA_MODEL", "qwen");
    c
}

/// A model that asks the person when it is told "ask", never answers "wait" in the test's time, and says "Done." to
/// the rest.
struct Model;

impl wiremock::Respond for Model {
    fn respond(&self, req: &wiremock::Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
        let last = body["messages"].as_array().and_then(|m| m.last()).cloned().unwrap_or_default();
        let says = |w: &str| last["role"] == "user" && last.to_string().contains(w);
        let event = if says("ask me") {
            let args = json!({"questions": [
                {"header": "Store", "question": "Which store?", "options": [{"label": "SQLite"}, {"label": "Postgres"}]}
            ]});
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "q1", "function":
                   {"name": "ask_person", "arguments": args.to_string()}}]}, "finish_reason": "tool_calls"}]})
        } else {
            json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}]})
        };
        let r = ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"));
        if says("wait long") { r.set_delay(Duration::from_secs(600)) } else { r }
    }
}

async fn model() -> MockServer {
    let gw = MockServer::start().await;
    Mock::given(path("/v1/chat/completions")).respond_with(Model).mount(&gw).await;
    gw
}

/// What `code-arena sessions` says, with these words after it.
fn listed(home: &Path, more: &[&str]) -> Vec<Value> {
    let out = program(home, "http://127.0.0.1:1").args(["sessions", "--json"]).args(more).output().expect("runs");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).expect("json");
    assert_eq!(v["version"], 1);
    v["sessions"].as_array().expect("sessions").clone()
}

/// Waits until the only session stands so.
fn until_it_is(home: &Path, state: &str) -> Value {
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        let all = listed(home, &[]);
        if let [one] = &all[..]
            && one["state"] == state
        {
            return one.clone();
        }
        assert!(Instant::now() < end, "never {state}: {all:?}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_works_until_it_ends_and_one_that_is_killed_was_interrupted() {
    let (home, folder, gw) = (home(), tempfile::tempdir().expect("folder"), model().await);
    assert!(listed(home.path(), &[]).is_empty());
    let mut run = Kill(
        program(home.path(), &gw.uri())
            .args(["-p", "wait long", "-C"])
            .arg(folder.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("runs"),
    );
    let one = until_it_is(home.path(), "working");
    assert_eq!((one["title"].as_str(), one["open"]["face"].as_str()), (Some("wait long"), Some("run")));
    assert_eq!(one["open"]["pid"], run.0.id());
    // Opened in a second place while it works: refused, with where it is.
    let id = one["id"].as_str().expect("id").to_string();
    let open = || program(home.path(), "http://127.0.0.1:1").args(["sessions", "--open", &id]).output().expect("runs");
    let said = open();
    assert!(!said.status.success() && String::from_utf8_lossy(&said.stderr).contains("run at work"), "{said:?}");
    run.now();
    let one = until_it_is(home.path(), "interrupted");
    assert_eq!(one["open"], Value::Null);
    assert_eq!(listed(home.path(), &["--state", "working"]).len(), 0);
    assert_eq!(listed(home.path(), &["--state", "interrupted", "WAIT"]).len(), 1);

    // Another that ends in order is idle, newest first, and leaves nothing beside the store.
    let out = program(home.path(), &gw.uri()).args(["-p", "hello", "-C"]).arg(folder.path()).output().expect("runs");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let all = listed(home.path(), &[]);
    let states: Vec<_> = all.iter().map(|s| (s["title"].as_str(), s["state"].as_str())).collect();
    assert_eq!(states, [(Some("hello"), Some("idle")), (Some("wait long"), Some("interrupted"))]);
    let left = std::fs::read_dir(home.path().join("data").join("live")).expect("live").flatten();
    let own = format!("{}-", run.0.id());
    let left: Vec<_> = left.map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert!(left.iter().all(|n| n.starts_with(&own)), "only what the killed one left: {left:?}");

    // The words for a person, and the command that takes one up.
    let out = program(home.path(), &gw.uri()).args(["sessions", "hello"]).output().expect("runs");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(text.contains("STATE") && text.contains("hello") && text.contains("--resume"), "{text}");
    #[cfg(target_os = "linux")]
    {
        // No screen here: the command is printed in place of a window.
        let said = String::from_utf8_lossy(&open().stdout).into_owned();
        assert!(said.starts_with("code-arena -C ") && said.trim_end().ends_with(&format!("--resume {id}")), "{said}");
    }
}

/// The page of a folder, started with `args`, and its address.
fn served(home: &Path, gw: &MockServer, folder: &Path, args: &[&str]) -> (Kill, String) {
    let mut child = program(home, &gw.uri())
        .args(["ide", "--no-open"])
        .args(args)
        .arg("-C")
        .arg(folder)
        .stderr(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .expect("runs");
    let stderr = child.stderr.take().expect("stderr");
    let ide = Kill(child);
    let url = std::io::BufReader::new(stderr)
        .lines()
        .map_while(Result::ok)
        .find_map(|l| l.split("The IDE: ").nth(1).map(str::to_string))
        .expect("the address");
    (ide, url)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_at_work_in_one_program_is_not_called_ended_by_another_that_opens_its_session() {
    let (home, folder, gw) = (home(), tempfile::tempdir().expect("folder"), model().await);
    let mut run = program(home.path(), &gw.uri());
    run.args(["-p", "wait long", "-C"]).arg(folder.path()).stdout(Stdio::null()).stderr(Stdio::null());
    let _run = Kill(run.spawn().expect("runs"));
    let id = until_it_is(home.path(), "working")["id"].as_str().expect("id").to_string();
    let ended = || {
        let store = ca_session::Store::open(&home.path().join("data").join("sessions.db")).expect("store");
        let all = store.page(&id, 9, None).expect("page").messages;
        let seq = all.first().expect("the request").seq;
        store.details(&id, seq).expect("details").remove(&seq).expect("kept")["ended"].clone()
    };
    assert_eq!(ended(), "running");
    let (_ide, _) = served(home.path(), &gw, folder.path(), &["--resume", &id]);
    assert_eq!(ended(), "running", "it works on in the other");
}

async fn page(url: &str) -> Page {
    let (base, key) = url.split_once("/?k=").expect("key in it");
    let host = base.trim_start_matches("http://");
    let mut r = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
        format!("ws://{host}/ws").as_str(),
    )
    .expect("request");
    r.headers_mut().insert("cookie", format!("code_arena={key}").parse().expect("h"));
    r.headers_mut().insert("origin", base.parse().expect("h"));
    tokio_tungstenite::connect_async(r).await.expect("the page connects").0
}

async fn say(page: &mut Page, m: Value) {
    page.send(Message::text(m.to_string())).await.expect("send");
}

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

#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_asks_waits_for_the_person_and_a_page_sees_its_folders_alone() {
    let (home, folder, gw) = (home(), tempfile::tempdir().expect("folder"), model().await);
    // Another folder's session, which the page is not to be told of.
    let other = tempfile::tempdir().expect("other");
    let out = program(home.path(), &gw.uri()).args(["-p", "elsewhere", "-C"]).arg(other.path()).output().expect("runs");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let (mut ide, url) = served(home.path(), &gw, folder.path(), &[]);
    let mut page = page(&url).await;
    say(&mut page, json!({"type": "send", "text": "ask me"})).await;
    let question = until(&mut page, |v| v["type"] == "question").await;
    let here = |state: &str| {
        let all = listed(home.path(), &["ask"]);
        assert_eq!((all.len(), all[0]["state"].as_str()), (1, Some(state)), "{all:?}");
        all[0].clone()
    };
    assert_eq!(here("waiting")["open"]["face"], "browser");
    say(&mut page, json!({"type": "sessions"})).await;
    let list = until(&mut page, |v| v["type"] == "sessions").await;
    assert_eq!(
        (list["items"][0]["title"].as_str(), list["items"][0]["state"].as_str()),
        (Some("ask me"), Some("waiting"))
    );
    say(&mut page, json!({"type": "sessions_all"})).await;
    let list = until(&mut page, |v| v["type"] == "sessions_all").await;
    assert_eq!((list["all"].clone(), list["items"].as_array().map(Vec::len)), (json!(false), Some(1)), "{list}");
    let elsewhere = listed(home.path(), &["elsewhere"])[0]["id"].clone();
    say(&mut page, json!({"type": "session_window", "id": elsewhere})).await;
    let refused = until(&mut page, |v| v["type"] == "session_window").await;
    assert!(refused["error"].as_str().is_some_and(|e| e.starts_with("Only the window")), "{refused}");
    let answers = json!([{"picked": ["SQLite"]}]);
    say(&mut page, json!({"type": "question_answer", "id": question["id"], "answers": answers})).await;
    until(&mut page, |v| v["type"] == "turn_end").await;
    here("idle");
    ide.now();
    let one = listed(home.path(), &["ask"]);
    assert_eq!((one[0]["state"].as_str(), one[0]["open"].clone()), (Some("idle"), Value::Null));
}
