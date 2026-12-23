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
    start_with(home, folder, gateway, more, &[])
}

fn start_with(home: &Path, folder: &Path, gateway: &str, more: &[&str], env: &[(&str, &str)]) -> Driver {
    let host_home = home.join("host-home");
    std::fs::create_dir_all(&host_home).expect("host home");
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.args(["ide", "--stdio", "--client", "vscode", "-C"]).arg(folder).args(more);
    c.env("CODE_ARENA_HOME", home).env("HOME", &host_home).env("USERPROFILE", &host_home).env("NO_COLOR", "1");
    c.env("NO_PROXY", "127.0.0.1,localhost");
    for v in [
        "ARENA_MCP_URL",
        "CODE_ARENA_MODE",
        "ARENA_URL",
        "ARENA_API_KEY",
        "ARENA_GATEWAY_URL",
        "ARENA_CA_CERT",
        "SSL_CERT_FILE",
    ] {
        c.env_remove(v);
    }
    c.envs(env.iter().copied());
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

/// A certificate, as a company's CA file holds one.
const CA_PEM: &str = "-----BEGIN CERTIFICATE-----
MIIBejCCASGgAwIBAgIUZOND0eM4+mIe9GVmgM+3fMTEmwEwCgYIKoZIzj0EAwIw
EjEQMA4GA1UEAwwHdGVzdC1jYTAgFw0yNjEyMTgwMjI5MDNaGA8yMTI2MTEyNDAy
MjkwM1owEjEQMA4GA1UEAwwHdGVzdC1jYTBZMBMGByqGSM49AgEGCCqGSM49AwEH
A0IABLWWeSyynq/Rb3qzh0X4rWFqWNG1gD5e8BvCnryKcWO/fdlHZyxBAbPjLgUj
I0Ov4W+b5lAf6KnMALb1ADWcewSjUzBRMB0GA1UdDgQWBBQfrVt9l1ELvCsYVd/Y
TFBzdOYJ7TAfBgNVHSMEGDAWgBQfrVt9l1ELvCsYVd/YTFBzdOYJ7TAPBgNVHRMB
Af8EBTADAQH/MAoGCCqGSM49BAMCA0cAMEQCIEx003iMPxLKiPU7mkTlrDFs2bUF
oQDaw0R3qjuNm9TKAiAt7r3KPVJVyrTXii32KAtVHSiJ4GaOOgnpyCwYu29vzQ==
-----END CERTIFICATE-----
";

#[tokio::test(flavor = "multi_thread")]
async fn a_ca_file_that_cannot_be_read_is_said_to_the_editor_in_words_and_the_driver_ends() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    let gone = home.path().join("Downloads/arena-ca.crt");
    let mut driver =
        start_with(home.path(), folder.path(), &gw.uri(), &[], &[("ARENA_CA_CERT", gone.to_str().expect("utf8"))]);
    let ours = driver.next().expect("the driver's hello");
    assert_eq!(ours["type"], "remote_hello");
    driver.say(json!({"type": "remote_hello", "protocol": 2, "version": env!("CARGO_PKG_VERSION"),
        "client": "vscode", "can": []}));
    let said = driver.to_the_end();
    let refused = said.iter().find(|v| v["type"] == "remote_refused").unwrap_or_else(|| panic!("{said:?}"));
    let words = refused["error"].as_str().expect("words");
    assert!(words.contains("arena-ca.crt"), "which file: {words}");
    assert!(words.contains("code-arena login --ca PATH"), "the command: {words}");
    assert!(words.contains("ARENA_CA_CERT"), "what named it: {words}");
    // The process ends (with the refusal's code, not 1: the editor shows the words and does not start it again).
    let status = driver._child.0.wait().expect("ends");
    assert_eq!(status.code(), Some(2), "{}", driver.said());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kept_ca_copy_stands_in_for_a_file_that_is_gone_and_the_driver_starts() {
    let (home, folder) = home_and_folder();
    std::fs::write(home.path().join("config/arena-ca.pem"), CA_PEM).expect("kept");
    let gw = gateway().await;
    let gone = home.path().join("Downloads/arena-ca.crt");
    let mut driver =
        start_with(home.path(), folder.path(), &gw.uri(), &[], &[("ARENA_CA_CERT", gone.to_str().expect("utf8"))]);
    driver.begun();
    driver.say(json!({"type": "quit"}));
    driver.until(|v| v["type"] == "bye");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_system_ca_variable_that_cannot_be_read_is_no_reason_to_refuse() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    let gone = home.path().join("system.pem");
    let mut driver =
        start_with(home.path(), folder.path(), &gw.uri(), &[], &[("SSL_CERT_FILE", gone.to_str().expect("utf8"))]);
    driver.begun();
    driver.say(json!({"type": "quit"}));
    driver.until(|v| v["type"] == "bye");
}

/// What the editor's views ask for before (and without) the chat page's `hello`: the lists answer at once, and the
/// session's `state` says what the session's project is (`needed`, `held`, `current`).
#[tokio::test(flavor = "multi_thread")]
async fn the_editors_lists_answer_without_the_pages_hello_and_the_state_says_the_projects_rule() {
    let (home, folder) = home_and_folder();
    let gw = gateway().await;
    let mut driver = start(home.path(), folder.path(), &gw.uri(), &[]);
    let ours = driver.next().expect("the driver's hello");
    assert_eq!(ours["type"], "remote_hello");
    driver.say(json!({"type": "remote_hello", "protocol": 2, "version": env!("CARGO_PKG_VERSION"),
        "client": "vscode", "can": []}));
    for kind in ["sessions", "tools", "servers", "projects"] {
        driver.say(json!({"type": kind}));
        let got = driver.until(|v| v["type"] == kind);
        match kind {
            "sessions" => assert!(got["items"].is_array(), "{got}"),
            "tools" => assert!(got["groups"].is_array(), "{got}"),
            "servers" => assert!(got["items"].is_array(), "{got}"),
            _ => assert!(got["problem"].is_string() || got["items"].is_array(), "{got}"),
        }
    }
    driver.say(json!({"type": "hello"}));
    let state = driver.until(|v| v["type"] == "state");
    let project = &state["project"];
    assert!(project["needed"].is_boolean() && project["held"].is_boolean(), "{project}");
    assert!(project["current"].is_null() || project["current"]["id"].is_string(), "{project}");
    driver.say(json!({"type": "quit"}));
    driver.until(|v| v["type"] == "bye");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_typed_skill_with_context_fork_begins_the_turn_with_its_sub_agent() {
    let (home, folder) = home_and_folder();
    let at = home.path().join("config/skills/look");
    std::fs::create_dir_all(&at).expect("skill");
    std::fs::write(at.join("SKILL.md"), "---\nname: look\ndescription: Looks\ncontext: fork\n---\nTHE-STEPS.\n")
        .expect("skill");
    let gw = gateway().await;
    let mut driver = start(home.path(), folder.path(), &gw.uri(), &["--mode", "yolo"]);
    driver.begun();
    driver.say(json!({"type": "send", "text": "/look"}));
    let user = driver.until(|v| v["type"] == "user");
    assert_eq!((user["text"].as_str(), user["skill"].as_str()), (Some("/look"), Some("look")), "{user}");
    let end = driver.until(|v| v["type"] == "tool_end").to_string();
    assert!(end.contains("reports (the skill look, 2 steps)") && !end.contains("THE-STEPS"), "{end}");
    driver.until(|v| v["type"] == "turn_end");
    let asked: Vec<String> = gw
        .received_requests()
        .await
        .unwrap_or_default()
        .iter()
        .filter(|r| r.url.path() == "/v1/chat/completions")
        .map(|r| String::from_utf8_lossy(&r.body).into_owned())
        .collect();
    assert!(asked[0].contains("THE-STEPS."), "the sub-agent is asked first: {}", asked[0]);
    assert!(!asked.iter().any(|a| a.contains("THE-STEPS") && !a.contains("# You are a sub-agent")));
    // Asked again, it runs again: the model is not left to make the call.
    driver.say(json!({"type": "again", "q": 1}));
    let end = driver.until(|v| v["type"] == "tool_end").to_string();
    assert!(end.contains("reports (the skill look, "), "{end}");
    driver.until(|v| v["type"] == "turn_end");
    driver.say(json!({"type": "quit"}));
    driver.until(|v| v["type"] == "bye");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_was_typed_and_not_sent_is_given_back_to_the_next_driver_of_the_session() {
    let gw = gateway().await;
    let (home, folder) = home_and_folder();
    let session = {
        let mut driver = start(home.path(), folder.path(), &gw.uri(), &[]);
        let state = driver.begun();
        driver.say(json!({"type": "keep_draft", "text": "a long ask, half"}));
        // Asked again, the state comes after the words are with the session.
        let end = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            assert!(std::time::Instant::now() < end, "the draft was never said: {}", driver.said());
            driver.say(json!({"type": "state"}));
            driver.until(|v| v["type"] == "tasks");
            driver.say(json!({"type": "state"}));
            if driver.until(|v| v["type"] == "draft" || v["type"] == "tasks")["type"] == "draft" {
                break;
            }
        }
        // Dropped: the process is killed, as by a machine that goes down.
        state["session"].as_str().expect("its session").to_string()
    };
    let mut driver = start(home.path(), folder.path(), &gw.uri(), &["--resume", &session]);
    driver.begun();
    assert_eq!(driver.until(|v| v["type"] == "draft")["text"], "a long ask, half");
}
