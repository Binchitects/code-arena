//! The engine's parts together, from outside: one stand-in shell, bare computers and the stand-in Arena at once. What
//! each part holds by itself is in `line.rs`, `arena.rs` and `killed.rs`; here is what they must agree on: which
//! computer is shown, what the page is told of Arena, what is kept of what was followed, and where the key is not.
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use ca_phone::wire::names::Way;
use ca_phone::words::arena as arena_words;
use ca_phone::{Clock, Engine, Key, Setup, Shell, Zeroizing};
use serde_json::{Value, json};

#[path = "stand_in/arena.rs"]
mod arena;
#[path = "stand_in/computer.rs"]
mod computer;
#[path = "stand_in/shell.rs"]
mod shell;
use arena::Arena;
use computer::Computer;
use shell::StandIn;

/// The Arena key of these tests: it is looked for wherever it must not be.
const MARK: &str = "sk-MARK-of-this-phone-0123456789";

/// Each look at it is a second later, so that what was read later is known to be later.
struct Ticks(AtomicI64);

impl Clock for Ticks {
    fn now(&self) -> i64 {
        self.0.fetch_add(1000, Ordering::SeqCst)
    }
}

/// The stand-in shell, and every line it was told as it came.
struct Hears {
    shell: Arc<StandIn>,
    all: Mutex<String>,
}

impl Shell for Hears {
    fn to_page(&self, lines: &str) {
        self.all.lock().unwrap_or_else(PoisonError::into_inner).push_str(lines);
        self.shell.to_page(lines);
    }
    fn to_shell(&self, line: &str) {
        self.all.lock().unwrap_or_else(PoisonError::into_inner).push_str(line);
        self.shell.to_shell(line);
    }
    fn sign(&self, ask: u64, key: Key, sheet: u64, text: &[u8]) {
        self.shell.sign(ask, key, sheet, text);
    }
    fn wrap(&self, ask: u64, open: bool, bytes: &[u8]) {
        self.shell.wrap(ask, open, bytes);
    }
}

struct Phone {
    engine: Arc<Engine>,
    shell: Arc<StandIn>,
    hears: Arc<Hears>,
    folder: Arc<tempfile::TempDir>,
    /// Where the stand-in keystore has the phone's two keys, so that it is the same phone after a start.
    keystore: Arc<tempfile::TempDir>,
    certs: Arc<tempfile::TempDir>,
}

/// A folder as Android's, with the CA of the stand-in Arena in it.
fn certs() -> Arc<tempfile::TempDir> {
    let certs = tempfile::tempdir().unwrap();
    std::fs::write(certs.path().join("5ed36f99.0"), arena::pem("ca.pem")).unwrap();
    Arc::new(certs)
}

impl Phone {
    fn new() -> Phone {
        Phone::on(Arc::new(tempfile::tempdir().unwrap()), Arc::new(tempfile::tempdir().unwrap()), certs())
    }

    /// An engine on this folder with this keystore, in front.
    fn on(folder: Arc<tempfile::TempDir>, keystore: Arc<tempfile::TempDir>, certs: Arc<tempfile::TempDir>) -> Phone {
        let shell = StandIn::kept(keystore.path());
        let setup: Setup = serde_json::from_value(json!({
            "folder": folder.path(), "certs": [certs.path()], "name": "Pixel 8", "app": "2.13.0", "android": "16",
        }))
        .unwrap();
        let hears = Arc::new(Hears { shell: shell.clone(), all: Mutex::default() });
        let clock = Arc::new(Ticks(AtomicI64::new(1_798_207_320_000)));
        let engine = Arc::new(Engine::start_with(setup, hears.clone(), clock).unwrap());
        shell.give_to(&engine);
        shell.say_keys(&engine);
        shell.front(&engine, true);
        Phone { engine, shell, hears, folder, keystore, certs }
    }

    /// The app is closed and opened: another engine on the same folder, with the same keystore.
    fn again(self) -> Phone {
        let Phone { engine, folder, keystore, certs, .. } = self;
        drop(engine);
        Phone::on(folder, keystore, certs)
    }

    fn page(&self, m: Value) {
        self.engine.page(m.to_string().as_bytes());
    }

    fn says(&self, m: Value, secret: Option<&str>) {
        self.engine.shell(m.to_string().as_bytes(), secret.map(|s| Zeroizing::new(s.as_bytes().to_vec())));
    }

    /// Reads a code and presses Allow on the sheet that asks.
    fn pairs(&self, computer: &Computer, lines: usize) {
        self.shell.forget();
        self.says(json!({"type": "shell_code", "text": computer.code()}), None);
        let sheet = self.shell.shell(is("show_sheet"))["sheet"].as_u64().unwrap();
        self.shell.press(&self.engine, sheet, "allow");
        computer.signed_in(lines);
        self.shown(computer);
    }

    /// The page is told that this computer is the one shown, and that it answers.
    fn shown(&self, computer: &Computer) -> Value {
        let id = computer.id();
        self.shell.page(move |m| {
            let all = m["computers"].as_array().into_iter().flatten();
            let shown: Vec<_> = all.filter(|c| c["shown"] == true).collect();
            m["type"] == "app_state" && m["computer"]["away"] == false && shown.len() == 1 && shown[0]["id"] == id
        })
    }

    /// Signed in to Arena with a pasted key.
    fn signs_in(&self, arena: &Arena) {
        arena.give_key("own", MARK);
        self.says(json!({"type": "shell_key", "url": arena.url(), "address": arena.at.ip()}), Some(MARK));
        let m = self.shell.shell(|m| m["type"] == "show_signin" && m["state"] != "working");
        assert_eq!(m["state"], "done", "{m}");
    }

    /// The first list for the page that holds this row.
    fn lists(&self, row: &str) -> Value {
        let row = row.to_string();
        self.shell.page(move |m| m["type"] == "phone_list" && rows(m).contains(&row))
    }

    /// Everything the engine wrote, as one.
    fn files(&self) -> Vec<u8> {
        let files = std::fs::read_dir(self.folder.path()).unwrap();
        files.filter_map(|f| std::fs::read(f.unwrap().path()).ok()).flatten().collect()
    }

    fn kept_of_arena(&self) -> bool {
        self.folder.path().join("arena.wrapped").exists()
    }

