//! The program itself, installed in a folder of its own, against a server that stands in for GitHub: the daily run in
//! the background, what `update --check` and `doctor` say of it, the click that takes what was fetched, and that it is
//! off when it is turned off. (With a release key: `ide_update/auto_tests.rs`, where a test has one.)
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sha2::Digest;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct Installed {
    home: tempfile::TempDir,
    server: MockServer,
}

/// The program copied by a process of its own: a file this one wrote may still be held open by a child another test is
/// starting, and running it then fails with "Text file busy".
fn copied(to: &Path) {
    let built = env!("CARGO_BIN_EXE_code-arena");
    if cfg!(windows) {
        std::fs::copy(built, to).expect("copied");
    } else {
        assert!(Command::new("cp").arg(built).arg(to).status().expect("cp runs").success());
    }
}

impl Installed {
    async fn new() -> Installed {
        let home = tempfile::tempdir().expect("home");
        let bin = home.path().join("bin");
        std::fs::create_dir_all(&bin).expect("folder");
        for d in ["home/config", "home/data"] {
            std::fs::create_dir_all(home.path().join(d)).expect("folder");
        }
        copied(&bin.join("code-arena"));
        Installed { home, server: MockServer::start().await }
    }

    fn program(&self) -> PathBuf {
        self.home.path().join("bin/code-arena")
    }

    fn data(&self, name: &str) -> PathBuf {
        self.home.path().join("home/data").join(name)
    }

    fn settings(&self, json: &str) {
        std::fs::write(self.home.path().join("home/config/settings.json"), json).expect("settings");
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(self.program());
        c.args(args).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost").stdin(Stdio::null());
        c.env("HOME", self.home.path()).env("CODE_ARENA_HOME", self.home.path().join("home"));
        c.env("CODE_ARENA_UPDATE_RELEASES", self.server.uri()).current_dir(self.home.path());
        for v in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "ARENA_URL", "ARENA_API_KEY", "CODE_ARENA_INSTALL_DIR"] {
            c.env_remove(v);
        }
        c
    }

    async fn says(&self, args: &'static [&'static str]) -> (String, i32) {
        let mut c = self.command(args);
        let o = tokio::task::spawn_blocking(move || c.output().expect("it runs")).await.expect("ran");
        let said = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        (said, o.status.code().unwrap_or(-1))
    }

    /// `99.0.0` is the latest release: a program that says so.
    async fn release(&self) {
        let rid = match (cfg!(target_os = "macos"), cfg!(target_arch = "aarch64")) {
            (true, true) => "osx-arm64",
            (true, false) => "osx-x64",
            (false, true) => "linux-arm64",
            (false, false) => "linux-x64",
        };
        let src = self.home.path().join("src");
        let mut sums = String::new();
        let mut files = Vec::new();
        for rid in [rid.to_string(), format!("{rid}-static")] {
            let top = format!("code-arena-99.0.0-{rid}");
            std::fs::create_dir_all(src.join(&top)).expect("folder");
            for name in ["code-arena", "code-arena-ide"] {
                let p = src.join(&top).join(name);
                std::fs::write(&p, "#!/bin/sh\necho 'code-arena 99.0.0'\n").expect("program");
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
            }
            let out = src.join(format!("{top}.tar.gz"));
            assert!(
                Command::new("tar")
                    .arg("-czf")
                    .arg(&out)
                    .arg("-C")
                    .arg(&src)
                    .arg(&top)
                    .status()
                    .expect("tar")
                    .success()
            );
            let bytes = std::fs::read(&out).expect("archive");
            let sum: String = sha2::Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
            sums += &format!("{sum}  {top}.tar.gz\n");
            files.push((format!("{top}.tar.gz"), bytes));
        }
        files.push(("SHA256SUMS".into(), sums.into_bytes()));
        for (name, bytes) in files {
            Mock::given(method("GET"))
                .and(path(format!("/releases/download/v99.0.0/{name}")))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
                .mount(&self.server)
                .await;
        }
        Mock::given(method("HEAD"))
            .and(path("/releases/latest"))
            .respond_with(ResponseTemplate::new(302).insert_header("Location", "/releases/tag/v99.0.0"))
            .mount(&self.server)
            .await;
    }

    async fn asked(&self) -> Vec<String> {
        let all = self.server.received_requests().await.expect("kept");
        all.iter().map(|r| r.url.path().to_string()).collect()
    }
}

#[tokio::test]
async fn the_daily_run_fetches_a_release_a_click_installs_it_and_all_of_it_is_said() {
    let i = Installed::new().await;
    i.release().await;
    let own = std::fs::read(i.program()).expect("own");
    assert_eq!(i.says(&["update", "--background"]).await, (String::new(), 0));
    assert_eq!(std::fs::read(i.program()).expect("own"), own, "not signed: nothing in place of it without a click");
    let log = std::fs::read_to_string(i.data("updates.log")).expect("a log");
    assert!(log.contains("99.0.0 is fetched and matches the release's SHA256SUMS"), "{log}");
    let told = std::fs::read_to_string(i.data("updates-news.jsonl")).expect("news");
    assert_eq!(told.lines().count(), 2, "that it updates itself, and what it found: {told}");
    let first = i.asked().await;
    assert_eq!(first.iter().filter(|p| p.ends_with(".tar.gz")).count(), 1, "{first:?}");

    // Again within the day: nobody is asked.
    assert_eq!(i.says(&["update", "--background"]).await.1, 0);
    assert_eq!(i.asked().await.len(), first.len());

    let (said, code) = i.says(&["update", "--check"]).await;
    assert_eq!(code, 0, "{said}");
    for part in ["99.0.0", "On: ", "this build has no release key", "It last looked by itself on", "updates.log"] {
        assert!(said.contains(part), "{part}: {said}");
    }
    let (said, _) = i.says(&["doctor"]).await;
    assert!(said.contains("by itself On: ") && said.contains("99.0.0 is fetched"), "{said}");

    let (said, code) = i.says(&["update"]).await;
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("99.0.0"), "{said}");
    let all = i.asked().await;
    assert_eq!(all.iter().filter(|p| p.ends_with(".tar.gz")).count(), 1, "the one fetched was taken: {all:?}");
    assert_eq!(i.says(&["--version"]).await.0.trim(), "code-arena 99.0.0");
    assert_eq!(std::fs::read(i.home.path().join("bin/code-arena.old")).expect("the one before"), own);
}

