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
