//! A driver whose link to its window drops: its session goes on, and the window's next link takes it up where it is
//! (`remote.keepAfterDrop`; the lines are in `src/remote_hold.rs`). The link here is the fake ssh's input and output
//! with a `cat` behind each output: one that ends is a link that dropped, one that is stopped is a link that fell
//! silent, which the host does not hear of.

use std::path::PathBuf;
use std::time::Instant;

use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;

use super::*;

/// A home, a folder, a model that runs what it is told to, and the drivers that are to be gone with them.
struct Place {
    home: tempfile::TempDir,
    folder: tempfile::TempDir,
    gw: MockServer,
    vars: Vec<(&'static str, String)>,
}

impl Drop for Place {
    fn drop(&mut self) {
        for pid in self.drivers() {
            let _ = kill(Pid::from_raw(pid), Signal::SIGKILL);
        }
    }
}

/// The model runs the command of a message `run: COMMAND`, and says "Done." to its result and to any other message.
struct Runs;

impl wiremock::Respond for Runs {
    fn respond(&self, req: &wiremock::Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
        let messages = body["messages"].as_array().cloned().unwrap_or_default();
        // The person's last words, not the notes that are the user's too.
        let said = messages.iter().rev().take_while(|m| m["role"] != "tool" && m["role"] != "assistant");
        let command = said.filter(|m| m["role"] == "user").find_map(|m| {
            let text = m["content"].as_str().map(str::to_string).or_else(|| {
                m["content"]
                    .as_array()?
                    .iter()
                    .find_map(|p| p["text"].as_str().filter(|t| t.contains("run: ")))
                    .map(str::to_string)
            })?;
            Some(text.split_once("run: ")?.1.lines().next()?.to_string())
        });
        let event = match command {
            None => json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}]}),
            Some(c) => {
                let id = format!("c{}", messages.len());
                let call = json!([{"index": 0, "id": id, "function": {"name": "run_shell",
                    "arguments": json!({"command": c}).to_string()}}]);
                json!({"choices": [{"delta": {"tool_calls": call}, "finish_reason": "tool_calls"}]})
            }
        };
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"))
    }
}

/// Counts its run in `count`, says it began (`began`), and ends once `go` is there: nothing here hurries it.
const COUNTED: &str = "run: echo run >> count; touch began; while [ ! -e go ]; do sleep 0.05; done; echo went";

