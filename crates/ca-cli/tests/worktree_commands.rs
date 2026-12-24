//! `/best`, `/upgrade` and `/test-strength` as a person starts them: as commands of their own, under `-p`, and in the
//! terminal's chat, against a scripted model. Each leaves no worktree behind but one it names.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

const START: &str = "pub fn add(a: i32, b: i32) -> i32 {\n    a - b\n}\n";
const RIGHT: &str = "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n";
const WRONG: &str = "pub fn add(a: i32, b: i32) -> i32 {\n    a * b\n}\n";
const TEST: &str = "#[test]\nfn adds() {\n    assert_eq!(sum::add(2, 3), 5);\n}\n";
const MANIFEST: &str = "[package]\nname = \"sum\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n";
/// Passes for every pin but the second major version of beta.
const PINS: &str = "#[test]\nfn pins_hold() {\n    let pins = std::fs::read_to_string(\"requirements.txt\").unwrap();\n    assert!(!pins.contains(\"beta==2\"), \"beta 2 breaks this\");\n}\n";

type Seen = Arc<Mutex<Vec<String>>>;

/// Try 1 writes what is wrong, any other what is right; an upgrade sets the package's pin to 2.0. Then it ends.
struct Model(Seen);

impl Respond for Model {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
        let messages = body["messages"].as_array().cloned().unwrap_or_default();
        let text = body.to_string();
        let last = messages.iter().rev().find(|m| m["role"] != "system").cloned().unwrap_or_default();
        self.0.lock().expect("seen").push(last.to_string());
        let edit = |path: &str, old: &str, new: &str| {
            let args = json!({"path": path, "old_string": old, "new_string": new}).to_string();
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": format!("c{}", messages.len()),
                "function": {"name": "edit_file", "arguments": args}}]}, "finish_reason": "tool_calls"}]})
        };
        let results = messages.iter().filter(|m| m["role"] == "tool").count();
        let event = if text.contains("package gamma") && results == 1 && last["role"] == "tool" {
            // It commits by itself, which it was told not to.
            let args = json!({"command": "git commit -qam mine"}).to_string();
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "own",
                "function": {"name": "run_shell", "arguments": args}}]}, "finish_reason": "tool_calls"}]})
        } else if text.contains("package omega") && results == 1 && last["role"] == "tool" {
            // It leaves git's lock behind, so that no commit can be made there.
            let args = json!({"command": "touch \"$(git rev-parse --git-path index.lock)\""}).to_string();
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "own",
                "function": {"name": "run_shell", "arguments": args}}]}, "finish_reason": "tool_calls"}]})
        } else if last["role"] == "tool" {
            json!({"choices": [{"delta": {"content": "It is done."}, "finish_reason": "stop"}]})
        } else if text.contains("This is try 1.") {
            edit("src/lib.rs", START, WRONG)
        } else if text.contains("This is try ") {
            edit("src/lib.rs", START, RIGHT)
        } else if text.contains("package alpha") {
            edit("requirements.txt", "alpha==1.0", "alpha==2.0")
        } else if text.contains("package gamma") {
            edit("requirements.txt", "gamma==1.0", "gamma==2.0")
        } else if text.contains("package omega") {
            edit("requirements.txt", "omega==1.0", "omega==2.0")
        } else {
            edit("requirements.txt", "beta==1.0", "beta==2.0")
        };
        let usage = json!({"choices": [], "usage": {"prompt_tokens": 1000, "completion_tokens": 100}});
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: {usage}\n\ndata: [DONE]\n\n"))
    }
}

struct Place {
    home: tempfile::TempDir,
    folder: tempfile::TempDir,
    gateway: MockServer,
    seen: Seen,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git").args(args).current_dir(dir).output().expect("git");
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn write(root: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let at = root.join(name);
        std::fs::create_dir_all(at.parent().expect("parent")).expect("mkdir");
        std::fs::write(at, text).expect("write");
    }
}

fn said(o: &Output) -> String {
    format!("{}\n{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

impl Place {
    /// A small crate with these files besides, all committed.
    async fn new(files: &[(&str, &str)]) -> Place {
        let home = tempfile::tempdir().expect("home");
        let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "tools.sandbox": "off",
            "memory.autoCapture": false, "browser.enabled": false});
        write(home.path(), &[("config/settings.json", settings.to_string().as_str())]);
        let folder = tempfile::tempdir().expect("folder");
        write(
            folder.path(),
            &[("Cargo.toml", MANIFEST), (".gitignore", "target\nCargo.lock\n"), ("src/lib.rs", START)],
        );
        write(folder.path(), files);
        git(folder.path(), &["init", "-q", "-b", "main"]);
        for (k, v) in [("user.email", "t@example.com"), ("user.name", "T"), ("core.autocrlf", "false")] {
            git(folder.path(), &["config", k, v]);
        }
        git(folder.path(), &["add", "."]);
        git(folder.path(), &["commit", "-qm", "start"]);
        let gateway = MockServer::start().await;
        let seen = Seen::default();
        Mock::given(path("/v1/chat/completions")).respond_with(Model(seen.clone())).mount(&gateway).await;
        Mock::given(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "qwen"}]})))
            .mount(&gateway)
            .await;
        Place { home, folder, gateway, seen }
    }

    fn env(&self) -> Vec<(String, String)> {
        // The programs of these tests before those of the machine.
        let mut paths = vec![self.home.path().join("bin")];
        paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
        let paths = std::env::join_paths(paths).expect("paths").to_string_lossy().into_owned();
        [
            ("CODE_ARENA_HOME", self.home.path().display().to_string()),
            ("NO_COLOR", "1".into()),
            ("NO_PROXY", "127.0.0.1,localhost".into()),
            ("PATH", paths),
            ("ARENA_URL", "http://127.0.0.1:9".into()),
            ("ARENA_API_KEY", "sk-test-only".into()),
            ("ARENA_PROJECT", "p-test".into()),
            ("ARENA_GATEWAY_URL", self.gateway.uri()),
            ("ARENA_MODEL", "qwen".into()),
        ]
        .map(|(k, v)| (k.to_string(), v))
        .to_vec()
    }

    fn command(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
        for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE", "CARGO_TARGET_DIR"] {
            c.env_remove(v);
        }
        c.envs(self.env()).stdin(std::process::Stdio::null());
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut c = self.command();
        c.args(args).args(["--mode", "yolo", "-C"]).arg(self.folder.path()).output().expect("runs")
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.folder.path().join(name)).expect("read")
    }

    /// The worktrees that are there, the folder's own left out.
    fn trees(&self) -> Vec<PathBuf> {
        let all = git(self.folder.path(), &["worktree", "list", "--porcelain"]);
        all.lines().filter_map(|l| l.strip_prefix("worktree ")).skip(1).map(PathBuf::from).collect()
    }

    fn asked(&self) -> usize {
        self.seen.lock().expect("seen").len()
    }
}

