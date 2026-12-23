use std::io::{BufReader, Read};
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
#[cfg(unix)]
use tokio::sync::broadcast;

use super::relay::{self, Asked, Servers, Setup, read_frame, write_frame};
use super::*;

/// A folder, the servers' setting, and whether the folder is trusted.
fn setup(root: &Path, setting: Value, trusted: bool, off: &[&str]) -> Setup {
    let off: Vec<String> = off.iter().map(|s| s.to_string()).collect();
    Setup {
        root: root.to_path_buf(),
        data: root.join(".data"),
        home: None,
        env: passed(),
        ask: Arc::new(move || Asked { setting: setting.clone(), off: off.clone(), trusted, sandbox: Ok(None) }),
    }
}

/// What the faces were told, until `until` holds of the last or ten seconds went by.
#[cfg(unix)]
fn heard(rx: &mut broadcast::Receiver<String>, mut until: impl FnMut(&Value) -> bool) -> Vec<Value> {
    let mut all = Vec::new();
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        match rx.try_recv() {
            Ok(t) => {
                let v: Value = serde_json::from_str(&t).expect("json");
                let done = until(&v);
                all.push(v);
                if done {
                    return all;
                }
            }
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    panic!("not heard: {all:#?}");
}

#[cfg(unix)]
fn state(v: &Value, server: &str, state: &str) -> bool {
    v["type"] == "lsp_state" && v["server"] == server && v["state"] == state
}

#[cfg(unix)]
#[test]
fn a_servers_messages_go_both_ways_rewritten_and_another_window_takes_it_over() {
    let d = tempfile::tempdir().expect("temp");
    let root = std::fs::canonicalize(d.path()).expect("real");
    // `cat` says back what it is sent: what reached it is what comes back.
    let s = setup(&root, json!({"echo": {"command": ["cat"], "languages": ["plaintext"]}}), true, &[]);
    let (out, mut rx) = broadcast::channel(256);
    let servers = Arc::new(Servers::default());
    servers.start("echo", Some("w1".into()), s.clone(), &out);
    let started = heard(&mut rx, |v| v["type"] == "lsp_state");
    assert!(state(&started[0], "echo", "running"), "{started:?}");
    assert_eq!(started[0]["client"], "w1");
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"rootUri": "file:///elsewhere", "capabilities": {}}});
    servers.relay("echo", Some("w1".into()), init, &out);
    let open = json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {"uri": "file:///src/a.txt", "text": "file:///x"}}});
    servers.relay("echo", Some("w1".into()), open, &out);
    let back = heard(&mut rx, |v| v["msg"]["method"] == "textDocument/didOpen");
    assert_eq!(back.len(), 2, "in the order sent: {back:?}");
    let p = &back[0]["msg"]["params"];
    assert_eq!(p["rootPath"], root.display().to_string(), "the driver decides the folder");
    assert_eq!(p["rootUri"], "file:///", "the folder's own URI, as the window's");
    assert_eq!(p["processId"], std::process::id());
    assert_eq!(p["workspaceFolders"][0]["uri"], "file:///");
    assert_eq!(p["initializationOptions"], json!({}));
    assert_eq!(back[1]["msg"]["params"]["textDocument"], json!({"uri": "file:///src/a.txt", "text": "file:///x"}));
    assert_eq!((&back[1]["server"], &back[1]["client"]), (&json!("echo"), &json!("w1")));
    assert_eq!(servers.seen("echo").state, "running");
    // Another window starts it: the first is told, and the server is its own.
    servers.start("echo", Some("w2".into()), s.clone(), &out);
    let taken = heard(&mut rx, |v| state(v, "echo", "running"));
    let ended = taken.iter().find(|v| v["msg"]["method"] == "codeArena/ended").expect("told");
    assert_eq!((&ended["client"], &ended["msg"]["params"]["takenOver"]), (&json!("w1"), &json!(true)));
    assert!(taken.iter().any(|v| state(v, "echo", "taken") && v["client"] == "w1"));
    assert_eq!(taken.last().expect("last")["client"], "w2");
    assert_eq!(servers.seen("echo").client.as_deref(), Some("w2"));
    // The first window's request is answered with an error; the same window's second start starts nothing.
    servers.relay("echo", Some("w1".into()), json!({"jsonrpc": "2.0", "id": 5, "method": "textDocument/hover"}), &out);
    let refused = heard(&mut rx, |v| v["type"] == "lsp_msg");
    assert_eq!((&refused[0]["client"], &refused[0]["msg"]["error"]["code"]), (&json!("w1"), &json!(-32803)));
    servers.start("echo", Some("w2".into()), s, &out);
    assert!(state(&heard(&mut rx, |v| v["type"] == "lsp_state")[0], "echo", "running"));
    // Stopped: shutdown and exit, then the end said.
    servers.stop("echo", Some("w2".into()), &out);
    let stopped = heard(&mut rx, |v| state(v, "echo", "stopped"));
    let ended = stopped.iter().find(|v| v["msg"]["method"] == "codeArena/ended").expect("told");
    assert_eq!(ended["msg"]["params"]["stopped"], true);
    assert_eq!(servers.log("echo")["running"], false);
    assert!(servers.running().is_empty());
}

