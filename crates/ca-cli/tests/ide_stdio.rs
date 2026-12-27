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

/// A session that goes on when its window's link drops.
#[path = "ide_stdio/hold.rs"]
mod hold;

/// A session that asks through its window's computer.
#[path = "ide_stdio/way.rs"]
mod way;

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
    /// Reads its standard error to the end: joined, all it said is in `said`.
    reads: std::thread::JoinHandle<()>,
}

fn start(home: &Path, folder: &Path, gateway: &str, more: &[&str]) -> Host {
    start_with(home, folder, gateway, more, &[])
}

/// The window's ssh (the fake one) with the driver's command line, to be started.
fn ssh(home: &Path, folder: &Path, gateway: &str, more: &[&str], vars: &[(&str, String)]) -> Command {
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
    // Signed in on the host or with the key the window forwards, a session works in a Farzan project.
    c.env("ARENA_MODEL", "qwen").env("ARENA_PROJECT", "p-test");
    // No gateway: a host with no Code Arena login of its own.
    if !gateway.is_empty() {
        c.env("ARENA_URL", "https://arena.example")
            .env("ARENA_API_KEY", "sk-test-only")
            .env("ARENA_GATEWAY_URL", gateway);
    }
    for (k, v) in vars {
        c.env(k, v);
    }
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    c
}