fn waited(done: impl Fn() -> bool, what: &str) {
    let end = Instant::now() + Duration::from_secs(120);
    while !done() {
        assert!(Instant::now() < end, "never: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

impl Place {
    async fn new() -> Place {
        let (home, folder) = home_and_folder();
        let gw = MockServer::start().await;
        Mock::given(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "qwen"}]})))
            .mount(&gw)
            .await;
        Mock::given(path("/v1/chat/completions")).respond_with(Runs).mount(&gw).await;
        let p = Place { home, folder, gw, vars: Vec::new() };
        p.settings(json!({}));
        // A held session is looked at far less often than a test lasts: it ends only where a test says when.
        p.with("CODE_ARENA_HOLD_LOOK_MS", "600000")
    }

    fn with(mut self, name: &'static str, value: &str) -> Place {
        self.vars.retain(|(n, _)| *n != name);
        self.vars.push((name, value.to_string()));
        self
    }

    fn settings(&self, more: Value) {
        let mut v = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
                           "tools.sandbox": "off"});
        for (k, x) in more.as_object().into_iter().flatten() {
            v[k] = x.clone();
        }
        std::fs::write(self.home.path().join("config/settings.json"), v.to_string()).expect("settings");
    }

    fn root(&self) -> PathBuf {
        std::fs::canonicalize(self.folder.path()).expect("real")
    }

    fn there(&self, name: &str) -> bool {
        self.root().join(name).exists()
    }

    /// How often the command was run.
    fn count(&self) -> usize {
        std::fs::read_to_string(self.root().join("count")).unwrap_or_default().lines().count()
    }

    fn go(&self) {
        std::fs::write(self.root().join("go"), "").expect("go");
    }

    /// The files of `drivers/` that end as `what`, by the process in their names.
    fn of(&self, what: &str) -> Vec<i32> {
        let dir = std::fs::read_dir(self.home.path().join("data/drivers")).into_iter().flatten().flatten();
        dir.filter_map(|e| e.file_name().to_str()?.strip_suffix(what)?.strip_suffix('.')?.parse().ok()).collect()
    }

    fn drivers(&self) -> Vec<i32> {
        self.of("sock")
    }

    /// The process that runs the session, the only one.
    fn driver(&self) -> i32 {
        let all = self.drivers();
        assert_eq!(all.len(), 1, "one driver: {all:?}");
        all[0]
    }

    /// The driver heard that its link is gone, and goes on.
    fn held(&self) {
        waited(|| !self.of("held").is_empty(), "the driver is without a link");
    }

    /// Nothing is left of the drivers but the locks' files.
    fn none_left(&self) {
        waited(|| self.drivers().is_empty(), "the driver ended");
        assert_eq!((self.of("held"), self.of("log")), (vec![], vec![]));
    }

    fn connect(&self, more: &[&str], attach: Option<Value>) -> Link {
        let mut l = Link::start(self, more);
        let theirs = l.next();
        assert_eq!(theirs["type"], "remote_hello", "{theirs}");
        let mut ours = hello(env!("CARGO_PKG_VERSION"));
        ours["holds"] = json!(true);
        if let Some(a) = attach {
            ours["attach"] = a;
        }
        l.say(ours);
        l
    }

    /// The window's first link: its session's id, and the key that takes it up.
    fn first(&self, mode: &str) -> (Link, String, String) {
        let mut l = self.connect(&["--mode", mode], None);
        let said = l.until("remote_session");
        assert_eq!((&said["attached"], &said["keeps_min"]), (&json!(false), &json!(60)), "{said}");
        let key = said["key"].as_str().expect("a key").to_string();
        assert!(key.len() >= 32, "{key}");
        l.say(json!({"type": "hello"}));
        let session = l.until("state")["session"].as_str().expect("a session").to_string();
        (l, session, key)
    }

    /// The window's next link, and what the host says of the session.
    fn again(&self, session: &str, attach: Value) -> (Link, Value) {
        let l = self.connect(&["--resume", session], Some(attach));
        let said = l.until("remote_session");
        (l, said)
    }

    /// The same, with the session as it is now.
    fn taken_up(&self, session: &str, key: &str) -> (Link, Value, Value) {
        let (mut l, said) = self.again(session, json!({"key": key}));
        assert_eq!(said["attached"], true, "{said}");
        assert_eq!(said["key"], key);
        l.say(json!({"type": "state"}));
        let state = l.until("state");
        assert_eq!(state["session"], session);
        (l, said, state)
    }

    /// How often the model was asked for the session's answer.
    async fn asked(&self) -> usize {
        let all = self.gw.received_requests().await.unwrap_or_default();
        let runs = |r: &&wiremock::Request| String::from_utf8_lossy(&r.body).contains("run: echo run");
        all.iter().filter(|r| r.url.path().ends_with("/chat/completions")).filter(runs).count()
    }

    /// Every call the model was told of has one result.
    async fn one_result_each(&self) {
        let all = self.gw.received_requests().await.unwrap_or_default();
        let last = all.iter().rfind(|r| r.url.path().ends_with("/chat/completions")).expect("asked");
        let body: Value = serde_json::from_slice(&last.body).expect("json");
        let messages = body["messages"].as_array().expect("messages");
        let calls: Vec<&str> = messages
            .iter()
            .flat_map(|m| m["tool_calls"].as_array().into_iter().flatten())
            .filter_map(|c| c["id"].as_str())
            .collect();
        assert!(!calls.is_empty(), "{body}");
        for c in calls {
            assert_eq!(messages.iter().filter(|m| m["tool_call_id"] == c).count(), 1, "the results of {c}");
        }
    }
}

/// A link: ssh, and a `cat` behind each of its outputs.
struct Link {
    child: Kill,
    stdin: Option<ChildStdin>,
    cats: Vec<Kill>,
    lines: mpsc::Receiver<String>,
}

