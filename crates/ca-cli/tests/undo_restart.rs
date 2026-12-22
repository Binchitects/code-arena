//! `/rewind` after a restart: the program itself writes files, ends (or is killed), and a new one puts them back, in
//! the terminal and over the lines the window and the page speak. Against a scripted model.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Answers each request with the next step (a tool call, or words where it is none), then with words.
struct Script(Mutex<Vec<Option<(&'static str, Value)>>>);

impl wiremock::Respond for Script {
    fn respond(&self, _r: &wiremock::Request) -> ResponseTemplate {
        let mut steps = self.0.lock().expect("steps");
        let left = steps.len();
        let choice = match if left == 0 { None } else { steps.remove(0) } {
            None => json!({"delta": {"content": "done"}, "finish_reason": "stop"}),
            Some((name, args)) => {
                let call = json!({"index": 0, "id": format!("c{left}"), "function": {"name": name, "arguments": args.to_string()}});
                json!({"delta": {"tool_calls": [call]}, "finish_reason": "tool_calls"})
            }
        };
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {}\n\ndata: [DONE]\n\n", json!({"choices": [choice]})))
    }
}

struct Place {
    home: tempfile::TempDir,
    folder: tempfile::TempDir,
    gateway: MockServer,
}

fn edit(path: &str, old: &str, new: &str) -> Option<(&'static str, Value)> {
    Some(("edit_file", json!({"path": path, "old_string": old, "new_string": new})))
}

impl Place {
    /// A folder with a.txt, mine.txt and .env in it, and a session whose first question changed all three and whose
    /// second changed a.txt again and made made.txt, each asked in a run of its own that has ended. Then the person
    /// changed mine.txt.
    async fn worked() -> Place {
        let gateway = MockServer::start().await;
        let steps = vec![
            edit("a.txt", "one", "two"),
            edit("mine.txt", "one", "two"),
            edit(".env", "TOKEN=one", "TOKEN=two"),
            None,
            edit("a.txt", "two", "three"),
            Some(("write_file", json!({"path": "made.txt", "content": "made\n"}))),
            None,
        ];
        Mock::given(path("/v1/chat/completions")).respond_with(Script(Mutex::new(steps))).mount(&gateway).await;
        Mock::given(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "qwen"}]})))
            .mount(&gateway)
            .await;
        let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
        std::fs::create_dir_all(home.path().join("config")).expect("config");
        let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
            "tools.sandbox": "off", "memory.autoCapture": false});
        std::fs::write(home.path().join("config/settings.json"), settings.to_string()).expect("settings");
        std::fs::write(home.path().join("config/credentials.json"), "{}").expect("credentials");
        std::fs::create_dir(folder.path().join(".git")).expect("a repository");
        for (f, text) in [("a.txt", "one\n"), ("mine.txt", "one\n"), (".env", "TOKEN=one\n")] {
            std::fs::write(folder.path().join(f), text).expect("written");
        }
        let p = Place { home, folder, gateway };
        p.asks(&["-p", "change them"]);
        p.asks(&["-c", "-p", "and once more"]);
        assert_eq!((p.text("a.txt"), p.text("made.txt"), p.text(".env")), ("three\n", "made\n", "TOKEN=two\n").owned());
        std::fs::write(p.folder.path().join("mine.txt"), "two, and mine\n").expect("the person's change");
        p
    }

    fn text(&self, f: &str) -> String {
        std::fs::read_to_string(self.folder.path().join(f)).unwrap_or_else(|_| "(none)".into())
    }

    fn env(&self) -> Vec<(String, String)> {
        let home = self.home.path().display().to_string();
        [
            ("CODE_ARENA_HOME", home.as_str()),
            ("HOME", home.as_str()),
            ("USERPROFILE", home.as_str()),
            ("NO_COLOR", "1"),
            ("NO_PROXY", "127.0.0.1,localhost"),
            ("ARENA_URL", "http://127.0.0.1:9"),
            ("ARENA_API_KEY", "sk-test-only"),
            ("ARENA_PROJECT", "p-test"),
            ("ARENA_GATEWAY_URL", &self.gateway.uri()),
            ("ARENA_MODEL", "qwen"),
        ]
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .to_vec()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
        c.args(args).arg("-C").arg(self.folder.path());
        c.env_remove("ARENA_MCP_URL").env_remove("CODE_ARENA_MODE").envs(self.env());
        c
    }

    /// One run of the program, to its end.
    fn asks(&self, args: &[&str]) {
        let out = self.command(args).args(["--mode", "yolo"]).output().expect("runs");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    /// The bytes of every file the program keeps, one after the other.
    fn kept_bytes(&self) -> Vec<u8> {
        fn all(dir: &Path, out: &mut Vec<u8>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p: PathBuf = e.path();
                if p.is_dir() {
                    all(&p, out);
                } else {
                    out.extend(std::fs::read(&p).unwrap_or_default());
                }
            }
        }
        let mut out = Vec::new();
        all(&self.home.path().join("data").join("undo"), &mut out);
        out
    }
}

trait Owned {
    fn owned(self) -> (String, String, String);
}
impl Owned for (&str, &str, &str) {
    fn owned(self) -> (String, String, String) {
        (self.0.into(), self.1.into(), self.2.into())
    }
}

