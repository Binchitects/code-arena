//! The PET's side of the driver, against the program as people run it: a quick task started from a second face
//! (the PET is one more) is answered with the key it gave, so only that face takes the answer as its own, is listed
//! once in the jobs every face sees, and is opened from there; a window's place kept is in the `state` of every face
//! and of the next IDE; and `code-arena pet` with no IDE open says so and ends with 1.

#![cfg(unix)]

use std::io::BufRead;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn program(home: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    c
}

/// The IDE started on a folder, served to pages: its address.
fn ide(home: &Path, folder: &Path, gateway: &str) -> (Kill, String) {
    let mut child = program(home)
        .args(["ide", "--no-open", "-C"])
        .arg(folder)
        .env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway)
        .env("ARENA_MODEL", "qwen")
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
    tokio_tungstenite::connect_async(r).await.expect("the page connects").0
}

/// The next message that is the one waited for; the others are passed over.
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

/// A folder and a home for the IDE: settings that keep it to itself.
fn setting_up() -> (tempfile::TempDir, tempfile::TempDir) {
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let settings = json!({"agent.mode": "ask", "mcp.arenaTools": false, "mcp.coreIntelTools": false,
                          "arena.syncChats": false, "tools.sandbox": "off"});
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
    (home, tempfile::tempdir().expect("folder"))
}

#[tokio::test]
async fn a_quick_task_from_a_second_face_is_its_own_listed_once_and_opened_and_a_place_kept_outlives_the_ide() {
    let gateway = wiremock::MockServer::start().await;
    // The task's model holds its answer, so the task is at work while it is listed.
    let held = wiremock::ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(
            "data: {\"choices\": [{\"delta\": {\"content\": \"Done.\"}, \"finish_reason\": \"stop\"}]}\n\ndata: [DONE]\n\n",
        )
        .set_delay(Duration::from_secs(300));
    wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions")).respond_with(held).mount(&gateway).await;
    let (home, folder) = setting_up();
    let (child, url) = ide(home.path(), folder.path(), &gateway.uri());
    let (mut window, mut pet) = (page(&url).await, page(&url).await);
    until(&mut window, |v| v["type"] == "state").await;
    until(&mut pet, |v| v["type"] == "state").await;

    say(&mut pet, json!({"type": "agent_task_new", "prompt": "Look over the notes.", "edits": false, "key": "pet:1"}))
        .await;
    let started = until(&mut pet, |v| v["type"] == "agent_task_new").await;
    assert_eq!((started["key"].as_str(), &started["error"]), (Some("pet:1"), &Value::Null), "{started}");
    let id = started["id"].as_str().expect("id").to_string();
    // The other face hears the same answer, with the PET's key: not its own.
    let heard = until(&mut window, |v| v["type"] == "agent_task_new").await;
    assert_eq!(heard["key"], "pet:1");
    // One refused carries its key too.
    say(&mut pet, json!({"type": "agent_task_new", "prompt": " ", "edits": false, "key": "pet:2"})).await;
    let refused = until(&mut pet, |v| v["type"] == "agent_task_new").await;
    assert_eq!(refused["key"], "pet:2");
    assert!(refused["error"].is_string(), "{refused}");

    say(&mut window, json!({"type": "jobs"})).await;
    let all = until(&mut window, |v| v["type"] == "jobs").await["items"].as_array().cloned().unwrap_or_default();
    let ours: Vec<&Value> = all.iter().filter(|j| j["title"] == "Look over the notes.").collect();
    assert_eq!(ours.len(), 1, "listed once: {all:?}");
    assert_eq!((&ours[0]["kind"], &ours[0]["state"]), (&json!("sub-agent"), &json!("running")), "{all:?}");
    let job = ours[0]["id"].as_str().expect("job id").to_string();
    assert!(job.ends_with(&id), "{job} is task {id}");
    say(&mut pet, json!({"type": "job_open", "id": job})).await;
    let opened = until(&mut pet, |v| v["type"] == "job_open" && v["id"] == job.as_str()).await;
    assert_eq!(opened["agent_task"], id.as_str(), "{opened}");

    // A window's place: kept for the person, said to every face that comes, and by the next IDE.
    say(&mut pet, json!({"type": "place_keep", "key": "pet", "x": 1500, "y": 60})).await;
    say(&mut pet, json!({"type": "place_keep", "key": "../away", "x": 1, "y": 2})).await;
    // A face's messages are taken in the order sent: once the jobs are answered, the places were kept.
    say(&mut pet, json!({"type": "jobs"})).await;
    until(&mut pet, |v| v["type"] == "jobs").await;
    let mut late = page(&url).await;
    let seen = until(&mut late, |v| v["type"] == "state").await["places"].clone();
    assert_eq!(seen, json!({"pet": {"x": 1500.0, "y": 60.0}}));
    drop((window, pet, late, child));
    let other = tempfile::tempdir().expect("another folder");
    let (_child, url) = ide(home.path(), other.path(), &gateway.uri());
    let mut next = page(&url).await;
    let places = until(&mut next, |v| v["type"] == "state").await["places"].clone();
    assert_eq!(places, json!({"pet": {"x": 1500.0, "y": 60.0}}), "the person's, whatever the folder");
}

#[test]
fn the_pet_command_with_no_ide_open_says_so_and_ends_with_1() {
    let (home, _folder) = setting_up();
    let out = program(home.path()).arg("pet").output().expect("runs");
    assert_eq!(out.status.code(), Some(1));
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("No Code Arena IDE is open."), "{said}");
}

#[test]
fn the_words_after_pet_that_do_nothing_yet_say_so_and_the_help_names_none_of_them() {
    let home = tempfile::tempdir().expect("home");
    let help = program(home.path()).args(["pet", "--help"]).output().expect("runs");
    let text = String::from_utf8_lossy(&help.stdout).into_owned();
    assert!(help.status.success(), "{text}");
    for word in ["stay", "card", "import", "login"] {
        assert!(!text.contains(word), "{word} in {text}");
    }
    for words in [&["pet", "list"][..], &["pet", "status", "--json"], &["pet", "stay", "--login"], &["pet", "card"]] {
        let said = program(home.path()).args(words).output().expect("runs");
        assert_eq!(said.status.code(), Some(2), "{words:?}");
        assert!(String::from_utf8_lossy(&said.stderr).contains("cannot do that yet"), "{words:?}: {said:?}");
        assert!(said.stdout.is_empty(), "{words:?}: {said:?}");
    }
}