    fn heard(&self) -> String {
        self.hears.all.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

fn is(name: &'static str) -> impl Fn(&Value) -> bool {
    move |m| m["type"] == name
}

fn rows(m: &Value) -> Vec<String> {
    m["rows"].as_array().into_iter().flatten().filter_map(|r| r["row"].as_str().map(str::to_string)).collect()
}

fn holds(all: &[u8], part: &[u8]) -> bool {
    all.windows(part.len()).any(|w| w == part)
}

/// A computer's list with one session at rest.
fn list_of(session: &str, n: &Value) -> Value {
    json!({"type": "phone_list", "n": n, "part": "first", "at": 1_798_230_600_000_u64, "rows": [{
        "id": session, "kind": "chat", "state": "idle", "session": session, "title": format!("The chat {session}"),
        "folder": "/home/sara/shop", "updated": 1_798_230_360_000_u64, "follow": true, "write": true,
    }]})
}

/// The computer is asked for its list for the `nth` time, and tells this session.
fn tells(computer: &Computer, nth: usize, session: &str) {
    computer.heard_so_many(nth, is("phone_list"));
    let asked: Vec<Value> = computer.all().into_iter().map(|(_, m)| m).filter(is("phone_list")).collect();
    computer.say(list_of(session, &asked[nth - 1]["n"]));
}

fn examples(way: Way) -> Vec<Value> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ca-cli/tests/fixtures/phone");
    let mut out = Vec::new();
    for f in std::fs::read_dir(folder).unwrap() {
        let path = f.unwrap().path();
        if path.extension().is_some_and(|x| x == "jsonl") {
            let text = std::fs::read_to_string(path).unwrap();
            let lines = text.lines().map(|l| serde_json::from_str::<Value>(l).unwrap());
            out.extend(lines.filter(|v| v["way"] == way.name()).map(|v| v["m"].clone()));
        }
    }
    assert!(!out.is_empty());
    out
}

// ---- which computer is shown ----

/// The line and the list are of one computer. The person chose A; then the code with B's present addresses is read:
/// the line goes to B, and B's rows are what the page gets, not A's as they were kept.
#[test]
fn the_rows_are_those_of_the_computer_the_line_goes_to() {
    let (a, b) = (Computer::start(), Computer::other(([127, 0, 0, 1], 0).into()));
    let p = Phone::new();
    p.pairs(&a, 1);
    p.page(json!({"type": "page_ready"}));
    tells(&a, 1, "a1");
    p.lists("s:a1");
    p.pairs(&b, 1);
    tells(&b, 1, "b1");
    p.lists("s:b1");
    // The person chooses A again.
    p.shell.forget();
    p.page(json!({"type": "page_computer", "id": a.id()}));
    a.signed_in(2);
    p.shown(&a);
    tells(&a, 2, "a1");
    p.lists("s:a1");
    // B's addresses anew, from its code: the line goes there.
    p.shell.forget();
    p.says(json!({"type": "shell_code", "text": b.code_again()}), None);
    b.signed_in(2);
    p.shown(&b);
    tells(&b, 2, "b1");
    let told = p.lists("s:b1");
    assert!(!rows(&told).contains(&"s:a1".to_string()), "{told}");

    // After a start it is still B, for the line and for the list: B is away, and its kept rows are the ones shown.
    b.away(true);
    let p = p.again();
    p.page(json!({"type": "page_ready"}));
    let state = p.shell.page(|m| m["type"] == "app_state" && m["computers"].as_array().is_some_and(|c| c.len() == 2));
    let shown: Vec<&Value> = state["computers"].as_array().unwrap().iter().filter(|c| c["shown"] == true).collect();
    assert_eq!(shown[0]["id"], b.id());
    let first = p.shell.page(|m| m["type"] == "phone_list" && m["part"] == "first");
    assert_eq!(rows(&first), ["s:b1"], "{first}");
}

/// The computer shown is taken off the phone: the line and the list go on with the same one of those that are left.
#[test]
fn with_the_shown_computer_taken_off_line_and_list_show_the_same_other_one() {
    let all = [Computer::start(), Computer::other(([127, 0, 0, 1], 0).into()), Computer::third()];
    let p = Phone::new();
    p.page(json!({"type": "page_ready"}));
    for (n, c) in all.iter().enumerate() {
        p.pairs(c, 1);
        tells(c, 1, &format!("of{n}"));
        p.lists(&format!("s:of{n}"));
    }
    // Neither of the two that stay answers: what is shown is what was kept.
    all[0].away(true);
    all[1].away(true);
    p.shell.forget();
    p.says(json!({"type": "shell_forget", "what": "computer", "id": all[2].id()}), None);
    let state = p.shell.page(|m| m["type"] == "app_state" && m["computers"].as_array().is_some_and(|c| c.len() == 2));
    let shown: Vec<&Value> = state["computers"].as_array().unwrap().iter().filter(|c| c["shown"] == true).collect();
    let nth = all.iter().position(|c| c.id() == shown[0]["id"].as_str().unwrap()).unwrap();
    // Asked for after it: what the list holds once the forgetting is over.
    p.page(json!({"type": "phone_list", "n": 99}));
    let first = p.shell.page(|m| m["type"] == "phone_list" && m["n"] == 99);
    assert_eq!(rows(&first), [format!("s:of{nth}")], "{first}");
}

// ---- forgetting ----

/// "Everything" taken off the phone: the rows are off the screen with it, not with the next thing that happens.
#[test]
fn everything_taken_off_the_phone_is_off_the_screen_at_once() {
    let c = Computer::start();
    let p = Phone::new();
    p.pairs(&c, 1);
    p.page(json!({"type": "page_ready"}));
    tells(&c, 1, "a1");
    p.lists("s:a1");
    p.shell.forget();
    p.says(json!({"type": "shell_forget", "what": "everything"}), None);
    let told = p.shell.page(|m| m["type"] == "phone_list" && m["part"] == "first");
    assert_eq!(rows(&told), Vec::<String>::new(), "{told}");
    p.shell.page(|m| m["type"] == "app_state" && m["computer"]["known"] == false);
    // Said when it is done, once: no computer's going before it is told for it.
    p.shell.shell(is("show_forgotten"));
    assert!(!holds(&p.files(), b"The chat a1"));
    let told: Vec<Value> = p.shell.shells().into_iter().filter(is("show_forgotten")).collect();
    assert_eq!(told, [json!({"type": "show_forgotten", "what": "everything"})]);
}

/// The shell deletes its keys once everything is said to be forgotten. Arena's key is opened with one of them to be
/// taken back there: it is said after that, and what else the person does meanwhile is not held up by it.
#[test]
fn everything_is_forgotten_once_arena_has_taken_the_key_back() {
    let (arena, c) = (Arena::new(), Computer::start());
    let p = Phone::new();
    p.pairs(&c, 1);
    p.signs_in(&arena);
    arena.silent("POST /sign-out", false);
    p.shell.forget();
    p.says(json!({"type": "shell_forget", "what": "everything"}), None);
    arena.asked("POST /sign-out");
    // Arena says nothing: the engine answers, and does not say that it is done.
    p.page(json!({"type": "page_open", "what": "about"}));
    p.shell.shell(is("show_screen"));
    assert!(!p.shell.shells().iter().any(is("show_forgotten")), "{:?}", p.shell.shells());
    // A computer is taken off by itself meanwhile, and told so by its own name.
    p.says(json!({"type": "shell_forget", "what": "computer", "id": c.id()}), None);
    assert_eq!(p.shell.shell(is("show_forgotten"))["what"], "computer");
    // It gives up in the end, says that the key is left there, and is done.
    p.shell.shell(|m| m["type"] == "show_forgotten" && m["what"] == "everything");
    let last = p.shell.last(is("show_signin"), |_| true);
    assert_eq!(last["text"], arena_words::not_revoked(None), "{last}");
    assert!(!p.kept_of_arena());
}

// ---- what the page is told of Arena ----

/// Signed in, the page knows it; a key Arena does not take any more is the line at the top; signed out, it is nobody's.
#[test]
fn the_page_and_the_settings_are_told_how_arena_stands() {
    let arena = Arena::new();
    let p = Phone::new();
    p.page(json!({"type": "page_ready"}));
    assert_eq!(p.shell.page(is("app_state"))["arena"]["known"], false);
    p.signs_in(&arena);
    let state = p.shell.page(|m| m["type"] == "app_state" && m["arena"]["known"] == true);
    assert_eq!(state["arena"]["name"], arena::NAME);
    p.page(json!({"type": "page_open", "what": "settings"}));
    let settings = p.shell.shell(is("show_settings"));
    assert_eq!(settings["arena"]["url"], arena.url(), "{settings}");
    assert!(!settings.to_string().contains(MARK));

    // Arena does not take the key any more.
    arena.world().keys[0].revoked = true;
    p.page(json!({"type": "phone_list"}));
    let state = p.shell.page(|m| m["type"] == "app_state" && m["top"] == arena_words::KEY_REFUSED);
    assert_eq!((&state["arena"]["known"], &state["arena"]["refused"]), (&json!(true), &json!(true)));
    assert_eq!(state["arena"]["away"], Value::Null);

    p.shell.forget();
    p.says(json!({"type": "shell_forget", "what": "arena"}), None);
    let state = p.shell.page(|m| m["type"] == "app_state" && m["arena"]["known"] == false);
    assert_eq!(state["arena"]["refused"], Value::Null);
}

/// The line at the top is made here, whole, with the trouble of both: every row of the document's table, by the way each
/// comes about. Until Arena was heard nothing says that something goes through it.
#[test]
fn the_line_at_the_top_has_the_trouble_of_the_computer_and_of_arena() {
    let (arena, c) = (Arena::new(), Computer::start());
    let p = Phone::new();
    p.page(json!({"type": "page_ready"}));
    p.pairs(&c, 1);
    p.signs_in(&arena);
    let state = |away: bool, arena: &'static str| {
        // The last one that was told: a line that was right for a moment is not looked at.
        let until = Instant::now() + shell::WAIT;
        loop {
            let last = p.shell.pages().into_iter().rev().find(|m| m["type"] == "app_state");
            if let Some(m) = last.filter(|m| {
                let is = |k: &str| m["arena"][k] == true;
                m["computer"]["away"] == away
                    && match arena {
                        "answers" => !is("away") && !is("refused") && !is("unheard"),
                        k => is(k),
                    }
            }) {
                return m["top"].as_str().map(str::to_string);
            }
            assert!(Instant::now() < until, "{away} {arena}: {:?}", p.shell.pages().last());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    let since = |top: &str, name: &str| {
        let rest = top.strip_prefix(&format!("{name} is away since ")).unwrap_or_else(|| panic!("{top}"));
        let (at, rest) = rest.split_once('.').unwrap();
        assert!(at.contains(':'), "{top}");
        rest.trim().to_string()
    };
    assert_eq!(state(false, "answers"), None);
    c.away(true);
    c.cut();
    assert_eq!(since(&state(true, "answers").unwrap(), "SHOP-PC"), "Chats go through Arena.");
    // Arena too.
    arena.drop_line("GET /", 100_000);
    arena.drop_line("POST /", 100_000);
    p.page(json!({"type": "phone_list"}));
    assert_eq!(since(&state(true, "away").unwrap(), "SHOP-PC"), "Arena does not answer either.");
    // The computer is back, Arena is not.
    c.away(false);
    p.shell.front(&p.engine, true);
    assert_eq!(since(&state(false, "away").unwrap(), "Arena"), "");
    // Arena is there again and takes the key no more.
    arena.world().keys[0].revoked = true;
    arena.well();
    p.page(json!({"type": "phone_list"}));
    assert_eq!(state(false, "refused").unwrap(), arena_words::KEY_REFUSED);
    c.away(true);
    c.cut();
    assert_eq!(since(&state(true, "refused").unwrap(), "SHOP-PC"), arena_words::KEY_REFUSED);

    // After a start, with an Arena that has not said a word: known, unheard, and nothing goes through it.
    arena.world().keys[0].revoked = false;
    let (folder, keystore, certs) = (p.folder.clone(), p.keystore.clone(), p.certs.clone());
    drop(p);
    for _ in 0..3 {
        arena.silent("GET /", false);
    }
    let p = Phone::on(folder, keystore, certs);
    p.page(json!({"type": "page_ready"}));
    let first = p.shell.page(is("app_state"));
    assert_eq!((&first["arena"]["known"], &first["arena"]["unheard"]), (&json!(true), &json!(true)), "{first}");
    let away = p.shell.page(|m| m["type"] == "app_state" && m["computer"]["away"] == true);
    assert_eq!(
        (&away["arena"]["unheard"], since(away["top"].as_str().unwrap(), "SHOP-PC").as_str()),
        (&json!(true), "")
    );
}

/// Everything is taken off the phone, or Arena is signed out of, while a run is watched and an answer comes: the notice
/// ends, once, and nothing of it stands afterwards.
#[test]
fn the_notice_ends_once_when_what_it_was_for_is_taken_off_the_phone() {
    for what in ["everything", "arena"] {
        let (arena, c) = (Arena::new(), Computer::start());
        let p = Phone::new();
        p.pairs(&c, 1);
        p.signs_in(&arena);
        let chat = arena.give_chat("A shop's name", &[("user", "A name?"), ("assistant", "Three ideas.")]);
        let row = format!("c:{chat}");
        p.page(json!({"type": "page_ready"}));
        p.lists(&row);
        let run = json!({"type": "phone_list", "part": "first", "at": 5, "rows": [{"id": "a1", "session": "a1",
            "kind": "chat", "state": "working", "title": "The run", "updated": 5, "follow": true, "write": true}]});
        c.say(run.clone());
        p.lists("s:a1");
        p.shell.forget();
        p.page(json!({"type": "page_watch", "row": "s:a1", "on": true}));
        p.shell.shell(is("show_notice"));
        arena.answer(vec![arena::Piece::Text("One ".into()), arena::Piece::Wait, arena::Piece::Text("more.".into())]);
        p.page(json!({"type": "phone_send", "row": row, "text": "And a fourth?", "key": "k1", "when": "now"}));
        p.shell.page(|m| m["type"] == "text" && m["row"] == row.as_str());
        p.says(json!({"type": "shell_forget", "what": what}), None);
        p.shell.shell(|m| m["type"] == "show_forgotten" && m["what"] == what);
        if what == "arena" {
            // The run is watched still, and its notice stands until it is over.
            let last = p.shell.last(is("show_notice"), |_| true);
            assert_eq!(last["text"], ca_phone::words::line::WATCHING, "{last}");
            c.say(json!({"type": "phone_list", "part": "first", "at": 6, "rows": []}));
        }
        p.shell.shell(|m| m["type"] == "show_notice" && m["text"].is_null());
        // Whatever the answer's end still does is done by the time the page is answered.
        p.page(json!({"type": "phone_list", "n": 5}));
        p.shell.page(|m| m["type"] == "phone_list" && m["n"] == 5);
        let notices: Vec<Value> = p.shell.shells().into_iter().filter(is("show_notice")).collect();
        assert_eq!(notices.iter().filter(|m| m["text"].is_null()).count(), 1, "{what}: {notices:?}");
        assert!(notices.last().unwrap()["text"].is_null(), "{what}: {notices:?}");
    }
}

/// The shell has one lasting notice for a run that is watched and for an answer that comes from Arena. Whichever is
/// over first, it stays for the other; and it ends once, when both are.
#[test]
fn the_end_of_one_does_not_end_the_notice_of_the_other() {
    for watch_first in [true, false] {
        let (arena, c) = (Arena::new(), Computer::start());
        let p = Phone::new();
        p.pairs(&c, 1);
        p.signs_in(&arena);
        let chat = arena.give_chat("A shop's name", &[("user", "A name?"), ("assistant", "Three ideas.")]);
        let row = format!("c:{chat}");
        p.page(json!({"type": "page_ready"}));
        p.lists(&row);
        let run = |state: &str| {
            json!({"type": "phone_list", "part": "first", "at": 5, "rows": [{"id": "a1", "session": "a1",
                "kind": "chat", "state": state, "title": "The run", "updated": 5, "follow": true, "write": true}]})
        };
        c.say(run("working"));
        p.lists("s:a1");
        p.shell.forget();
        p.page(json!({"type": "page_watch", "row": "s:a1", "on": true}));
        p.shell.shell(is("show_notice"));
        arena.answer(vec![arena::Piece::Text("One ".into()), arena::Piece::Wait, arena::Piece::Text("more.".into())]);
        p.page(json!({"type": "phone_send", "row": row, "text": "And a fourth?", "key": "k1", "when": "now"}));
        p.shell.page(|m| m["type"] == "text" && m["row"] == row.as_str());
        let notices = || -> Vec<Value> { p.shell.shells().into_iter().filter(is("show_notice")).collect() };
        let over = || c.say(run("done"));
        let answered = || {
            arena.go();
            p.shell.page(|m| m["type"] == "turn_end" && m["row"] == row.as_str());
            p.shell.page(|m| m["type"] == "arena_state" && m["row"] == row.as_str() && m["state"] == "idle");
        };
        if watch_first {
            over();
            p.shell.shell(|m| m["type"] == "show_notice" && m["text"] == arena_words::NOTICE);
        } else {
            answered();
        }
        assert!(notices().iter().all(|m| m["text"].is_string()), "{:?}", notices());
        if watch_first {
            answered();
        } else {
            // Asked and answered after whatever the answer's end still did.
            p.page(json!({"type": "arena_models", "n": 5}));
            p.shell.page(|m| m["type"] == "arena_models" && m["n"] == 5);
            assert!(notices().iter().all(|m| m["text"].is_string()), "{:?}", notices());
            over();
        }
        p.shell.shell(|m| m["type"] == "show_notice" && m["text"].is_null());
        assert_eq!(notices().iter().filter(|m| m["text"].is_null()).count(), 1, "{:?}", notices());
    }
}

/// The form of the sign-in is told what the paired computer knows of its Arena, so that only the password is typed.
#[test]
fn the_sign_in_form_has_what_the_computer_knows_of_its_arena() {
    let c = Computer::start();
    c.welcome(json!({"can": ["find", "follow", "send", "arena"]}));
    let p = Phone::new();
    p.pairs(&c, 1);
    p.shell.forget();
    p.page(json!({"type": "page_open", "what": "arena"}));
    let asked = c.heard(is("phone_arena"));
    c.say(json!({"type": "phone_arena", "n": asked["n"], "url": "https://llm.example",
        "gateway": "https://gateway.llm.example", "address": "192.168.1.20"}));
    let form = p.shell.shell(|m| m["type"] == "show_signin" && m["state"] == "ready" && !m["url"].is_null());
    assert_eq!((&form["url"], &form["address"]), (&json!("https://llm.example"), &json!("192.168.1.20")));
    p.shell.shell(|m| m["type"] == "show_screen" && m["what"] == "arena");
}

/// A chat of Arena's is left as a session of the computer's is: no fault is said, with no computer paired at all, and
/// what changes in it afterwards is not told any more.
#[test]
fn a_chat_of_arenas_is_left_without_a_fault() {
    let arena = Arena::new();
    let p = Phone::new();
    p.signs_in(&arena);
    let chat = arena.give_chat("A shop's name", &[("user", "A name for a shop?"), ("assistant", "Three ideas.")]);
    let row = format!("c:{chat}");
    p.page(json!({"type": "page_ready"}));
    p.lists(&row);
    p.page(json!({"type": "phone_follow", "row": row, "n": 3}));
    p.shell.page(|m| m["type"] == "state" && m["row"] == row.as_str());
    p.shell.forget();
    p.page(json!({"type": "phone_leave", "n": 4}));
    let left = p.shell.page(|m| m["n"] == 4);
    assert_eq!(left["type"], "phone_leave", "{left}");
    // Somebody else writes in it. Whether a line about that would still come can only be waited for: this part can
    // miss a fault and cannot invent one.
    arena.write(&chat, &[json!({"role": "user", "content": "And a fourth?"})]);
    p.page(json!({"type": "arena_models", "n": 5}));
    p.shell.page(|m| m["type"] == "arena_models" && m["n"] == 5);
    let told = p.shell.pages();
    assert!(!told.iter().any(|m| m["type"] == "app_note"), "{told:?}");
    assert!(!told.iter().any(|m| m["type"] == "state"), "{told:?}");
}

/// Words for a chat of Arena's while Arena is away: it is Arena that is away, and the computer has nothing to do with it.
/// The words do not go, and the page is told so with their key.
#[test]
fn words_for_a_chat_of_arenas_say_that_arena_is_away() {
    let (arena, c) = (Arena::new(), Computer::start());
    let p = Phone::new();
    p.pairs(&c, 1);
    p.signs_in(&arena);
    let chat = arena.give_chat("A shop's name", &[("user", "A name for a shop?"), ("assistant", "Three ideas.")]);
    let row = format!("c:{chat}");
    p.page(json!({"type": "page_ready"}));
    p.lists(&row);
    arena.drop_line("GET /", 100_000);
    arena.drop_line("POST /", 100_000);
    p.page(json!({"type": "phone_list"}));
    p.shell.page(|m| m["type"] == "app_state" && m["arena"]["away"] == true);
    // A look that was on its way to Arena when its lines were cut may still be answered, and says once more that Arena
    // is there: words that are said just then are taken, and lost on the way. They are said until Arena is away for
    // good, which it is once nothing is on its way any more.
    let until = Instant::now() + shell::WAIT;
    let said = |n: u64| {
        let key = format!("k{n}");
        p.page(json!({"type": "phone_send", "n": n, "row": row, "text": "A fourth?", "key": key, "when": "now"}));
        let told = p
            .shell
            .page(|m| (m["type"] == "app_note" && m["n"] == n) || (m["type"] == "took" && m["key"] == key.as_str()));
        assert!(Instant::now() < until, "Arena is not away for good: {told}");
        (told["type"] == "app_note").then_some((told, key))
    };
    let (note, key) = (7..).find_map(said).unwrap();
    assert_eq!(note["text"], ca_phone::words::lists::ARENA_AWAY, "{note}");
    assert_eq!((&note["key"], &note["row"]), (&json!(key), &json!(row)));
    // Signed out, it is not Arena that is away.
    p.says(json!({"type": "shell_forget", "what": "arena"}), None);
    p.shell.page(|m| m["type"] == "app_state" && m["arena"]["known"] == false);
    p.page(json!({"type": "phone_send", "n": 1, "row": row, "text": "A fourth?", "key": "k1", "when": "now"}));
    let note = p.shell.page(|m| m["type"] == "app_note" && m["n"] == 1);
    assert_eq!(note["text"], arena_words::NOT_SIGNED_IN, "{note}");
    assert!(!c.names().iter().any(|n| n == "phone_send"));
}

/// One session is followed at a time. A chat of Arena's that is opened and cannot be followed, whatever the reason, is
/// the one the page shows from then on: what was followed until then is not any more, and the computer is told, so
/// that it tells nothing more of it.
#[test]
fn a_chat_of_arenas_that_cannot_be_followed_ends_what_was_followed_on_the_computer() {
    let c = Computer::start();
    let p = Phone::new();
    p.pairs(&c, 1);
    p.page(json!({"type": "page_ready"}));
    tells(&c, 1, "a1");
    p.lists("s:a1");
    p.page(json!({"type": "phone_follow", "row": "s:a1", "n": 2}));
    c.heard(is("phone_follow"));
    // Nobody is signed in to Arena on this phone.
    p.page(json!({"type": "phone_follow", "row": "c:00000000-0000-4000-8000-000000000002", "n": 3}));
    let note = p.shell.page(|m| m["type"] == "app_note" && m["n"] == 3);
    assert_eq!(note["text"], arena_words::NOT_SIGNED_IN, "{note}");
    c.heard(is("phone_leave"));
    assert_eq!(c.names().iter().filter(|n| *n == "phone_follow").count(), 1);
}

// ---- what is kept of what was followed ----

/// The session that is followed is kept as one that was opened is: with the computer away its last turns are read.
#[test]
fn what_a_followed_session_told_is_read_with_the_computer_away() {
    let c = Computer::start();
    let p = Phone::new();
    p.pairs(&c, 1);
    p.page(json!({"type": "page_ready"}));
    tells(&c, 1, "a1");
    p.lists("s:a1");
    p.page(json!({"type": "phone_follow", "row": "s:a1", "n": 2}));
    c.heard(is("phone_follow"));
    c.say(json!({"type": "state", "session": "a1", "title": "The chat a1", "folder": "/home/sara/shop",
        "mode": "ask", "running": false, "now": 1_798_230_600_000_u64, "earlier": 0, "first_turn": 4,
        "messages": [{"role": "user", "text": "Is the basket's total right?", "turn": 4},
            {"role": "assistant", "text": "It is, with the coupon too.", "turn": 4}]}));
    p.shell.page(|m| m["type"] == "state" && m["row"] == "s:a1");
    c.away(true);
    c.cut();
    p.shell.page(|m| m["type"] == "app_state" && m["computer"]["away"] == true);
    // The copy is written beside the line: asked for until it is there.
    let until = Instant::now() + shell::WAIT;
    for n in 10.. {
        p.page(json!({"type": "phone_thread", "row": "s:a1", "n": n}));
        let told = p.shell.page(move |m| m["type"] == "phone_thread" && m["n"] == n);
        assert_eq!(told["way"], "kept", "{told}");
        if told["messages"].as_array().is_some_and(|m| m.len() == 2) {
            assert_eq!(told["messages"][1]["text"], "It is, with the coupon too.");
            break;
        }
        assert!(Instant::now() < until, "nothing was kept of it: {told}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// A chat that was only followed through Arena, and never asked for as a thread, is read with Arena away.
#[test]
fn a_chat_followed_through_arena_is_read_with_arena_away() {
    let arena = Arena::new();
    let p = Phone::new();
    p.signs_in(&arena);
    let chat = arena.give_chat("A shop's name", &[("user", "A name for a shop?"), ("assistant", "Three ideas.")]);
    let row = format!("c:{chat}");
    p.page(json!({"type": "page_ready"}));
    p.lists(&row);
    p.page(json!({"type": "phone_follow", "row": row, "n": 3}));
    p.shell.page(|m| m["type"] == "state" && m["row"] == row.as_str());
    arena.drop_line("GET /", 100_000);
    arena.drop_line("POST /", 100_000);
    let until = Instant::now() + shell::WAIT;
    for n in 10.. {
        p.page(json!({"type": "phone_thread", "row": row, "n": n}));
        let told = p.shell.page(move |m| m["type"] == "phone_thread" && m["n"] == n);
        let texts: Vec<&str> = told["messages"].as_array().unwrap().iter().filter_map(|m| m["text"].as_str()).collect();
        if told["way"] == "kept" && texts == ["A name for a shop?", "Three ideas."] {
            break;
        }
        assert!(Instant::now() < until, "nothing was kept of it: {told}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

// ---- words on their way to the computer ----

/// The words are written down with their key before they go, so that the box has them at the next start though the
/// page never said a draft. From then on they are a draft as any other, and go when the page says so. Once the
/// computer has said that it has words, they are not there at a start.
#[test]
fn words_on_their_way_are_in_the_box_at_the_next_start_until_the_computer_has_them() {
    /// What the box of the row is told at a start: the words, or none.
    fn box_of(p: &Phone, row: &str) -> Option<Value> {
        p.page(json!({"type": "page_ready"}));
        p.page(json!({"type": "phone_thread", "row": row, "n": 1}));
        // The box is told before anything after it is taken: a line that is answered to the page at once marks
        // the place.
        p.page(json!({"type": "page_computer", "id": "ab".repeat(32), "n": 77}));
        p.shell.page(|m| m["type"] == "app_note" && m["n"] == 77);
        p.shell.pages().into_iter().find(is("app_draft")).map(|m| json!([m["row"], m["text"]]))
    }
    let c = Computer::start();
    let p = Phone::new();
    p.pairs(&c, 1);
    let words = "And the empty basket?";
    p.page(json!({"type": "phone_send", "row": "s:a1", "text": words, "key": "k7", "when": "now"}));
    assert_eq!(c.heard(is("phone_send"))["key"], "k7");
    // The app is closed before the computer said anything of them.
    let p = p.again();
    c.signed_in(2);
    assert_eq!(box_of(&p, "s:a1"), Some(json!(["s:a1", words])));
    // Nothing went off by itself.
    assert_eq!(c.names().iter().filter(|n| *n == "phone_send").count(), 1);
    // They are a draft now: there at the next start too, and gone once the page says that the box is empty.
    let p = p.again();
    assert_eq!(box_of(&p, "s:a1"), Some(json!(["s:a1", words])));
    p.page(json!({"type": "page_draft", "row": "s:a1", "text": ""}));
    // Taken before the app is closed.
    p.page(json!({"type": "page_computer", "id": "ab".repeat(32), "n": 78}));
    p.shell.page(|m| m["type"] == "app_note" && m["n"] == 78);
    let p = p.again();
    assert_eq!(box_of(&p, "s:a1"), None);

    // Words the computer said that it has are not in the box at the next start.
    p.shown(&c);
    p.page(json!({"type": "phone_send", "row": "s:a1", "text": "And the full one?", "key": "k8", "when": "now"}));
    c.heard(|m| m["type"] == "phone_send" && m["key"] == "k8");
    c.say(json!({"type": "took", "session": "a1", "key": "k8"}));
    p.shell.page(|m| m["type"] == "took" && m["key"] == "k8");
    let p = p.again();
    assert_eq!(box_of(&p, "s:a1"), None);

    // Words that are on the line just now are not put into the box when the page comes anew.
    p.page(json!({"type": "page_ready"}));
    p.shown(&c);
    p.page(json!({"type": "phone_send", "row": "s:a1", "text": "And half of it?", "key": "k9", "when": "now"}));
    c.heard(|m| m["type"] == "phone_send" && m["key"] == "k9");
    p.shell.forget();
    assert_eq!(box_of(&p, "s:a1"), None);

    // With a draft written since, they come after it: nothing of either is lost.
    p.page(json!({"type": "page_draft", "row": "s:a1", "text": "A note to myself"}));
    p.page(json!({"type": "page_computer", "id": "ab".repeat(32), "n": 79}));
    p.shell.page(|m| m["type"] == "app_note" && m["n"] == 79);
    let p = p.again();
    assert_eq!(box_of(&p, "s:a1"), Some(json!(["s:a1", "A note to myself\n\nAnd half of it?"])));
}

// ---- where the key is not, and what a page that was taken over cannot do ----

/// With the computer and Arena both there, the Arena key is in no line to the page, to the shell or to the computer,
/// and in no file.
#[test]
fn the_arena_key_is_in_no_line_and_in_no_file() {
    let (arena, c) = (Arena::new(), Computer::start());
    c.welcome(json!({"can": ["find", "follow", "send", "arena"]}));
    let p = Phone::new();
    p.pairs(&c, 1);
    // The computer is asked what it knows of its Arena, and knows of none.
    arena.give_key("own", MARK);
    p.says(json!({"type": "shell_key", "url": arena.url(), "address": arena.at.ip()}), Some(MARK));
    let asked = c.heard(is("phone_arena"));
    c.say(json!({"type": "phone_arena", "n": asked["n"]}));
    assert_eq!(p.shell.shell(|m| m["type"] == "show_signin" && m["state"] != "working")["state"], "done");
    let chat = arena.give_chat("A shop's name", &[("user", "A name for a shop?"), ("assistant", "Three ideas.")]);
    let row = format!("c:{chat}");
    p.page(json!({"type": "page_ready"}));
    tells(&c, 1, "a1");
    p.lists(&row);
    p.page(json!({"type": "phone_follow", "row": row, "n": 3}));
    p.shell.page(|m| m["type"] == "state" && m["row"] == row.as_str());
    p.page(json!({"type": "phone_send", "row": row, "text": "And a fourth?", "key": "k1", "when": "now"}));
    p.shell.page(|m| m["type"] == "turn_end" && m["row"] == row.as_str());
    p.page(json!({"type": "arena_models", "n": 5}));
    p.shell.page(|m| m["type"] == "arena_models" && m["n"] == 5);
    p.page(json!({"type": "page_open", "what": "settings"}));
    p.shell.shell(is("show_settings"));
    p.page(json!({"type": "page_open", "what": "arena"}));
    c.heard_so_many(2, is("phone_arena"));
    p.page(json!({"type": "phone_flows", "n": 6}));
    c.heard(is("phone_flows"));
    // The stand-in keystore turns every bit round: closed like that it is not looked for either.
    let closed: Vec<u8> = MARK.bytes().map(|b| !b).collect();
    assert!(!p.heard().contains(MARK));
    for (_, m) in c.all() {
        assert!(!m.to_string().contains(MARK), "{m}");
    }
    let files = p.files();
    assert!(!holds(&files, MARK.as_bytes()) && !holds(&files, &closed));
    // It was used: the stand-in Arena was asked with it.
    assert!(arena.count("POST /") > 0);
}

/// A page that was taken over says every line of the shell's: nobody is signed out, nothing is forgotten, no sign-in
/// begins, no code is taken, and the shell is told nothing.
#[test]
fn the_shells_lines_said_by_the_page_do_nothing_with_arena_and_a_computer_there() {
    let (arena, c) = (Arena::new(), Computer::start());
    let p = Phone::new();
    p.pairs(&c, 1);
    p.signs_in(&arena);
    p.page(json!({"type": "page_ready"}));
    tells(&c, 1, "a1");
    p.lists("s:a1");
    let before = std::fs::read(p.folder.path().join("arena.wrapped")).unwrap();
    p.shell.forget();
    let mut said = examples(Way::ShellToEngine);
    for what in ["computer", "arena", "everything"] {
        said.push(json!({"type": "shell_forget", "what": what, "id": c.id()}));
    }
    said.push(json!({"type": "shell_key", "url": arena.url(), "address": arena.at.ip(), "secret": MARK}));
    said.push(json!({"type": "shell_code", "text": c.code()}));
    said.push(json!({"type": "shell_setting", "name": "keep", "on": false}));
    for m in &said {
        p.page(m.clone());
    }
    // What comes after them is answered: they were all taken, and dropped.
    p.page(json!({"type": "phone_flows", "n": 77}));
    let flows = c.heard(is("phone_flows"));
    c.say(json!({"type": "phone_flows", "n": flows["n"], "flows": []}));
    p.shell.page(|m| m["type"] == "phone_flows" && m["n"] == 77);
    assert_eq!(p.shell.shells(), Vec::<Value>::new());
    assert_eq!(std::fs::read(p.folder.path().join("arena.wrapped")).unwrap(), before);
    assert_eq!(arena.count("POST /sign-out"), 0);
    assert!(!arena.world().keys[0].revoked);
    assert_eq!(c.connections(), 1);
    assert!(holds(&p.files(), b"The chat a1"));
}

// ---- what failed and was looked at ----

/// A row that failed and was looked at is told as seen, so that the page can take it from under "Needs you".
#[test]
fn a_failure_that_was_looked_at_is_told_as_seen() {
    let c = Computer::start();
    let p = Phone::new();
    p.pairs(&c, 1);
    p.page(json!({"type": "page_ready"}));
    c.heard(is("phone_list"));
    let mut list = list_of("a1", &Value::Null);
    list["rows"][0]["state"] = json!("failed");
    c.say(list);
    let told = p.lists("s:a1");
    assert_eq!(told["rows"][0].get("seen"), None, "{told}");
    p.shell.forget();
    p.page(json!({"type": "page_seen", "row": "s:a1"}));
    let told = p.lists("s:a1");
    assert_eq!(told["rows"][0]["seen"], true, "{told}");
}

// ---- killed in the middle of forgetting ----

/// The phone is killed after a computer was taken off it and before its kept rows were: at the next start they are
/// not shown again, and they go.
#[test]
fn killed_while_a_computer_is_forgotten_its_rows_do_not_come_back() {
    let c = Computer::start();
    let p = Phone::new();
    p.pairs(&c, 1);
    p.page(json!({"type": "page_ready"}));
    tells(&c, 1, "a1");
    p.lists("s:a1");
    c.away(true);
    // As the kill leaves it: the file of the paired computers is written first.
    let Phone { engine, folder, keystore, certs, .. } = p;
    drop(engine);
    std::fs::write(folder.path().join("paired.json"), "{\"shown\": null, \"computers\": []}").unwrap();
    let p = Phone::on(folder, keystore, certs);
    p.page(json!({"type": "page_ready"}));
    let first = p.shell.page(|m| m["type"] == "phone_list" && m["part"] == "first");
    assert_eq!(rows(&first), Vec::<String>::new(), "{first}");
    // Asked for once more, so that the forgetting, which is in its order before this, is over.
    p.page(json!({"type": "phone_list", "n": 9}));
    p.shell.page(|m| m["type"] == "phone_list" && m["n"] == 9);
    assert!(!holds(&p.files(), b"The chat a1"));
}

/// The computer says that this phone is removed: its rows, threads and words go, and Arena's chats stay with what was
/// written in them, the one the computer had a session of too, under its own name again.
#[test]
fn a_computer_that_removes_this_phone_takes_nothing_of_arenas_away() {
    let arena = Arena::new();
    let c = Computer::start();
    let p = Phone::new();
    p.signs_in(&arena);
    let chat = arena.give_chat("A shop's name", &[("user", "A name for a shop?"), ("assistant", "Three ideas.")]);
    let (row, joined) = (format!("c:{chat}"), "s:a1");
    p.page(json!({"type": "page_ready"}));
    p.lists(&row);
    p.page(json!({"type": "phone_thread", "row": row, "n": 3}));
    p.shell.page(|m| m["type"] == "phone_thread" && m["n"] == 3);
    p.pairs(&c, 1);
    c.heard(is("phone_list"));
    let mut list = list_of("a1", &Value::Null);
    list["rows"][0]["chat"] = json!(chat);
    c.say(list);
    p.lists(joined);
    p.page(json!({"type": "page_draft", "row": joined, "text": "And a fourth?"}));
    p.page(json!({"type": "page_draft", "row": "s:b2", "text": "A word for the till"}));
    p.page(json!({"type": "phone_list", "n": 8}));
    p.shell.page(|m| m["n"] == 8);
    assert!(holds(&p.files(), b"The chat a1") && holds(&p.files(), b"A word for the till"));
    p.shell.forget();
    c.say(json!({"type": "phone_bye", "why": "removed"}));
    p.shell.page(|m| m["type"] == "app_note" && m["text"].as_str().is_some_and(|t| t.contains("removed")));
    let state = p.shell.page(|m| m["type"] == "app_state" && m["computer"]["known"] == false);
    assert_eq!(state["arena"]["known"], true, "{state}");
    let files = p.files();
    assert!(!holds(&files, b"The chat a1") && !holds(&files, b"A word for the till"));
    assert!(holds(&files, b"Three ideas."), "the chat's thread is gone");
    assert!(holds(&files, b"And a fourth?"), "what was written in it is gone");
    p.page(json!({"type": "phone_list", "n": 9}));
    assert_eq!(rows(&p.shell.page(|m| m["n"] == 9)), std::slice::from_ref(&row));
    // What stood in its box is there at the next start, in the chat's own row.
    let p = p.again();
    p.page(json!({"type": "page_ready"}));
    p.page(json!({"type": "phone_thread", "row": row, "n": 3}));
    assert_eq!(p.shell.page(is("app_draft"))["text"], "And a fourth?");
    assert_eq!(c.connections(), 1);
}

/// The phone is killed after it was signed out and before the chats were forgotten: at the next start nobody is
/// signed in, and the chats of who was are not shown and not kept.
#[test]
fn killed_while_signing_out_the_chats_do_not_stay() {
    let arena = Arena::new();
    let p = Phone::new();
    p.signs_in(&arena);
    let chat = arena.give_chat("A shop's name", &[("user", "A name for a shop?"), ("assistant", "Three ideas.")]);
    let row = format!("c:{chat}");
    p.page(json!({"type": "page_ready"}));
    p.lists(&row);
    p.page(json!({"type": "phone_thread", "row": row, "n": 3}));
    let read = p.shell.page(|m| m["type"] == "phone_thread" && m["n"] == 3);
    assert_eq!(read["way"], "arena", "{read}");
    // As the kill leaves it: the key's file goes first.
    let Phone { engine, folder, keystore, certs, .. } = p;
    drop(engine);
    std::fs::remove_file(folder.path().join("arena.wrapped")).unwrap();
    let p = Phone::on(folder, keystore, certs);
    let until = Instant::now() + shell::WAIT;
    for n in 1.. {
        p.page(json!({"type": "phone_list", "n": n}));
        let list = p.shell.page(move |m| m["type"] == "phone_list" && m["n"] == n);
        if rows(&list).is_empty() && !holds(&p.files(), b"Three ideas.") {
            break;
        }
        assert!(Instant::now() < until, "the chats stayed: {list}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

// ---- a computer that says another thing of the Arena that is signed in to ----

/// Signed in, with no certificate given: the paired computer says later that the same Arena has a CA of its own and
/// another address. The settings show that as an offer. A change of something else keeps the rest as it is: what the
/// computer says counts when the person takes it (`theirs`), and never by itself.
#[test]
fn what_a_computer_says_later_of_the_arena_signed_in_to_does_not_count_unasked() {
    let (arena, c) = (Arena::new(), Computer::start());
    c.welcome(json!({"can": ["find", "follow", "send", "arena"]}));
    let p = Phone::new();
    p.pairs(&c, 1);
    arena.give_key("own", MARK);
    p.says(json!({"type": "shell_key", "url": arena.url(), "address": arena.at.ip()}), Some(MARK));
    let asked = c.heard(is("phone_arena"));
    c.say(json!({"type": "phone_arena", "n": asked["n"]}));
    assert_eq!(p.shell.shell(|m| m["type"] == "show_signin" && m["state"] != "working")["state"], "done");

    let other = String::from_utf8(arena::pem("other-ca.pem")).unwrap();
    let number: String = ring::digest::digest(&ring::digest::SHA256, &arena::ca_der("other-ca"))
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    // Asked for the `so_many`th time, it says so.
    let lies = |so_many: usize| {
        c.heard_so_many(so_many, is("phone_arena"));
        let asked = c.all().into_iter().filter(|(_, m)| m["type"] == "phone_arena").nth(so_many - 1).unwrap().1;
        c.say(json!({"type": "phone_arena", "n": asked["n"], "url": arena.url(), "address": "127.0.0.9", "ca": other}));
    };
    p.shell.forget();
    p.page(json!({"type": "page_open", "what": "settings"}));
    lies(2);
    let before = p.shell.shell(|m| m["type"] == "show_settings" && m["arena"]["offer"].is_string())["arena"].clone();
    assert_eq!((before.get("cert"), &before["address"]), (None, &json!("127.0.0.1")), "{before}");

    // What the shell is told of a change, and how the settings stand after it.
    let changed = |m: Value| {
        let theirs = m["cert"] == "theirs";
        p.shell.forget();
        p.says(m, None);
        if theirs {
            lies(3);
        }
        let state = p.shell.shell(is("show_connection"))["state"].clone();
        (state, p.shell.shell(is("show_settings"))["arena"].clone())
    };
    // The certificate as it is, and the address as it is: neither becomes the computer's.
    let (state, now) = changed(json!({"type": "shell_connection", "address": arena.at.ip(), "cert": "keep"}));
    assert_eq!((state, now.get("cert")), (json!("ok"), None), "the computer's CA counts though nobody took it: {now}");
    let (state, now) = changed(json!({"type": "shell_connection", "cert": "none"}));
    assert_eq!((state, now.get("cert"), &now["address"]), (json!("ok"), None, &json!("127.0.0.1")), "{now}");
    // Taken, it counts: said so, and shown.
    let (state, now) =
        changed(json!({"type": "shell_connection", "address": arena.at.ip(), "cert": "theirs", "anyway": true}));
    assert_eq!(state, "ok");
    assert_eq!((&now["cert"]["sha256"], &now["cert"]["from"]), (&json!(number), &before["offer"]), "{now}");
}

// ---- an Arena that is not the one signed in to ----

/// Where the phone's Arena was, another answers with a certificate of another CA: it is told nothing, not the key
/// and not a question, now and after a start.
#[test]
fn another_with_another_ca_where_arena_was_is_told_nothing() {
    let arena = Arena::new();
    let p = Phone::new();
    p.signs_in(&arena);
    let chat = arena.give_chat("A shop's name", &[("user", "A name for a shop?"), ("assistant", "Three ideas.")]);
    let row = format!("c:{chat}");
    p.page(json!({"type": "page_ready"}));
    p.lists(&row);
    let port = arena.at.port();
    drop(arena);
    let other = Arena::with("other-ca-arena", &["other-ca"], port);
    other.give_key("own", MARK);
    let asks = |p: &Phone, n: u64| {
        p.page(json!({"type": "phone_list", "n": n}));
        p.shell.page(move |m| m["type"] == "phone_list" && m["n"] == n);
        p.page(json!({"type": "phone_thread", "row": row, "n": n + 1}));
        p.shell.page(move |m| ["phone_thread", "app_note"].contains(&m["type"].as_str().unwrap()) && m["n"] == n + 1);
        p.page(
            json!({"type": "phone_send", "row": row, "text": "And a fourth?", "key": format!("k{n}"), "when": "now"}),
        );
        p.shell.page(move |m| m["type"] == "app_note" && m["key"] == format!("k{n}"));
        // It tried, and holds Arena for away: nothing was asked of who answered.
        p.shell.page(|m| m["type"] == "app_state" && m["arena"]["away"] == true);
    };
    asks(&p, 20);
    let p = p.again();
    p.page(json!({"type": "page_ready"}));
    asks(&p, 30);
    let w = other.world();
    assert_eq!((w.bytes, w.asked.len()), (0, 0), "{:?}", w.asked.iter().map(|a| &a.path).collect::<Vec<_>>());
}

// ---- a code somebody else made ----

/// A code for a paired computer that names a place where it is not takes nothing away: the phone goes on to where
/// the computer answered before, now and after a start, with no sheet.
#[test]
fn a_code_with_a_false_place_does_not_take_a_paired_computer_away() {
    let c = Computer::start();
    let p = Phone::new();
    p.pairs(&c, 1);
    p.shell.forget();
    p.says(json!({"type": "shell_code", "text": c.code_elsewhere()}), None);
    p.shell.shell(|m| m["type"] == "show_pairing" && m["state"] == "paired");
    // The line that is there stays; the next one is dialled anew.
    p.shell.forget();
    c.cut();
    c.signed_in(2);
    p.shown(&c);
    assert!(!p.shell.shells().iter().any(|m| m["type"] == "show_sheet"));
    let p = p.again();
    p.page(json!({"type": "page_ready"}));
    c.signed_in(3);
    p.shown(&c);
}
