//! The language servers as a face is told them, against the program as people run it: the person's own server
//! listed, started, its messages relayed both ways with the folder's paths as the server's, and every server
//! stopped when the folder's trust is taken back.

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

/// The IDE started on a folder, and a page connected to it.
async fn ide(home: &Path, folder: &Path, gateway: &str) -> (Kill, Page) {
    ide_by(Command::new(env!("CARGO_BIN_EXE_code-arena")), home, folder, gateway).await
}

/// The IDE started by `c`, which is the program, with an environment of its own where a test needs one.
async fn ide_by(mut c: Command, home: &Path, folder: &Path, gateway: &str) -> (Kill, Page) {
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

/// The next message that is the one waited for; the others are passed over.
async fn until(page: &mut Page, is: impl Fn(&Value) -> bool) -> Value {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(20), page.next())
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
async fn a_persons_own_server_is_listed_started_relayed_and_stopped_with_the_trust() {
    let gateway = wiremock::MockServer::start().await;
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    // `cat` says back what it is sent: what reached it is what comes back.
    let settings = json!({
        "mcp.arenaTools": false,
        "mcp.coreIntelTools": false,
        "arena.syncChats": false,
        "tools.sandbox": "off",
        "languageServers": {"echo": {"command": ["cat"], "languages": ["plaintext"], "settings": {"echo": {"a": 1}}}},
    });
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let data = home.path().join("data");
    std::fs::create_dir_all(&data).expect("data");
    let trust = json!({"folders": {root.display().to_string(): true}}).to_string();
    std::fs::write(data.join("trust.json"), trust).expect("trust");
    let (_child, mut page) = ide(home.path(), &root, &gateway.uri()).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;

    say(page, json!({"type": "lsp_servers"})).await;
    let l = until(page, |v| v["type"] == "lsp_servers").await;
    assert_eq!(l["trusted"], true);
    let echo = &l["items"][0];
    assert_eq!(
        (echo["id"].as_str(), echo["found"].as_bool(), echo["state"].as_str()),
        (Some("echo"), Some(true), Some("stopped")),
        "{l}"
    );
    assert_eq!(echo["settings"], json!({"echo": {"a": 1}}));
    assert!(l["items"].as_array().expect("items").iter().any(|i| i["id"] == "rust-analyzer"));

    say(page, json!({"type": "lsp_start", "server": "echo", "client": "w"})).await;
    let s = until(page, |v| v["type"] == "lsp_state").await;
    assert_eq!(
        (s["state"].as_str(), s["server"].as_str(), s["client"].as_str()),
        (Some("running"), Some("echo"), Some("w")),
        "{s}"
    );
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}});
    say(page, json!({"type": "lsp_send", "server": "echo", "client": "w", "msg": init})).await;
    let open = json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {"uri": "file:///notes.txt"}}});
    say(page, json!({"type": "lsp_send", "server": "echo", "client": "w", "msg": open})).await;
    let back = until(page, |v| v["type"] == "lsp_msg" && v["msg"]["method"] == "initialize").await;
    assert_eq!(back["msg"]["params"]["rootPath"], root.display().to_string());
    assert_eq!(back["msg"]["params"]["rootUri"], "file:///");
    let back = until(page, |v| v["type"] == "lsp_msg" && v["msg"]["method"] == "textDocument/didOpen").await;
    assert_eq!(back["msg"]["params"]["textDocument"]["uri"], "file:///notes.txt");

    // The trust taken back: it stops, its window told, and it is not started again.
    say(page, json!({"type": "trust_set", "trusted": false})).await;
    let ended = until(page, |v| v["type"] == "lsp_msg" && v["msg"]["method"] == "codeArena/ended").await;
    assert!(ended["msg"]["params"]["reason"].as_str().expect("why").contains("no longer trusted"), "{ended}");
    assert_eq!(ended["msg"]["params"]["stopped"], true);
    say(page, json!({"type": "lsp_start", "server": "echo", "client": "w"})).await;
    let s = until(page, |v| v["type"] == "lsp_state" && v["kind"].is_string()).await;
    assert_eq!((s["kind"].as_str(), s["state"].as_str()), (Some("not_trusted"), Some("restricted")), "{s}");
    say(page, json!({"type": "lsp_log", "server": "echo"})).await;
    let log = until(page, |v| v["type"] == "lsp_log").await;
    assert_eq!((log["server"].as_str(), log["running"].as_bool()), (Some("echo"), Some(false)), "{log}");

    // Answered in the thread, it is said there, and every face hears it.
    say(page, json!({"type": "send", "text": "/trust yes"})).await;
    let said = until(page, |v| v["type"] == "notice" && v["text"].as_str().is_some_and(|t| t.contains("trust"))).await;
    assert!(said["text"].as_str().is_some_and(|t| t.contains("is trusted.")), "{said}");
    assert_eq!(until(page, |v| v["type"] == "trust").await["trusted"], true);
}

