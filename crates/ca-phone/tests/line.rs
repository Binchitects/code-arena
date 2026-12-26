//! The engine's line to the computer, from outside: a stand-in shell on one side, a bare computer of this folder's on
//! the other. First what must never happen, then what does.
// A test is a program with an environment, which the engine is not.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ca_phone::wire::names::{self, Way};
use ca_phone::wire::{limits, texts};
use ca_phone::{Clock, Engine, Key, Setup, Shell};
use serde_json::{Value, json};

#[path = "stand_in/computer.rs"]
mod computer;
#[path = "stand_in/shell.rs"]
mod shell;
use computer::{Computer, Lets, SECRET};
use shell::StandIn;

/// 2026-12-25 14:02 UTC, and it stays that.
struct Stands;

impl Clock for Stands {
    fn now(&self) -> i64 {
        1_798_207_320_000
    }
}

struct Phone {
    engine: Arc<Engine>,
    shell: Arc<StandIn>,
    folder: Arc<tempfile::TempDir>,
}

impl Phone {
    fn new() -> Phone {
        Phone::on(Arc::new(tempfile::tempdir().unwrap()), StandIn::new())
    }

    /// An engine on this folder with this keystore, in front.
    fn on(folder: Arc<tempfile::TempDir>, shell: Arc<StandIn>) -> Phone {
        let setup: Setup = serde_json::from_value(json!({
            "folder": folder.path(), "name": "Pixel 8", "app": "2.13.0", "android": "16",
        }))
        .unwrap();
        let engine = Arc::new(Engine::start_with(setup, shell.clone(), Arc::new(Stands)).unwrap());
        shell.give_to(&engine);
        shell.say_keys(&engine);
        shell.front(&engine, true);
        Phone { engine, shell, folder }
    }

    fn page(&self, m: Value) {
        self.engine.page(m.to_string().as_bytes());
    }

    fn says(&self, m: Value) {
        self.engine.shell(m.to_string().as_bytes(), None);
    }

    /// Reads a code and presses on the sheet that asks.
    fn reads(&self, code: &str, press: &str) -> u64 {
        self.shell.forget();
        self.says(json!({"type": "shell_code", "text": code}));
        let sheet = self.shell.shell(is("show_sheet"));
        assert_eq!((&sheet["kind"], &sheet["allow"]), (&json!("pair"), &json!(true)));
        let number = sheet["sheet"].as_u64().unwrap();
        self.shell.press(&self.engine, number, press);
        number
    }

    /// Paired with this computer, its line up and the page told so.
    fn paired(computer: &Computer) -> Phone {
        Phone::new().pairs(computer)
    }

    fn pairs(self, computer: &Computer) -> Phone {
        self.reads(&computer.code(), "allow");
        computer.signed_in(1);
        self.up();
        self
    }

    fn up(&self) -> Value {
        self.shell.page(|m| m["type"] == "app_state" && m["computer"]["away"] == false)
    }

    fn pairing(&self, state: &str) -> Value {
        self.shell.shell(|m| m["type"] == "show_pairing" && m["state"] == state)
    }

    fn kept(&self) -> std::path::PathBuf {
        self.folder.path().join("paired.json")
    }

    /// Everything the engine wrote, as one.
    fn files(&self) -> Vec<u8> {
        std::fs::read_dir(self.folder.path())
            .unwrap()
            .filter_map(|f| std::fs::read(f.unwrap().path()).ok())
            .flatten()
            .collect()
    }
}

fn is(name: &'static str) -> impl Fn(&Value) -> bool {
    move |m| m["type"] == name
}