#[cfg(unix)]
#[test]
fn a_server_that_ends_by_itself_is_started_again_three_times_in_three_minutes() {
    let d = tempfile::tempdir().expect("temp");
    let body = r#"{"jsonrpc":"2.0","id":1,"result":{}}"#;
    // It answers initialize, says a line on its standard error, and ends.
    let script = format!(
        "read -r x; printf 'Content-Length: {}\\r\\n\\r\\n%s' '{body}'; echo oops >&2; sleep 0.2; exit 3",
        body.len()
    );
    let s = setup(d.path(), json!({"once": {"command": ["sh", "-c", script], "languages": ["plaintext"]}}), true, &[]);
    let (out, mut rx) = broadcast::channel(256);
    let servers = Arc::new(Servers::default());
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}});
    for n in 1..=4 {
        servers.start("once", None, s.clone(), &out);
        servers.relay("once", None, init.clone(), &out);
        let said = heard(&mut rx, |v| v["msg"]["method"] == "codeArena/ended");
        assert!(said.iter().any(|v| v["msg"]["result"] == json!({})), "the answer reached the window");
        let p = &said.last().expect("ended")["msg"]["params"];
        assert_eq!(p["exitCode"], 3);
        assert!(p["reason"].as_str().expect("reason").ends_with("(exit code 3). oops"), "{p}");
        assert_eq!(p["restart"], n <= 3, "start {n}");
        let st = heard(&mut rx, |v| v["type"] == "lsp_state");
        assert_eq!(st[0]["state"], if n <= 3 { "stopped" } else { "failed" });
    }
    assert_eq!(servers.seen("once").state, "failed");
    assert_eq!(servers.log("once")["lines"], json!(["oops"]));
    assert_eq!(servers.log("once")["exit"], 3);
    // Restart forgets the count; one that never answered initialize is not started again.
    let s =
        setup(d.path(), json!({"once": {"command": ["sh", "-c", "exit 2"], "languages": ["plaintext"]}}), true, &[]);
    servers.restart("once", None, s, &out);
    let said = heard(&mut rx, |v| v["msg"]["method"] == "codeArena/ended");
    assert_eq!(said.last().expect("ended")["msg"]["params"]["restart"], false);
}

