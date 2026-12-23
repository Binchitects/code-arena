//! `/pr` against the program as people run it: in a terminal, from a page, and in a run that nobody sits at. The forge is
//! a stand-in `gh`, and the remote a bare repository on this disk which git reaches in place of github.com.

use std::ffi::OsString;
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

#[allow(dead_code)]
#[path = "../src/forge/fake.rs"]
mod fake;
use fake::{Asked, Fake, git, git_says};

/// A home, a folder on `feature` two commits past `main`, its remote, and a forge.
struct World {
    dir: tempfile::TempDir,
    gh: Fake,
    model: MockServer,
    /// What the model was told last and what it answered, a line for each call.
    exchanges: Arc<Mutex<Vec<String>>>,
}

/// A test that fails says what the forge and the model were asked and answered, and how the repositories stand.
impl Drop for World {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        let model = self.exchanges.lock().map(|e| e.join("\n  ")).unwrap_or_default();
        eprintln!("{}\nThe model was told, and answered:\n  {model}", self.gh.told());
        for (folder, args) in [
            (self.work(), &["rev-parse", "--show-toplevel"][..]),
            (self.work(), &["status", "--short", "--branch"]),
            (self.work(), &["log", "--all", "--oneline", "--decorate", "-9"]),
            (self.bare(), &["for-each-ref"]),
        ] {
            eprintln!("git {} in {}:\n{}", args.join(" "), folder.display(), git_says(&folder, args));
        }
    }
}