fn start_with(home: &Path, folder: &Path, gateway: &str, more: &[&str], vars: &[(&str, String)]) -> Host {
    let mut child = ssh(home, folder, gateway, more, vars).spawn().expect("runs");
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
    let reads = std::thread::spawn(move || {
        for l in BufReader::new(stderr).lines().map_while(Result::ok) {
            if let Ok(mut s) = keep.lock() {
                s.push_str(&l);
                s.push('\n');
            }
        }
    });
    Host { _child: Kill(child), stdin, lines, said, reads }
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

/// The driver's protocol (`remote_face::PROTOCOL`).
const PROTOCOL: u64 = 2;

fn hello(version: &str) -> Value {
    json!({"type": "remote_hello", "protocol": PROTOCOL, "version": version})
}

/// What a driver another window's took the session from says to its window: it ends then.
const TAKEN_UP: &str = "Another window took this session up on the host: Reconnect takes it back here.";

/// The rest of what a driver says, to the end of its output (30 s at most between two lines).
fn to_the_end(host: &Host) -> Vec<Value> {
    let mut said = Vec::new();
    loop {
        match host.lines.recv_timeout(Duration::from_secs(30)) {
            Ok(l) => said.push(serde_json::from_str(&l).unwrap_or_else(|_| panic!("not a message: {l:?}"))),
            Err(mpsc::RecvTimeoutError::Disconnected) => return said,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("the driver still runs; it said: {}", host.said()),
        }
    }
}

/// A driver stopped by a take-over told its window so (which waits for the person then), and ended with `bye`.
fn ended_taken_up(host: &Host) {
    let said = to_the_end(host);
    let kinds: Vec<&str> = said.iter().map(|v| v["type"].as_str().unwrap_or("")).collect();
    let refused = said.iter().find(|v| v["type"] == "remote_refused").unwrap_or_else(|| panic!("{kinds:?}"));
    assert_eq!(refused["error"], TAKEN_UP);
    assert_eq!(kinds.last(), Some(&"bye"), "{kinds:?}");
}

/// The driver started, the hellos said and the window's `hello` answered: its state.
fn begun(host: &mut Host) -> Value {
    host.next().expect("the host's hello");
    host.say(hello(env!("CARGO_PKG_VERSION")));
    host.say(json!({"type": "hello"}));
    host.until(|v| v["type"] == "state")
}

#[tokio::test(flavor = "multi_thread")]
async fn the_host_says_hello_first_then_runs_the_session_over_its_input_and_output_alone() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    let mut host = start(home.path(), folder.path(), &gw.uri(), &[]);
    let theirs = host.next().expect("the host's hello");
    assert_eq!(theirs["type"], "remote_hello");
    assert_eq!(theirs["protocol"], PROTOCOL);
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
            "The window runs Code Arena 0.0.1 (protocol {PROTOCOL}) and the host Code Arena {} (protocol {PROTOCOL}): \
             they do not work together. Both must be the same version.",
            env!("CARGO_PKG_VERSION")
        )
    );
    assert!(host.next().is_none(), "nothing after the refusal");
    let mut child = host._child;
    let status = child.0.wait().expect("ended");
    assert_eq!(status.code(), Some(2));
    // Its last words are there to be read once it has ended, but the thread that reads them may not have had its turn.
    host.reads.join().expect("read to the end");
    assert!(host.said.lock().expect("said").contains("they do not work together"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_window_of_this_version_built_before_the_driver_said_alive_is_refused_as_another_build() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    let mut host = start(home.path(), folder.path(), &gw.uri(), &[]);
    host.next().expect("the host's hello");
    host.say(json!({"type": "remote_hello", "protocol": 1, "version": env!("CARGO_PKG_VERSION")}));
    let refused = host.until(|v| v["type"] == "remote_refused");
    let e = refused["error"].as_str().expect("why");
    assert!(e.contains(&format!("(protocol 1) and the host Code Arena {}", env!("CARGO_PKG_VERSION"))), "{e}");
    assert!(e.ends_with("Both must be the same build."), "{e}");
    assert!(host.next().is_none(), "nothing after the refusal");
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
    // The first has ended (its output closed, not merely quiet): one driver runs the session. Its window was told
    // the session was taken up, so it waits for the person rather than taking it back.
    ended_taken_up(&first);
    assert!(state["messages"].to_string().contains("hello there"), "the thread is there: {}", state["messages"]);
    again.say(json!({"type": "quit"}));
    again.until(|v| v["type"] == "bye");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_window_whose_session_another_window_took_up_is_told_so_and_the_folder_s_latest_is_taken_over_too() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    // A window runs the session, and keeps its link.
    let mut first = start(home.path(), folder.path(), &gw.uri(), &[]);
    let session = begun(&mut first)["session"].as_str().expect("a session").to_string();
    first.say(json!({"type": "send", "text": "hello there"}));
    first.until(|v| v["type"] == "turn_end");
    // Another window takes the folder's latest session up (`--continue`): it runs it alone, and the first is told it
    // was taken up (so it does not take it back by itself), then ends.
    let mut second = start(home.path(), folder.path(), &gw.uri(), &["--continue"]);
    let state = begun(&mut second);
    assert_eq!(state["session"], session.as_str());
    assert!(state["messages"].to_string().contains("hello there"), "the thread is there: {}", state["messages"]);
    ended_taken_up(&first);
    // The first window takes it back when the person asks (`--resume`): the second is told in turn.
    let mut back = start(home.path(), folder.path(), &gw.uri(), &["--resume", &session]);
    assert_eq!(begun(&mut back)["session"], session.as_str());
    ended_taken_up(&second);
    back.say(json!({"type": "quit"}));
    back.until(|v| v["type"] == "bye");
}

/// A model that asks to make a file with a command, and says "Done." once it has the command's result.
struct MakesAFile;

impl wiremock::Respond for MakesAFile {
    fn respond(&self, req: &wiremock::Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
        let answered = body["messages"].as_array().and_then(|m| m.last()).is_some_and(|m| m["role"] == "tool");
        let event = if answered {
            json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}]})
        } else {
            let call = json!([{"index": 0, "id": "c1", "function": {"name": "run_shell",
                "arguments": json!({"command": "touch made"}).to_string()}}]);
            json!({"choices": [{"delta": {"tool_calls": call}, "finish_reason": "tool_calls"}]})
        };
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_lost_while_a_command_waits_for_approval_is_taken_up_with_no_turn_running_nothing_approved_and_its_mode()
{
    let (home, folder) = home_and_folder();
    let gw = MockServer::start().await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "qwen"}]})))
        .mount(&gw)
        .await;
    Mock::given(path("/v1/chat/completions")).respond_with(MakesAFile).mount(&gw).await;
    let root = std::fs::canonicalize(folder.path()).expect("real");
    // The window shows the session in `ask`; its command waits for the person when the link drops unheard.
    let mut first = start(home.path(), folder.path(), &gw.uri(), &["--mode", "ask"]);
    let state = begun(&mut first);
    assert_eq!(state["mode"], "ask");
    let session = state["session"].as_str().expect("a session").to_string();
    first.say(json!({"type": "send", "text": "make the file"}));
    let asked = first.until(|v| v["type"] == "ask");
    assert!(asked.to_string().contains("touch made"), "{asked}");
    // Connected again, in the mode the window last showed.
    let mut again = start(home.path(), folder.path(), &gw.uri(), &["--resume", &session, "--mode", "ask"]);
    let state = begun(&mut again);
    ended_taken_up(&first);
    assert_eq!(state["session"], session.as_str());
    assert_eq!(state["mode"], "ask", "the mode is not looser than the one shown");
    assert_eq!(state["running"], false, "no turn runs");
    assert!(state["messages"].to_string().contains("make the file"), "the thread is there: {}", state["messages"]);
    // No question is carried over: none is asked before the state asked for again.
    again.say(json!({"type": "state"}));
    let mut before = Vec::new();
    loop {
        let v = again.next().unwrap_or_else(|| panic!("the host ended; it said: {}", again.said()));
        if v["type"] == "state" {
            break;
        }
        before.push(v);
    }
    assert!(before.iter().all(|v| v["type"] != "ask"), "a question was carried over: {before:?}");
    assert!(!root.join("made").exists(), "the command ran without the person's yes");
    again.say(json!({"type": "quit"}));
    again.until(|v| v["type"] == "bye");
    assert!(!root.join("made").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_out_of_the_key_a_window_forwarded_leaves_the_host_s_own_login() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    let credentials = home.path().join("config/credentials.json");
    let own = json!({"url": "https://own.example", "apiKey": "sk-host-own-test-only", "account": "host person"});
    std::fs::write(&credentials, own.to_string()).expect("credentials");
    let mut host = start(home.path(), folder.path(), "", &[]);
    host.next().expect("the host's hello");
    let mut ours = hello(env!("CARGO_PKG_VERSION"));
    ours["arena"] = json!({"url": "https://arena.example", "key": "sk-forwarded-test-only", "gateway": gw.uri()});
    host.say(ours);
    host.say(json!({"type": "hello"}));
    host.until(|v| v["type"] == "state");
    host.say(json!({"type": "sign_out"}));
    let out = host.until(|v| v["type"] == "signed_out");
    assert_eq!(out["revoked"], false, "the forwarded key is its computer's: {out}");
    assert!(out["error"].is_null(), "{out}");
    // The host's own login is still there, kept as it was.
    let kept: Value = serde_json::from_str(&std::fs::read_to_string(&credentials).expect("read")).expect("json");
    assert_eq!(kept["apiKey"], "sk-host-own-test-only");
    assert_eq!(kept["account"], "host person");
    host.say(json!({"type": "quit"}));
    host.until(|v| v["type"] == "bye");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_the_session_answers_itself_is_said_taken_and_a_quiet_host_still_says_it_is_there() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    let mut host = start(home.path(), folder.path(), &gw.uri(), &[]);
    begun(&mut host);
    // A `!command` runs with no turn: its key is said taken all the same, so a window whose link drops later does
    // not give its words back to be run a second time.
    host.say(json!({"type": "send", "text": "!echo hi", "key": "w-1"}));
    assert_eq!(host.until(|v| v["type"] == "took")["key"], "w-1");
    // With nothing else to say, the driver says it is there: the window tells a quiet link from a dead one by it.
    host.until(|v| v["type"] == "alive");
    host.say(json!({"type": "quit"}));
    host.until(|v| v["type"] == "bye");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_window_on_another_computer_never_drives_a_provider_app_on_the_host() {
    use std::os::unix::fs::PermissionsExt;
    let (home, folder) = home_and_folder();
    let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
        "apps.enabled": ["copilot"]});
    std::fs::write(home.path().join("config/settings.json"), settings.to_string()).expect("settings");
    // A copilot on the host that says when it is started.
    let bin = tempfile::tempdir().expect("bin");
    let started = bin.path().join("started");
    let fake = bin.path().join("copilot");
    // A shell of its own writes the program, not this process: a file this process held open for writing is open too
    // in every child another test's thread forks meanwhile (the other hosts), until that child execs, and starting
    // the program then fails with "Text file busy" (seen once on a slow arm64 runner: the app never ran).
    let wrote = std::process::Command::new("/bin/sh")
        .args(["-c", r#"printf '%s\n' "$2" > "$1""#, "sh"])
        .arg(&fake)
        .arg(format!("#!/bin/sh\ntouch {}\nexit 1", started.display()))
        .status()
        .expect("sh");
    assert!(wrote.success(), "{wrote}");
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let path = format!("{}:/usr/local/bin:/usr/bin:/bin", bin.path().display());
    let gw = gateway().await;
    let vars = [("PATH", path), ("ARENA_MODEL", "copilot".to_string())];
    let mut host = start_with(home.path(), folder.path(), &gw.uri(), &[], &vars);
    begun(&mut host);
    host.say(json!({"type": "send", "text": "hello there"}));
    let mut said = String::new();
    loop {
        let v = host.next().unwrap_or_else(|| panic!("the host ended; it said: {}", host.said()));
        said.push_str(&v.to_string());
        if v["type"] == "turn_end" {
            break;
        }
    }
    host.say(json!({"type": "quit"}));
    host.until(|v| v["type"] == "bye");
    assert!(said.contains("driven by a window on another computer"), "{said}");
    assert!(!started.exists(), "the app was never started");
}

/// The hello of the editor's client.
fn code_hello() -> Value {
    json!({"type": "remote_hello", "protocol": PROTOCOL, "version": env!("CARGO_PKG_VERSION"),
        "client": "vscode", "can": []})
}

#[tokio::test(flavor = "multi_thread")]
async fn the_editor_s_client_is_said_in_both_hellos_and_runs_the_session() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    let mut host = start(home.path(), folder.path(), &gw.uri(), &["--client", "vscode"]);
    let theirs = host.next().expect("the driver's hello");
    assert_eq!(theirs["type"], "remote_hello");
    assert_eq!(theirs["client"], "vscode");
    host.say(code_hello());
    host.say(json!({"type": "hello"}));
    let state = host.until(|v| v["type"] == "state");
    assert!(state["session"].is_string());
    host.say(json!({"type": "send", "text": "hello there"}));
    host.until(|v| v["type"] == "turn_end");
    host.say(json!({"type": "quit"}));
    host.until(|v| v["type"] == "bye");
}

