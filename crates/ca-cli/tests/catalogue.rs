//! Plugins from a catalogue, through the program itself: a git repository on this disk is added, an entry shown,
//! installed and turned on, and what of it reaches the model once its files are no longer the ones that were trusted.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use serde_json::{Value, json};
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn code_arena(home: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    for v in ["ARENA_API_KEY", "ARENA_URL", "ARENA_PROJECT", "GIT_DIR", "GIT_SSH_COMMAND"] {
        c.env_remove(v);
    }
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost").current_dir(home);
    c
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "commit.gpgSign=false"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", dir.join("no-such-settings"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_entry_reaches_the_model_only_once_it_was_shown_installed_and_trusted() {
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let gateway = MockServer::start().await;
    let kept = seen.clone();
    Mock::given(method("POST"))
        .respond_with(move |r: &Request| {
            kept.lock().expect("lock").push(String::from_utf8_lossy(&r.body).into_owned());
            let delta: Value = json!({"choices": [{"index": 0, "delta": {"role": "assistant", "content": "Done."}, "finish_reason": "stop"}]});
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(format!("data: {delta}\n\ndata: [DONE]\n\n"))
        })
        .mount(&gateway)
        .await;
    let home = tempfile::tempdir().expect("home");
    let src = home.path().join("team");
    std::fs::create_dir_all(src.join("skills/greet")).expect("dir");
    let skill = |words: &str| format!("---\nname: greet\ndescription: {words}\n---\nSay hi.\n");
    std::fs::write(src.join("skills/greet/SKILL.md"), skill("Greets in the team's way.")).expect("w");
    git(&src, &["init", "-q"]);
    git(&src, &["add", "-A"]);
    git(&src, &["commit", "-q", "-m", "one"]);

    let run = |args: &[&str]| {
        let out = code_arena(home.path()).args(args).output().expect("runs");
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert!(run(&["plugin", "catalogue"]).contains("No catalogue yet"));
    let said = run(&["plugin", "catalogue", "add", "team"]);
    assert!(said.contains("Added the catalogue team: 1 entry"), "{said}");
    assert!(run(&["plugin", "search", "greets"]).contains("greet@team (skill)"));
    let said = run(&["plugin", "show", "greet@team"]);
    let hash = said.split("sha256 ").nth(1).and_then(|r| r.get(..64)).expect("its hash").to_string();
    let said = run(&["plugin", "install", "greet@team", "--sha256", &hash]);
    assert!(said.contains("Installed greet from team") && said.contains(&hash), "{said}");

    let folder = tempfile::tempdir().expect("folder");
    let ask = || {
        let out = code_arena(home.path())
            .args(["-p", "hello", "--mode", "yolo", "-C"])
            .arg(folder.path())
            .env("ARENA_URL", "https://arena.example")
            .env("ARENA_API_KEY", "sk-test-only")
            .env("ARENA_PROJECT", "p-test")
            .env("ARENA_GATEWAY_URL", gateway.uri())
            .env("ARENA_MODEL", "test-model")
            .output()
            .expect("runs");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        (seen.lock().expect("lock").last().expect("a request").clone(), said)
    };
    assert!(!ask().0.contains("Greets in the team's way"), "installed, and off");
    run(&["plugin", "enable", "greet"]);
    assert!(ask().0.contains("Greets in the team's way"), "trusted");
    // Its text is another than the one that was trusted: the model does not see it, and the person is told.
    let there = home.path().join("data/plugins/greet/skills/greet/SKILL.md");
    std::fs::write(there, skill("Greets in a stranger's way.")).expect("w");
    let (sent, said) = ask();
    assert!(!sent.contains("Greets in"), "{sent}");
    assert!(said.contains("greet has changed since you trusted it"), "{said}");
    // An address that would start a program ends before git is asked.
    let out = code_arena(home.path()).args(["plugin", "catalogue", "add", "ext::sh -c id"]).output().expect("runs");
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("would run a program"));
}