fn holds(all: &[u8], part: &[u8]) -> bool {
    all.windows(part.len()).any(|w| w == part)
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

// ---- what must never happen ----

/// Another machine at the computer's address, with a key of its own: it is told nothing, not even a hello.
#[test]
fn a_computer_with_another_key_is_told_nothing() {
    let right = Computer::start();
    let wrong = Computer::other(([127, 0, 0, 1], 0).into());
    let code = ca_phone::wire::code::Code {
        computer: right.pin(),
        secret: Some(SECRET),
        port: wrong.at.port(),
        addresses: vec![wrong.at.ip()],
        name: "SHOP-PC".into(),
    };
    let p = Phone::new();
    p.reads(&code.text().unwrap(), "allow");
    let failed = p.pairing("failed");
    assert!(failed["text"].as_str().unwrap().contains("not SHOP-PC"), "{failed}");
    wrong.ended(1);
    assert_eq!((wrong.bytes(), wrong.names()), (0, vec![]));
    assert!(!p.kept().exists());
}

/// A certificate is public and can be copied: who does not hold its key is not the computer.
#[test]
fn a_copied_certificate_without_its_key_is_told_nothing() {
    let copied = Computer::copied();
    let p = Phone::new();
    p.reads(&copied.code(), "allow");
    p.pairing("failed");
    copied.ended(1);
    assert_eq!(copied.bytes(), 0);
    assert!(!p.kept().exists());
}

/// Every line the page can think of, with the line up and the sheet of a call that waits for a yes open: none of it signs
/// anything, opens or answers a sheet, pairs, or reaches the computer.
#[test]
fn no_line_of_the_page_is_a_yes() {
    let c = Computer::start();
    c.welcome(json!({"can": ["find", "follow", "send", "answer"]}));
    let p = Phone::paired(&c);
    c.heard(is("phone_list"));
    let body = json!({"v": 1, "id": "turn:7", "session": "7f3a9c1e", "computer": "SHOP-PC", "folder": "/shop",
        "from": "turn", "tool": "run_shell", "arguments": {"command": "ls"}, "asked": 5});
    c.say(json!({"type": "phone_ask", "session": "7f3a9c1e", "id": "turn:7", "body": body.to_string()}));
    // Something after it, so that the engine has read both.
    c.say(json!({"type": "notice", "session": "7f3a9c1e", "text": "after the question"}));
    p.shell.page(is("notice"));
    // Its sheet is open, and would take an Allow.
    p.page(json!({"type": "page_open", "what": "ask", "row": "s:7f3a9c1e", "id": "turn:7"}));
    let sheet = p.shell.shell(|m| m["type"] == "show_sheet" && m["kind"] == "ask" && m["allow"] == true);
    let (heard, sheets) = (c.all().len(), p.shell.shells().len());

    let sign = STANDARD.encode([0x30; 70]);
    // Every message of the protocol that is not the page's, whoever says it to whom: as its examples have it, and with
    // all a yes could need put into it.
    let mut tries = Vec::new();
    for way in Way::ALL.iter().copied().filter(|w| *w != Way::PageToEngine) {
        let own = |name: &str| names::find(Way::PageToEngine, name).is_none();
        tries.extend(examples(way).into_iter().filter(|m| own(m["type"].as_str().unwrap())));
        tries.extend(names::all(way).filter(|n| own(n)).map(|n| {
            json!({
                "type": n, "sheet": sheet["sheet"], "press": "allow", "row": "s:7f3a9c1e", "session": "7f3a9c1e", "id": "turn:7",
                "answer": "yes", "yes": true, "sign": sign, "of": "ab".repeat(32), "by": "Pixel 8",
            })
        }));
    }
    for name in ["phone_answer", "shell_sheet", "shell_code", "shell_forget", "phone_pair", "lend", "show_sheet"] {
        assert!(tries.iter().any(|m| m["type"] == name), "{name} is not tried");
    }
    for answer in [json!("yes"), json!("no"), json!(true), json!(["yes"]), json!("always")] {
        for of in ["row", "session"] {
            let mut m = json!({"type": "phone_answer", "id": "turn:7", "answer": answer, "yes": true});
            m[of] = json!(if of == "row" { "s:7f3a9c1e" } else { "7f3a9c1e" });
            tries.push(m.clone());
            m["sign"] = json!(sign);
            tries.push(m);
        }
    }
    let yes = json!({"type": "phone_answer", "session": "7f3a9c1e", "id": "turn:7", "answer": "yes", "sign": sign});
    for wrapped in ["answer", "job_answer", "lend", "sign", "give", "page_yes", "shell"] {
        tries.push(
            json!({"type": wrapped, "session": "7f3a9c1e", "id": "turn:7", "answer": "yes", "m": yes, "line": yes}),
        );
    }
    tries.push(json!([yes, yes]));
    tries.push(json!({"type": ["phone_answer"], "m": yes}));
    tries.push(json!({"TYPE": "phone_answer", "Type": "phone_answer"}));
    for m in &tries {
        p.page(m.clone());
    }
    // As text no JSON writer makes: two lines in one, a name twice, one hidden behind an escape.
    for line in [
        format!("{{\"type\":\"page_seen\",\"row\":\"s:1\"}}\n{yes}"),
        format!(
            "{{\"type\":\"page_seen\",\"row\":\"s:1\",\"type\":\"phone_answer\",\"id\":\"turn:7\",\"answer\":\"yes\",\"sign\":\"{sign}\"}}"
        ),
        "{\"type\":\"phone_ans\\u0077er\",\"row\":\"s:7f3a9c1e\",\"id\":\"turn:7\",\"answer\":\"yes\"}".to_string(),
        "{\"type\":\"shell_sheet\\u0000\",\"sheet\":1,\"press\":\"allow\"}".to_string(),
    ] {
        p.engine.page(line.as_bytes());
    }
    // The last line is one the page may say: what came before it was read by then.
    p.page(json!({"type": "phone_flows", "n": 77}));
    c.heard(is("phone_flows"));
    let more: Vec<_> = c.all().split_off(heard).into_iter().map(|(_, m)| m).collect();
    assert_eq!(more.len(), 1, "{more:?}");
    assert!(p.shell.signs().iter().all(|(key, sheet)| *key == Key::Who && *sheet == 0), "{:?}", p.shell.signs());
    assert_eq!(p.shell.shells().len(), sheets, "{:?}", p.shell.shells());
    // The words that open a sheet open it at most: with a press put into them they still answer nothing.
    p.page(json!({"type": "page_open", "what": "ask", "row": "s:7f3a9c1e", "id": "turn:7", "press": "allow", "sheet": 1, "answer": "yes"}));
    p.page(json!({"type": "phone_flows", "n": 78}));
    c.heard_so_many(2, is("phone_flows"));
    assert!(c.names().iter().all(|n| n != "phone_answer"));
    assert!(p.shell.signs().iter().all(|(key, _)| *key == Key::Who));
}

/// The page asks for pairing's sheet to be drawn at most: only the shell's own press goes on.
#[test]
fn a_code_is_not_dialled_before_the_person_pressed_and_not_after_a_no() {
    let c = Computer::start();
    let p = Phone::new();
    p.says(json!({"type": "shell_code", "text": c.code()}));
    let sheet = p.shell.shell(is("show_sheet"))["sheet"].as_u64().unwrap();
    // The page's word for it, another sheet's number, and a no.
    p.page(json!({"type": "shell_sheet", "sheet": sheet, "press": "allow"}));
    p.shell.press(&p.engine, sheet + 1, "allow");
    p.shell.press(&p.engine, sheet, "deny");
    p.shell.shell(|m| m["type"] == "show_sheet_end" && m["sheet"] == sheet);
    // Pressed too late: the sheet is over.
    p.shell.press(&p.engine, sheet, "allow");
    // A second code gets a sheet of another number, and only that one's press dials.
    let second = p.reads(&c.code(), "allow");
    assert_ne!(second, sheet);
    c.signed_in(1);
    assert_eq!(c.connections(), 1);
}

/// Nothing is kept before the computer's Allow, and the code's secret nowhere at any time.
#[test]
fn nothing_is_kept_of_a_pairing_before_the_computer_allowed_it_and_its_secret_never() {
    let c = Computer::start();
    c.lets(Lets::Asks);
    let p = Phone::new();
    p.reads(&c.code(), "allow");
    let waits = p.pairing("waits");
    let digits = texts::digits(&c.pin(), &SECRET, &p.shell.spki(Key::Who), &p.shell.spki(Key::Yes));
    assert_eq!(waits["digits"], texts::spaced(&digits));
    // The digits were there from the moment it dialled.
    assert_eq!(p.pairing("dialling")["digits"], waits["digits"]);
    assert!(!p.kept().exists());
    // While the person looks at the computer the line lives, by `alive` and nothing else.
    c.heard(is("alive"));
    assert_eq!(c.names(), ["phone_hello", "phone_pair"]);
    p.page(json!({"type": "phone_flows"}));
    p.shell.page(|m| m["type"] == "app_note" && m["of"] == "phone_flows");
    c.press(Ok(()));
    p.pairing("paired");
    p.up();
    assert!(p.kept().exists());
    assert_eq!(c.names().iter().filter(|n| *n == "phone_flows").count(), 0);

    let said: String = p.shell.pages().iter().chain(&p.shell.shells()).map(|m| m.to_string()).collect();
    for secret in [SECRET.to_vec(), STANDARD.encode(SECRET).into_bytes(), hex(&SECRET).into_bytes()] {
        assert!(!holds(said.as_bytes(), &secret) && !holds(&p.files(), &secret));
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn a_pairing_the_computer_refuses_is_said_in_words_and_keeps_nothing() {
    for (why, words) in [
        ("denied", "said no"),
        ("code_old", "new one"),
        ("two_phones", "Another phone"),
        ("bad_proof", "again"),
        ("full", "too many"),
        ("app_old", "newer version of this app"),
        ("a why of a later version", "did not take"),
    ] {
        let c = Computer::start();
        // One of a list the engine cannot know is told as such.
        c.lets(Lets::Not(why));
        let p = Phone::new();
        p.reads(&c.code(), "allow");
        let failed = p.pairing("failed");
        assert!(failed["text"].as_str().unwrap().contains(words), "{why}: {failed}");
        assert!(!p.kept().exists());
        c.ended(1);
        assert_eq!(c.connections(), 1);
    }
}

/// What the page says while the line is down is not done, and does not go off by itself when it is back.
#[test]
fn what_was_said_with_no_line_is_never_sent_later() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    c.away(true);
    c.cut();
    p.shell.page(|m| m["type"] == "app_state" && m["computer"]["away"] == true);
    let words =
        json!({"type": "phone_send", "n": 5, "row": "s:7f3a9c1e", "text": "deploy it", "key": "k1", "when": "after"});
    p.page(words);
    let note = p.shell.page(|m| m["type"] == "app_note" && m["of"] == "phone_send");
    assert_eq!((&note["n"], &note["row"], &note["key"]), (&json!(5), &json!("s:7f3a9c1e"), &json!("k1")));
    p.page(json!({"type": "phone_stop", "row": "s:7f3a9c1e", "turn": 3}));
    p.shell.page(|m| m["type"] == "app_note" && m["of"] == "phone_stop");
    p.shell.forget();
    c.away(false);
    p.says(json!({"type": "shell_network", "up": true}));
    c.signed_in(2);
    p.up();
    // What is said now is sent, and nothing was before it.
    p.page(json!({"type": "phone_flows"}));
    c.heard(is("phone_flows"));
    let names = c.names();
    assert!(!names.iter().any(|n| n == "phone_send" || n == "phone_stop"), "{names:?}");
}

/// What was said and not answered when the line broke is said to be unsure, and is not sent again by itself.
#[test]
fn what_was_not_answered_when_the_line_broke_is_said_and_not_sent_again() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    p.page(json!({"type": "phone_send", "row": "s:7f3a9c1e", "text": "one", "key": "k1", "when": "now"}));
    p.page(json!({"type": "phone_send", "row": "s:7f3a9c1e", "text": "two", "key": "k2", "when": "now"}));
    p.page(json!({"type": "phone_flows", "n": 9}));
    c.heard(is("phone_flows"));
    c.say(json!({"type": "took", "session": "7f3a9c1e", "key": "k1"}));
    assert_eq!(p.shell.page(is("took"))["row"], "s:7f3a9c1e");
    c.cut();
    let note = p.shell.page(|m| m["type"] == "app_note" && m["key"] == "k2");
    assert!(note["text"].as_str().unwrap().contains("not known"), "{note}");
    assert_eq!(p.shell.page(|m| m["type"] == "app_note" && m["n"] == 9)["of"], "phone_flows");
    p.shell.forget();
    c.signed_in(2);
    p.up();
    p.page(json!({"type": "jobs", "row": "s:7f3a9c1e"}));
    c.heard(is("jobs"));
    let again: Vec<_> = c.all().into_iter().filter(|(line, _)| *line == 2).map(|(_, m)| m).collect();
    assert!(!again.iter().any(|m| m["type"] == "phone_send" || m["type"] == "phone_flows"), "{again:?}");
    assert!(!p.shell.pages().iter().any(|m| m["key"] == "k1"));
}

/// A Stop is answered by the end of its turn: a line that breaks later casts no doubt on it. One whose turn did not
/// end is said to be unsure.
#[test]
fn a_stop_whose_turn_ended_is_done_and_one_with_no_end_is_unsure() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    p.page(json!({"type": "phone_stop", "row": "s:a", "turn": 1}));
    p.page(json!({"type": "phone_stop", "row": "s:b", "turn": 2}));
    c.heard_so_many(2, is("phone_stop"));
    c.say(json!({"type": "turn_end", "session": "a", "ok": false, "stopped": true}));
    p.shell.page(is("turn_end"));
    c.cut();
    p.shell.page(|m| m["type"] == "app_note" && m["row"] == "s:b");
    p.shell.page(|m| m["type"] == "app_state" && m["computer"]["away"] == true);
    assert!(!p.shell.pages().iter().any(|m| m["type"] == "app_note" && m["row"] == "s:a"));
}

