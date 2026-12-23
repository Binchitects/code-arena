//! A turn Code Arena was killed during: the terminal chat and the editors' driver offer to go on with it, ask the model
//! nothing until the person says so, and go on with it once.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

struct Kill(Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What the session is asked while a pull request is watched and a check of it failed.
const FIX: &str = "(Code Arena) A check of pull request 7 failed: \"test\". Fix it.";

/// What the session is asked by `/resolve`.
const RESOLVE: &str = "Resolve the conflicts of the merge in these files.\n- \"a.txt\": conflicts at line 1";

/// A model whose first answer never comes, and which then says the same each time. Told to fix a check, it pushes first;
/// told to resolve a conflict, it stages first.
struct Model(AtomicUsize);

impl Respond for Model {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let n = self.0.fetch_add(1, Ordering::SeqCst);
        if n == 0 {
            return ResponseTemplate::new(200).set_delay(Duration::from_secs(600));
        }
        let body = String::from_utf8_lossy(&r.body);
        let first = [("(Code Arena) A check of", "git push"), ("Resolve the conflicts of the", "git add a.txt")];
        let event = if let Some((_, command)) = first.iter().find(|(asked, _)| n == 1 && body.contains(asked)) {
            let push = json!({"command": command}).to_string();
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "p1", "function":
                {"name": "run_shell", "arguments": push}}]}, "finish_reason": "tool_calls"}]})
        } else {
            json!({"choices": [{"delta": {"content": "Went-on."}, "finish_reason": "stop"}]})
        };
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

struct Place {
    home: tempfile::TempDir,
    folder: tempfile::TempDir,
    gateway: MockServer,
}

impl Place {
    fn env(&self) -> Vec<(&'static str, String)> {
        vec![
            ("CODE_ARENA_HOME", self.home.path().display().to_string()),
            ("NO_COLOR", "1".into()),
            ("NO_PROXY", "127.0.0.1,localhost".into()),
            ("ARENA_URL", "http://127.0.0.1:9".into()),
            ("ARENA_API_KEY", "sk-test-only".into()),
            ("ARENA_PROJECT", "p-test".into()),
            ("ARENA_GATEWAY_URL", self.gateway.uri()),
            ("ARENA_MODEL", "qwen".into()),
        ]
    }

    fn command(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
        c.env_remove("ARENA_MCP_URL").env_remove("CODE_ARENA_MODE").envs(self.env());
        c
    }

    async fn asked(&self) -> Vec<String> {
        let all = self.gateway.received_requests().await.expect("kept");
        let chats = all.iter().filter(|r| r.url.path() == "/v1/chat/completions");
        chats.map(|r| String::from_utf8_lossy(&r.body).into_owned()).collect()
    }

    /// A session whose only turn was killed as the model was to answer, and its id.
    async fn cut_off(task: &str) -> (Place, String) {
        let home = tempfile::tempdir().expect("home");
        let config = home.path().join("config");
        std::fs::create_dir_all(&config).expect("config");
        let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "tools.sandbox": "off",
            "memory.autoCapture": false, "arena.syncChats": false});
        std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
        let gateway = MockServer::start().await;
        Mock::given(path("/v1/chat/completions")).respond_with(Model(AtomicUsize::new(0))).mount(&gateway).await;
        Mock::given(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "qwen"}]})))
            .mount(&gateway)
            .await;
        let p = Place { home, folder: tempfile::tempdir().expect("folder"), gateway };
        let mut first = p.command();
        first.args(["-p", task, "--output", "stream-json", "-C"]).arg(p.folder.path());
        let mut run = Kill(first.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("starts"));
        let mut lines = BufReader::new(run.0.stdout.take().expect("stdout")).lines();
        let session = loop {
            let l = lines.next().expect("its first line").expect("read");
            let v: Value = serde_json::from_str(&l).expect("json");
            if let Some(s) = v["session"].as_str() {
                break s.to_string();
            }
        };
        let by = Instant::now() + Duration::from_secs(60);
        while p.asked().await.is_empty() {
            assert!(Instant::now() < by, "the model was not asked");
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        drop(run);
        (p, session)
    }
}