/// The hello of the PET's own process.
fn pet_hello() -> Value {
    json!({"type": "remote_hello", "protocol": PROTOCOL, "version": env!("CARGO_PKG_VERSION"),
        "client": "pet", "can": ["work"]})
}

/// What a driver's log has.
fn log_of(home: &Path) -> String {
    std::fs::read_to_string(home.join("data/logs/code-arena.log")).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_pet_s_client_cannot_change_the_mode_trust_a_folder_or_write_a_setting_and_the_editor_s_can() {
    let words = [
        json!({"type": "mode", "mode": "auto-edit"}),
        json!({"type": "save_user", "name": "settings.json", "text": "{\"editor.fontSize\": 31}"}),
        json!({"type": "trust_set", "trusted": false}),
        json!({"type": "job_answer", "id": "loop:1", "ask": 1, "answer": "always"}),
        json!({"type": "answer", "id": 1, "answer": "always"}),
    ];
    for (client, hello, may) in [("pet", pet_hello(), false), ("vscode", code_hello(), true)] {
        let (home, folder) = home_and_folder();
        let gw = gateway().await;
        let mut host = start(home.path(), folder.path(), &gw.uri(), &["--client", client]);
        host.next().expect("the driver's hello");
        host.say(hello);
        host.say(json!({"type": "hello"}));
        let state = host.until(|v| v["type"] == "state");
        assert_ne!(state["mode"], "auto-edit", "{client}");
        let (settings, trust) = (home.path().join("config/settings.json"), home.path().join("data/trust.json"));
        let read = |f: &Path| std::fs::read_to_string(f).expect("a file");
        let before = (read(&settings), read(&trust));
        for word in &words {
            host.say(word.clone());
        }
        // Lines are taken in their order: the state asked for after them is said when all were looked at.
        host.say(json!({"type": "hello"}));
        let state = host.until(|v| v["type"] == "state");
        assert_eq!(state["mode"] == "auto-edit", may, "{client}: {}", state["mode"]);
        if may {
            // Written off the driver's own thread: waited for, each by what it leaves.
            let until = std::time::Instant::now() + Duration::from_secs(60);
            while read(&settings) == before.0 || read(&trust) == before.1 {
                assert!(std::time::Instant::now() < until, "{client}: never written");
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(read(&settings).contains("31"));
        } else {
            let log = log_of(home.path());
            for kind in ["mode", "save_user", "trust_set", "job_answer", "answer"] {
                let line = format!("a message this client may not send was dropped: {kind}\n");
                assert!(log.contains(&line), "{kind}: {log}");
            }
            assert_eq!(before, (read(&settings), read(&trust)), "nothing of the person's was written");
        }
        host.say(json!({"type": "quit"}));
        host.until(|v| v["type"] == "bye");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_phone_process_s_client_is_taken_nothing_it_says_goes_on_yet_and_it_ends_with_its_pipe() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    let mut host = start(home.path(), folder.path(), &gw.uri(), &["--client", "phone"]);
    assert_eq!(host.next().expect("the driver's hello")["client"], "phone");
    host.say(json!({"type": "remote_hello", "protocol": PROTOCOL, "version": env!("CARGO_PKG_VERSION"),
        "client": "phone", "can": []}));
    for word in [
        json!({"type": "send", "text": "hello there"}),
        json!({"type": "answer", "id": 1, "answer": "always"}),
        json!({"type": "phone_send", "text": "hello there", "key": "p-1", "when": "now"}),
        json!({"type": "quit"}),
    ] {
        host.say(word);
    }
    let Host { stdin, lines, said: _, mut _child, reads: _ } = host;
    drop(stdin);
    // It says what it says until it ends: no turn is among it.
    while let Ok(line) = lines.recv_timeout(Duration::from_secs(60)) {
        let v: Value = serde_json::from_str(&line).expect("json");
        assert!(!["turn_start", "took", "user", "turn_end"].iter().any(|t| v["type"] == *t), "{v}");
    }
    assert!(_child.0.wait().expect("ended").success());
    let log = log_of(home.path());
    for kind in ["send", "answer", "phone_send", "quit"] {
        assert!(log.contains(&format!("a message this client may not send was dropped: {kind}\n")), "{kind}: {log}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_the_driver_does_not_know_is_refused_with_words() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    let mut host = start(home.path(), folder.path(), &gw.uri(), &["--client", "emacs"]);
    host.next().expect("the driver's hello");
    // The peer's hello is read before the refusal, so what it writes does not meet a closed pipe.
    host.say(code_hello());
    let refused = host.until(|v| v["type"] == "remote_refused");
    let e = refused["error"].as_str().expect("why");
    assert!(e.contains("\"emacs\"") && e.contains("\"vscode\""), "{e}");
    assert!(host.next().is_none(), "nothing after the refusal");
    let mut child = host._child;
    assert_eq!(child.0.wait().expect("ended").code(), Some(2));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_client_is_refused_also_when_the_peer_ends_without_a_hello_and_nothing_raw_is_echoed() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    // The name carries an escape and a line break: neither reaches the refusal or stderr.
    let name = r#""$(printf 'evil\033[31m\nname')""#;
    let host = start(home.path(), folder.path(), &gw.uri(), &["--client", name]);
    host.next().expect("the driver's hello");
    let Host { stdin, lines, said, _child, reads: _ } = host;
    drop(stdin);
    let refused: Value =
        serde_json::from_str(&lines.recv_timeout(std::time::Duration::from_secs(20)).expect("line")).expect("json");
    assert_eq!(refused["type"], "remote_refused");
    let e = refused["error"].as_str().expect("why");
    assert!(e.contains("evil") && !e.chars().any(char::is_control), "{e:?}");
    let mut child = _child;
    assert_eq!(child.0.wait().expect("ended").code(), Some(2));
    std::thread::sleep(std::time::Duration::from_millis(300));
    let err = said.lock().expect("said").clone();
    assert!(!err.contains('\x1b'), "{err:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hello_that_names_another_client_than_the_driver_was_started_for_is_refused() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    // Started for the editor, the other end says nothing of it, or another.
    for hello in [
        hello(env!("CARGO_PKG_VERSION")),
        json!({"type": "remote_hello", "protocol": PROTOCOL,
        "version": env!("CARGO_PKG_VERSION"), "client": "emacs"}),
    ] {
        let mut host = start(home.path(), folder.path(), &gw.uri(), &["--client", "vscode"]);
        host.next().expect("the driver's hello");
        host.say(hello);
        let refused = host.until(|v| v["type"] == "remote_refused");
        assert!(refused["error"].as_str().expect("why").contains("do not work together"), "{refused}");
        assert!(host.next().is_none(), "nothing after the refusal");
    }
    // Started with no client, a hello that says it is the editor's is a window that was not started for it.
    let mut host = start(home.path(), folder.path(), &gw.uri(), &[]);
    host.next().expect("the driver's hello");
    host.say(code_hello());
    let refused = host.until(|v| v["type"] == "remote_refused");
    assert!(refused["error"].as_str().expect("why").contains("\"vscode\""), "{refused}");
    assert!(host.next().is_none(), "nothing after the refusal");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_editor_s_client_may_use_a_provider_app_that_a_window_on_another_computer_may_not() {
    use std::os::unix::fs::PermissionsExt;
    let (home, folder) = home_and_folder();
    let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
        "apps.enabled": ["copilot"]});
    std::fs::write(home.path().join("config/settings.json"), settings.to_string()).expect("settings");
    let bin = tempfile::tempdir().expect("bin");
    let started = bin.path().join("started");
    let fake = bin.path().join("copilot");
    // A shell of its own writes the program, not this process: a file this process held open for writing is open too
    // in every child another test's thread forks meanwhile (the other hosts), until that child execs, and starting
    // the program then fails with "Text file busy" (seen once on a slow arm64 runner: the app never ran).
    let wrote = std::process::Command::new("/bin/sh")
        .args(["-c", r#"printf '%s\n' "$2" > "$1""#, "sh"])
        .arg(&fake)
        .arg(format!("#!/bin/sh\ntouch {}\nexit 1", started.display()))
        .status()
        .expect("sh");
    assert!(wrote.success(), "{wrote}");
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let path = format!("{}:/usr/local/bin:/usr/bin:/bin", bin.path().display());
    let gw = gateway().await;
    let vars = [("PATH", path), ("ARENA_MODEL", "copilot".to_string())];
    let mut host = start_with(home.path(), folder.path(), &gw.uri(), &["--client", "vscode"], &vars);
    host.next().expect("the driver's hello");
    host.say(code_hello());
    host.say(json!({"type": "hello"}));
    host.until(|v| v["type"] == "state");
    let mut said = String::new();
    // Arena's answer about the person's own providers comes a moment after the state; a turn begun before it is
    // refused (as it should be), so the words are sent again until it is there.
    for _ in 0..50 {
        said.clear();
        host.say(json!({"type": "send", "text": "hello there"}));
        loop {
            let v = host.next().unwrap_or_else(|| panic!("the host ended; it said: {}", host.said()));
            said.push_str(&v.to_string());
            if v["type"] == "turn_end" {
                break;
            }
        }
        if !said.contains("has not yet said whether") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    host.say(json!({"type": "quit"}));
    host.until(|v| v["type"] == "bye");
    assert!(!said.contains("driven by a window on another computer"), "{said}");
    // The app touches the file before it exits and the turn ends after that; asked for up to 10 s all the same.
    for _ in 0..200 {
        if started.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(started.exists(), "the app was started; the host said: {said}; stderr: {}", host.said());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_editor_s_client_whose_session_another_window_took_up_is_told_in_its_own_words() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    let mut first = start(home.path(), folder.path(), &gw.uri(), &["--client", "vscode"]);
    first.next().expect("the driver's hello");
    first.say(code_hello());
    first.say(json!({"type": "hello"}));
    let session = first.until(|v| v["type"] == "state")["session"].as_str().expect("a session").to_string();
    first.say(json!({"type": "send", "text": "hello there"}));
    first.until(|v| v["type"] == "turn_end");
    let mut second = start(home.path(), folder.path(), &gw.uri(), &["--resume", &session]);
    assert_eq!(begun(&mut second)["session"], session.as_str());
    let said = to_the_end(&first);
    let refused = said.iter().find(|v| v["type"] == "remote_refused").expect("told");
    let e = refused["error"].as_str().expect("why");
    assert_ne!(e, TAKEN_UP);
    assert!(e.contains("took this session up") && e.contains("Restart Code Arena"), "{e}");
    assert_eq!(said.last().map(|v| v["type"].clone()), Some(json!("bye")));
    second.say(json!({"type": "quit"}));
    second.until(|v| v["type"] == "bye");
}

/// A model that, asked "write NAME", writes NAME (call `w1`) and says "Done." after the result. It keeps every request.
struct Writer(std::sync::Arc<std::sync::Mutex<Vec<Value>>>);

impl wiremock::Respond for Writer {
    fn respond(&self, req: &wiremock::Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).expect("json");
        let last = body["messages"].as_array().and_then(|m| m.last()).cloned().unwrap_or_default();
        let asked = last["content"].as_str().unwrap_or("");
        let event = match asked.strip_prefix("write ") {
            Some(rest) if last["role"] == "user" => {
                let name = rest.lines().next().unwrap_or("").trim();
                let args = json!({"path": name, "content": "hi\n"}).to_string();
                json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "w1", "function":
                       {"name": "write_file", "arguments": args}}]}, "finish_reason": "tool_calls"}]})
            }
            _ => json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}]}),
        };
        self.0.lock().expect("lock").push(body);
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

