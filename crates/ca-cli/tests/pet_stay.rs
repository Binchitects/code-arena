//! The PET's process that stays, against the program as people run it: one however often it is started, its words, an
//! IDE that joins and goes, its card and its driver killed, its own task's question answered in a window of its own
//! only, the quick chat on its card, the reminders it tells, and its end. The card is a stand-in that writes what it is told and says what the test has it say: no
//! desktop is needed. The stand-ins are asked for by variables that a release does not read.

#![cfg(all(target_os = "linux", feature = "native", debug_assertions))]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};

/// What a wait for something that must come gives up after: never what a test measures.
const LONG: Duration = Duration::from_secs(60);

struct Home {
    dir: tempfile::TempDir,
    pids: std::cell::RefCell<Vec<u32>>,
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = self.run(&["pet", "stop"]);
        for pid in self.pids.borrow().iter() {
            signal(*pid, "KILL");
        }
    }
}

fn signal(pid: u32, name: &str) -> bool {
    let done = Command::new("sh").args(["-c", &format!("kill -{name} {pid} 2>/dev/null")]).status();
    done.is_ok_and(|s| s.success())
}

/// It has ended, and was not only left by its parent.
fn gone(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat.rsplit(')').next().is_some_and(|s| s.trim_start().starts_with('Z')),
        Err(_) => !signal(pid, "0"),
    }
}

/// The card's stand-in: each line it is told goes to `told`, each line written to `says` is said once.
const CARD: &str = r#"#!/usr/bin/env python3
import os, sys, threading, time
at = os.environ["PET_TEST"] + "/"
def says():
    with open(at + "says") as f:
        while True:
            line = f.readline()
            if line.endswith("\n"):
                print(line, end="", flush=True)
            else:
                time.sleep(0.02)
threading.Thread(target=says, daemon=True).start()
with open(at + "card.pids", "a") as f:
    f.write(f"{os.getpid()}\n")
with open(at + "card.desk", "a") as f:
    f.write(os.environ.get("DISPLAY", "none") + "\n")
with open(at + "told", "a") as told:
    for line in sys.stdin:
        told.write(line)
        told.flush()
"#;

const QUESTION: &str = r#"#!/bin/sh
while read -r line; do
  printf '%s\n' "$line" >> "$PET_TEST/question.told"
  case "$line" in *'"type":"jobs"'*) cat "$PET_TEST/answer";; esac
done
"#;

impl Home {
    fn new(settings: Value) -> Home {
        let dir = tempfile::tempdir().expect("home");
        let config = dir.path().join("config");
        std::fs::create_dir_all(&config).expect("config");
        let mut all = json!({"pet.enabled": true, "mcp.arenaTools": false, "mcp.coreIntelTools": false,
            "arena.syncChats": false, "tools.sandbox": "off", "agent.mode": "ask"});
        for (k, v) in settings.as_object().expect("settings") {
            all[k] = v.clone();
        }
        std::fs::write(config.join("settings.json"), all.to_string()).expect("settings");
        std::fs::write(config.join("credentials.json"), "{}").expect("credentials");
        for (name, text) in [("card", CARD), ("question", QUESTION)] {
            let at = dir.path().join(name);
            std::fs::write(&at, text).expect("a stand-in");
            std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755)).expect("may run");
        }
        for name in ["says", "told", "card.pids", "card.desk", "question.told"] {
            std::fs::write(dir.path().join(name), "").expect("a file");
        }
        Home { dir, pids: Default::default() }
    }

    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn data(&self) -> PathBuf {
        self.at("data")
    }

    fn program(&self) -> Command {
        self.program_at(Path::new(env!("CARGO_BIN_EXE_code-arena")))
    }

    fn program_at(&self, program: &Path) -> Command {
        let mut c = Command::new(program);
        c.env("CODE_ARENA_HOME", self.dir.path()).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
        c.env("PET_TEST", self.dir.path()).env("CODE_ARENA_PET_CARD", self.at("card"));
        c.env("CODE_ARENA_PET_QUESTION", self.at("question"));
        // A program outside the build folder looks for a newer one: nobody is there.
        c.env("CODE_ARENA_UPDATE_RELEASES", "http://127.0.0.1:9");
        // No desktop: no tray, and nothing of the person's own is spoken to.
        for v in ["DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR", "ARENA_MCP_URL"] {
            c.env_remove(v);
        }
        c
    }

    fn run(&self, args: &[&str]) -> std::process::Output {
        self.program().args(args).output().expect("runs")
    }

    /// One that stays, started and answering: its answer.
    fn stays(&self, set: &[(&str, &str)]) -> Value {
        let mut c = self.program();
        c.args(["pet", "stay"]).envs(set.iter().copied());
        c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        let mut child = c.spawn().expect("starts");
        self.pids.borrow_mut().push(child.id());
        std::thread::spawn(move || child.wait());
        wait("it answers", || self.status())
    }

    fn status(&self) -> Option<Value> {
        let said: Value = serde_json::from_slice(&self.run(&["pet", "status", "--json"]).stdout).ok()?;
        Some(said["process"].clone()).filter(Value::is_object)
    }

    fn told(&self, name: &str) -> Vec<Value> {
        let text = std::fs::read_to_string(self.at(name)).unwrap_or_default();
        text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
    }

    fn card_says(&self, m: &Value) {
        let mut f = std::fs::OpenOptions::new().append(true).open(self.at("says")).expect("says");
        writeln!(f, "{m}").expect("said");
    }

    fn cards(&self) -> Vec<u32> {
        let text = std::fs::read_to_string(self.at("card.pids")).unwrap_or_default();
        text.lines().filter_map(|l| l.parse().ok()).collect()
    }

    /// The display each card was started for, in their order.
    fn desks(&self) -> Vec<String> {
        std::fs::read_to_string(self.at("card.desk")).unwrap_or_default().lines().map(str::to_string).collect()
    }

    /// Joined as an IDE: what it reads through, and what was answered.
    fn join(&self, version: &str) -> (BufReader<TcpStream>, Value) {
        let at: Value =
            serde_json::from_slice(&std::fs::read(self.data().join("pet.instance")).expect("a file")).expect("json");
        let mut s = TcpStream::connect(("127.0.0.1", at["port"].as_u64().expect("port") as u16)).expect("connects");
        s.set_read_timeout(Some(LONG)).expect("set");
        let word =
            json!({"key": at["key"], "verb": "join", "protocol": 1, "version": version, "pid": 1, "folder": "/w/a"});
        writeln!(s, "{word}").expect("said");
        let mut r = BufReader::new(s);
        let answer = read(&mut r);
        (r, answer)
    }
}

