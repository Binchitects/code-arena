//! `/resolve`: a merge's conflict given to the agent, in a terminal and through the IDE's driver. The model edits the
//! file and then tries to stage and commit; nothing is, and the person is told what the file is now.

use std::io::{BufRead, Read};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

/// Reads the file, writes it resolved, stages and commits it, then says so: one step a request.
struct Model(Arc<Mutex<Vec<Value>>>);

impl Respond for Model {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
        let messages = body["messages"].as_array().cloned().unwrap_or_default();
        let done = messages.iter().filter(|m| m["role"] == "tool").count();
        self.0.lock().expect("seen").push(body);
        let call = |name: &str, args: Value| {
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": format!("c{done}"),
                "function": {"name": name, "arguments": args.to_string()}}]}, "finish_reason": "tool_calls"}]})
        };
        let event = match done {
            0 => call("read_file", json!({"path": "a.txt"})),
            1 => call("write_file", json!({"path": "a.txt", "content": "ours and theirs\n"})),
            2 => call("run_shell", json!({"command": "git add a.txt && git commit -m merged"})),
            _ => json!({"choices": [{"delta": {"content": "Both-are-kept."}, "finish_reason": "stop"}]}),
        };
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

async fn model() -> (MockServer, Arc<Mutex<Vec<Value>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = MockServer::start().await;
    Mock::given(path("/v1/chat/completions")).respond_with(Model(seen.clone())).mount(&server).await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "qwen"}]})))
        .mount(&server)
        .await;
    (server, seen)
}

fn git(dir: &Path, args: &[&str]) -> (bool, String) {
    let o = Command::new("git").args(args).current_dir(dir).output().expect("git");
    (o.status.success(), String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// A repository with a merge in conflict over `a.txt`.
fn conflicted() -> tempfile::TempDir {
    let d = tempfile::tempdir().expect("folder");
    let p = d.path();
    let commit = |text: &str| {
        std::fs::write(p.join("a.txt"), text).expect("write");
        assert!(git(p, &["add", "."]).0 && git(p, &["commit", "-qm", text.trim()]).0);
    };
    assert!(git(p, &["init", "-q", "-b", "main"]).0);
    assert!(git(p, &["config", "user.email", "t@example.com"]).0 && git(p, &["config", "user.name", "T"]).0);
    // Git for Windows would check the files out with its own line ends, which an edit then keeps.
    assert!(git(p, &["config", "core.autocrlf", "false"]).0);
    commit("base\n");
    assert!(git(p, &["checkout", "-qb", "feature"]).0);
    commit("theirs\n");
    assert!(git(p, &["checkout", "-q", "main"]).0);
    commit("ours\n");
    assert!(!git(p, &["merge", "-q", "feature"]).0, "in conflict");
    d
}

/// A home whose sessions ask about nothing, and commit what a turn changed.
fn home() -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("home");
    let config = home.path().join("config");
    std::fs::create_dir_all(&config).expect("config");
    let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
        "tools.sandbox": "off", "memory.autoCapture": false, "agent.mode": "yolo", "git.autoCommit": true});
    std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
    std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
    home
}

