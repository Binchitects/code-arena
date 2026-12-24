//! The session's own servers, played by a small server in Python: one that finds an error at each `BAD`, answers a
//! rename and a definition, and does as the words in its folder's `how` say. Unix only, as `ide_lsp::tests`: skipped,
//! and said to be, where there is no python3.
#![cfg(unix)]

use std::time::Instant;

use ca_tools::code_change::CodeChange;
use ca_tools::{Context, Tool};

use super::*;
use crate::ide_lsp::relay::Asked;

const SERVER: &str = r#"
import json, os, sys, time
how = open("how").read() if os.path.exists("how") else ""
held = {f: open(f).read() for f in ("lib.x", "use.x") if os.path.exists(f)}
open("started", "a").write("%d\n" % os.getpid())
docs = {}
def send(m):
    b = json.dumps(dict(m, jsonrpc="2.0")).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(b) + b); sys.stdout.buffer.flush()
def places(text, word):
    return [(n, l.index(word)) for n, l in enumerate(text.split("\n")) if word in l]
def rng(n, a, b): return {"start": {"line": n, "character": a}, "end": {"line": n, "character": b}}
def look(uri):
    # What `use.x` finds wrong hangs on what `lib.x` declares.
    text, version = docs[uri]
    ds = [{"severity": 1, "range": rng(n, c, c + 3), "message": "bad"} for n, c in places(text, "BAD")]
    lib = next((t for u, (t, _) in docs.items() if u.endswith("lib.x")), "")
    if uri.endswith("use.x") and "def one" not in lib:
        ds.append({"severity": 1, "range": rng(0, 0, 1), "message": "one is not declared"})
    send({"method": "textDocument/publishDiagnostics", "params": {"uri": uri, "version": version, "diagnostics": ds}})
def read():
    n = 0
    while True:
        l = sys.stdin.buffer.readline()
        if not l: sys.exit(0)
        if l == b"\r\n": break
        if l.lower().startswith(b"content-length"): n = int(l.split(b":")[1])
    return json.loads(sys.stdin.buffer.read(n))
while True:
    m = read(); method = m.get("method"); p = m.get("params") or {}
    if method == "initialize":
        if "slow" in how: time.sleep(30)
        send({"id": m["id"], "result": {"capabilities": {}}})
    elif method == "initialized":
        send({"id": "s1", "method": "workspace/configuration", "params": {"items": [{"section": "fake.level"}, {"section": "none"}]}})
    elif m.get("id") == "s1": open("configured", "w").write(json.dumps(m["result"]))
    elif method in ("textDocument/didOpen", "textDocument/didChange"):
        d = p["textDocument"]
        if "crash" in how: sys.exit(3)
        docs[d["uri"]] = (d["text"] if "text" in d else p["contentChanges"][0]["text"], d["version"])
        if "late" in how: time.sleep(4)
        for u in list(docs): look(u)
    elif method == "workspace/didChangeWatchedFiles":
        for c in p["changes"]:
            f = c["uri"].rsplit("/", 1)[1]
            if f in held: held[f] = open(f).read()
    elif method == "textDocument/didClose": docs.pop(p["textDocument"]["uri"], None)
    elif method == "textDocument/rename":
        uri = p["textDocument"]["uri"]; folder = uri.rsplit("/", 1)[0]; changes = []
        for f in ("lib.x", "use.x"):
            # As it knows them: what it was told, else what it read at its start or when it was told to.
            u = folder + "/" + f; text = docs[u][0] if u in docs else held[f]
            es = [{"range": rng(n, c, c + 3), "newText": p["newName"]} for n, c in places(text, "one")]
            changes.append({"textDocument": {"uri": u, "version": docs[u][1] if u in docs else None}, "edits": es})
        send({"id": m["id"], "result": {"documentChanges": changes}})
    elif method == "shutdown": send({"id": m["id"], "result": None})
    elif method == "exit": sys.exit(0)
    elif "id" in m and method: send({"id": m["id"], "error": {"code": -32601, "message": "not known"}})
"#;

struct World {
    _dir: tempfile::TempDir,
    ctx: Context,
    own: Arc<Own>,
    root: PathBuf,
}