fn read(r: &mut impl BufRead) -> Value {
    let mut line = String::new();
    r.read_line(&mut line).expect("a line");
    serde_json::from_str(&line).unwrap_or(Value::Null)
}

fn wait<T>(what: &str, mut is: impl FnMut() -> Option<T>) -> T {
    let until = std::time::Instant::now() + LONG;
    loop {
        if let Some(t) = is() {
            return t;
        }
        assert!(std::time::Instant::now() < until, "never: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn many_starts_leave_one_and_its_words_show_hide_and_end_it() {
    let home = Home::new(json!({}));
    let mut all: Vec<_> = (0..6)
        .map(|_| {
            let mut c = home.program();
            c.args(["pet", "stay"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            c.spawn().expect("starts")
        })
        .collect();
    let there = wait("one answers", || home.status());
    // The others find it there and end, well; the one goes on.
    let mut left = Vec::new();
    wait("one is left", || {
        left = all.iter_mut().filter_map(|c| c.try_wait().expect("asked").is_none().then(|| c.id())).collect();
        (left.len() == 1).then_some(())
    });
    assert_eq!(there["pid"], left[0]);
    assert_eq!((&there["card"], &there["driver"], &there["ides"]), (&json!("shown"), &json!(false), &json!(0)));
    wait("its card", || (home.cards().len() == 1).then_some(()));
    // With no icon to bring it back, hiding it ends it: `code-arena pet` says so by its end, and brings it back.
    assert!(home.run(&["pet"]).status.success());
    wait("it ends", || gone(left[0]).then_some(()));
    assert!(home.run(&["pet"]).status.success());
    let again = wait("another", || home.status());
    assert_ne!(again["pid"], left[0]);
    home.pids.borrow_mut().push(again["pid"].as_u64().expect("pid") as u32);
    assert!(home.run(&["pet", "stop"]).status.success());
    assert!(home.status().is_none() && !home.data().join("pet.instance").exists());
    // Nothing to stop is no fault.
    assert!(home.run(&["pet", "stop"]).status.success());
    wait("its card too", || home.cards().iter().all(|c| gone(*c)).then_some(()));
    all.iter_mut().for_each(|c| drop(c.wait()));
}

#[test]
fn off_is_said_and_ends_it_and_with_it_off_none_stays() {
    let home = Home::new(json!({}));
    let there = home.stays(&[]);
    assert!(home.run(&["pet", "off"]).status.success());
    assert!(home.status().is_none());
    wait("gone", || gone(there["pid"].as_u64().expect("pid") as u32).then_some(()));
    let out = home.run(&["pet", "stay"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("code-arena pet on"), "{out:?}");
    let on = home.run(&["pet", "on"]);
    assert!(on.status.success() && home.status().is_some(), "{on:?}");
}

#[test]
fn an_ide_that_joins_is_on_the_card_is_asked_for_its_window_alone_and_leaves_when_it_dies() {
    let home = Home::new(json!({}));
    home.stays(&[]);
    let (mut ide, answer) = home.join(env!("CARGO_PKG_VERSION"));
    assert_eq!(answer["ok"], true, "{answer}");
    writeln!(ide.get_ref(), "{}", json!({"now": {"state": "working", "count": 2, "since": 1}})).expect("said");
    writeln!(ide.get_ref(), "{}", json!({"run": "rm -rf"})).expect("said");
    let status = wait("it works", || home.status().filter(|s| s["state"] == "working"));
    assert_eq!((&status["ides"], &status["count"]), (&json!(1), &json!(2)));
    let row = wait("its row", || {
        home.told("told").into_iter().rev().find(|m| m["type"] == "card_others" && m["items"][0]["state"] == "working")
    });
    assert_eq!(row["items"][0]["folder"], "a", "its folder's name, not where it is");
    // The card opens it: one word comes down.
    home.card_says(&json!({"type": "card_open", "id": row["items"][0]["id"]}));
    assert_eq!(read(&mut ide), json!({"do": "show"}));
    drop(ide);
    let status = wait("it has gone", || home.status().filter(|s| s["ides"] == 0));
    assert_eq!(status["state"], "idle");
    // One of another version is not taken, and this one makes room for its own.
    let (_ide, answer) = home.join("0.0.1");
    assert_eq!((&answer["ok"], &answer["why"]), (&json!(false), &json!("version")));
    wait("it ends", || home.status().is_none().then_some(()));
}

#[test]
fn a_card_that_nothing_here_can_draw_says_so_and_is_not_started_again() {
    let home = Home::new(json!({}));
    std::fs::write(home.at("card"), "#!/bin/sh\necho $$ >> \"$PET_TEST/card.pids\"\nexit 97\n").expect("a stand-in");
    // No icon either here, so that it ends; with one it stays, and `pet status` has the reason.
    let out = home.run(&["pet", "stay"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(home.cards().len(), 1);
    let log = std::fs::read_to_string(home.data().join("logs/code-arena.log")).expect("a log");
    assert!(log.contains("no graphics it can draw with"), "{log}");
}

#[test]
fn a_card_that_dies_is_started_once_more_and_then_it_is_said() {
    let home = Home::new(json!({}));
    let there = home.stays(&[]);
    let first = wait("its card", || home.cards().first().copied());
    assert!(signal(first, "KILL"));
    let second = wait("another", || home.cards().get(1).copied());
    assert!(signal(second, "KILL"));
    // No icon and no card: it ends, and leaves none behind.
    wait("it ends", || gone(there["pid"].as_u64().expect("pid") as u32).then_some(()));
    assert_eq!(home.cards().len(), 2);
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

#[test]
fn a_new_program_in_its_place_is_started_once_it_is_asked_for_anything_and_with_none_there_it_ends() {
    let home = Home::new(json!({}));
    let at = home.at("bin/code-arena");
    std::fs::create_dir_all(at.parent().expect("bin")).expect("bin");
    // The name it has in PATH stays, another file is under it.
    copied(&home.at("bin/one"));
    std::fs::hard_link(home.at("bin/one"), &at).expect("linked");
    let mut c = home.program_at(&at);
    c.args(["pet", "stay"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let mut child = c.spawn().expect("starts");
    let first = wait("it answers", || home.status());
    let next = home.at("bin/next");
    copied(&next);
    let old = std::fs::metadata(&at).expect("there").modified().expect("a time");
    // Opened to be read alone, for the same reason: a time can be given all the same.
    std::fs::File::open(&next).and_then(|f| f.set_modified(old + Duration::from_secs(5))).expect("a time of its own");
    std::fs::rename(&next, &at).expect("replaced");
    // The word that finds it out is answered by the first still.
    let other = wait("the next", || home.status().filter(|s| s["pid"] != first["pid"]));
    let next = other["pid"].as_u64().expect("pid") as u32;
    home.pids.borrow_mut().push(next);
    let _ = child.wait();
    // The program taken away with nothing in its place (a package removed): the one that stays ends when it is next
    // asked for anything, since it could start neither a card nor a session.
    std::fs::remove_file(&at).expect("removed");
    wait("it ends", || {
        let _ = home.status();
        gone(next).then_some(())
    });
    assert!(!home.data().join("pet.instance").exists());
}

#[test]
fn the_one_that_stays_looks_for_a_newer_code_arena_once_a_day() {
    let home = Home::new(json!({}));
    let at = home.at("bin/code-arena");
    std::fs::create_dir_all(at.parent().expect("bin")).expect("bin");
    copied(&at);
    let mut c = home.program_at(&at);
    c.args(["pet", "stay"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let mut child = c.spawn().expect("starts");
    home.pids.borrow_mut().push(child.id());
    let log = || std::fs::read_to_string(home.data().join("updates.log")).ok();
    wait("it looked", || log().filter(|t| t.contains("Nothing was found out")));
    // There is no desktop to say it on: what there was to tell is left for the next Code Arena that is opened.
    let said = wait("it is left", || log().filter(|t| t.contains("the next Code Arena that is opened says it")));
    // Counted now, as the second line may be there already when the first one is seen.
    assert_eq!(said.matches("Nothing was found out").count(), 1, "once: {said}");
    let news = std::fs::read_to_string(home.data().join("updates-news.jsonl")).expect("left");
    assert!(news.contains("update.auto, turns this off"), "{news}");
    // Another one of the same day does not look.
    let _ = home.run(&["pet", "stop"]);
    let _ = child.wait();
    let mut c = home.program_at(&at);
    c.args(["pet", "stay"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let mut child = c.spawn().expect("starts");
    home.pids.borrow_mut().push(child.id());
    wait("it answers", || home.status());
    let _ = home.run(&["pet", "stop"]);
    let _ = child.wait();
    assert_eq!(log().expect("log"), said);
}

/// A model that writes `made.txt` and says "Done." once it has that call's answer.
async fn writer() -> wiremock::MockServer {
    let gateway = wiremock::MockServer::start().await;
    let call = json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c1", "type": "function",
        "function": {"name": "write_file", "arguments": "{\"path\": \"made.txt\", \"content\": \"hi\\n\"}"}}]},
        "finish_reason": "tool_calls"}]});
    let said = json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}]});
    let reply = |v: &Value| {
        wiremock::ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {v}\n\ndata: [DONE]\n\n"))
    };
    let (first, then) = (reply(&call), reply(&said));
    // The file is asked for until the model has its call's answer.
    let answers = move |r: &wiremock::Request| {
        let body: Value = r.body_json().unwrap_or_default();
        let done = body["messages"].as_array().is_some_and(|m| m.iter().any(|m| m["role"] == "tool"));
        if done { then.clone() } else { first.clone() }
    };
    wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions")).respond_with(answers).mount(&gateway).await;
    gateway
}

impl Home {
    /// One that stays, with a task of its own begun from its card that waits for an answer: the process, and the job.
    fn asks(&self, gateway: &str) -> (Value, Value) {
        self.asks_on(gateway, &[])
    }

    /// The same, started with `more` set: on a desktop of that name.
    fn asks_on(&self, gateway: &str, more: &[(&str, &str)]) -> (Value, Value) {
        std::fs::write(self.at("answer"), "").expect("no answer yet");
        let mut set = vec![
            ("ARENA_URL", "https://arena.example"),
            ("ARENA_API_KEY", "sk-test-only"),
            ("ARENA_PROJECT", "p-test"),
            ("ARENA_GATEWAY_URL", gateway),
            ("ARENA_MODEL", "qwen"),
        ];
        set.extend_from_slice(more);
        let there = self.stays(&set);
        assert_eq!(there["driver"], false, "a card that lies there has no session");
        self.card_says(&json!({"type": "agent_task_new", "prompt": "Make it", "edits": true, "key": "pet:1"}));
        let started =
            wait("the driver's word", || self.told("told").into_iter().find(|m| m["type"] == "agent_task_new"));
        assert_eq!((&started["key"], &started["error"]), (&json!("pet:1"), &Value::Null), "{started}");
        let job = wait("its question", || self.waits());
        (there, job)
    }

    /// The job that waits for an answer, as the card was told last.
    fn waits(&self) -> Option<Value> {
        let last = self.told("told").into_iter().rev().find(|m| m["type"] == "jobs")?;
        last["items"].as_array()?.iter().find(|j| j["state"] == "waiting").cloned()
    }

    /// How often the log has `words`.
    fn logged(&self, words: &str) -> usize {
        std::fs::read_to_string(self.data().join("logs/code-arena.log")).unwrap_or_default().matches(words).count()
    }

    /// Asks the session for its jobs through the card, and gives the list that comes after: all the card said before
    /// has been taken in by then.
    fn jobs_now(&self) -> Value {
        let before = self.told("told").iter().filter(|m| m["type"] == "jobs").count();
        self.card_says(&json!({"type": "jobs"}));
        wait("its jobs", || {
            let all: Vec<Value> = self.told("told").into_iter().filter(|m| m["type"] == "jobs").collect();
            (all.len() > before).then(|| all.last().cloned()).flatten()
        })
    }

    /// The PET's own folder: beside the data folder, never in it (the sandbox hides nothing that holds the folder a
    /// session works in).
    fn own(&self) -> PathBuf {
        self.at("code-arena-pet")
    }
}

/// The processes `pid` started that still run.
fn children(pid: u64) -> Vec<u32> {
    let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else { return Vec::new() };
    let of = |t: std::fs::DirEntry| std::fs::read_to_string(t.path().join("children")).unwrap_or_default();
    tasks
        .flatten()
        .flat_map(|t| of(t).split_whitespace().filter_map(|p| p.parse().ok()).collect::<Vec<u32>>())
        .collect()
}

const NOT_HERE: &str = "an answer from the PET's card is not taken";
const MAY_NOT: &str = "the PET's card said what it may not";

#[tokio::test(flavor = "multi_thread")]
async fn its_own_tasks_question_is_answered_in_its_own_window_alone_and_no_other_word_reaches_the_session() {
    let gateway = writer().await;
    let uri = gateway.uri();
    let work = tokio::task::spawn_blocking(move || {
        let home = Home::new(json!({}));
        let (_, job) = home.asks(&uri);
        // What a card that is not the person's would say. An answer is none from it, on any system.
        for answer in ["yes", "no", "always"] {
            home.card_says(&json!({"type": "job_answer", "id": job["id"], "ask": job["ask"], "answer": answer}));
        }
        let hostile = [
            json!({"type": "question_answer", "yes": true}),
            json!({"type": "answer", "id": job["ask"], "answer": "yes"}),
            json!({"type": "answer", "id": job["ask"], "answer": "always"}),
            json!({"type": "mode", "mode": "full"}),
            json!({"type": "trust_set", "trusted": true}),
            json!({"type": "save_user", "name": "settings.json", "text": "{\"agent.mode\": \"full\"}"}),
            json!({"type": "set_setting", "key": "agent.mode", "value": "full"}),
            json!({"type": "send", "text": "do it"}),
        ];
        for word in &hostile {
            home.card_says(word);
        }
        // Each was looked at and dropped, said in the log; and the session, asked after them, has the question still.
        wait("the answers dropped", || (home.logged(NOT_HERE) == 3).then_some(()));
        wait("the rest dropped", || (home.logged(MAY_NOT) == hostile.len()).then_some(()));
        let jobs = home.jobs_now();
        assert_eq!((&jobs["items"][0]["state"], &jobs["items"][0]["ask"]), (&json!("waiting"), &job["ask"]), "{jobs}");
        assert!(!home.own().join("made.txt").exists());
        let settings = std::fs::read_to_string(home.at("config/settings.json")).expect("settings");
        assert!(!settings.contains("full"), "{settings}");
        assert!(!home.data().join("trust.json").exists(), "no folder was trusted");
        // The question's window says yes, as soon as it is shown the question.
        std::fs::write(home.at("answer"), format!("{}\n", json!({"type": "question_answer", "yes": true})))
            .expect("yes");
        home.card_says(&json!({"type": "card_question", "id": job["id"]}));
        wait("its file", || home.own().join("made.txt").exists().then_some(()));
        let shown = home.told("question.told");
        let jobs: Vec<&Value> = shown.iter().filter(|m| m["type"] == "jobs").collect();
        assert_eq!((jobs.len(), &jobs[0]["items"][0]["id"]), (1, &job["id"]), "the one it was opened for");
        home
    });
    work.await.expect("done");
}

/// A model that says "Yes." to a quick question, and nothing for as long as a test runs to one with "slowly" in it.
async fn talker() -> wiremock::MockServer {
    let gateway = wiremock::MockServer::start().await;
    let answers = |r: &wiremock::Request| {
        let v = json!({"choices": [{"delta": {"content": "Yes."}, "finish_reason": "stop"}]});
        let reply = wiremock::ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(format!("data: {v}\n\ndata: [DONE]\n\n"));
        let body: Value = r.body_json().unwrap_or_default();
        let last = body["messages"].as_array().and_then(|m| m.last()).map(|m| m["content"].to_string());
        let slow = last.is_some_and(|l| l.contains("slowly"));
        if slow { reply.set_delay(Duration::from_secs(86_400)) } else { reply }
    };
    wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions")).respond_with(answers).mount(&gateway).await;
    gateway
}

impl Home {
    /// Says `m` from the card and gives the first of `kind` with its key that comes after.
    fn asked(&self, m: &Value, kind: &str) -> Value {
        let of = |v: &Value| v["type"] == kind && (kind == "pet_history" || v["key"] == m["key"]);
        let before = self.told("told").iter().filter(|v| of(v)).count();
        self.card_says(m);
        wait(kind, || self.told("told").into_iter().filter(|v| of(v)).nth(before))
    }

    fn driver_gone(&self) {
        wait("its session goes", || self.status().filter(|s| s["driver"] == false));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_quick_chat_works_in_its_card_and_its_session_is_there_for_as_long_as_it_is_asked_something() {
    let gateway = talker().await;
    let uri = gateway.uri();
    let work = tokio::task::spawn_blocking(move || {
        let home = Home::new(json!({}));
        home.stays(&[
            ("ARENA_URL", "https://arena.example"),
            ("ARENA_API_KEY", "sk-test-only"),
            ("ARENA_PROJECT", "p-test"),
            ("ARENA_GATEWAY_URL", &uri),
            ("ARENA_MODEL", "qwen"),
            ("CODE_ARENA_PET_SOON", "1"),
        ]);
        let ask = |key: &str, text: &str| json!({"type": "pet_ask", "key": key, "text": text});
        let said = home.asked(&ask("q1", "Is water wet?"), "pet_said");
        assert_eq!((&said["text"], &said["error"]), (&json!("Yes."), &Value::Null), "{said}");
        home.driver_gone();
        // A file goes with a question: it is the person's own window.
        let notes = home.at("notes.txt");
        std::fs::write(&notes, "the word is heron").expect("a file");
        let mut m = ask("q2", "What is the word?");
        m["files"] = json!([notes.display().to_string()]);
        let said = home.asked(&m, "pet_said");
        assert_eq!((&said["text"], &said["error"]), (&json!("Yes."), &Value::Null), "{said}");
        home.driver_gone();
        // What the program answers by itself.
        let rows = home.asked(&ask("q3", "what is running"), "pet_rows");
        assert_eq!(rows["title"], "Nothing is at work.", "{rows}");
        home.driver_gone();
        // An answer that does not come keeps the session; its Stop lets it go.
        home.asked(&ask("q4", "Tell me slowly"), "pet_taken");
        assert_eq!(home.status().expect("there")["driver"], true);
        home.card_says(&json!({"type": "pet_stop", "key": "q4"}));
        home.driver_gone();
        // So does a newer question that takes its place, once that one is answered.
        home.asked(&ask("q5", "And this slowly"), "pet_taken");
        home.asked(&ask("q6", "Is ice cold?"), "pet_said");
        home.driver_gone();
        // The talk is there after each of those ends, under the PET's own folder and not within the data folder.
        let history = || home.asked(&json!({"type": "pet_history"}), "pet_history")["items"].clone();
        let talk = history();
        let words: Vec<&str> = talk.as_array().expect("items").iter().filter_map(|i| i["text"].as_str()).collect();
        assert_eq!(words, ["Is water wet?", "What is the word?", "Is ice cold?"]);
        home.driver_gone();
        assert!(!home.data().join("pet").exists());
        // Made a task: a session of the same folder, which is not taken for the talk.
        let task = json!({"type": "agent_task_new", "prompt": "Look around", "edits": false, "key": "pet:1"});
        let begun = home.asked(&task, "agent_task_new");
        assert_eq!(begun["error"], Value::Null, "{begun}");
        home.driver_gone();
        assert_eq!(history(), talk);
        home.driver_gone();
        home
    });
    let home = work.await.expect("done");
    let bodies: Vec<String> = gateway
        .received_requests()
        .await
        .expect("kept")
        .iter()
        .map(|r| String::from_utf8_lossy(&r.body).into_owned())
        .collect();
    assert!(bodies.iter().any(|b| b.contains("the word is heron")), "the file's words went with it");
    drop(home);
}

#[test]
fn a_reminder_is_told_with_no_ide_open_once_and_stays_on_the_card_until_it_was_seen() {
    let home = Home::new(json!({}));
    let file = home.data().join("reminders.json");
    let now = chrono::Utc::now().timestamp_millis();
    let keep = |id: &str| {
        std::fs::create_dir_all(home.data()).expect("data");
        let one = json!([{"id": id, "text": format!("tea {id}"), "at": now, "made": now - 60_000}]);
        std::fs::write(&file, one.to_string()).expect("kept");
    };
    let told = |id: &str| home.told("told").iter().filter(|m| m["type"] == "pet_reminder" && m["id"] == id).count();
    // Its time came while nobody was there.
    keep("a");
    home.stays(&[]);
    wait("the first", || (told("a") == 1).then_some(()));
    // Another program kept one while this one slept: any word wakes it, and that program says one (`resident::ring`).
    keep("b");
    home.status();
    wait("the second", || (told("b") == 1).then_some(()));
    assert_eq!(std::fs::read_to_string(&file).expect("there").trim(), "[]", "nobody else tells them");
    // A card that comes now is told both; one that was seen is told to none again.
    let states = || home.told("told").iter().filter(|m| m["type"] == "state").count();
    let hello = || {
        let before = states();
        // What follows the first answer comes before the second.
        home.card_says(&json!({"type": "hello"}));
        home.card_says(&json!({"type": "hello"}));
        wait("both answers", || (states() == before + 2).then_some(()));
    };
    hello();
    assert!(told("a") >= 2 && told("b") >= 2);
    home.card_says(&json!({"type": "card_done", "id": "a"}));
    hello();
    let (a, b) = (told("a"), told("b"));
    hello();
    assert_eq!(told("a"), a, "seen");
    assert!(told("b") > b, "not seen yet");
}

#[test]
fn a_reminder_kept_in_its_card_is_told_by_it_when_its_time_comes() {
    let home = Home::new(json!({}));
    home.stays(&[]);
    // Kept again where the machine stood still so long that its time had passed when it came to be kept.
    wait("one kept", || {
        let at = chrono::Utc::now().timestamp_millis() + 2_000;
        let rows = home.asked(&json!({"type": "pet_remind", "key": "r", "text": "tea", "at": at}), "pet_rows");
        rows["title"].as_str().is_some_and(|t| t.starts_with("Kept. tea")).then_some(())
    });
    let told = wait("told", || home.told("told").into_iter().find(|m| m["type"] == "pet_reminder"));
    assert_eq!(told["text"], "tea", "{told}");
}

#[tokio::test(flavor = "multi_thread")]
async fn quit_in_the_card_ends_it_with_a_task_of_its_own_that_waits_for_an_answer() {
    let gateway = writer().await;
    let uri = gateway.uri();
    let work = tokio::task::spawn_blocking(move || {
        let home = Home::new(json!({}));
        let (there, _job) = home.asks(&uri);
        let pid = there["pid"].as_u64().expect("pid");
        // Its card and its session.
        let its = wait("two of its own", || Some(children(pid)).filter(|c| c.len() == 2));
        // The card has asked the person ("Stop it and quit?") before it says this.
        home.card_says(&json!({"type": "card_quit"}));
        wait("it ends", || gone(pid as u32).then_some(()));
        wait("and all it started", || its.iter().all(|p| gone(*p)).then_some(()));
        assert!(!home.own().join("made.txt").exists(), "nothing was allowed");
        assert!(!home.data().join("pet.instance").exists());
        home
    });
    work.await.expect("done");
}

/// A logout that the process outlives (the person's bus goes on) leaves it on a desktop that is no more: what it starts
/// goes to the old displays. Whoever comes from the new desktop is not told "here already": the old one goes, also with
/// a question that nobody could be shown any more, and the new one's card is started for the new display.
#[tokio::test(flavor = "multi_thread")]
async fn left_behind_by_a_logout_it_makes_room_for_the_new_desktops_own_and_with_its_card_in_sight_it_stays() {
    let gateway = writer().await;
    let uri = gateway.uri();
    let work = tokio::task::spawn_blocking(move || {
        let home = Home::new(json!({}));
        let (first, _) = home.asks_on(&uri, &[("DISPLAY", ":71")]);
        let pid = first["pid"].as_u64().expect("pid") as u32;
        assert_eq!(home.desks(), [":71"]);
        let comes = |display: Option<&str>| {
            let mut c = home.program();
            c.args(["pet", "stay", "--login"]).env("CODE_ARENA_PET_SOON", "1").envs(display.map(|d| ("DISPLAY", d)));
            c.stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            c
        };
        let here = |c: &mut Command| {
            let out = c.output().expect("runs");
            assert!(String::from_utf8_lossy(&out.stdout).contains("here already"), "{out:?}");
            assert_eq!(home.status().expect("there")["pid"], first["pid"]);
        };
        // Its card is in sight, so its desktop is there: one who comes from another display is on a second one.
        here(&mut comes(Some(":72")));
        // The desktop goes, and the card with it, also the one that is started once more. The task that waits keeps
        // the process.
        for n in 0..2 {
            assert!(signal(wait("a card", || home.cards().get(n).copied()), "KILL"));
        }
        wait("no card", || home.status().filter(|s| s["card"] == "none" && s["why"].is_string()));
        // Who has no display (a terminal from afar) has no say in it, and neither has one on the same desktop.
        here(&mut comes(None));
        here(&mut comes(Some(":71")));
        assert_eq!(home.logged("another desktop"), 0);
        // The new login. However long the old one takes to end, one that is started after it comes.
        let mut coming: Option<std::process::Child> = None;
        let next = wait("the new desktop's own", || {
            if coming.as_mut().is_none_or(|c| c.try_wait().ok().flatten().is_some()) {
                coming = Some(comes(Some(":72")).stdout(std::process::Stdio::null()).spawn().expect("starts"));
            }
            home.status().filter(|s| s["pid"] != first["pid"])
        });
        home.pids.borrow_mut().push(next["pid"].as_u64().expect("pid") as u32);
        wait("the old one ends", || gone(pid).then_some(()));
        assert_eq!(home.logged("another desktop"), 1);
        assert_eq!(next["driver"], false, "the question nobody could see went with it");
        wait("its card, for the new display", || {
            (home.desks().last().map(String::as_str) == Some(":72")).then_some(())
        });
        assert_eq!(home.desks(), [":71", ":71", ":72"]);
        if let Some(mut c) = coming {
            let _ = c.kill();
            let _ = c.wait();
        }
    });
    work.await.expect("the test");
}

/// Its word is not taken on trust: one whose own desktop still answers stays, whatever desktop the caller is on, also
/// with no window of its own in sight. Its Wayland display is a socket the test holds, so that it answers.
#[tokio::test(flavor = "multi_thread")]
async fn told_of_another_desktop_it_stays_while_its_own_answers() {
    let gateway = writer().await;
    let uri = gateway.uri();
    let work = tokio::task::spawn_blocking(move || {
        let home = Home::new(json!({}));
        let display = home.at("wayland-test");
        let _listens = std::os::unix::net::UnixListener::bind(&display).expect("a display");
        let (first, _) = home.asks_on(&uri, &[("WAYLAND_DISPLAY", display.to_str().expect("text"))]);
        // No card in sight any more; the task that waits keeps the process.
        for n in 0..2 {
            assert!(signal(wait("a card", || home.cards().get(n).copied()), "KILL"));
        }
        wait("no card", || home.status().filter(|s| s["card"] == "none" && s["why"].is_string()));
        // One from another display, as a terminal kept over a login has it.
        let mut c = home.program();
        c.args(["pet", "stay", "--login"]).env("DISPLAY", ":72");
        c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
        let mut asked = c.spawn().expect("starts");
        home.pids.borrow_mut().push(asked.id());
        wait("it is told that one is here", || {
            let now = home.status();
            assert!(now.is_some_and(|s| s["pid"] == first["pid"]), "it went, on the caller's word");
            asked.try_wait().expect("asked").map(drop)
        });
        let mut said = String::new();
        asked.stdout.take().expect("its words").read_to_string(&mut said).expect("read");
        assert!(said.contains("here already"), "{said}");
        let there = home.status().expect("there");
        assert_eq!((&there["pid"], &there["driver"]), (&first["pid"], &json!(true)), "{there}");
        assert_eq!(home.logged("another desktop"), 0);
    });
    work.await.expect("the test");
}

#[test]
fn killed_it_leaves_no_card_behind_and_the_next_one_comes_all_the_same() {
    let home = Home::new(json!({}));
    let there = home.stays(&[]);
    let card = wait("its card", || home.cards().first().copied());
    assert!(signal(there["pid"].as_u64().expect("pid") as u32, "KILL"));
    // Its card's input ends with it, and so does the card.
    wait("its card ends with it", || gone(card).then_some(()));
    assert!(home.data().join("pet.instance").exists(), "its file is left, and names nobody");
    assert!(home.status().is_none());
    let again = home.stays(&[]);
    assert_ne!(again["pid"], there["pid"]);
    wait("a card of its own", || (home.cards().len() == 2).then_some(()));
}

#[tokio::test(flavor = "multi_thread")]
async fn its_session_killed_leaves_it_there_with_nothing_at_work() {
    let gateway = writer().await;
    let uri = gateway.uri();
    let work = tokio::task::spawn_blocking(move || {
        let home = Home::new(json!({}));
        let (there, _job) = home.asks(&uri);
        let pid = there["pid"].as_u64().expect("pid");
        let its = wait("two of its own", || Some(children(pid)).filter(|c| c.len() == 2));
        let session = *its.iter().find(|p| !home.cards().contains(p)).expect("its session");
        assert!(signal(session, "KILL"));
        let now = wait("it knows", || home.status().filter(|s| s["driver"] == false && s["state"] == "idle"));
        assert_eq!((&now["pid"], &now["card"]), (&there["pid"], &json!("shown")));
        // The card is told that nothing of its own waits any more.
        wait("the card knows", || {
            let last = home.told("told").into_iter().rev().find(|m| m["type"] == "jobs")?;
            last["items"].as_array().is_some_and(Vec::is_empty).then_some(())
        });
        assert!(!home.own().join("made.txt").exists());
        home
    });
    work.await.expect("done");
}

#[test]
fn the_driver_goes_when_its_work_is_done_and_the_card_when_it_is_hidden() {
    let home = Home::new(json!({}));
    home.stays(&[("CODE_ARENA_PET_SOON", "1")]);
    wait("its card", || home.cards().first().copied());
    // It starts for a word of the quick chat, and is gone a moment later: nothing is at work in it.
    home.card_says(&json!({"type": "pet_history", "key": "h"}));
    wait("a driver came", || home.told("told").iter().any(|m| m["type"] == "card_folder").then_some(()));
    wait("and went", || home.status().filter(|s| s["driver"] == false));
}