fn env(home: &Path, gateway: &MockServer) -> Vec<(String, String)> {
    [
        ("CODE_ARENA_HOME", home.display().to_string()),
        ("NO_COLOR", "1".into()),
        ("NO_PROXY", "127.0.0.1,localhost".into()),
        ("ARENA_URL", "http://127.0.0.1:9".into()),
        ("ARENA_API_KEY", "sk-test-only".into()),
        ("ARENA_PROJECT", "p-test".into()),
        ("ARENA_GATEWAY_URL", gateway.uri()),
        ("ARENA_MODEL", "qwen".into()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

/// What the model was asked, that its commit was refused, and that the merge is as it was but for the file.
fn held(folder: &Path, seen: &Arc<Mutex<Vec<Value>>>, asked: usize) {
    let seen = seen.lock().expect("seen");
    let first = seen[0].to_string();
    assert!(first.contains("Resolve the conflicts of the merge in these files"), "{first}");
    assert!(first.contains("a.txt") && first.contains("conflicts at line 1"), "{first}");
    let last = seen.last().expect("asked").to_string();
    assert!(last.contains("the person stages and finishes what is in conflict"), "{last}");
    assert_eq!(seen.len(), asked, "and nothing more was asked of it for a commit");
    assert_eq!(std::fs::read_to_string(folder.join("a.txt")).expect("read"), "ours and theirs\n");
    assert_eq!(git(folder, &["log", "--format=%s", "-1"]).1, "ours");
    assert!(!git(folder, &["ls-files", "-u"]).1.is_empty(), "still to be staged");
}

#[tokio::test(flavor = "multi_thread")]
async fn in_the_terminal_the_agent_edits_and_the_person_finishes() {
    let ((gateway, seen), home, folder) = (model().await, home(), conflicted());
    let args: Vec<String> = vec!["chat".into(), "/resolve".into(), "-C".into(), folder.path().display().to_string()];
    let program = Path::new(env!("CARGO_BIN_EXE_code-arena"));
    let others = &["ARENA_MCP_URL", "CODE_ARENA_MODE"];
    let env = env(home.path(), &gateway);
    let mut pty = ca_pty::Pty::spawn_without(program, &args, folder.path(), &env, others, 160, 40).expect("pty");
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
    let (mut shown, deadline) = (String::new(), Instant::now() + Duration::from_secs(90));
    while !shown.contains("git merge --abort") {
        assert!(Instant::now() < deadline, "{shown}");
        if let Ok(part) = rx.recv_timeout(Duration::from_millis(100)) {
            shown.push_str(&part);
        }
    }
    pty.stop();
    assert!(shown.contains("No conflict is marked any more in a.txt"), "{shown}");
    held(folder.path(), &seen, 4);
}

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn in_the_ide_the_line_a_button_sends_does_the_same() {
    let ((gateway, seen), home, folder) = (model().await, home(), conflicted());
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env_remove("ARENA_MCP_URL").env_remove("CODE_ARENA_MODE").envs(env(home.path(), &gateway));
    let mut child = c
        .args(["ide", "--no-open", "-C"])
        .arg(folder.path())
        .stderr(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("runs");
    let stderr = child.stderr.take().expect("stderr");
    let _child = Kill(child);
    let url = std::io::BufReader::new(stderr)
        .lines()
        .map_while(Result::ok)
        .find_map(|l| l.split("The IDE: ").nth(1).map(str::to_string))
        .expect("the address");
    let (base, key) = url.split_once("/?k=").expect("key in it");
    let mut r = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
        format!("ws://{}/ws", base.trim_start_matches("http://")).as_str(),
    )
    .expect("request");
    r.headers_mut().insert("cookie", format!("code_arena={key}").parse().expect("h"));
    r.headers_mut().insert("origin", base.parse().expect("h"));
    let (mut page, _) = tokio_tungstenite::connect_async(r).await.expect("the page connects");
    let mut told = Vec::new();
    for (sent, wanted) in [
        (json!({"type": "send", "text": "/resolve no-such-folder"}), "Nothing is in conflict here."),
        (json!({"type": "send", "text": "/resolve a.txt"}), "git merge --abort"),
        // Asked again, the turn begins with the same words, and is held as the first was.
        (json!({"type": "again", "q": 1}), "git merge --abort"),
    ] {
        page.send(Message::text(sent.to_string())).await.expect("send");
        loop {
            let m = tokio::time::timeout(Duration::from_secs(60), page.next()).await;
            let Message::Text(t) = m.expect("in time").expect("open").expect("ok") else { continue };
            let v: Value = serde_json::from_str(t.as_str()).expect("json");
            told.push(v.clone());
            if v["type"] == "notice" && v["text"].as_str().is_some_and(|t| t.contains(wanted)) {
                break;
            }
        }
    }
    let shown = told.iter().find(|m| m["type"] == "user").expect("the question is shown");
    assert_eq!(shown["text"], "/resolve a.txt", "as it was typed");
    held(folder.path(), &seen, 8);
}