#[cfg(unix)]
#[test]
fn a_start_is_refused_untrusted_unknown_off_missing_or_past_six() {
    let d = tempfile::tempdir().expect("temp");
    let (out, mut rx) = broadcast::channel(256);
    let servers = Arc::new(Servers::default());
    let cat = json!({"command": ["cat"], "languages": ["plaintext"]});
    let setting = json!({"a": cat, "b": cat, "c": cat, "d": cat, "e": cat, "f": cat, "g": cat,
        "nowhere": {"command": ["/no/such/server"], "languages": ["x"]}});
    let refused = |servers: &Arc<Servers>, rx: &mut broadcast::Receiver<String>, id: &str, s: Setup| {
        servers.start(id, None, s, &out);
        heard(rx, |v| v["type"] == "lsp_state").remove(0)
    };
    let r = refused(&servers, &mut rx, "a", setup(d.path(), setting.clone(), false, &[]));
    assert_eq!((&r["kind"], &r["state"]), (&json!("not_trusted"), &json!("restricted")));
    assert!(r["error"].as_str().expect("error").contains("trust the folder"));
    assert_eq!(servers.log("a")["refused"], Value::Null, "a refusal for the trust is not the server's");
    let r = refused(&servers, &mut rx, "zzz", setup(d.path(), setting.clone(), true, &[]));
    assert_eq!(r["kind"], "missing");
    let r = refused(&servers, &mut rx, "a", setup(d.path(), setting.clone(), true, &["a"]));
    assert_eq!((&r["kind"], &r["state"]), (&json!("off"), &json!("off")));
    let r = refused(&servers, &mut rx, "nowhere", setup(d.path(), setting.clone(), true, &[]));
    assert_eq!(r["kind"], "missing");
    assert!(r["install"].as_str().expect("install").starts_with("Give its command"));
    assert!(servers.log("nowhere")["refused"].as_str().expect("kept").contains("is not there"));
    for id in ["a", "b", "c", "d", "e", "f"] {
        let r = refused(&servers, &mut rx, id, setup(d.path(), setting.clone(), true, &[]));
        assert_eq!(r["state"], "running", "{id}: {r}");
    }
    let r = refused(&servers, &mut rx, "g", setup(d.path(), setting.clone(), true, &[]));
    assert_eq!(r["kind"], "too_many");
    // The folder's trust taken back: every one stops, its window told.
    servers.stop_all("The folder is no longer trusted.", None);
    let mut ended = 0;
    heard(&mut rx, |v| {
        if v["msg"]["method"] == "codeArena/ended" {
            assert_eq!(v["msg"]["params"]["reason"], "The folder is no longer trusted.");
            ended += 1;
        }
        ended == 6
    });
    assert!(servers.running().is_empty());
}

#[test]
fn frames_are_read_whole_from_any_pieces_and_what_is_not_the_protocol_is_said() {
    /// A reader that gives one byte at a time.
    struct Slow<'a>(&'a [u8]);
    impl Read for Slow<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            match (self.0.split_first(), buf.is_empty()) {
                (Some((b, rest)), false) => {
                    buf[0] = *b;
                    self.0 = rest;
                    Ok(1)
                }
                _ => Ok(0),
            }
        }
    }
    let mut bytes = Vec::new();
    write_frame(&mut bytes, r#"{"a":1}"#).expect("w");
    bytes.extend_from_slice(b"Content-Type: x\r\ncontent-length: 4\r\n\r\nnope");
    write_frame(&mut bytes, "{\"b\":\"\u{e9}\"}").expect("w");
    let mut r = BufReader::with_capacity(1, Slow(&bytes));
    assert_eq!(read_frame(&mut r, 100).expect("a"), Some(json!({"a": 1})));
    assert_eq!(
        read_frame(&mut r, 100).expect("b"),
        Some(json!({"b": "\u{e9}"})),
        "a body that is not JSON is passed over"
    );
    assert_eq!(read_frame(&mut r, 100).expect("end"), None);
    let bad = |b: &[u8]| read_frame(&mut BufReader::new(b), 100).expect_err("bad").kind();
    assert_eq!(bad(b"garbage\r\n\r\n"), std::io::ErrorKind::InvalidData);
    assert_eq!(bad(b"X: 1\r\n\r\n{}"), std::io::ErrorKind::InvalidData);
    assert_eq!(bad(b"Content-Length: 1000\r\n\r\n{}"), std::io::ErrorKind::InvalidData);
}

#[test]
fn the_listing_says_each_servers_state() {
    let d = tempfile::tempdir().expect("temp");
    let servers = Servers::default();
    let setting = json!({"lua": {"command": ["/no/lua"], "languages": ["lua"]}, "bash": {"disabled": true}});
    let s = setup(d.path(), setting.clone(), false, &["yaml"]);
    let s = Setup { env: Vec::new(), ..s };
    let items = list(&servers, &s, &setting, &["yaml".to_string()], false);
    assert_eq!(items[0]["id"], "lua");
    assert_eq!(items.len(), 1 + catalog::CATALOG.len());
    let by = |id: &str| items.iter().find(|i| i["id"] == id).expect("item").clone();
    assert_eq!((by("lua")["state"].clone(), by("lua")["found"].clone()), (json!("missing"), json!(false)));
    assert_eq!(by("yaml")["state"], "off");
    assert_eq!(by("bash")["install"], Value::Null, "one turned off is not offered to install");
    assert!(by("gopls")["install"].as_str().expect("hint").starts_with("go install"));
    assert_eq!(by("css")["languages"], json!(["css", "scss", "less"]));
    assert!(named("rust-analyzer") && named("csharp-ls") && !named("../x") && !named(""));
}

