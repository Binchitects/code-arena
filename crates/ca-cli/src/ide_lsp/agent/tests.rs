use std::sync::atomic::AtomicBool;

use super::super::uris::{Uris, file_uri};
use super::*;

/// A server that is only a watch, played by the test: what is sent to it is read from the channel.
struct Fake {
    watch: Arc<Watch>,
    sent: mpsc::Receiver<Option<Value>>,
    nav: Arc<Nav>,
    root: PathBuf,
    _dir: tempfile::TempDir,
}

fn fake(wait: Duration) -> Fake {
    let dir = tempfile::tempdir().expect("temp");
    let root = std::fs::canonicalize(dir.path()).expect("real");
    std::fs::write(root.join("a.rs"), "fn go() {}\nfn main() { go() }\n").expect("write");
    let (to, sent) = mpsc::channel();
    let ready = Arc::new(AtomicBool::new(true));
    let watch = Arc::new(Watch::new(vec!["rust".into()], Arc::new(Uris::new(&root)), to, ready));
    let servers = Arc::new(Servers::default());
    servers.adopt("fake", &root, watch.clone());
    Fake { watch, sent, nav: Arc::new(Nav::new(servers).waiting(wait)), root, _dir: dir }
}

const LONG: Duration = Duration::from_secs(60);

impl Fake {
    /// A question asked beside the test, which plays the server meanwhile.
    fn ask(&self, about: About, near: usize) -> tokio::task::JoinHandle<Result<Said<Found>, String>> {
        let (nav, file) = (self.nav.clone(), self.root.join("a.rs"));
        tokio::spawn(async move { nav.symbol(about, &file, "go", Some(near)).await })
    }

    /// The next message with this method; what comes before it is passed over.
    fn next(&self, method: &str) -> Value {
        loop {
            let m = self.sent.recv_timeout(Duration::from_secs(30)).expect("sent").expect("a message");
            if m["method"] == method {
                return m;
            }
        }
    }