fn have_python() -> bool {
    let here = std::process::Command::new("python3").arg("--version").output().is_ok_and(|o| o.status.success());
    if !here {
        eprintln!("python3 is not here: skipped");
    }
    here
}

fn world(how: &str, trusted: bool, off: &[&str], free: fn() -> Option<u64>) -> World {
    world_with(how, Arc::new(std::sync::atomic::AtomicBool::new(trusted)), off, free)
}

/// The same, its trust given and taken back as the test goes.
fn world_with(
    how: &str,
    trusted: Arc<std::sync::atomic::AtomicBool>,
    off: &[&str],
    free: fn() -> Option<u64>,
) -> World {
    let dir = tempfile::tempdir().expect("temp");
    let root = std::fs::canonicalize(dir.path()).expect("real");
    std::fs::write(root.join("server.py"), SERVER).expect("write");
    std::fs::write(root.join("how"), how).expect("write");
    let command = json!(["python3", root.join("server.py").display().to_string()]);
    let one = |lang: &str| json!({"command": command, "languages": [lang], "settings": {"fake": {"level": 3}}});
    let setting = json!({"fake": one("x"), "second": one("y"), "third": one("z"), "data": one("json")});
    let off: Vec<String> = off.iter().map(|s| s.to_string()).collect();
    let setup = Setup {
        root: root.clone(),
        data: root.join(".data"),
        home: None,
        env: crate::ide_lsp::passed(),
        ask: Arc::new(move || {
            let trusted = trusted.load(std::sync::atomic::Ordering::SeqCst);
            Asked { setting: setting.clone(), off: off.clone(), trusted, sandbox: Ok(None) }
        }),
    };
    let own = Own::new(setup, free);
    let ws = ca_workspace::Workspace::open(&root, &[]).expect("workspace");
    let mut ctx = Context::new(Arc::new(ws), None, Duration::from_secs(30));
    ctx.diagnostics = Some(own.clone());
    ctx.navigator = Some(own.clone());
    World { _dir: dir, ctx, own, root }
}

fn plenty() -> Option<u64> {
    Some(64 << 30)
}

fn started(root: &Path) -> Vec<i32> {
    let text = std::fs::read_to_string(root.join("started")).unwrap_or_default();
    text.lines().filter_map(|l| l.parse().ok()).collect()
}

fn alive(pid: i32) -> bool {
    nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_ok()
}

