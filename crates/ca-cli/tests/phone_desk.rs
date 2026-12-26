//! The desk of the phone process (`phone/serve.rs`) as a phone meets it: the list, a session's thread and the search,
//! from the program itself and a store on the disk. The phones here are bare: each is a line with rights, given to the
//! program over its input without the door (no key, no TLS), which only a debug build takes (`phone/serve/bare.rs`).
//! Each line still goes through what the door sends every phone's through (`passes`), in both ways.
#![cfg(debug_assertions)]

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use ca_llm::{Message, ToolCall};
use ca_phone::wire::names::{self, Right, Way};
use ca_phone::wire::{limits, shape};
use ca_session::Store;
use serde_json::{Value, json};

/// How long an answer is waited for before the test says it never came. None waits so long on a machine that works.
const NEVER: Duration = Duration::from_secs(90);

/// A folder of Code Arena's own, with a store in it, that is told to take bare phones.
struct Home(tempfile::TempDir, std::cell::OnceCell<std::fs::File>);

impl Home {
    fn new() -> Home {
        let home = Home(tempfile::tempdir().expect("home"), Default::default());
        std::fs::create_dir_all(home.0.path().join("own/config")).expect("config");
        std::fs::create_dir_all(home.data().join("phone")).expect("data");
        std::fs::write(home.data().join("phone/bare"), "").expect("bare");
        home
    }

    fn data(&self) -> PathBuf {
        self.0.path().join("own/data")
    }

    fn store(&self) -> Store {
        Store::open(&self.data().join("sessions.db")).expect("store")
    }

    /// A folder the person trusts.
    fn trusted(&self, name: &str) -> String {
        let at = self.0.path().join(name);
        std::fs::create_dir_all(&at).expect("folder");
        let at = std::fs::canonicalize(at).expect("real").display().to_string();
        let file = self.data().join("trust.json");
        let mut kept: Value =
            std::fs::read(&file).map(|t| serde_json::from_slice(&t).expect("json")).unwrap_or_default();
        kept["folders"][&at] = json!(true);
        std::fs::write(file, kept.to_string()).expect("trust");
        at
    }

    /// Drivers of the process' own are this file's [`bare_driver`].
    fn bare_drivers(&self) {
        let me = std::env::current_exe().expect("this program").display().to_string();
        let args = ["bare_driver", "--exact", "--ignored", "--nocapture", "--test-threads=1", "--"];
        let all: Vec<String> = std::iter::once(me).chain(args.map(str::to_string)).collect();
        std::fs::write(self.data().join("phone/bare"), json!({"driver": all}).to_string()).expect("bare");
        std::fs::create_dir_all(self.drivers()).expect("drivers");
    }

    fn drivers(&self) -> PathBuf {
        self.0.path().join("own/drivers")
    }

    /// What each bare driver was begun with and told, by its process: its last line is `"end"` once its input ended.
    fn driven(&self) -> Vec<Vec<Value>> {
        let files = std::fs::read_dir(self.drivers()).into_iter().flatten().flatten().map(|e| e.path());
        let mut files: Vec<PathBuf> = files.collect();
        files.sort_by_key(|f| std::fs::metadata(f).and_then(|m| m.created().or_else(|_| m.modified())).ok());
        let lines = |f: &PathBuf| {
            let text = std::fs::read_to_string(f).unwrap_or_default();
            // The last line may be on its way.
            text.split_inclusive('\n').filter_map(|l| serde_json::from_str(l).ok()).collect()
        };
        files.iter().map(lines).collect()
    }

    /// What another program that runs says it has open. It runs for as long as this test does, however long that is: its
    /// lock is held.
    fn open_in(&self, face: &str, session: &str, state: &str) -> PathBuf {
        let dir = self.data().join("live");
        std::fs::create_dir_all(&dir).expect("live");
        self.1.get_or_init(|| {
            let lock = std::fs::File::create(dir.join("1-a.lock")).expect("lock");
            lock.try_lock().expect("held");
            lock
        });
        let now = chrono::Utc::now().timestamp_millis();
        let record = json!({"pid": 1, "face": face, "locked": true, "beat": now,
            "sessions": [{"id": session, "state": state, "since": now}]});
        // Put there whole, as the program itself does.
        let (tmp, file) = (dir.join("1-a.tmp"), dir.join("1-a.json"));
        std::fs::write(&tmp, record.to_string()).expect("record");
        std::fs::rename(&tmp, &file).expect("record");
        file
    }
}