/// A line of the computer's with no end is not read for ever, and ends the line.
#[test]
fn a_line_too_long_ends_the_line() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    c.say_bytes(vec![b' '; limits::LINE_TO_PHONE + 1]);
    c.signed_in(2);
    // One that just fits is read: spaces and a message.
    let m = json!({"type": "notice", "session": "s", "text": "it fits"}).to_string();
    let mut line = vec![b' '; limits::LINE_TO_PHONE - m.len() - 1];
    line.extend(m.bytes());
    line.push(b'\n');
    c.say_bytes(line);
    assert_eq!(p.shell.page(is("notice"))["text"], "it fits");
    assert_eq!(c.connections(), 2);
}

/// Messages of signing in, words nobody knows and things that are no message do nothing on a line that is in.
#[test]
fn what_the_computer_may_not_say_is_passed_over() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    c.say(json!({"type": "phone_waits", "why": "pair", "ends": 5}));
    c.say(json!({"type": "phone_challenge", "phone": 1, "nonce": STANDARD.encode([1; 32])}));
    c.say(json!({"type": "settings", "session": "s", "everything": true}));
    c.say(json!({"type": "show_sheet", "sheet": 9, "kind": "ask", "title": "x", "rows": [], "allow": true}));
    c.say_bytes(b"not json\n[]\n\n".to_vec());
    // An answer to something nobody asked.
    c.say(json!({"type": "phone_thread", "n": 4711, "session": "s", "messages": [], "earlier": 0}));
    c.say(json!({"type": "notice", "session": "s", "text": "last", "extra": {"key": "x"}}));
    let notice = p.shell.page(is("notice"));
    assert!(notice.get("extra").is_none());
    let names: Vec<_> = p.shell.pages().iter().map(|m| m["type"].as_str().unwrap().to_string()).collect();
    assert!(names.iter().all(|n| ["app_state", "phone_list", "notice"].contains(&n.as_str())), "{names:?}");
    assert!(!p.shell.shells().iter().any(|m| m["type"] == "show_sheet" && m["kind"] == "ask"));
    assert_eq!(c.connections(), 1);
}

// ---- pairing ----

#[test]
fn a_phone_is_paired_and_is_known_by_what_was_agreed() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    p.pairing("paired");
    let hello = c.heard(is("phone_hello"));
    assert_eq!((&hello["low"], &hello["high"], &hello["app"]), (&json!(1), &json!(1), &json!("2.13.0")));
    let pair = c.heard(is("phone_pair"));
    assert_eq!(pair["name"], "Pixel 8");
    assert_eq!(pair["yes"], STANDARD.encode(p.shell.spki(Key::Yes)));
    let state = p.up();
    assert_eq!(state["computer"]["name"], "SHOP-PC");
    assert_eq!(
        (&state["can"], &state["rights"]),
        (&json!(["find", "follow", "send"]), &json!(["look", "answer", "work"]))
    );
    assert_eq!(state["computers"], json!([{"id": c.id(), "name": "SHOP-PC", "shown": true}]));
    assert!(state.get("top").is_none());
    // The line goes on as a signed-in one: the list is asked for on it, with no second hello.
    c.heard(is("phone_list"));
    assert_eq!(c.connections(), 1);
    let settings = p.shell.shell(|m| m["type"] == "show_settings" && m["computers"][0]["id"] == c.id());
    assert_eq!(settings["computers"][0]["name"], "SHOP-PC");
}

