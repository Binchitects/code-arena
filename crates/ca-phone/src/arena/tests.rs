//! Arena's chats against the stand-in Arena: words that go on a chat, and everything that may come in between. The page's
//! lines are given to [`page`] itself, as the list that says which row goes through Arena is another part's work.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::signin::Account;
use super::{Arena, Place, Times};
use crate::folder::Wall;
use crate::keep::{Keep, Stage};
use crate::words::arena as words;
use crate::{Calls, Core, Folder, Key, Setup, Shell, Zeroizing};

#[path = "../../tests/stand_in/arena.rs"]
mod stand_in;
use stand_in::{Arena as StandIn, Piece, WAIT};

const KEY: &str = "sk-a-mark-that-is-in-no-file";

/// The shell: what it was told, and a keystore that turns every byte round.
#[derive(Default)]
struct Screen {
    told: Mutex<Told>,
    came: Condvar,
    calls: OnceLock<Weak<Calls>>,
}

#[derive(Default)]
struct Told {
    page: Vec<Value>,
    shell: Vec<Value>,
}

impl Shell for Screen {
    fn to_page(&self, lines: &str) {
        let mut told = self.told.lock().unwrap_or_else(PoisonError::into_inner);
        told.page.extend(lines.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()));
        self.came.notify_all();
    }
    fn to_shell(&self, line: &str) {
        let mut told = self.told.lock().unwrap_or_else(PoisonError::into_inner);
        told.shell.push(serde_json::from_str(line).unwrap());
        self.came.notify_all();
    }
    fn sign(&self, _: u64, _: Key, _: u64, _: &[u8]) {}
    fn wrap(&self, ask: u64, _: bool, bytes: &[u8]) {
        if let Some(calls) = self.calls.get().and_then(Weak::upgrade) {
            calls.given(ask, Some(Zeroizing::new(bytes.iter().map(|b| !b).collect())), "");
        }
    }
}

/// The engine's parts without its two ways in, signed in to a stand-in.
struct Phone {
    core: Arc<Core>,
    screen: Arc<Screen>,
    runtime: Option<tokio::runtime::Runtime>,
}

impl Drop for Phone {
    /// As a kill: nothing is waited for, and nothing more is written.
    fn drop(&mut self) {
        if let Some(r) = self.runtime.take() {
            r.shutdown_timeout(WAIT);
        }
        self.core.calls.stop();
    }
}

fn soon() -> Times {
    let ms = Duration::from_millis;
    Times {
        let_go: Duration::from_secs(300),
        person: WAIT,
        keep: ms(10),
        draft: ms(20),
        renew: ms(50),
        again: ms(20),
        look: Duration::from_secs(300),
        together: ms(20),
    }
}

fn phone(folder: &Path, arena: &StandIn) -> Phone {
    phone_with(folder, arena, soon())
}

fn phone_with(folder: &Path, arena: &StandIn, times: Times) -> Phone {
    if !arena.world().keys.iter().any(|k| k.key == KEY) {
        arena.give_key("own", KEY);
    }
    phone_at(folder, arena.at, times)
}

/// One signed in to the stand-in at `at`, which may be another process'.
fn phone_at(folder: &Path, at: std::net::SocketAddr, times: Times) -> Phone {
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let screen = Arc::new(Screen::default());
    let calls = Calls::start(screen.clone(), || {});
    calls.begun().unwrap();
    let _ = screen.calls.set(Arc::downgrade(&calls));
    let own = Folder::new(folder.to_path_buf());
    let core = Arc::new(Core {
        setup: Setup {
            folder: folder.to_path_buf(),
            certs: Vec::new(),
            name: "Pixel 8".into(),
            app: "2.13.0".into(),
            android: "16".into(),
        },
        clock: Arc::new(Wall),
        calls,
        keep: Keep::start(own.kept(), || {}).unwrap(),
        folder: own,
        line: Default::default(),
        list: Default::default(),
        arena: Arena { times, ..Default::default() },
        runtime: runtime.handle().clone(),
        inner: Weak::new(),
        roots: OnceLock::new(),
        dropped: Default::default(),
    });
    let place = Place {
        url: format!("https://{}:{}", stand_in::NAME, at.port()),
        gateway: format!("https://gateway.{}:{}", stand_in::NAME, at.port()),
        address: Some(at.ip()),
        ca: Some(stand_in::pem("ca.pem")),
        ..Place::default()
    };
    let closed = KEY.bytes().map(|b| !b).collect();
    let account = Account { place, user: Some(stand_in::USER.into()), key_name: None, closed };
    runtime.block_on(super::signin::write(&core, &account)).unwrap();
    Phone { core, screen, runtime: Some(runtime) }
}

impl Phone {
    fn wait_for<T>(&self, work: impl Future<Output = T>) -> T {
        self.runtime.as_ref().unwrap().block_on(work)
    }

    /// A line of the page's.
    fn say(&self, m: Value) {
        self.wait_for(super::page(&self.core, &m));
    }

    fn shell(&self, m: Value) {
        self.wait_for(super::shell(&self.core, &m));
    }

    /// How many lines the page has until now: what comes is looked for after them.
    fn now(&self) -> usize {
        self.screen.told.lock().unwrap_or_else(PoisonError::into_inner).page.len()
    }

    fn since(&self, from: usize) -> Vec<Value> {
        self.screen.told.lock().unwrap_or_else(PoisonError::into_inner).page[from..].to_vec()
    }