/// A language server of a shell's: it answers initialize, and each question about references with one place, twice.
const SERVER: &str = r#"
send() { printf 'Content-Length: %s\r\n\r\n%s' "${#1}" "$1"; }
while IFS= read -r line; do
  line=$(printf '%s' "$line" | tr -d '\r')
  case "$line" in
    [Cc]ontent-Length:*) n=${line#*:} ;;
    "")
      body=$(dd bs=1 count="$n" 2>/dev/null)
      case "$body" in
        *'"initialize"'*) send '{"jsonrpc":"2.0","id":1,"result":{"capabilities":{}}}' ;;
        *'"textDocument/references"'*)
          id=$(printf '%s' "$body" | sed 's/.*"id":"\([^"]*\)".*/\1/')
          uri=$(printf '%s' "$body" | sed 's/.*"uri":"\([^"]*\)".*/\1/')
          answer='{"jsonrpc":"2.0","id":"'"$id"'","result":[{"uri":"'"$uri"'","range":{"start":{"line":1,"character":12},"end":{"line":1,"character":14}}}]}'
          send "$answer"
          send "$answer"
          send '{"jsonrpc":"2.0","method":"window/logMessage","params":{"type":4,"message":"answered"}}' ;;
        *'"shutdown"'*) send '{"jsonrpc":"2.0","id":"codeArena/shutdown","result":null}' ;;
        *'"exit"'*) exit 0 ;;
      esac ;;
  esac
done
"#;

/// Asks the servers for references once, then ends; keeps what it was sent.
struct Asks(std::sync::Arc<std::sync::Mutex<Vec<Value>>>);

impl wiremock::Respond for Asks {
    fn respond(&self, r: &wiremock::Request) -> wiremock::ResponseTemplate {
        let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
        let asked = body["messages"].as_array().is_some_and(|m| m.iter().any(|m| m["role"] == "tool"));
        self.0.lock().expect("seen").push(body);
        let args = json!({"action": "references", "symbol": "go", "path": "a.rs", "line": 1}).to_string();
        let event = if asked {
            json!({"choices": [{"delta": {"content": "Found."}, "finish_reason": "stop"}]})
        } else {
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c1", "function":
                {"name": "code_nav", "arguments": args}}]}, "finish_reason": "tool_calls"}]})
        };
        wiremock::ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

