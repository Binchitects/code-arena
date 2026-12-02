//! `code-arena ide --stdio`, the driver of a window on another computer, against the program as an SSH host runs
//! it: started through the fake ssh (`scripts/ui/fake-ssh`, the host being this machine), it says its hello first,
//! refuses a window of another version with words that name both, runs the session with the window's lines as its
//! messages, and writes nothing to its standard output that is not one of them.
#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

struct Kill(Child);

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
    std::fs::create_dir(root.join("src")).expect("src");
    let data = home.path().join("data");
    std::fs::create_dir_all(&data).expect("data");
    let trust = json!({"folders": {root.display().to_string(): true}}).to_string();
    std::fs::write(data.join("trust.json"), trust).expect("trust");
    (home, folder)
}

/// A gateway whose one model answers "Done.".
async fn gateway() -> MockServer {
    let gw = MockServer::start().await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "qwen"}]})))
        .mount(&gw)
        .await;
    let answer = format!("data: {}\n\ndata: [DONE]\n\n", json!({"choices": [{"delta": {"content": "Done."}}]}));
    Mock::given(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200).insert_header("content-type", "text/event-stream").set_body_string(answer),
        )
        .mount(&gw)
        .await;
    gw
}

/// A word in single quotes for the host's shell.
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The driver on "the host", reached as the window reaches it: ssh (the fake one), then its command line.
struct Host {
    _child: Kill,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
    said: std::sync::Arc<std::sync::Mutex<String>>,
}

fn start(home: &Path, folder: &Path, gateway: &str, more: &[&str]) -> Host {
    let ssh_home = home.join("ssh-home");
    std::fs::create_dir_all(&ssh_home).expect("ssh home");
    let mut line =
        format!("{} ide --stdio -C {}", quote(env!("CARGO_BIN_EXE_code-arena")), quote(&folder.display().to_string()));
    for m in more {
        line.push(' ');
        line.push_str(m);
    }
    let shim = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/ui/fake-ssh");
    let mut c = Command::new(shim);
    c.args(["-T", "-o", "BatchMode=yes", "--", "dev@box"]).arg(line);
    c.env("FAKE_SSH_HOME", &ssh_home).env("CODE_ARENA_HOME", home).env("NO_COLOR", "1");
    c.env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE", "ARENA_URL", "ARENA_API_KEY", "ARENA_GATEWAY_URL"] {
        c.env_remove(v);
    }
    c.env("ARENA_MODEL", "qwen");
    // No gateway: a host with no Code Arena login of its own.
    if !gateway.is_empty() {
        c.env("ARENA_URL", "https://arena.example")
            .env("ARENA_API_KEY", "sk-test-only")
            .env("ARENA_GATEWAY_URL", gateway);
    }
    let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("runs");
    let stdin = child.stdin.take().expect("stdin");
    let stdout: ChildStdout = child.stdout.take().expect("stdout");
    let stderr = child.stderr.take().expect("stderr");
    let (tx, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for l in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(l).is_err() {
                break;
            }
        }
    });
    let said = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let keep = said.clone();
    std::thread::spawn(move || {
        for l in BufReader::new(stderr).lines().map_while(Result::ok) {
            if let Ok(mut s) = keep.lock() {
                s.push_str(&l);
                s.push('\n');
            }
        }
    });
    Host { _child: Kill(child), stdin, lines, said }
}

impl Host {
    fn say(&mut self, v: Value) {
        writeln!(self.stdin, "{v}").expect("write");
        self.stdin.flush().expect("flush");
    }

    /// The next line of the protocol; every line is a message, nothing else.
    fn next(&self) -> Option<Value> {
        let line = self.lines.recv_timeout(Duration::from_secs(60)).ok()?;
        let v: Value = serde_json::from_str(&line).unwrap_or_else(|_| panic!("not a message on stdout: {line:?}"));
        assert!(v["type"].is_string(), "a message has a type: {line}");
        Some(v)
    }

    fn until(&self, is: impl Fn(&Value) -> bool) -> Value {
        loop {
            let v = self.next().unwrap_or_else(|| panic!("the host ended; it said: {}", self.said()));
            if is(&v) {
                return v;
            }
        }
    }