async fn write(w: &World, file: &str, text: &str) -> String {
    let path = w.root.join(file);
    if path.exists() {
        w.ctx.reads.wrote(&path, true);
    }
    let tool = ca_tools::builtin().into_iter().find(|t| t.def().name == "write_file").expect("write_file");
    let o = tool.run(json!({"path": file, "content": text}), &w.ctx).await;
    assert!(!o.is_error, "{}", o.text);
    o.text
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_does_not_wait_for_the_start_and_the_next_one_is_told_new_errors_and_those_of_others() {
    if !have_python() {
        return;
    }
    let mut w = world("", true, &[], plenty);
    w.ctx.index = Some(Arc::new(ca_tools::code_index::CodeIndex::new(&w.root, None)));
    std::fs::write(w.root.join("use.x"), "one()\n").expect("write");
    let t = Instant::now();
    let said = write(&w, "lib.x", "def one\nBAD\n").await;
    assert!(!said.contains("Problems"), "{said}");
    assert!(t.elapsed() < Duration::from_secs(2), "the start held it up: {:?}", t.elapsed());
    w.own.up(&w.root.join("lib.x")).await.expect("up");
    // The old error moved down a line; the new one is told alone.
    let said = write(&w, "lib.x", "# more\ndef one\nBAD\nx BAD\n").await;
    assert!(said.contains("lib.x:4:3 bad") && !said.contains("lib.x:3:"), "{said}");
    assert!(said.contains("1 older error"), "{said}");
    // What it asked for was answered.
    assert_eq!(std::fs::read_to_string(w.root.join("configured")).expect("asked"), "[3, null]");
    let at = |users: Vec<PathBuf>, text: &str, before: &str| {
        std::fs::write(w.root.join("lib.x"), text).expect("write");
        let (own, file, before) = (w.own.clone(), w.root.join("lib.x"), before.to_string());
        async move { own.checked(&file, &Change { before: Some(&before), users: &users }).await }
    };
    // Another file that uses what is gone.
    let found = at(vec![w.root.join("use.x")], "def two\n", "# more\ndef one\nBAD\nx BAD\n").await;
    let Answer::Checked { file, others } = found else { panic!("{found:?}") };
    assert!(file.now.is_empty(), "{file:?}");
    assert_eq!(others.len(), 1, "{others:?}");
    assert_eq!((others[0].was.as_deref(), others[0].now[0].message.as_str()), (Some(&[][..]), "one is not declared"));
    assert_eq!(started(&w.root).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_goes_through_the_server_to_the_files() {
    if !have_python() {
        return;
    }
    let w = world("", true, &[], plenty);
    std::fs::write(w.root.join("lib.x"), "def one\n").expect("write");
    std::fs::write(w.root.join("use.x"), "one()\n").expect("write");
    std::fs::write(w.root.join("notes.txt"), "one is old\n").expect("write");
    let args = json!({"action": "rename", "symbol": "one", "path": "lib.x", "line": 1, "to": "first"});
    let tool = CodeChange::default();
    let files = tool.touches(&args, &w.ctx).await.expect("files");
    let o = tool.run(args, &w.ctx).await;
    assert_eq!(files.len(), 2, "{}", o.text);
    assert!(o.text.starts_with("Renamed one to first (fake): 2 changes in 2 files."), "{}", o.text);
    assert!(o.text.contains("notes.txt:1 one is old"), "{}", o.text);
    assert_eq!(std::fs::read_to_string(w.root.join("use.x")).expect("read"), "first()\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_is_of_the_files_as_they_are_when_a_command_changed_them_and_makes_no_false_error() {
    if !have_python() {
        return;
    }
    let w = world("", true, &[], plenty);
    std::fs::write(w.root.join("lib.x"), "\u{feff}one = def one\n").expect("write");
    std::fs::write(w.root.join("use.x"), "one()\n").expect("write");
    w.own.up(&w.root.join("lib.x")).await.expect("up");
    // Later than the server's start on a disk that dates files coarsely too.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    std::fs::write(w.root.join("use.x"), "# a line more\none()\n").expect("write");
    let tool = CodeChange::default();
    let rename = async |from: &str, to: &str| {
        let args = json!({"action": "rename", "symbol": from, "path": "lib.x", "line": 1, "to": to});
        tool.touches(&args, &w.ctx).await.expect("files");
        tool.run(args, &w.ctx).await
    };
    let o = rename("one", "oneself").await;
    assert!(o.text.starts_with("Renamed one to oneself (fake): 2 changes in 2 files."), "{}", o.text);
    let text = |f: &str| std::fs::read_to_string(w.root.join(f)).expect("read");
    // The mark at the file's start moves no place on its line, and stays.
    assert_eq!(text("lib.x"), "\u{feff}oneself = def one\n");
    assert_eq!(text("use.x"), "# a line more\noneself()\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_put_in_its_place_with_an_old_date_is_known_to_have_changed() {
    if !have_python() {
        return;
    }
    let w = world("", true, &[], plenty);
    let user = w.root.join("use.x");
    std::fs::write(w.root.join("lib.x"), "def one\n").expect("write");
    std::fs::write(&user, "one()\n").expect("write");
    w.own.up(&w.root.join("lib.x")).await.expect("up");
    // Later than the server's start on a disk that dates files coarsely too.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    // As `mv`, `cp -p` and an unpacked archive leave it.
    let new = w.root.join("new");
    std::fs::write(&new, "one()\none()\n").expect("write");
    let old = std::time::SystemTime::now() - Duration::from_secs(3600);
    std::fs::File::options().write(true).open(&new).expect("open").set_modified(old).expect("dated");
    std::fs::rename(&new, &user).expect("moved");
    let watch = w.own.servers.watches().remove(0);
    assert_eq!(watch.stale(std::slice::from_ref(&user)), std::slice::from_ref(&user));
    let args = json!({"action": "rename", "symbol": "one", "path": "lib.x", "line": 1, "to": "first"});
    let tool = CodeChange::default();
    tool.touches(&args, &w.ctx).await.expect("files");
    let o = tool.run(args, &w.ctx).await;
    assert!(o.text.starts_with("Renamed one to first (fake): 3 changes in 2 files."), "{}", o.text);
    // Told of once, it is known until it changes again.
    assert_eq!(watch.stale(std::slice::from_ref(&user)), [] as [PathBuf; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_open_in_the_server_is_told_again_once_a_change_wrote_it() {
    if !have_python() {
        return;
    }
    let w = world("", true, &[], plenty);
    let (lib, user) = (w.root.join("lib.x"), w.root.join("use.x"));
    std::fs::write(&lib, "def two\n").expect("write");
    std::fs::write(&user, "one()\n").expect("write");
    w.own.up(&lib).await.expect("up");
    let look = async |f: &Path| w.own.checked(f, &Change { before: None, users: &[] }).await;
    look(&lib).await;
    std::fs::write(&lib, "def one\n").expect("write");
    w.own.wrote(&[(lib.clone(), Wrote::Changed)]);
    let Answer::Checked { file, .. } = look(&user).await else { panic!("no answer") };
    assert!(file.now.is_empty(), "an error of the text lib.x had before: {file:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_languages_of_one_server_asked_about_at_once_start_it_once() {
    if !have_python() {
        return;
    }
    let mut w = world("", true, &[], plenty);
    let command = json!(["python3", w.root.join("server.py").display().to_string()]);
    let setting = json!({"fake": {"command": command, "languages": ["x", "y"]}});
    let setup = Setup {
        ask: Arc::new(move || Asked { setting: setting.clone(), off: vec![], trusted: true, sandbox: Ok(None) }),
        ..w.own.setup.clone()
    };
    w.own = Own::new(setup, plenty);
    // Both looked for before either is found.
    for l in ["x", "y"] {
        w.own.states().insert(l.into(), State::Starting);
    }
    w.own.start("x").expect("started");
    w.own.start("y").expect("the same");
    w.own.up(&w.root.join("a.x")).await.expect("up");
    w.own.up(&w.root.join("a.y")).await.expect("up");
    tokio::time::sleep(Duration::from_millis(500)).await;
    w.own.up(&w.root.join("a.x")).await.expect("still up");
    assert_eq!(started(&w.root).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_too_late_and_a_server_that_ends_leave_the_edit_as_it_is() {
    if !have_python() {
        return;
    }
    let w = world("late", true, &[], plenty);
    w.own.up(&w.root.join("a.x")).await.expect("up");
    let t = Instant::now();
    let said = write(&w, "a.x", "BAD\n").await;
    assert!(!said.contains("Problems") && t.elapsed() < Duration::from_secs(4), "{said} {:?}", t.elapsed());
    // One that ends each time it is told a file is started again three times, then let be.
    let w = world("crash", true, &[], plenty);
    for n in 0..5 {
        let up = w.own.up(&w.root.join("a.x")).await;
        if n < 4 {
            up.expect("up");
            assert!(!write(&w, "a.x", &format!("BAD {n}\n")).await.contains("Problems"));
            // Its end is heard before the next look.
            let until = Instant::now() + Duration::from_secs(5);
            while w.own.servers.watches().iter().any(|x| x.ready()) && Instant::now() < until {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        } else {
            assert!(up.expect_err("let be").contains("ended"));
        }
    }
    assert_eq!(started(&w.root).len(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn none_starts_untrusted_off_unknown_or_with_little_memory_and_the_answer_says_why() {
    if !have_python() {
        return;
    }
    for (w, why) in [
        (world("", false, &[], plenty), "not trusted"),
        (world("", true, &["fake"], plenty), "no language server is installed for x files"),
        (world("", true, &[], || Some(1 << 30)), "free memory is short"),
    ] {
        assert!(!write(&w, "a.x", "BAD\n").await.contains("Problems"));
        assert!(w.own.up(&w.root.join("a.x")).await.expect_err("none").contains(why), "{why}");
        assert!(w.own.symbol(About::Hover, &w.root.join("a.x"), "BAD", None).await.expect_err("none").contains(why));
        assert!(!w.own.serves(&w.root.join("a.x")));
        assert_eq!(started(&w.root).len(), 0, "{why}");
    }
    let w = world("", true, &[], || None);
    assert!(w.own.up(&w.root.join("a.nothing")).await.is_err());
    w.own.up(&w.root.join("a.x")).await.expect("memory that is not known holds nothing back");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_starts_once_the_folder_is_trusted_and_stops_when_that_is_taken_back() {
    use std::sync::atomic::{AtomicBool, Ordering};
    if !have_python() {
        return;
    }
    let trust = Arc::new(AtomicBool::new(false));
    let w = world_with("", trust.clone(), &[], plenty);
    let file = w.root.join("a.x");
    w.own.up(&w.root.join("a.nothing")).await.expect_err("none");
    assert_eq!(w.own.waits_for_trust(), None, "nothing is installed for it");
    w.own.up(&file).await.expect_err("not trusted");
    assert_eq!(w.own.waits_for_trust().as_deref(), Some("fake"));
    assert_eq!(w.own.waits_for_trust(), None, "said once");
    trust.store(true, Ordering::SeqCst);
    w.own.trust_changed();
    w.own.up(&file).await.expect("up");
    let pids = started(&w.root);
    assert_eq!(pids.len(), 1);
    w.own.trust_changed();
    w.own.up(&file).await.expect("up still");
    assert_eq!(started(&w.root), pids, "a second yes starts nothing again");
    trust.store(false, Ordering::SeqCst);
    w.own.trust_changed();
    assert!(w.own.up(&file).await.expect_err("taken back").contains("not trusted"));
    for _ in 0..100 {
        if !alive(pids[0]) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!alive(pids[0]), "it ended");
    assert_eq!(started(&w.root), pids, "and was not started again");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_run_at_most_one_for_data_gives_way_and_all_end_with_the_session() {
    if !have_python() {
        return;
    }
    let w = world("", true, &[], plenty);
    for f in ["a.x", "a.json", "a.y"] {
        w.own.up(&w.root.join(f)).await.unwrap_or_else(|e| panic!("{f}: {e}"));
    }
    assert!(w.own.up(&w.root.join("a.json")).await.expect_err("gave way").contains("gave way to second"));
    assert!(w.own.up(&w.root.join("a.z")).await.expect_err("full").contains("the most at once"));
    let pids = started(&w.root);
    assert_eq!(pids.len(), 3);
    let World { _dir, ctx, own, .. } = w;
    drop(ctx);
    let servers = own.servers.clone();
    drop(own);
    // The end of the process right after still knows of them.
    assert!(ALL.lock().expect("lock").iter().filter_map(Weak::upgrade).any(|s| Arc::ptr_eq(&s, &servers)));
    let until = Instant::now() + Duration::from_secs(10);
    while pids.iter().any(|p| alive(*p)) && Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(pids.iter().all(|p| !alive(*p)), "{:?}", servers.running());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_asked_for_as_the_session_ends_is_not_left_running() {
    if !have_python() {
        return;
    }
    let w = world("", true, &[], plenty);
    let servers = w.own.servers.clone();
    w.own.states().insert("x".into(), State::Starting);
    w.own.start("x").expect("asked for");
    let World { _dir, ctx, own, root } = w;
    drop((ctx, own));
    // Whatever was asked of its thread before is done by then.
    servers.stop_all_ended("done");
    assert!(servers.running().is_empty(), "{:?}", servers.running());
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(servers.running().is_empty() && started(&root).iter().all(|p| !alive(*p)));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_start_is_waited_for_no_longer_than_a_question_has() {
    if !have_python() {
        return;
    }
    let w = world("slow", true, &[], plenty);
    let t = Instant::now();
    assert!(w.own.up(&w.root.join("a.x")).await.expect_err("slow").contains("still starting"));
    assert!(t.elapsed() < Duration::from_secs(8), "{:?}", t.elapsed());
    w.own.servers.stop_all_ended("done");
    assert!(started(&w.root).iter().all(|p| !alive(*p)));
}
