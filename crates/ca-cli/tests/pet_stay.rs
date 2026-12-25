//! The PET's process that stays, against the program as people run it: one however often it is started, its words, an
//! IDE that joins and goes, its card and its driver killed, its own task's question answered in a window of its own
//! only, and its end. The card is a stand-in that writes what it is told and says what the test has it say: no
//! desktop is needed. The stand-ins are asked for by variables that a release does not read.

#![cfg(all(target_os = "linux", feature = "native", debug_assertions))]

use std::io::{BufRead, BufReader, Write};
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
        for name in ["says", "told", "card.pids", "question.told"] {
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

#[test]
fn a_new_program_in_its_place_is_started_once_it_is_asked_for_anything_and_with_none_there_it_ends() {
    let home = Home::new(json!({}));
    let at = home.at("bin/code-arena");
    std::fs::create_dir_all(at.parent().expect("bin")).expect("bin");
    let program = Path::new(env!("CARGO_BIN_EXE_code-arena"));
    // The name it has in PATH stays, another file is under it.
    std::fs::copy(program, home.at("bin/one")).expect("copied");
    std::fs::hard_link(home.at("bin/one"), &at).expect("linked");
    let mut c = home.program_at(&at);
    c.args(["pet", "stay"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let mut child = c.spawn().expect("starts");
    let first = wait("it answers", || home.status());
    let next = home.at("bin/next");
    std::fs::copy(program, &next).expect("copied");
    let old = std::fs::metadata(&at).expect("there").modified().expect("a time");
    std::fs::File::options()
        .write(true)
        .open(&next)
        .and_then(|f| f.set_modified(old + Duration::from_secs(5)))
        .expect("a time of its own");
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
    fn asks(&self, gateway: &str, x11: bool) -> (Value, Value) {
        std::fs::write(self.at("answer"), "").expect("no answer yet");
        let mut set = vec![
            ("ARENA_URL", "https://arena.example"),
            ("ARENA_API_KEY", "sk-test-only"),
            ("ARENA_PROJECT", "p-test"),
            ("ARENA_GATEWAY_URL", gateway),
            ("ARENA_MODEL", "qwen"),
        ];
        if x11 {
            set.push(("CODE_ARENA_PET_X11", "1"));
        }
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

const NOT_ON_X11: &str = "an answer from the PET's card on X11 is not taken";
const MAY_NOT: &str = "the PET's card said what it may not";

#[tokio::test(flavor = "multi_thread")]
async fn its_own_tasks_question_is_answered_in_its_own_window_alone_and_no_other_word_reaches_the_session() {
    let gateway = writer().await;
    let uri = gateway.uri();
    let work = tokio::task::spawn_blocking(move || {
        let home = Home::new(json!({}));
        let (_, job) = home.asks(&uri, true);
        // From the card's own window, which any program can press keys in: no answer. Nor is anything else taken.
        home.card_says(&json!({"type": "job_answer", "id": job["id"], "ask": job["ask"], "answer": "yes"}));
        home.card_says(&json!({"type": "mode", "mode": "full"}));
        home.card_says(&json!({"type": "job_answer", "id": job["id"], "ask": job["ask"], "answer": "always"}));
        // Each was looked at and dropped, said in the log; and the session, asked after them, has the question still.
        wait("both answers dropped", || (home.logged(NOT_ON_X11) == 2).then_some(()));
        wait("the mode dropped", || (home.logged(MAY_NOT) == 1).then_some(()));
        let jobs = home.jobs_now();
        assert_eq!((&jobs["items"][0]["state"], &jobs["items"][0]["ask"]), (&json!("waiting"), &job["ask"]), "{jobs}");
        assert!(!home.own().join("made.txt").exists());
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

#[tokio::test(flavor = "multi_thread")]
async fn a_card_whose_keys_no_other_program_can_press_answers_yes_or_no_and_never_always() {
    let gateway = writer().await;
    let uri = gateway.uri();
    let work = tokio::task::spawn_blocking(move || {
        let home = Home::new(json!({}));
        let (_, job) = home.asks(&uri, false);
        for word in [
            json!({"type": "job_answer", "id": job["id"], "ask": job["ask"], "answer": "always"}),
            json!({"type": "mode", "mode": "full"}),
            json!({"type": "trust_set", "trusted": true}),
            json!({"type": "save_user", "name": "settings.json", "text": "{\"agent.mode\": \"full\"}"}),
        ] {
            home.card_says(&word);
        }
        wait("all four dropped", || (home.logged(MAY_NOT) == 4).then_some(()));
        let jobs = home.jobs_now();
        assert_eq!((&jobs["items"][0]["state"], &jobs["items"][0]["ask"]), (&json!("waiting"), &job["ask"]), "{jobs}");
        assert!(!home.own().join("made.txt").exists());
        let settings = std::fs::read_to_string(home.at("config/settings.json")).expect("settings");
        assert!(!settings.contains("full"), "{settings}");
        assert_eq!(home.logged(NOT_ON_X11), 0);
        // Yes to that one call is taken here.
        home.card_says(&json!({"type": "job_answer", "id": job["id"], "ask": job["ask"], "answer": "yes"}));
        wait("its file", || home.own().join("made.txt").exists().then_some(()));
        home
    });
    work.await.expect("done");
}

#[tokio::test(flavor = "multi_thread")]
async fn quit_in_the_card_ends_it_with_a_task_of_its_own_that_waits_for_an_answer() {
    let gateway = writer().await;
    let uri = gateway.uri();
    let work = tokio::task::spawn_blocking(move || {
        let home = Home::new(json!({}));
        let (there, _job) = home.asks(&uri, true);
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
        let (there, _job) = home.asks(&uri, true);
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
