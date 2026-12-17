//! `code-arena ide --stdio --client vscode` as the editor's extension starts it: the program itself, not through ssh,
//! on every system (the Linux-only `ide_stdio` tests go through the fake ssh). What is held here: the program's
//! standard output carries the protocol alone, also when the session runs a command that prints; another driver
//! that wants the session asks the one that holds it to stop in a file beside its lock (what a system without
//! signals has), and the one asked tells its client so and ends; `quit` ends a driver.
//!
//! The Windows build of these tests is compile-checked where the author works on Linux: it is run by CI on Windows.
//! These do not prove the guard: a command run by the session has its output piped and captured, so it never uses the
//! driver's own handles; the handles after the guard are checked by the unit test in `ca-pty`'s `stdio_guard`.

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
    let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
        "tools.sandbox": "off"});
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

/// The text a command prints, which the model's call asks for.
const PRINTED: &str = "printed-by-the-tool";

/// A model that asks to run a command that prints [`PRINTED`], and says "Done." once it has the command's result.
struct Prints;

impl wiremock::Respond for Prints {
    fn respond(&self, req: &wiremock::Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
        let answered = body["messages"].as_array().and_then(|m| m.last()).is_some_and(|m| m["role"] == "tool");
        let event = if answered {
            json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}]})
        } else {
            // `echo` is the same word for the shell of every system.
            let command = format!("echo {PRINTED}");
            let call = json!([{"index": 0, "id": "c1", "function": {"name": "run_shell",
                "arguments": json!({"command": command}).to_string()}}]);
            json!({"choices": [{"delta": {"tool_calls": call}, "finish_reason": "tool_calls"}]})
        };
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

async fn gateway() -> MockServer {
    let gw = MockServer::start().await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "qwen"}]})))
        .mount(&gw)
        .await;
    Mock::given(path("/v1/chat/completions")).respond_with(Prints).mount(&gw).await;
    gw
}

/// The driver as the extension starts it: the program, its standard input and output the protocol's.
struct Driver {
    _child: Kill,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
    said: std::sync::Arc<std::sync::Mutex<String>>,
}

fn start(home: &Path, folder: &Path, gateway: &str, more: &[&str]) -> Driver {
    let host_home = home.join("host-home");
    std::fs::create_dir_all(&host_home).expect("host home");
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.args(["ide", "--stdio", "--client", "vscode", "-C"]).arg(folder).args(more);
    c.env("CODE_ARENA_HOME", home).env("HOME", &host_home).env("USERPROFILE", &host_home).env("NO_COLOR", "1");
    c.env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE", "ARENA_URL", "ARENA_API_KEY", "ARENA_GATEWAY_URL"] {
        c.env_remove(v);
    }
    c.env("ARENA_MODEL", "qwen").env("ARENA_PROJECT", "p-test");
    c.env("ARENA_URL", "https://arena.example").env("ARENA_API_KEY", "sk-test-only").env("ARENA_GATEWAY_URL", gateway);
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
    Driver { _child: Kill(child), stdin, lines, said }
}

impl Driver {
    fn say(&mut self, v: Value) {
        writeln!(self.stdin, "{v}").expect("write");
        self.stdin.flush().expect("flush");
    }

    /// The next line of the protocol: every line of the standard output is a message, nothing else.
    fn next(&self) -> Option<Value> {
        let line = self.lines.recv_timeout(Duration::from_secs(60)).ok()?;
        let v: Value = serde_json::from_str(&line).unwrap_or_else(|_| panic!("not a message on stdout: {line:?}"));
        assert!(v["type"].is_string(), "a message has a type: {line}");
        Some(v)
    }

    fn until(&self, is: impl Fn(&Value) -> bool) -> Value {
        loop {
            let v = self.next().unwrap_or_else(|| panic!("the driver ended; it said: {}", self.said()));
            if is(&v) {
                return v;
            }
        }
    }

    fn said(&self) -> String {
        self.said.lock().map(|s| s.clone()).unwrap_or_default()
    }