    /// The first line for the page after `from` that `is` holds for, waited for.
    fn page(&self, from: usize, is: impl Fn(&Value) -> bool) -> Value {
        let until = Instant::now() + WAIT;
        let mut told = self.screen.told.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(m) = told.page[from..].iter().find(|m| is(m)) {
                return m.clone();
            }
            let left = until.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "it did not come: {:#?}", &told.page[from..]);
            told = self.screen.came.wait_timeout(told, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    fn state(&self, from: usize, state: &str) -> Value {
        self.page(from, |m| m["type"] == "arena_state" && m["state"] == state)
    }

    fn send(&self, chat: &str, key: &str, text: &str) {
        self.say(json!({"type": "phone_send", "row": format!("c:{chat}"), "text": text, "key": key, "when": "after"}));
    }

    fn about(&self, chat: &str, what: &str) {
        self.say(json!({"type": what, "row": format!("c:{chat}")}));
    }

    /// The list asked for, as the list's part does when it is opened.
    fn look(&self) {
        self.wait_for(super::chats::look(&self.core)).unwrap();
    }

    fn answers(&self) -> Vec<(Stage, String)> {
        self.wait_for(self.core.keep.answers()).unwrap().into_iter().map(|a| (a.stage, a.text)).collect()
    }

    fn waiting(&self, chat: &str) -> (Option<String>, Vec<String>) {
        let q = self.wait_for(self.core.keep.queue(&format!("c:{chat}"))).unwrap();
        (q.held, q.items.into_iter().map(|w| w.text).collect())
    }
}

fn is(name: &'static str) -> impl Fn(&Value) -> bool {
    move |m| m["type"] == name
}

fn says(arena: &StandIn, chat: &str) -> Vec<String> {
    arena.world().chat(chat).says().into_iter().map(|(role, text)| format!("{role}: {text}")).collect()
}

fn text(t: &str) -> Piece {
    Piece::Text(t.into())
}

/// One chat with a question and its answer.
fn begun() -> (tempfile::TempDir, StandIn, String) {
    let arena = StandIn::new();
    let chat = arena.give_chat("The basket", &[("user", "Why?"), ("assistant", "Because.")]);
    (tempfile::tempdir().unwrap(), arena, chat)
}

// ---- a message and its answer ----

#[test]
fn a_chat_is_gone_on_with_and_arena_has_both_once() {
    let (dir, arena, chat) = begun();
    let p = phone(dir.path(), &arena);
    arena.answer(vec![Piece::Thinking("hm".into()), text("It is "), Piece::Wait, text("so.")]);
    p.send(&chat, "k1", "And now?");
    let start = p.page(0, is("turn_start"));
    p.page(0, |m| m["type"] == "text" && m["delta"] == "It is ");
    // The answer as it stands, for Arena's own page.
    arena.wait("a draft", |w| w.chat(&chat).draft.clone().filter(|d| d == "It is "));
    assert!(arena.world().chat(&chat).is_held());
    assert_eq!(p.screen.told.lock().unwrap().shell.last().unwrap()["text"], words::NOTICE);
    arena.go();
    let end = p.page(0, is("turn_end"));
    assert_eq!((&end["ok"], &end["usage"]["output"]), (&json!(true), &json!(4)));
    p.state(0, "idle");
    assert_eq!(says(&arena, &chat), ["user: Why?", "assistant: Because.", "user: And now?", "assistant: It is so."]);
    // Taken before it was said, and said in this order.
    let order: Vec<String> = p.since(0).iter().map(|m| m["type"].as_str().unwrap().to_string()).collect();
    let at = |name: &str| order.iter().position(|n| n == name).unwrap();
    assert!(at("took") < at("user") && at("user") < at("turn_start") && at("turn_start") < at("thought"), "{order:?}");
    assert!(at("thought") < at("text") && at("text") < at("turn_end"), "{order:?}");
    assert_eq!(start["row"], format!("c:{chat}"));
    let w = arena.world();
    let c = w.chat(&chat);
    assert!(!c.is_held(), "the turn is let go");
    let path = c.path();
    assert!(path[2].reference.as_ref().unwrap().ends_with(":k1"));
    assert_eq!(path[3].reference.clone().unwrap(), format!("{}:a", path[2].reference.as_ref().unwrap()));
    assert_eq!(path[3].model.as_deref(), Some("qwen3"));
    let asked = w.asked.iter().find(|a| a.is("POST /v1/chat/completions")).unwrap();
    assert!(asked.body.get("tools").is_none_or(Value::is_null), "no tool is offered from a phone");
    let roles: Vec<&str> =
        asked.body["messages"].as_array().unwrap().iter().map(|m| m["role"].as_str().unwrap()).collect();
    assert_eq!(roles, ["system", "user", "assistant", "user"]);
    drop(w);
    // Nothing of it is kept for later.
    assert_eq!((p.answers(), p.waiting(&chat)), (vec![], (None, vec![])));
    // The key is in no line and no file.
    let told = p.screen.told.lock().unwrap_or_else(PoisonError::into_inner);
    let told = format!("{:?}{:?}", told.page, told.shell);
    assert!(!told.contains(KEY), "{told}");
    for f in std::fs::read_dir(dir.path()).unwrap().map(|f| f.unwrap().path()) {
        let bytes = std::fs::read(&f).unwrap();
        assert!(!bytes.windows(KEY.len()).any(|w| w == KEY.as_bytes()), "{}", f.display());
    }
}

#[test]
fn words_said_twice_are_there_once() {
    let (dir, arena, chat) = begun();
    let p = phone(dir.path(), &arena);
    p.send(&chat, "k1", "And now?");
    p.state(0, "idle");
    let from = p.now();
    p.send(&chat, "k1", "And now?");
    assert_eq!(p.page(from, is("took"))["key"], "k1");
    // What came after it would be told before this.
    p.about(&chat, "state");
    p.page(from, is("state"));
    assert!(p.since(from).iter().all(|m| m["type"] != "turn_start"), "{:?}", p.since(from));
    assert_eq!((says(&arena, &chat).len(), arena.count("POST /messages")), (4, 2));
}

#[test]
fn what_is_new_in_arena_is_taken_in_before_the_question_is_added() {
    let (dir, arena, chat) = begun();
    let p = phone(dir.path(), &arena);
    p.say(json!({"type": "phone_follow", "row": format!("c:{chat}"), "n": 1}));
    p.page(0, is("state"));
    arena.write(
        &chat,
        &[json!({"role": "user", "content": "From the web"}), json!({"role": "assistant", "content": "Yes."})],
    );
    // Arena says that nothing is new: only the append finds out.
    let stamp = json!({"unchanged": true, "stamp": "old"});
    arena.instead(&format!("GET /chats/{chat}"), 1, 200, &[], &stamp);
    p.send(&chat, "k1", "And now?");
    p.page(0, is("turn_end"));
    let all = ["user: Why?", "assistant: Because.", "user: From the web", "assistant: Yes.", "user: And now?"];
    assert_eq!(says(&arena, &chat)[..5], all);
    assert_eq!(says(&arena, &chat).len(), 6);
    let w = arena.world();
    let asked = w.asked.iter().find(|a| a.is("POST /v1/chat/completions")).unwrap();
    assert!(asked.body.to_string().contains("From the web"), "the model reads what was new");
    assert!(w.asked.iter().all(|a| a.body.get("branch").is_none_or(|b| b != true)));
}

#[test]
fn an_answer_whose_chat_went_on_stays_beside_it() {
    let (dir, arena, chat) = begun();
    let p = phone(dir.path(), &arena);
    arena.answer(vec![text("Mine"), Piece::Wait]);
    p.send(&chat, "k1", "And now?");
    p.page(0, is("text"));
    arena.write(&chat, &[json!({"role": "user", "content": "Another"})]);
    arena.go();
    let state = p.state(0, "beside");
    assert_eq!((&state["text"], &state["write"]), (&json!(words::BESIDE), &json!(true)));
    assert_eq!(says(&arena, &chat).last().unwrap(), "user: Another");
    assert!(arena.world().asked.iter().all(|a| a.body.get("branch").is_none_or(|b| b != true)));
    assert_eq!(p.answers(), [(Stage::Beside, "Mine".to_string())]);
    // It is still there after a kill, and shown after what Arena has.
    drop(p);
    let p = phone(dir.path(), &arena);
    p.about(&chat, "state");
    let m = p.page(0, is("state"));
    assert_eq!(m["messages"].as_array().unwrap().last().unwrap()["text"], "Mine");
}

#[test]
fn nothing_is_added_while_a_computer_works_in_the_chat() {
    let (dir, arena, chat) = begun();
    let p = phone(dir.path(), &arena);
    arena.hold(&chat, true);
    // Nobody has told the phone yet.
    p.send(&chat, "k1", "And now?");
    let held = p.state(0, "held");
    assert_eq!((&held["write"], &held["text"]), (&json!(false), &json!("A computer works in this chat.")));
    assert_eq!(arena.count("POST /messages") + arena.count("POST /turn"), 0);
    // The words are still here; others are refused with the reason, and "again" is too.
    assert_eq!(p.waiting(&chat).1, ["And now?"]);
    p.send(&chat, "k2", "Hello?");
    assert_eq!(p.page(0, is("refused"))["key"], "k2");
    p.about(&chat, "arena_again");
    p.page(0, is("app_note"));
    // The computer is done: nothing goes off by itself.
    let from = p.now();
    arena.hold(&chat, false);
    p.look();
    p.state(from, "not_sent");
    assert_eq!(arena.count("POST /messages"), 0);
    p.about(&chat, "arena_again");
    p.page(from, is("turn_end"));
    assert_eq!(says(&arena, &chat)[2..], ["user: And now?", "assistant: Yes, gladly."]);
}

#[test]
fn a_list_from_before_this_phone_let_go_tells_of_no_computer() {
    let (dir, arena, chat) = begun();
    let p = phone(dir.path(), &arena);
    let told = |held: bool| {
        vec![
            ca_arena::chats::ChatItem::lenient(&json!({"id": chat, "title": "The basket", "codeArena": held})).unwrap(),
        ]
    };
    p.wait_for(super::chats::hold(&p.core, &chat, true));
    let before = super::chats::ours(&p.core);
    assert_eq!(before, [chat.as_str()]);
    // Arena said it as this phone still held the chat; it is read after the phone let go.
    p.wait_for(super::chats::hold(&p.core, &chat, false));
    super::chats::note_holders(&p.core, &told(true), &before);
    p.about(&chat, "state");
    assert_eq!(p.page(0, |m| m["type"] == "arena_state")["state"], "idle");
    // The next list still tells of a hold: that one is a computer's.
    super::chats::note_holders(&p.core, &told(true), &super::chats::ours(&p.core));
    p.state(0, "held");
}

#[test]
fn an_answer_of_arenas_page_is_waited_for_by_nobody() {
    let (dir, arena, chat) = begun();
    let p = phone(dir.path(), &arena);
    p.about(&chat, "state");
    p.page(0, is("state"));
    let set = |on: bool| arena.world().chats.iter_mut().for_each(|c| c.answering = on);
    set(true);
    p.send(&chat, "k1", "And now?");
    assert_eq!(p.state(0, "not_sent")["text"], words::ON_THE_WEB);
    assert_eq!(says(&arena, &chat).len(), 2);
    set(false);
    p.about(&chat, "arena_again");
    p.page(0, is("turn_end"));
    assert_eq!(says(&arena, &chat).len(), 4);
}

// ---- a cut ----

#[test]
fn a_cut_in_mid_answer_is_taken_up_without_a_double() {
    let (dir, arena, chat) = begun();
    let p = phone(dir.path(), &arena);
    arena.answer(vec![text("Half of"), Piece::Cut]);
    p.send(&chat, "k1", "And now?");
    let cut = p.state(0, "cut");
    assert_eq!((&cut["write"], &cut["again"], &cut["keep"]), (&json!(false), &json!(true), &json!(true)));
    assert_eq!(p.page(0, is("turn_end"))["ok"], false);
    assert_eq!(says(&arena, &chat).len(), 3);
    assert_eq!(p.answers(), [(Stage::Answering, "Half of".to_string())]);
    // First the person says what becomes of the part.
    p.send(&chat, "k2", "More");
    assert_eq!(p.page(0, is("refused"))["reason"], words::CUT);
    let from = p.now();
    p.about(&chat, "arena_again");
    p.state(from, "idle");
    assert_eq!(says(&arena, &chat)[2..], ["user: And now?", "assistant: Yes, gladly."]);
    assert_eq!(p.answers(), []);
}

#[test]
fn a_part_is_kept_as_the_answer_when_the_person_says_so() {
    let (dir, arena, chat) = begun();
    let p = phone(dir.path(), &arena);
    for (key, end) in [("k1", Piece::Cut), ("k2", Piece::Ends), ("k3", Piece::Fails("sorry".into()))] {
        let from = p.now();
        arena.answer(vec![text("Half of"), end]);
        p.send(&chat, key, "And now?");
        p.state(from, "cut");
        p.about(&chat, "arena_keep");
        p.state(from, "idle");
    }
    let w = arena.world();
    let path = w.chat(&chat).path();
    assert_eq!(path.len(), 8);
    for m in [path[3], path[5], path[7]] {
        assert_eq!((m.content.as_str(), m.status.as_deref()), ("Half of", Some("stopped")));
    }
}

#[test]
fn a_question_whose_sending_was_lost_on_the_way_is_there_once() {
    let (dir, arena, chat) = begun();
    let p = phone(dir.path(), &arena);
    arena.lose("POST /messages");
    p.send(&chat, "k1", "And now?");
    assert_eq!(p.state(0, "not_sent")["text"], words::MAYBE_SENT);
    let from = p.now();
    p.about(&chat, "arena_again");
    p.page(from, is("turn_end"));
    assert_eq!(says(&arena, &chat)[2..], ["user: And now?", "assistant: Yes, gladly."]);
}

#[test]
fn an_answer_whose_adding_was_lost_on_the_way_is_there_once() {
    let (dir, arena, chat) = begun();
    let p = phone(dir.path(), &arena);
    arena.answer(vec![text("Whole"), Piece::Wait]);
    p.send(&chat, "k1", "And now?");
    p.page(0, is("text"));
    arena.lose("POST /messages");
    arena.go();
    p.state(0, "idle");
    assert_eq!(says(&arena, &chat)[2..], ["user: And now?", "assistant: Whole"]);
    assert_eq!(p.answers(), []);
}

#[test]
fn an_answer_arena_did_not_take_is_added_when_it_answers_again() {
    let (dir, arena, chat) = begun();
    let p = phone(dir.path(), &arena);
    arena.answer(vec![text("Whole"), Piece::Wait]);
    p.send(&chat, "k1", "And now?");
    p.page(0, is("text"));
    arena.drop_line("POST /messages", 100);
    arena.go();
    let state = p.state(0, "beside");
    assert_eq!((&state["text"], &state["write"]), (&json!(words::NOT_ADDED), &json!(false)));
    assert_eq!(p.answers(), [(Stage::Answered, "Whole".to_string())]);
    p.send(&chat, "k2", "More");
    assert_eq!(p.page(0, is("refused"))["reason"], words::NOT_ADDED);
    arena.well();
    let from = p.now();
    p.shell(json!({"type": "shell_network", "up": true}));
    p.state(from, "idle");
    assert_eq!(says(&arena, &chat)[2..], ["user: And now?", "assistant: Whole"]);
    assert_eq!(p.answers(), []);
}

// ---- a kill ----

const HERE: &str = "== the child is there";

/// The child of [`Child`]: a phone that sends its words to the parent's Arena, and is killed by it.
#[test]
#[ignore = "run by the tests below, which kill it"]
fn child() {
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    // Somebody runs the ignored tests by hand: there is no parent.
    let Ok(told) = serde_json::from_str::<Value>(&line) else { return };
    let text = |k: &str| told[k].as_str().unwrap().to_string();
    let p = phone_at(Path::new(&text("folder")), text("at").parse().unwrap(), soon());
    p.send(&text("chat"), "k1", "And now?");
    if let Some(part) = told["part"].as_str() {
        p.page(0, is("text"));
        p.send(&text("chat"), "k2", "And then?");
        let until = Instant::now() + WAIT;
        while p.answers() != [(Stage::Answering, part.to_string())] {
            assert!(Instant::now() < until, "the part is not kept: {:?}", p.answers());
            std::thread::sleep(Duration::from_millis(5));
        }
        println!("\n{HERE}");
    }
    // Until it is killed, or its parent ends.
    let _ = std::io::stdin().read_line(&mut line);
}

/// This program once more as the engine's own process, to be ended by the system without a word.
struct Child(std::process::Child);

impl Child {
    /// `part`: it says that it is there once this much of an answer is on its disk.
    fn new(folder: &Path, arena: &StandIn, chat: &str, part: Option<&str>) -> Child {
        use std::io::Write as _;
        use std::process::Stdio;
        arena.give_key("own", KEY);
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "arena::tests::child", "--ignored", "--nocapture", "--test-threads=1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let told = json!({"folder": folder, "at": arena.at.to_string(), "chat": chat, "part": part});
        writeln!(child.stdin.as_mut().unwrap(), "{told}").unwrap();
        Child(child)
    }

