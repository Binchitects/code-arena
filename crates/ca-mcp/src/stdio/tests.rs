//! The stdio client against a fake server in this process (its streams a pipe in memory), and a child process.

use super::*;
use crate::{Client, DEADLINE, LATEST};
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

/// The server's end: what the client wrote, line by line, and what it is told.
struct Fake {
    lines: tokio::io::Lines<BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>>,
    out: tokio::io::WriteHalf<tokio::io::DuplexStream>,
}

impl Fake {
    async fn next(&mut self) -> Value {
        let l = tokio::time::timeout(Duration::from_secs(10), self.lines.next_line())
            .await
            .expect("in time")
            .expect("read")
            .expect("a line");
        serde_json::from_str(&l).expect("json")
    }

    async fn say(&mut self, v: Value) {
        self.out.write_all(format!("{v}\n").as_bytes()).await.expect("write");
    }

    /// Answers `initialize` with `version` and takes `notifications/initialized`.
    async fn begin(&mut self, version: &str, caps: Value) {
        let init = self.next().await;
        assert_eq!(init["method"], "initialize");
        assert_eq!(init["params"]["protocolVersion"], LATEST);
        self.say(json!({"jsonrpc": "2.0", "id": init["id"], "result": {"protocolVersion": version, "capabilities": caps, "serverInfo": {"name": "fake"}}})).await;
        assert_eq!(self.next().await["method"], "notifications/initialized");
    }
}

/// Waits until the client has heard its server end (its reader saw the end of its stdout), as a session that comes
/// back to it later would find it.
async fn heard_gone(c: &Client) {
    for _ in 0..500 {
        if c.gone() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the end of the server was never heard");
}

fn pair() -> (Client, Fake) {
    let (client_end, server_end) = tokio::io::duplex(64 * 1024);
    let (cr, cw) = tokio::io::split(client_end);
    let (sr, sw) = tokio::io::split(server_end);
    let c = Client::over(Box::new(StdioTransport::over("fake", cr, cw)));
    (c, Fake { lines: BufReader::new(sr).lines(), out: sw })
}

#[tokio::test]
async fn the_version_agreed_is_kept_and_one_not_spoken_refused() {
    let (mut c, mut f) = pair();
    let (r, ()) = tokio::join!(c.initialize(), f.begin("2025-03-26", json!({})));
    r.expect("init");
    assert_eq!(c.protocol.as_deref(), Some("2025-03-26"));
    assert_eq!(c.server_name.as_deref(), Some("fake"));

    let (mut c, mut f) = pair();
    let server = async {
        let init = f.next().await;
        f.say(json!({"jsonrpc": "2.0", "id": init["id"], "result": {"protocolVersion": "1999-01-01"}})).await;
    };
    let (r, ()) = tokio::join!(c.initialize(), server);
    assert!(matches!(r, Err(McpError::Version { theirs, .. }) if theirs == "1999-01-01"));

    // A stateless server refuses the handshake, naming what it speaks.
    let (mut c, mut f) = pair();
    let server = async {
        let init = f.next().await;
        f.say(json!({"jsonrpc": "2.0", "id": init["id"], "error": {"code": -32601, "message": "Method not found", "data": {"supported": ["2026-07-28"]}}})).await;
    };
    let (r, ()) = tokio::join!(c.initialize(), server);
    let e = r.expect_err("refused");
    assert!(
        e.to_string()
            .ends_with("speaks MCP 2026-07-28; Code Arena speaks 2025-11-25, 2025-06-18, 2025-03-26, 2024-11-05"),
        "{e}"
    );
}

#[tokio::test]
async fn another_version_is_asked_for_once_only() {
    let (mut c, mut f) = pair();
    // A server whose list of versions changes with each answer.
    let server = async {
        for theirs in ["2025-06-18", "2025-03-26"] {
            let init = f.next().await;
            f.say(json!({"jsonrpc": "2.0", "id": init["id"], "error": {"code": -32602, "message": "Unsupported protocol version", "data": {"supported": [theirs]}}})).await;
        }
        f
    };
    let (r, _f) = tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(c.initialize(), server) })
        .await
        .expect("it gives up");
    assert!(matches!(r, Err(McpError::Version { ref theirs, .. }) if theirs == "2025-03-26"), "{r:?}");
}

