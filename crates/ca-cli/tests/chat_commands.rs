//! The terminal chat's own commands, as a person runs them: in a terminal of their own, against a scripted model.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

const FINDINGS: &str = r#"{"verdict": "comments", "summary": "One thing.", "findings": [{"path": "a.txt", "line": 1, "severity": "warning", "title": "Wrong-number", "why": "It was one."}]}"#;

/// Answers a review with its findings (after `slow`), and any other request with words; keeps every request.
struct Model {
    seen: Arc<Mutex<Vec<Value>>>,
    slow: Duration,
}

impl Respond for Model {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
        let text = body.to_string();
        let reviewing = text.contains("# You review code changes") || text.contains("# You check a code review");
        self.seen.lock().expect("seen").push(body);
        let says = if reviewing { format!("```json\n{FINDINGS}\n```") } else { "Noted-by-the-model.".into() };
        let event = json!({"choices": [{"delta": {"content": says}, "finish_reason": "stop"}]});
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
            .set_delay(if reviewing { self.slow } else { Duration::ZERO })
    }
}

async fn model(slow: Duration) -> (MockServer, Arc<Mutex<Vec<Value>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = MockServer::start().await;
    Mock::given(path("/v1/chat/completions")).respond_with(Model { seen: seen.clone(), slow }).mount(&server).await;
    Mock::given(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "qwen"}]})))
        .mount(&server)
        .await;
    (server, seen)
}

/// A chat in a terminal: what it showed so far, and its keys.
struct Chat {
    pty: ca_pty::Pty,
    keys: Box<dyn Write + Send>,
    rx: std::sync::mpsc::Receiver<String>,
    shown: String,
}

