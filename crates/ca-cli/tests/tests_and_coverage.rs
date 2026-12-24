//! What one part of the program leaves for another, by the program as it is built: the Tests view's messages answered
//! by the real `code-arena tests`, and the gaps `code-arena coverage` keeps read by the review's facts.

#![cfg(unix)]

use std::io::BufRead;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

type Page = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Kill(std::process::Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A home whose settings reach nothing outside, with `root` trusted.
fn home(root: &Path) -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("home");
    put(
        home.path(),
        "config/settings.json",
        &json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false}).to_string(),
    );
    put(home.path(), "config/credentials.json", "{}");
    put(home.path(), "data/trust.json", &json!({"folders": {root.display().to_string(): true}}).to_string());
    home
}

fn put(root: &Path, name: &str, text: &str) {
    let p = root.join(name);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

fn program(home: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE"] {
        c.env_remove(v);
    }
    c
}

/// The IDE started on a folder, and a page connected to it.
async fn ide(home: &Path, folder: &Path, gateway: &str) -> (Kill, Page) {
    let mut child = program(home)
        .args(["ide", "--no-open", "-C"])
        .arg(folder)
        .env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway)
        .env("ARENA_MODEL", "qwen")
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
    let (base, key) = url.split_once("/?k=").expect("key in it");
    let host = base.trim_start_matches("http://");
    let mut r = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
        format!("ws://{host}/ws").as_str(),
    )
    .expect("request");
    r.headers_mut().insert("cookie", format!("code_arena={key}").parse().expect("h"));
    r.headers_mut().insert("origin", base.parse().expect("h"));
    let (page, _) = tokio_tungstenite::connect_async(r).await.expect("the page connects");
    (child, page)
}

/// The next message of one of these kinds; the others are passed over.
async fn next(page: &mut Page, kinds: &[&str]) -> Value {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(60), page.next())
            .await
            .expect("in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(t) = m {
            let v: Value = serde_json::from_str(t.as_str()).expect("json");
            if kinds.iter().any(|k| v["type"] == *k) {
                return v;
            }
        }
    }
}

async fn say(page: &mut Page, m: Value) {
    page.send(Message::text(m.to_string())).await.expect("send");
}

/// A Gradle project whose `gradlew` is a script: `adds` passes, `takes` fails, and `waits` writes on until it is ended.
fn project() -> (tempfile::TempDir, PathBuf) {
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    put(&root, "app/build.gradle", "");
    put(
        &root,
        "app/gradlew",
        "#!/bin/sh\ncase \"$*\" in\n*CartTest.adds*) echo ok;;\n*CartTest.takes*) echo 'CartTest > takes() FAILED'; echo '    java.lang.AssertionError: one too many at CartTest.java:7'; exit 1;;\n*CartTest.waits*) n=0; while [ $n -lt 600 ]; do echo x >> ../beat.txt; sleep 0.1; n=$((n+1)); done;;\nesac\n",
    );
    std::fs::set_permissions(root.join("app/gradlew"), std::fs::Permissions::from_mode(0o755)).expect("mode");
    put(
        &root,
        "app/src/CartTest.java",
        "class CartTest {\n  @Test\n  void adds() {\n  }\n  @Test\n  void takes() {\n    new Cart().put();\n  }\n  @Test\n  void waits() {\n  }\n}\n",
    );
    (folder, root)
}

fn beats(root: &Path) -> usize {
    std::fs::metadata(root.join("beat.txt")).map_or(0, |m| m.len() as usize)
}