#[tokio::test]
async fn a_line_that_is_not_utf8_is_skipped_and_the_server_kept() {
    let (mut c, mut f) = pair();
    let (r, ()) = tokio::join!(c.initialize(), f.begin(LATEST, json!({})));
    r.expect("init");
    let server = async {
        let call = f.next().await;
        f.out.write_all(b"a log line in Latin-1: caf\xe9\n").await.expect("write");
        f.say(json!({"jsonrpc": "2.0", "id": call["id"], "result": {"content": [{"type": "text", "text": "ok"}]}}))
            .await;
    };
    let mut quiet = |_: &Report| {};
    let (r, ()) = tokio::join!(c.call_tool("x", json!({}), Duration::from_secs(10), &mut quiet), server);
    assert_eq!(r.expect("call").text, "ok");
}

#[tokio::test]
async fn pings_and_other_requests_of_the_server_are_answered_and_errors_kept_whole() {
    let (mut c, mut f) = pair();
    let (r, ()) = tokio::join!(c.initialize(), f.begin(LATEST, json!({})));
    r.expect("init");
    let server = async {
        let call = f.next().await;
        assert_eq!(call["method"], "tools/call");
        f.say(json!({"jsonrpc": "2.0", "id": "a", "method": "ping"})).await;
        assert_eq!(f.next().await, json!({"jsonrpc": "2.0", "id": "a", "result": {}}));
        f.say(json!({"jsonrpc": "2.0", "id": 9, "method": "roots/list"})).await;
        assert_eq!(f.next().await["error"]["code"], -32601);
        // A notification is never answered: the next line is the next call.
        f.say(json!({"jsonrpc": "2.0", "method": "notifications/message", "params": {}})).await;
        f.say(json!({"jsonrpc": "2.0", "id": call["id"], "error": {"code": -32602, "message": "Unknown tool", "data": {"name": "x"}}})).await;
        assert_eq!(f.next().await["method"], "tools/list");
    };
    let client = async {
        let e = c.call_tool("x", json!({}), Duration::from_secs(10), &mut |_| {}).await.expect_err("error");
        let McpError::Rpc { error, .. } = &e else { panic!("{e}") };
        assert_eq!((error.code, error.data.clone()), (-32602, Some(json!({"name": "x"}))));
        // Sent to see that nothing else came first; never answered.
        let _ = tokio::time::timeout(Duration::from_millis(1), c.list_tools()).await;
    };
    tokio::join!(server, client);
}

#[tokio::test]
async fn progress_goes_to_the_call_it_names_and_a_batch_is_read() {
    let (mut c, mut f) = pair();
    let (r, ()) = tokio::join!(c.initialize(), f.begin(LATEST, json!({})));
    r.expect("init");
    let server = async {
        let call = f.next().await;
        let token = call["params"]["_meta"]["progressToken"].clone();
        assert_eq!(token, json!(format!("p{}", call["id"])));
        // Another call's report is not this one's.
        f.say(json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {"progressToken": "p999", "progress": 9}})).await;
        f.say(json!([
            {"jsonrpc": "2.0", "method": "notifications/progress", "params": {"progressToken": token, "progress": 1, "total": 4, "message": "a quarter"}},
            {"jsonrpc": "2.0", "id": call["id"], "result": {"content": [{"type": "text", "text": "ok"}]}}
        ]))
        .await;
    };
    let mut said = vec![];
    let mut hear = |p: &Report| said.push(p.clone());
    let (r, ()) = tokio::join!(c.call_tool("x", json!({}), Duration::from_secs(10), &mut hear), server);
    assert_eq!(r.expect("call").text, "ok");
    assert_eq!(said, vec![Report { progress: 1.0, total: Some(4.0), message: "a quarter".into() }]);
}