/// A gateway that is the [`Writer`], and the requests it was asked.
async fn writer_gateway() -> (MockServer, std::sync::Arc<std::sync::Mutex<Vec<Value>>>) {
    let gw = MockServer::start().await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "qwen"}]})))
        .mount(&gw)
        .await;
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    Mock::given(path("/v1/chat/completions")).respond_with(Writer(seen.clone())).mount(&gw).await;
    (gw, seen)
}

/// Settings that let a file be written unasked, with `more` besides.
fn editing_settings(home: &Path, more: Value) {
    let mut s = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
        "tools.sandbox": "off", "agent.mode": "auto-edit"});
    for (k, v) in more.as_object().into_iter().flatten() {
        s[k] = v.clone();
    }
    std::fs::write(home.join("config/settings.json"), s.to_string()).expect("settings");
}

/// The editor's state, as the extension sends it.
fn editor_state() -> Value {
    json!({"type": "editor_state", "file": "src/a.rs", "language": "rust",
        "selection": {"start": {"line": 1, "col": 1}, "end": {"line": 2, "col": 10}},
        "text": "let a = 1;\n// see @notes.md", "dirty": [], "open": ["src/a.rs", "Cargo.toml"]})
}

/// What the model was last asked, as the person's message it read.
fn asked(seen: &std::sync::Arc<std::sync::Mutex<Vec<Value>>>) -> String {
    let all = seen.lock().expect("lock");
    let first = all.first().unwrap_or_else(|| panic!("the model was not asked"));
    first["messages"]
        .as_array()
        .and_then(|m| m.last())
        .map(|m| m["content"].as_str().unwrap_or("").to_string())
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_editor_s_state_reaches_the_model_after_the_words_and_its_change_is_shown_and_taken_back() {
    let (home, folder) = home_and_folder();
    editing_settings(home.path(), json!({}));
    let (gw, seen) = writer_gateway().await;
    let mut host = start(home.path(), folder.path(), &gw.uri(), &["--client", "vscode"]);
    host.next().expect("the driver's hello");
    host.say(code_hello());
    host.say(json!({"type": "hello"}));
    host.until(|v| v["type"] == "state");
    host.say(editor_state());
    host.say(json!({"type": "editor_diagnostics", "file": "src/a.rs", "items": [
        {"line": 5, "col": 2, "severity": "error", "message": "cannot find value `b`", "source": "rustc"},
        {"line": 1, "col": 1, "severity": "hint", "message": "a hint", "source": ""}]}));
    host.say(json!({"type": "send", "text": "write src/new.rs"}));
    let user = host.until(|v| v["type"] == "user");
    assert_eq!(user["text"], "write src/new.rs", "the thread shows the person's words only: {user}");
    let end = host.until(|v| v["type"] == "tool_end");
    assert_eq!(end["diff"]["created"], true, "{end}");
    host.until(|v| v["type"] == "turn_end");
    let note = asked(&seen);
    assert!(note.starts_with("write src/new.rs"), "{note}");
    for part in [
        "<editor_state>",
        "Active file: src/a.rs (rust)",
        "Selection: lines 1-2",
        "let a = 1;",
        "// see @notes.md",
        "- line 5: error: cannot find value `b` (rustc)",
        "Open files: Cargo.toml",
    ] {
        assert!(note.contains(part), "{part:?} not in {note}");
    }
    assert!(!note.contains("a hint"), "{note}");

    // The change is shown from the call's start and from the disk now.
    host.say(json!({"type": "diff_get", "call": "w1", "path": "src/new.rs"}));
    let c = host.until(|v| v["type"] == "diff_content");
    assert_eq!(
        (&c["call"], &c["key"], &c["before"], &c["after"], &c["created"], c["error"].clone()),
        (&json!("w1"), &json!("w1"), &json!(""), &json!("hi\n"), &json!(true), Value::Null),
        "{c}"
    );
    host.say(json!({"type": "diff_get", "call": "w1", "path": "../x"}));
    assert_eq!(host.until(|v| v["type"] == "diff_content")["error"], "outside");
    host.say(json!({"type": "diff_get", "call": "nope", "path": "src/new.rs"}));
    assert_eq!(host.until(|v| v["type"] == "diff_content")["error"], "gone");

    // Unsaved in the editor: not taken back. Saved: the file the call made is deleted.
    let mut dirty = editor_state();
    dirty["dirty"] = json!(["src/new.rs"]);
    host.say(dirty);
    host.say(json!({"type": "diff_revert", "call": "w1", "path": "src/new.rs"}));
    let r = host.until(|v| v["type"] == "diff_reverted");
    assert_eq!((&r["ok"], &r["reason"]), (&json!(false), &json!("dirty")), "{r}");
    assert!(folder.path().join("src/new.rs").is_file());
    host.say(editor_state());
    host.say(json!({"type": "diff_revert", "call": "w1", "path": "src/new.rs"}));
    let r = host.until(|v| v["type"] == "diff_reverted");
    assert_eq!((&r["ok"], &r["call"], &r["path"]), (&json!(true), &json!("w1"), &json!("src/new.rs")), "{r}");
    assert!(!folder.path().join("src/new.rs").exists());
    host.say(json!({"type": "quit"}));
    host.until(|v| v["type"] == "bye");
}

/// A model that renames `go_there` to `run_there` where no language server is: `r1` lists the places, `r2` confirms them.
struct Renamer;

impl wiremock::Respond for Renamer {
    fn respond(&self, req: &wiremock::Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).expect("json");
        let all = body["messages"].as_array().cloned().unwrap_or_default();
        let results = all.iter().filter(|m| m["role"] == "tool").count();
        let mut args = json!({"action": "rename", "symbol": "go_there", "path": "src/a.rs", "to": "run_there"});
        if results == 1 {
            args["confirm"] = json!(true);
        }
        let event = if results < 2 && body["tools"].is_array() {
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": format!("r{}", results + 1), "function":
                   {"name": "code_change", "arguments": args.to_string()}}]}, "finish_reason": "tool_calls"}]})
        } else {
            json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}]})
        };
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