impl Chat {
    fn start(home: &Path, folder: &Path, gateway: &MockServer, first: &str) -> Chat {
        let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "tools.sandbox": "off",
            "memory.autoCapture": false});
        Chat::start_with(home, folder, gateway, first, &settings)
    }

    fn start_with(home: &Path, folder: &Path, gateway: &MockServer, first: &str, settings: &Value) -> Chat {
        let config = home.join("config");
        std::fs::create_dir_all(&config).expect("config");
        std::fs::write(config.join("settings.json"), settings.to_string()).expect("settings");
        let env: Vec<(String, String)> = [
            ("CODE_ARENA_HOME", home.display().to_string()),
            ("NO_COLOR", "1".into()),
            ("NO_PROXY", "127.0.0.1,localhost".into()),
            ("ARENA_URL", "http://127.0.0.1:9".into()),
            ("ARENA_API_KEY", "sk-test-only".into()),
            ("ARENA_PROJECT", "p-test".into()),
            ("ARENA_GATEWAY_URL", gateway.uri()),
            ("ARENA_MODEL", "qwen".into()),
            // One that says notices on the desktop itself, when they are set.
            ("TERM_PROGRAM", "WezTerm".into()),
            ("TMUX", String::new()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let args: Vec<String> = vec!["chat".into(), first.into(), "-C".into(), folder.display().to_string()];
        let program = Path::new(env!("CARGO_BIN_EXE_code-arena"));
        let others = &["ARENA_MCP_URL", "CODE_ARENA_MODE"];
        let pty = ca_pty::Pty::spawn_without(program, &args, folder, &env, others, 160, 40).expect("pty");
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

fn git(dir: &Path, args: &[&str]) {
    let o = std::process::Command::new("git").args(args).current_dir(dir).output().expect("git");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

fn repository() -> tempfile::TempDir {
    let d = tempfile::tempdir().expect("folder");
    git(d.path(), &["init", "-q", "-b", "main"]);
    git(d.path(), &["config", "user.email", "t@example.com"]);
    git(d.path(), &["config", "user.name", "T"]);
    std::fs::write(d.path().join("a.txt"), "one\n").expect("write");
    git(d.path(), &["add", "."]);
    git(d.path(), &["commit", "-qm", "a"]);
    std::fs::write(d.path().join("a.txt"), "two\n").expect("write");
    d
}

#[tokio::test(flavor = "multi_thread")]
async fn a_review_shows_its_findings_and_the_model_reads_them_with_the_next_message() {
    let (gateway, seen) = model(Duration::ZERO).await;
    let (home, folder) = (tempfile::tempdir().expect("home"), repository());
    let mut chat = Chat::start(home.path(), folder.path(), &gateway, "/review");
    chat.until("the finding", |s| s.contains("a.txt:1") && s.contains("Wrong-number") && s.contains("which to fix"));
    {
        let asked = seen.lock().expect("seen");
        assert_eq!(asked.len(), 2, "the reviewer, then the checker");
        let first = asked[0].to_string();
        assert!(first.contains("+two"), "the changes are in its task: {first}");
        for t in asked[0]["tools"].as_array().expect("tools") {
            let name = t["function"]["name"].as_str().unwrap_or_default();
            assert!(!["write_file", "edit_file", "run_shell"].contains(&name), "it only reads: {name}");
        }
    }
    chat.press(b"fix the first\r");
    chat.until("the answer", |s| s.contains("Noted-by-the-model."));
    let last = seen.lock().expect("seen").iter().map(Value::to_string).find(|t| t.contains("fix the first"));
    assert!(last.is_some_and(|t| t.contains("1. warning a.txt:1 Wrong-number")), "the findings go with it");
    chat.pty.stop();
}

/// A model of the list: its window, and whether it calls tools.
fn listed(id: &str, context: u64, tools: bool) -> Value {
    json!({"id": id, "model_name": id, "model_info": {"max_input_tokens": context, "supports_function_calling": tools}})
}

#[tokio::test(flavor = "multi_thread")]
async fn another_model_is_worked_with_in_its_own_window_from_the_next_message_and_so_is_a_list_that_changed() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let list = Arc::new(Mutex::new(vec![listed("qwen", 1_000_000, true), listed("small", 256_000, false)]));
    let gateway = MockServer::start().await;
    let answers = Model { seen: seen.clone(), slow: Duration::ZERO };
    Mock::given(path("/v1/chat/completions")).respond_with(answers).mount(&gateway).await;
    for of in ["/v1/models", "/v1/model/info"] {
        let says = list.clone();
        Mock::given(path(of))
            .respond_with(move |_: &Request| {
                ResponseTemplate::new(200).set_body_json(json!({"data": *says.lock().expect("list")}))
            })
            .mount(&gateway)
            .await;
    }
    let (home, folder) = (tempfile::tempdir().expect("home"), repository());
    let mut chat = Chat::start(home.path(), folder.path(), &gateway, "hello");
    chat.until("the answer", |s| s.contains("Noted-by-the-model.") && s.contains("compacts"));
    chat.press(b"/model small\r");
    chat.until("its window", |s| s.contains("The model is small.") && s.contains("small has a window of 256"));
    chat.shown.clear();
    chat.press(b"once more\r");
    chat.until("the answer", |s| s.contains("Noted-by-the-model.") && s.contains("compacts"));
    {
        let seen = seen.lock().expect("seen");
        let (first, last) = (&seen[0], seen.last().expect("asked"));
        assert_eq!((&first["model"], &last["model"]), (&json!("qwen"), &json!("small")));
        assert!(first["tools"].is_array(), "{first}");
    }
    // Served with another window meanwhile, and one more model there: the list shown is the session's too.
    *list.lock().expect("list") = vec![listed("small", 131_072, false), listed("new", 65_536, true)];
    chat.shown.clear();
    chat.press(b"/model\r");
    chat.until("the list", |s| s.contains("new") && s.contains("131") && s.contains("small has a window of 131"));
    // A name the session did not have: its window is asked for, not guessed.
    list.lock().expect("list").push(listed("newest", 512_000, true));
    chat.shown.clear();
    chat.press(b"/model newest\r");
    chat.until("its window", |s| s.contains("newest has a window of 512"));
    chat.pty.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_review_for_security_asks_for_those_faults_alone_and_says_it_is_no_scan() {
    let (gateway, seen) = model(Duration::ZERO).await;
    let (home, folder) = (tempfile::tempdir().expect("home"), repository());
    let mut chat = Chat::start(home.path(), folder.path(), &gateway, "/review security");
    chat.until("the finding", |s| {
        s.contains("for security faults") && s.contains("Wrong-number") && s.contains("not a scan")
    });
    chat.pty.stop();
    let asked = seen.lock().expect("seen");
    assert_eq!(asked.len(), 2, "the reviewer, then the checker");
    for (a, words) in
        asked.iter().zip(["# You review code changes for security", "# You check a code review for security"])
    {
        let a = a.to_string();
        assert!(a.contains(words) && a.contains("how, and what they would gain") && a.contains("+two"), "{a}");
    }
}

/// The key as a Unix terminal sends it; a Windows console makes an event of its own of it.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn ctrl_c_stops_a_review_and_the_chat_goes_on() {
    let (gateway, seen) = model(Duration::from_secs(300)).await;
    let (home, folder) = (tempfile::tempdir().expect("home"), repository());
    let mut chat = Chat::start(home.path(), folder.path(), &gateway, "/review");
    let asked = seen.clone();
    chat.until("the reviewer is asked", |_| !asked.lock().expect("seen").is_empty());
    chat.press(b"\x03");
    chat.until("stopped", |s| s.contains("The review was stopped."));
    chat.press(b"hello\r");
    chat.until("the chat goes on", |s| s.contains("Noted-by-the-model."));
    chat.pty.stop();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_message_stopped_while_its_page_is_not_read_yet_is_kept_as_stopped() {
    let (gateway, seen) = model(Duration::ZERO).await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let mut chat = Chat::start(home.path(), folder.path(), &gateway, "hello");
    chat.until("the answer", |s| s.contains("Noted-by-the-model.") && s.contains("compacts"));
    chat.pty.stop();
    // A hook of web_fetch's that takes its time: the page is not read before it has ended.
    let began = home.path().join("began");
    let hook = json!({"type": "command", "command": format!("touch '{}'; sleep 60", began.display())});
    let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "tools.sandbox": "off",
        "memory.autoCapture": false, "agent.mode": "yolo", "tools.webFetch": "native",
        "hooks": {"PreToolUse": [{"matcher": "web_fetch", "hooks": [hook]}]}});
    let mut chat = Chat::start_with(home.path(), folder.path(), &gateway, "read @https://docs.example/a", &settings);
    chat.until("the hook runs", |_| began.exists());
    chat.press(b"\x03");
    chat.until("stopped", |s| s.contains("What was said is kept."));
    chat.pty.stop();
    assert_eq!(seen.lock().expect("seen").len(), 1, "the model was asked nothing more");
    let store = ca_session::Store::open(&home.path().join("data").join("sessions.db")).expect("store");
    let folder = folder.path().canonicalize().expect("folder");
    let id = store.latest(&folder.display().to_string()).expect("read").expect("a session").id;
    let page = store.page(&id, 9, None).expect("page");
    let kept = page.messages.iter().find(|m| m.message.content.starts_with("read @https")).expect("kept");
    assert_eq!(store.details(&id, 0).expect("details")[&kept.seq]["ended"], "stopped");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_is_exported_from_the_chat_and_from_the_command_line_and_no_file_is_written_over() {
    let (gateway, seen) = model(Duration::ZERO).await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let mut chat = Chat::start(home.path(), folder.path(), &gateway, "say it");
    chat.until("the answer", |s| s.contains("Noted-by-the-model.") && s.contains("compacts"));
    chat.press(b"/export told.html\r");
    chat.until("exported", |s| s.contains("Exported to told.html"));
    chat.press(b"/export told.html\r");
    chat.until("refused", |s| s.contains("is there already"));
    // A file that could not be written ends nothing: the next message is answered.
    let before = seen.lock().expect("seen").len();
    chat.press(b"still here\r");
    chat.until("the chat goes on", |_| seen.lock().expect("seen").len() > before);
    chat.pty.stop();
    let html = std::fs::read_to_string(folder.path().join("told.html")).expect("the file");
    assert!(html.contains("say it") && html.contains("Noted-by-the-model.") && !html.contains("<script"), "{html}");

    let out = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_code-arena"))
            .env("CODE_ARENA_HOME", home.path())
            .env("NO_COLOR", "1")
            .arg("-C")
            .arg(folder.path())
            .arg("export")
            .args(args)
            .output()
            .expect("runs")
    };
    let md = out(&["--markdown"]);
    let text = String::from_utf8_lossy(&md.stdout).into_owned();
    assert!(md.status.success() && text.contains("## You\n\nsay it"), "{text}");
    let file = folder.path().join("told.html").display().to_string();
    assert!(!out(&["--html", "--out", &file]).status.success(), "it is there already");
    assert!(out(&["--html", "--out", &file, "--force"]).status.success());
}

/// The sub-agent was asked first, with the skill's words, and the session's agent read its report and not them.
fn forked(seen: &Mutex<Vec<Value>>) {
    let asked: Vec<String> = seen.lock().expect("seen").iter().map(Value::to_string).collect();
    assert_eq!(asked.len(), 2, "the sub-agent, then the session's agent");
    assert!(asked[0].contains("# You are a sub-agent") && asked[0].contains("THE-STEPS for it"), "{}", asked[0]);
    assert!(asked[1].contains("reports (the skill look, ") && !asked[1].contains("THE-STEPS"), "{}", asked[1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_typed_skill_with_context_fork_runs_in_a_sub_agent_in_the_chat_and_in_a_run_with_no_chat() {
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let at = home.path().join("config/skills/look");
    std::fs::create_dir_all(&at).expect("skill");
    std::fs::write(at.join("SKILL.md"), "---\nname: look\ndescription: Looks\ncontext: fork\n---\nTHE-STEPS for $1.\n")
        .expect("skill");
    let (gateway, seen) = model(Duration::ZERO).await;
    let mut chat = Chat::start(home.path(), folder.path(), &gateway, "/look it");
    chat.until("the answer", |s| s.contains("Noted-by-the-model.") && s.contains("compacts"));
    chat.pty.stop();
    forked(&seen);

    let (gateway, seen) = model(Duration::ZERO).await;
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_code-arena"))
        .env("CODE_ARENA_HOME", home.path())
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env("ARENA_URL", "http://127.0.0.1:9")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway.uri())
        .env("ARENA_MODEL", "qwen")
        .env_remove("ARENA_MCP_URL")
        .env_remove("CODE_ARENA_MODE")
        .arg("-C")
        .arg(folder.path())
        .args(["-p", "/look it"])
        .stdin(std::process::Stdio::null())
        .output()
        .expect("runs");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    forked(&seen);
}

/// Answers "wait" once the test lets it go on, and anything else at once. It counts what it holds: the server's own list
/// of requests cannot be read while one is held.
#[cfg(unix)]
#[derive(Clone, Default)]
struct Held {
    go: Arc<std::sync::atomic::AtomicBool>,
    came: Arc<std::sync::atomic::AtomicUsize>,
}

#[cfg(unix)]
impl Held {
    fn let_go(&self, go: bool) {
        self.go.store(go, std::sync::atomic::Ordering::SeqCst);
    }

    /// Waits until this many were held.
    async fn until(&self, most: usize) {
        let end = Instant::now() + Duration::from_secs(60);
        while self.came.load(std::sync::atomic::Ordering::SeqCst) < most {
            assert!(Instant::now() < end, "turn {most} begins");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

#[cfg(unix)]
impl Respond for Held {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let end = Instant::now() + Duration::from_secs(60);
        let held = String::from_utf8_lossy(&r.body).contains("wait-for-it");
        if held {
            self.came.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        while held && !self.go.load(std::sync::atomic::Ordering::SeqCst) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        let event = json!({"choices": [{"delta": {"content": "Noted-by-the-model."}, "finish_reason": "stop"}]});
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

/// The terminal's own words for a notice, and for coming to the front: a Windows console passes neither on.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_turn_that_ends_while_the_terminal_is_behind_is_told_on_the_desktop_and_one_watched_is_not() {
    let held = Held::default();
    let server = MockServer::start().await;
    Mock::given(path("/v1/chat/completions")).respond_with(held.clone()).mount(&server).await;
    let (home, folder) = (tempfile::tempdir().expect("home"), tempfile::tempdir().expect("folder"));
    let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "tools.sandbox": "off",
        "memory.autoCapture": false, "notify.desktop": true, "notify.afterSeconds": 0});
    let mut chat = Chat::start_with(home.path(), folder.path(), &server, "hello", &settings);
    chat.until("the answer", |s| s.contains("Noted-by-the-model.") && s.contains("compacts"));
    assert!(chat.shown.contains("\u{1b}[?1004h"), "the terminal is asked to say when it is in front");
    chat.press(b"wait-for-it\r");
    held.until(1).await;
    assert!(!chat.shown.contains("\u{1b}]9;"), "the first was watched");
    // Nothing is shown of the terminal going behind, so the chat is given a while to read it.
    chat.press(b"\x1b[O");
    tokio::time::sleep(Duration::from_secs(2)).await;
    held.let_go(true);
    let name = folder.path().file_name().expect("name").to_string_lossy().into_owned();
    let notice = format!("\u{1b}]9;Code Arena: Done: {name} (");
    chat.until("the notice", |s| s.contains(&notice));

    // A command typed meanwhile runs at the turn's end and starts no other turn: the run is told of all the same.
    held.let_go(false);
    chat.press(b"wait-for-it again\r");
    held.until(2).await;
    chat.press(b"/help\r");
    chat.until("it is kept", |s| s.contains("/help runs when the turn ends."));
    chat.press(b"\x1b[O");
    tokio::time::sleep(Duration::from_secs(2)).await;
    held.let_go(true);
    chat.until("the second notice", |s| s.matches(&notice).count() == 2);
    chat.pty.stop();
}