#[tokio::test]
async fn a_dropped_call_is_told_to_the_server_and_its_late_answer_heard_by_nobody() {
    let (mut c, mut f) = pair();
    let (r, ()) = tokio::join!(c.initialize(), f.begin(LATEST, json!({})));
    r.expect("init");
    let mut quiet = |_: &Report| {};
    let id = {
        let call = c.call_tool("slow", json!({}), Duration::from_secs(60), &mut quiet);
        tokio::select! {
            _ = call => panic!("it should still run"),
            v = f.next() => v["id"].clone(),
        }
    };
    let told = f.next().await;
    assert_eq!(told["method"], "notifications/cancelled");
    assert_eq!(told["params"]["requestId"], id);
    // The answer that comes late is no other call's.
    f.say(json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": "late"}]}})).await;
    let server = async {
        let call = f.next().await;
        f.say(json!({"jsonrpc": "2.0", "id": call["id"], "result": {"content": [{"type": "text", "text": "mine"}]}}))
            .await;
    };
    let mut quiet = |_: &Report| {};
    let (r, ()) = tokio::join!(c.call_tool("next", json!({}), Duration::from_secs(10), &mut quiet), server);
    assert_eq!(r.expect("call").text, "mine");
}

#[tokio::test]
async fn a_change_of_tools_is_told() {
    let (mut c, mut f) = pair();
    let changed = Arc::new(tokio::sync::Notify::new());
    c.on_tools_changed(changed.clone());
    let (r, ()) = tokio::join!(c.initialize(), f.begin(LATEST, json!({"tools": {"listChanged": true}})));
    r.expect("init");
    assert!(c.tells_tool_changes());
    f.say(json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"})).await;
    tokio::time::timeout(Duration::from_secs(10), changed.notified()).await.expect("told");
}

#[cfg(unix)]
mod child {
    use super::*;

    /// A tiny MCP server in sh: answers initialize, lists one tool, echoes a call.
    const SERVER: &str = r#"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18","serverInfo":{"name":"echo"}}}\n' "$id" ;;
    *'"tools/list"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"echo","inputSchema":{"type":"object"}}]}}\n' "$id" ;;
    *'"tools/call"'*) printf '{"jsonrpc":"2.0","method":"notifications/progress","params":{"progress":1,"total":2}}\n'
                       printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"echoed"}]}}\n' "$id" ;;
  esac