#[test]
fn initialize_is_given_the_folder_and_the_options() {
    let found = catalog::Found {
        name: "x".into(),
        program: "/bin/x".into(),
        args: vec![],
        env: vec![],
        options: json!({"o": 1}).as_object().cloned().expect("o"),
        settings: Default::default(),
        given: true,
    };
    let mut m = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize"});
    relay::initialize(&mut m, Path::new("/w/proj"), &found, true);
    assert_eq!(m["params"]["processId"], Value::Null, "a sandboxed server is given no process id");
    assert_eq!(m["params"]["workspaceFolders"], json!([{"uri": "file:///w/proj", "name": "proj"}]));
    assert_eq!(m["params"]["initializationOptions"], json!({"o": 1}));
}

#[cfg(unix)]
#[test]
fn as_the_ide_ends_every_server_has_ended_when_the_stop_returns() {
    let d = tempfile::tempdir().expect("temp");
    let (out, mut rx) = broadcast::channel(256);
    let servers = Arc::new(Servers::default());
    let cat = json!({"command": ["cat"], "languages": ["plaintext"]});
    let setting = json!({"a": cat, "b": cat});
    for id in ["a", "b"] {
        servers.start(id, None, setup(d.path(), setting.clone(), true, &[]), &out);
        let r = heard(&mut rx, |v| v["type"] == "lsp_state").remove(0);
        assert_eq!(r["state"], "running", "{id}: {r}");
    }
    let clock = Instant::now();
    servers.stop_all_ended("Code Arena is closing.");
    assert!(servers.running().is_empty(), "both stopped and waited for");
    assert!(clock.elapsed() < relay::STOP_WAIT * 2, "side by side: {:?}", clock.elapsed());
}

mod diagnostics {
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;

    use ca_tools::diagnostics::Diagnostics;

    use super::super::diagnose::{self, Lsp};
    use super::super::relay::Watch;
    #[cfg(unix)]
    use ca_tools::diagnostics::{Answer, Change};

    use super::super::uris::Uris;
    use super::*;

    fn error(line: u64, col: u64, message: &str) -> Value {
        json!({"severity": 1, "range": {"start": {"line": line, "character": col}, "end": {"line": line, "character": col + 1}}, "message": message})
    }