    /// The rest of what the driver says, to the end of its output: all of it messages.
    fn to_the_end(&self) -> Vec<Value> {
        let mut said = Vec::new();
        loop {
            match self.lines.recv_timeout(Duration::from_secs(40)) {
                Ok(l) => said.push(serde_json::from_str(&l).unwrap_or_else(|_| panic!("not a message: {l:?}"))),
                Err(mpsc::RecvTimeoutError::Disconnected) => return said,
                Err(mpsc::RecvTimeoutError::Timeout) => panic!("the driver still runs; it said: {}", self.said()),
            }
        }
    }

    /// The hellos said, and the editor's `hello` answered: the state.
    fn begun(&mut self) -> Value {
        let ours = self.next().expect("the driver's hello");
        assert_eq!((ours["type"].as_str(), ours["client"].as_str()), (Some("remote_hello"), Some("vscode")));
        self.say(json!({"type": "remote_hello", "protocol": 2, "version": env!("CARGO_PKG_VERSION"),
            "client": "vscode", "can": []}));
        self.say(json!({"type": "hello"}));
        self.until(|v| v["type"] == "state")
    }
}

/// What a driver whose session another took up says to the editor's client.
const TAKEN_UP_EDITOR: &str =
    "Another window took this session up on this computer: Restart Code Arena takes it back here.";

/// The driver told its client its session was taken up, and ended with `bye`.
fn ended_taken_up(driver: &mut Driver) {
    let said = driver.to_the_end();
    let kinds: Vec<&str> = said.iter().map(|v| v["type"].as_str().unwrap_or("")).collect();
    let refused = said.iter().find(|v| v["type"] == "remote_refused").unwrap_or_else(|| panic!("{kinds:?}"));
    assert_eq!(refused["error"], TAKEN_UP_EDITOR);
    assert_eq!(kinds.last(), Some(&"bye"), "{kinds:?}");
    // The process is gone, so its files are free (on Windows a store one holds is not, for a moment after its output ends).
    let _ = driver._child.0.wait();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_standard_output_is_the_protocol_alone_also_when_a_command_prints_and_quit_ends_the_driver() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    let mut driver = start(home.path(), folder.path(), &gw.uri(), &["--mode", "yolo"]);
    driver.begun();
    driver.say(json!({"type": "send", "text": "print something"}));
    let end = driver.until(|v| v["type"] == "tool_end");
    assert!(end.to_string().contains(PRINTED), "the command ran: {end}");
    driver.until(|v| v["type"] == "turn_end");
    driver.say(json!({"type": "quit"}));
    driver.until(|v| v["type"] == "bye");
    // Nothing but messages to the end of the output, which ends with the process.
    assert!(driver.to_the_end().is_empty());
    assert!(!driver.said().contains("sk-test-only"), "{}", driver.said());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_file_beside_the_lock_ends_the_driver_that_holds_it_and_the_next_driver_gets_the_session() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    let mut first = start(home.path(), folder.path(), &gw.uri(), &["--mode", "yolo"]);
    let session = first.begun()["session"].as_str().expect("a session").to_string();
    first.say(json!({"type": "send", "text": "print something"}));
    first.until(|v| v["type"] == "turn_end");
    // Another driver (the file says whose: not this one) asks for the session in the file.
    let request = home.path().join("data/drivers").join(format!("{session}.take"));
    assert!(request.parent().is_some_and(Path::is_dir), "the lock's folder is there");
    std::fs::write(&request, "1").expect("request");
    ended_taken_up(&mut first);
    assert!(!request.exists(), "the request is deleted once seen");
    // The lock went with the process: the next driver takes the session up with no wait.
    let mut second = start(home.path(), folder.path(), &gw.uri(), &["--resume", &session]);
    let state = second.begun();
    assert_eq!(state["session"], session.as_str());
    assert!(state["messages"].to_string().contains("print something"), "{}", state["messages"]);
    // A third asks as a driver does, and the second is stopped the same way.
    let mut third = start(home.path(), folder.path(), &gw.uri(), &["--resume", &session]);
    assert_eq!(third.begun()["session"], session.as_str());
    ended_taken_up(&mut second);
    third.say(json!({"type": "quit"}));
    third.until(|v| v["type"] == "bye");
}