#[tokio::test]
async fn the_agent_asks_the_windows_server_and_the_window_never_sees_its_question_or_the_answer() {
    let gateway = wiremock::MockServer::start().await;
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(Asks(seen.clone()))
        .mount(&gateway)
        .await;
    let home = tempfile::tempdir().expect("home");
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    std::fs::write(root.join("a.rs"), "fn go() {}\nfn main() { go() }\n").expect("write");
    let script = home.path().join("server.sh");
    std::fs::write(&script, SERVER).expect("script");
    let settings = json!({
        "mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false, "tools.sandbox": "off",
        "memory.autoCapture": false,
        "languageServers": {"fake": {"command": ["sh", script.display().to_string()], "languages": ["rust"]}},
    });
    std::fs::create_dir_all(home.path().join("config")).expect("config");
    std::fs::write(home.path().join("config/settings.json"), settings.to_string()).expect("settings");
    std::fs::write(home.path().join("config/credentials.json"), "{}").expect("credentials");
    std::fs::create_dir_all(home.path().join("data")).expect("data");
    let trust = json!({"folders": {root.display().to_string(): true}}).to_string();
    std::fs::write(home.path().join("data/trust.json"), trust).expect("trust");
    let (_child, mut page) = ide(home.path(), &root, &gateway.uri()).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;
    say(page, json!({"type": "lsp_start", "server": "fake", "client": "w"})).await;
    let s = until(page, |v| v["type"] == "lsp_state").await;
    assert_eq!(s["state"], "running", "{s}");
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}});
    say(page, json!({"type": "lsp_send", "server": "fake", "client": "w", "msg": init})).await;
    until(page, |v| v["type"] == "lsp_msg" && v["msg"]["id"] == 1).await;

    // An id of the driver's own is refused to the window.
    let theirs =
        json!({"jsonrpc": "2.0", "id": "codeArena/agent/1", "method": "textDocument/references", "params": {}});
    say(page, json!({"type": "lsp_send", "server": "fake", "client": "w", "msg": theirs})).await;
    let no = until(page, |v| v["type"] == "lsp_msg" && v["msg"]["id"] == "codeArena/agent/1").await;
    assert_eq!(no["msg"]["error"]["code"], -32600, "{no}");

    say(page, json!({"type": "send", "text": "who calls go?"})).await;
    // All the server says comes in order: what it logs after its two answers is what the window gets of it.
    let first = until(page, |v| v["type"] == "lsp_msg").await;
    assert_eq!(first["msg"]["method"], "window/logMessage", "{first}");
    until(page, |v| v["type"] == "turn_end").await;
    let seen = seen.lock().expect("seen");
    let before = seen[0]["tools"].as_array().expect("tools");
    assert!(before.iter().all(|t| t["function"]["name"] != "code_nav"), "listed, not sent whole");
    let answer = seen.iter().flat_map(|b| b["messages"].as_array().cloned().unwrap_or_default());
    let answer = answer.filter(|m| m["role"] == "tool").map(|m| m["content"].to_string()).next().expect("a result");
    assert!(
        answer.contains("fake on go (a.rs:1): 1 reference.") && answer.contains("2:13 fn main() { go() }"),
        "{answer}"
    );
}

/// Bubblewrap could not cover a socket that went just then: the server never ran, and its window starts it again, as
/// after a crash. A stand-in for bubblewrap says so once, and runs what it is given from then on.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_server_whose_sandbox_could_not_be_made_is_started_again() {
    let gateway = wiremock::MockServer::start().await;
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let settings = json!({
        "mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
        "languageServers": {"echo": {"command": ["cat"], "languages": ["plaintext"]}},
    });
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let data = home.path().join("data");
    std::fs::create_dir_all(&data).expect("data");
    let trust = json!({"folders": {root.display().to_string(): true}}).to_string();
    std::fs::write(data.join("trust.json"), trust).expect("trust");
    let gone = root.join("app.sock");
    let _listen = std::os::unix::net::UnixListener::bind(&gone).expect("bound");
    let script = r#"#!/bin/sh
case "$*" in *"--ro-bind /dev/null GONE "*)
  if [ -e GONE ]; then rm GONE; echo "bwrap: Can't create file at GONE: Read-only file system" >&2; exit 1; fi ;;
esac
while [ "$1" != -- ]; do shift; done
shift
exec "$@"
"#;
    let script = script.replace("GONE", &gone.display().to_string());
    let bin = tempfile::tempdir().expect("bin");
    let bwrap = bin.path().join("bwrap");
    let wrote =
        Command::new("sh").args(["-c", r#"printf %s "$1" > "$0" && chmod 755 "$0""#]).arg(&bwrap).arg(script).status();
    assert!(wrote.expect("sh").success());
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("PATH", format!("{}:/usr/local/bin:/usr/bin:/bin", bin.path().display()));
    let (_child, mut page) = ide_by(c, home.path(), &root, &gateway.uri()).await;
    let page = &mut page;
    until(page, |v| v["type"] == "state").await;
    say(page, json!({"type": "lsp_start", "server": "echo", "client": "w"})).await;
    let ended = until(page, |v| v["type"] == "lsp_msg" && v["msg"]["method"] == "codeArena/ended").await;
    assert_eq!(ended["msg"]["params"]["restart"], true, "{ended}");
    assert!(!gone.exists(), "{ended}");
    say(page, json!({"type": "lsp_start", "server": "echo", "client": "w"})).await;
    let open = json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {"uri": "file:///notes.txt"}}});
    say(page, json!({"type": "lsp_send", "server": "echo", "client": "w", "msg": open})).await;
    until(page, |v| v["type"] == "lsp_msg" && v["msg"]["method"] == "textDocument/didOpen").await;
}