done
"#;

    #[tokio::test]
    async fn a_child_process_server() {
        let spec = StdioSpec {
            name: "echo".into(),
            command: "sh".into(),
            args: vec!["-c".into(), SERVER.into()],
            ..Default::default()
        };
        let mut c = Client::stdio(spec).await.expect("start");
        c.initialize().await.expect("init");
        assert_eq!(c.server_name.as_deref(), Some("echo"));
        assert_eq!(c.protocol.as_deref(), Some("2025-06-18"));
        assert_eq!(c.list_tools().await.expect("tools")[0].name, "echo");
        let mut said = vec![];
        let r =
            c.call_tool("echo", json!({}), Duration::from_secs(10), &mut |p| said.push(p.text())).await.expect("call");
        assert_eq!(r.text, "echoed");
        // A report that names no call is taken as the running one's.
        assert_eq!(said, vec!["50%"]);
    }

    #[tokio::test]
    async fn a_child_that_ended_between_calls_fails_the_next_at_once() {
        // It answers one call, then ends.
        let once = SERVER.replace("\"echoed\"}]}}\\n' \"$id\" ;;", "\"echoed\"}]}}\\n' \"$id\"; exit 0 ;;");
        assert_ne!(once, SERVER);
        let spec = StdioSpec {
            name: "once".into(),
            command: "sh".into(),
            args: vec!["-c".into(), once],
            ..Default::default()
        };
        let mut c = Client::stdio(spec).await.expect("start");
        c.initialize().await.expect("init");
        assert_eq!(c.call_tool("echo", json!({}), DEADLINE, &mut |_| {}).await.expect("call").text, "echoed");
        // It has ended by the next call: nothing waited when its end was heard.
        heard_gone(&c).await;
        let mut quiet = |_: &Report| {};
        let call = c.call_tool("echo", json!({}), DEADLINE, &mut quiet);
        let e = tokio::time::timeout(Duration::from_secs(5), call).await.expect("at once").expect_err("ended");
        assert!(e.gone(), "{e}");
    }

    #[tokio::test]
    async fn a_server_that_ends_is_said() {
        let spec = StdioSpec {
            name: "gone".into(),
            command: "sh".into(),
            args: vec!["-c".into(), "echo bye >&2; exit 0".into()],
            ..Default::default()
        };
        let mut c = Client::stdio(spec).await.expect("start");
        let e = c.initialize().await.expect_err("ended");
        assert!(e.gone(), "{e}");
        // A server that could not start is said as one that ended, with its last words; no call was lost.
        let said = e.to_string();
        assert!(said.starts_with("gone") && said.contains("bye") && !said.contains("call"), "{said}");
    }

    /// Whether a process is gone: not there, or only its exit left (a zombie no one has reaped yet).
    #[cfg(target_os = "linux")]
    fn gone(pid: &str) -> bool {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Err(_) => true,
            Ok(stat) => stat.rsplit_once(") ").is_some_and(|(_, rest)| rest.starts_with('Z')),
        }
    }

    /// The pid of what a server through a wrapper started, once it has said it on stderr.
    #[cfg(target_os = "linux")]
    async fn started(t: &StdioTransport) -> String {
        for _ in 0..100 {
            if let Some(pid) = t.stderr.lock().ok().and_then(|k| k.front().cloned()) {
                return pid;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the wrapper said no pid");
    }

    /// What a wrapper (npx, uvx, sh -c) starts is ended with it, whether it was dropped or closed.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn what_a_wrapper_started_ends_with_the_client() {
        for close in [false, true] {
            let spec = StdioSpec {
                name: "wrapped".into(),
                command: "sh".into(),
                // Neither the wrapper nor what it starts reads its stdin: a closed stdin ends neither.
                args: vec!["-c".into(), "sleep 1000 & echo $! >&2; wait".into()],
                ..Default::default()
            };
            let mut t = StdioTransport::start(spec).await.expect("start");
            let pid = started(&t).await;
            assert!(!gone(&pid), "{pid} runs");
            // Listed for `kill_all` while it runs, and no longer once it has ended.
            let server = t.child.as_ref().and_then(tokio::process::Child::id).expect("its id");
            assert!(super::super::started().contains(&server));
            if close {
                tokio::time::timeout(Duration::from_secs(10), t.close()).await.expect("closed in time");
            }
            drop(t);
            assert!(!super::super::started().contains(&server));
            let mut waited = 0;
            while !gone(&pid) && waited < 100 {
                tokio::time::sleep(Duration::from_millis(50)).await;
                waited += 1;
            }
            assert!(gone(&pid), "{pid} still runs (closed: {close})");
        }
    }

    /// A server stuck in a call, reading nothing more, is ended with what it started at the call's deadline.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_server_stuck_in_a_call_is_ended_at_its_deadline() {
        let stuck = SERVER.replace(
            "    *'\"tools/call\"'*)",
            "    *'\"tools/call\"'*) sleep 1000 & echo $! >&2; wait ;;\n    *'\"never\"'*)",
        );
        assert_ne!(stuck, SERVER);
        let spec = StdioSpec {
            name: "stuck".into(),
            command: "sh".into(),
            args: vec!["-c".into(), stuck],
            ..Default::default()
        };
        let t = StdioTransport::start(spec).await.expect("start");
        let said = t.stderr.clone();
        let mut c = Client::over(Box::new(t));
        c.initialize().await.expect("init");
        let e = c.call_tool("echo", json!({}), Duration::from_secs(1), &mut |_| {}).await.expect_err("stuck");
        assert!(matches!(e, McpError::Stuck { .. }), "{e}");
        assert!(c.gone());
        // Ended with what it started, while its client is still held.
        let pid = said.lock().ok().and_then(|k| k.front().cloned()).expect("the pid it said");
        let mut waited = 0;
        while !gone(&pid) && waited < 100 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            waited += 1;
        }
        assert!(gone(&pid), "{pid} still runs");
        drop(c);
    }

    /// A wrapped server that refuses `initialize` is let go at once: what it started (holding its stdout) goes too.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn what_a_wrapper_started_ends_when_its_initialize_failed() {
        const REFUSES: &str = r#"
sleep 1000 & echo $! >&2
IFS= read -r line
id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32603,"message":"not ready"}}\n' "$id"
wait
"#;
        let spec = StdioSpec {
            name: "refuses".into(),
            command: "sh".into(),
            args: vec!["-c".into(), REFUSES.into()],
            ..Default::default()
        };
        let t = StdioTransport::start(spec).await.expect("start");
        let pid = started(&t).await;
        let mut c = Client::over(Box::new(t));
        let e = c.initialize().await.expect_err("refused");
        assert!(matches!(e, McpError::Rpc { .. }), "{e}");
        assert!(!gone(&pid), "{pid} runs");
        drop(c);
        let mut waited = 0;
        while !gone(&pid) && waited < 100 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            waited += 1;
        }
        assert!(gone(&pid), "{pid} still runs");
    }
}