    #[cfg(unix)]
    fn publish(uri: &str, version: Option<i64>, items: Vec<Value>) -> Value {
        json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "version": version, "diagnostics": items}})
    }

    #[test]
    fn the_errors_are_lines_of_path_line_column_and_message() {
        let warn = json!({"severity": 2, "range": {"start": {"line": 0, "character": 0}}, "message": "unused"});
        let items = vec![
            error(4, 8, "second"),
            warn,
            error(1, 2, "first\n  spread over\r\nlines"),
            json!({"range": {"start": {"line": 0, "character": 0}}, "message": "no severity"}),
        ];
        assert_eq!(
            diagnose::shown_lines("src/a.rs", &items).as_deref(),
            Some("src/a.rs:2:3 first spread over lines\nsrc/a.rs:5:9 second")
        );
        assert_eq!(diagnose::shown_lines("a.rs", &[]), None);
        assert_eq!(
            diagnose::shown_lines("a.rs", &[json!({"severity": 2, "message": "w"}), json!({"severity": 4})]),
            None
        );
    }

    #[test]
    fn at_most_ten_lines_and_messages_cut_at_two_hundred_characters() {
        let long = "é".repeat(250);
        let many: Vec<Value> = (0..14).map(|i| error(13 - i, 0, &long)).collect();
        let text = diagnose::shown_lines("a.rs", &many).expect("lines");
        let rows: Vec<&str> = text.lines().collect();
        assert_eq!(rows.len(), 10);
        assert_eq!(rows[0], format!("a.rs:1:1 {}", "é".repeat(200)));
        assert_eq!(rows[9], format!("a.rs:10:1 {}", "é".repeat(200)));
    }

    /// A server that is only a watch: what is sent to it is read from the channel, and what it publishes is said
    /// to the watch as the reader of its output does.
    fn fake(root: &Path) -> (Arc<Servers>, Arc<Watch>, mpsc::Receiver<Option<Value>>) {
        let (to, sent) = mpsc::channel();
        let ready: Arc<AtomicBool> = Arc::new(AtomicBool::new(true));
        let watch = Arc::new(Watch::new(vec!["rust".into()], Arc::new(Uris::new(root)), to, ready));
        let servers = Arc::new(Servers::default());
        servers.adopt("fake", root, watch.clone());
        (servers, watch, sent)
    }

    #[cfg(unix)]
    fn uri_of(root: &Path, name: &str) -> String {
        super::uris::file_uri(&root.join(name))
    }

    #[cfg(unix)]
    fn got(sent: &mpsc::Receiver<Option<Value>>) -> Value {
        sent.recv_timeout(Duration::from_secs(5)).expect("sent").expect("a message")
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn no_server_answers_at_once_and_one_of_another_language_too() {
        let d = tempfile::tempdir().expect("temp");
        let root = std::fs::canonicalize(d.path()).expect("real");
        std::fs::write(root.join("a.rs"), "fn main() {").expect("write");
        let none = Lsp::new(Arc::new(Servers::default()), root.clone());
        let t = Instant::now();
        assert_eq!(none.after_write(&root.join("a.rs")).await, None);
        assert_eq!(none.after_write(Path::new("gone.rs")).await, None);
        assert!(t.elapsed() < Duration::from_millis(100), "{:?}", t.elapsed());
        let (servers, _watch, sent) = fake(&root);
        let other = Lsp::new(servers, root.clone());
        std::fs::write(root.join("a.py"), "x =").expect("write");
        let t = Instant::now();
        assert_eq!(other.after_write(&root.join("a.py")).await, None);
        assert!(t.elapsed() < Duration::from_millis(100));
        assert!(sent.try_recv().is_err(), "a server of another language is told nothing");
    }

    /// The errors of before and after an edit from "old" to "new", the server playing `after_open` once it is told of the
    /// text before, and `after_change` once it is told of the text after.
    #[cfg(unix)]
    async fn an_edit(after_open: &[(Option<i64>, &[&str])], after_change: &[(Option<i64>, &[&str])]) -> Answer {
        let d = tempfile::tempdir().expect("temp");
        let root = std::fs::canonicalize(d.path()).expect("real");
        let file = root.join("a.rs");
        std::fs::write(&file, "new").expect("write");
        let (servers, watch, sent) = fake(&root);
        let lsp = Lsp::new(servers, root.clone()).waiting(Duration::from_secs(3));
        let asked = tokio::spawn(async move { lsp.checked(&file, &Change { before: Some("old"), users: &[] }).await });
        let uri = uri_of(&root, "a.rs");
        for (method, said) in [("textDocument/didOpen", after_open), ("textDocument/didChange", after_change)] {
            assert_eq!(got(&sent)["method"], method);
            for (version, errors) in said {
                let items = errors.iter().map(|e| error(0, 0, e)).collect();
                watch.server_said(&publish(&uri, *version, items));
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
        asked.await.expect("joined")
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn what_is_said_of_the_text_before_is_not_taken_for_what_the_edit_did() {
        // An empty list first, then what is wrong: both are of the text before.
        let Answer::Checked { file, .. } = an_edit(&[(None, &[]), (None, &["old"])], &[(None, &["old"])]).await else {
            panic!("no answer")
        };
        assert_eq!(file.was.expect("known")[0].message, "old");
        // Nothing in time for the text before, then one that does not say of which it is: no answer.
        assert_eq!(an_edit(&[], &[(None, &["old"])]).await, Answer::Silent);
        // One that says it is of the new text is.
        let Answer::Checked { file, .. } = an_edit(&[], &[(Some(2), &["new"])]).await else { panic!("no answer") };
        assert_eq!((file.was, file.now[0].message.as_str()), (None, "new"));
    }

    // Not yet run on Windows: the fake server sees no didOpen there (open problem, docs/PROGRESS.md).
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_file_is_opened_then_changed_and_what_was_published_before_is_not_the_answer() {
        let d = tempfile::tempdir().expect("temp");
        let root = std::fs::canonicalize(d.path()).expect("real");
        std::fs::create_dir(root.join("src")).expect("dir");
        let file = root.join("src/a.rs");
        std::fs::write(&file, "fn main() {").expect("write");
        let (servers, watch, sent) = fake(&root);
        let lsp = Arc::new(Lsp::new(servers, root.clone()).waiting(Duration::from_millis(400)));
        let uri = uri_of(&root, "src/a.rs");
        // Published before the agent's write: not its answer.
        watch.server_said(&publish(&uri, None, vec![error(0, 0, "old")]));
        let asked = {
            let (lsp, file) = (lsp.clone(), file.clone());
            tokio::spawn(async move { lsp.after_write(&file).await })
        };
        let open = got(&sent);
        assert_eq!(open["method"], "textDocument/didOpen");
        assert_eq!(open["params"]["textDocument"]["uri"], uri);
        assert_eq!(open["params"]["textDocument"]["languageId"], "rust");
        assert_eq!(open["params"]["textDocument"]["version"], 1);
        assert_eq!(open["params"]["textDocument"]["text"], "fn main() {");
        watch.server_said(&publish(
            &uri,
            Some(1),
            vec![error(0, 10, "unclosed delimiter"), json!({"severity": 2, "message": "w"})],
        ));
        assert_eq!(asked.await.expect("joined").as_deref(), Some("src/a.rs:1:11 unclosed delimiter"));
        // Written again: the whole text is a change of the next version; the publication of the version before is
        // stale, and with none newer the call ends empty at the limit.
        std::fs::write(&file, "fn main() {}").expect("write");
        let t = Instant::now();
        let asked = {
            let (lsp, file) = (lsp.clone(), file.clone());
            tokio::spawn(async move { lsp.after_write(&file).await })
        };
        let change = got(&sent);
        assert_eq!(change["method"], "textDocument/didChange");
        assert_eq!(change["params"]["textDocument"]["version"], 2);
        assert_eq!(change["params"]["contentChanges"], json!([{"text": "fn main() {}"}]));
        watch.server_said(&publish(&uri, Some(1), vec![error(0, 0, "stale")]));
        assert_eq!(asked.await.expect("joined"), None);
        assert!(t.elapsed() >= Duration::from_millis(350), "waited for the answer: {:?}", t.elapsed());
        // And a clean answer to the next write is none either.
        let asked = {
            let (lsp, file) = (lsp.clone(), file.clone());
            tokio::spawn(async move { lsp.after_write(&file).await })
        };
        let change = got(&sent);
        assert_eq!(change["params"]["textDocument"]["version"], 3);
        watch.server_said(&publish(&uri, Some(3), vec![]));
        assert_eq!(asked.await.expect("joined"), None);
    }

    // Not yet run on Windows: the fake server sees no didOpen there (open problem, docs/PROGRESS.md).
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_file_the_window_has_open_is_not_changed_by_the_driver() {
        let d = tempfile::tempdir().expect("temp");
        let root = std::fs::canonicalize(d.path()).expect("real");
        let file = root.join("a.rs");
        std::fs::write(&file, "let").expect("write");
        let (servers, watch, sent) = fake(&root);
        let lsp = Arc::new(Lsp::new(servers, root.clone()).waiting(Duration::from_secs(5)));
        watch.window_said(&json!({"method": "textDocument/didOpen", "params": {"textDocument": {"uri": "file:///a.rs", "version": 7, "text": "x"}}}));
        let asked = {
            let lsp = lsp.clone();
            tokio::spawn(async move { lsp.after_write(Path::new("a.rs")).await })
        };
        let said = got(&sent);
        assert_eq!(said["method"], "workspace/didChangeWatchedFiles");
        assert_eq!(said["params"]["changes"], json!([{"uri": uri_of(&root, "a.rs"), "type": 2}]));
        // What the window's own change makes the server publish is the answer.
        watch.server_said(&publish(&uri_of(&root, "a.rs"), Some(8), vec![error(2, 0, "expected expression")]));
        assert_eq!(asked.await.expect("joined").as_deref(), Some("a.rs:3:1 expected expression"));
        assert!(sent.try_recv().is_err(), "no change of the driver's own went to the server");
    }

    // Not yet run on Windows: the fake server sees no didOpen there (open problem, docs/PROGRESS.md).
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_document_the_window_opens_after_the_driver_did_is_closed_for_the_driver() {
        let d = tempfile::tempdir().expect("temp");
        let root = std::fs::canonicalize(d.path()).expect("real");
        std::fs::write(root.join("a.rs"), "x").expect("write");
        let (servers, watch, sent) = fake(&root);
        let lsp = Lsp::new(servers, root.clone()).waiting(Duration::from_millis(50));
        assert_eq!(lsp.after_write(&root.join("a.rs")).await, None);
        assert_eq!(got(&sent)["method"], "textDocument/didOpen");
        watch.window_said(&json!({"method": "textDocument/didOpen", "params": {"textDocument": {"uri": "file:///a.rs", "version": 1, "text": "x"}}}));
        let closed = got(&sent);
        assert_eq!(closed["method"], "textDocument/didClose");
        assert_eq!(closed["params"]["textDocument"]["uri"], uri_of(&root, "a.rs"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_server_that_ends_answers_the_wait_at_once() {
        let d = tempfile::tempdir().expect("temp");
        let root = std::fs::canonicalize(d.path()).expect("real");
        std::fs::write(root.join("a.rs"), "x").expect("write");
        let (servers, watch, _sent) = fake(&root);
        let lsp = Arc::new(Lsp::new(servers, root.clone()).waiting(Duration::from_secs(30)));
        let t = Instant::now();
        let asked = {
            let (lsp, file) = (lsp.clone(), root.join("a.rs"));
            tokio::spawn(async move { lsp.after_write(&file).await })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        watch.end();
        assert_eq!(asked.await.expect("joined"), None);
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    /// A server that is a program: it answers initialize and publishes an error for each document it is opened.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_running_server_publishes_for_the_agents_file() {
        let d = tempfile::tempdir().expect("temp");
        let root = std::fs::canonicalize(d.path()).expect("real");
        let script = root.join("server.sh");
        // The frames read with what a shell has: the header's length, then that many bytes.
        std::fs::write(
            &script,
            r#"
send() { printf 'Content-Length: %s\r\n\r\n%s' "${#1}" "$1"; }
while IFS= read -r line; do
  line=$(printf '%s' "$line" | tr -d '\r')
  case "$line" in
    [Cc]ontent-Length:*) n=${line#*:} ;;
    "")
      body=$(dd bs=1 count="$n" 2>/dev/null)
      case "$body" in
        *'"initialize"'*) send '{"jsonrpc":"2.0","id":1,"result":{"capabilities":{}}}' ;;
        *'"textDocument/didOpen"'*)
          uri=$(printf '%s' "$body" | sed 's/.*"uri":"\([^"]*\)".*/\1/')
          send '{"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":"'"$uri"'","version":1,"diagnostics":[{"severity":1,"range":{"start":{"line":1,"character":4},"end":{"line":1,"character":5}},"message":"bad"}]}}' ;;
        *'"shutdown"'*) send '{"jsonrpc":"2.0","id":"codeArena/shutdown","result":null}' ;;
        *'"exit"'*) exit 0 ;;
      esac ;;
  esac
done
"#,
        )
        .expect("script");
        let setting = json!({"fake": {"command": ["sh", script.display().to_string()], "languages": ["rust"]}});
        let s = setup(&root, setting, true, &[]);
        let (out, mut rx) = broadcast::channel(256);
        let servers = Arc::new(Servers::default());
        servers.start("fake", Some("w1".into()), s, &out);
        heard(&mut rx, |v| state(v, "fake", "running"));
        let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"capabilities": {}}});
        servers.relay("fake", Some("w1".into()), init, &out);
        heard(&mut rx, |v| v["msg"]["id"] == 1);
        let lsp = Lsp::new(servers.clone(), root.clone());
        std::fs::write(root.join("a.rs"), "fn x(\n").expect("write");
        let t = Instant::now();
        let said = lsp.after_write(&root.join("a.rs")).await;
        assert_eq!(said.as_deref(), Some("a.rs:2:5 bad"));
        assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
        // The window is told what the server published too, as before.
        heard(&mut rx, |v| {
            v["msg"]["method"] == "textDocument/publishDiagnostics" && v["msg"]["params"]["uri"] == "file:///a.rs"
        });
        servers.stop_all_ended("test over");
    }
}