    fn says(&self, id: &Value, result: Value) -> bool {
        self.watch.asking.answered(&json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }

    fn window(&self, method: &str, params: Value) {
        self.watch.window_said(&json!({"method": method, "params": params}));
    }
}

#[test]
fn only_an_answer_to_the_agents_own_request_is_taken_from_the_window() {
    let f = fake(LONG);
    for theirs in [json!(1), json!("1"), json!("codeArena"), json!(null), json!("w-codeArena/agent/1")] {
        assert!(!f.says(&theirs, json!([])), "{theirs}");
    }
    // One nobody waits for (it came too late) is taken all the same: the window never asked it.
    assert!(f.says(&json!("codeArena/agent/77"), json!([])));
    assert!(f.says(&json!("codeArena/agent/x"), json!([])));
    // A request of the server's goes to the window, whatever its id.
    let request = json!({"id": "codeArena/agent/1", "method": "workspace/configuration"});
    assert!(!f.watch.asking.answered(&request));
    assert!(is_drivers(&json!("codeArena/shutdown")) && !is_drivers(&json!(4)));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_hangs_is_waited_for_no_longer_than_the_limit_and_told_that_nobody_waits() {
    let f = fake(Duration::from_millis(300));
    let clock = std::time::Instant::now();
    let why = f.ask(About::References, 1).await.expect("joined").expect_err("no answer");
    assert!(why.contains("fake did not answer in 1 seconds"), "{why}");
    assert!(clock.elapsed() < Duration::from_secs(20));
    let asked = f.next("textDocument/references");
    let cancelled = f.next("$/cancelRequest");
    assert_eq!(cancelled["params"]["id"], asked["id"]);
    assert!(f.says(&asked["id"], json!([])), "its late answer is not the window's");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_ends_or_refuses_is_the_reason_at_once() {
    let f = fake(LONG);
    let asked = f.ask(About::Hover, 1);
    let q = f.next("textDocument/hover");
    let error = json!({"code": -32601, "message": "Unhandled method"});
    assert!(f.watch.asking.answered(&json!({"id": q["id"], "error": error})));
    assert_eq!(asked.await.expect("joined"), Err("fake does not answer this".into()));
    // One in the middle of a change is asked again.
    let asked = f.ask(About::Hover, 1);
    let q = f.next("textDocument/hover");
    f.watch.asking.answered(&json!({"id": q["id"], "error": {"code": -32801, "message": "content modified"}}));
    let q = f.next("textDocument/hover");
    f.says(&q["id"], json!({"contents": {"kind": "markdown", "value": "fn go()"}}));
    assert_eq!(asked.await.expect("joined").expect("answer").got, Found::Words("fn go()".into()));
    let asked = f.ask(About::Definition, 1);
    f.next("textDocument/definition");
    f.watch.end();
    assert_eq!(asked.await.expect("joined"), Err("fake ended".into()));
    let why = f.ask(About::Definition, 1).await.expect("joined").expect_err("ended");
    assert_eq!(why, "fake is still starting");
}

#[tokio::test(flavor = "multi_thread")]
async fn no_server_and_one_of_another_language_answer_at_once() {
    let f = fake(LONG);
    std::fs::write(f.root.join("a.py"), "go\n").expect("write");
    let why = f.nav.symbol(About::Hover, &f.root.join("a.py"), "go", None).await.expect_err("none");
    assert_eq!(why, "no language server runs for python files");
    let none = Nav::new(Arc::default());
    assert_eq!(none.problems(None).await.expect_err("none"), "no language server runs");
    assert!(!none.serves(&f.root.join("a.rs")) && f.nav.serves(&f.root.join("a.rs")));
    assert!(f.sent.try_recv().is_err(), "nothing was sent");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_is_opened_once_asked_at_the_symbol_and_told_again_when_it_changed_on_disk() {
    let f = fake(LONG);
    let uri = file_uri(&f.root.join("a.rs"));
    f.watch.busy.said(&json!({"token": 1, "value": {"kind": "begin", "title": "Indexing", "percentage": 3}}));
    f.watch.busy.said(&json!({"token": 1, "value": {"kind": "report", "percentage": 45}}));
    let asked = f.ask(About::References, 2);
    assert_eq!(f.next("textDocument/didOpen")["params"]["textDocument"]["uri"], uri);
    let q = f.next("textDocument/references");
    assert_eq!(q["params"]["position"], json!({"line": 1, "character": 12}));
    assert!(q["id"].as_str().is_some_and(|i| i.starts_with("codeArena/agent/")));
    let range = json!({"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 5}});
    let std = "file:///usr/lib/std.rs";
    f.says(
        &q["id"],
        json!([{"uri": uri, "range": range}, {"targetUri": std, "targetRange": range, "targetSelectionRange": range}]),
    );
    let said = asked.await.expect("joined").expect("answer");
    assert_eq!((said.line, said.busy.as_deref(), said.note), (Some(2), Some("Indexing 45%"), None));
    let place = |file: PathBuf| Place { file, line: 1, col: 4 };
    assert_eq!(said.got, Found::Places(vec![place(f.root.join("a.rs")), place("/usr/lib/std.rs".into())]));
    f.watch.busy.said(&json!({"token": 1, "value": {"kind": "end"}}));
    assert_eq!(f.watch.busy.now(), None);

    // Asked again, the file as it was: the question alone goes. Written since (longer, so that the change shows on a
    // disk with coarse times): the server is told first.
    let asked = f.ask(About::Definition, 1);
    let first = f.sent.recv_timeout(Duration::from_secs(30)).expect("sent").expect("a message");
    assert_eq!(first["method"], "textDocument/definition");
    f.says(&first["id"], json!({"uri": uri, "range": range}));
    assert_eq!(asked.await.expect("joined").expect("answer").got, Found::Places(vec![place(f.root.join("a.rs"))]));
    std::fs::write(f.root.join("a.rs"), "// moved down\nfn go() {}\n").expect("write");
    let asked = f.ask(About::Definition, 1);
    let change = f.next("textDocument/didChange");
    assert_eq!(change["params"]["textDocument"]["version"], 2);
    let q = f.next("textDocument/definition");
    assert_eq!(q["params"]["position"]["line"], 1);
    f.says(&q["id"], Value::Null);
    assert_eq!(asked.await.expect("joined").expect("answer").got, Found::Places(vec![]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_the_window_changed_is_asked_about_as_the_window_shows_it_and_never_told_by_the_driver() {
    let f = fake(LONG);
    let doc =
        |version: i64| json!({"uri": "file:///a.rs", "version": version, "text": "fn go() {}\nfn main() { go() }\n"});
    f.window("textDocument/didOpen", json!({"textDocument": doc(1)}));
    let top = json!({"line": 0, "character": 0});
    let change = json!([{"range": {"start": top, "end": top}, "text": "// one\n// two\n"}]);
    f.window("textDocument/didChange", json!({"textDocument": doc(2), "contentChanges": change}));
    let asked = f.ask(About::Definition, 1);
    let first = f.sent.recv_timeout(Duration::from_secs(30)).expect("sent").expect("a message");
    assert_eq!(
        (first["method"].as_str(), &first["params"]["position"]["line"]),
        (Some("textDocument/definition"), &json!(2))
    );
    f.says(&first["id"], json!([]));
    let said = asked.await.expect("joined").expect("answer");
    assert!(said.note.is_some_and(|n| n.contains("not saved")));
}

#[tokio::test(flavor = "multi_thread")]
async fn problems_are_what_is_published_for_the_files_newest_text() {
    let f = fake(LONG);
    let uri = file_uri(&f.root.join("a.rs"));
    let publish = |version: i64, items: Value| {
        f.watch.server_said(&json!({"method": "textDocument/publishDiagnostics",
            "params": {"uri": uri, "version": version, "diagnostics": items}}));
    };
    let item = |severity: i64, message: &str| {
        json!({"severity": severity, "message": message,
        "range": {"start": {"line": 1, "character": 2}, "end": {"line": 1, "character": 3}}})
    };
    let ask = || {
        let (nav, file) = (f.nav.clone(), f.root.join("a.rs"));
        tokio::spawn(async move { nav.problems(Some(&file)).await })
    };
    let asked = ask();
    f.next("textDocument/didOpen");
    // An empty list first, then what is wrong: the second is the answer.
    publish(1, json!([]));
    publish(1, json!([item(1, "bad"), item(2, "unused"), item(4, "a hint")]));
    let said = asked.await.expect("joined").expect("answer");
    let got: Vec<(Severity, &str, usize, usize)> =
        said.got.iter().map(|p| (p.severity, p.message.as_str(), p.line, p.col)).collect();
    assert_eq!(got, [(Severity::Error, "bad", 2, 3), (Severity::Warning, "unused", 2, 3)]);
    // The same text again: answered from what is published, nothing sent.
    assert_eq!(ask().await.expect("joined").expect("answer").got.len(), 2);
    assert!(f.sent.try_recv().is_err());
    let all = f.nav.problems(None).await.expect("answer");
    assert_eq!((all.got.len(), all.server.as_str()), (2, "fake"));
    assert_eq!(all.got[0].file, f.root.join("a.rs"));
}

/// What a server that names no version publishes for a file.
fn publish(f: &Fake, items: Value) {
    let uri = file_uri(&f.root.join("a.rs"));
    let params = json!({"uri": uri, "diagnostics": items});
    f.watch.server_said(&json!({"method": "textDocument/publishDiagnostics", "params": params}));
}

fn bad() -> Value {
    json!([{"severity": 1, "message": "bad", "range": {"start": {"line": 0, "character": 0}}}])
}

fn ask_problems(f: &Fake, file: Option<PathBuf>) -> tokio::task::JoinHandle<Result<Said<Vec<Problem>>, String>> {
    let nav = f.nav.clone();
    tokio::spawn(async move { nav.problems(file.as_deref()).await })
}

#[tokio::test(flavor = "multi_thread")]
async fn what_was_published_for_an_older_text_is_not_taken_for_the_newest_ones() {
    let f = fake(LONG);
    let file = f.root.join("a.rs");
    let asked = ask_problems(&f, Some(file.clone()));
    f.next("textDocument/didOpen");
    publish(&f, bad());
    assert_eq!(asked.await.expect("joined").expect("answer").got.len(), 1);
    // Put right on disk (by a command): the old error is of the text before, for the file and for the project.
    for (of, text) in [(Some(file.clone()), "fn go() {} // right\n"), (None, "fn go() {} // right again\n")] {
        publish(&f, bad());
        std::fs::write(&file, text).expect("write");
        let asked = ask_problems(&f, of);
        f.next("textDocument/didChange");
        publish(&f, json!([]));
        assert_eq!(asked.await.expect("joined").expect("answer").got, [], "{text}");
    }
    // One that never looks at the new text is said to be behind, also when it is asked a second time.
    let quick = Nav::new(f.nav.servers.clone()).waiting(Duration::from_millis(200));
    publish(&f, bad());
    std::fs::write(&file, "fn go() {} // and once more\n").expect("write");
    for _ in 0..2 {
        let said = quick.problems(Some(&file)).await.expect("answer");
        assert!(said.got.len() == 1 && said.note.is_some_and(|n| n.contains("newest text yet")));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_was_published_before_the_window_changed_a_file_is_not_of_what_it_shows() {
    let f = fake(LONG);
    let doc = json!({"uri": "file:///a.rs", "version": 1, "text": "fn go() {}\n"});
    f.window("textDocument/didOpen", json!({"textDocument": doc}));
    publish(&f, bad());
    f.window("textDocument/didChange", json!({"textDocument": doc, "contentChanges": [{"text": "fn go() { }\n"}]}));
    let quick = Nav::new(f.nav.servers.clone()).waiting(Duration::from_millis(200));
    let said = quick.problems(Some(&f.root.join("a.rs"))).await.expect("answer");
    assert!(said.note.is_some_and(|n| n.contains("not saved") && n.contains("newest text yet")));
    publish(&f, json!([]));
    assert_eq!(quick.problems(Some(&f.root.join("a.rs"))).await.expect("answer").got, []);
}

#[test]
fn a_file_the_window_opened_meanwhile_is_never_told_from_the_disk() {
    let f = fake(LONG);
    let key = f.watch.key(&f.root.join("a.rs")).expect("inside");
    assert!(f.watch.tell(&key, "rust", "disk", None).is_some());
    // The window opens it while the driver reads it from the disk: its own document is closed, and stays so.
    f.window("textDocument/didOpen", json!({"textDocument": {"uri": key, "version": 1, "text": "shown"}}));
    f.next("textDocument/didClose");
    assert!(f.watch.tell(&key, "rust", "disk", None).is_none());
    assert!(f.sent.try_recv().is_err(), "nothing was sent over the window's text");
    f.window("textDocument/didClose", json!({"textDocument": {"uri": key}}));
    assert!(f.watch.tell(&key, "rust", "disk", None).is_some());
}

#[test]
fn a_place_of_any_number_is_read() {
    let f = fake(LONG);
    let at = json!({"line": u64::MAX, "character": u64::MAX});
    let far = places(&json!({"uri": "file:///x", "range": {"start": at}}), &f.watch);
    assert_eq!((far[0].line, far[0].col), (usize::MAX, usize::MAX));
    assert_eq!(problems(Path::new("/x"), &[json!({"range": {"start": at}})])[0].line, usize::MAX);
    assert_eq!(places(&json!({"uri": "file:///x", "range": {"start": {"line": -1}}}), &f.watch)[0].line, 1);
}

#[test]
fn a_hovers_contents_are_read_in_each_form_the_protocol_has() {
    assert_eq!(words(&json!("plain ")), "plain");
    assert_eq!(words(&json!([{"language": "rust", "value": "fn a()"}, "", "docs"])), "```rust\nfn a()\n```\n\ndocs");
    assert_eq!(words(&json!({"kind": "plaintext", "value": "x"})), "x");
    assert_eq!(words(&Value::Null), "");
}