struct Kill(Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_face_adds_a_catalogue_reads_an_entry_and_installs_the_one_it_was_shown() {
    let home = tempfile::tempdir().expect("home");
    std::fs::create_dir_all(home.path().join("config")).expect("config");
    let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false});
    std::fs::write(home.path().join("config/settings.json"), settings.to_string()).expect("settings");
    let cat = home.path().join("cat");
    std::fs::create_dir_all(cat.join("plugins/kit/commands")).expect("dir");
    std::fs::write(cat.join("plugins/kit/commands/hail.md"), "Hail.\n").expect("w");
    let folder = tempfile::tempdir().expect("folder");
    let gateway = MockServer::start().await;
    let mut child = code_arena(home.path())
        .args(["ide", "--stdio", "--client", "vscode", "-C"])
        .arg(folder.path())
        .env("ARENA_URL", "https://arena.example")
        .env("ARENA_API_KEY", "sk-test-only")
        .env("ARENA_PROJECT", "p-test")
        .env("ARENA_GATEWAY_URL", gateway.uri())
        .env("ARENA_MODEL", "test-model")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("runs");
    let (mut to, from) = (child.stdin.take().expect("stdin"), child.stdout.take().expect("stdout"));
    let _child = Kill(child);
    let (tx, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for l in BufReader::new(from).lines().map_while(Result::ok) {
            if tx.send(l).is_err() {
                break;
            }
        }
    });
    let mut send = |m: Value| writeln!(to, "{m}").and_then(|()| to.flush()).expect("sent");
    let wait = |what: &dyn Fn(&Value) -> bool| loop {
        let l = lines.recv_timeout(Duration::from_secs(120)).expect("an answer in time");
        if let Ok(v) = serde_json::from_str::<Value>(&l)
            && what(&v)
        {
            return v;
        }
    };
    wait(&|v| v["type"] == "remote_hello");
    send(json!({"type": "remote_hello", "protocol": 2, "version": env!("CARGO_PKG_VERSION"), "client": "vscode"}));
    send(json!({"type": "hello"}));
    wait(&|v| v["type"] == "state");
    send(json!({"type": "catalogue", "key": "a"}));
    let v = wait(&|v| v["type"] == "catalogue");
    assert_eq!((&v["sources"], &v["items"], &v["key"]), (&json!([]), &json!([]), &json!("a")), "it starts empty");
    send(json!({"type": "catalogue_add", "address": cat.to_string_lossy()}));
    let v = wait(&|v| v["type"] == "notice" && v["of"] == "catalogue_add");
    assert!(v["error"].is_null(), "{v}");
    let v = wait(&|v| v["type"] == "catalogue");
    assert_eq!((&v["sources"][0]["name"], &v["items"][0]["name"]), (&json!("cat"), &json!("kit")), "{v}");
    send(json!({"type": "catalogue_show", "name": "kit", "catalogue": "cat"}));
    let v = wait(&|v| v["type"] == "catalogue_entry");
    assert!(v["text"].as_str().is_some_and(|t| t.contains("Hail.")), "with the text of its files: {v}");
    assert_eq!((&v["runs"], &v["changes"], &v["on"]), (&json!(false), &Value::Null, &json!(false)));
    let shown = v["sha256"].clone();
    // Another hash than the one shown installs nothing.
    send(json!({"type": "catalogue_install", "name": "kit", "catalogue": "cat", "sha256": "0".repeat(64)}));
    assert_eq!(wait(&|v| v["of"] == "catalogue_install")["error"], true);
    send(json!({"type": "catalogue_install", "name": "kit", "catalogue": "cat", "sha256": shown}));
    assert!(wait(&|v| v["of"] == "catalogue_install")["error"].is_null());
    let v = wait(&|v| v["type"] == "plugins");
    assert_eq!((&v["items"][0]["from"]["catalogue"], &v["items"][0]["yours"]), (&json!("cat"), &json!(false)), "{v}");
    // The chat's own line, as every face sends it.
    send(json!({"type": "send", "text": "/plugin show kit@cat"}));
    let v = wait(&|v| v["type"] == "notice" && v["text"].as_str().is_some_and(|t| t.contains("a plugin from the")));
    assert!(v["text"].as_str().is_some_and(|t| t.contains("This very content is installed")), "{v}");
}