#[tokio::test]
async fn a_server_that_ended_between_calls_fails_the_next_at_once() {
    let (mut c, mut f) = pair();
    let (r, ()) = tokio::join!(c.initialize(), f.begin(LATEST, json!({})));
    r.expect("init");
    // The server ends while nothing waits: its reader hears the end before the next call is made.
    drop(f);
    heard_gone(&c).await;
    let mut quiet = |_: &Report| {};
    let call = c.call_tool("x", json!({}), DEADLINE, &mut quiet);
    let e = tokio::time::timeout(Duration::from_secs(2), call).await.expect("at once").expect_err("ended");
    assert!(e.gone(), "{e}");
    // And so does a notification, and every call after it.
    let e = tokio::time::timeout(Duration::from_secs(2), c.list_tools()).await.expect("at once").expect_err("ended");
    assert!(e.gone(), "{e}");
}

#[tokio::test]
async fn a_pipe_that_breaks_under_a_waiting_call_ends_it() {
    // The writer fails on a pipe whose reader stays open: the waiting call hears it from the writer, not the reader.
    let (client_end, server_end) = tokio::io::duplex(64 * 1024);
    let (cr, _cw) = tokio::io::split(client_end);
    let (_sr, sw) = tokio::io::split(server_end);
    let (dead, gone) = tokio::io::duplex(16);
    drop(gone);
    let mut t = StdioTransport::over("fake", cr, dead);
    let msg = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {}});
    let r = tokio::time::timeout(Duration::from_secs(2), t.request(1, &msg, DEADLINE, &mut 2, &mut |_| {})).await;
    let e = r.expect("at once").expect_err("ended");
    assert!(e.gone(), "{e}");
    drop(sw);
}

#[tokio::test]
async fn a_quiet_call_whose_server_answers_a_ping_is_given_up_and_the_server_kept() {
    let (mut c, mut f) = pair();
    let (r, ()) = tokio::join!(c.initialize(), f.begin(LATEST, json!({})));
    r.expect("init");
    let server = async {
        let call = f.next().await;
        assert_eq!(call["method"], "tools/call");
        let ping = f.next().await;
        assert_eq!(ping["method"], "ping");
        // The session's next id, as small as the call's.
        assert_eq!(ping["id"], json!(call["id"].as_u64().expect("an id") + 1));
        f.say(json!({"jsonrpc": "2.0", "id": ping["id"], "result": {}})).await;
        assert_eq!(f.next().await["method"], "notifications/cancelled");
        ping["id"].as_u64().expect("an id")
    };
    let mut quiet = |_: &Report| {};
    let (r, ping) = tokio::join!(c.call_tool("slow", json!({}), Duration::from_secs(1), &mut quiet), server);
    assert!(matches!(r, Err(McpError::Timeout(1))), "{r:?}");
    assert!(!c.gone());
    // The next request does not take the ping's id again.
    let server = async {
        let call = f.next().await;
        assert_eq!(call["id"], json!(ping + 1));
        f.say(json!({"jsonrpc": "2.0", "id": call["id"], "result": {"content": []}})).await;
    };
    let (r, ()) = tokio::join!(c.call_tool("fast", json!({}), DEADLINE, &mut quiet), server);
    r.expect("answered");
}

#[tokio::test]
async fn a_quiet_call_to_a_server_whose_ids_are_32_bits_wide_is_given_up_and_the_server_kept() {
    let (mut c, mut f) = pair();
    let (r, ()) = tokio::join!(c.initialize(), f.begin(LATEST, json!({})));
    r.expect("init");
    let server = async {
        assert_eq!(f.next().await["method"], "tools/call");
        let ping = f.next().await;
        assert_eq!(ping["method"], "ping");
        // An id it cannot read is never answered.
        if ping["id"].as_u64().is_some_and(|id| u32::try_from(id).is_ok()) {
            f.say(json!({"jsonrpc": "2.0", "id": ping["id"], "result": {}})).await;
        }
    };
    let mut quiet = |_: &Report| {};
    let (r, ()) = tokio::join!(c.call_tool("slow", json!({}), Duration::from_secs(1), &mut quiet), server);
    // Only past its deadline: given up and told, not ended as stuck.
    assert!(matches!(r, Err(McpError::Timeout(1))), "{r:?}");
    assert!(!c.gone());
}