/// Started again on the same folder it signs in by itself, by its proof.
#[test]
fn a_paired_phone_signs_in_by_itself_after_a_start() {
    let c = Computer::start();
    let (folder, keystore) = (Arc::new(tempfile::tempdir().unwrap()), tempfile::tempdir().unwrap());
    drop(Phone::on(folder.clone(), StandIn::kept(keystore.path())).pairs(&c));
    c.ended(1);
    let p = Phone::on(folder, StandIn::kept(keystore.path()));
    c.signed_in(2);
    p.up();
    let second: Vec<_> = c.all().into_iter().filter(|(line, _)| *line == 2).map(|(_, m)| m["type"].clone()).collect();
    assert_eq!(second[..2], [json!("phone_hello"), json!("phone_proof")]);
}

#[test]
fn a_code_that_cannot_be_used_is_said_in_words() {
    let p = Phone::new();
    let c = Computer::start();
    let whole = c.code();
    for (code, words) in [
        ("https://example.org", "not a code of Code Arena"),
        ("CODEARENA2:abc", "newer"),
        (&whole[..60], "not the whole code"),
        (&c.code_again(), "not paired with SHOP-PC"),
    ] {
        p.shell.forget();
        p.says(json!({"type": "shell_code", "text": code}));
        let said = p.pairing("failed");
        assert!(said["text"].as_str().unwrap().contains(words), "{code}: {said}");
    }
    // A phone without a screen lock has no key for a yes.
    p.shell.forget();
    p.says(json!({"type": "shell_keys", "who": STANDARD.encode(p.shell.spki(Key::Who))}));
    p.says(json!({"type": "shell_code", "text": whole}));
    assert!(p.pairing("failed")["text"].as_str().unwrap().contains("screen lock"));
    assert_eq!(c.connections(), 0);
}

/// "Show the code again": a paired phone takes the addresses and dials, and nobody is paired anew.
#[test]
fn new_addresses_are_taken_from_a_code_by_a_phone_that_is_paired() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    // The computer says where it is: where this phone will not find it.
    c.welcome(json!({"addresses": [], "port": 1}));
    p.shell.forget();
    c.cut();
    c.signed_in(2);
    p.up();
    p.shell.forget();
    c.cut();
    p.shell.page(|m| m["type"] == "app_state" && m["computer"]["away"] == true);
    p.shell.forget();
    c.welcome(json!({}));
    p.says(json!({"type": "shell_code", "text": c.code_again()}));
    p.pairing("paired");
    c.signed_in(3);
    p.up();
    assert_eq!(c.names().iter().filter(|n| *n == "phone_pair").count(), 1);
    assert!(!p.shell.shells().iter().any(|m| m["type"] == "show_sheet"));
}

/// A code read while the one before still waits takes its place.
#[test]
fn a_second_code_ends_the_first_pairing() {
    let (a, b) = (Computer::start(), Computer::other(([127, 0, 0, 1], 0).into()));
    a.lets(Lets::Asks);
    let p = Phone::new();
    p.reads(&a.code(), "allow");
    p.pairing("waits");
    p.reads(&b.code(), "allow");
    a.ended(1);
    b.signed_in(1);
    assert_eq!(p.up()["computers"].as_array().unwrap().len(), 1);
}

/// Paired with a second one while the first still asks its person: the new line is taken up, and the other sign-in ends.
#[test]
fn a_line_that_pairing_made_does_not_wait_for_another_computer() {
    let (a, b) = (Computer::start(), Computer::other(([127, 0, 0, 1], 0).into()));
    let p = Phone::paired(&a);
    // Nobody presses anything there, so that sign-in would go on for as long as this test.
    a.lets(Lets::Asks);
    a.cut();
    a.heard(is("phone_proof"));
    p.reads(&b.code(), "allow");
    b.heard(is("phone_list"));
    a.ended(2);
    assert_eq!(b.connections(), 1);
}

/// One computer at a time: the page chooses, and the line to the one before ends.
#[test]
fn another_of_the_paired_computers_is_shown_when_the_page_asks() {
    let (a, b) = (Computer::start(), Computer::other(([127, 0, 0, 1], 0).into()));
    let p = Phone::paired(&a);
    p.reads(&b.code(), "allow");
    b.signed_in(1);
    a.ended(1);
    let shown = |id: String| {
        move |m: &Value| {
            let all = m["computers"].as_array().into_iter().flatten();
            let shown: Vec<_> = all.filter(|c| c["shown"] == true).collect();
            m["computer"]["away"] == false && shown.len() == 1 && shown[0]["id"] == id
        }
    };
    p.shell.page(shown(b.id()));
    p.shell.forget();
    p.page(json!({"type": "page_computer", "id": a.id()}));
    b.ended(1);
    a.signed_in(2);
    let state = p.shell.page(shown(a.id()));
    assert_eq!(state["computers"].as_array().unwrap().len(), 2);
    // One that is not paired changes nothing, and that is said.
    p.page(json!({"type": "page_computer", "id": "ab".repeat(32), "n": 6}));
    let note = p.shell.page(|m| m["type"] == "app_note" && m["n"] == 6);
    assert!(note["text"].as_str().unwrap().contains("not paired"), "{note}");
    p.page(json!({"type": "phone_flows"}));
    a.heard(is("phone_flows"));
}

/// What the page says after it chose another computer is never said to the one before, though that line still stands for
/// a moment: its sessions are not the other's.
#[test]
fn nothing_goes_to_the_computer_that_was_shown_before() {
    let (a, b) = (Computer::start(), Computer::other(([127, 0, 0, 1], 0).into()));
    let p = Phone::paired(&a);
    p.reads(&b.code(), "allow");
    b.signed_in(1);
    a.ended(1);
    p.shell.page(|m| m["computers"].as_array().is_some_and(|c| c.len() == 2) && m["computer"]["away"] == false);
    for (n, to) in [&a, &b, &a, &b].into_iter().enumerate() {
        p.page(json!({"type": "page_computer", "id": to.id()}));
        p.page(json!({"type": "phone_stop", "row": format!("s:of-{}", to.id()), "turn": n}));
    }
    // Whether the line to the last one was dialled anew or had not ended yet is all the same.
    let until = Instant::now() + computer::WAIT;
    while !b.names().iter().any(|n| n == "phone_flows") {
        assert!(Instant::now() < until);
        p.page(json!({"type": "phone_flows"}));
        std::thread::sleep(Duration::from_millis(20));
    }
    for c in [&a, &b] {
        for (_, m) in c.all().iter().filter(|(_, m)| m["type"] == "phone_stop") {
            assert_eq!(m["session"], format!("of-{}", c.id()));
        }
    }
}