/// Waits until the test writes, then for `end`, and says whether it wrote on after it.
async fn writes_on_after(root: &Path, end: impl Future<Output = ()>) -> bool {
    for _ in 0..600 {
        if beats(root) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(beats(root) > 0, "the test runs");
    end.await;
    // One write may have been under way.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let was = beats(root);
    tokio::time::sleep(Duration::from_secs(1)).await;
    beats(root) > was
}

#[tokio::test]
async fn the_tests_view_is_answered_by_the_real_tests_command() {
    let (_folder, root) = project();
    let home = home(&root);
    let gateway = wiremock::MockServer::start().await;
    let (_child, mut page) = ide(home.path(), &root, &gateway.uri()).await;
    let page = &mut page;
    next(page, &["state"]).await;

    say(page, json!({"type": "tests_list"})).await;
    let list = next(page, &["tests"]).await;
    assert_eq!((&list["count"], &list["error"]), (&json!(3), &Value::Null), "{list}");
    assert_eq!(list["files"][0]["file"], "app/src/CartTest.java");
    let id = |n: usize| list["files"][0]["tests"][n]["id"].as_str().expect("id").to_string();

    say(page, json!({"type": "tests_run", "ids": [id(0), id(1)]})).await;
    let passed = next(page, &["tests_result", "tests_done"]).await;
    assert_eq!((&passed["id"], &passed["status"]), (&json!(id(0)), &json!("passed")), "{passed}");
    let failed = next(page, &["tests_result", "tests_done"]).await;
    assert_eq!(
        (&failed["status"], &failed["file"], &failed["line"]),
        (&json!("failed"), &json!("app/src/CartTest.java"), &json!(7)),
        "{failed}"
    );
    assert!(failed["message"].as_str().is_some_and(|m| m.contains("one too many")), "{failed}");
    assert_eq!(next(page, &["tests_done"]).await["stopped"], false);

    // Stopped, the test's own processes end too: they are in a group of their own, two programs down.
    say(page, json!({"type": "tests_run", "ids": [id(2)]})).await;
    next(page, &["tests_running"]).await;
    let stop = async {
        say(page, json!({"type": "tests_stop"})).await;
        assert_eq!(next(page, &["tests_done"]).await["stopped"], true);
    };
    assert!(!writes_on_after(&root, stop).await, "the test runs on after it was stopped");
}

#[tokio::test]
async fn a_test_run_from_a_terminal_ends_with_the_command() {
    let (_folder, root) = project();
    let home = home(&root);
    let mut child = program(home.path())
        .args(["tests", "--run", "app/src/CartTest.java::CartTest::waits"])
        .current_dir(&root)
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("runs");
    let pid = nix::unistd::Pid::from_raw(i32::try_from(child.id()).expect("pid"));
    let stop = async {
        nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGINT).expect("a signal");
        let code = tokio::task::spawn_blocking(move || child.wait()).await.expect("join").expect("ended").code();
        assert_eq!(code, Some(130));
    };
    assert!(!writes_on_after(&root, stop).await, "the test runs on after Ctrl+C");
}

#[tokio::test]
async fn a_review_is_told_the_changed_lines_that_coverage_left() {
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let home = home(&root);
    let git = |args: &[&str]| {
        let o = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&root)
            .output()
            .expect("git");
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    put(&root, "src/cart.py", "def adds():\n    return 1\n");
    git(&["add", "."]);
    git(&["commit", "-qm", "first"]);
    put(&root, "src/cart.py", "def adds():\n    return 1\n\n\ndef takes():\n    return 2\n");
    let report = "TN:\nSF:src/cart.py\nDA:1,1\nDA:2,1\nDA:5,1\nDA:6,0\nend_of_record\n";
    put(home.path(), "lcov.info", report);
    let o = program(home.path())
        .args(["coverage", "--changed", "--since", "HEAD", "--report"])
        .arg(home.path().join("lcov.info"))
        .current_dir(&root)
        .output()
        .expect("runs");
    let said = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(o.status.success() && said.contains("src/cart.py"), "{said}");

    let ws = ca_workspace::Workspace::open(&root, &[]).expect("workspace");
    let mut ctx = ca_tools::Context::new(Arc::new(ws), None, Duration::from_secs(60));
    ctx.index = Some(ca_tools::code_index::shared(&root, Some(&home.path().join("data"))));
    let (facts, _) = ca_agent::review_facts::of_folder(&ctx, &root, &git(&["diff", "HEAD"])).await;
    assert!(facts.contains("Changed lines no test ran: src/cart.py:6"), "{facts}\n{said}");
}