#[tokio::test]
async fn a_server_that_no_longer_reads_what_is_sent_is_ended_at_its_calls_deadline() {
    // Its stdout stays open and silent; its stdin is a pipe of 16 bytes that nothing reads.
    let (cr, _says_nothing) = tokio::io::duplex(64);
    let (cw, _reads_nothing) = tokio::io::duplex(16);
    let mut t = StdioTransport::over("deaf", cr, cw);
    let msg = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "x", "arguments": {}}});
    let r =
        tokio::time::timeout(Duration::from_secs(10), t.request(1, &msg, Duration::from_secs(1), &mut 2, &mut |_| {}))
            .await
            .expect("at its deadline");
    let e = r.expect_err("ended");
    // Given up, not to be sent again; the transport is gone, so the next call goes to a new server.
    assert!(matches!(e, McpError::Stuck { secs: 1, in_call: true, .. }) && !e.gone() && !e.untaken(), "{e}");
    assert!(e.to_string().contains("not even a ping") && e.to_string().contains("not sent again"), "{e}");
    // Under `initialize` or `tools/list` it speaks of no call.
    let said = crate::unanswered(e).to_string();
    assert!(said.ends_with("not even a ping, and was ended") && !said.contains("call"), "{said}");
    assert!(t.gone());
    // The next call is not sent to it: it fails at once, for a new server to take.
    let msg = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {}});
    let r = tokio::time::timeout(Duration::from_secs(2), t.request(2, &msg, DEADLINE, &mut 3, &mut |_| {})).await;
    let e = r.expect("at once").expect_err("ended");
    assert!(e.gone() && e.untaken(), "{e}");
}

#[cfg(windows)]
mod windows_child {
    use super::*;

    /// Whether the process with this id still runs, as `tasklist` tells it.
    fn runs(pid: &str) -> bool {
        let out = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
            .output()
            .expect("tasklist");
        String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
    }

    /// What a wrapper starts is ended with it, whether it was dropped or closed: its Job Object ends them all.
    #[tokio::test]
    async fn what_a_wrapper_started_ends_with_the_client() {
        for close in [false, true] {
            let spec = StdioSpec {
                name: "wrapped".into(),
                command: "powershell".into(),
                // Neither the wrapper nor what it starts reads its stdin: a closed stdin ends neither.
                args: vec![
                    "-NoProfile".into(),
                    "-NonInteractive".into(),
                    "-Command".into(),
                    "$ProgressPreference = 'SilentlyContinue'; \
                     $p = Start-Process -FilePath ping -ArgumentList '-n','1000','127.0.0.1' -NoNewWindow -PassThru; \
                     [Console]::Error.WriteLine($p.Id); $p.WaitForExit()"
                        .into(),
                ],
                ..Default::default()
            };
            let mut t = StdioTransport::start(spec).await.expect("start");
            assert!(t.job.is_some(), "in a job");
            let mut pid = None;
            for _ in 0..120 {
                // Its first line of digits: PowerShell may say other things on its stderr before it.
                pid = t.stderr.lock().ok().and_then(|k| {
                    k.iter()
                        .find(|l| !l.is_empty() && l.trim().chars().all(|c| c.is_ascii_digit()))
                        .map(|l| l.trim().to_string())
                });
                if pid.is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            let pid = pid.expect("the wrapper said its child's id");
            assert!(runs(&pid), "{pid} runs");
            if close {
                tokio::time::timeout(Duration::from_secs(10), t.close()).await.expect("closed in time");
            }
            drop(t);
            let mut waited = 0;
            while runs(&pid) && waited < 40 {
                tokio::time::sleep(Duration::from_millis(250)).await;
                waited += 1;
            }
            assert!(!runs(&pid), "{pid} still runs (closed: {close})");
        }
    }
}