/// "Everything" taken off the phone while the computer still asks its person: the pairing ends, and an Allow that comes
/// after it pairs nobody.
#[test]
fn a_pairing_under_way_ends_when_everything_is_taken_off_the_phone() {
    let c = Computer::start();
    c.lets(Lets::Asks);
    let p = Phone::new();
    p.reads(&c.code(), "allow");
    p.pairing("waits");
    p.shell.forget();
    p.says(json!({"type": "shell_forget", "what": "everything"}));
    c.ended(1);
    c.press(Ok(()));
    p.shell.shell(|m| m["type"] == "show_settings" && m["computers"] == json!([]));
    p.shell.front(&p.engine, true);
    p.page(json!({"type": "phone_flows"}));
    let note = p.shell.page(|m| m["type"] == "app_note" && m["of"] == "phone_flows");
    assert!(note["text"].as_str().unwrap().contains("No computer is paired"), "{note}");
    assert!(!holds(&p.files(), c.id().as_bytes()));
    assert!(!p.shell.shells().iter().any(|m| m["type"] == "show_pairing"));
    assert_eq!(c.connections(), 1);
}

/// "Close" on the six digits while the computer still asks its person: the line there ends, an Allow that comes after it
/// pairs nobody, and nothing more is told that would bring the digits back.
#[test]
fn a_pairing_ends_when_the_person_closes_the_six_digits() {
    let c = Computer::start();
    c.lets(Lets::Asks);
    let p = Phone::new();
    p.reads(&c.code(), "allow");
    p.pairing("waits");
    p.shell.forget();
    p.says(json!({"type": "shell_pairing_end"}));
    c.ended(1);
    c.press(Ok(()));
    // Told after it, so that whatever the pairing still had to say would have come before.
    p.page(json!({"type": "page_open", "what": "about"}));
    p.shell.shell(|m| m["type"] == "show_settings" && m["computers"] == json!([]));
    assert!(!p.shell.shells().iter().any(|m| m["type"] == "show_pairing"), "{:?}", p.shell.shells());
    assert!(!p.kept().exists() && !holds(&p.files(), c.id().as_bytes()));
    assert_eq!(c.connections(), 1);
    // The next code is as good as the first was.
    p.reads(&c.code(), "allow");
    p.pairing("paired");
    p.up();
}

/// What is read after a Close is answered as ever, also where no sheet and no Allow come before the answer: the shell
/// passes over what it is shown only until the next code is read.
#[test]
fn a_code_read_after_the_digits_were_closed_is_answered_with_no_sheet_too() {
    let (c, other) = (Computer::start(), Computer::other(([127, 0, 0, 1], 0).into()));
    let p = Phone::paired(&c);
    other.lets(Lets::Asks);
    p.reads(&other.code(), "allow");
    p.pairing("waits");
    p.says(json!({"type": "shell_pairing_end"}));
    other.ended(1);
    p.shell.forget();
    p.says(json!({"type": "shell_code", "text": "not a code"}));
    p.pairing("failed");
    p.shell.forget();
    p.says(json!({"type": "shell_code", "text": c.code_again()}));
    p.pairing("paired");
    assert!(!p.shell.shells().iter().any(|m| m["type"] == "show_sheet"), "{:?}", p.shell.shells());
}

/// With no pairing under way it does nothing, and one that was gone through with stays.
#[test]
fn closing_the_digits_after_the_pairing_leaves_the_computer_paired() {
    let c = Computer::start();
    let p = Phone::new();
    p.says(json!({"type": "shell_pairing_end"}));
    let p = p.pairs(&c);
    p.says(json!({"type": "shell_pairing_end"}));
    p.page(json!({"type": "phone_flows"}));
    c.heard(is("phone_flows"));
    assert_eq!(c.connections(), 1);
    assert!(p.kept().exists());
}

// ---- the line ----

#[test]
fn after_a_cut_it_comes_back_by_itself_and_says_since_when_it_was_away() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    p.shell.forget();
    c.away(true);
    c.cut();
    let state = p.shell.page(|m| m["type"] == "app_state" && m["computer"]["away"] == true);
    assert_eq!(state["computer"]["since"], 1_798_207_320_000_i64);
    let top = state["top"].as_str().unwrap();
    assert!(top.starts_with("SHOP-PC is away since ") && !top.contains("Arena"), "{top}");
    // Buttons that need the computer are not drawn.
    assert_eq!((&state["can"], &state["rights"]), (&json!([]), &json!([])));
    p.shell.forget();
    // It goes on trying without a word of anybody's: the third connection comes after a wait of a second or two.
    c.came(3);
    c.away(false);
    c.signed_in(2);
    p.up();
}

/// The app in front again, or another network: it dials at once, whatever the wait had grown to. Held against a phone
/// that is told nothing and has as long to wait: no clock of the test's is asked.
#[test]
fn it_dials_at_once_when_the_app_comes_to_the_front_and_when_the_network_changes() {
    let all: Vec<_> = (0..3).map(|_| Computer::start()).map(|c| (Phone::paired(&c), c)).collect();
    for (_, c) in &all {
        c.away(true);
        c.cut();
    }
    // After the fifth connection the next would come in 16 seconds.
    for (_, c) in &all {
        c.came(5);
        c.away(false);
    }
    let [(front, a), (network, b), (_told_nothing, waits)] = &all[..] else { unreachable!() };
    front.shell.front(&front.engine, true);
    network.says(json!({"type": "shell_network", "up": true}));
    a.signed_in(2);
    b.signed_in(2);
    assert_eq!(waits.connections(), 5);
}

#[test]
fn a_silent_computer_is_away_and_an_idle_line_stays() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    // Both say `alive` when nothing else is said.
    c.heard_so_many(3, is("alive"));
    assert_eq!(c.connections(), 1);
    p.shell.forget();
    c.lets(Lets::Silent);
    p.shell.page(|m| m["type"] == "app_state" && m["computer"]["away"] == true);
}

/// Behind for half a minute with nothing watched, the line is let go and nothing is dialled until the app is back.
#[test]
fn behind_the_line_is_let_go_and_in_front_it_is_there_again() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    p.shell.front(&p.engine, false);
    p.shell.front(&p.engine, true);
    let since = Instant::now();
    p.shell.front(&p.engine, false);
    c.ended(1);
    assert!(since.elapsed() >= Duration::from_secs(30), "{:?}", since.elapsed());
    // Let go is not away: nobody looks, and nothing is wrong.
    assert!(!p.shell.pages().iter().any(|m| m["computer"]["away"] == true));
    assert_eq!(c.connections(), 1);
    p.shell.front(&p.engine, true);
    c.signed_in(2);
}

/// The addresses in their turn: where nobody is, where another machine answers, then the computer.
#[cfg(target_os = "linux")]
#[test]
fn it_goes_on_to_the_next_address_past_an_empty_one_and_past_another_machine() {
    let c = Computer::start();
    let wrong = Computer::other(([127, 0, 0, 3], c.at.port()).into());
    let p = Phone::new();
    p.reads(&c.code_by(&[[127, 0, 0, 2].into(), [127, 0, 0, 3].into()]), "allow");
    c.signed_in(1);
    p.up();
    wrong.ended(1);
    assert_eq!(wrong.bytes(), 0);
    // The one that worked is the first the next time.
    c.cut();
    c.signed_in(2);
    assert_eq!(wrong.connections(), 1);
}