impl Link {
    fn start(p: &Place, more: &[&str]) -> Link {
        let mut child = ssh(p.home.path(), p.folder.path(), &p.gw.uri(), more, &p.vars).spawn().expect("ssh");
        let cat = |from: Stdio, to: Stdio| Command::new("cat").stdin(from).stdout(to).spawn().expect("cat");
        let mut out = cat(child.stdout.take().expect("stdout").into(), Stdio::piped());
        let err = cat(child.stderr.take().expect("stderr").into(), Stdio::null());
        let (tx, lines) = mpsc::channel();
        let from = out.stdout.take().expect("cat");
        std::thread::spawn(move || {
            for l in BufReader::new(from).lines().map_while(Result::ok) {
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
        let stdin = child.stdin.take();
        Link { child: Kill(child), stdin, cats: vec![Kill(out), Kill(err)], lines }
    }

    fn write(&mut self, text: &str) {
        let w = self.stdin.as_mut().expect("open");
        w.write_all(text.as_bytes()).and_then(|()| w.flush()).expect("write");
    }

    fn say(&mut self, v: Value) {
        self.write(&format!("{v}\n"));
    }

    fn next(&self) -> Value {
        let l = self.lines.recv_timeout(Duration::from_secs(120)).expect("the host says something");
        serde_json::from_str(&l).unwrap_or_else(|_| panic!("not a message: {l:?}"))
    }

    fn until(&self, kind: &str) -> Value {
        loop {
            let v = self.next();
            if v["type"] == kind {
                return v;
            }
        }
    }

    /// All that is said until `kind`, with it.
    fn all_until(&self, kind: &str) -> Vec<Value> {
        let mut all = Vec::new();
        loop {
            all.push(self.next());
            if all.last().is_some_and(|v| v["type"] == kind) {
                return all;
            }
        }
    }

    /// The link drops: nothing more comes, and nobody reads.
    fn cut(&mut self) {
        self.stdin = None;
        for c in &mut self.cats {
            let _ = c.0.kill();
            let _ = c.0.wait();
        }
    }

    /// The link falls silent: open still at the host's end, and read by nobody.
    fn silent(&self) {
        for c in &self.cats {
            kill(Pid::from_raw(c.0.id().cast_signed()), Signal::SIGSTOP).expect("stopped");
        }
    }

    fn quit(&mut self) {
        self.say(json!({"type": "quit"}));
        self.until("bye");
    }

    /// ssh ended by itself.
    fn ended(&mut self) {
        let end = Instant::now() + Duration::from_secs(120);
        while self.child.0.try_wait().expect("waited").is_none() {
            assert!(Instant::now() < end, "the link's process runs still");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn of<'a>(all: &'a [Value], kind: &'a str) -> impl Iterator<Item = &'a Value> {
    all.iter().filter(move |v| v["type"] == kind)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_cut_in_a_running_command_leaves_it_running_and_the_next_one_sees_its_one_end() {
    let p = Place::new().await;
    let (mut l, session, key) = p.first("yolo");
    l.say(json!({"type": "send", "text": COUNTED, "key": "w-1"}));
    let at = l.until("turn_start")["at"].clone();
    waited(|| p.there("began"), "the command runs");
    let driver = p.driver();
    l.cut();
    p.held();
    let (mut l, said, state) = p.taken_up(&session, &key);
    assert_eq!(said["took"], json!(["w-1"]));
    assert_eq!((&state["running"], &state["turn_started_at"]), (&json!(true), &at), "the turn that ran runs");
    assert_eq!(p.of("held"), Vec::<i32>::new(), "it has a link");
    p.go();
    let ended = l.all_until("turn_end");
    assert!(of(&ended, "remote_refused").next().is_none());
    // Nothing but what was asked for comes after: the turn ended once.
    l.say(json!({"type": "state"}));
    let rest = l.all_until("state");
    assert_eq!(of(&rest, "turn_end").count(), 0);
    assert_eq!(rest.last().expect("state")["running"], false);
    assert_eq!((p.driver(), p.count()), (driver, 1), "the same process, and the command ran once");
    p.one_result_each().await;
    l.quit();
    p.none_left();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_that_ended_while_no_link_was_there_is_in_the_thread_of_the_next() {
    let p = Place::new().await;
    let (mut l, session, key) = p.first("yolo");
    l.say(json!({"type": "send", "text": COUNTED, "key": "w-1"}));
    waited(|| p.there("began"), "the command runs");
    l.cut();
    p.held();
    p.go();
    // The model was given the command's result with no link there.
    while p.asked().await < 2 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (mut l, _, _) = p.taken_up(&session, &key);
    // Its answer may take a moment more.
    let state = loop {
        l.say(json!({"type": "state"}));
        let s = l.until("state");
        if s["running"] == false {
            break s;
        }
    };
    assert!(state["messages"].to_string().contains("Done."), "{state}");
    assert_eq!(p.count(), 1);
    p.one_result_each().await;
    l.quit();
    p.none_left();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_that_fell_silent_gives_way_to_the_next_and_its_late_end_changes_nothing() {
    let p = Place::new().await;
    let (mut first, session, key) = p.first("yolo");
    first.say(json!({"type": "send", "text": COUNTED, "key": "w-1"}));
    waited(|| p.there("began"), "the command runs");
    let driver = p.driver();
    // Twice: the first link is the driver's own input and output, the second a relay's.
    first.silent();
    let (mut second, ..) = p.taken_up(&session, &key);
    second.silent();
    let (mut third, _, state) = p.taken_up(&session, &key);
    assert_eq!(state["running"], true);
    second.cut();
    second.ended();
    first.cut();
    p.go();
    let ended = third.all_until("turn_end");
    assert_eq!(of(&ended, "turn_end").count(), 1);
    // Its session is the third's still, and is worked with.
    for key in ["w-2", "w-3"] {
        third.say(json!({"type": "send", "text": "hello", "key": key}));
        third.until("turn_end");
    }
    assert_eq!((p.of("held"), p.driver(), p.count()), (vec![], driver, 1));
    third.quit();
    p.none_left();
}

#[tokio::test(flavor = "multi_thread")]
async fn what_an_earlier_link_still_delivers_once_another_took_its_place_is_not_read() {
    let p = Place::new().await;
    let (mut first, session, key) = p.first("yolo");
    // The rest of the line was on its way when the link fell silent.
    let late = json!({"type": "send", "text": "run: echo late >> count", "key": "w-late"}).to_string();
    let (begun, rest) = late.split_at(late.len() / 2);
    first.write(begun);
    first.silent();
    let (mut second, said, _) = p.taken_up(&session, &key);
    assert_eq!(said["took"], json!([]), "the window has it back in its box");
    first.write(&format!("{rest}\n"));
    first.say(json!({"type": "quit"}));
    first.cut();
    for text in ["hello", "run: echo own >> count", "hello again"] {
        second.say(json!({"type": "send", "text": text}));
        second.until("turn_end");
    }
    second.say(json!({"type": "state"}));
    let state = second.until("state");
    assert!(!state["messages"].to_string().contains("late"), "{state}");
    assert_eq!(p.count(), 1);
    second.quit();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_waits_through_a_drop_and_the_answer_runs_the_command_once() {
    let p = Place::new().await;
    let (mut l, session, key) = p.first("ask");
    l.say(json!({"type": "send", "text": "run: echo run >> count", "key": "w-1"}));
    let asked = l.until("ask");
    l.cut();
    p.held();
    let (mut l, said) = p.again(&session, json!({"key": key}));
    assert_eq!(said["attached"], true, "{said}");
    l.say(json!({"type": "state"}));
    let again = l.until("ask");
    assert_eq!((&again["id"], &again["subject"]), (&asked["id"], &asked["subject"]));
    assert_eq!(p.count(), 0, "nothing ran without the person's yes");
    l.say(json!({"type": "answer", "id": asked["id"], "answer": "yes"}));
    l.until("turn_end");
    assert_eq!(p.count(), 1);
    p.one_result_each().await;
    l.quit();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_nobody_sees_for_a_dropped_link_is_pushed_as_to_a_person_who_is_away() {
    let p = Place::new().await;
    let push = MockServer::start().await;
    Mock::given(path("/topic")).respond_with(ResponseTemplate::new(200)).mount(&push).await;
    p.settings(json!({"notify.afterSeconds": 0,
        "notify.push": {"url": format!("{}/topic", push.uri()), "privateHost": "127.0.0.1"}}));
    let (mut l, ..) = p.first("ask");
    // They were at the window as it was last heard of.
    l.say(json!({"type": "in_front", "front": true}));
    l.say(json!({"type": "send", "text": "run: echo run >> count"}));
    l.until("ask");
    assert!(push.received_requests().await.unwrap_or_default().is_empty());
    l.cut();
    let end = Instant::now() + Duration::from_secs(120);
    while push.received_requests().await.unwrap_or_default().is_empty() {
        assert!(Instant::now() < end, "nobody was told");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(p.of("held").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_is_named_as_read_if_it_was_and_only_then() {
    let p = Place::new().await;
    let (mut l, session, key) = p.first("yolo");
    l.say(json!({"type": "send", "text": COUNTED, "key": "w-1"}));
    waited(|| p.there("began"), "the command runs");
    // One waits behind the turn, and the last never arrived whole.
    l.say(json!({"type": "send", "text": "and then this", "key": "w-2"}));
    l.until("queued");
    l.write("{\"type\":\"send\",\"key\":\"w-3\",\"text\":\"cut o");
    l.cut();
    p.held();
    let (mut l, said, _) = p.taken_up(&session, &key);
    assert_eq!(said["took"], json!(["w-1", "w-2"]));
    p.go();
    // Both are answered, in one turn or two.
    let state = loop {
        l.until("turn_end");
        l.say(json!({"type": "state"}));
        let s = l.until("state");
        if s["running"] == false && s["messages"].to_string().contains("and then this") {
            break s;
        }
    };
    assert!(!state["messages"].to_string().contains("cut o"), "{state}");
    assert_eq!(p.count(), 1);
    l.quit();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_keeps_its_shell_and_its_text_through_a_drop() {
    let p = Place::new().await;
    let (mut l, session, key) = p.first("ask");
    l.say(json!({"type": "term_open", "id": 1, "cols": 80, "rows": 24}));
    l.say(json!({"type": "term_in", "id": 1, "data": "echo said-$((40+2)); echo $$ > one\n"}));
    let of = |name: &str| std::fs::read_to_string(p.root().join(name)).unwrap_or_default().trim().to_string();
    waited(|| !of("one").is_empty(), "the shell's number");
    l.cut();
    p.held();
    let (mut l, ..) = p.taken_up(&session, &key);
    l.say(json!({"type": "terms"}));
    let listed = l.until("terms");
    assert_eq!(listed["terms"][0]["id"], 1, "{listed}");
    assert!(listed["terms"][0]["screen"].as_str().is_some_and(|s| s.contains("said-42")), "{listed}");
    l.say(json!({"type": "term_in", "id": 1, "data": "echo $$ > two\n"}));
    waited(|| !of("two").is_empty(), "the shell reads");
    assert_eq!(of("one"), of("two"));
    l.quit();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_window_without_the_key_does_not_attach_and_takes_the_session_over() {
    let p = Place::new().await;
    let (mut first, session, key) = p.first("yolo");
    first.say(json!({"type": "send", "text": COUNTED, "key": "w-1"}));
    waited(|| p.there("began"), "the command runs");
    let driver = p.driver();
    let wrong: String = key.chars().rev().collect();
    let (mut second, said) = p.again(&session, json!({"key": wrong, "stop": 1}));
    assert_eq!((&said["attached"], &said["took"]), (&json!(false), &json!([])), "{said}");
    assert!(said["ended"].is_null(), "nothing is told of a session whose key was not shown: {said}");
    assert_ne!(said["key"], key.as_str());
    // The first is told with the words of today.
    assert_eq!(first.until("remote_refused")["error"], TAKEN_UP);
    first.until("bye");
    assert_ne!(p.driver(), driver);
    // The first window's key is of no use any more.
    let file = |what: &str| p.home.path().join(format!("data/drivers/{session}.{what}"));
    assert!(!file("went").exists(), "it was there to hear it");
    second.say(json!({"type": "hello"}));
    assert_eq!(second.until("state")["running"], false, "its turn ended with it");
    second.quit();
    assert_eq!(p.count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_nobody_asked_for_leaves_the_session_to_the_window_that_took_it_meanwhile() {
    let p = Place::new().await;
    let (mut a, session, key) = p.first("yolo");
    a.cut();
    p.held();
    // The person goes on in another window.
    let mut b = p.connect(&["--mode", "yolo", "--resume", &session], None);
    assert_eq!(b.until("remote_session")["attached"], false);
    b.say(json!({"type": "hello"}));
    b.until("state");
    b.say(json!({"type": "send", "text": COUNTED, "key": "x-1"}));
    waited(|| p.there("began"), "the command runs");
    let driver = p.driver();
    let again = |by_itself: bool| {
        let mut l = Link::start(&p, &["--resume", &session]);
        l.until("remote_hello");
        let mut ours = hello(env!("CARGO_PKG_VERSION"));
        (ours["holds"], ours["attach"]) = (json!(true), json!({"key": key}));
        if by_itself {
            ours["by_itself"] = json!(true);
        }
        l.say(ours);
        l
    };
    let mut refused = again(true);
    assert_eq!(refused.until("remote_refused")["error"], TAKEN_UP);
    refused.ended();
    assert_eq!(p.driver(), driver);
    p.go();
    let ended = b.all_until("turn_end");
    assert!(of(&ended, "remote_refused").next().is_none(), "nobody disturbed it: {ended:?}");
    assert_eq!(p.count(), 1);
    // Asked for by the person, it is taken back; and it hears how its own came to its end.
    let mut a = again(false);
    let said = a.until("remote_session");
    assert_eq!((&said["attached"], &said["ended"]), (&json!(false), &json!("taken")), "{said}");
    assert_eq!(b.until("remote_refused")["error"], TAKEN_UP);
    a.quit();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_without_a_link_for_its_limit_ends_and_says_so_to_its_window() {
    let p = Place::new().await.with("CODE_ARENA_HOLD_LIMIT_MS", "1000");
    let mut l = p.connect(&["--mode", "yolo"], None);
    let said = l.until("remote_session");
    let key = said["key"].as_str().expect("key").to_string();
    l.say(json!({"type": "hello"}));
    let session = l.until("state")["session"].as_str().expect("session").to_string();
    // It never ends by itself: `go` never comes.
    l.say(json!({"type": "send", "text": COUNTED, "key": "w-1"}));
    waited(|| p.there("began"), "the command runs");
    l.cut();
    p.none_left();
    let (mut l, said) = p.again(&session, json!({"key": key}));
    assert_eq!((&said["attached"], &said["ended"]), (&json!(false), &json!("limit")), "{said}");
    assert_eq!(said["took"], json!(["w-1"]), "its message is not to come back into the box");
    assert!(said["from"].as_u64().zip(said["to"].as_u64()).is_some_and(|(a, b)| b >= a + 1000), "{said}");
    // The turn was cut off: Continue is offered, and nothing goes on by itself.
    l.say(json!({"type": "hello"}));
    assert_eq!(l.until("state")["running"], false);
    assert_eq!(l.until("tasks")["interrupted"], true);
    assert_eq!(p.count(), 1);
    l.quit();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_with_nothing_left_to_do_ends_by_itself_and_leaves_word_of_what_it_read() {
    let p = Place::new().await.with("CODE_ARENA_HOLD_LOOK_MS", "100");
    let (mut l, session, key) = p.first("yolo");
    l.say(json!({"type": "send", "text": COUNTED, "key": "w-1"}));
    waited(|| p.there("began"), "the command runs");
    l.cut();
    p.held();
    p.go();
    p.none_left();
    let (mut l, said) = p.again(&session, json!({"key": key}));
    assert_eq!((&said["attached"], &said["ended"]), (&json!(false), &json!("done")), "{said}");
    assert_eq!(said["took"], json!(["w-1"]));
    l.say(json!({"type": "hello"}));
    assert!(l.until("state")["messages"].to_string().contains("Done."));
    l.quit();
}

#[tokio::test(flavor = "multi_thread")]
async fn quit_ends_a_session_that_could_go_on_and_no_setting_makes_a_drop_end_it() {
    let p = Place::new().await;
    let (mut l, ..) = p.first("yolo");
    l.quit();
    l.ended();
    p.none_left();
    // 0: as it was before, whatever the window can do.
    p.settings(json!({"remote.keepAfterDrop": 0}));
    let mut l = Link::start(&p, &["--mode", "yolo"]);
    let theirs = l.next();
    assert!(theirs["holds"].is_null(), "{theirs}");
    let mut ours = hello(env!("CARGO_PKG_VERSION"));
    ours["holds"] = json!(true);
    l.say(ours);
    l.say(json!({"type": "hello"}));
    let before = l.all_until("state");
    assert_eq!(of(&before, "remote_session").count(), 0);
    l.say(json!({"type": "send", "text": COUNTED, "key": "w-1"}));
    waited(|| p.there("began"), "the command runs");
    l.cut();
    l.ended();
    assert_eq!(p.drivers(), Vec::<i32>::new());
    // And with the setting, for a window that cannot take its session up again.
    p.settings(json!({}));
    let mut l = Link::start(&p, &["--mode", "yolo"]);
    assert_eq!(l.next()["holds"], true);
    l.say(hello(env!("CARGO_PKG_VERSION")));
    l.say(json!({"type": "hello"}));
    let before = l.all_until("state");
    assert_eq!(of(&before, "remote_session").count(), 0);
    l.cut();
    l.ended();
    assert_eq!(p.drivers(), Vec::<i32>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_held_session_still_says_it_is_there_once_it_has_a_link() {
    let p = Place::new().await;
    let (mut l, session, key) = p.first("ask");
    l.cut();
    p.held();
    // Longer than a window waits for a word of its host's (15 s).
    std::thread::sleep(Duration::from_secs(16));
    let (mut l, _, state) = p.taken_up(&session, &key);
    assert_eq!(state["running"], false);
    l.until("alive");
    l.until("alive");
    l.quit();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_brought_with_the_link_ends_the_turn_it_was_for_and_never_a_later_one() {
    let p = Place::new().await;
    let (mut l, session, key) = p.first("yolo");
    l.say(json!({"type": "send", "text": COUNTED, "key": "w-1"}));
    let at = l.until("turn_start")["at"].as_u64().expect("at");
    waited(|| p.there("began"), "the command runs");
    l.cut();
    p.held();
    // One for another turn: this one goes on.
    let (mut l, said) = p.again(&session, json!({"key": key, "stop": at - 1}));
    assert_eq!(said["attached"], true, "{said}");
    l.say(json!({"type": "state"}));
    assert_eq!(l.until("state")["running"], true);
    l.cut();
    p.held();
    // Its own: it ends, though its command never would.
    let (mut l, said) = p.again(&session, json!({"key": key, "stop": at}));
    assert_eq!(said["attached"], true, "{said}");
    l.say(json!({"type": "state"}));
    loop {
        let state = l.until("state");
        if state["running"] == false {
            break;
        }
        l.say(json!({"type": "state"}));
    }
    assert!(!p.there("go"));
    assert_eq!(p.count(), 1);
    l.quit();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_brought_once_the_window_has_gone_ends_the_session_and_begins_none() {
    let p = Place::new().await;
    let (mut l, session, key) = p.first("yolo");
    l.say(json!({"type": "send", "text": COUNTED, "key": "w-1"}));
    let at = l.until("turn_start")["at"].as_u64().expect("at");
    waited(|| p.there("began"), "the command runs");
    l.cut();
    p.held();
    // With another key it changes nothing, and says so.
    let (mut no, said) = p.again(&session, json!({"key": "0".repeat(64), "stop": at, "end": true, "only": true}));
    assert_eq!((&said["attached"], &said["stopped"]), (&json!(false), &json!(false)), "{said}");
    no.ended();
    assert_eq!(p.of("held").len(), 1, "it goes on");
    let (mut yes, said) = p.again(&session, json!({"key": key, "stop": at, "end": true, "only": true}));
    assert_eq!((&said["attached"], &said["stopped"]), (&json!(false), &json!(true)), "{said}");
    yes.ended();
    p.none_left();
    // Nothing is left: said so, and no session is begun for it.
    let (mut late, said) = p.again(&session, json!({"key": key, "end": true, "only": true}));
    assert_eq!(said["stopped"], false, "{said}");
    late.ended();
    assert_eq!((p.drivers(), p.count()), (vec![], 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hangup_is_a_dropped_link_and_a_term_ends_the_session() {
    let p = Place::new().await;
    let (mut l, session, key) = p.first("yolo");
    l.say(json!({"type": "send", "text": COUNTED, "key": "w-1"}));
    waited(|| p.there("began"), "the command runs");
    let driver = Pid::from_raw(p.driver());
    // As the host's ssh server ends its session's process: the link's input is open still.
    kill(driver, Signal::SIGHUP).expect("HUP");
    p.held();
    let (mut again, ..) = p.taken_up(&session, &key);
    l.cut();
    // Once more: that login's end is no news of this link.
    kill(driver, Signal::SIGHUP).expect("HUP");
    p.go();
    again.until("turn_end");
    for key in ["w-2", "w-3"] {
        again.say(json!({"type": "send", "text": "hello", "key": key}));
        again.until("turn_end");
    }
    assert_eq!(p.of("held"), Vec::<i32>::new());
    drop(again);
    p.held();
    kill(driver, Signal::SIGTERM).expect("TERM");
    p.none_left();
    let (mut l, said) = p.again(&session, json!({"key": key}));
    assert_eq!((&said["attached"], &said["ended"]), (&json!(false), &json!("stopped")), "{said}");
    l.quit();
    assert_eq!(p.count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_session_is_listed_and_stopped_by_name_on_its_host() {
    let p = Place::new().await;
    let sessions = |more: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
        c.arg("sessions").args(more).current_dir(p.root()).env("CODE_ARENA_HOME", p.home.path()).env("NO_COLOR", "1");
        let out = c.output().expect("runs");
        let text = [out.stdout, out.stderr].concat();
        (out.status.success(), String::from_utf8_lossy(&text).into_owned())
    };
    let (mut l, session, _) = p.first("yolo");
    l.say(json!({"type": "send", "text": COUNTED, "key": "w-1"}));
    waited(|| p.there("began"), "the command runs");
    let (done, said) = sessions(&["--stop", &session]);
    assert!(!done && said.contains("Its window is connected to it"), "{said}");
    l.cut();
    p.held();
    let (done, said) = sessions(&["--limit", "5"]);
    let end_it = format!("End it: code-arena sessions --stop {session}");
    assert!(done && said.contains("goes on by itself") && said.contains(&end_it), "{said}");
    let (done, said) = sessions(&["--stop", &session]);
    assert!(done, "{said}");
    p.none_left();
    let (done, said) = sessions(&["--stop", &session]);
    assert!(!done && said.contains("does not go on by itself here"), "{said}");
    let (_, said) = sessions(&["--limit", "5"]);
    assert!(!said.contains("goes on by itself"), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_kept_by_a_window_that_has_gone_reaches_the_host_once_it_answers_with_no_window_there() {
    let p = Place::new().await;
    let (mut l, session, key) = p.first("yolo");
    l.say(json!({"type": "send", "text": COUNTED, "key": "w-1"}));
    let at = l.until("turn_start")["at"].as_u64().expect("at");
    waited(|| p.there("began"), "the command runs");
    l.cut();
    p.held();
    // The window's computer is this one too, and so is its data folder: what it kept as it closed.
    let kept = json!({"host": "dev@box", "folder": p.root(), "session": session, "key": key,
        "program": env!("CARGO_BIN_EXE_code-arena"), "version": env!("CARGO_PKG_VERSION"), "stop": at, "end": true,
        "until": i64::MAX});
    let file = p.home.path().join("data/remote-kept/x.stop");
    std::fs::create_dir_all(file.parent().expect("dir")).expect("dir");
    std::fs::write(&file, kept.to_string()).expect("kept");
    let (down, log) = (p.home.path().join("down"), p.home.path().join("ssh.log"));
    std::fs::write(&down, "").expect("down");
    // As the window started it.
    let mut c = ssh(p.home.path(), p.folder.path(), &p.gw.uri(), &[], &p.vars);
    let env: Vec<_> = c.get_envs().filter_map(|(k, v)| Some((k.to_owned(), v?.to_owned()))).collect();
    c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    c.args(["sessions", "--stop", &session]).envs(env).stdin(Stdio::null()).stdout(Stdio::piped());
    c.env("CODE_ARENA_SSH", Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/ui/fake-ssh"));
    c.env("FAKE_SSH_DOWN", &down).env("FAKE_SSH_LOG", &log);
    let brings = Kill(c.spawn().expect("runs"));
    waited(|| log.exists(), "the host was asked");
    assert_eq!(p.of("held").len(), 1, "it goes on until then");
    std::fs::remove_file(&down).expect("up");
    p.none_left();
    waited(|| !file.exists(), "it is brought once");
    drop(brings);
    assert_eq!(p.count(), 1);
    let (mut l, said) = p.again(&session, json!({"key": key}));
    assert_eq!((&said["attached"], &said["ended"]), (&json!(false), &json!("stopped")), "{said}");
    l.quit();
}

/// The question's own limit is minutes long (`ca-agent`'s `policy::outside`, whose test shortens it); here it is taken
/// back by the other thing that does so, a mode that refuses its call, which the driver read as the link dropped.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_that_ended_while_no_link_was_there_is_shown_as_not_run() {
    let p = Place::new().await;
    let (mut l, session, key) = p.first("ask");
    l.say(json!({"type": "send", "text": "run: echo run >> count", "key": "w-1"}));
    let asked = l.until("ask");
    l.silent();
    l.say(json!({"type": "mode", "mode": "plan"}));
    l.cut();
    p.held();
    // The model has been told what became of its call.
    while p.gw.received_requests().await.unwrap_or_default().iter().filter(|r| has_result(r)).count() == 0 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (mut l, said) = p.again(&session, json!({"key": key}));
    assert_eq!(said["attached"], true, "{said}");
    let state = loop {
        l.say(json!({"type": "state"}));
        let shown = l.all_until("state");
        // Shown again only with how it ended.
        for q in of(&shown, "ask") {
            let ended = of(&shown, "answered").find(|a| a["id"] == q["id"]).expect("it waits no more");
            assert!(ended["why"].is_string(), "{ended}");
        }
        if shown.last().expect("state")["running"] == false {
            break shown.last().expect("state").clone();
        }
    };
    assert_eq!(p.count(), 0, "it was not run");
    assert!(state["messages"].to_string().contains("plan"), "the thread says why: {state}");
    // A late yes is for nothing.
    l.say(json!({"type": "answer", "id": asked["id"], "answer": "yes"}));
    l.say(json!({"type": "send", "text": "hello", "key": "w-2"}));
    l.until("turn_end");
    assert_eq!(p.count(), 0);
    p.one_result_each().await;
    l.quit();
}

/// Whether the model was given a call's result with this request.
fn has_result(r: &wiremock::Request) -> bool {
    let body: Value = serde_json::from_slice(&r.body).unwrap_or_default();
    body["messages"].as_array().into_iter().flatten().any(|m| m["role"] == "tool")
}

#[tokio::test(flavor = "multi_thread")]
async fn each_link_brings_the_arena_key_its_session_uses_and_one_that_brings_none_takes_it_back() {
    let p = Place::new().await;
    let arena = |key: &str| json!({"url": "https://arena.example", "key": key, "gateway": p.gw.uri()});
    let hello_with = |l: &mut Link, attach: Value, arena: Option<Value>| {
        l.until("remote_hello");
        let mut ours = hello(env!("CARGO_PKG_VERSION"));
        ours["holds"] = json!(true);
        ours["attach"] = attach;
        if let Some(a) = arena {
            ours["arena"] = a;
        }
        l.say(ours);
        l.until("remote_session")
    };
    // The key the model was asked with, of one message more.
    let used = async |l: &mut Link, text: &str| {
        l.say(json!({"type": "send", "text": text}));
        l.until("turn_end");
        let all = p.gw.received_requests().await.unwrap_or_default();
        let last = all.iter().rfind(|r| r.url.path().ends_with("/chat/completions")).expect("asked");
        assert!(String::from_utf8_lossy(&last.body).contains(text));
        last.headers["authorization"].to_str().expect("text").to_string()
    };
    let mut l = Link::start(&p, &["--mode", "yolo"]);
    let said = hello_with(&mut l, Value::Null, Some(arena("sk-first-test-only")));
    let key = said["key"].as_str().expect("key").to_string();
    l.say(json!({"type": "hello"}));
    let session = l.until("state")["session"].as_str().expect("session").to_string();
    assert_eq!(used(&mut l, "one").await, "Bearer sk-first-test-only");
    let driver = p.driver();
    for (forwarded, uses) in [
        (Some("sk-second-test-only"), "Bearer sk-second-test-only"),
        (Some("sk-second-test-only"), "Bearer sk-second-test-only"),
        // The window's computer lends it none any more: the host's own login.
        (None, "Bearer sk-test-only"),
    ] {
        l.cut();
        p.held();
        l = Link::start(&p, &["--resume", &session]);
        let said = hello_with(&mut l, json!({"key": key}), forwarded.map(arena));
        assert_eq!(said["attached"], true, "{said}");
        assert_eq!(used(&mut l, &format!("now {uses}")).await, uses);
    }
    assert_eq!(p.driver(), driver);
    l.quit();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_taken_up_answers_at_once_and_not_with_the_next_sign_that_it_is_there() {
    let p = Place::new().await;
    let (mut l, session, key) = p.first("yolo");
    l.cut();
    p.held();
    let (mut l, _, _) = p.taken_up(&session, &key);
    let began = Instant::now();
    for _ in 0..40 {
        l.say(json!({"type": "state"}));
        l.until("state");
    }
    // `alive` is said every five seconds: two answers that waited for one take longer than this, and now and then one did.
    assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
    l.quit();
}

/// What a library, a hook or the driver itself prints once its link is gone goes to the driver's log: a write to the
/// dead pipe would end the thread that prints.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn what_the_driver_prints_without_a_link_goes_to_its_own_log_and_ends_nothing() {
    let p = Place::new().await;
    let (mut l, session, key) = p.first("yolo");
    let driver = p.driver();
    let log = p.home.path().join(format!("data/drivers/{driver}.log"));
    l.cut();
    p.held();
    for fd in [1, 2] {
        let out = format!("/proc/{driver}/fd/{fd}");
        waited(|| std::fs::read_link(&out).is_ok_and(|to| to.ends_with(log.file_name().expect("name"))), "moved");
        // Written as the driver writes: what is at its descriptor.
        let mut out = std::fs::OpenOptions::new().append(true).open(&out).expect("its output");
        for n in 0..100 {
            writeln!(out, "line {fd}.{n}").expect("there is somebody to write to");
        }
    }
    let kept = std::fs::read_to_string(&log).expect("log");
    assert_eq!(kept.lines().filter(|l| l.starts_with("line ")).count(), 200);
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&log).expect("log").permissions().mode() & 0o777, 0o600);
    let (mut l, ..) = p.taken_up(&session, &key);
    l.say(json!({"type": "send", "text": "hello", "key": "w-1"}));
    l.until("turn_end");
    assert_eq!(p.driver(), driver);
    l.quit();
    p.none_left();
}