fn slashes(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

impl World {
    async fn new() -> World {
        let dir = tempfile::tempdir().expect("temp");
        let exchanges = Arc::<Mutex<Vec<String>>>::default();
        let w = World { dir, gh: Fake::new("gh"), model: MockServer::start().await, exchanges: exchanges.clone() };
        // A model that writes the text by the tool it is given for it, and otherwise says a word.
        Mock::given(path("/v1/chat/completions")).respond_with(Writes(exchanges)).mount(&w.model).await;
        Mock::given(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "qwen"}]})))
            .mount(&w.model)
            .await;
        for d in [w.work(), w.bare(), w.home().join("config"), w.home().join("data")] {
            std::fs::create_dir_all(d).expect("folder");
        }
        let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
            "tools.sandbox": "off", "memory.autoCapture": false});
        std::fs::write(w.home().join("config/settings.json"), settings.to_string()).expect("settings");
        std::fs::write(w.home().join("config/credentials.json"), "{}").expect("credentials");
        let work = w.work();
        assert!(git(&w.bare(), &["init", "-q", "--bare"]));
        assert!(git(&work, &["init", "-q"]) && git(&work, &["checkout", "-q", "-b", "main"]));
        w.commit("a.txt", "one");
        let key = format!("url.{}/.insteadOf", slashes(&w.dir.path().join("forge")));
        assert!(git(&work, &["config", &key, "https://me:s3cret@github.com/"]));
        assert!(git(&work, &["remote", "add", "origin", "https://me:s3cret@github.com/o/r.git"]));
        assert!(git(&work, &["push", "-q", "origin", "main"]));
        assert!(git(&work, &["checkout", "-q", "-b", "feature"]));
        w.commit("b.txt", "feat: two");
        w.commit("c.txt", "feat: three");
        w.gh.says(Asked::Repo, json!({"full_name": "o/r", "default_branch": "main"}));
        w.gh.says(Asked::Branch, json!({"commit": {"sha": git_says(&work, &["rev-parse", "main"])}}));
        w.gh.says(Asked::Open, json!([]));
        w.gh.says(Asked::Create, json!({"number": 7, "html_url": "https://github.com/o/r/pull/7", "draft": true}));
        w
    }

    fn work(&self) -> PathBuf {
        self.dir.path().join("work")
    }

    fn bare(&self) -> PathBuf {
        self.dir.path().join("forge/o/r.git")
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn commit(&self, file: &str, message: &str) {
        std::fs::write(self.work().join(file), message).expect("file");
        assert!(git(&self.work(), &["add", file]) && git(&self.work(), &["commit", "-q", "-m", message]));
    }

    /// Its own programs, the stand-in first, and nothing of this machine's Arena.
    fn env(&self) -> Vec<(String, String)> {
        let mut path: Vec<PathBuf> = std::env::split_paths(&self.gh.path()).collect();
        path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
        let path: OsString = std::env::join_paths(path).expect("path");
        [
            ("PATH", path.to_string_lossy().into_owned()),
            ("CODE_ARENA_HOME", self.home().display().to_string()),
            ("NO_COLOR", "1".into()),
            ("NO_PROXY", "127.0.0.1,localhost".into()),
            ("ARENA_URL", "http://127.0.0.1:9".into()),
            ("ARENA_API_KEY", "sk-test-only".into()),
            ("ARENA_PROJECT", "p-test".into()),
            ("ARENA_GATEWAY_URL", self.model.uri()),
            ("ARENA_MODEL", "qwen".into()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect()
    }

    fn program(&self) -> std::process::Command {
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_code-arena"));
        c.envs(self.env()).env_remove("ARENA_MCP_URL").env_remove("CODE_ARENA_MODE");
        c
    }

    /// The commit `feature` is at on the remote (empty: it is not there).
    fn there(&self) -> String {
        git_says(&self.bare(), &["for-each-ref", "--format=%(objectname)", "refs/heads/feature"])
    }

    /// Settings beside those every test has.
    fn set(&self, more: Value) {
        let file = self.home().join("config/settings.json");
        let mut all: Value = serde_json::from_slice(&std::fs::read(&file).expect("settings")).expect("json");
        for (k, v) in more.as_object().expect("an object") {
            all[k] = v.clone();
        }
        std::fs::write(file, all.to_string()).expect("settings");
    }

    fn trust(&self) {
        let root = std::fs::canonicalize(self.work()).expect("real");
        let folders = json!({"folders": {root.display().to_string(): true}});
        std::fs::write(self.home().join("data/trust.json"), folders.to_string()).expect("trust");
    }

    /// Nothing the program kept holds the remote's password.
    fn kept_no_secret(&self) {
        let mut folders = vec![self.home()];
        while let Some(d) = folders.pop() {
            for e in std::fs::read_dir(d).expect("read").flatten() {
                if e.path().is_dir() {
                    folders.push(e.path());
                } else if let Ok(bytes) = std::fs::read(e.path()) {
                    assert!(!String::from_utf8_lossy(&bytes).contains("s3cret"), "{}", e.path().display());
                }
            }
        }
    }
}

struct Writes(Arc<Mutex<Vec<String>>>);

impl wiremock::Respond for Writes {
    fn respond(&self, r: &wiremock::Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
        let writes =
            body["tools"].as_array().is_some_and(|t| t.iter().any(|t| t["function"]["name"] == "pull_request"));
        let event = if writes {
            assert!(body.to_string().contains("feat: three"), "the commits are in what it reads");
            assert!(!body.to_string().contains("s3cret"));
            let args = json!({"title": "feat: two and three", "body": "Written-by-the-model."}).to_string();
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c1", "type": "function",
                "function": {"name": "pull_request", "arguments": args}}]}, "finish_reason": "tool_calls"}]})
        } else if last_said(&body).contains("failed: \\\"elsewhere\\\".") {
            // It leaves the branch, and changes a file there.
            let run = "git switch -q -c other && echo two > mended.txt";
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "s1", "type": "function",
                "function": {"name": "run_shell", "arguments": json!({"command": run}).to_string()}},
                {"index": 1, "id": "s2", "type": "function", "function": {"name": "write_file",
                "arguments": json!({"path": "other.txt", "content": "two"}).to_string()}}]},
                "finish_reason": "tool_calls"}]})
        } else if last_said(&body).contains("fetch-please") {
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "f1", "type": "function",
                "function": {"name": "run_shell", "arguments": json!({"command": "git fetch -q origin"}).to_string()}}]},
                "finish_reason": "tool_calls"}]})
        } else if asks_for_the_fix(&body) {
            // It writes a file, and tries to push by itself, which is the person's to allow.
            let call = |index: u32, name: &str, args: Value| {
                json!({"index": index, "id": format!("w{index}"), "type": "function",
                    "function": {"name": name, "arguments": args.to_string()}})
            };
            let calls = json!([
                call(0, "write_file", json!({"path": "mended.txt", "content": "two"})),
                call(1, "run_shell", json!({"command": "git push -q origin HEAD:refs/heads/by-itself"})),
            ]);
            json!({"choices": [{"delta": {"tool_calls": calls}, "finish_reason": "tool_calls"}]})
        } else {
            json!({"choices": [{"delta": {"content": "A-word."}, "finish_reason": "stop"}]})
        };
        if let Ok(mut e) = self.0.lock() {
            e.push(format!("{} -> {}", last_said(&body), event["choices"][0]["delta"]));
        }
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

