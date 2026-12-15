//! A disk that takes its time, against the program as people run it: the driver answers a face meanwhile. The
//! workbench's look kept and the schedules listed are read and written off the driver's loop, so a turn, a Stop or
//! any other message is never held by them; the look kept last is the one on disk once the IDE ends.
//!
//! The slow disk is a named pipe where the file is written or read: the write (or read) waits until the test opens
//! its other end.

#![cfg(unix)]

use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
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

/// A home whose settings keep Arena's tools and the chat's sync out of it, and a folder it trusts (by its real path).
fn home_and_folder() -> (tempfile::TempDir, tempfile::TempDir, PathBuf) {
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
    (home, folder, root)
}

/// The IDE started on a folder, and a page connected to it.
async fn ide(home: &Path, folder: &Path) -> (Kill, Page) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    // No gateway answers (nothing listens there): none is asked for here.
    let mut child = c
        .args(["ide", "--no-open", "-C"])
        .arg(folder)
        .env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", "http://127.0.0.1:9")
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

/// Where the IDE keeps a folder's look (`ide_view_state::file_of`: FNV-1a of the folder's path).
fn look_file(data: &Path, root: &Path) -> PathBuf {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in root.to_string_lossy().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    data.join("ide").join(format!("{h:016x}.json"))
}

fn pipe_at(at: &Path) {
    std::fs::create_dir_all(at.parent().expect("dir")).expect("dir");
    let made = Command::new("mkfifo").arg(at).status().expect("mkfifo runs");
    assert!(made.success(), "a pipe at {}", at.display());
}

#[tokio::test]
async fn the_driver_answers_while_the_look_is_written_and_the_schedules_read_from_a_slow_disk() {
    let (home, folder, root) = home_and_folder();
    let (child, mut page) = ide(home.path(), folder.path()).await;
    until(&mut page, |v| v["type"] == "state").await;
    let look = look_file(&home.path().join("data"), &root);
    // The look's write goes to this process's own temporary file, then is renamed over the look's.
    let slow_look = look.with_extension(format!("json.{}.tmp", child.0.id()));
    pipe_at(&slow_look);
    let slow_list = home.path().join("config").join("schedules.json");
    pipe_at(&slow_list);

    say(&mut page, json!({"type": "keep_view_state", "state": {"draft": "b"}})).await;
    say(&mut page, json!({"type": "automation", "key": 1})).await;
    say(&mut page, json!({"type": "keep_view_state", "state": {"draft": "c"}})).await;
    // Held by neither: another message is answered at once.
    say(&mut page, json!({"type": "job_output", "id": 0})).await;
    until(&mut page, |v| v["type"] == "job_output").await;

    // The disk answers: the list comes, and the look's first write is what was kept then.
    let written = std::thread::spawn(move || {
        let mut text = String::new();
        std::fs::File::open(&slow_look).expect("the write's end").read_to_string(&mut text).expect("read");
        text
    });
    // The list's read is answered (the driver's own read of it, at its start, was long before the pipe was made).
    std::fs::OpenOptions::new().write(true).open(&slow_list).expect("the read's end").write_all(b"[]").expect("w");
    std::fs::remove_file(&slow_list).expect("the pipe gone");
    let listed = until(&mut page, |v| v["type"] == "automation").await;
    assert_eq!((&listed["key"], &listed["schedules"]), (&json!(1), &json!([])));
    // The first write is of the look kept then: the first, or the second when it was kept before that write began.
    let first: Value = serde_json::from_str(&written.join().expect("read")).expect("a look");
    assert!(first["shared"]["draft"] == "b" || first["shared"]["draft"] == "c", "{first}");
    // One more look kept: a file of its own takes the place of the pipe, whichever look the pipe was renamed with.
    say(&mut page, json!({"type": "keep_view_state", "state": {"draft": "d"}})).await;
    // The IDE ends: the look kept last is on disk before it says bye, and before its stream ends (it ends with the
    // process, `bye` sent or not).
    say(&mut page, json!({"type": "quit"})).await;
    while let Some(Ok(_)) = tokio::time::timeout(Duration::from_secs(20), page.next()).await.expect("ends in time") {}
    assert!(std::fs::metadata(&look).expect("kept").is_file(), "a file where the look is kept, not the pipe");
    let last: Value = serde_json::from_slice(&std::fs::read(&look).expect("kept")).expect("a look");
    assert_eq!(last["shared"]["draft"], "d");
}