/// The program with its bare phones.
struct Desk {
    child: Child,
    /// Closed, no phone can come any more, and the process ends.
    to: Option<ChildStdin>,
    from: Receiver<(u64, Value)>,
    /// What the bare programs that lend a session are told, and the word `gone` once one is let go.
    lender: Receiver<(u64, Value)>,
    /// What came for another line than the one listened to.
    kept: Vec<(u64, Value)>,
    /// Every line as it came.
    raw: std::sync::Arc<std::sync::Mutex<String>>,
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Desk {
    fn of(home: &Home) -> Desk {
        Desk::with(home, &[])
    }

    fn with(home: &Home, vars: &[(&str, &str)]) -> Desk {
        let mut child = Command::new(env!("CARGO_BIN_EXE_code-arena"))
            .args(["phone", "serve"])
            .current_dir(home.0.path())
            .env("CODE_ARENA_HOME", home.0.path().join("own"))
            .envs(vars.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("runs");
        let (said, from) = channel();
        let (to_lender, lender) = channel();
        let out = BufReader::new(child.stdout.take().expect("out"));
        let raw = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let kept = raw.clone();
        std::thread::spawn(move || {
            for line in out.lines() {
                let Ok(line) = line else { return };
                kept.lock().expect("raw").push_str(&line);
                let v: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}"));
                let sent = match v["lender"].as_u64() {
                    Some(n) if v["gone"] == true => to_lender.send((n, json!("gone"))).is_ok(),
                    Some(n) => to_lender.send((n, v["m"].clone())).is_ok(),
                    None => said.send((v["line"].as_u64().expect("whose"), v["m"].clone())).is_ok(),
                };
                if !sent {
                    return;
                }
            }
        });
        let to = child.stdin.take();
        Desk { child, to, from, lender, kept: Vec::new(), raw }
    }

    fn put(&mut self, v: &Value) {
        let to = self.to.as_mut().expect("open");
        writeln!(to, "{v}").and_then(|()| to.flush()).expect("the program takes it");
    }

    /// A phone's line is up, or its rights are others now.
    fn may(&mut self, line: u64, rights: &[&str]) {
        self.put(&json!({"line": line, "rights": rights}));
    }

    fn say(&mut self, line: u64, m: &Value) {
        self.put(&json!({"line": line, "m": m}));
    }

    /// The next message for `line`, which must be one of the protocol's, whole and no longer than a line may be.
    fn hear(&mut self, line: u64) -> Value {
        let until = Instant::now() + NEVER;
        let m = match self.kept.iter().position(|(l, _)| *l == line) {
            Some(at) => self.kept.remove(at).1,
            None => loop {
                let left = until.saturating_duration_since(Instant::now());
                let (l, m) = self.from.recv_timeout(left).unwrap_or_else(|e| panic!("nothing came for {line}: {e}"));
                if l == line {
                    break m;
                }
                self.kept.push((l, m));
            },
        };
        let (_, read) = shape::read(Way::ComputerToPhone, &m).unwrap_or_else(|e| panic!("{e}: {m}"));
        assert_eq!(read, m, "a field that is in no list");
        assert!(m.to_string().len() < limits::LINE_TO_PHONE, "{} bytes", m.to_string().len());
        m
    }

    /// What answers `m`, by its number; what is said by itself meanwhile is passed over.
    fn ask(&mut self, line: u64, m: Value) -> Value {
        static NUMBER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1_000);
        let n = NUMBER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut m = m;
        m["n"] = json!(n);
        self.say(line, &m);
        loop {
            let a = self.hear(line);
            if a["n"] == json!(n) {
                return a;
            }
        }
    }

    /// The next message for `line` of that name; what else comes is passed over.
    fn next(&mut self, line: u64, name: &str) -> Value {
        loop {
            let m = self.hear(line);
            if m["type"] == name {
                return m;
            }
        }
    }

    /// Whether a message of that name lies there for `line`, once everything said to it before is answered.
    fn heard(&mut self, line: u64, name: &str) -> bool {
        self.ask(line, json!({"type": "phone_thread", "session": "nobody's"}));
        self.kept.iter().any(|(l, m)| *l == line && m["type"] == name)
    }

    /// A program that has a session open says something of it.
    fn lends(&mut self, lender: u64, m: Value) {
        let (_, read) = shape::read(Way::LenderToComputer, &m).unwrap_or_else(|e| panic!("{e}: {m}"));
        assert_eq!(read, m);
        self.put(&json!({"lender": lender, "m": m}));
    }

    fn has(&mut self, lender: u64, session: &str, state: &str) {
        self.lends(
            lender,
            json!({"type": "lend_session", "session": session, "folder": "/w", "title": "t", "mode": "ask", "state": state}),
        );
    }

    /// A program tells a line that follows its session from now on how it stands, as every driver does first.
    fn begins(&mut self, lender: u64, session: &str, line: u64) {
        assert_eq!(self.told(lender), json!({"type": "lend_follow", "session": session, "to": line}));
        let state = json!({"type": "state", "mode": "ask", "running": false, "messages": []});
        self.lends(lender, json!({"type": "lend", "session": session, "m": state, "to": line}));
        self.next(line, "state");
    }

    /// What a lender is told next.
    fn told(&mut self, lender: u64) -> Value {
        let (n, m) = self.lender.recv_timeout(NEVER).unwrap_or_else(|e| panic!("{lender} was told nothing: {e}"));
        assert_eq!(n, lender, "{m}");
        if m != "gone" {
            let (_, read) = shape::read(Way::ComputerToLender, &m).unwrap_or_else(|e| panic!("{e}: {m}"));
            assert_eq!(read, m, "a field that is in no list");
        }
        m
    }

    fn raw(&self) -> String {
        self.raw.lock().expect("raw").clone()
    }
}

fn user(s: &Store, id: &str, words: &str) -> i64 {
    s.append(id, &Message::user(words), true).expect("user")
}

fn says(s: &Store, id: &str, words: &str) {
    s.append(id, &Message::assistant(words), false).expect("assistant");
}

fn ended(s: &Store, id: &str, seq: i64, how: &str) {
    let mut f = serde_json::Map::new();
    f.insert("ended".into(), json!(how));
    s.merge_details(id, seq, &f).expect("ended");
}

/// A session of one turn that ended well.
fn asked(s: &Store, folder: &str, words: &str, answer: &str) -> String {
    let id = s.create(folder, "m", "ask").expect("create");
    let q = user(s, &id, words);
    says(s, &id, answer);
    ended(s, &id, q, "ok");
    id
}

fn examples() -> Vec<Value> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/phone");
    let mut all = Vec::new();
    for f in std::fs::read_dir(dir).expect("examples") {
        let path = f.expect("file").path();
        if path.extension().is_some_and(|e| e == "jsonl") {
            let text = std::fs::read_to_string(&path).expect("read");
            let lines = text.lines().map(|l| serde_json::from_str::<Value>(l).expect("json"));
            all.extend(lines.filter(|v| v["way"] == "phone>computer").map(|v| v["m"].clone()));
        }
    }
    assert!(all.len() > 40);
    all
}