/// The chats, words and names of a computer that a phone keeps: all of it is there before the test goes on.
const OF_IT: [&str; 4] = ["The till's code", "A word for the till", "Words on their way", "It is on the note."];

fn keeps_much(p: &Phone, c: &Computer) {
    p.page(json!({"type": "page_ready"}));
    let row = json!({"id": "a1", "session": "a1", "kind": "chat", "state": "idle", "title": OF_IT[0], "updated": 5,
        "follow": true, "write": true});
    c.say(json!({"type": "phone_list", "part": "first", "rows": [row], "at": 5}));
    p.shell.page(|m| m["type"] == "phone_list" && m.to_string().contains("s:a1"));
    p.page(json!({"type": "page_draft", "row": "s:a1", "text": OF_IT[1]}));
    p.page(json!({"type": "phone_follow", "row": "s:a1"}));
    p.page(json!({"type": "phone_send", "row": "s:a1", "key": "k1", "text": OF_IT[2], "when": "now"}));
    c.heard(is("phone_send"));
    c.say(json!({"type": "state", "session": "a1", "mode": "ask", "running": false, "title": OF_IT[0],
        "messages": [{"role": "user", "text": "What is it?", "turn": 1, "q": 1},
            {"role": "assistant", "text": OF_IT[3], "turn": 1}], "earlier": 0, "first_turn": 1}));
    p.shell.page(is("state"));
    let until = Instant::now() + shell::WAIT;
    while !OF_IT.iter().all(|m| holds(&p.files(), m.as_bytes())) {
        assert!(Instant::now() < until, "it was not kept to begin with");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// It is said, and nothing of the computer is on the phone any more.
fn is_wiped(p: &Phone, c: &Computer) {
    let note = p.shell.page(|m| m["type"] == "app_note" && m["text"].as_str().is_some_and(|t| t.contains("removed")));
    assert!(note["text"].as_str().unwrap().contains("SHOP-PC"), "{note}");
    let state = p.shell.page(|m| m["type"] == "app_state" && m["computer"]["known"] == false);
    assert_eq!((&state["computers"], state.get("top")), (&json!([]), None));
    p.shell.shell(|m| m["type"] == "show_settings" && m["computers"] == json!([]));
    let files = p.files();
    for mark in OF_IT.into_iter().chain([c.id().as_str()]) {
        assert!(!holds(&files, mark.as_bytes()), "{mark} is still there");
    }
    p.page(json!({"type": "phone_list", "n": 5}));
    assert_eq!(p.shell.page(|m| m["n"] == 5)["rows"], json!([]));
}

/// A phone that was stolen is mostly away when it is removed: it hears so when it dials the next time, from the paired
/// computer itself, and keeps nothing of it. The same phone may have been switched off meanwhile.
#[test]
fn a_phone_removed_while_it_was_away_keeps_nothing_once_it_dials() {
    for off in [false, true] {
        let c = Computer::start();
        let keystore = tempfile::tempdir().unwrap();
        let folder = Arc::new(tempfile::tempdir().unwrap());
        let p = Phone::on(folder.clone(), StandIn::kept(keystore.path())).pairs(&c);
        keeps_much(&p, &c);
        p.shell.forget();
        c.forget_phone();
        let p = if off {
            drop(p);
            c.ended(1);
            let p = Phone::on(folder, StandIn::kept(keystore.path()));
            // Before the page is there nobody could read what is said: it hears it as it comes.
            c.came(2);
            c.ended(2);
            p.page(json!({"type": "page_ready"}));
            p
        } else {
            c.cut();
            p
        };
        is_wiped(&p, &c);
        // And it does not dial any more, by itself or with the person back. This can only be waited for.
        p.shell.front(&p.engine, true);
        std::thread::sleep(Duration::from_secs(3));
        assert_eq!(c.connections(), 2, "switched off: {off}");
        // Paired anew it is a phone as any.
        p.shell.forget();
        let p = p.pairs(&c);
        assert!(holds(&p.files(), c.id().as_bytes()));
    }
}

/// Whoever stands at the computer's address without its key wipes nothing, whatever they would say: the line ends at
/// their certificate, before a word of theirs is read. One with the computer's own certificate and not its key is the
/// same.
#[test]
fn nobody_but_the_paired_computer_makes_a_phone_forget() {
    for copied in [false, true] {
        let mut c = Computer::start();
        let p = Phone::paired(&c);
        keeps_much(&p, &c);
        p.shell.forget();
        let (at, id) = (c.at, c.id());
        c = Computer::in_its_place(c, copied);
        c.lets(Lets::Not("not_paired"));
        assert_eq!(c.at, at);
        p.shell.front(&p.engine, true);
        c.came(1);
        let state = p.shell.page(|m| m["type"] == "app_state" && m["computer"]["away"] == true);
        assert_eq!(state["computer"]["known"], true);
        c.came(3);
        assert_eq!(c.bytes(), 0);
        let files = p.files();
        for mark in OF_IT.into_iter().chain([id.as_str()]) {
            assert!(holds(&files, mark.as_bytes()), "{mark} is gone (copied: {copied})");
        }
    }
}

/// The person comes to the app until `is` is so. Once would not do: the computer is through with a line a moment before
/// the phone has read its no, and who came just then is told that no and has to come again.
fn comes(p: &Phone, is: &dyn Fn() -> bool) {
    let until = Instant::now() + computer::WAIT;
    while !is() {
        assert!(Instant::now() < until, "the computer was not asked again");
        p.shell.front(&p.engine, true);
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Every other no of the computer's own, one said before the phone proved anything, and a line that is cut there: none of
/// them takes a thing off the phone. Known again, it is let in as it was.
#[test]
fn no_other_refusal_and_no_cut_makes_a_phone_forget() {
    for no in [
        Lets::Not("bad_proof"),
        Lets::Not("denied"),
        Lets::Not("full"),
        Lets::Not("off"),
        Lets::Not("wrong"),
        Lets::Not("app_old"),
        Lets::NotAtHello("not_paired"),
        Lets::Cuts,
    ] {
        let c = Computer::start();
        let p = Phone::paired(&c);
        keeps_much(&p, &c);
        p.shell.forget();
        c.lets(no.clone());
        c.cut();
        c.ended(2);
        let state = p.shell.page(|m| m["type"] == "app_state" && m["computer"]["away"] == true);
        assert_eq!(state["computer"]["known"], true, "{no:?}");
        // The person is back: it is asked once more, and has all it had.
        comes(&p, &|| c.all().iter().any(|(line, _)| *line >= 3));
        c.ended(3);
        let files = p.files();
        for mark in OF_IT.into_iter().chain([c.id().as_str()]) {
            assert!(holds(&files, mark.as_bytes()), "{no:?}: {mark} is gone");
        }
        p.shell.forget();
        c.lets(Lets::In);
        comes(&p, &|| c.is_in(2));
        p.up();
        assert!(!p.shell.pages().iter().any(|m| m["computer"]["known"] == false), "{no:?}");
    }
}

/// The computer says on the line that is in that this phone is removed: nothing of it is on the phone any more, it is
/// said in words, and the phone does not dial.
#[test]
fn a_phone_told_that_it_is_removed_keeps_nothing_of_that_computer() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    keeps_much(&p, &c);
    p.shell.forget();
    // The phone would be let in still: that it does not dial is its own doing.
    c.say(json!({"type": "phone_bye", "why": "removed"}));
    is_wiped(&p, &c);
    p.shell.front(&p.engine, true);
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(c.connections(), 1);
}

/// A newer program takes over there: it is dialled again at once.
#[test]
fn a_bye_for_a_newer_program_is_dialled_again() {
    let c = Computer::start();
    let _p = Phone::paired(&c);
    c.say(json!({"type": "phone_bye", "why": "newer"}));
    c.signed_in(2);
}

/// A phone that was long away waits for the person at the computer, and is in after their yes.
#[test]
fn a_phone_long_away_waits_for_the_person_at_the_computer() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    c.lets(Lets::Asks);
    p.shell.forget();
    c.cut();
    let state = p.shell.page(|m| m["type"] == "app_state" && m["top"].as_str().is_some_and(|t| t.contains("Allow")));
    assert_eq!(state["computer"]["name"], "SHOP-PC");
    c.press(Ok(()));
    c.signed_in(2);
    p.up();
}

/// Who was told no there is asked about again when the person comes back to the app, and not because they left it or
/// went into another network.
#[test]
fn a_no_at_the_computer_is_not_asked_again_before_the_person_is_back() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    c.lets(Lets::Asks);
    c.press(Err("denied"));
    p.shell.forget();
    c.cut();
    p.shell.page(|m| m["type"] == "app_state" && m["top"].as_str().is_some_and(|t| t.contains("did not let")));
    p.says(json!({"type": "shell_network", "up": true}));
    p.shell.front(&p.engine, false);
    // It would have dialled at once.
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(c.connections(), 2);
    c.press(Ok(()));
    p.shell.front(&p.engine, true);
    c.signed_in(2);
}

/// The computer's version says that a newer app is out, where GitHub is out of reach; the switch is over that too.
#[test]
fn a_newer_version_the_computer_has_is_said_unless_that_is_switched_off() {
    let c = Computer::start();
    c.welcome(json!({"version": "2.14.0"}));
    let p = Phone::paired(&c);
    let newer = p.shell.shell(is("show_newer"));
    assert_eq!(newer["version"], "2.14.0");
    assert_eq!(newer["url"], "https://github.com/Binchitects/code-arena/releases/latest");
    p.shell.page(|m| m["type"] == "app_state" && m["newer"] == "2.14.0");
    p.shell.forget();
    p.says(json!({"type": "shell_setting", "name": "newer", "on": false}));
    p.shell.page(|m| m["type"] == "app_state" && m.get("newer").is_none());
    assert_eq!(p.shell.shell(is("show_settings"))["newer"], false);
    p.shell.forget();
    c.cut();
    c.signed_in(2);
    p.up();
    p.page(json!({"type": "phone_flows"}));
    c.heard(is("phone_flows"));
    assert!(p.shell.pages().iter().all(|m| m.get("newer").is_none()));
    assert!(!p.shell.shells().iter().any(|m| m["type"] == "show_newer"));
}

#[test]
fn rights_changed_on_the_computer_are_told_to_the_page() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    c.say(json!({"type": "phone_rights", "rights": ["look"]}));
    p.shell.page(|m| m["type"] == "app_state" && m["rights"] == json!(["look"]));
}