#[tokio::test]
async fn turned_off_it_asks_nobody_and_says_so() {
    for (json, key) in [(r#"{"update.auto": false}"#, "update.auto"), (r#"{"update.check": false}"#, "update.check")] {
        let i = Installed::new().await;
        i.release().await;
        i.settings(json);
        assert_eq!(i.says(&["update", "--background"]).await, (String::new(), 0));
        assert!(i.asked().await.is_empty(), "{key}");
        assert!(!i.data("updates.json").exists() && !i.data("updates-news.jsonl").exists(), "{key}");
        let (said, _) = i.says(&["doctor"]).await;
        assert!(said.contains(&format!("Off: {key} is off")), "{said}");
    }
}

/// Waits for `is`, two minutes at most.
async fn wait<T>(what: &str, mut is: impl FnMut() -> Option<T>) -> T {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
    loop {
        if let Some(t) = is() {
            return t;
        }
        assert!(std::time::Instant::now() < until, "{what}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn the_ide_begins_it_and_takes_what_there_is_to_tell() {
    let i = Installed::new().await;
    i.release().await;
    i.settings(r#"{"pet.enabled": false, "mcp.arenaTools": false, "mcp.coreIntelTools": false}"#);
    let folder = i.home.path().join("work");
    std::fs::create_dir_all(&folder).expect("folder");
    let mut c = i.command(&["ide", "--web", "--no-open", "-C"]);
    c.arg(&folder).stdout(Stdio::null()).stderr(Stdio::null());
    let mut ide = c.spawn().expect("starts");
    let log = wait("fetched", || {
        std::fs::read_to_string(i.data("updates.log")).ok().filter(|t| t.contains("99.0.0 is fetched"))
    })
    .await;
    assert_eq!(log.lines().count(), 1, "{log}");
    let news = i.data("updates-news.jsonl");
    wait("the news is taken", || (!news.exists()).then_some(())).await;
    assert!(ide.try_wait().expect("there").is_none(), "it goes on");
    ide.kill().expect("ended");
    let _ = ide.wait();
}

#[tokio::test]
async fn the_terminal_chat_begins_it_and_says_the_first_time_that_it_does() {
    use std::io::{Read as _, Write as _};
    let i = Installed::new().await;
    let gateway = MockServer::start().await;
    let text =
        "data: {\"choices\": [{\"delta\": {\"content\": \"Hi.\"}, \"finish_reason\": \"stop\"}]}\n\ndata: [DONE]\n\n";
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200).insert_header("content-type", "text/event-stream").set_body_string(text),
        )
        .mount(&gateway)
        .await;
    i.settings(r#"{"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false}"#);
    let env: Vec<(String, String)> = [
        ("CODE_ARENA_HOME", i.home.path().join("home").display().to_string()),
        ("CODE_ARENA_UPDATE_RELEASES", i.server.uri()),
        ("NO_COLOR", "1".into()),
        ("NO_PROXY", "127.0.0.1,localhost".into()),
        // An Arena that cannot be reached: nothing is found out today.
        ("ARENA_URL", "http://127.0.0.1:9".into()),
        ("ARENA_API_KEY", "sk-test-only".into()),
        ("ARENA_PROJECT", "p-test".into()),
        ("ARENA_GATEWAY_URL", gateway.uri()),
        ("ARENA_MODEL", "qwen".into()),
    ]
    .map(|(k, v)| (k.to_string(), v))
    .into();
    let folder = i.home.path().join("work");
    std::fs::create_dir_all(&folder).expect("folder");
    let args = ["chat", "hello", "-C", &folder.display().to_string()].map(str::to_string);
    let pty = ca_pty::Pty::spawn_without(&i.program(), &args, &folder, &env, &["ARENA_MCP_URL"], 200, 40).expect("pty");
    let mut reader = pty.reader().expect("reader");
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || tx.send(String::from_utf8_lossy(&buf[..n]).into_owned()).is_err() {
                break;
            }
        }
    });
    // As what else the background says: before the next prompt.
    let news = i.data("updates-news.jsonl");
    wait("taken", || (i.data("updates.log").exists() && !news.exists()).then_some(())).await;
    let mut keys = pty.writer().expect("writer");
    let (mut shown, mut typed) = (String::new(), std::time::Instant::now());
    keys.write_all(b"again\r").and_then(|()| keys.flush()).expect("typed");
    let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while !shown.contains("update.auto, turns this off") {
        assert!(std::time::Instant::now() < until, "not told in the chat: {shown}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        shown.extend(rx.try_iter());
        // One typed while an answer comes is no prompt yet.
        if typed.elapsed() > std::time::Duration::from_secs(5) {
            typed = std::time::Instant::now();
            keys.write_all(b"again\r").and_then(|()| keys.flush()).expect("typed");
        }
    }
}