#[test]
fn every_message_is_answered_once_by_the_right_the_phone_has_and_by_what_is_served() {
    let home = Home::new();
    asked(&home.store(), "/w", "one", "two");
    let mut desk = Desk::of(&home);
    for (line, rights) in [&[][..], &["look"], &["look", "answer"], &["look", "answer", "work"]].iter().enumerate() {
        let line = line as u64 + 1;
        let right = Right::of(rights.iter().copied());
        desk.may(line, rights);
        let mut wanted = HashMap::new();
        for (n, mut m) in examples().into_iter().enumerate() {
            let what = names::find(Way::PhoneToComputer, m["type"].as_str().expect("type")).expect("known");
            m["n"] = json!(n);
            desk.say(line, &m);
            let want = match what.name {
                _ if what.right == Right::Nobody => "wrong",
                _ if right < what.right => "rights",
                // It only says that the line lives.
                "alive" => continue,
                "phone_question" => "gone",
                "phone_answer" if m["id"].as_str().is_some_and(|id| id.starts_with("run:")) => "gone",
                // The session of the examples is followed by nobody, as there is none.
                _ if what.about == names::About::Driver => "not_followed",
                "phone_leave" => "not_followed",
                _ => what.name,
            };
            wanted.insert(n as u64, (want, what.name));
        }
        while !wanted.is_empty() {
            let a = desk.hear(line);
            let Some(n) = a["n"].as_u64() else { continue };
            let (want, of) = wanted.remove(&n).unwrap_or_else(|| panic!("answered twice: {a}"));
            if a["type"] == "phone_refused" {
                assert_eq!((&a["why"], &a["of"]), (&json!(want), &json!(of)), "{a}");
            } else {
                assert_eq!(a["type"], want, "{a}");
            }
        }
    }
}

#[test]
fn a_right_taken_away_holds_at_once_and_a_phone_without_one_hears_nothing() {
    let home = Home::new();
    let s = home.store();
    let id = asked(&s, "/w", "one", "two");
    let mut desk = Desk::of(&home);
    desk.may(1, &["look"]);
    desk.may(2, &["look"]);
    for line in [1, 2] {
        assert_eq!(desk.ask(line, json!({"type": "phone_list"}))["part"], "first");
    }
    desk.may(1, &[]);
    assert_eq!(desk.ask(1, json!({"type": "phone_thread", "session": id}))["why"], "rights");
    // Both had the list; one is told of the change, and by then the other would have been.
    home.open_in("terminal", &id, "working");
    let change = desk.hear(2);
    assert_eq!((&change["part"], &change["rows"][0]["state"]), (&json!("change"), &json!("working")), "{change}");
    assert_eq!(desk.ask(1, json!({"type": "phone_list"}))["why"], "rights");
    assert!(!desk.kept.iter().any(|(line, _)| *line == 1), "{:?}", desk.kept);
}