/// Runs the program in `root`, with stand-ins of `home`'s `bin` before the machine's programs: its exit code and what
/// it said.
fn said(home: &Path, root: &Path, args: &[&str]) -> (Option<i32>, String) {
    let mut paths = vec![home.join("bin")];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
    let paths = std::env::join_paths(paths).expect("paths");
    let o = program(home).args(args).current_dir(root).env("PATH", paths).output().expect("runs");
    (o.status.code(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

fn stand_in(home: &Path, name: &str, script: &str) {
    let at = home.join("bin").join(name);
    put(home, &format!("bin/{name}"), script);
    std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o755)).expect("mode");
}

/// What Node 22 writes: `adds` passes and `adds two` fails, each run when the pattern is in its name.
const NODE: &str = r##"#!/bin/sh
echo "TAP version 13"
adds() { printf '# Subtest: adds\nok 1 - adds\n  ---\n  duration_ms: 0.5\n  ...\n'; }
two() { printf "# Subtest: adds two\nnot ok 2 - adds two\n  ---\n  location: '$PWD/sum.test.js:3:1'\n  failureType: 'testCodeFailure'\n  error: 'one too many'\n  ...\n"; }
case "$*" in
  *bad.test.js*) printf "# Subtest: bad.test.js\nnot ok 1 - bad.test.js\n  ---\n  failureType: 'testCodeFailure'\n  error: 'test failed'\n  ...\n1..1\n"; exit 1;;
  *nope*) printf '1..0\n# Subtest: sum.test.js\nok 1 - sum.test.js\n1..1\n# tests 1\n# pass 1\n';;
  *'^adds two'*) two; exit 1;;
  *'^adds('*) adds;;
  *) adds; two; exit 1;;
esac
"##;

#[test]
fn a_node_test_is_told_from_its_neighbours_and_from_one_that_is_not_there() {
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let home = home(&root);
    stand_in(home.path(), "node", NODE);
    put(&root, "package.json", r#"{"scripts": {"test": "node --test"}}"#);
    let text = "const test = require('node:test');\ntest('adds', () => {});\ntest('adds two', () => {});\n";
    put(&root, "sum.test.js", text);
    put(&root, "bad.test.js", "require('./nothere');\ntest('adds', () => {});\n");
    let of = |args: &[&str]| said(home.path(), &root, args);
    let (code, text) = of(&["tests", "--run", "sum.test.js::adds"]);
    assert_eq!(code, Some(0), "{text}");
    let (code, text) = of(&["tests", "--run", "sum.test.js::adds two"]);
    assert!(code == Some(1) && text.contains("failed: one too many (sum.test.js:3)"), "{text}");
    for (id, words) in [("sum.test.js::nope", "no test ran"), ("bad.test.js::adds", "bad.test.js")] {
        let (code, text) = of(&["tests", "--run", id]);
        assert!(code == Some(2) && text.contains(words), "{code:?} {text}");
        let (code, text) = of(&["flaky", id, "--runs", "3"]);
        assert!(code == Some(2) && text.contains("could not run it"), "{code:?} {text}");
        let (code, text) = of(&["flaky", id, "--runs", "3", "--json"]);
        assert!(code == Some(2) && text.contains("\"error\""), "{code:?} {text}");
    }
    let (code, text) = of(&["flaky", "sum.test.js::adds", "--runs", "3"]);
    assert!(code == Some(0) && text.contains("passed 3 of 3"), "{code:?} {text}");
    let (code, text) = of(&["flaky", "sum.test.js::adds two", "--runs", "3"]);
    assert!(code == Some(1) && text.contains("one too many"), "{code:?} {text}");
}

/// What unittest writes of Python 3.11 and of 3.14, which names what it could not load twice.
const PYTHON: &str = r##"#!/bin/sh
bad() { printf "E\n======================================================================\nERROR: $1\n----------------------------------------------------------------------\n$2\n\n----------------------------------------------------------------------\nRan $3 in 0.000s\n\nFAILED (errors=1)\n" >&2; exit 1; }
case "$*" in
  *test_calc.nope*) bad 'nope (unittest.loader._FailedTest.nope)' "AttributeError: module 'tests.test_calc' has no attribute 'nope'" '1 test';;
  *test_imp*) bad 'test_imp (unittest.loader._FailedTest)' "ImportError: Failed to import test module: test_imp\nTraceback (most recent call last):\n  File \"/w/tests/test_imp.py\", line 1, in <module>\n    import nothere\nModuleNotFoundError: No module named 'nothere'\n" '1 test';;
  *test_db*) bad 'setUpClass (tests.test_db.T)' 'Traceback (most recent call last):\n  File "/w/tests/test_db.py", line 5, in setUpClass\n    raise RuntimeError("no database")\nRuntimeError: no database' '0 tests';;
  *) printf '..\n----------------------------------------------------------------------\nRan 2 tests in 0.000s\n\nOK\n' >&2;;