/// The last thing said to the model, as JSON writes it.
fn last_said(body: &Value) -> String {
    body["messages"].as_array().and_then(|m| m.last()).map(|m| m["content"].to_string()).unwrap_or_default()
}

/// Whether the last thing said is a failed check, whose log is given: it is answered with a change of the file.
fn asks_for_the_fix(body: &Value) -> bool {
    let last = last_said(body);
    last.contains("(Code Arena) A check of pull request #7 failed: \\\"test\\\".")
        && last.contains("| error: two is broken")
}

fn json(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap_or_default()
}

/// The bytes a terminal shows, and what is waited for in them.
struct Screen {
    shown: String,
    rx: std::sync::mpsc::Receiver<String>,
}

impl Screen {
    fn of(mut reader: Box<dyn Read + std::marker::Send>) -> Screen {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || tx.send(String::from_utf8_lossy(&buf[..n]).into_owned()).is_err() {
                    break;
                }
            }
        });
        Screen { shown: String::new(), rx }
    }

    fn until(&mut self, what: &str) {
        let deadline = Instant::now() + Duration::from_secs(90);
        while !self.shown.contains(what) {
            assert!(Instant::now() < deadline, "{what}: {}", self.shown);
            if let Ok(part) = self.rx.recv_timeout(Duration::from_millis(100)) {
                self.shown.push_str(&part);
            }
        }
    }
}