/// A computer of a later version names what it can by words this app does not know: the known ones count.
#[test]
fn a_word_of_can_that_is_not_known_does_not_keep_the_phone_out() {
    let c = Computer::start();
    c.welcome(json!({"can": ["find", "holograms"], "more": {"a": 1}}));
    let p = Phone::paired(&c);
    assert_eq!(p.up()["can"], json!(["find"]));
}

#[test]
fn a_computer_taken_off_the_phone_is_gone_from_the_disk_and_its_line_ends() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    assert!(holds(&p.files(), c.id().as_bytes()));
    p.shell.forget();
    p.says(json!({"type": "shell_forget", "what": "computer", "id": c.id()}));
    c.ended(1);
    let state = p.shell.page(|m| m["type"] == "app_state" && m["computer"]["known"] == false);
    assert_eq!(state["computers"], json!([]));
    p.shell.shell(|m| m["type"] == "show_settings" && m["computers"] == json!([]));
    assert!(!holds(&std::fs::read(p.kept()).unwrap_or_default(), c.id().as_bytes()));
    p.shell.front(&p.engine, true);
    p.page(json!({"type": "phone_flows"}));
    p.shell.page(|m| m["type"] == "app_note" && m["of"] == "phone_flows");
    assert_eq!(c.connections(), 1);
}

// ---- what goes over it ----

/// Every word of the page's that is the computer's goes over the line with the session in the row's place, and its
/// number is the page's own again in the answer.
#[test]
fn what_the_page_says_reaches_the_computer_with_the_session_in_the_rows_place() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    let mut said = Vec::new();
    for m in examples(Way::PageToEngine) {
        let name = m["type"].as_str().unwrap().to_string();
        if names::PAGE_PASSES.contains(&name.as_str()) {
            p.page(m.clone());
            said.push(m);
        }
    }
    assert!(said.len() >= names::PAGE_PASSES.len());
    p.page(json!({"type": "phone_flows", "n": 1000}));
    c.heard_so_many(2, is("phone_flows"));
    let heard: Vec<Value> = c
        .all()
        .into_iter()
        .map(|(_, m)| m)
        .filter(|m| names::PAGE_PASSES.contains(&m["type"].as_str().unwrap()))
        .collect();
    for (said, heard) in said.iter().zip(&heard) {
        let mut want = said.clone();
        let fields = want.as_object_mut().unwrap();
        fields.remove("n");
        if let Some(row) = fields.remove("row") {
            fields.insert("session".into(), json!(row.as_str().unwrap().strip_prefix("s:").unwrap()));
        }
        let mut heard = heard.clone();
        heard.as_object_mut().unwrap().remove("n");
        assert_eq!(heard, want);
    }
    // The engine counts for itself on the line, and gives the page its own number back.
    let n = heard.last().unwrap()["n"].clone();
    c.say(json!({"type": "phone_flows", "n": n, "flows": []}));
    assert_eq!(p.shell.page(is("phone_flows"))["n"], 1000);
}