esac
"##;

#[test]
fn a_python_test_that_is_not_there_or_not_loaded_never_passes() {
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let home = home(&root);
    stand_in(home.path(), "python3", PYTHON);
    let test = "import unittest\nclass T(unittest.TestCase):\n    def test_x(self):\n        pass\n";
    for n in ["calc", "imp", "db"] {
        put(&root, &format!("tests/test_{n}.py"), test);
    }
    let of = |args: &[&str]| said(home.path(), &root, args);
    for (id, words) in [
        ("tests/test_calc.py::nope", "has no attribute 'nope'"),
        ("tests/test_imp.py::T::test_x", "No module named 'nothere'"),
    ] {
        for args in [&["tests", "--run", id][..], &["flaky", id, "--runs", "3"]] {
            let (code, text) = of(args);
            assert!(code == Some(2) && text.contains(words), "{args:?}: {code:?} {text}");
        }
    }
    // What is set up for it failed, and so it did.
    for args in [&["tests", "--run", "tests/test_db.py::T::test_x"][..], &["flaky", "tests/test_db.py::T::test_x"]] {
        let (code, text) = of(args);
        assert!(code == Some(1) && text.contains("no database"), "{args:?}: {code:?} {text}");
    }
    let (code, text) = of(&["flaky", "tests/test_calc.py::T::test_x", "--runs", "3"]);
    assert!(code == Some(0) && text.contains("passed 3 of 3"), "{text}");
}

