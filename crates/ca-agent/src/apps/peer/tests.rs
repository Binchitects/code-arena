//! The peer over streams in memory (a scripted app on the other end), and over a child process: a fake app, a shell
//! script that speaks the protocol.

use super::*;
use tokio::io::AsyncBufReadExt;

/// The app's end: what the peer wrote, line by line, and what it is told.
struct App {
    lines: tokio::io::Lines<BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>>,
    out: tokio::io::WriteHalf<tokio::io::DuplexStream>,
}

impl App {
    async fn next(&mut self) -> Value {
        let l = tokio::time::timeout(Duration::from_secs(10), self.lines.next_line())
            .await
            .expect("in time")
            .expect("read")
            .expect("a line");
        serde_json::from_str(&l).expect("json")
    }

    async fn say(&mut self, line: &str) {
        self.out.write_all(format!("{line}\n").as_bytes()).await.expect("write");
    }
}

fn pair(wire: Wire) -> (Peer, App) {
    let (ours, theirs) = tokio::io::duplex(64 * 1024);
    let (r, w) = tokio::io::split(ours);
    let (ar, aw) = tokio::io::split(theirs);
    (Peer::over("fake", r, w, wire), App { lines: BufReader::new(ar).lines(), out: aw })
}

#[tokio::test]
async fn answers_go_to_their_request_and_what_the_app_says_is_taken_in_order() {
    let (mut p, mut app) = pair(Wire::JsonRpc { header: true });
    let rx = p.request("initialize", json!({"v": 1})).expect("sent");
    let sent = app.next().await;
    assert_eq!(
        (sent["jsonrpc"].as_str(), sent["method"].as_str(), sent["id"].as_u64()),
        (Some("2.0"), Some("initialize"), Some(1))
    );
    app.say(r#"{"jsonrpc":"2.0","method":"note","params":{"n":1}}"#).await;
    app.say("not json at all").await;
    app.say(r#"{"jsonrpc":"2.0","id":"q1","method":"ask","params":{"what":"x"}}"#).await;
    app.say(r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#).await;
    assert_eq!(rx.await.expect("answered"), Ok(json!({"ok": true})));
    assert_eq!(p.next().await, Some(Incoming::Notice { method: "note".into(), params: json!({"n": 1}) }));
    assert_eq!(p.next().await, Some(Incoming::Unreadable("not json at all".into())));
    let Some(Incoming::Request { id, method, .. }) = p.next().await else { panic!("a request") };
    assert_eq!((id.clone(), method.as_str()), (json!("q1"), "ask"));
    p.respond(&id, json!({"outcome": "no"})).expect("sent");
    assert_eq!(app.next().await, json!({"jsonrpc": "2.0", "id": "q1", "result": {"outcome": "no"}}));
    p.respond_error(&json!(7), -32601, "not offered").expect("sent");
    assert_eq!(app.next().await["error"]["code"], -32601);
}

#[tokio::test]
async fn an_app_that_leaves_the_header_out_is_spoken_to_without_it() {
    let (mut p, mut app) = pair(Wire::JsonRpc { header: false });
    let _rx = p.request("thread/start", json!({})).expect("sent");
    let sent = app.next().await;
    assert!(sent.get("jsonrpc").is_none(), "{sent}");
    p.notify("initialized", json!({})).expect("sent");
    assert_eq!(app.next().await, json!({"method": "initialized", "params": {}}));
}

#[tokio::test]
async fn an_error_answer_is_the_apps_words_and_an_app_that_ends_lets_every_request_go() {
    let (mut p, mut app) = pair(Wire::JsonRpc { header: true });
    let call = tokio::spawn(async move {
        let r = p.call("session/new", json!({}), Duration::from_secs(10)).await;
        (p, r)
    });
    let sent = app.next().await;
    app.say(
        &json!({"jsonrpc": "2.0", "id": sent["id"], "error": {"code": -32000, "message": "auth required"}}).to_string(),
    )
    .await;
    let (mut p, r) = call.await.expect("ran");
    assert_eq!(r, Err(AppError::Refused("fake refused session/new: auth required".into())));
    let waiting = p.request("session/prompt", json!({})).expect("sent");
    drop(app);
    assert!(waiting.await.is_err(), "let go when the app ended");
    assert_eq!(p.next().await, None);
    assert!(p.gone());
    assert!(p.notify("x", json!({})).is_err());
}

#[tokio::test]
async fn plain_lines_are_taken_as_they_are() {
    let (mut p, mut app) = pair(Wire::Lines);
    app.say(r#"{"type":"system","subtype":"init","session_id":"s1"}"#).await;
    app.say(r#"{"id":3,"result":1}"#).await;
    assert_eq!(p.next().await, Some(Incoming::Line(json!({"type": "system", "subtype": "init", "session_id": "s1"}))));
    assert_eq!(p.next().await, Some(Incoming::Line(json!({"id": 3, "result": 1}))), "no answer in plain lines");
    p.send(&json!({"type": "user"})).expect("sent");
    assert_eq!(app.next().await, json!({"type": "user"}));
}

#[tokio::test]
async fn a_line_past_the_longest_ends_the_app_and_is_never_held_whole() {
    let (mut p, mut app) = pair(Wire::Lines);
    // More than the longest line, with no end of line for a while: never kept whole, and what follows it is not
    // taken as if nothing had been lost (an ask or an answer may have been in it).
    let long = "x".repeat(LONGEST_LINE + 10);
    let writer = tokio::spawn(async move {
        app.out.write_all(long.as_bytes()).await.expect("write");
        app.say(r#"{"type":"after"}"#).await;
        app
    });
    let got = tokio::time::timeout(Duration::from_secs(10), p.next()).await.expect("in time");
    assert_eq!(got, None, "it ended");
    assert!(p.gone());
    let e = p.gone_error_heard().await.to_string();
    assert!(e.contains("longer than"), "{e}");
    drop(writer.await);
}

#[cfg(unix)]
mod child {
    use super::*;

    fn script(dir: &Path, body: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("fake-app");
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).expect("write");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        p
    }

    fn env() -> Vec<(String, String)> {
        vec![("PATH".into(), "/usr/bin:/bin".into())]
    }

    #[tokio::test]
    async fn a_fake_app_answers_and_gets_only_the_variables_it_is_given() {
        let dir = tempfile::tempdir().expect("temp");
        // It answers its first request with what it was given: its variables that name a key, and where it runs.
        let app = script(
            dir.path(),
            r#"read -r line
keys=$(env | grep -c -i -e KEY -e TOKEN)
printf '{"jsonrpc":"2.0","id":1,"result":{"keys":%s,"cwd":"%s"}}\n' "$keys" "$(pwd)"
read -r line"#,
        );
        let mut env = env();
        env.push(("HOME".into(), dir.path().display().to_string()));
        let mut p = Peer::start("fake", &app, &[], dir.path(), &env, Wire::JsonRpc { header: true }).expect("started");
        let said = p.call("initialize", json!({}), Duration::from_secs(10)).await.expect("answered");
        assert_eq!(said["keys"], 0);
        let cwd = std::fs::canonicalize(dir.path()).expect("real");
        assert_eq!(std::fs::canonicalize(said["cwd"].as_str().expect("cwd")).expect("real"), cwd);
        p.close(Duration::from_secs(5)).await;
    }

    #[tokio::test]
    async fn an_app_that_dies_says_why_with_its_stderr() {
        let dir = tempfile::tempdir().expect("temp");
        let app = script(dir.path(), "read -r line\necho 'not signed in: run login' >&2\nexit 3");
        let mut p =
            Peer::start("fake", &app, &[], dir.path(), &env(), Wire::JsonRpc { header: true }).expect("started");
        let e = p.call("initialize", json!({}), Duration::from_secs(10)).await.expect_err("it died");
        assert_eq!(e, AppError::Ended("fake ended (not signed in: run login)".into()));
    }

    #[tokio::test]
    async fn of_a_long_line_of_its_errors_only_the_start_is_kept() {
        let dir = tempfile::tempdir().expect("temp");
        let app = script(dir.path(), "head -c 900000 /dev/zero | tr '\\0' x >&2\nexit 3");
        let mut p = Peer::start("fake", &app, &[], dir.path(), &env(), Wire::Lines).expect("started");
        assert_eq!(p.next().await, None);
        let AppError::Ended(e) = p.gone_error_heard().await else { panic!("ended") };
        assert!(e.contains("xxx") && e.len() < 10_000, "{}", e.len());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn an_app_dropped_is_ended_with_what_it_started() {
        let dir = tempfile::tempdir().expect("temp");
        let marker = dir.path().join("child.pid");
        // It starts a child of its own that would outlive it, then waits.
        let app = script(dir.path(), &format!("sleep 60 &\necho $! > {}\nwait", marker.display()));
        let p = Peer::start("fake", &app, &[], dir.path(), &env(), Wire::Lines).expect("started");
        let mut pid = None;
        for _ in 0..200 {
            pid = std::fs::read_to_string(&marker).ok().and_then(|s| s.trim().parse::<i32>().ok());
            if pid.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let pid = pid.expect("its child started");
        drop(p);
        let mut alive = true;
        for _ in 0..200 {
            if !alive_now(pid) {
                alive = false;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!alive, "its child was ended with it");
    }

    /// The pid a fake app wrote to `marker` once it started its own child.
    #[cfg(target_os = "linux")]
    async fn written_pid(marker: &Path) -> i32 {
        for _ in 0..200 {
            if let Some(pid) = std::fs::read_to_string(marker).ok().and_then(|s| s.trim().parse::<i32>().ok()) {
                return pid;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("its child never started")
    }

    #[cfg(target_os = "linux")]
    async fn ends_soon(pid: i32) -> bool {
        for _ in 0..200 {
            if !alive_now(pid) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        false
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn an_app_that_ends_by_itself_once_its_input_closes_is_ended_with_what_it_started() {
        let dir = tempfile::tempdir().expect("temp");
        let marker = dir.path().join("child.pid");
        // A child of its own that would outlive it (its stdout elsewhere), then it ends cleanly at the end of input.
        let app = script(
            dir.path(),
            &format!("sleep 60 >/dev/null 2>&1 &\necho $! > {}\nread -r line\nexit 0", marker.display()),
        );
        let mut p = Peer::start("fake", &app, &[], dir.path(), &env(), Wire::Lines).expect("started");
        let pid = written_pid(&marker).await;
        p.close(Duration::from_secs(5)).await;
        assert!(ends_soon(pid).await, "its child was ended with it");
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn an_app_that_dies_while_a_child_of_its_holds_its_output_is_heard_ended() {
        let dir = tempfile::tempdir().expect("temp");
        // Its child keeps the app's stdout open: the end of its output never comes, its own end does.
        let app = script(
            dir.path(),
            r#"sleep 60 &
echo '{"type":"said"}'
exit 1"#,
        );
        let mut p = Peer::start("fake", &app, &[], dir.path(), &env(), Wire::Lines).expect("started");
        let first = tokio::time::timeout(Duration::from_secs(5), p.next()).await.expect("in time");
        assert_eq!(first, Some(Incoming::Line(json!({"type": "said"}))), "what it said before it ended is taken");
        let then = tokio::time::timeout(Duration::from_secs(5), p.next()).await;
        assert_eq!(then, Ok(None), "its end is heard, not waited for past it");
        assert!(p.gone());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn an_app_that_ends_by_itself_is_ended_with_what_it_started_at_once() {
        let dir = tempfile::tempdir().expect("temp");
        let marker = dir.path().join("child.pid");
        let app = script(dir.path(), &format!("sleep 60 >/dev/null 2>&1 &\necho $! > {}\nexit 0", marker.display()));
        let p = Peer::start("fake", &app, &[], dir.path(), &env(), Wire::Lines).expect("started");
        let pid = written_pid(&marker).await;
        assert!(ends_soon(pid).await, "its child was ended as it ended, the peer still held");
        assert_eq!(p.pid(), None, "its id is not kept to be signalled again");
        drop(p);
    }

    /// Whether the process runs (a zombie, ended and not yet reaped by its parent, does not).
    #[cfg(target_os = "linux")]
    fn alive_now(pid: i32) -> bool {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(s) => !s.rsplit(')').next().is_some_and(|rest| rest.trim_start().starts_with('Z')),
            Err(_) => false,
        }
    }
}
