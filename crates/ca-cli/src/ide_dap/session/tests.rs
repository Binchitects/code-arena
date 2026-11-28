use super::*;

fn launch() -> Launch {
    Launch { name: "App".into(), adapter: "gdb".into(), kind: "cppdbg".into(), ..Launch::default() }
}

fn request(seq: i64, command: &str) -> Value {
    json!({"seq": seq, "type": "request", "command": command, "arguments": {}})
}

#[test]
fn each_window_s_numbers_become_the_session_s_and_come_back_with_the_answer() {
    let mut r = Relay::new();
    let a = r.from_window(Some("a"), request(1, "threads"), &launch()).unwrap();
    let b = r.from_window(Some("b"), request(1, "threads"), &launch()).unwrap();
    assert_eq!((a["seq"].as_i64(), b["seq"].as_i64()), (Some(1), Some(2)));
    let t = r.from_adapter(json!({"seq": 9, "type": "response", "request_seq": 2, "command": "threads", "success": true}));
    assert_eq!(t.out.len(), 1);
    assert_eq!(t.out[0].0.as_deref(), Some("b"));
    assert_eq!(t.out[0].1["request_seq"], 1);
    // A response nobody asked for is dropped.
    let t = r.from_adapter(json!({"type": "response", "request_seq": 2, "command": "threads", "success": true}));
    assert!(t.out.is_empty());
}

#[test]
fn initialize_says_what_the_driver_answers_for_the_window() {
    let mut r = Relay::new();
    let m = r.from_window(Some("a"), request(1, "initialize"), &launch()).unwrap();
    assert_eq!(m["arguments"]["adapterID"], "cppdbg");
    assert_eq!(m["arguments"]["supportsRunInTerminalRequest"], true);
    assert_eq!(m["arguments"]["supportsStartDebuggingRequest"], false);
    let t = r.from_adapter(json!({"type": "response", "request_seq": 1, "command": "initialize", "success": true,
        "body": {"supportsTerminateRequest": true}}));
    assert!(t.state.is_none());
    assert_eq!(r.snapshot("1", &launch())["capabilities"]["supportsTerminateRequest"], true);
}

#[test]
fn what_is_no_request_is_not_passed_on() {
    let mut r = Relay::new();
    let answer = json!({"seq": 1, "type": "response", "request_seq": 3, "command": "runInTerminal"});
    assert_eq!(r.from_window(Some("a"), answer, &launch()), Err(None));
}

#[test]
fn a_cancel_names_the_request_by_the_session_s_number() {
    let mut r = Relay::new();
    r.from_window(Some("a"), request(1, "evaluate"), &launch()).unwrap();
    r.from_window(Some("a"), request(5, "stackTrace"), &launch()).unwrap();
    let mut cancel = request(6, "cancel");
    cancel["arguments"]["requestId"] = json!(5);
    let m = r.from_window(Some("a"), cancel.clone(), &launch()).unwrap();
    assert_eq!(m["arguments"]["requestId"], 2);
    // Another window's request is not this one's to cancel.
    let m = r.from_window(Some("b"), cancel, &launch()).unwrap();
    assert!(m["arguments"].get("requestId").is_none());
}

#[test]
fn the_state_follows_the_launch_the_stops_and_the_steps() {
    let mut r = Relay::new();
    r.from_window(Some("a"), request(1, "launch"), &launch()).unwrap();
    let t = r.from_adapter(json!({"type": "response", "request_seq": 1, "command": "launch", "success": true}));
    assert_eq!(t.state, Some("running"));
    let t = r.from_adapter(json!({"type": "event", "event": "stopped", "body": {"reason": "breakpoint", "threadId": 1}}));
    assert_eq!(t.state, Some("stopped"));
    assert_eq!(t.out[0].0, None);
    r.from_window(Some("a"), request(2, "next"), &launch()).unwrap();
    // The step's stop comes before its answer: the answer does not mean it runs.
    r.from_adapter(json!({"type": "event", "event": "stopped", "body": {"reason": "step", "threadId": 1}}));
    let t = r.from_adapter(json!({"type": "response", "request_seq": 2, "command": "next", "success": true}));
    assert_eq!(t.state, None);
    assert_eq!(r.state(), "stopped");
    r.from_window(Some("a"), request(3, "continue"), &launch()).unwrap();
    let t = r.from_adapter(json!({"type": "response", "request_seq": 3, "command": "continue", "success": true}));
    assert_eq!(t.state, Some("running"));
}