    /// It said that it is there. When it ends before, what it said is shown.
    fn is_there(&mut self) {
        use std::io::{BufRead as _, BufReader};
        let mut said = Vec::new();
        for line in BufReader::new(self.0.stdout.take().unwrap()).lines().map_while(Result::ok) {
            if line == HERE {
                return;
            }
            said.push(line);
        }
        panic!("the child ended before: {}", said.join("\n"));
    }

    fn kill(mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

/// The same phone, started again.
fn again(folder: &Path, arena: &StandIn) -> Phone {
    let p = phone(folder, arena);
    p.wait_for(super::begin(&p.core));
    p
}

#[test]
fn killed_in_mid_answer_the_part_is_there_and_nothing_is_sent_by_itself() {
    let (dir, arena, chat) = begun();
    arena.answer(vec![text("Half of"), Piece::Wait]);
    let mut child = Child::new(dir.path(), &arena, &chat, Some("Half of"));
    child.is_there();
    child.kill();
    assert!(arena.world().chat(&chat).is_held(), "nobody let go of the turn");
    let p = again(dir.path(), &arena);
    // The hold of before is this phone's own, and is let go.
    arena.wait("the turn let go", |w| (!w.chat(&chat).is_held()).then_some(()));
    p.look();
    let from = p.now();
    p.about(&chat, "state");
    let m = p.page(from, is("state"));
    assert_eq!(m["messages"].as_array().unwrap().last().unwrap()["text"], "Half of");
    assert_eq!((&m["queue"]["held"], &m["queued"][0]["text"]), (&json!("left"), &json!("And then?")));
    assert_eq!(p.state(from, "cut")["keep"], true);
    assert_eq!(says(&arena, &chat)[2..], ["user: And now?"]);
    p.about(&chat, "arena_again");
    p.state(from, "idle");
    // The answer is whole, and still the queue waits for the person: they were not here when it was held.
    assert_eq!(says(&arena, &chat)[2..], ["user: And now?", "assistant: Yes, gladly."]);
    p.about(&chat, "queue_continue");
    arena.wait("the next", |w| (w.chat(&chat).says().len() == 6).then_some(()));
    assert_eq!(says(&arena, &chat)[4..], ["user: And then?", "assistant: Yes, gladly."]);
}

#[test]
fn killed_with_a_question_on_its_way_arena_is_asked_whether_it_has_it() {
    for has_it in [true, false] {
        let (dir, arena, chat) = begun();
        arena.silent("POST /messages", has_it);
        let child = Child::new(dir.path(), &arena, &chat, None);
        arena.asked("POST /messages");
        child.kill();
        let p = again(dir.path(), &arena);
        let state = p.state(0, if has_it { "cut" } else { "not_sent" });
        assert_eq!((&state["again"], &state["write"]), (&json!(true), &json!(true)));
        assert_eq!(says(&arena, &chat).len(), if has_it { 3 } else { 2 });
        p.about(&chat, "arena_again");
        p.state(0, "idle");
        assert_eq!(says(&arena, &chat)[2..], ["user: And now?", "assistant: Yes, gladly."]);
    }
}

#[test]
fn killed_before_arena_said_that_it_has_the_answer_it_is_there_once() {
    for has_it in [true, false] {
        let (dir, arena, chat) = begun();
        arena.answer(vec![text("Whole"), Piece::Wait]);
        let child = Child::new(dir.path(), &arena, &chat, None);
        arena.asked("POST /v1/chat/completions");
        arena.silent("POST /messages", has_it);
        arena.go();
        arena.asked_times("POST /messages", 2);
        child.kill();
        assert_eq!(says(&arena, &chat).len(), if has_it { 4 } else { 3 });
        let p = again(dir.path(), &arena);
        // By itself, as nothing of it is the person's to say.
        p.state(0, "idle");
        assert_eq!(says(&arena, &chat)[2..], ["user: And now?", "assistant: Whole"]);
        assert_eq!(p.answers(), []);
    }
}

#[test]
fn a_part_that_arena_did_not_take_waits_for_the_persons_word() {
    let (dir, arena, chat) = begun();
    let p = phone(dir.path(), &arena);
    arena.answer(vec![text("Half of"), Piece::Wait]);
    p.send(&chat, "k1", "And now?");
    p.page(0, is("text"));
    arena.drop_line("POST /messages", 100);
    let at = p.page(0, is("turn_start"))["at"].clone();
    p.say(json!({"type": "phone_stop", "row": format!("c:{chat}"), "turn": at}));
    let cut = p.state(0, "cut");
    assert_eq!((&cut["text"], &cut["keep"]), (&json!(words::PART_NOT_ADDED), &json!(true)));
    arena.well();
    // The one that is kept is known as a part in Arena too, and is there once though the first answer to it is lost.
    arena.lose("POST /messages");
    let from = p.now();
    p.about(&chat, "arena_keep");
    p.state(from, "idle");
    assert_eq!(says(&arena, &chat)[2..], ["user: And now?", "assistant: Half of"]);
    assert_eq!(arena.world().chat(&chat).path()[3].status.as_deref(), Some("stopped"));
}

// ---- refusals ----

#[test]
fn no_credit_is_said_and_the_question_can_be_asked_again() {
    let (dir, arena, chat) = begun();
    let p = phone(dir.path(), &arena);
    let refusals = [
        ("credit", "You have used all your monthly credit, $20.00. It is renewed on 1 January.", words::NO_CREDIT),
        ("budget_exceeded", "Budget has been exceeded! Current cost: 10.02, Max budget: 10.0", words::NO_BUDGET),
    ];
    arena.gateway_refuses(1, 400, refusals[0].0, refusals[0].1);
    p.send(&chat, "k1", "And now?");
    let cut = p.state(0, "cut");
    assert_eq!((&cut["text"], &cut["write"], &cut["again"]), (&json!(refusals[0].2), &json!(true), &json!(true)));
    let from = p.now();
    arena.gateway_refuses(1, 400, refusals[1].0, refusals[1].1);
    p.about(&chat, "arena_again");
    assert_eq!(p.state(from, "cut")["text"], refusals[1].2);
    p.about(&chat, "arena_again");
    p.state(from, "idle");
    assert_eq!(says(&arena, &chat)[2..], ["user: And now?", "assistant: Yes, gladly."]);
}

#[test]
fn a_refused_key_is_said_and_not_tried_again_and_again() {
    let (dir, arena, chat) = begun();
    let p = phone_with(dir.path(), &arena, Times { look: Duration::from_millis(5), ..soon() });
    arena.world().keys.iter_mut().for_each(|k| k.revoked = true);
    p.wait_for(super::begin(&p.core));
    arena.asked("GET /chats?");
    p.send(&chat, "k1", "And now?");
    assert_eq!(p.state(0, "not_sent")["text"], words::KEY_REFUSED);
    p.page(0, |m| m["type"] == "queue");
    assert_eq!(p.waiting(&chat).1, ["And now?"]);
    // One look at the list, one before the words, one after them, and none again though it looks every 5 ms.
    arena.asked_times("GET /chats?", 3);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!((arena.count("GET /chats?"), arena.count("POST /messages")), (3, 0));
    // The person is told at the top, and it is not said that Arena is away.
    let stands = super::standing(&p.core);
    assert_eq!((super::wrong(&p.core), &stands.0["away"]), (Some(words::KEY_REFUSED), &Value::Null));
    assert_eq!((&stands.0["known"], &stands.0["refused"]), (&json!(true), &json!(true)));
    // Arena takes it once more: nothing of it is said any more.
    arena.world().keys.iter_mut().for_each(|k| k.revoked = false);
    p.say(json!({"type": "arena_models"}));
    p.page(0, |m| m["type"] == "arena_models" && m["models"].is_array());
    assert_eq!((super::wrong(&p.core), &super::standing(&p.core).0["refused"]), (None, &Value::Null));
}

/// The line to the computer has something to say before the sign-in was read: no page hears that nobody is signed in.
#[test]
fn nothing_is_said_of_arena_before_the_sign_in_was_read() {
    let (dir, arena, _) = begun();
    let p = phone(dir.path(), &arena);
    let from = p.now();
    crate::page::state(&p.core);
    p.wait_for(crate::page::known(&p.core));
    crate::page::state(&p.core);
    let first = p.page(from, |m| m["type"] == "app_state");
    assert_eq!((&first["arena"]["known"], &first["arena"]["unheard"]), (&json!(true), &json!(true)), "{first}");
}

#[test]
fn a_chat_that_was_deleted_keeps_the_words_here() {
    let (dir, arena, chat) = begun();
    let p = phone(dir.path(), &arena);
    arena.world().chats.clear();
    p.send(&chat, "k1", "And now?");
    assert_eq!(p.state(0, "not_sent")["text"], words::GONE);
    assert_eq!(p.waiting(&chat).1, ["And now?"]);
}

#[test]
fn with_arena_away_nothing_is_lost_and_nothing_goes_off_later() {
    let (dir, arena, chat) = begun();
    let p = phone(dir.path(), &arena);
    arena.drop_line("GET /", 1000);
    p.send(&chat, "k1", "And now?");
    assert_eq!(p.state(0, "not_sent")["text"], words::AWAY);
    assert_eq!(super::standing(&p.core).0["away"], true);
    arena.well();
    let from = p.now();
    p.shell(json!({"type": "shell_network", "up": true}));
    // It was asked whether the words are there, and they are not.
    p.state(from, "not_sent");
    assert_eq!(super::standing(&p.core).0["away"], Value::Null);
    assert_eq!((says(&arena, &chat).len(), p.waiting(&chat).1), (2, vec!["And now?".to_string()]));
}

// ---- the queue ----

#[test]
fn what_waits_goes_in_its_order_after_a_whole_answer() {
    let (dir, arena, chat) = begun();
    let p = phone(dir.path(), &arena);
    arena.answer(vec![text("One"), Piece::Wait]);
    p.send(&chat, "k1", "first");
    p.page(0, is("text"));
    for (key, text) in [("k2", "second"), ("k3", "third"), ("k4", "fourth"), ("k5", "fifth")] {
        p.send(&chat, key, text);
    }
    let row = format!("c:{chat}");
    let id = |text: &str| p.page(0, |m| m["type"] == "queued" && m["text"] == text)["id"].clone();
    p.say(json!({"type": "queue_move", "row": row, "id": id("fourth"), "before": id("second")}));
    p.say(json!({"type": "queue_edit", "row": row, "id": id("third"), "text": "third, changed"}));
    p.say(json!({"type": "queue_cancel", "row": row, "id": id("fifth")}));
    p.say(json!({"type": "queue_edit", "row": row, "id": id("fifth"), "text": "gone"}));
    assert_eq!(p.page(0, is("queue_error"))["reason"], words::WAITS_NO_MORE);
    assert_eq!(p.waiting(&chat).1, ["fourth", "second", "third, changed"]);
    arena.go();
    arena.wait("all of them", |w| (w.chat(&chat).says().len() == 10).then_some(()));
    let asked: Vec<String> = says(&arena, &chat).into_iter().filter(|m| m.starts_with("user")).collect();
    assert_eq!(asked[1..], ["user: first", "user: fourth", "user: second", "user: third, changed"]);
}

#[test]
fn after_a_stop_what_waits_is_held_until_the_person_goes_on() {
    let (dir, arena, chat) = begun();
    let p = phone(dir.path(), &arena);
    arena.answer(vec![text("One"), Piece::Wait]);
    p.send(&chat, "k1", "first");
    p.page(0, is("text"));
    p.send(&chat, "k2", "second");
    let row = format!("c:{chat}");
    let at = p.page(0, is("turn_start"))["at"].clone();
    // A Stop for another turn stops nothing.
    p.say(json!({"type": "phone_stop", "row": row, "turn": at.as_i64().unwrap() - 1}));
    assert!(p.since(0).iter().all(|m| m["type"] != "turn_end"));
    p.say(json!({"type": "phone_stop", "row": row, "turn": at}));
    let end = p.page(0, is("turn_end"));
    assert_eq!((&end["ok"], &end["stopped"]), (&json!(false), &json!(true)));
    let q = p.page(0, |m| m["type"] == "queue" && m["held"] == "stopped");
    assert_eq!(q["items"][0]["text"], "second");
    p.state(0, "idle");
    assert_eq!(says(&arena, &chat)[2..], ["user: first", "assistant: One"]);
    assert_eq!(arena.world().chat(&chat).path()[3].status.as_deref(), Some("stopped"));
    arena.wait("the gateway's line closed", |w| (w.hung_up > 0).then_some(()));
    assert_eq!(p.waiting(&chat), (Some("stopped".into()), vec!["second".into()]));
    p.say(json!({"type": "queue_continue", "row": row}));
    arena.wait("the second", |w| (w.chat(&chat).says().len() == 6).then_some(()));
}

#[test]
fn a_cut_holds_what_waits() {
    let (dir, arena, chat) = begun();
    let p = phone(dir.path(), &arena);
    arena.answer(vec![text("One"), Piece::Wait, Piece::Cut]);
    p.send(&chat, "k1", "first");
    p.page(0, is("text"));
    p.send(&chat, "k2", "second");
    arena.go();
    p.state(0, "cut");
    assert_eq!(p.waiting(&chat), (Some("failed".into()), vec!["second".into()]));
    // Going on waits for a word about the part.
    p.about(&chat, "queue_continue");
    assert_eq!(says(&arena, &chat).len(), 3);
    p.about(&chat, "arena_keep");
    arena.wait("the second", |w| (w.chat(&chat).says().len() == 6).then_some(()));
    assert_eq!(says(&arena, &chat)[3..5], ["assistant: One", "user: second"]);
}

// ---- a new chat ----

#[test]
fn a_new_chat_whose_making_was_lost_on_the_way_is_there_once() {
    let (dir, arena, _) = begun();
    let p = phone(dir.path(), &arena);
    let new = json!({"type": "arena_new", "n": 3, "key": "k9", "model": "deep", "text": "A plan for the week"});
    arena.lose("POST /chats");
    p.say(new.clone());
    let failed = p.page(0, is("arena_new"));
    assert!(failed["error"].is_string() && failed["row"].is_null(), "{failed}");
    let from = p.now();
    p.say(new.clone());
    let made = p.page(from, is("arena_new"));
    let chat = made["row"].as_str().unwrap().strip_prefix("c:").unwrap().to_string();
    p.page(from, is("turn_end"));
    {
        let w = arena.world();
        assert_eq!(w.chats.len(), 2);
        let c = w.chat(&chat);
        assert_eq!((c.place.as_deref(), c.model.as_deref()), (Some("Phone"), Some("deep")));
    }
    assert_eq!(says(&arena, &chat), ["user: A plan for the week", "assistant: Yes, gladly."]);
    // Asked for once more, it is said where it is.
    let from = p.now();
    p.say(new);
    assert_eq!(p.page(from, is("arena_new"))["row"], made["row"]);
    assert_eq!(p.answers(), []);
}

#[test]
fn the_models_of_the_person_come_with_the_one_chosen_last_first() {
    let (dir, arena, chat) = begun();
    let p = phone(dir.path(), &arena);
    p.say(json!({"type": "arena_models", "n": 1}));
    assert_eq!(p.page(0, |m| m["n"] == 1)["models"], json!([{"id": "qwen3"}, {"id": "deep"}]));
    p.say(json!({"type": "arena_model", "row": format!("c:{chat}"), "model": "deep"}));
    p.say(json!({"type": "arena_models", "n": 2}));
    assert_eq!(p.page(0, |m| m["n"] == 2)["models"][0]["id"], "deep");
    p.send(&chat, "k1", "And now?");
    assert_eq!(p.page(0, is("turn_end"))["model"], "deep");
    assert_eq!(arena.asked("POST /v1/chat/completions").body["model"], "deep");
}

// ---- reading ----

#[test]
fn a_long_chat_is_read_from_its_summary_and_its_beginning_only_when_asked_for() {
    let arena = StandIn::new();
    let words: Vec<(String, String)> = (0..600)
        .flat_map(|n| [("user".to_string(), format!("question {n}")), ("assistant".into(), format!("answer {n}"))])
        .collect();
    let all: Vec<(&str, &str)> = words.iter().map(|(r, t)| (r.as_str(), t.as_str())).collect();
    let chat = arena.give_chat("Long", &all);
    arena.summarize(&chat, 1099, "What was said until then.");
    let dir = tempfile::tempdir().unwrap();
    let p = phone(dir.path(), &arena);
    let page = |before: Option<&str>| p.wait_for(super::chats::thread(&p.core, &chat, before)).unwrap();
    let last = page(None);
    assert_eq!(last.messages.len(), 20);
    assert_eq!((&last.messages[0]["text"], &last.messages[19]["text"]), (&json!("question 590"), &json!("answer 599")));
    let given: usize = arena.count(&format!("GET /chats/{chat}"));
    assert_eq!(given, 2, "how long it is, and the hundred messages after the summary");
    // Backwards through the whole, without a gap or a double.
    let mut found: Vec<Value> = last.messages;
    let mut before = last.before;
    while let Some(b) = before {
        let mut p = page(Some(&b));
        assert!(!p.messages.is_empty());
        p.messages.append(&mut found);
        (found, before) = (p.messages, p.before);
    }
    let texts: Vec<&str> = found.iter().map(|m| m["text"].as_str().unwrap()).collect();
    assert_eq!(texts, words.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>());
    // The model reads the summary in place of what it covers.
    p.send(&chat, "k1", "And now?");
    p.page(0, is("turn_end"));
    let asked = arena.asked("POST /v1/chat/completions").body["messages"].clone();
    assert!(asked[0]["content"].as_str().unwrap().contains("What was said until then."));
    assert_eq!(asked[1]["content"], "question 550");
}

#[test]
fn a_call_of_the_computers_is_one_line_with_its_result() {
    let arena = StandIn::new();
    let chat = arena.give_chat("The basket", &[("user", "Look.")]);
    let calls = json!([{"id": "c1", "type": "function", "function": {"name": "read_file", "arguments": "{\"path\":\"a.py\"}"}}]);
    arena.write(
        &chat,
        &[
            json!({"role": "assistant", "content": "I look.", "toolCalls": calls}),
            json!({"role": "tool", "content": "x".repeat(40_000), "toolCallId": "c1", "name": "read_file"}),
            json!({"role": "assistant", "content": "It is so.", "status": "stopped"}),
        ],
    );
    let dir = tempfile::tempdir().unwrap();
    let p = phone(dir.path(), &arena);
    let page = p.wait_for(super::chats::thread(&p.core, &chat, None)).unwrap();
    assert_eq!(page.messages.len(), 3);
    let call = &page.messages[1]["tool_calls"][0];
    assert_eq!((&call["name"], &call["arguments"]["path"]), (&json!("read_file"), &json!("a.py")));
    assert_eq!((call["text"].as_str().unwrap().len(), &call["cut"]), (16 * 1024, &json!(true)));
    assert_eq!((&page.messages[1]["ended"], &page.messages[2]["ended"]), (&Value::Null, &json!("stopped")));
}

#[test]
fn what_another_says_in_the_chat_on_the_screen_comes_by_itself() {
    let (dir, arena, chat) = begun();
    let p = phone(dir.path(), &arena);
    p.wait_for(super::begin(&p.core));
    p.say(json!({"type": "phone_follow", "row": format!("c:{chat}"), "n": 1}));
    assert_eq!(p.page(0, is("phone_follow"))["write"], true);
    p.page(0, is("state"));
    arena.asked("GET /watch");
    let from = p.now();
    // The watch may be asked for and not listened to yet: what is written is written until it is heard.
    let until = Instant::now() + WAIT;
    while !p.since(from).iter().any(|m| m["type"] == "state") {
        assert!(Instant::now() < until, "it did not come");
        arena.write(&chat, &[json!({"role": "user", "content": "From the web"})]);
        std::thread::sleep(Duration::from_millis(100));
    }
    let m = p.page(from, is("state"));
    assert_eq!(m["messages"][2]["text"], "From the web");
    // Behind, nothing is listened to.
    p.shell(json!({"type": "shell_front", "front": false}));
    let until = Instant::now() + WAIT;
    while p.core.arena.state().looking {
        assert!(Instant::now() < until, "it still looks");
        std::thread::sleep(Duration::from_millis(5));
    }
}

// ---- the key ----

#[test]
fn the_key_is_let_go_after_a_while_and_when_the_app_locks() {
    let (dir, arena, chat) = begun();
    let p = phone_with(dir.path(), &arena, Times { let_go: Duration::from_millis(50), ..soon() });
    p.look();
    let until = Instant::now() + WAIT;
    while p.core.arena.is_open() {
        assert!(Instant::now() < until, "it is still held");
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(p);
    let p = phone(dir.path(), &arena);
    p.look();
    assert!(p.core.arena.is_open());
    p.shell(json!({"type": "shell_locked", "locked": true}));
    assert!(!p.core.arena.is_open());
    p.send(&chat, "k1", "And now?");
    assert_eq!(p.state(0, "not_sent")["text"], words::LOCKED);
    // An answer under way when it locks comes to its end, and then the key goes.
    p.shell(json!({"type": "shell_locked", "locked": false}));
    arena.answer(vec![text("Whole"), Piece::Wait]);
    let from = p.now();
    p.about(&chat, "arena_again");
    p.page(from, is("text"));
    p.shell(json!({"type": "shell_locked", "locked": true}));
    assert!(p.core.arena.is_open());
    arena.go();
    p.page(from, |m| m["type"] == "turn_end" && m["ok"] == true);
    let until = Instant::now() + WAIT;
    while p.core.arena.is_open() {
        assert!(Instant::now() < until, "it is still held");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(says(&arena, &chat)[2..], ["user: And now?", "assistant: Whole"]);
}

#[test]
fn signed_out_in_mid_answer_nothing_of_it_stays() {
    let (dir, arena, chat) = begun();
    let p = phone(dir.path(), &arena);
    arena.answer(vec![text("Half of"), Piece::Wait]);
    p.send(&chat, "k1", "And now?");
    p.page(0, is("text"));
    p.send(&chat, "k2", "And then?");
    p.wait_for(async { super::signin::forget(&p.core).await.await });
    arena.asked("POST /sign-out");
    arena.wait("the gateway's line closed", |w| (w.hung_up > 0).then_some(()));
    let until = Instant::now() + WAIT;
    while !(p.answers().is_empty() && p.waiting(&chat).1.is_empty()) || p.core.folder.arena().exists() {
        assert!(Instant::now() < until, "something stays: {:?} {:?}", p.answers(), p.waiting(&chat));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(says(&arena, &chat).len(), 3);
}

/// The settings' try makes the connection to both names and sends nothing: no request, no key.
#[test]
fn trying_a_connection_sends_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let arena = StandIn::new();
    let p = phone(dir.path(), &arena);
    let place = p.wait_for(super::signin::account(&p.core)).unwrap().place.clone();
    let sent = |w: &stand_in::World| (w.lines, w.bytes);
    let before = sent(&arena.world());
    let tried = |place: &Place| p.wait_for(super::connect::tried(&p.core, place));
    assert_eq!(tried(&place), Ok(()));
    let (name, no_ca) = (stand_in::NAME, Place { ca: None, ..place });
    assert_eq!(tried(&no_ca), Err(words::nobody_knows_it(name)));
    arena.wait("both names", |w| (w.lines == before.0 + 2).then_some(()));
    assert_eq!(arena.world().bytes, before.1);
}