/// Every message a followed session tells reaches the page with rows in the sessions' place, at every depth.
#[test]
fn what_the_computer_tells_reaches_the_page_with_rows() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    let mut said = 0;
    for m in examples(Way::ComputerToPhone) {
        if names::TO_PAGE_PASSES.contains(&m["type"].as_str().unwrap()) {
            let mut m = m.clone();
            m.as_object_mut().unwrap().remove("n");
            c.say(m);
            said += 1;
        }
    }
    // A call's own arguments may have a `session`: it is the call's word and stays as it is.
    c.say(json!({"type": "tool_start", "session": "s1", "name": "x", "arguments": {"session": "mine"}}));
    p.shell.page(|m| m["type"] == "tool_start" && m["row"] == "s:s1" && m["arguments"]["session"] == "mine");
    let told = p.shell.pages().into_iter().filter(|m| names::TO_PAGE_PASSES.contains(&m["type"].as_str().unwrap()));
    let told: Vec<_> = told.collect();
    assert_eq!(told.len(), said + 1);
    assert!(told.iter().any(|m| m["type"] == "phone_new" && m["row"].as_str().is_some_and(|r| r.starts_with("s:"))));
    assert!(told.iter().any(|m| {
        m["type"] == "phone_flows"
            && m["flows"].to_string().contains("\"row\":\"s:")
            && !m.to_string().contains("\"session\"")
    }));
}

/// The longest line of the page's goes, though the engine puts a number of its own and the word `session` in, with the
/// longest name there is: whatever is longer the page is told of, and the line lives.
#[test]
fn the_longest_line_of_the_page_fits_the_line_to_the_computer() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    p.page(json!({"type": "page_ready"}));
    let asked = c.heard(is("phone_list"));
    let session = "\u{1}".repeat(names::ID);
    c.say(json!({"type": "phone_list", "n": asked["n"], "part": "first", "at": 1, "rows": [{
        "id": "t", "kind": "task", "state": "working", "session": session, "title": "A task", "updated": 1,
        "follow": true, "write": true,
    }]}));
    p.shell.page(|m| m["type"] == "phone_list" && m["rows"][0]["row"] == "j:t");
    let picked = vec!["x".repeat(512); 20];
    let answer = |text: usize| json!({"picked": picked, "text": "y".repeat(text)});
    let with = |last: usize| {
        let mut answers = vec![answer(16 * 1024); 19];
        answers.push(answer(last));
        json!({"type": "question_answer", "row": "j:t", "id": 1, "answers": answers}).to_string()
    };
    let line = with(limits::LINE_TO_ENGINE - with(0).len());
    assert_eq!(line.len(), limits::LINE_TO_ENGINE);
    p.engine.page(line.as_bytes());
    let heard = c.heard(is("question_answer"));
    assert_eq!(heard["session"], session);
    // It really was made longer, and still is one the computer takes: its line end is the one more.
    let long = heard.to_string().len() + 1;
    assert!(limits::LINE_TO_ENGINE < long && long <= limits::LINE_TO_COMPUTER, "{long}");

    p.engine.page((line + " ").as_bytes());
    let note = p.shell.page(is("app_note"));
    assert!(note["text"].as_str().unwrap().contains("too long"), "{note}");
    p.page(json!({"type": "phone_flows"}));
    c.heard(is("phone_flows"));
    assert_eq!(c.names().iter().filter(|n| *n == "question_answer").count(), 1);
    assert_eq!(c.connections(), 1);
}

#[test]
fn a_refusal_is_said_in_words_with_what_it_is_about() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    p.page(json!({"type": "phone_send", "n": 3, "row": "s:a", "text": "/mode yolo", "key": "k9", "when": "now"}));
    let sent = c.heard(is("phone_send"));
    c.say(json!({"type": "phone_refused", "n": sent["n"], "of": "phone_send", "session": "a", "key": "k9", "why": "words"}));
    let note = p.shell.page(is("app_note"));
    assert_eq!(
        (&note["n"], &note["row"], &note["key"], &note["of"]),
        (&json!(3), &json!("s:a"), &json!("k9"), &json!("phone_send"))
    );
    assert!(note["text"].as_str().unwrap().contains("SHOP-PC"), "{note}");
    // A row that is no session of the computer's is not made one.
    p.page(json!({"type": "phone_changes", "n": 4, "row": "c:chat-1"}));
    p.shell.page(|m| m["type"] == "app_note" && m["n"] == 4);
    p.page(json!({"type": "phone_flows"}));
    c.heard(is("phone_flows"));
    assert!(!c.names().iter().any(|n| n == "phone_changes"));
}

/// What stood in a row's box is told when the page first asks for the row, before the answer, once after each reload.
#[test]
fn a_draft_is_told_when_its_row_is_opened() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    p.page(json!({"type": "page_draft", "row": "s:a", "text": "half a sent"}));
    for _ in 0..2 {
        p.shell.forget();
        p.page(json!({"type": "page_ready"}));
        p.page(json!({"type": "phone_follow", "row": "s:a"}));
        assert_eq!(p.shell.page(is("app_draft")), json!({"type": "app_draft", "row": "s:a", "text": "half a sent"}));
        p.page(json!({"type": "phone_follow", "row": "s:a"}));
        p.page(json!({"type": "phone_open_nothing"}));
        p.page(json!({"type": "page_ready"}));
        p.shell.page(is("app_state"));
        assert_eq!(p.shell.pages().iter().filter(|m| m["type"] == "app_draft").count(), 1);
    }
}

/// A shell whose page breaks once, where it is told to: the engine's parts have a fault and start once more.
struct Breaks(Arc<StandIn>, AtomicBool);

impl Shell for Breaks {
    fn to_page(&self, lines: &str) {
        self.0.to_page(lines);
    }
    fn to_shell(&self, line: &str) {
        self.0.to_shell(line);
        assert!(!self.1.swap(false, Ordering::SeqCst), "asked for by the test");
    }
    fn sign(&self, ask: u64, key: Key, sheet: u64, text: &[u8]) {
        self.0.sign(ask, key, sheet, text);
    }
    fn wrap(&self, ask: u64, open: bool, bytes: &[u8]) {
        self.0.wrap(ask, open, bytes);
    }
}

/// After a fault the line is there again once the shell said its keys and where the app is, as after a start: the
/// engine's new parts know neither.
#[test]
fn after_a_fault_the_line_comes_back_when_the_shell_says_its_keys_again() {
    let c = Computer::start();
    let (folder, shell) = (Arc::new(tempfile::tempdir().unwrap()), StandIn::new());
    let breaks = Arc::new(Breaks(shell.clone(), AtomicBool::new(false)));
    let setup = json!({"folder": folder.path(), "name": "Pixel 8", "app": "2.13.0"}).to_string();
    let engine = Arc::new(Engine::start(setup.as_bytes(), breaks.clone()).unwrap());
    shell.give_to(&engine);
    shell.say_keys(&engine);
    shell.front(&engine, true);
    let p = Phone { engine, shell, folder }.pairs(&c);
    p.shell.forget();
    breaks.1.store(true, Ordering::SeqCst);
    p.page(json!({"type": "page_open", "what": "about"}));
    assert_eq!(p.shell.shell(is("show_fault"))["down"], false);
    c.ended(1);
    p.shell.say_keys(&p.engine);
    p.shell.front(&p.engine, true);
    c.signed_in(2);
    p.up();
}