#[test]
fn a_thread_holds_no_thinking_and_nothing_that_is_not_in_the_lists() {
    let home = Home::new();
    let s = home.store();
    let id = s.create("/w", "m", "ask").expect("create");
    let q = user(&s, &id, "Look at the basket");
    s.append(&id, &Message::system("SYSTEM-WORDS of the prompt"), false).expect("system");
    let mut a = Message::assistant("I look.");
    a.reasoning = Some("HIDDEN-THOUGHT about it".into());
    a.tool_calls.push(ToolCall { id: "c1".into(), name: "read_file".into(), arguments: r#"{"path":"a.rs"}"#.into() });
    s.append(&id, &a, false).expect("call");
    s.append(&id, &Message::tool("c1", "fn total() {}"), false).expect("result");
    says(&s, &id, "It is fine.");
    ended(&s, &id, q, "ok");
    s.set_rating(&id, 4, Some(&json!({"up": true, "comment": "RATING-WORDS"}))).expect("rated");
    let mut desk = Desk::of(&home);
    desk.may(1, &["look"]);
    let t = desk.ask(1, json!({"type": "phone_thread", "session": id}));
    let all = t["messages"].as_array().expect("messages");
    assert_eq!(
        all.iter().map(|m| m["role"].as_str().expect("role")).collect::<Vec<_>>(),
        ["user", "assistant", "assistant"]
    );
    let call = &all[1]["tool_calls"][0];
    assert_eq!((&call["name"], &call["text"]), (&json!("read_file"), &json!("fn total() {}")), "{t}");
    assert_eq!((&all[2]["text"], &all[2]["ended"]), (&json!("It is fine."), &json!("ok")));
    assert_eq!((&t["title"], &t["mode"], &t["earlier"]), (&json!("Look at the basket"), &json!("ask"), &json!(0)));
    // Not by the search either: the prompt's own words are nobody's to find.
    for words in ["HIDDEN-THOUGHT", "SYSTEM-WORDS", "RATING-WORDS"] {
        assert_eq!(desk.ask(1, json!({"type": "phone_find", "words": words}))["hits"], json!([]), "{words}");
    }
    desk.ask(1, json!({"type": "phone_list"}));
    let raw = desk.raw();
    for words in ["HIDDEN-THOUGHT about", "SYSTEM-WORDS of", "reasoning", "rating"] {
        assert!(!raw.contains(words), "{words}: {raw}");
    }
}

#[test]
fn reading_wakes_no_session_and_changes_nothing() {
    let home = Home::new();
    let s = home.store();
    let id = asked(&s, "/w", "one", "two");
    // Its turn is open: whoever took it up would close it.
    let q = user(&s, &id, "three");
    ended(&s, &id, q, "running");
    let as_it_is = |s: &Store| {
        (
            s.summary(&id).expect("s"),
            s.standing(&id, 2).expect("s"),
            s.details(&id, 0).expect("d"),
            s.held(&id).expect("h"),
        )
    };
    let before = as_it_is(&s);
    let mut desk = Desk::of(&home);
    desk.may(1, &["look", "answer", "work"]);
    let list = desk.ask(1, json!({"type": "phone_list"}));
    assert_eq!(list["rows"][0]["state"], "interrupted", "{list}");
    let t = desk.ask(1, json!({"type": "phone_thread", "session": id}));
    let last = t["messages"].as_array().and_then(|m| m.last()).expect("a message");
    assert_eq!(last["ended"], "interrupted", "nobody runs it any more: {t}");
    desk.ask(1, json!({"type": "phone_find", "words": "three"}));
    assert_eq!(as_it_is(&s), before);
    assert!(!home.data().join("live").exists(), "it says it has nothing open");
}

#[test]
fn a_place_in_the_list_that_was_never_given_is_refused_and_a_turn_that_is_not_there_is_no_harm() {
    let home = Home::new();
    let s = home.store();
    let id = asked(&s, "/w", "one", "two");
    let mut desk = Desk::of(&home);
    desk.may(1, &["look"]);
    for after in ["", ":", "x", "1", "1:", "-1:a", "99999999999999999999:a", "1 OR 1=1:a", "1.5:a"] {
        let a = desk.ask(1, json!({"type": "phone_list", "after": after}));
        assert_eq!((&a["type"], &a["why"]), (&json!("phone_refused"), &json!("wrong")), "{after:?}: {a}");
    }
    for after in ["", "x", "t", "t-1", "z5", "m1 ", "m99999999999999999999"] {
        let a = desk.ask(1, json!({"type": "phone_find", "words": "one", "after": after}));
        assert_eq!((&a["type"], &a["why"]), (&json!("phone_refused"), &json!("wrong")), "{after:?}: {a}");
    }
    // A name nobody has, and one that would be a question of the store's.
    let a = desk.ask(1, json!({"type": "phone_list", "after": "99:' OR 1=1 --"}));
    assert_eq!(a["rows"], json!([]), "{a}");
    for (before, messages) in [(0, 0), (1, 0), (2, 2), (900, 2), (1_u64 << 53, 2)] {
        let t = desk.ask(1, json!({"type": "phone_thread", "session": id, "before": before}));
        assert_eq!(t["messages"].as_array().map(Vec::len), Some(messages), "{before}: {t}");
        assert_eq!(t["earlier"], 0, "{before}: {t}");
    }
    for words in ["\"", "* OR *", "one\" OR \"two", "NEAR(", "   ", "-", "(((", "text:one", "%", "_"] {
        let a = desk.ask(1, json!({"type": "phone_find", "words": words}));
        assert_eq!((&a["type"], &a["error"]), (&json!("phone_find"), &Value::Null), "{words:?}: {a}");
    }
    let t = desk.ask(1, json!({"type": "phone_thread", "session": "nobody's"}));
    assert_eq!((&t["messages"], &t["session"]), (&json!([]), &json!("nobody's")));
    assert!(t["error"].as_str().is_some_and(|e| e.contains("not there any more")), "{t}");
}

#[test]
fn a_session_open_where_it_cannot_be_joined_is_only_read_and_says_why() {
    let home = Home::new();
    let s = home.store();
    let id = asked(&s, "/w", "one", "two");
    let mut desk = Desk::of(&home);
    desk.may(1, &["look", "answer", "work"]);
    for (face, open, why) in [
        ("terminal", "terminal", "terminal"),
        ("run", "run", "run"),
        ("served task", "run", "another agent"),
        ("remote window", "elsewhere", "another computer"),
        ("held window", "elsewhere", "goes on by itself"),
    ] {
        home.open_in(face, &id, "working");
        let list = desk.ask(1, json!({"type": "phone_list"}));
        let row = &list["rows"][0];
        assert_eq!((&row["id"], &row["state"], &row["open"]), (&json!(id), &json!("working"), &json!(open)), "{row}");
        assert_eq!((&row["follow"], &row["write"]), (&json!(false), &json!(false)));
        assert!(row["why"].as_str().is_some_and(|w| w.contains(why)), "{face}: {row}");
    }
    // It asks before nothing: what a phone wrote would run with nobody asked.
    let folder = home.trusted("shop");
    let yolo = s.create(&folder, "m", "yolo").expect("create");
    user(&s, &yolo, "anything goes");
    let list = desk.ask(1, json!({"type": "phone_list"}));
    let row = list["rows"].as_array().and_then(|r| r.iter().find(|r| r["id"] == json!(yolo))).expect("it").clone();
    assert!(row["write"] == false && row["why"].as_str().is_some_and(|w| w.contains("yolo")), "{row}");
    assert_eq!(row["follow"], true, "it can be watched and stopped");
}

#[test]
fn the_list_has_what_runs_first_and_every_session_once_over_its_pages() {
    let home = Home::new();
    let s = home.store();
    let mut ids: Vec<String> = Vec::new();
    for n in 0..230 {
        let id = s.create(&format!("/w/{}", n % 7), "m", "ask").expect("create");
        user(&s, &id, &format!("session {n}"));
        ids.push(id);
    }
    // The oldest of all works, and the next two went wrong.
    home.open_in("terminal", &ids[0], "working");
    ended(&s, &ids[1], 0, "failed");
    ended(&s, &ids[2], 0, "running");
    let mut desk = Desk::of(&home);
    desk.may(1, &["look"]);
    let mut page = desk.ask(1, json!({"type": "phone_list"}));
    assert_eq!(page["part"], "first");
    let top: Vec<&Value> = page["rows"].as_array().expect("rows")[..3].iter().map(|r| &r["id"]).collect();
    assert_eq!(top, [&json!(ids[0]), &json!(ids[2]), &json!(ids[1])]);
    let mut seen: HashSet<String> = HashSet::new();
    let mut times = Vec::new();
    let mut pages = 1;
    loop {
        let rows = page["rows"].as_array().expect("rows");
        assert!(rows.len() <= limits::ROWS);
        for r in rows {
            assert!(seen.insert(r["id"].as_str().expect("id").into()), "twice: {r}");
            if r["state"] == "idle" {
                times.push(r["updated"].as_i64().expect("time"));
            }
        }
        let Some(after) = page["after"].as_str() else { break };
        page = desk.ask(1, json!({"type": "phone_list", "after": after}));
        assert_eq!(page["part"], "next");
        pages += 1;
    }
    assert_eq!((seen, pages, times.len()), (ids.into_iter().collect(), 3, 227));
    assert!(times.is_sorted_by(|a, b| a >= b), "newest first");
}

#[test]
fn what_changes_is_told_by_itself_to_who_has_the_list_and_to_nobody_else() {
    let home = Home::new();
    let s = home.store();
    let id = asked(&s, "/w", "one", "two");
    asked(&s, "/w", "another", "yes");
    let mut desk = Desk::of(&home);
    desk.may(1, &["look"]);
    desk.may(2, &["look"]);
    desk.ask(1, json!({"type": "phone_list"}));
    desk.ask(2, json!({"type": "phone_thread", "session": id}));
    let record = home.open_in("window", &id, "waiting");
    let c = desk.hear(1);
    assert_eq!((&c["part"], c["rows"].as_array().map(Vec::len)), (&json!("change"), Some(1)), "{c}");
    let row = &c["rows"][0];
    assert_eq!((&row["id"], &row["state"], &row["open"]), (&json!(id), &json!("waiting"), &json!("window")));
    // It is closed there, and a new one is begun.
    std::fs::remove_file(record).expect("closed");
    let new = asked(&s, "/w", "brand new", "yes");
    let mut left = HashSet::from([id, new]);
    while !left.is_empty() {
        let c = desk.hear(1);
        assert_eq!((&c["type"], &c["part"]), (&json!("phone_list"), &json!("change")), "{c}");
        for r in c["rows"].as_array().expect("rows") {
            if r["state"] == "done" {
                left.remove(r["id"].as_str().expect("id"));
            }
        }
    }
    assert!(!desk.kept.iter().any(|(line, _)| *line == 2), "it never asked for the list: {:?}", desk.kept);
}

/// Every turn of a session, over its pages from the last one to the first.
fn turns(desk: &mut Desk, id: &str) -> (Vec<i64>, usize) {
    let (mut turns, mut pages, mut before) = (Vec::new(), 0, None);
    loop {
        let mut m = json!({"type": "phone_thread", "session": id});
        if let Some(b) = before {
            m["before"] = json!(b);
        }
        let t = desk.ask(1, m);
        let all = t["messages"].as_array().expect("messages");
        assert!(t.to_string().len() <= limits::PAGE, "{} bytes", t.to_string().len());
        let mut here: Vec<i64> = all.iter().filter_map(|m| m["turn"].as_i64()).collect();
        here.dedup();
        assert!(!here.is_empty() && here.len() <= limits::PAGE_TURNS, "{here:?}");
        assert_eq!(t["first_turn"].as_i64(), here.first().copied(), "{here:?}");
        assert_eq!(t["earlier"].as_i64(), Some(here[0] - 1));
        here.extend(turns);
        (turns, pages) = (here, pages + 1);
        if t["earlier"] == 0 {
            return (turns, pages);
        }
        before = t["first_turn"].as_i64();
    }
}

#[test]
fn a_long_thread_comes_in_pages_that_fit_and_leave_no_turn_out() {
    let home = Home::new();
    let s = home.store();
    // Short turns, ten a page; and turns of which only a few fit.
    let (short, fat) = (s.create("/w", "m", "ask").expect("s"), s.create("/w", "m", "ask").expect("s"));
    for n in 0..25 {
        user(&s, &short, &format!("question {n}"));
        says(&s, &short, "answer");
    }
    for n in 0..12 {
        user(&s, &fat, &format!("question {n}"));
        // Half of it takes two bytes in JSON.
        says(&s, &fat, &"a\"".repeat(70_000));
    }
    let mut desk = Desk::of(&home);
    desk.may(1, &["look"]);
    assert_eq!(turns(&mut desk, &short), ((1..=25).collect(), 3));
    let (all, pages) = turns(&mut desk, &fat);
    assert_eq!(all, (1..=12).collect::<Vec<i64>>());
    assert!((4..=6).contains(&pages), "{pages}");
}

#[test]
fn a_turn_longer_than_a_page_is_told_with_its_longest_texts_cut_and_its_ends_whole() {
    let home = Home::new();
    let s = home.store();
    let id = s.create("/w", "m", "ask").expect("create");
    let q = user(&s, &id, "Do all of it");
    for n in 0..250 {
        let mut a = Message::assistant(format!("step {n}"));
        let call = format!("c{n}");
        let given = json!({"path": "a.rs", "content": "x".repeat(7_000)}).to_string();
        a.tool_calls.push(ToolCall { id: call.clone(), name: "write_file".into(), arguments: given });
        s.append(&id, &a, false).expect("call");
        s.append(&id, &Message::tool(call, "line\n".repeat(1_000)), false).expect("result");
    }
    says(&s, &id, "All of it is done.");
    ended(&s, &id, q, "ok");
    let mut desk = Desk::of(&home);
    desk.may(1, &["look"]);
    let t = desk.ask(1, json!({"type": "phone_thread", "session": id}));
    assert!(t.to_string().len() <= limits::PAGE, "{}", t.to_string().len());
    let all = t["messages"].as_array().expect("messages");
    assert_eq!(all[0]["text"], "Do all of it");
    let last = all.last().expect("last");
    assert_eq!((&last["text"], &last["ended"]), (&json!("All of it is done."), &json!("ok")));
    let call = |m: &Value| m["tool_calls"][0].clone();
    assert_eq!(all.len(), 252);
    assert!(all[1..251].iter().all(|m| call(m)["cut"] == true && call(m)["name"] == "write_file"), "{}", all[1]);
}

/// A model that writes a file when it is told to, never answers "wait long" in the test's time, and says "Done.\nAll of
/// it." to the rest.
struct Model;

impl wiremock::Respond for Model {
    fn respond(&self, req: &wiremock::Request) -> wiremock::ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
        let last = body["messages"].as_array().and_then(|m| m.last()).cloned().unwrap_or_default();
        let told = |words: &str| last["role"] == "user" && last.to_string().contains(words);
        let event = if told("write it") {
            let args = json!({"path": "new.txt", "content": "one\ntwo\n"}).to_string();
            json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c1", "function":
                   {"name": "write_file", "arguments": args}}]}, "finish_reason": "tool_calls"}]})
        } else {
            json!({"choices": [{"delta": {"content": "Done.\nAll of it."}, "finish_reason": "stop"}]})
        };
        let r = wiremock::ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {event}\n\ndata: [DONE]\n\n"));
        if told("wait long") { r.set_delay(Duration::from_secs(600)) } else { r }
    }
}

