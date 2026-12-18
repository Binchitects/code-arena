//! The IDE's driver and the chats of the older .NET Code Arena: the offer is in `state` for every face, Not now puts it
//! away for good, and Bring over brings them over and says counts only. The sessions are hand-written, synthetic ones.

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
    // The person's own home is the temporary one too: no real file of whoever runs the tests is looked at.
    let person = home.join("person");
    c.env("HOME", &person).env("USERPROFILE", &person).env_remove("XDG_DATA_HOME");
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

/// A home with old chats where the old program kept them, settings that keep the IDE to itself, and a folder.
fn setting_up() -> (tempfile::TempDir, tempfile::TempDir) {
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let settings = json!({"agent.mode": "ask", "mcp.arenaTools": false, "mcp.coreIntelTools": false,
                          "arena.syncChats": false, "tools.sandbox": "off"});
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
    let sessions = home.path().join("data").join("sessions");
    std::fs::create_dir_all(&sessions).expect("sessions");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join("legacy");
    for f in std::fs::read_dir(fixtures).expect("fixtures").flatten() {
        std::fs::copy(f.path(), sessions.join(f.file_name())).expect("copy");
    }
    (home, tempfile::tempdir().expect("folder"))
}

#[tokio::test]
async fn the_ide_offers_old_chats_in_state_puts_the_offer_away_and_brings_them_over_when_asked() {
    let gateway = wiremock::MockServer::start().await;
    let (home, folder) = setting_up();
    let (child, url) = ide(home.path(), folder.path(), &gateway.uri());
    let mut face = page(&url).await;
    let state = until(&mut face, |v| v["type"] == "state").await;
    assert_eq!(state["legacy_chats"]["count"], 3 + 1, "the chats with a message: {state}");
    let said = state["legacy_chats"]["said"].as_str().expect("said");
    assert!(said.contains("older Code Arena") && !said.contains("synthetic"), "{said}");
    // A face that comes later has it too.
    let mut late = page(&url).await;
    assert_eq!(until(&mut late, |v| v["type"] == "state").await["legacy_chats"]["count"], 4);

    // Asked for: counted again, whether the offer was put away or not.
    say(&mut face, json!({"type": "legacy_scan"})).await;
    assert_eq!(until(&mut face, |v| v["type"] == "legacy_found").await["count"], 4);

    // Not now: put away for good.
    say(&mut face, json!({"type": "legacy_dismiss"})).await;
    assert_eq!(until(&mut face, |v| v["type"] == "legacy_found").await["count"], 0);
    assert!(home.path().join("data").join("legacy-asked").exists());
    drop((face, late, child));
    let (child, url) = ide(home.path(), folder.path(), &gateway.uri());
    let mut next = page(&url).await;
    let state = until(&mut next, |v| v["type"] == "state").await;
    assert!(state.get("legacy_chats").is_none(), "not offered again: {state}");

    // Bring over: the driver's report is counts, and says it once.
    say(&mut next, json!({"type": "legacy_import"})).await;
    let done = until(&mut next, |v| v["type"] == "legacy_done").await;
    assert_eq!(
        (done["imported"].as_u64(), done["messages"].as_u64(), done["dry_run"].as_bool()),
        (Some(4), Some(16), Some(false)),
        "{done}"
    );
    let said = done["said"].as_str().expect("said");
    assert!(said.contains("Brought over 4 chats (16 messages)"), "{said}");
    assert!(!said.contains("synthetic") && !said.contains("/synthetic"), "{said}");
    say(&mut next, json!({"type": "legacy_import"})).await;
    let again = until(&mut next, |v| v["type"] == "legacy_done").await;
    assert_eq!((again["imported"].as_u64(), again["already"].as_u64()), (Some(0), Some(4)), "{again}");
    drop((next, child));
}