/// A chat in a terminal: what it showed so far, and its keys.
struct Chat {
    pty: ca_pty::Pty,
    keys: Box<dyn Write + Send>,
    rx: std::sync::mpsc::Receiver<String>,
    shown: String,
}

impl Chat {
    fn start(p: &Place, session: &str) -> Chat {
        let env: Vec<(String, String)> = p.env().into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        let args = ["--resume", session, "-C", &p.folder.path().display().to_string()].map(String::from);
        let program = Path::new(env!("CARGO_BIN_EXE_code-arena"));
        let others = &["ARENA_MCP_URL", "CODE_ARENA_MODE"];
        let pty = ca_pty::Pty::spawn_without(program, &args, p.folder.path(), &env, others, 160, 40).expect("pty");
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
        let keys = pty.writer().expect("writer");
        Chat { pty, keys, rx, shown: String::new() }
    }

    fn press(&mut self, keys: &[u8]) {
        self.keys.write_all(keys).and_then(|()| self.keys.flush()).expect("typed");
    }

    /// Waits until `is` holds of what is shown, 90 s at most.
    fn until(&mut self, what: &str, is: impl Fn(&str) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(90);
        while !is(&self.shown) {
            assert!(Instant::now() < deadline, "{what}: {}", self.shown);
            if let Ok(part) = self.rx.recv_timeout(Duration::from_millis(100)) {
                self.shown.push_str(&part);
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_terminal_chat_offers_to_go_on_and_does_when_asked() {
    let (p, session) = Place::cut_off("tidy up the shed").await;
    let mut chat = Chat::start(&p, &session);
    chat.until("the offer", |s| s.contains("/continue goes on with it"));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(p.asked().await.len(), 1, "nothing goes on unasked");
    chat.press(b"/continue\r");
    chat.until("the answer", |s| s.contains("Went-on."));
    let asked = p.asked().await;
    assert!(asked[1].contains("was cut off") && asked[1].contains("tidy up the shed"), "{}", asked[1]);
    chat.press(b"/continue\r");
    chat.until("that nothing is left", |s| s.contains("Nothing to go on with"));
    chat.pty.stop();
}

/// The editors' driver on the session, and what it says.
fn driver(p: &Place, session: &str, mode: &str) -> (Kill, std::process::ChildStdin, std::sync::mpsc::Receiver<Value>) {
    let mut ide = p.command();
    ide.env("CODE_ARENA_MODE", mode);
    ide.args(["ide", "--stdio", "--client", "vscode", "--resume", session, "-C"]).arg(p.folder.path());
    let mut ide = ide.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("starts");
    let (mut say, out) = (ide.stdin.take().expect("stdin"), ide.stdout.take().expect("stdout"));
    let (tx, rx) = std::sync::mpsc::channel::<Value>();
    std::thread::spawn(move || {
        for l in BufReader::new(out).lines().map_while(Result::ok) {
            if tx.send(serde_json::from_str(&l).expect("a message")).is_err() {
                break;
            }
        }
    });
    let ours = json!({"type": "remote_hello", "protocol": 2, "version": env!("CARGO_PKG_VERSION"),
        "client": "vscode", "can": []});
    writeln!(say, "{ours}").expect("said");
    writeln!(say, "{}", json!({"type": "hello"})).expect("said");
    (Kill(ide), say, rx)
}

/// The next of what it says that is so.
fn until(rx: &std::sync::mpsc::Receiver<Value>, what: &str, is: impl Fn(&Value) -> bool) -> Value {
    loop {
        let v = rx.recv_timeout(Duration::from_secs(60)).unwrap_or_else(|_| panic!("no {what}"));
        if is(&v) {
            return v;
        }
    }
}

/// While a failed check is fixed nothing is sent unasked, whatever lets it. The fix that a crash cut off is still one,
/// though the watch that began it is gone.
#[tokio::test(flavor = "multi_thread")]
async fn a_fix_of_a_failed_check_that_is_gone_on_with_still_pushes_nothing_by_itself() {
    let (p, session) = Place::cut_off(FIX).await;
    let (_ide, mut say, rx) = driver(&p, &session, "yolo");
    until(&rx, "offer", |v| v["type"] == "tasks" && v["interrupted"] == true);
    writeln!(say, "{}", json!({"type": "turn_continue"})).expect("said");
    let by = Instant::now() + Duration::from_secs(60);
    while p.asked().await.len() < 3 {
        assert!(Instant::now() < by, "the turn did not go on");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let told = p.asked().await[2].clone();
    assert!(told.contains("nothing is sent from here while a failed check is being fixed"), "{told}");
}

fn git(dir: &Path, args: &[&str]) -> String {
    let me = ["-c", "user.name=T", "-c", "user.email=t@example.com"];
    let o = Command::new("git").args(me).args(args).current_dir(dir).output().expect("git");
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// A merge in conflict over `a.txt`.
fn in_conflict(dir: &Path) {
    let commit = |text: &str| {
        std::fs::write(dir.join("a.txt"), text).expect("write");
        git(dir, &["add", "."]);
        git(dir, &["commit", "-qm", text.trim()]);
    };
    git(dir, &["init", "-q", "-b", "main"]);
    commit("base\n");
    git(dir, &["checkout", "-qb", "feature"]);
    commit("theirs\n");
    git(dir, &["checkout", "-q", "main"]);
    commit("ours\n");
    git(dir, &["merge", "-q", "feature"]);
    assert!(!git(dir, &["ls-files", "-u"]).is_empty(), "in conflict");
}

/// The person stages what `/resolve` had resolved, also in the turn that goes on with one a crash cut off.
#[tokio::test(flavor = "multi_thread")]
async fn a_resolving_that_is_gone_on_with_still_stages_nothing_by_itself() {
    // In the terminal's chat, and in the editors' driver.
    for terminal in [true, false] {
        let (p, session) = Place::cut_off(RESOLVE).await;
        in_conflict(p.folder.path());
        if terminal {
            let mut chat = Chat::start(&p, &session);
            chat.until("the offer", |s| s.contains("/continue goes on with it"));
            chat.press(b"/mode yolo\r");
            chat.press(b"/continue\r");
            chat.until("how to finish", |s| s.contains("git merge --abort"));
            chat.pty.stop();
        } else {
            let (_ide, mut say, rx) = driver(&p, &session, "yolo");
            until(&rx, "offer", |v| v["type"] == "tasks" && v["interrupted"] == true);
            writeln!(say, "{}", json!({"type": "turn_continue"})).expect("said");
            until(&rx, "how to finish", |v| v["text"].as_str().is_some_and(|t| t.contains("git merge --abort")));
        }
        let told = p.asked().await[2].clone();
        assert!(told.contains("the person stages and finishes what is in conflict"), "{told}");
        assert!(!git(p.folder.path(), &["ls-files", "-u"]).is_empty(), "still to be staged");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_editors_driver_offers_to_go_on_and_does_when_asked() {
    let (p, session) = Place::cut_off("tidy up the shed").await;
    let (_ide, mut say, rx) = driver(&p, &session, "ask");
    until(&rx, "offer", |v| v["type"] == "tasks" && v["interrupted"] == true);
    assert_eq!(p.asked().await.len(), 1, "nothing goes on unasked");
    writeln!(say, "{}", json!({"type": "turn_continue"})).expect("said");
    until(&rx, "end of the offer", |v| v["type"] == "tasks" && v["interrupted"].is_null());
    let by = Instant::now() + Duration::from_secs(60);
    while p.asked().await.len() < 2 {
        assert!(Instant::now() < by, "the turn did not go on");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert!(p.asked().await[1].contains("was cut off"));
    until(&rx, "end of the turn", |v| v["type"] == "state" && v["running"] == false || v["type"] == "turn_end");
    writeln!(say, "{}", json!({"type": "turn_continue"})).expect("said");
    let v = until(&rx, "refusal", |v| v["type"] == "turn_continue");
    assert!(v["error"].as_str().is_some_and(|e| e.contains("Nothing to go on with")), "{v}");
}