struct Kill(Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What is read here was written by the program at work, not by the test: an edit in an editor's driver, and a run.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_the_program_ran_is_told_with_what_it_did_and_a_run_at_work_is_only_read() {
    let gw = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions")).respond_with(Model).mount(&gw).await;
    let (home, folder) = (Home::new(), tempfile::tempdir().expect("folder"));
    let own = home.0.path().join("own");
    let settings = json!({"mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false,
        "tools.sandbox": "off", "agent.mode": "auto-edit"});
    std::fs::write(own.join("config/settings.json"), settings.to_string()).expect("settings");
    std::fs::write(own.join("config/credentials.json"), "{}").expect("credentials");
    let root = std::fs::canonicalize(folder.path()).expect("real");
    let trust = json!({"folders": {root.display().to_string(): true}}).to_string();
    std::fs::write(own.join("data/trust.json"), trust).expect("trust");
    let program = |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
        c.args(args).arg("-C").arg(folder.path()).env("CODE_ARENA_HOME", &own).env("NO_COLOR", "1");
        c.env("NO_PROXY", "127.0.0.1,localhost");
        for v in ["ARENA_MCP_URL", "CODE_ARENA_MODE", "ARENA_CA_CERT", "SSL_CERT_FILE"] {
            c.env_remove(v);
        }
        c.env("ARENA_URL", "https://arena.example").env("ARENA_API_KEY", "sk-test-only");
        c.env("ARENA_PROJECT", "p-test").env("ARENA_GATEWAY_URL", gw.uri()).env("ARENA_MODEL", "qwen");
        c.stderr(Stdio::null());
        c
    };

    let mut editor = Kill(
        program(&["ide", "--stdio", "--client", "vscode"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("runs"),
    );
    let mut says = editor.0.stdin.take().expect("in");
    let (said, lines) = channel();
    let out = BufReader::new(editor.0.stdout.take().expect("out"));
    std::thread::spawn(move || {
        for v in out.lines().map_while(Result::ok).filter_map(|l| serde_json::from_str::<Value>(&l).ok()) {
            if said.send(v).is_err() {
                return;
            }
        }
    });
    let until = |kind: &str| {
        let mut all = Vec::new();
        loop {
            let v = lines.recv_timeout(NEVER).unwrap_or_else(|e| panic!("no {kind}: {e}: {all:?}"));
            if v["type"] == kind {
                return v;
            }
            all.push(v["type"].clone());
        }
    };
    until("remote_hello");
    for m in [
        json!({"type": "remote_hello", "protocol": 2, "version": env!("CARGO_PKG_VERSION"), "client": "vscode", "can": []}),
        json!({"type": "hello"}),
    ] {
        writeln!(says, "{m}").expect("said");
    }
    until("state");
    // A phone reads from the moment the words are sent until the turn's end is heard, the turn's own session too, once
    // the list has it: the turn is not held up, cut or failed by it, and the phone is answered each time.
    let mut desk = Desk::of(&home);
    desk.may(1, &["look", "answer", "work"]);
    writeln!(says, "{}", json!({"type": "send", "text": "write it"})).expect("said");
    let (mut session, mut asked) = (None::<Value>, 0);
    let end = loop {
        match lines.try_recv() {
            Ok(v) if v["type"] == "turn_end" => break v,
            Ok(_) => continue,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => panic!("the editor's driver ended"),
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
        let list = desk.ask(1, json!({"type": "phone_list"}));
        assert_eq!(list["type"], "phone_list", "{list}");
        session = session.or(list["rows"].get(0).map(|r| r["session"].clone()));
        if let Some(session) = &session {
            let thread = desk.ask(1, json!({"type": "phone_thread", "session": session}));
            assert_eq!((&thread["type"], &thread["error"]), (&json!("phone_thread"), &Value::Null), "{thread}");
        }
        let found = desk.ask(1, json!({"type": "phone_find", "words": "write it"}));
        assert_eq!((&found["type"], &found["error"]), (&json!("phone_find"), &Value::Null), "{found}");
        asked += 1;
    };
    assert_eq!(end["ok"], true, "{end}");
    assert!(asked > 0 && folder.path().join("new.txt").is_file());

    // What a turn came to is kept once it has ended, a moment after the editor hears of its end.
    let give_up = Instant::now() + NEVER;
    let row = loop {
        let row = desk.ask(1, json!({"type": "phone_list"}))["rows"][0].clone();
        if row["state"] == "done" && row["files"].is_object() {
            break row;
        }
        assert!(Instant::now() < give_up, "never told as done: {row}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!((&row["title"], &row["open"], &row["first"]), (&json!("write it"), &json!("editor"), &json!("Done.")));
    assert_eq!(row["files"], json!({"count": 1, "added": 2, "removed": 0}), "{row}");
    let t = desk.ask(1, json!({"type": "phone_thread", "session": row["session"]}));
    let call = t["messages"].as_array().into_iter().flatten().find_map(|m| m["tool_calls"].get(0)).expect("the call");
    assert_eq!((&call["name"], &call["subject"]), (&json!("write_file"), &json!("new.txt")), "{t}");
    assert_eq!((&call["diff"]["path"], &call["diff"]["added"]), (&json!("new.txt"), &json!(2)), "{t}");

    // A run with nobody at it, at work: it is listed by itself, and is the terminal's alone to end.
    let mut at_work =
        Kill(program(&["-p", "wait long"]).stdin(Stdio::null()).stdout(Stdio::null()).spawn().expect("runs"));
    let run = loop {
        let change = desk.hear(1);
        let rows = change["rows"].as_array().expect("rows");
        if let Some(r) = rows.iter().find(|r| r["title"] == "wait long" && r["state"] == "working") {
            break r.clone();
        }
    };
    assert_eq!((&run["open"], &run["follow"], &run["write"]), (&json!("run"), &json!(false), &json!(false)), "{run}");
    let t = desk.ask(1, json!({"type": "phone_thread", "session": run["session"]}));
    assert_eq!((&t["messages"][0]["text"], &t["messages"][0]["ended"]), (&json!("wait long"), &Value::Null), "{t}");
    // Read a hundred times over while it works, it works on: nothing of it is ended, held or changed by the reading.
    for _ in 0..100 {
        let t = desk.ask(1, json!({"type": "phone_thread", "session": run["session"]}));
        assert_eq!((&t["messages"][0]["text"], &t["messages"][0]["ended"]), (&json!("wait long"), &Value::Null), "{t}");
        assert_eq!(desk.ask(1, json!({"type": "phone_find", "words": "wait long"}))["error"], Value::Null);
        let list = desk.ask(1, json!({"type": "phone_list"}));
        let row = list["rows"].as_array().into_iter().flatten().find(|r| r["session"] == run["session"]);
        assert_eq!(row.map(|r| &r["state"]), Some(&json!("working")), "{list}");
    }
    // Followed, the real run is read alone and says why, at once: no driver is begun beside the one that works in it,
    // and words for it are refused.
    let f = desk.ask(1, json!({"type": "phone_follow", "session": run["session"]}));
    assert_eq!((&f["write"], &f["error"]), (&json!(false), &Value::Null), "{f}");
    assert!(f["why"].as_str().is_some_and(|w| w.contains("nobody at it")), "{f}");
    let words = json!({"type": "phone_send", "session": run["session"], "text": "Go on", "key": "k", "when": "now"});
    let no = desk.ask(1, words);
    assert_eq!((&no["why"], &no["text"]), (&json!("read_only"), &f["why"]), "{no}");
    let live = std::fs::read_dir(home.data().join("live")).expect("live").flatten();
    let faces: Vec<Value> = live
        .filter(|f| f.path().extension().is_some_and(|e| e == "json"))
        .filter_map(|f| serde_json::from_slice::<Value>(&std::fs::read(f.path()).ok()?).ok())
        .map(|r| r["face"].clone())
        .collect();
    assert!(!faces.contains(&json!("phone")), "no driver of the phones' own: {faces:?}");
    assert!(at_work.0.try_wait().expect("asked").is_none(), "the run goes on");
}

#[test]
fn a_hit_of_the_search_opens_at_its_message_and_titles_come_first() {
    let home = Home::new();
    let s = home.store();
    let id = s.create("/w/shop", "m", "ask").expect("create");
    for n in 1..=14 {
        user(&s, &id, &format!("question {n}"));
        says(&s, &id, if n == 3 { "The coupon was\ntaken off twice" } else { "nothing here" });
    }
    let titled = asked(&s, "/w/site", "Coupon page", "fine");
    let persian = asked(&s, "/w/فروشگاه", "نام یک فروشگاه", "سه پیشنهاد دارم");
    let mut desk = Desk::of(&home);
    desk.may(1, &["look"]);
    let a = desk.ask(1, json!({"type": "phone_find", "words": "COUP"}));
    let hits = a["hits"].as_array().expect("hits");
    assert_eq!(
        (&a["words"], &hits[0]["session"], &hits[0]["title"]),
        (&json!("COUP"), &json!(titled), &json!("Coupon page")),
        "{a}"
    );
    let hit = hits.iter().find(|h| h["session"] == json!(id)).expect("in the text");
    assert_eq!(
        (&hit["turn"], &hit["folder"], &hit["title"]),
        (&json!(3), &json!("/w/shop"), &json!("question 1")),
        "{hit}"
    );
    assert!(hit["text"].as_str().is_some_and(|t| t.contains("coupon was taken")), "a line: {hit}");
    let before = hit["turn"].as_u64().expect("turn") + 1;
    let t = desk.ask(1, json!({"type": "phone_thread", "session": id, "before": before}));
    let last = t["messages"].as_array().and_then(|m| m.last()).expect("last");
    assert!(last["text"].as_str().is_some_and(|t| t.contains("coupon")), "{t}");
    // By the folder alone, by a word that is only in the answer, and one that is nowhere.
    let first = |desk: &mut Desk, words: &str| {
        desk.ask(1, json!({"type": "phone_find", "words": words}))["hits"][0]["session"].clone()
    };
    assert_eq!(first(&mut desk, "site"), json!(titled));
    assert_eq!(first(&mut desk, "پیشنهاد"), json!(persian));
    assert_eq!(first(&mut desk, "nowhere"), Value::Null);
}

#[test]
fn a_search_gives_all_its_hits_over_its_pages() {
    let home = Home::new();
    let s = home.store();
    let mut want = HashSet::new();
    for n in 0..70 {
        want.insert((asked(&s, "/w/needle", &format!("talk {n}"), "a needle in it"), Some(1)));
    }
    for (id, _) in want.clone() {
        want.insert((id, None));
    }
    let mut desk = Desk::of(&home);
    desk.may(1, &["look"]);
    let mut got = HashSet::new();
    let mut m = json!({"type": "phone_find", "words": "needle"});
    loop {
        let a = desk.ask(1, m.clone());
        for h in a["hits"].as_array().expect("hits") {
            let hit = (h["session"].as_str().expect("session").to_string(), h["turn"].as_i64());
            assert!(got.insert(hit), "twice: {h}");
        }
        let Some(after) = a["after"].as_str() else { break };
        m["after"] = json!(after);
    }
    assert_eq!(got, want);
}

/// A driver of the phone process' own as far as it lends its session (docs/phone-protocol.md, "On the computer"): a
/// process of its own, begun by the desk in the place of `ide --stdio --client phone`. Words that hold `work` begin a
/// turn that goes on, `rest` ends it, `die` ends the process. In a folder whose name holds `refuses` it says that it
/// does not begin, in one with `ends-early` it ends before it says anything, and in one with `lingers` it does not end
/// with its input before the file `go` is in the test's folder.
#[test]
#[ignore = "no test: a program the tests here begin"]
fn bare_driver() {
    let args: Vec<String> = std::env::args().skip_while(|a| a != "--").skip(1).collect();
    let of = |name: &str| args.iter().position(|a| a == name).and_then(|at| args.get(at + 1)).cloned();
    let home = PathBuf::from(std::env::var("CODE_ARENA_HOME").expect("home"));
    let mut kept = std::fs::File::create(home.join(format!("drivers/{}", std::process::id()))).expect("kept");
    let mut keeps = |v: &Value| kept.write_all(format!("{v}\n").as_bytes()).expect("kept");
    keeps(&json!(args));
    if args.iter().any(|a| a.contains("ends-early")) {
        return;
    }
    // The test's own words may stand on this line.
    println!();
    let says = |v: &Value| {
        let mut out = std::io::stdout().lock();
        writeln!(out, "{v}").and_then(|()| out.flush()).expect("said");
    };
    says(&json!({"type": "remote_hello", "protocol": 2, "version": env!("CARGO_PKG_VERSION"), "client": "phone"}));
    let session = of("--resume").unwrap_or_else(|| format!("new-{}", std::process::id()));
    let has = |state: &str| {
        let (folder, mode) = (of("-C"), of("--mode").unwrap_or("ask".into()));
        json!({"type": "lend_session", "session": session, "folder": folder, "mode": mode, "state": state})
    };
    let lend = |m: Value, to: Value| json!({"type": "lend", "session": session, "m": m, "to": to});
    for line in std::io::stdin().lock().lines() {
        let Ok(m) = line.map(|l| serde_json::from_str::<Value>(&l).expect("json")) else { break };
        keeps(&m);
        match m["type"].as_str().expect("type") {
            "remote_hello" if args.iter().any(|a| a.contains("refuses")) => {
                says(&json!({"type": "remote_refused", "error": "It does not begin here."}));
            }
            "remote_hello" => says(&has("idle")),
            "lend_follow" => {
                says(&lend(json!({"type": "state", "mode": "ask", "running": false, "messages": []}), m["to"].clone()));
            }
            "lend" => {
                let (it, to) = (&m["m"], &m["from"]["line"]);
                let words = it["text"].as_str().or(it["prompt"].as_str()).unwrap_or("");
                if words.contains("die") {
                    std::process::exit(3);
                }
                if it["type"] == "agent_task_new" {
                    says(&lend(json!({"type": "agent_task_new", "key": it["key"], "id": "sub-agent:1"}), to.clone()));
                } else if words.contains("refuse") {
                    let no = json!({"type": "refused", "of": "send", "key": it["key"], "reason": "Not now."});
                    says(&lend(no, to.clone()));
                } else {
                    says(&lend(json!({"type": "took", "key": it["key"]}), Value::Null));
                }
                if words.contains("work") {
                    says(&has("working"));
                } else if words.contains("rest") {
                    says(&has("idle"));
                }
            }
            _ => {}
        }
    }
    keeps(&json!("end"));
    // One that takes its time to end after its input did: until the test lets it.
    if args.iter().any(|a| a.contains("lingers")) {
        let until = Instant::now() + NEVER;
        while !home.join("go").exists() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// How long the desk takes with ten thousand sessions, one of them of 10,000 messages. It proves nothing and passes
/// always: it says the numbers of the machine it runs on, from the question on the line to its answer read.
/// `cargo test -p ca-cli --test phone_desk -- --ignored --nocapture`
#[test]
#[ignore = "a measurement, which says numbers and proves nothing"]
fn how_long_it_takes_with_thousands_of_sessions() {
    const SESSIONS: usize = 10_000;
    let home = Home::new();
    let s = home.store();
    let long = s.create("/w/long", "m", "ask").expect("create");
    for n in 0..2_500 {
        s.append(&long, &Message::user(format!("question {n} about the parser and its tests")), true).expect("u");
        let mut a = Message::assistant("");
        let given = r#"{"path":"src/parser.rs"}"#.to_string();
        a.tool_calls.push(ToolCall { id: format!("c{n}"), name: "read_file".into(), arguments: given });
        s.append(&long, &a, false).expect("a");
        s.append(&long, &Message::tool(format!("c{n}"), "x".repeat(2_000)), false).expect("t");
        s.append(&long, &Message::assistant(format!("answer {n}: the parser reads tokens")), false).expect("a");
    }
    let some = "The lexer gives tokens and the tree is made of them; nothing is read twice. ".repeat(12);
    for n in 0..SESSIONS {
        let id = s.create(&format!("/w/{}", n % 50), "m", "ask").expect("create");
        s.append(&id, &Message::user(format!("session {n}: look at part{n}")), true).expect("u");
        for _ in 0..3 {
            s.append(&id, &Message::assistant(some.clone()), false).expect("a");
        }
        let how = if n % 500 == 0 { json!({"ended": "failed"}) } else { json!({"ended": "ok"}) };
        s.merge_details(&id, 0, how.as_object().expect("object")).expect("ended");
    }
    let mut desk = Desk::of(&home);
    desk.may(1, &["look"]);
    let mut took = |what: &str, m: &Value| {
        let mut times = Vec::new();
        let mut a = Value::Null;
        for _ in 0..15 {
            let t = Instant::now();
            a = desk.ask(1, m.clone());
            times.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        let first = times[0];
        times.sort_by(f64::total_cmp);
        let bytes = a.to_string().len();
        println!("{what:<46} {:8.1} ms (the first {first:.1}, the slowest {:.1}; {bytes} bytes)", times[7], times[14]);
        a
    };
    println!("{SESSIONS} sessions and one of 2,500 turns; the median of 15");
    let a = took("the list, its first page", &json!({"type": "phone_list"}));
    took("the page after it", &json!({"type": "phone_list", "after": a["after"]}));
    let (mut deep, mut seen) = (String::new(), 0);
    s.newest(None, |x| {
        (deep, seen) = (format!("{}:{}", x.updated, x.id), seen + 1);
        Ok(seen < 9_000)
    })
    .expect("read");
    took("a page far down", &json!({"type": "phone_list", "after": deep}));
    took("a short session's thread", &json!({"type": "phone_thread", "session": a["rows"][50]["session"]}));
    took("the long session's last page", &json!({"type": "phone_thread", "session": long}));
    took("the long session's page in the middle", &json!({"type": "phone_thread", "session": long, "before": 1250}));
    took("search: a word in one session", &json!({"type": "phone_find", "words": "part7777"}));
    took("search: a word in 5,000 messages", &json!({"type": "phone_find", "words": "parser"}));
    took("search: a word in 30,000 messages, 12 times each", &json!({"type": "phone_find", "words": "tokens"}));
    took("search: a word nowhere", &json!({"type": "phone_find", "words": "zebra"}));
    // Each writes to the store, so that the list is read anew.
    let mut times = Vec::new();
    for n in 0..15 {
        s.create("/w", "m", "ask").and_then(|id| s.append(&id, &Message::user(format!("new {n}")), true)).expect("new");
        let t = Instant::now();
        desk.ask(1, json!({"type": "phone_list"}));
        times.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(f64::total_cmp);
    println!("the first page after something changed {:16.1} ms (the slowest {:.1})", times[7], times[14]);
}

#[path = "phone_desk/follow.rs"]
mod follow;

#[path = "phone_desk/flows.rs"]
mod flows;

#[path = "phone_desk/process.rs"]
mod process;