impl World {
    /// The branch is on the remote and its request is open, with a check that failed.
    fn failing(&self) {
        assert!(
            git(&self.work(), &["config", "user.name", "t"]) && git(&self.work(), &["config", "user.email", "t@t"])
        );
        assert!(git(&self.work(), &["push", "-q", "origin", "feature"]));
        let head = self.there();
        self.gh.says(
            Asked::Open,
            json!([{"number": 7, "html_url": "https://github.com/o/r/pull/7",
                "head": {"ref": "feature", "repo": {"full_name": "o/r"}}}]),
        );
        let run = json!({"id": 11, "name": "test", "status": "completed", "conclusion": "failure",
            "app": {"slug": "github-actions"}});
        self.gh.answers("/check-runs", &json!({"check_runs": [run]}).to_string());
        self.gh.answers("/status", r#"{"statuses": []}"#);
        self.gh.answers("/actions/jobs/11/logs", "error: two is broken\n");
        self.gh.answers("/pulls/7", &json!({"state": "open", "head": {"sha": head}}).to_string());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn in_the_terminal_a_failed_check_is_fixed_and_the_push_waits_for_a_yes_while_the_chat_goes_on() {
    let w = World::new().await;
    w.failing();
    let was = w.there();
    // A terminal that says notices on the desktop itself.
    w.set(json!({"notify.desktop": true, "notify.afterSeconds": 0}));
    let mut env = w.env();
    env.extend([("TERM_PROGRAM".into(), "WezTerm".into()), ("TMUX".into(), String::new())]);
    let args: Vec<String> = ["chat", "!echo by-the-person", "--mode", "yolo", "-C"]
        .iter()
        .map(|s| s.to_string())
        .chain([w.work().display().to_string()])
        .collect();
    let program = Path::new(env!("CARGO_BIN_EXE_code-arena"));
    let others = &["ARENA_MCP_URL", "CODE_ARENA_MODE"];
    let mut pty = ca_pty::Pty::spawn_without(program, &args, &w.work(), &env, others, 200, 60).expect("pty");
    let (mut screen, mut keys) = (Screen::of(pty.reader().expect("reader")), pty.writer().expect("writer"));
    let mut types = |line: &str| keys.write_all(line.as_bytes()).and_then(|()| keys.flush()).expect("typed");
    // What a command of the person's printed is for their next words, not for the turn of the failure.
    screen.until("by-the-person\r\n");
    types("/pr watch\r");
    screen.until("What fails is given to the agent, 3 times at most");
    // The terminal goes behind. A Windows console passes that on to nobody.
    if cfg!(unix) {
        types("\x1b[O");
    }
    screen.until("Failed: test. The agent looks into it (fix 1 of 3).");
    screen.until("Push the fix to pull request #7?");
    screen.until("/pr yes pushes it");
    assert_eq!(w.there(), was, "asked in yolo too, and nothing pushed");
    if cfg!(unix) {
        // However soon the question came after it went behind, it waits on until they are seen to be away.
        screen.until("\x1b]9;Code Arena: Waits for you: work (");
        assert!(
            !screen.shown.contains("Code Arena: Done"),
            "the turn's end is not told of beside it: {}",
            screen.shown
        );
    }
    let by_itself = git_says(&w.bare(), &["for-each-ref", "refs/heads/by-itself"]);
    assert_eq!(by_itself, "", "the agent's own push is refused: {}", screen.shown);
    let asked: Vec<Value> = w.model.received_requests().await.expect("kept").iter().map(|r| json(&r.body)).collect();
    let told = asked.iter().flat_map(|b| b["messages"].as_array().cloned().unwrap_or_default());
    let told: Vec<Value> = told.filter(|m| m["tool_call_id"] == "w1").collect();
    assert!(
        told.iter().any(|m| m["content"]
            .as_str()
            .is_some_and(|c| c.contains("nothing is sent from here while a failed check is being fixed"))),
        "{told:?}"
    );
    // The question does not hold the chat.
    screen.shown.clear();
    types("hello\r");
    screen.until("A-word.");
    let with_theirs = async || {
        w.model.received_requests().await.expect("kept").iter().any(|r| {
            let said = last_said(&json(&r.body));
            said.contains("I ran `echo by-the-person` myself") && said.contains("hello")
        })
    };
    // Asked for and not looked up once: a terminal may draw the answer before this one again.
    let late = Instant::now() + Duration::from_secs(90);
    while !with_theirs().await {
        assert!(Instant::now() < late, "the output goes with their next words: {}", screen.shown);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(w.there(), was);
    types("/pr yes\r");
    screen.until("Its checks are watched.");
    let pushed = w.there();
    assert_eq!(pushed, git_says(&w.work(), &["rev-parse", "HEAD"]));
    assert_eq!(git_says(&w.work(), &["show", "--format=", "--name-only", &pushed]), "mended.txt");
    types("/pr watch\r");
    screen.until("/pr stop ends the watch.");
    types("/pr stop\r");
    screen.until("The watch has ended. Nothing more is pushed.");
    pty.stop();
    assert!(!screen.shown.contains("s3cret"), "{}", screen.shown);
    w.kept_no_secret();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fix_on_a_branch_that_is_not_the_requests_is_committed_nowhere() {
    let w = World::new().await;
    w.failing();
    let run = json!({"id": 11, "name": "elsewhere", "status": "completed", "conclusion": "failure"});
    w.gh.answers("/check-runs", &json!({"check_runs": [run]}).to_string());
    w.trust();
    let was = w.there();
    let (_child, url) = ide(&w);
    let mut one = page(&url).await;
    until(&mut one, |v| v["type"] == "state").await;
    say(&mut one, json!({"type": "send", "text": "/pr watch"})).await;
    let end = until(&mut one, |v| v["type"] == "pr_watch" && v["state"] == "ended").await;
    let said = end["said"].as_str().unwrap_or_default();
    assert!(said.contains("feature is not checked out any more"), "{end}");
    assert_eq!(git_says(&w.work(), &["symbolic-ref", "--short", "HEAD"]), "other");
    assert_eq!((git_says(&w.work(), &["rev-parse", "HEAD"]), w.there()), (was.clone(), was));
    assert!(w.work().join("other.txt").is_file(), "what was changed is still there");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_watch_in_a_run_nobody_sits_at_says_that_it_needs_a_chat() {
    let w = World::new().await;
    w.failing();
    let o = w.program().args(["-p", "/pr watch", "--mode", "yolo", "-C"]).arg(w.work()).output().expect("runs");
    let said = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(1), "{said}");
    assert!(said.contains("needs an open chat") && said.contains("Nothing was done"), "{said}");
    assert!(w.gh.calls().is_empty(), "nothing is waited for");
}

#[tokio::test(flavor = "multi_thread")]
async fn in_the_terminal_it_is_asked_even_in_yolo_and_opened_with_the_words_as_changed() {
    let w = World::new().await;
    let args: Vec<String> = ["chat", "/pr", "--mode", "yolo", "-C"]
        .iter()
        .map(|s| s.to_string())
        .chain([w.work().display().to_string()])
        .collect();
    let program = Path::new(env!("CARGO_BIN_EXE_code-arena"));
    let others = &["ARENA_MCP_URL", "CODE_ARENA_MODE"];
    let mut pty = ca_pty::Pty::spawn_without(program, &args, &w.work(), &w.env(), others, 160, 60).expect("pty");
    let (mut reader, mut keys) = (pty.reader().expect("reader"), pty.writer().expect("writer"));
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || tx.send(String::from_utf8_lossy(&buf[..n]).into_owned()).is_err() {
                break;
            }
        }
    });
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
    until("Written-by-the-model.");
    until("yes opens it");
    assert_eq!((w.there(), w.gh.posted()), (String::new(), None), "asked, and nothing sent");
    keys.write_all(b"title fix: my-own-title\r").and_then(|()| keys.flush()).expect("typed");
    until("Title: fix: my-own-title");
    keys.write_all(b"yes\r").and_then(|()| keys.flush()).expect("typed");
    until("https://github.com/o/r/pull/7");
    pty.stop();
    assert!(!shown.contains("s3cret"), "{shown}");
    assert_eq!(w.there(), git_says(&w.work(), &["rev-parse", "HEAD"]));
    let sent = w.gh.posted().expect("sent");
    assert_eq!((&sent["title"], &sent["draft"]), (&json!("fix: my-own-title"), &json!(true)));
    w.kept_no_secret();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_nobody_sits_at_says_what_it_would_do_and_fails() {
    let w = World::new().await;
    let o = w.program().args(["-p", "/pr ready", "--mode", "yolo", "-C"]).arg(w.work()).output().expect("runs");
    let said = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(1), "{said}");
    assert!(said.contains("Nothing was done") && said.contains("feature") && !said.contains("s3cret"), "{said}");
    let o = w.program().args(["-p", "/pr", "--output", "json", "-C"]).arg(w.work()).output().expect("runs");
    let v: Value = serde_json::from_slice(&o.stdout).expect("json");
    assert_eq!((&v["is_error"], &v["exit_reason"]), (&json!(true), &json!("error")), "{v}");
    assert!(w.gh.calls().is_empty() && w.there().is_empty(), "nobody was asked");
    assert!(
        w.model.received_requests().await.is_some_and(|r| r.iter().all(|r| !r.url.path().ends_with("completions")))
    );
}

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

fn ide(w: &World) -> (Kill, String) {
    ide_in(w, "yolo")
}

fn ide_in(w: &World, mode: &str) -> (Kill, String) {
    let mut child = w
        .program()
        .args(["ide", "--no-open", "--mode", mode, "-C"])
        .arg(w.work())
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
    (child, url)
}

async fn page(url: &str) -> Page {
    let (base, key) = url.split_once("/?k=").expect("key in it");
    let host = base.trim_start_matches("http://");
    let mut r = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
        format!("ws://{host}/ws").as_str(),
    )
    .expect("request");
    r.headers_mut().insert("cookie", format!("code_arena={key}").parse().expect("h"));
    r.headers_mut().insert("origin", base.parse().expect("h"));
    tokio_tungstenite::connect_async(r).await.expect("the page connects").0
}

/// The first message that is what is waited for; none before it holds the password.
async fn until(page: &mut Page, is: impl Fn(&Value) -> bool) -> Value {
    let mut seen = Vec::new();
    loop {
        let m = tokio::time::timeout(Duration::from_secs(60), page.next())
            .await
            .unwrap_or_else(|_| panic!("in time, after {seen:#?}"))
            .expect("open")
            .expect("ok");
        if let Message::Text(t) = m {
            assert!(!t.as_str().contains("s3cret"), "{t}");
            let v: Value = serde_json::from_str(t.as_str()).expect("json");
            if is(&v) {
                return v;
            }
            seen.push(v);
        }
    }
}

/// The same, for what a watch comes to while it goes on: when it ends instead, its last words are the failure.
async fn until_watch(page: &mut Page, is: impl Fn(&Value) -> bool) -> Value {
    let seen = std::cell::RefCell::new(Vec::new());
    until(page, |v| {
        let ended = v["type"] == "pr_watch" && v["state"] == "ended";
        assert!(!ended, "the watch ended: {v:#}\nafter {:#?}", seen.borrow());
        let found = is(v);
        if !found {
            seen.borrow_mut().push(v.clone());
        }
        found
    })
    .await
}

async fn say(page: &mut Page, m: Value) {
    page.send(Message::text(m.to_string())).await.expect("send");
}

fn pr(state: &'static str) -> impl Fn(&Value) -> bool {
    move |v| v["type"] == "pr" && v["state"] == state
}

#[tokio::test(flavor = "multi_thread")]
async fn from_a_page_every_face_sees_the_question_and_the_first_answer_decides() {
    let w = World::new().await;
    let (_child, url) = ide(&w);
    let mut one = page(&url).await;
    until(&mut one, |v| v["type"] == "state").await;
    // The folder is not trusted yet: nothing is read of its remote.
    say(&mut one, json!({"type": "send", "text": "/pr"})).await;
    let no = until(&mut one, pr("failed")).await;
    assert_eq!(no["kind"], "not_trusted", "{no}");
    assert!(w.gh.calls().is_empty());
    w.trust();
    say(&mut one, json!({"type": "send", "text": "/pr"})).await;
    let asked = until(&mut one, pr("question")).await;
    assert_eq!(asked["proposal"]["title"], "feat: two and three");
    // The test's git goes to the bare repository in its place, which is said too.
    let address = asked["proposal"]["address"].as_str().expect("address");
    assert!(address.starts_with("https://github.com/o/r.git (which git reaches through "), "{address}");
    let words = until(&mut one, |v| v["type"] == "notice").await;
    assert_eq!(words["card"], "pr");

    // One that comes while it waits is told with the state, and answers first.
    let mut two = page(&url).await;
    let state = until(&mut two, |v| v["type"] == "state").await;
    assert_eq!((&state["pr"]["id"], &state["pr"]["state"]), (&asked["id"], &json!("question")));
    assert_eq!((w.there(), w.gh.posted()), (String::new(), None), "asked, and nothing sent");
    say(&mut two, json!({"type": "pr_answer", "id": asked["id"], "yes": true, "title": "fix: other"})).await;
    // The other's no comes too late (told once it saw that: two connections have no order between them).
    until(&mut one, pr("opening")).await;
    say(&mut one, json!({"type": "pr_answer", "id": asked["id"], "yes": false})).await;
    let end = until(&mut one, pr("opened")).await;
    assert_eq!((&end["url"], &end["number"]), (&json!("https://github.com/o/r/pull/7"), &json!(7)));
    assert_eq!(w.gh.posted().expect("sent")["title"], "fix: other");
    assert_eq!(w.there(), git_says(&w.work(), &["rev-parse", "HEAD"]));

    // Typed, as in a face with no card.
    say(&mut one, json!({"type": "send", "text": "/pr ready"})).await;
    let asked = until(&mut one, pr("question")).await;
    assert_eq!(asked["proposal"]["draft"], false);
    say(&mut one, json!({"type": "send", "text": "/pr no"})).await;
    until(&mut one, pr("closed")).await;
    w.kept_no_secret();
}

#[tokio::test(flavor = "multi_thread")]
async fn from_a_page_a_failed_check_is_fixed_and_the_card_or_a_typed_word_answers() {
    let w = World::new().await;
    w.failing();
    w.trust();
    let was = w.there();
    let watch = |state: &'static str| move |v: &Value| v["type"] == "pr_watch" && v["state"] == state;
    let (_child, url) = ide(&w);
    let mut one = page(&url).await;
    until(&mut one, |v| v["type"] == "state").await;
    say(&mut one, json!({"type": "send", "text": "/pr watch 2"})).await;
    let fixing = until(&mut one, |v| watch("fixing")(v) && v["tried"] == 1).await;
    assert_eq!((&fixing["number"], &fixing["tries"]), (&json!(7), &json!(2)));
    let asked = until_watch(&mut one, |v| {
        // The failure's turn is a note of the session's own, not a question of the person's.
        assert!(v["type"] != "user" || (v["note"] == true && v["carried"] == true), "{v}");
        v["type"] == "notice" && v["card"] == "pr_watch"
    })
    .await;
    assert!(asked["text"].as_str().is_some_and(|t| t.contains("/pr yes pushes it")), "{asked}");
    assert_eq!(w.there(), was, "asked, and nothing pushed");
    // One that comes while it waits has it in its state.
    let mut two = page(&url).await;
    let state = until(&mut two, |v| v["type"] == "state").await;
    let now = &state["pr_watch"];
    assert_eq!(
        (&now["state"], &now["proposal"]["asks"]),
        (&json!("question"), &json!("Push the fix to pull request #7?"))
    );
    say(&mut two, json!({"type": "pr_watch_answer", "id": 99, "yes": true})).await;
    say(&mut two, json!({"type": "send", "text": "/pr yes"})).await;
    until(&mut one, watch("waiting")).await;
    assert_eq!(w.there(), git_says(&w.work(), &["rev-parse", "HEAD"]));
    assert_ne!(w.there(), was);
    say(&mut one, json!({"type": "pr_watch_stop"})).await;
    let end = until(&mut one, watch("ended")).await;
    assert!(end["said"].as_str().is_some_and(|s| s.contains("The watch has ended")), "{end}");
    w.kept_no_secret();
}

/// The watch and the notices meet: the fix's turn and the question it leads to are one event.
#[tokio::test(flavor = "multi_thread")]
async fn a_person_who_is_away_is_told_that_the_push_waits_and_not_that_the_fixs_turn_ended() {
    let w = World::new().await;
    w.failing();
    w.trust();
    let phone = MockServer::start().await;
    Mock::given(path("/topic")).respond_with(ResponseTemplate::new(200)).mount(&phone).await;
    w.set(json!({"notify.afterSeconds": 0,
        "notify.push": {"url": format!("{}/topic", phone.uri()), "privateHost": "127.0.0.1"}}));
    let pushed = async |most: usize| {
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            let got = phone.received_requests().await.expect("kept");
            if got.len() >= most {
                return got.iter().map(|r| String::from_utf8_lossy(&r.body).into_owned()).collect::<Vec<_>>();
            }
            assert!(Instant::now() < end, "{} came", got.len());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let (_child, url) = ide(&w);
    let mut one = page(&url).await;
    until(&mut one, |v| v["type"] == "state").await;
    say(&mut one, json!({"type": "in_front", "front": false})).await;
    say(&mut one, json!({"type": "send", "text": "/pr watch"})).await;
    until_watch(&mut one, |v| v["type"] == "pr_watch" && v["state"] == "question").await;
    let first = pushed(1).await;
    assert!(first.len() == 1 && first[0].starts_with("Waits for you: "), "{first:?}");
    say(&mut one, json!({"type": "send", "text": "/pr no"})).await;
    until(&mut one, |v| v["type"] == "pr_watch" && v["state"] == "ended").await;
    say(&mut one, json!({"type": "send", "text": "hello"})).await;
    until(&mut one, |v| v["type"] == "turn_end").await;
    let all = pushed(2).await;
    assert!(all.len() == 2 && all[1].starts_with("Done: "), "{all:?}");
}

/// The watch and the marks of outside text meet: a log comes with a message of the session's and not with a tool.
#[tokio::test(flavor = "multi_thread")]
async fn after_a_failed_checks_log_an_older_always_asks_once_more_and_the_log_is_marked_for_the_model_alone() {
    let w = World::new().await;
    w.failing();
    w.trust();
    w.set(json!({"permissions": {"allow": ["write_file"], "deny": ["run_shell(git push*)"]}}));
    let (_child, url) = ide_in(&w, "ask");
    let mut one = page(&url).await;
    until(&mut one, |v| v["type"] == "state").await;
    let asked = |v: &Value| v["type"] == "ask" || v["type"] == "turn_end";
    say(&mut one, json!({"type": "send", "text": "fetch-please"})).await;
    let ask = until(&mut one, asked).await;
    assert_eq!((&ask["type"], &ask["tool"]), (&json!("ask"), &json!("run_shell")), "{ask}");
    say(&mut one, json!({"type": "answer", "id": ask["id"], "answer": "always"})).await;
    until(&mut one, |v| v["type"] == "turn_end").await;
    say(&mut one, json!({"type": "send", "text": "fetch-please"})).await;
    assert_eq!(until(&mut one, asked).await["type"], "turn_end", "it holds so far");

    say(&mut one, json!({"type": "send", "text": "/pr watch"})).await;
    let note = until(&mut one, |v| v["type"] == "user" && v["note"] == true).await;
    let text = note["text"].as_str().expect("text");
    assert!(text.contains("| error: two is broken") && !text.contains("outside content"), "{text}");
    until_watch(&mut one, |v| v["type"] == "pr_watch" && v["state"] == "question").await;
    let given = w.model.received_requests().await.expect("kept");
    let given = given.iter().map(|r| last_said(&json(&r.body))).find(|l| l.contains("two is broken")).expect("given");
    assert!(given.contains("--- begin outside content ---\\nLog of"), "{given}");
    // A face that comes later reads it as the first one was told it.
    let mut two = page(&url).await;
    let state = until(&mut two, |v| v["type"] == "state").await.to_string();
    assert!(state.contains("| error: two is broken") && !state.contains("begin outside content"), "{state}");

    say(&mut one, json!({"type": "send", "text": "/pr no"})).await;
    say(&mut one, json!({"type": "send", "text": "fetch-please"})).await;
    let ask = until(&mut one, asked).await;
    assert!(ask["title"].as_str().is_some_and(|t| t.contains("before text from outside came")), "{ask}");
    say(&mut one, json!({"type": "answer", "id": ask["id"], "answer": "always"})).await;
    until(&mut one, |v| v["type"] == "turn_end").await;
    say(&mut one, json!({"type": "send", "text": "fetch-please"})).await;
    assert_eq!(until(&mut one, asked).await["type"], "turn_end", "said again, it holds");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pr_command_of_the_persons_own_keeps_every_word_given_to_it() {
    let w = World::new().await;
    let commands = w.home().join("config/commands");
    std::fs::create_dir_all(&commands).expect("folder");
    std::fs::write(commands.join("pr.md"), "Mine-was-asked: $ARGUMENTS").expect("command");
    let (_child, url) = ide(&w);
    let mut one = page(&url).await;
    until(&mut one, |v| v["type"] == "state").await;
    for words in ["title of it", "stop", "dev"] {
        say(&mut one, json!({"type": "send", "text": format!("/pr {words}")})).await;
        let deadline = Instant::now() + Duration::from_secs(60);
        let asked = format!("Mine-was-asked: {words}");
        while !w
            .model
            .received_requests()
            .await
            .expect("kept")
            .iter()
            .any(|r| String::from_utf8_lossy(&r.body).contains(&asked))
        {
            assert!(Instant::now() < deadline, "{words} did not reach the model");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    assert!(w.gh.calls().is_empty());
}