#[test]
fn the_snapshot_keeps_threads_output_and_where_it_stopped() {
    let mut r = Relay::new();
    r.from_adapter(json!({"type": "event", "event": "thread", "body": {"reason": "started", "threadId": 7}}));
    r.from_adapter(json!({"type": "event", "event": "thread", "body": {"reason": "started", "threadId": 8}}));
    r.from_adapter(json!({"type": "event", "event": "thread", "body": {"reason": "exited", "threadId": 7}}));
    r.from_adapter(json!({"type": "event", "event": "output", "body": {"category": "stdout", "output": "hi\n"}}));
    r.from_adapter(json!({"type": "event", "event": "output", "body": {"category": "telemetry", "output": "x"}}));
    r.from_adapter(json!({"type": "event", "event": "stopped", "body": {"reason": "pause", "threadId": 8}}));
    let s = r.snapshot("3", &launch());
    assert_eq!(s["threads"], json!([{"reason": "started", "threadId": 8}]));
    assert_eq!(s["output"].as_array().map(Vec::len), Some(1));
    assert_eq!(s["stopped"]["threadId"], 8);
    assert_eq!(s["state"], "stopped");
    assert_eq!(s["name"], "App");
}

#[test]
fn the_kept_output_is_cut_to_its_size() {
    let mut r = Relay::new();
    let line = "x".repeat(1024);
    for _ in 0..400 {
        r.from_adapter(json!({"type": "event", "event": "output", "body": {"output": line}}));
    }
    assert!(r.output_bytes <= OUTPUT_KEPT);
    assert!(r.output.len() < 400 && r.output.len() > 200);
}

#[test]
fn the_sources_named_are_kept_by_their_whole_path() {
    let mut r = Relay::new();
    r.from_window(Some("a"), request(1, "stackTrace"), &launch()).unwrap();
    r.from_adapter(json!({"type": "response", "request_seq": 1, "command": "stackTrace", "success": true,
        "body": {"stackFrames": [{"id": 1, "line": 3, "source": {"path": "/usr/include/stdio.h"}},
                                 {"id": 2, "line": 1, "source": {"path": "relative.c"}}]}}));
    r.from_adapter(json!({"type": "event", "event": "loadedSource", "body": {"source": {"path": "/lib/x.c",
        "sources": [{"path": "/lib/y.c"}]}}}));
    assert!(r.named(Path::new("/usr/include/stdio.h")));
    assert!(r.named(Path::new("/lib/y.c")));
    assert!(!r.named(Path::new("relative.c")));
    assert!(!r.named(Path::new("/etc/hostname")));
}

#[test]
fn run_in_terminal_is_the_session_s_and_other_requests_are_refused() {
    let mut r = Relay::new();
    let t = r.from_adapter(json!({"seq": 4, "type": "request", "command": "runInTerminal",
        "arguments": {"args": ["/bin/app"], "cwd": "/w"}}));
    assert_eq!(t.run.as_ref().map(|r| r.0), Some(4));
    assert!(t.out.is_empty());
    let t = r.from_adapter(json!({"seq": 5, "type": "request", "command": "startDebugging", "arguments": {}}));
    assert_eq!(t.reply.as_ref().map(|r| r["success"].clone()), Some(json!(false)));
    assert_eq!(t.reply.as_ref().map(|r| r["request_seq"].clone()), Some(json!(5)));
}

#[test]
fn an_end_fails_what_waits_and_says_what_the_adapter_did_not() {
    let mut r = Relay::new();
    r.from_window(Some("a"), request(3, "evaluate"), &launch()).unwrap();
    let t = r.end(None, Some(1), &["Segmentation fault".to_string()]);
    let (client, failed) = &t.out[0];
    assert_eq!(client.as_deref(), Some("a"));
    assert_eq!((failed["request_seq"].clone(), failed["success"].clone()), (json!(3), json!(false)));
    let events: Vec<&str> = t.out.iter().filter_map(|(_, m)| m["event"].as_str()).collect();
    assert_eq!(events, ["exited", "terminated"]);
    assert_eq!(t.state, Some("ended"));
    let error = r.snapshot("1", &launch())["error"].as_str().unwrap_or("").to_string();
    assert!(error.contains("exit code 1") && error.contains("Segmentation fault"), "{error}");
    // Nothing more is passed on, and a request after the end is answered at once.
    assert!(r.end(None, None, &[]).out.is_empty());
    let answer = r.from_window(Some("a"), request(4, "threads"), &launch()).unwrap_err().unwrap();
    assert_eq!(answer["message"], "The debug session has ended.");
}

