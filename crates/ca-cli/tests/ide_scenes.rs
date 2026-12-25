//! The scenes of a page's empty places, against the program as people run it: a page is told the scene of its own day
//! and place, alone; that the person wants none is told to every face, and is so for the next IDE too.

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

/// A home whose settings keep Arena's tools and the chat's sync out of it, and a folder it trusts.
fn home_and_folder() -> (tempfile::TempDir, tempfile::TempDir) {
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false});
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let data = home.path().join("data");
    std::fs::create_dir_all(&data).expect("data");
    let trust = json!({"folders": {root.display().to_string(): true}}).to_string();
    std::fs::write(data.join("trust.json"), trust).expect("trust");
    (home, folder)
}

/// The IDE started on a folder, and its address (with the run's key).
fn ide(home: &Path, folder: &Path, gateway: &str) -> (Kill, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    let mut child = c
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
    let (page, _) = tokio_tungstenite::connect_async(r).await.expect("the page connects");
    page
}

/// The messages up to the one waited for, that one last.
async fn until(page: &mut Page, is: impl Fn(&Value) -> bool) -> Vec<Value> {
    let mut seen = Vec::new();
    loop {
        let m = tokio::time::timeout(Duration::from_secs(30), page.next())
            .await
            .expect("in time")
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

#[tokio::test]
async fn a_page_has_the_scene_of_its_day_and_not_today_holds_in_every_face_and_the_next_ide() {
    let (home, folder) = home_and_folder();
    let gateway = wiremock::MockServer::start().await;
    let (child, url) = ide(home.path(), folder.path(), &gateway.uri());
    let (mut a, mut b) = (page(&url).await, page(&url).await);
    let state = |v: &Value| v["type"] == "state";
    assert_eq!(until(&mut a, state).await.last().expect("state")["scenes"], json!({"not": ""}));
    until(&mut b, state).await;

    let ask = |day: &str| json!({"type": "scene_ask", "day": day, "hour": 9, "zone": "Asia/Tehran", "languages": ["fa-IR", "en"]});
    let scene = |v: &Value| v["type"] == "scene";
    say(&mut a, ask("2027-03-21")).await;
    let said = until(&mut a, scene).await.pop().expect("a scene");
    assert_eq!((said["id"].as_str(), said["toy"].as_bool()), (Some("nowruz"), Some(true)));
    assert!(said["art"]["steps"].is_array() && said["art"]["pieces"][0]["svg"].is_string());

    // Not today: told to both; the day's scene is gone, the next day's is not.
    say(&mut a, json!({"type": "scene_not_today", "day": "2027-03-21", "id": "nowruz"})).await;
    let quiet = |v: &Value| v["type"] == "scene_quiet";
    until(&mut a, quiet).await;
    let seen = until(&mut b, quiet).await;
    assert_eq!(seen.last().expect("told")["not"], "2027-03-21");
    assert!(!seen.iter().any(scene), "one page's scene was sent to the other");
    for (day, id) in [("2027-03-21", None), ("2027-03-22", Some("nowruz"))] {
        say(&mut b, ask(day)).await;
        assert_eq!(until(&mut b, scene).await.pop().expect("a scene")["id"].as_str(), id, "{day}");
    }

    // Not until I say: so for the next IDE, until it is said.
    say(&mut b, json!({"type": "scene_not_today", "until": "told"})).await;
    assert_eq!(until(&mut a, quiet).await.pop().expect("told")["not"], "told");
    drop(child);
    let (_child, url) = ide(home.path(), folder.path(), &gateway.uri());
    let mut c = page(&url).await;
    assert_eq!(until(&mut c, state).await.pop().expect("state")["scenes"], json!({"not": "told"}));
    say(&mut c, json!({"type": "scene_not_today", "until": "now"})).await;
    until(&mut c, quiet).await;
    say(&mut c, ask("2027-03-21")).await;
    assert_eq!(until(&mut c, scene).await.pop().expect("a scene")["id"], "nowruz");

    // Where the page is and what it speaks was used and is nowhere now: in no file of the home, the log among them.
    // (The driver has answered every ask, so whatever it would write of one is written.)
    assert_eq!(std::fs::read_to_string(home.path().join("data/scenes.json")).expect("kept").trim(), "{}");
    let mut folders = vec![home.path().to_path_buf()];
    let mut files = 0;
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).expect("a folder").flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if let Ok(bytes) = std::fs::read(&path) {
                let text = String::from_utf8_lossy(&bytes);
                files += 1;
                assert!(!text.contains("Asia/Tehran") && !text.contains("fa-IR"), "{} keeps it", path.display());
            }
        }
    }
    assert!(files >= 3, "the home was looked through: {files} files");
}