/// By the real cargo and the real unittest: what each says of a skipped test is what is read.
#[test]
fn a_test_its_own_mark_leaves_out_is_said_to_be_skipped() {
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let home = home(&root);
    let of = |args: &[&str]| said(home.path(), &root, args);
    put(&root, "Cargo.toml", "[package]\nname = \"small\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
    let rust = "#[cfg(test)]\nmod tests {\n    #[test]\n    #[ignore = \"needs a disk\"]\n    fn left_out() {\n        panic!();\n    }\n    #[test]\n    fn left_out_not() {}\n}\n";
    put(&root, "src/lib.rs", rust);
    let (code, text) = of(&["tests", "--run", "src/lib.rs::tests::left_out"]);
    assert!(code == Some(2) && text.contains("skipped: it is skipped by its own mark"), "{code:?} {text}");
    let (code, text) = of(&["tests", "--run", "src/lib.rs::tests::left_out", "--json"]);
    let last: Value = text.lines().rev().find_map(|l| serde_json::from_str(l).ok()).expect("json");
    assert!(code == Some(2) && last["status"] == "skipped", "{code:?} {text}");
    let (code, text) = of(&["tests", "--run", "src/lib.rs::tests::left_out_not"]);
    assert_eq!(code, Some(0), "{text}");
    let (code, text) = of(&["flaky", "src/lib.rs::tests::left_out", "--runs", "3"]);
    assert!(code == Some(2) && text.contains("skipped by its own mark"), "{code:?} {text}");
}

#[test]
fn a_skipped_unittest_is_said_to_be_skipped() {
    // The machine's own Python; without one there is nothing to read.
    if !std::process::Command::new("python3").arg("--version").output().is_ok_and(|o| o.status.success()) {
        println!("skipped: no python3 here");
        return;
    }
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let home = home(&root);
    let of = |args: &[&str]| said(home.path(), &root, args);
    let test = "import unittest\nclass T(unittest.TestCase):\n    @unittest.skip('no database')\n    def test_x(self):\n        self.fail()\n    def test_y(self):\n        pass\n@unittest.skip('whole')\nclass W(unittest.TestCase):\n    def test_z(self):\n        self.fail()\n";
    put(&root, "tests/__init__.py", "");
    put(&root, "tests/test_calc.py", test);
    for id in ["tests/test_calc.py::T::test_x", "tests/test_calc.py::W::test_z"] {
        let (code, text) = of(&["tests", "--run", id]);
        assert!(code == Some(2) && text.contains("skipped: it is skipped by its own mark"), "{code:?} {text}");
    }
    let (code, text) = of(&["tests", "--run", "tests/test_calc.py::T::test_y"]);
    assert_eq!(code, Some(0), "{text}");
}

#[test]
fn a_trusted_projects_own_check_is_the_one_named() {
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let home = home(&root);
    let git = |args: &[&str]| {
        let who = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"];
        let o = Command::new("git").args(who).args(args).current_dir(&root).output().expect("git");
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    };
    git(&["init", "-q", "-b", "main"]);
    put(&root, "go.mod", "module x\n");
    put(&root, ".code-arena/settings.json", r#"{"verify.command": "make ci"}"#);
    git(&["add", "."]);
    git(&["commit", "-qm", "first"]);
    let (code, text) = said(home.path(), &root, &["tests", "--changed"]);
    assert!(code == Some(0) && text.contains("Nothing changed. Run `make ci`"), "{text}");
    put(&root, "a.go", "package x\n");
    let changed = || said(home.path(), &root, &["tests", "--changed"]).1;
    assert!(changed().contains("`make ci`"), "{}", changed());
    put(home.path(), "data/trust.json", r#"{"folders": {}}"#);
    assert!(!changed().contains("make ci"), "a folder that is not trusted names nothing to run");
    assert!(changed().contains("go test ./..."), "{}", changed());
}

#[test]
fn coverage_that_could_not_be_measured_ends_with_two() {
    let folder = tempfile::tempdir().expect("folder");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let home = home(&root);
    let of = |args: &[&str]| said(home.path(), &root, &[&["coverage", "--changed"], args].concat());
    let (code, text) = of(&[]);
    assert!(code == Some(2) && text.contains("in no git repository"), "{code:?} {text}");
    let o = Command::new("git").args(["init", "-q"]).current_dir(&root).status().expect("git");
    assert!(o.success());
    put(&root, "a.go", "package x\nfunc A() {}\n");
    put(home.path(), "jacoco.xml", "<report name=\"x\"><package name=\"p\"/></report>");
    put(home.path(), "cover.out", "mode: set\nexample.com/x/b.go:1.1,2.2 1 1\n");
    for report in ["jacoco.xml", "none.info", "cover.out"] {
        let at = home.path().join(report).display().to_string();
        let (code, text) = of(&["--report", &at]);
        assert_eq!(code, Some(2), "{report}: {text}");
        let (code, text) = of(&["--report", &at, "--json"]);
        assert!(code == Some(2) && text.trim_start().starts_with('{'), "{report}: {text}");
    }
}

/// The IDE makes the backup that is due as it is opened.
#[tokio::test(flavor = "multi_thread")]
async fn the_ide_makes_the_backup_that_is_due() {
    let (_folder, root) = project();
    let home = home(&root);
    let drive = tempfile::tempdir().expect("drive");
    put(drive.path(), ".code-arena-backups", "");
    let file = home.path().join("config/settings.json");
    let mut own: Value = serde_json::from_slice(&std::fs::read(&file).expect("read")).expect("json");
    own["backup.folder"] = json!(drive.path());
    std::fs::write(&file, own.to_string()).expect("write");
    let _ide = ide(home.path(), &root, "http://127.0.0.1:9").await;
    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    let made = || {
        let mut all = std::fs::read_dir(drive.path()).expect("drive").flatten();
        all.any(|e| e.file_name().to_string_lossy().ends_with(".zip"))
    };
    while !made() {
        assert!(std::time::Instant::now() < deadline, "no backup was made");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