/// The chat in a terminal: what it showed so far, and its keys.
struct Chat {
    pty: ca_pty::Pty,
    keys: Box<dyn std::io::Write + Send>,
    rx: std::sync::mpsc::Receiver<String>,
    shown: String,
}

impl Chat {
    fn start(p: &Place, first: &str) -> Chat {
        let args: Vec<String> =
            ["chat", first, "--mode", "yolo", "-C", &p.folder.path().display().to_string()].map(String::from).to_vec();
        let program = Path::new(env!("CARGO_BIN_EXE_code-arena"));
        let others = &["ARENA_MCP_URL", "CODE_ARENA_MODE", "CARGO_TARGET_DIR"];
        let pty = ca_pty::Pty::spawn_without(program, &args, p.folder.path(), &p.env(), others, 200, 50).expect("pty");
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

    /// Waits until this is shown, 180 s at most: a crate is built meanwhile.
    fn until(&mut self, what: &str) {
        let deadline = Instant::now() + Duration::from_secs(180);
        while !self.shown.contains(what) {
            assert!(Instant::now() < deadline, "{what}: {}", self.shown);
            if let Ok(part) = self.rx.recv_timeout(Duration::from_millis(100)) {
                self.shown.push_str(&part);
            }
        }
    }
}

impl Drop for Chat {
    fn drop(&mut self) {
        self.pty.stop();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn best_with_nobody_to_ask_prints_the_table_and_puts_nothing_in() {
    let p = Place::new(&[("tests/add.rs", TEST)]).await;
    for args in [vec!["best", "3", "make add add"], vec!["-p", "/best 3 make add add"]] {
        let o = p.run(&args);
        let out = said(&o);
        assert_eq!(o.status.code(), Some(0), "{out}");
        assert!(out.contains("Nothing is put into the folder: nobody was asked."), "{out}");
        assert!(out.contains("Try 2") && !out.contains("Try 3"), "it stops at the first that passes: {out}");
        assert_eq!((p.read("src/lib.rs").as_str(), p.trees()), (START, vec![]));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn take_best_puts_the_one_that_passed_into_the_folder() {
    let p = Place::new(&[("tests/add.rs", TEST)]).await;
    let o = p.run(&["best", "2", "make add add", "--take-best", "--all"]);
    let out = said(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
    assert!(String::from_utf8_lossy(&o.stdout).contains("Try 2 is in the folder: src/lib.rs."), "{out}");
    assert_eq!((p.read("src/lib.rs").as_str(), p.trees()), (RIGHT, vec![]));
    assert_eq!(git(p.folder.path(), &["log", "--oneline"]).lines().count(), 1, "nothing is committed");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_that_is_an_app_is_refused_before_a_worktree_is_made() {
    let p = Place::new(&[("tests/add.rs", TEST)]).await;
    let file = p.home.path().join("config/settings.json");
    let mut own: Value = serde_json::from_slice(&std::fs::read(&file).expect("read")).expect("json");
    own["apps.enabled"] = json!(["codex"]);
    std::fs::write(&file, own.to_string()).expect("write");
    let o = p.run(&["best", "2", "make add add", "-m", "codex"]);
    assert!(!o.status.success() && said(&o).contains("own app, which has tools of its own"), "{}", said(&o));
    assert_eq!((p.read("src/lib.rs").as_str(), p.trees()), (START, vec![]));
    assert!(p.seen.lock().expect("seen").is_empty(), "no model was asked");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_try_is_checked_by_the_persons_own_command_where_they_named_one() {
    let p = Place::new(&[("tests/add.rs", TEST)]).await;
    let file = p.home.path().join("config/settings.json");
    let mut own: Value = serde_json::from_slice(&std::fs::read(&file).expect("read")).expect("json");
    own["verify.command"] = json!("cargo build");
    std::fs::write(&file, own.to_string()).expect("write");
    let o = p.run(&["best", "2", "make add add", "--take-best"]);
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    assert_eq!(p.read("src/lib.rs"), WRONG, "it builds, and the tests were not asked: {}", said(&o));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_try_that_failed_is_never_taken_without_a_person() {
    let p = Place::new(&[("tests/add.rs", "#[test]\nfn never() {\n    panic!(\"no\");\n}\n")]).await;
    let o = p.run(&["-p", "/best --take-best 2 make add add", "--output", "json"]);
    let v: Value = serde_json::from_slice(&o.stdout).expect("json");
    assert_eq!((o.status.code(), &v["is_error"]), (Some(1), &json!(true)), "{v}");
    assert!(v["result"].as_str().expect("result").contains("No try is put into the folder"), "{v}");
    assert_eq!((p.read("src/lib.rs").as_str(), p.trees()), (START, vec![]));
}

/// The lines a run said, by their kind.
fn lines(o: &Output) -> Vec<Value> {
    let out = String::from_utf8_lossy(&o.stdout);
    out.lines().map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}"))).collect()
}

/// What a schedule passes on: its list of tools holds for every try and for the check, and what comes of it is said in
/// the lines its log is made from.
#[tokio::test(flavor = "multi_thread")]
async fn a_runs_list_of_tools_holds_for_the_tries_and_the_upgrades() {
    let p = Place::new(&[("tests/add.rs", TEST), ("requirements.txt", "alpha==1.0\n")]).await;
    let args = ["-p", "/best --take-best 2 make add add", "--only-tools", "read_file", "--output", "stream-json"];
    let o = p.run(&args);
    let all = lines(&o);
    let (first, last) = (&all[0], all.last().expect("a result"));
    assert_eq!((first["type"].as_str(), first["format"].as_u64()), (Some("start"), Some(1)), "{first}");
    assert_eq!((last["type"].as_str(), &last["session"]), (Some("result"), &first["session"]), "{last}");
    let words = last["result"].as_str().expect("result");
    assert!(words.contains("run_shell is not one of the tools this run may use"), "the check is a command: {words}");
    assert_eq!((p.read("src/lib.rs").as_str(), p.trees()), (START, vec![]), "{words}");
    let o = p.run(&["-p", "/upgrade alpha", "--only-tools", "read_file"]);
    assert_eq!((p.read("requirements.txt").as_str(), p.trees()), ("alpha==1.0\n", vec![]), "{}", said(&o));
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_run_says_as_lines_has_the_answer_once() {
    let p = Place::new(&[("tests/add.rs", TEST)]).await;
    let o = p.run(&["-p", "/best 2 make add add", "--output", "stream-json"]);
    let all = lines(&o);
    let kinds: Vec<&str> = all.iter().filter_map(|v| v["type"].as_str()).collect();
    assert_eq!(kinds, ["start", "text", "step_end", "result"], "{}", said(&o));
    let last = &all[3];
    assert_eq!(all[1]["text"], last["result"]);
    assert_eq!((last["exit_reason"].as_str(), last["is_error"].as_bool()), (Some("completed"), Some(false)));
    assert!(last["usage"]["input_tokens"].as_u64().is_some_and(|n| n > 0), "{last}");
    // A limit further off than any clock goes is none.
    let far = u64::MAX.to_string();
    let one = p.run(&["-p", "/best 2 make add add", "--output", "json", "--max-seconds", &far]);
    let one: Value = serde_json::from_slice(&one.stdout).expect("one object");
    let keys = |v: &Value| v.as_object().map(|o| o.keys().filter(|k| *k != "type").cloned().collect::<Vec<_>>());
    assert_eq!(keys(&one), keys(last));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_option_of_a_run_that_does_not_hold_there_is_refused_before_anything_starts() {
    let p = Place::new(&[("tests/add.rs", TEST)]).await;
    let more: [&[&str]; 5] =
        [&["--max-turns", "3"], &["--keep-going"], &["--goal", "x"], &["--allow-once", "a b"], &["--continue"]];
    for flags in more {
        let o = p.run(&[&["-p", "/best 2 make add add"], flags].concat());
        assert!(
            !o.status.success() && said(&o).contains(&format!("{} does not go with /best", flags[0])),
            "{}",
            said(&o)
        );
    }
    // A program that reads the result is told, and /test-strength says 1 of the tests alone.
    let last = |o: &Output| lines(o).pop().expect("a result");
    let o = p.run(&["-p", "/best 2 x", "--max-turns", "3", "--output", "json"]);
    let v = last(&o);
    assert_eq!((o.status.code(), &v["exit_reason"], &v["is_error"]), (Some(1), &json!("error"), &json!(true)), "{v}");
    assert!(v["result"].as_str().is_some_and(|r| r.contains("--max-turns does not go with /best")), "{v}");
    for args in [&["-p", "/test-strength", "--max-turns", "3"][..], &["-p", "/test-strength --nope"]] {
        let o = p.run(&[args, &["--output", "stream-json"]].concat());
        let v = last(&o);
        assert_eq!((o.status.code(), &v["exit_reason"]), (Some(5), &json!("unfinished")), "{v}");
    }
    assert_eq!((p.asked(), p.trees()), (0, vec![]));
}

/// A test that is in no file of cargo's is not one that passed, though all in its file did.
#[tokio::test(flavor = "multi_thread")]
async fn a_cargo_test_that_is_not_there_is_no_test_that_passed() {
    let p = Place::new(&[("tests/add.rs", TEST), ("src/lib.rs", RIGHT)]).await;
    let of = |args: &[&str]| p.command().args(args).current_dir(p.folder.path()).output().expect("runs");
    for args in [&["flaky", "tests/add.rs::nope", "--runs", "2"][..], &["tests", "--run", "tests/add.rs::nope"]] {
        let o = of(args);
        assert!(o.status.code() == Some(2) && said(&o).contains("no test ran"), "{args:?}: {}", said(&o));
    }
    let o = of(&["flaky", "tests/add.rs::adds", "--runs", "2"]);
    assert!(o.status.success() && said(&o).contains("passed 2 of 2"), "{}", said(&o));
}

/// `--mutants` where no tool takes the files that changed (there is none for Ruby) says that nothing was tried.
#[tokio::test(flavor = "multi_thread")]
async fn faults_asked_for_with_no_tool_for_them_are_said_to_be_none() {
    let p = Place::new(&[("app.rb", "x = 1\n")]).await;
    let kept = std::fs::read_to_string(p.home.path().join("config/settings.json")).expect("settings");
    let mut settings: Value = serde_json::from_str(&kept).expect("json");
    settings["verify.command"] = json!("exit 0");
    write(p.home.path(), &[("config/settings.json", settings.to_string().as_str())]);
    write(p.folder.path(), &[("app.rb", "x = 2\n")]);
    let o = p.run(&["test-strength", "--mutants"]);
    assert!(o.status.code() == Some(1) && said(&o).contains("--mutants tried nothing"), "{}", said(&o));
    let o = p.run(&["test-strength"]);
    assert!(o.status.code() == Some(1) && !said(&o).contains("--mutants"), "{}", said(&o));
}

/// The person's check is one that ends only after any limit here, however fast the machine.
fn slow_check(p: &Place) {
    let kept = std::fs::read_to_string(p.home.path().join("config/settings.json")).expect("settings");
    let mut settings: Value = serde_json::from_str(&kept).expect("json");
    settings["verify.command"] = json!(if cfg!(windows) { "ping -n 60 127.0.0.1" } else { "sleep 60" });
    write(p.home.path(), &[("config/settings.json", settings.to_string().as_str())]);
}

#[tokio::test(flavor = "multi_thread")]
async fn work_past_its_time_ends_at_the_limit_and_leaves_nothing() {
    let p = Place::new(&[("tests/add.rs", TEST)]).await;
    slow_check(&p);
    let o = p.run(&["-p", "/best --all 4 make add add", "--max-seconds", "1", "--output", "json"]);
    let v: Value = serde_json::from_slice(&o.stdout).expect("json");
    assert_eq!((o.status.code(), v["exit_reason"].as_str()), (Some(4), Some("max_seconds")), "{v}");
    assert_eq!((p.read("src/lib.rs").as_str(), p.trees()), (START, vec![]));
}

/// The tokens of tries that were thrown away were used all the same: a schedule's history is made of this number.
#[tokio::test(flavor = "multi_thread")]
async fn what_was_used_up_to_the_limit_is_in_the_result() {
    let p = Place::new(&[("tests/add.rs", TEST)]).await;
    // The first try has asked the model by the time the check is waited for.
    slow_check(&p);
    let o = p.run(&["-p", "/best --all 2 make add add", "--max-seconds", "15", "--output", "json"]);
    let v: Value = serde_json::from_slice(&o.stdout).expect("json");
    assert_eq!((o.status.code(), v["exit_reason"].as_str()), (Some(4), Some("max_seconds")), "{v}");
    assert_eq!(v["is_error"], json!(true), "as for any run: {v}");
    let used = v["usage"]["input_tokens"].as_u64().expect("tokens");
    assert!(used > 0 && used <= 1000 * p.asked() as u64, "{v}");
    assert_eq!(p.trees(), Vec::<PathBuf>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_line_on_the_input_is_the_command_it_would_be_as_an_argument() {
    let p = Place::new(&[("tests/add.rs", TEST)]).await;
    let mut c = p.command();
    c.args(["-p", "-", "--mode", "yolo", "-C"]).arg(p.folder.path());
    c.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let mut child = c.spawn().expect("starts");
    child.stdin.take().expect("input").write_all(b"/best 3 make add add\n").expect("written");
    let o = child.wait_with_output().expect("ends");
    assert!(said(&o).contains("Nothing is put into the folder: nobody was asked."), "{}", said(&o));
}

/// A schedule's own prompt is the command; the data a script gives it is data, for each try.
#[tokio::test(flavor = "multi_thread")]
async fn a_schedule_of_best_gives_its_data_to_each_try_as_text_from_outside() {
    let p = Place::new(&[("tests/add.rs", TEST), ("secret.txt", "the-secret-words")]).await;
    let ran = |args: &[&str]| {
        let o = p.command().args(args).output().expect("runs");
        let log = said(&o).rsplit_once("its output: ").map(|(_, l)| l.trim().trim_end_matches(')').to_string());
        let log = log.and_then(|l| std::fs::read_to_string(l).ok()).unwrap_or_default();
        assert!(o.status.success(), "{}\n{log}", said(&o));
        said(&o)
    };
    let folder = p.folder.path().display().to_string();
    ran(&[
        "schedule", "add", "sums", "--every", "1d", "--mode", "yolo", "-C", &folder, "/best", "2", "make", "add", "add",
    ]);
    let data = p.home.path().join("data.txt");
    std::fs::write(&data, "/upgrade @secret.txt it subtracts").expect("write");
    ran(&["schedule", "run", "sums", "--data", &data.display().to_string()]);
    let seen = p.seen.lock().expect("seen").clone();
    let tries: Vec<&String> = seen.iter().filter(|m| m.contains("it subtracts")).collect();
    assert_eq!(tries.len(), 2, "{seen:?}");
    assert!(
        tries.iter().all(|m| m.contains("Given from outside: data") && !m.contains("the-secret-words")),
        "{tries:?}"
    );
    let log = ran(&["schedule", "logs", "sums"]);
    assert_eq!(log.matches("nobody was asked").count(), 1, "{log}");
    assert!(p.trees().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn in_the_chat_a_try_is_picked_or_none_and_rewind_takes_it_back() {
    let p = Place::new(&[("tests/add.rs", TEST)]).await;
    let mut chat = Chat::start(&p, "/best --all 2 make add add");
    chat.until("Which try goes into the folder?");
    assert_eq!(p.trees().len(), 2, "both are there to be looked at");
    chat.press(b"none\r");
    chat.until("None was taken");
    assert_eq!((p.read("src/lib.rs").as_str(), p.trees()), (START, vec![]));
    chat.shown.clear();
    chat.press(b"/best --all 2 make add add\r");
    chat.until("Which try goes into the folder?");
    chat.press(b"2\r");
    chat.until("Try 2 is in the folder");
    assert_eq!((p.read("src/lib.rs").as_str(), p.trees()), (RIGHT, vec![]));
    chat.press(b"/rewind 1 code\r");
    let deadline = Instant::now() + Duration::from_secs(60);
    while p.read("src/lib.rs") != START {
        assert!(Instant::now() < deadline, "{}", chat.shown);
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_of_packages_asks_no_model_and_changes_nothing() {
    let p =
        Place::new(&[("requirements.txt", "alpha==1.0\nbeta==1.0\n"), ("app.py", "import alpha\nalpha.go()\n")]).await;
    let o = p.run(&["upgrade", "alpha", "--list"]);
    let out = said(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
    for has in ["alpha", "1.0", "1 file", "app.py:1  import alpha", "app.py:2  alpha.go()", "osv-scanner"] {
        assert!(out.contains(has), "{has}: {out}");
    }
    assert_eq!((p.asked(), p.trees()), (0, vec![]));
    let o = p.run(&["upgrade", "gamma", "--list"]);
    assert!(o.status.code() == Some(1) && said(&o).contains("gamma is in none"), "{}", said(&o));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_package_whose_check_fails_three_times_is_left_as_it_was() {
    let p = Place::new(&[("requirements.txt", "alpha==1.0\nbeta==1.0\n"), ("tests/pins.rs", PINS)]).await;
    let o = p.run(&["-p", "/upgrade beta"]);
    let out = said(&o);
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(out.contains("left as it was: beta") && out.contains("failed 3 times"), "{out}");
    assert_eq!(p.asked(), 6, "three tries, each a call and its end");
    assert_eq!((p.read("requirements.txt").as_str(), p.trees()), ("alpha==1.0\nbeta==1.0\n", vec![]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_that_is_red_at_the_start_ends_it_where_nobody_is_asked() {
    let p = Place::new(&[("requirements.txt", "alpha==1.0\n"), ("tests/add.rs", TEST)]).await;
    let o = p.run(&["upgrade", "alpha"]);
    let out = said(&o);
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(out.contains("fails already") && out.contains("Nothing was upgraded"), "{out}");
    assert_eq!((p.asked(), p.trees()), (0, vec![]));
}

/// A stand-in for an installed tool, before the machine's own.
#[cfg(unix)]
fn tool(p: &Place, name: &str, script: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    write(p.home.path(), &[(&format!("bin/{name}"), &format!("#!/bin/sh\n{script}\n"))]);
    let at = p.home.path().join("bin").join(name);
    std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o755)).expect("mode");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn of_two_packages_the_one_that_passes_becomes_a_commit_on_the_branch() {
    let p = Place::new(&[("requirements.txt", "alpha==1.0\nbeta==1.0\n"), ("tests/pins.rs", PINS)]).await;
    let one = |n: &str| json!({"name": n, "version": "1.0", "vulns": [{"id": format!("PYSEC-{n}"), "fix_versions": ["2.0"]}]});
    let answer = json!({"dependencies": [one("alpha"), one("beta")]});
    tool(&p, "pip-audit", &format!("echo 'Found 2 known vulnerabilities' >&2\necho '{answer}'\nexit 1"));
    // With nobody to ask, what was upgraded waits in its worktree.
    let o = p.run(&["-p", "/upgrade"]);
    let out = said(&o);
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(out.contains("PYSEC-alpha (fixed in 2.0)") && out.contains("nobody was asked"), "{out}");
    let [kept] = &p.trees()[..] else { panic!("one is kept: {out}") };
    assert_eq!(std::fs::read_to_string(kept.join("requirements.txt")).expect("read"), "alpha==2.0\nbeta==1.0\n");
    assert_eq!(p.read("requirements.txt"), "alpha==1.0\nbeta==1.0\n");
    let o = p.command().args(["worktrees", "remove"]).arg(kept).arg("--force").output().expect("runs");
    assert!(o.status.success() && !kept.exists(), "{}", said(&o));

    let mut chat = Chat::start(&p, "/upgrade");
    chat.until("Put it into the folder, as 1 commit on main?");
    chat.press(b"yes\r");
    chat.until("The commits are on main");
    assert_eq!((p.read("requirements.txt").as_str(), p.trees()), ("alpha==2.0\nbeta==1.0\n", vec![]));
    assert_eq!(git(p.folder.path(), &["log", "-1", "--format=%s"]), "build(deps): upgrade alpha from 1.0 to 2.0");
    assert_eq!(
        git(p.folder.path(), &["status", "--porcelain", "--untracked-files=no"]),
        "",
        "the index is as the commit has it"
    );
}

/// Says that these are due.
#[cfg(unix)]
fn auditor(p: &Place, names: &[&str]) {
    let one = |n: &&str| json!({"name": n, "version": "1.0", "vulns": [{"id": format!("PYSEC-{n}"), "fix_versions": ["2.0"]}]});
    let answer = json!({"dependencies": names.iter().map(one).collect::<Vec<_>>()});
    tool(p, "pip-audit", &format!("echo '{answer}'\nexit 1"));
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_commit_the_agent_made_itself_does_not_come_onto_the_branch() {
    let pins = PINS.replace("beta==2", "gamma==2");
    let p = Place::new(&[("requirements.txt", "alpha==1.0\ngamma==1.0\n"), ("tests/pins.rs", &pins)]).await;
    auditor(&p, &["alpha", "gamma"]);
    let mut chat = Chat::start(&p, "/upgrade");
    chat.until("Put it into the folder, as 1 commit on main?");
    chat.press(b"yes\r");
    chat.until("The commits are on main");
    assert_eq!(p.read("requirements.txt"), "alpha==2.0\ngamma==1.0\n");
    assert_eq!(
        git(p.folder.path(), &["log", "--format=%s"]),
        "build(deps): upgrade alpha from 1.0 to 2.0\nstart",
        "what was left is not in it"
    );
    assert_eq!(git(p.folder.path(), &["status", "--porcelain", "--untracked-files=no"]), "");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn what_an_error_left_half_done_does_not_come_with_the_rest() {
    let p = Place::new(&[("requirements.txt", "alpha==1.0\nomega==1.0\n"), ("tests/pins.rs", PINS)]).await;
    auditor(&p, &["alpha", "omega"]);
    let mut chat = Chat::start(&p, "/upgrade");
    chat.until("Put it into the folder, as 1 commit on main?");
    assert!(chat.shown.contains("left as it was: omega: git reset"), "{}", chat.shown);
    chat.press(b"yes\r");
    chat.until("The commits are on main");
    assert_eq!(p.read("requirements.txt"), "alpha==2.0\nomega==1.0\n");
}

/// A worktree has none of what git ignores: a lock file kept so is there all the same, one package's failure leaves it
/// as it was for the next, and it comes back with the rest.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_lock_file_that_git_ignores_is_there_to_be_upgraded() {
    let p = Place::new(&[
        ("requirements.txt", "beta==1.0\ngamma==1.0\n"),
        (".gitignore", "target\nCargo.lock\nrequirements.txt\n"),
        ("tests/pins.rs", PINS),
    ])
    .await;
    auditor(&p, &["beta", "gamma"]);
    let o = p.run(&["-p", "/upgrade"]);
    let out = said(&o);
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(out.contains("left as it was: beta") && out.contains("failed 3 times"), "{out}");
    assert!(out.contains("upgraded: gamma 1.0 to 2.0"), "{out}");
    let [kept] = &p.trees()[..] else { panic!("one is kept: {out}") };
    assert_eq!(std::fs::read_to_string(kept.join("requirements.txt")).expect("read"), "beta==1.0\ngamma==2.0\n");
    assert_eq!(p.read("requirements.txt"), "beta==1.0\ngamma==1.0\n");
    let o = p.command().args(["worktrees", "remove"]).arg(kept).arg("--force").output().expect("runs");
    assert!(o.status.success(), "{}", said(&o));

    let mut chat = Chat::start(&p, "/upgrade");
    chat.until("Put it into the folder, not committed");
    chat.press(b"yes\r");
    chat.until("It is in the folder (1 file)");
    assert_eq!(p.read("requirements.txt"), "beta==1.0\ngamma==2.0\n");
}

/// A lock file comes with the repository: nothing in it steers the terminal.
#[tokio::test(flavor = "multi_thread")]
async fn a_name_in_a_lock_file_does_not_steer_the_terminal() {
    let lock = "version = 4\n\n[[package]]\nname = \"sum\"\nversion = \"0.1.0\"\ndependencies = [\n \"left\u{1b}[2Jpad\",\n]\n\n[[package]]\nname = \"left\u{1b}[2Jpad\"\nversion = \"1.0.0\"\nsource = \"registry+https://example.com\"\n";
    let p = Place::new(&[("Cargo.lock", lock)]).await;
    let out = said(&p.run(&["upgrade", "--list"]));
    assert!(out.contains("left[2Jpad") && !out.contains('\u{1b}'), "{out:?}");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn what_the_person_stages_while_they_are_asked_stays_staged() {
    let p = Place::new(&[("requirements.txt", "alpha==1.0\n"), ("tests/pins.rs", PINS)]).await;
    auditor(&p, &["alpha"]);
    let mut chat = Chat::start(&p, "/upgrade");
    chat.until("Put it into the folder, as 1 commit on main?");
    write(p.folder.path(), &[("mine.txt", "mine\n")]);
    git(p.folder.path(), &["add", "mine.txt"]);
    chat.press(b"yes\r");
    chat.until("It is not committed");
    assert_eq!(p.read("requirements.txt"), "alpha==2.0\n");
    assert_eq!(git(p.folder.path(), &["log", "--format=%s"]), "start");
    assert_eq!(git(p.folder.path(), &["diff", "--cached", "--name-only"]), "mine.txt");
}

/// The lines of code an upgrade is told of are not the person's words: a file one of them names with `@` is not sent.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_named_in_a_line_of_code_is_not_sent_with_an_upgrade() {
    let p = Place::new(&[
        ("requirements.txt", "alpha==1.0\n"),
        ("app.py", "import alpha  # see @notes.txt\n"),
        ("notes.txt", "the answer is 42\n"),
        ("tests/pins.rs", PINS),
    ])
    .await;
    let o = p.run(&["-p", "/upgrade alpha"]);
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    let sent: Vec<String> = p
        .gateway
        .received_requests()
        .await
        .expect("recorded")
        .iter()
        .map(|r| String::from_utf8_lossy(&r.body).into_owned())
        .collect();
    assert!(sent.iter().any(|b| b.contains("see @notes.txt")), "the line is told");
    assert!(!sent.iter().any(|b| b.contains("the answer is 42")), "the file is not");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_tests_notice_a_change_or_they_do_not() {
    let p = Place::new(&[]).await;
    let nothing = p.run(&["test-strength"]);
    assert!(nothing.status.code() == Some(5) && said(&nothing).contains("nothing to try"), "{}", said(&nothing));
    // A test that looks at the sum.
    write(p.folder.path(), &[("src/lib.rs", RIGHT), ("tests/add.rs", TEST)]);
    let o = p.run(&["test-strength"]);
    let out = said(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
    assert!(out.contains("The tests notice the change: without it these fail: adds."), "{out}");
    // One that would pass whatever it did.
    write(p.folder.path(), &[("tests/add.rs", "#[test]\nfn adds() {\n    let _ = sum::add(2, 3);\n}\n")]);
    let o = p.run(&["-p", "/test-strength"]);
    let out = said(&o);
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(out.contains("do not notice the change") && out.contains("Taken back: src/lib.rs"), "{out}");
    assert_eq!((p.read("src/lib.rs").as_str(), p.trees(), p.asked()), (RIGHT, vec![], 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn what_says_nothing_of_the_tests_is_said_to_be_so() {
    // Committed on a branch: the change is what it adds since it left main.
    let p = Place::new(&[]).await;
    git(p.folder.path(), &["checkout", "-qb", "work"]);
    let new = format!("{RIGHT}\npub fn twice(a: i32) -> i32 {{\n    a * 2\n}}\n");
    write(
        p.folder.path(),
        &[("src/lib.rs", &new), ("tests/twice.rs", "#[test]\nfn twice() {\n    assert_eq!(sum::twice(2), 4);\n}\n")],
    );
    git(p.folder.path(), &["add", "."]);
    git(p.folder.path(), &["commit", "-qm", "twice"]);
    let o = p.run(&["test-strength", "--base", "main"]);
    let out = said(&o);
    assert_eq!(o.status.code(), Some(5), "{out}");
    assert!(out.contains("Cannot tell: without the change it does not build"), "{out}");
    // Only a test changed.
    write(p.folder.path(), &[("tests/more.rs", "#[test]\nfn more() {}\n")]);
    let o = p.run(&["test-strength"]);
    let out = said(&o);
    assert_eq!(o.status.code(), Some(5), "{out}");
    assert!(out.contains("only tests and what they are built with changed"), "{out}");
    // Nor is there anything to miss where only what people read changed.
    std::fs::remove_file(p.folder.path().join("tests/more.rs")).expect("rm");
    write(p.folder.path(), &[("NOTES.md", "new\n")]);
    let o = p.run(&["test-strength"]);
    assert!(o.status.code() == Some(5) && said(&o).contains("only text for people"), "{}", said(&o));
    assert_eq!(p.trees(), Vec::<PathBuf>::new());
}

/// Only 1 says that the tests do not notice: nothing that keeps it from an answer exits so, nor in git's own words.
#[tokio::test(flavor = "multi_thread")]
async fn what_keeps_it_from_an_answer_is_not_said_to_be_one() {
    let p = Place::new(&[]).await;
    let out = |o: &Output, has: &str| {
        let text = said(o);
        assert_eq!(o.status.code(), Some(5), "{text}");
        assert!(text.contains(has) && !text.contains("usage:") && !text.contains("fatal:"), "{has}: {text}");
    };
    out(&p.run(&["test-strength", "--base=--all"]), "--base takes a branch or a commit");
    assert_eq!(p.run(&["test-strength", "--base", "nope"]).status.code(), Some(5));
    // Not a question that can be asked here, and not in plan mode either.
    write(p.folder.path(), &[("src/lib.rs", RIGHT), ("tests/add.rs", TEST)]);
    let mut c = p.command();
    let o = c.args(["test-strength", "--mode", "ask", "-C"]).arg(p.folder.path()).output().expect("runs");
    out(&o, "was not run: nobody can be asked");
    // With the change in place it fails already: nothing was taken back.
    write(p.folder.path(), &[("src/lib.rs", WRONG)]);
    let o = p.run(&["test-strength", "--mutants"]);
    out(&o, "fails with the change in place");
    assert!(!said(&o).contains("Taken back"), "{}", said(&o));
    let elsewhere = tempfile::tempdir().expect("temp");
    let there = |args: &[&str]| p.command().args(args).arg("-C").arg(elsewhere.path()).output().expect("runs");
    out(&there(&["test-strength"]), "this folder is not in a git repository");
    git(elsewhere.path(), &["init", "-q"]);
    out(&there(&["test-strength"]), "the repository has no commit yet");
    // Nor are tries promised that cannot be made.
    let o = there(&["best", "2", "x", "--mode", "yolo"]);
    assert!(said(&o).contains("no commit yet") && !said(&o).contains("2 tries"), "{}", said(&o));
    let mut c = p.command();
    let o = c.args(["best", "2", "x", "--mode", "plan", "-C"]).arg(p.folder.path()).output().expect("runs");
    assert!(said(&o).contains("Plan mode") && !said(&o).contains("2 tries"), "{}", said(&o));
    assert_eq!((p.asked(), p.trees()), (0, vec![]));
}

/// The chat or a command may be started in a folder below the top: the check is the top's all the same.
#[tokio::test(flavor = "multi_thread")]
async fn started_below_the_top_the_check_runs_at_the_top() {
    let inner = MANIFEST.replace("\n[workspace]\n", "").replace("\"sum\"", "\"inner\"");
    let top = format!("{MANIFEST}members = [\"inner\"]\n");
    let p = Place::new(&[("Cargo.toml", &top), ("inner/Cargo.toml", &inner), ("inner/src/lib.rs", "")]).await;
    write(p.folder.path(), &[("src/lib.rs", RIGHT), ("tests/add.rs", TEST)]);
    let mut c = p.command();
    let o =
        c.args(["test-strength", "--mode", "yolo", "-C"]).arg(p.folder.path().join("inner")).output().expect("runs");
    assert!(o.status.code() == Some(0) && said(&o).contains("these fail: adds."), "{}", said(&o));
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn faults_are_put_into_the_changed_lines_only_when_that_is_asked_for() {
    let p = Place::new(&[]).await;
    // A person's own way to have patches shown.
    git(p.folder.path(), &["config", "diff.noprefix", "true"]);
    write(p.folder.path(), &[("src/lib.rs", RIGHT), ("tests/add.rs", TEST)]);
    let out = "mkdir -p .code-arena-mutants/mutants.out\necho \"$@\" > \"$CODE_ARENA_HOME/asked\"\ncp .code-arena-change.diff \"$CODE_ARENA_HOME/diff\"";
    let line = "src/lib.rs:2:5: replace add -> i32 with 0";
    tool(&p, "cargo-mutants", &format!("{out}\necho '{line}' > .code-arena-mutants/mutants.out/missed.txt\nexit 2"));
    let o = p.run(&["test-strength"]);
    assert_eq!(o.status.code(), Some(0), "{}", said(&o));
    assert!(said(&o).contains("cargo-mutants is installed and was not run"), "{}", said(&o));
    let o = p.run(&["test-strength", "--mutants", "--minutes", "2"]);
    assert_eq!(o.status.code(), Some(1), "{}", said(&o));
    assert!(said(&o).contains(line), "{}", said(&o));
    let diff = std::fs::read_to_string(p.home.path().join("diff")).expect("the change");
    assert!(
        diff.contains("+    a + b") && diff.contains("+++ b/src/lib.rs") && !diff.contains("tests/add.rs"),
        "{diff}"
    );
    assert_eq!(p.trees(), Vec::<PathBuf>::new());
}

/// Those that survived are shown by one command, so that the person is asked once.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn the_faults_that_survived_are_shown_by_one_command() {
    let p = Place::new(&[("app.py", "x = 1\n")]).await;
    write(p.folder.path(), &[("app.py", "x = 2\ny = 3\n")]);
    let show = "printf -- '--- app.py\\n+++ app.py\\n@@ -%s +%s @@\\n-old\\n+fault %s\\n' $2 $2 $2";
    tool(
        &p,
        "mutmut",
        &format!(
            "case $1 in\n--version) echo 'mutmut version 2.4.4';;\nrun) exit 2;;\nresult-ids) echo '1 2';;\nshow) {show};;\nesac"
        ),
    );
    let o = p.run(&["test-strength", "--mutants"]);
    let out = said(&o);
    assert!(
        out.contains("app.py:1: replaced with fault 1") && out.contains("app.py:2: replaced with fault 2"),
        "{out}"
    );
}

/// A chat that is opened makes the backup that is due, without a word asked for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_makes_the_backup_that_is_due() {
    let p = Place::new(&[]).await;
    let drive = tempfile::tempdir().expect("drive");
    write(drive.path(), &[(".code-arena-backups", "")]);
    let file = p.home.path().join("config/settings.json");
    let mut own: Value = serde_json::from_slice(&std::fs::read(&file).expect("read")).expect("json");
    own["backup.folder"] = json!(drive.path());
    std::fs::write(&file, own.to_string()).expect("write");
    let mut chat = Chat::start(&p, "/help");
    let made = || {
        let mut all = std::fs::read_dir(drive.path()).expect("drive").flatten();
        all.any(|e| e.file_name().to_string_lossy().ends_with(".zip"))
    };
    let deadline = Instant::now() + Duration::from_secs(180);
    while !made() {
        assert!(Instant::now() < deadline, "no backup: {}", chat.shown);
        if let Ok(part) = chat.rx.recv_timeout(Duration::from_millis(100)) {
            chat.shown.push_str(&part);
        }
    }
}