/// The files of a change, as its call says them.
fn files_of(call: &Value) -> Vec<String> {
    let path = |d: &Value| d["path"].as_str().unwrap_or("?").to_string();
    call["diffs"].as_array().map(|l| l.iter().map(path).collect()).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_over_three_files_shows_the_lines_of_each_in_its_question_its_end_and_the_session_read_back() {
    let (home, folder) = home_and_folder();
    editing_settings(home.path(), json!({"agent.mode": "ask"}));
    for (name, text) in [
        ("src/a.rs", "pub fn go_there() {}\n"),
        ("src/b.rs", "fn b() {\n    go_there();\n}\n"),
        ("src/c.rs", "// before\nuse a::go_there;\n"),
    ] {
        std::fs::write(folder.path().join(name), text).expect("write");
    }
    let gw = MockServer::start().await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "qwen"}]})))
        .mount(&gw)
        .await;
    Mock::given(path("/v1/chat/completions")).respond_with(Renamer).mount(&gw).await;
    let mut host = start(home.path(), folder.path(), &gw.uri(), &["--client", "vscode"]);
    host.next().expect("the driver's hello");
    host.say(code_hello());
    host.say(json!({"type": "hello"}));
    let session = host.until(|v| v["type"] == "state")["session"].as_str().expect("a session").to_string();
    host.say(json!({"type": "send", "text": "rename it"}));
    let all = ["src/a.rs", "src/b.rs", "src/c.rs"];
    // The question before the change: each file under its name, with its lines.
    let ask = host.until(|v| v["type"] == "ask" || (v["type"] == "tool_end" && v["id"] == "r2"));
    assert_eq!(ask["type"], "ask", "{ask}");
    let change = ask["change"].as_array().expect("a change");
    assert_eq!(change.iter().map(|c| c["note"].as_str().expect("a name")).collect::<Vec<_>>(), all, "{ask}");
    assert_eq!(change[1]["lines"][2], json!(["+", 0, 2, "    run_there();"]), "{ask}");
    host.say(json!({"type": "answer", "id": ask["id"], "answer": "yes"}));
    let end = host.until(|v| v["type"] == "tool_end");
    assert_eq!((&end["id"], &end["ok"]), (&json!("r2"), &json!(true)), "{end}");
    assert_eq!(files_of(&end), all, "{end}");
    assert_eq!((&end["more_files"], end.get("diff")), (&json!(0), None), "{end}");
    host.until(|v| v["type"] == "turn_end");
    // One of its files is compared, and not taken back alone.
    host.say(json!({"type": "diff_get", "call": "r2", "path": "src/c.rs"}));
    let c = host.until(|v| v["type"] == "diff_content");
    assert_eq!(
        (&c["before"], &c["after"]),
        (&json!("// before\nuse a::go_there;\n"), &json!("// before\nuse a::run_there;\n"))
    );
    host.say(json!({"type": "diff_revert", "call": "r2", "path": "src/c.rs"}));
    let r = host.until(|v| v["type"] == "diff_reverted");
    assert_eq!((&r["ok"], &r["reason"]), (&json!(false), &json!("several")), "{r}");
    host.say(json!({"type": "quit"}));
    host.until(|v| v["type"] == "bye");
    // The session read back by another program has them all the same.
    let mut again = start(home.path(), folder.path(), &gw.uri(), &["--resume", &session]);
    let state = begun(&mut again);
    let calls: Vec<&Value> = state["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .flat_map(|m| m["tool_calls"].as_array().into_iter().flatten())
        .collect();
    let kept = calls.iter().find(|c| c["id"] == "r2").expect("the call");
    assert_eq!(kept["diffs"], end["diffs"]);
    assert_eq!(files_of(calls.iter().find(|c| c["id"] == "r1").expect("the first")), [""; 0], "it only listed them");
    again.say(json!({"type": "quit"}));
    again.until(|v| v["type"] == "bye");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_editor_s_state_is_not_sent_to_the_model_when_the_setting_is_off() {
    let (home, folder) = home_and_folder();
    editing_settings(home.path(), json!({"editor.shareContext": false}));
    let (gw, seen) = writer_gateway().await;
    let mut host = start(home.path(), folder.path(), &gw.uri(), &["--client", "vscode"]);
    host.next().expect("the driver's hello");
    host.say(code_hello());
    host.say(json!({"type": "hello"}));
    host.until(|v| v["type"] == "state");
    host.say(editor_state());
    host.say(json!({"type": "send", "text": "hello there"}));
    host.until(|v| v["type"] == "turn_end");
    let said = asked(&seen);
    assert!(said.starts_with("hello there") && !said.contains("editor_state") && !said.contains("src/a.rs"), "{said}");
    host.say(json!({"type": "quit"}));
    host.until(|v| v["type"] == "bye");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_window_that_is_no_editor_is_told_so_and_nothing_reaches_the_model_or_the_disk() {
    let (home, folder) = home_and_folder();
    editing_settings(home.path(), json!({}));
    let (gw, seen) = writer_gateway().await;
    let mut host = start(home.path(), folder.path(), &gw.uri(), &[]);
    begun(&mut host);
    host.say(editor_state());
    let n = host.until(|v| v["type"] == "notice");
    assert!(n["text"].as_str().is_some_and(|t| t.starts_with("Only an editor client")), "{n}");
    host.say(json!({"type": "diff_revert", "call": "w1", "path": "src/new.rs"}));
    let n = host.until(|v| v["type"] == "notice");
    assert!(n["text"].as_str().is_some_and(|t| t.starts_with("Only an editor client")), "{n}");
    host.say(json!({"type": "diff_get", "call": "w1", "path": "src/new.rs"}));
    let n = host.until(|v| v["type"] == "notice");
    assert!(n["text"].as_str().is_some_and(|t| t.starts_with("Only an editor client")), "{n}");
    host.say(json!({"type": "send", "text": "hello there"}));
    host.until(|v| v["type"] == "turn_end");
    assert_eq!(asked(&seen), "hello there");
    host.say(json!({"type": "quit"}));
    host.until(|v| v["type"] == "bye");
}

/// The editor's hello with `can` saying `mcp`, and the Arena key forwarded (a fake one, for this run).
fn mcp_hello(arena: &str, key: &str) -> Value {
    let mut h = code_hello();
    h["can"] = json!(["mcp"]);
    h["arena"] = json!({"url": arena, "key": key});
    h
}

#[tokio::test(flavor = "multi_thread")]
async fn the_editor_is_told_which_tool_servers_are_on_and_is_given_the_key_only_when_it_resolves_one() {
    let key = "sk-fake-mcp-test-only-9f3a";
    let (home, folder) = home_and_folder();
    editing_settings(
        home.path(),
        json!({"mcp.arenaTools": true, "mcp.coreIntelTools": true, "coreIntel.scope": "shop"}),
    );
    let gw = gateway().await;
    // A fake Arena base: its tool server answers nothing useful, and the session goes on.
    let arena = MockServer::start().await;
    let mut host = start(home.path(), folder.path(), &gw.uri(), &["--client", "vscode"]);
    host.next().expect("the driver's hello");
    host.say(mcp_hello(&arena.uri(), key));
    host.say(json!({"type": "hello"}));
    host.until(|v| v["type"] == "state");

    host.say(json!({"type": "editor_mcp", "id": "l1"}));
    let list = host.until(|v| v["type"] == "editor_mcp");
    assert!(!list.to_string().contains(key), "no key in the list: {list}");
    assert_eq!(list["id"], "l1");
    let first = &list["items"][0];
    assert_eq!((&first["id"], &first["scope"]), (&json!("arena"), &json!("shop")), "{list}");
    assert_eq!(first["url"], format!("{}/mcp", arena.uri()), "{list}");

    host.say(json!({"type": "editor_mcp_resolve", "id": "arena"}));
    let r = host.until(|v| v["type"] == "editor_mcp_resolve" || v["type"] == "error");
    assert_eq!(r["type"], "editor_mcp_resolve", "{r}");
    assert_eq!(r["headers"]["Authorization"], format!("Bearer {key}"));
    assert_eq!(r["headers"]["Core-Intel-Scope"], "shop");
    host.say(json!({"type": "editor_mcp_resolve", "id": "nope"}));
    assert_eq!(host.until(|v| v["type"] == "error")["of"], "editor_mcp_resolve");
    host.say(json!({"type": "quit"}));
    host.until(|v| v["type"] == "bye");
    assert!(!host.said().contains(key), "the key is not on the host's stderr");
    let credentials = std::fs::read_to_string(home.path().join("config/credentials.json")).unwrap_or_default();
    assert!(!credentials.contains(key), "the key was not kept on the host");
    for f in std::fs::read_dir(home.path().join("data/logs")).into_iter().flatten().flatten() {
        let text = std::fs::read_to_string(f.path()).unwrap_or_default();
        assert!(!text.contains(key), "the key is in the host's log {}", f.path().display());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_did_not_say_mcp_or_is_no_editor_gets_a_notice_and_no_server() {
    let (home, folder) = home_and_folder();
    editing_settings(home.path(), json!({"mcp.arenaTools": true}));
    let gw = gateway().await;
    let mut host = start(home.path(), folder.path(), &gw.uri(), &["--client", "vscode"]);
    host.next().expect("the driver's hello");
    host.say(code_hello());
    host.say(json!({"type": "hello"}));
    host.until(|v| v["type"] == "state");
    for ty in ["editor_mcp", "editor_mcp_resolve"] {
        host.say(json!({"type": ty, "id": "arena"}));
        let n = host.until(|v| v["type"] == "notice");
        assert!(n["text"].as_str().is_some_and(|t| t.contains("can: mcp")), "{n}");
    }
    host.say(json!({"type": "quit"}));
    host.until(|v| v["type"] == "bye");

    let mut host = start(home.path(), folder.path(), &gw.uri(), &[]);
    begun(&mut host);
    host.say(json!({"type": "editor_mcp"}));
    let n = host.until(|v| v["type"] == "notice");
    assert!(n["text"].as_str().is_some_and(|t| t.starts_with("Only an editor client")), "{n}");
    host.say(json!({"type": "quit"}));
    host.until(|v| v["type"] == "bye");
}