#[test]
fn a_session_that_ended_well_has_no_error() {
    let mut r = Relay::new();
    r.from_adapter(json!({"type": "event", "event": "exited", "body": {"exitCode": 0}}));
    let t = r.from_adapter(json!({"type": "event", "event": "terminated", "body": {}}));
    assert_eq!(t.state, Some("ended"));
    let t = r.end(None, Some(0), &[]);
    assert!(t.out.is_empty());
    assert_eq!(t.state, None);
    assert_eq!(r.snapshot("1", &launch())["exit_code"], 0);
}

#[test]
fn a_progress_of_a_request_goes_to_its_window_with_its_number() {
    let mut r = Relay::new();
    r.from_window(Some("a"), request(10, "evaluate"), &launch()).unwrap();
    let t = r.from_adapter(json!({"type": "event", "event": "progressStart",
        "body": {"progressId": "p", "title": "Evaluating", "requestId": 1}}));
    assert_eq!(t.out[0].0.as_deref(), Some("a"));
    assert_eq!(t.out[0].1["body"]["requestId"], 10);
}

#[test]
#[cfg(unix)]
fn run_in_terminal_s_environment_goes_through_env() {
    let args = json!({"args": ["/bin/app", "-v"], "env": {"A": "1", "B": null, "ARENA_API_KEY": "fake"}});
    let (p, args) = terminal_command(&args).unwrap();
    assert_eq!(p, PathBuf::from("env"));
    assert_eq!(args, ["-u", "B", "A=1", "/bin/app", "-v"]);
    let (p, args) = terminal_command(&json!({"args": ["/bin/app"]})).unwrap();
    assert_eq!((p, args), (PathBuf::from("/bin/app"), Vec::<String>::new()));
    assert!(terminal_command(&json!({"args": []})).is_err());
}

/// What the session writes to a fake adapter.
struct Pipe(Arc<Mutex<Vec<u8>>>);

impl Write for Pipe {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// What a fake adapter says, as it is given.
struct Feed(mpsc::Receiver<Vec<u8>>, Vec<u8>);

impl Read for Feed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.1.is_empty() {
            match self.0.recv() {
                Ok(b) => self.1 = b,
                Err(_) => return Ok(0),
            }
        }
        let n = buf.len().min(self.1.len());
        buf[..n].copy_from_slice(&self.1[..n]);
        self.1.drain(..n);
        Ok(n)
    }
}

fn framed(v: Value) -> Vec<u8> {
    let mut out = Vec::new();
    crate::ide_lsp::write_frame(&mut out, &v.to_string()).unwrap();
    out
}

#[test]
fn a_session_relays_both_ways_and_ends_with_its_adapter() {
    let d = tempfile::tempdir().unwrap();
    let ws = Arc::new(ca_workspace::Workspace::open(d.path(), &[]).unwrap());
    let (out, mut rx) = broadcast::channel::<String>(64);
    let side = Arc::new(Side::new(ws, Arc::default(), out.clone(), None, &std::env::temp_dir()));
    let written = Arc::new(Mutex::new(Vec::new()));
    let (feed, said) = mpsc::channel::<Vec<u8>>();
    let conn = Conn { reader: Box::new(Feed(said, Vec::new())), writer: Box::new(Pipe(written.clone())), child: None, stderr: None };
    let sessions = Sessions::default();
    let s = sessions.begin(launch(), conn, side, out).unwrap();
    s.from_window(Some("w"), request(1, "initialize"));
    feed.send(framed(json!({"seq": 1, "type": "event", "event": "initialized"}))).unwrap();
    feed.send(framed(json!({"seq": 2, "type": "response", "request_seq": 1, "command": "initialize", "success": true, "body": {}})))
        .unwrap();
    let mut got = Vec::new();
    while got.len() < 2 {
        got.push(serde_json::from_str::<Value>(&rx.blocking_recv().unwrap()).unwrap());
    }
    assert_eq!(got[0]["msg"]["event"], "initialized");
    assert_eq!((got[1]["client"].clone(), got[1]["msg"]["request_seq"].clone()), (json!("w"), json!(1)));
    drop(feed);
    s.wait(Duration::from_secs(5), |r| r.over);
    assert!(s.over());
    assert_eq!(sessions.running(), 0);
    let text = String::from_utf8(written.lock().unwrap().clone()).unwrap();
    assert!(text.starts_with("Content-Length: ") && text.contains("\"adapterID\":\"cppdbg\""), "{text}");
}