/// A driver, as an editor starts it: its lines in and out.
struct Driver {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
}

impl Driver {
    fn start(p: &Place) -> Driver {
        let mut child = p
            .command(&["ide", "--stdio", "--client", "vscode", "--continue"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("runs");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = child.stdout.take().expect("stdout");
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for l in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
        let mut d = Driver { child, stdin, lines };
        d.until("remote_hello", |_| true);
        d.say(json!({"type": "remote_hello", "protocol": 2, "version": env!("CARGO_PKG_VERSION"),
            "client": "vscode", "can": []}));
        d.say(json!({"type": "hello"}));
        d.until("state", |_| true);
        d
    }

    fn say(&mut self, v: Value) {
        writeln!(self.stdin, "{v}").and_then(|()| self.stdin.flush()).expect("said");
    }

    fn until(&self, kind: &str, is: impl Fn(&Value) -> bool) -> Value {
        loop {
            let line = self.lines.recv_timeout(Duration::from_secs(90)).unwrap_or_else(|_| panic!("no {kind}"));
            let v: Value = serde_json::from_str(&line).expect("a message");
            if v["type"] == kind && is(&v) {
                return v;
            }
        }
    }

    /// Killed, as by a crash: nothing is said, nothing is put in order.
    fn crash(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_window_previews_and_goes_back_after_a_restart_and_leaves_what_the_person_changed() {
    let p = Place::worked().await;
    let kept = String::from_utf8_lossy(&p.kept_bytes()).into_owned();
    assert!(kept.contains("one\n") && !kept.contains("TOKEN"), "a secret file is not among what is kept: {kept}");

    let mut d = Driver::start(&p);
    d.say(json!({"type": "rewind_preview", "q": 1, "key": "k1"}));
    let v = d.until("rewind_preview", |v| v["key"] == "k1");
    assert_eq!((&v["checkpoint"], &v["lost"]), (&json!(true), &json!([".env"])), "{v}");
    let expected = json!([{"path": "a.txt", "removed": false}, {"path": "made.txt", "removed": true},
        {"path": "mine.txt", "removed": false, "changed": true}]);
    assert_eq!(v["files"], expected);
    // The agent's changes are the session's still, each against what it was first.
    d.say(json!({"type": "changes"}));
    let changes = d.until("changes", |_| true);
    let a = changes["files"].as_array().and_then(|l| l.iter().find(|f| f["path"] == "a.txt")).expect("a.txt").clone();
    assert_eq!((&a["before"], &a["after"]), (&json!("one\n"), &json!("three\n")));
    d.say(json!({"type": "rewind", "q": 2, "what": "code"}));
    d.until("rewound", |_| true);
    assert_eq!((p.text("a.txt"), p.text("made.txt")), ("two\n".into(), "(none)".into()));
    d.crash();

    // What is left to go back to is there after a crash too.
    let mut d = Driver::start(&p);
    d.say(json!({"type": "rewind", "q": 1, "what": "both"}));
    let said = d.until("notice", |v| v["text"].as_str().is_some_and(|t| t.starts_with("Back to before")));
    let said = said["text"].as_str().unwrap_or("").to_string();
    assert!(
        said.contains("Put back a.txt.") && said.contains("changed since the agent wrote them: mine.txt"),
        "{said}"
    );
    assert!(
        said.contains(".env: it may hold secrets") && said.contains("What commands changed is not put back"),
        "{said}"
    );
    assert_eq!(
        (p.text("a.txt"), p.text("mine.txt"), p.text(".env")),
        ("one\n", "two, and mine\n", "TOKEN=two\n").owned()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_terminal_asks_before_it_writes_over_what_the_person_changed_then_goes_back() {
    let p = Place::worked().await;
    let program = Path::new(env!("CARGO_BIN_EXE_code-arena"));
    let folder = p.folder.path().display().to_string();
    let args: Vec<String> = ["chat", "/rewind 1", "-c", "-C", &folder].map(String::from).to_vec();
    let without = &["ARENA_MCP_URL", "CODE_ARENA_MODE"];
    let pty = ca_pty::Pty::spawn_without(program, &args, p.folder.path(), &p.env(), without, 200, 50).expect("pty");
    let mut reader = pty.reader().expect("reader");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || tx.send(String::from_utf8_lossy(&buf[..n]).into_owned()).is_err() {
                break;
            }
        }
    });
    let mut keys = pty.writer().expect("writer");
    let mut shown = String::new();
    let mut until = |what: &str| {
        let deadline = Instant::now() + Duration::from_secs(90);
        while !shown.contains(what) {
            assert!(Instant::now() < deadline, "{what}: {shown}");
            if let Ok(part) = rx.recv_timeout(Duration::from_millis(100)) {
                shown.push_str(&part);
            }
        }
    };
    until("Nothing is done yet");
    until("/rewind 1 overwrite puts them back too");
    assert_eq!((p.text("a.txt"), p.text("mine.txt")), ("three\n".into(), "two, and mine\n".into()));
    keys.write_all(b"/rewind 1 overwrite\r").and_then(|()| keys.flush()).expect("typed");
    until("Back to before question 1");
    assert_eq!((p.text("a.txt"), p.text("mine.txt"), p.text("made.txt")), ("one\n", "one\n", "(none)").owned());
    drop(pty);
}