    fn said(&self) -> String {
        self.said.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

fn hello(version: &str) -> Value {
    json!({"type": "remote_hello", "protocol": 1, "version": version})
}

#[tokio::test(flavor = "multi_thread")]
async fn the_host_says_hello_first_then_runs_the_session_over_its_input_and_output_alone() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    let mut host = start(home.path(), folder.path(), &gw.uri(), &[]);
    let theirs = host.next().expect("the host's hello");
    assert_eq!(theirs["type"], "remote_hello");
    assert_eq!(theirs["protocol"], 1);
    assert_eq!(theirs["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(theirs["home"], home.path().join("ssh-home").display().to_string());
    host.say(hello(env!("CARGO_PKG_VERSION")));
    host.say(json!({"type": "hello"}));
    let state = host.until(|v| v["type"] == "state");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    assert_eq!(state["folder"], root.display().to_string());
    let session = state["session"].as_str().expect("a session").to_string();
    // The folder's files are listed as the in-process window has them.
    host.say(json!({"type": "folders", "path": root.display().to_string(), "files": false, "key": "k"}));
    let listed = host.until(|v| v["type"] == "folders");
    assert_eq!(listed["entries"], json!([{"name": "src", "dir": true}]));
    host.say(json!({"type": "send", "text": "hello there"}));
    host.until(|v| v["type"] == "turn_end");
    host.say(json!({"type": "quit"}));
    host.until(|v| v["type"] == "bye");
    // Nothing follows `bye`: the output ends with the process.
    if let Some(v) = host.next() {
        panic!("after bye: {v}");
    }
    assert!(!host.said().contains("sk-test-only"), "{}", host.said());

    // Connected again, the session is taken up where it was (the window names it).
    let mut again = start(home.path(), folder.path(), &gw.uri(), &["--resume", &session]);
    again.next().expect("hello");
    again.say(hello(env!("CARGO_PKG_VERSION")));
    again.say(json!({"type": "hello"}));
    let state = again.until(|v| v["type"] == "state");
    assert_eq!(state["session"], session.as_str());
    assert!(state["messages"].to_string().contains("hello there"), "the thread is there: {}", state["messages"]);
    again.say(json!({"type": "quit"}));
    again.until(|v| v["type"] == "bye");

    // One the host never kept (the link dropped before anything was said in it) is begun anew.
    let mut fresh = start(home.path(), folder.path(), &gw.uri(), &["--resume", "never-kept"]);
    fresh.next().expect("hello");
    fresh.say(hello(env!("CARGO_PKG_VERSION")));
    fresh.say(json!({"type": "hello"}));
    let state = fresh.until(|v| v["type"] == "state");
    assert_ne!(state["session"], "never-kept");
    assert_ne!(state["session"], session.as_str());
    fresh.say(json!({"type": "quit"}));
    fresh.until(|v| v["type"] == "bye");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_window_of_another_version_is_refused_with_words_that_name_both() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    let mut host = start(home.path(), folder.path(), &gw.uri(), &[]);
    host.next().expect("the host's hello");
    host.say(hello("0.0.1"));
    let refused = host.until(|v| v["type"] == "remote_refused");
    let e = refused["error"].as_str().expect("why");
    assert_eq!(
        e,
        format!(
            "The window runs Code Arena 0.0.1 (protocol 1) and the host Code Arena {} (protocol 1): they do not work \
             together. Both must be the same version.",
            env!("CARGO_PKG_VERSION")
        )
    );
    assert!(host.next().is_none(), "nothing after the refusal");
    let mut child = host._child;
    let status = child.0.wait().expect("ended");
    assert_eq!(status.code(), Some(2));
    assert!(host.said.lock().expect("said").contains("they do not work together"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_folder_picker_lists_the_host_s_folders_with_no_session() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let mut host = start(home.path(), folder.path(), &gw.uri(), &["--folders"]);
    host.next().expect("the host's hello");
    host.say(hello(env!("CARGO_PKG_VERSION")));
    host.say(json!({"type": "folders", "path": root.display().to_string(), "files": false, "key": "remote"}));
    let listed = host.until(|v| v["type"] == "folders");
    assert_eq!(listed["key"], "remote");
    assert_eq!(listed["entries"], json!([{"name": "src", "dir": true}]));
    host.say(json!({"type": "quit"}));
    assert!(host.next().is_none(), "it ends with the window");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_with_no_login_runs_on_the_key_the_window_forwarded_and_on_its_own_without_one() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    // No login on the host, and no key sent: the session is there all the same (it says it has no Arena).
    let mut host = start(home.path(), folder.path(), "", &[]);
    host.next().expect("the host's hello");
    host.say(hello(env!("CARGO_PKG_VERSION")));
    host.say(json!({"type": "hello"}));
    host.until(|v| v["type"] == "state");
    host.say(json!({"type": "quit"}));
    host.until(|v| v["type"] == "bye");
    assert!(gw.received_requests().await.unwrap_or_default().is_empty(), "nothing reached the gateway");

    // The key forwarded in the hello is the one the gateway is asked with, and it is said nowhere.
    let key = "sk-forwarded-test-only";
    let mut host = start(home.path(), folder.path(), "", &[]);
    host.next().expect("the host's hello");
    let mut ours = hello(env!("CARGO_PKG_VERSION"));
    ours["arena"] = json!({"url": "https://arena.example", "key": key, "gateway": gw.uri()});
    host.say(ours);
    host.say(json!({"type": "hello"}));
    host.until(|v| v["type"] == "state");
    host.say(json!({"type": "send", "text": "hello there"}));
    host.until(|v| v["type"] == "turn_end");
    host.say(json!({"type": "quit"}));
    host.until(|v| v["type"] == "bye");
    let asked = gw.received_requests().await.unwrap_or_default();
    let with_key = asked
        .iter()
        .filter(|r| r.url.path() == "/v1/chat/completions")
        .any(|r| r.headers.get("authorization").and_then(|v| v.to_str().ok()) == Some(&format!("Bearer {key}")));
    assert!(with_key, "the turn was asked with the forwarded key");
    assert!(!host.said().contains(key), "the key is in nothing the host said");
    let credentials = std::fs::read_to_string(home.path().join("config/credentials.json")).unwrap_or_default();
    assert!(!credentials.contains(key), "the key was not kept on the host");
    let logs = home.path().join("data/logs");
    for f in std::fs::read_dir(&logs).into_iter().flatten().flatten() {
        let text = std::fs::read_to_string(f.path()).unwrap_or_default();
        assert!(!text.contains(key), "the key is in the host's log {}", f.path().display());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_driver_left_running_by_a_link_that_dropped_unheard_is_stopped_before_its_session_is_taken_up() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    // The first link: the host never hears it drop (its input stays open, nothing more comes).
    let mut first = start(home.path(), folder.path(), &gw.uri(), &["--mode", "plan"]);
    first.next().expect("hello");
    first.say(hello(env!("CARGO_PKG_VERSION")));
    first.say(json!({"type": "hello"}));
    let state = first.until(|v| v["type"] == "state");
    assert_eq!(state["mode"], "plan", "the mode the window was opened with");
    let session = state["session"].as_str().expect("a session").to_string();
    first.say(json!({"type": "send", "text": "hello there"}));
    first.until(|v| v["type"] == "turn_end");
    // The window connects again and takes the session up, in the mode it last showed: the first driver is asked
    // to stop, and ends, before the second runs the session.
    let mut again = start(home.path(), folder.path(), &gw.uri(), &["--resume", &session, "--mode", "auto-edit"]);
    again.next().expect("hello");
    again.say(hello(env!("CARGO_PKG_VERSION")));
    again.say(json!({"type": "hello"}));
    let state = again.until(|v| v["type"] == "state");
    assert_eq!(state["session"], session.as_str());
    assert_eq!(state["mode"], "auto-edit");
    // The first has ended (its output closed, not merely quiet): one driver runs the session.
    loop {
        match first.lines.recv_timeout(Duration::from_secs(30)) {
            Ok(_) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("the first driver still runs; it said: {}", first.said()),
        }
    }
    assert!(state["messages"].to_string().contains("hello there"), "the thread is there: {}", state["messages"]);
    again.say(json!({"type": "quit"}));
    again.until(|v| v["type"] == "bye");
}
