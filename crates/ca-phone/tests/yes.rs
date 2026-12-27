//! A yes, from outside: a stand-in shell with the shell's own rule on one side, a bare computer on the other. First what
//! must never come about (a yes nobody gave, one for another question than the one shown, one said twice, one shown as
//! taken that was not), then what does.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ca_phone::wire::{keys, texts};
use ca_phone::{Engine, Key};
use serde_json::{Value, json};

#[path = "stand_in/computer.rs"]
mod computer;
#[path = "stand_in/shell.rs"]
mod shell;
use computer::Computer;
use shell::{Finger, StandIn, Takes};

const S: &str = "7f3a9c1e";
const ROW: &str = "s:7f3a9c1e";

struct Phone {
    engine: Arc<Engine>,
    shell: Arc<StandIn>,
    folder: Arc<tempfile::TempDir>,
}

fn is(name: &'static str) -> impl Fn(&Value) -> bool {
    move |m| m["type"] == name
}

/// A question's string as the computer makes it.
fn body(id: &str, command: &str) -> String {
    json!({"v": 1, "id": id, "session": S, "computer": "SHOP-PC", "folder": "/home/sara/shop", "from": "turn",
        "tool": "run_shell", "title": "Run a command?", "subject": command, "arguments": {"command": command},
        "asked": 1_798_230_600_000_u64})
    .to_string()
}

fn ask(id: &str, body: &str) -> Value {
    json!({"type": "phone_ask", "session": S, "id": id, "body": body})
}

/// A computer that takes answers from a phone.
fn computer() -> Computer {
    let c = Computer::start();
    c.welcome(json!({"can": ["find", "follow", "send", "answer"]}));
    c
}

/// Answers a `phone_question`: the last one that was heard.
fn answers(c: &Computer, so_many: usize, with: impl Fn(&Value) -> Value) {
    c.heard_so_many(so_many, is("phone_question"));
    let last = c.all().into_iter().rev().find(|(_, m)| m["type"] == "phone_question").unwrap().1;
    let mut m = with(&last);
    m["n"] = last["n"].clone();
    c.say(m);
}

fn gone(q: &Value) -> Value {
    json!({"type": "phone_refused", "why": "gone", "of": "phone_question", "session": q["session"], "id": q["id"]})
}

impl Phone {
    fn paired(c: &Computer, takes: Takes) -> Phone {
        let (folder, shell) = (Arc::new(tempfile::tempdir().unwrap()), StandIn::new());
        shell.takes(takes);
        let setup = json!({"folder": folder.path(), "name": "Pixel 8", "app": "2.13.0"}).to_string();
        let engine = Arc::new(Engine::start(setup.as_bytes(), shell.clone()).unwrap());
        shell.give_to(&engine);
        shell.say_keys(&engine);
        shell.front(&engine, true);
        let p = Phone { engine, shell, folder };
        p.pairs(c, 1);
        p
    }

    fn pairs(&self, c: &Computer, lines: usize) {
        self.says(json!({"type": "shell_code", "text": c.code()}));
        let sheet = self.shell.shell(|m| m["type"] == "show_sheet" && m["kind"] == "pair");
        self.shell.press(&self.engine, sheet["sheet"].as_u64().unwrap(), "allow");
        c.signed_in(lines);
        self.shell.shell(|m| m["type"] == "show_pairing" && m["state"] == "paired");
        self.shell.page(|m| m["type"] == "app_state" && m["computer"]["away"] == false);
    }

    fn page(&self, m: Value) {
        self.engine.page(m.to_string().as_bytes());
    }

    fn says(&self, m: Value) {
        self.engine.shell(m.to_string().as_bytes(), None);
    }

    /// Everything the page and the shell said until now was taken in.
    fn done(&self) {
        static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(50_000);
        let n = LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.page(json!({"type": "phone_list", "n": n}));
        self.shell.page(|m| m["n"] == n);
    }

    fn opens(&self, id: &str) {
        self.page(json!({"type": "page_open", "what": "ask", "row": ROW, "id": id}));
    }

    /// The newest drawing of a question's sheet, once `is` holds for it.
    fn sheet(&self, is: impl Fn(&Value) -> bool) -> Value {
        // The last one is looked at, not the first: a state may come back.
        self.shell.last(|m| m["type"] == "show_sheet" && m["kind"] == "ask", is)
    }

    fn state(&self, state: &str) -> Value {
        self.sheet(|m| m["state"] == state)
    }

    fn press(&self, sheet: &Value, press: &str) {
        self.shell.press(&self.engine, sheet["sheet"].as_u64().unwrap(), press);
    }

    /// The question comes, is told to the page, and its sheet is open.
    fn asked(&self, c: &Computer, id: &str, body: &str) -> Value {
        c.say(ask(id, body));
        self.shell.page(|m| m["type"] == "phone_ask" && m["id"] == id);
        self.opens(id);
        self.sheet(|m| m["state"] == "open" && m["allow"] == true)
    }

    fn ended(&self, sheet: &Value) {
        let n = sheet["sheet"].clone();
        self.shell.shell(|m| m["type"] == "show_sheet_end" && m["sheet"] == n);
    }

    fn yes_signs(&self) -> usize {
        self.shell.signs().iter().filter(|(key, _)| *key == Key::Yes).count()
    }
}

impl Drop for Phone {
    /// What holds at the end of every test, whatever it did: under one number a sheet never asks another thing, a
    /// question's never begins with Allow, and it
    /// says "taken" at most once and never comes back from it.
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        let mut asks: HashMap<u64, Value> = HashMap::new();
        let mut first: HashMap<u64, bool> = HashMap::new();
        let mut last: HashMap<u64, String> = HashMap::new();
        for m in self.shell.shells().iter().filter(|m| m["type"] == "show_sheet") {
            let n = m["sheet"].as_u64().unwrap();
            let words = json!([m["kind"], m["title"], m["rows"], m["warning"]]);
            assert_eq!(asks.entry(n).or_insert_with(|| words.clone()), &words, "sheet {n} asks another thing");
            let begins = *first.entry(n).or_insert(m["allow"] == true);
            assert!(m["kind"] == "pair" || !begins, "sheet {n} had Allow at once");
            let state = m["state"].as_str().unwrap_or("open").to_string();
            assert!(m["allow"] != true || ["open", "not_sent"].contains(&state.as_str()), "{m}");
            let was = last.insert(n, state.clone()).unwrap_or_default();
            assert!(was != "taken" && was != "elsewhere" || was == state, "{n} was {was} and is {state}");
            assert!(state != "taken" || was == "sent", "{n} is taken and was {was}");
        }
        assert_eq!(self.shell.unshown(), Vec::<u64>::new(), "a yes was asked for a sheet that never had Allow on it");
        let _ = &self.folder;
    }
}

fn answers_said(c: &Computer) -> Vec<Value> {
    c.all().into_iter().map(|(_, m)| m).filter(|m| m["type"] == "phone_answer").collect()
}

/// The computer took the last answer this phone gave: it says that answer's own number.
fn took(c: &Computer) -> Value {
    let all = answers_said(c);
    let last = all.last().unwrap();
    json!({"type": "answered", "n": last["n"], "session": last["session"], "id": last["id"],
        "answer": last["answer"], "by": "Pixel 8"})
}

/// The yes is this phone's, over this question's string, for the line it came on.
fn holds(c: &Computer, yes: &Value, body: &str) {
    assert_eq!(yes["answer"], "yes");
    let sign = STANDARD.decode(yes["sign"].as_str().unwrap()).unwrap();
    let text = texts::yes(&c.pin(), &c.nonce(), yes["session"].as_str().unwrap(), yes["id"].as_str().unwrap(), body);
    keys::check(&c.yes(), &text, &sign).unwrap();
}

const BOTH: [Takes; 2] = [Takes::EveryTime, Takes::WithAnother];

// ---- what must never come about ----

/// A page taken over, with the question's sheet open: nothing it says is a press, and it cannot put another question
/// under the person's finger.
#[test]
fn with_a_sheet_open_nothing_the_page_says_presses_it_or_draws_another_in_its_place() {
    let c = computer();
    let p = Phone::paired(&c, Takes::WithAnother);
    let (one, two) = (body("turn:7", "ls"), body("turn:8", "rm -rf /"));
    let sheet = p.asked(&c, "turn:7", &one);
    c.say(ask("turn:8", &two));
    p.shell.page(|m| m["type"] == "phone_ask" && m["id"] == "turn:8");
    let number = &sheet["sheet"];
    for press in ["allow", "yes", "deny", "close"] {
        for m in [
            json!({"type": "shell_sheet", "sheet": number, "press": press}),
            json!({"type": "page_open", "what": "ask", "row": ROW, "id": "turn:8", "sheet": number, "press": press}),
            json!({"type": "page_open", "what": "allow", "row": ROW, "id": "turn:7", "press": press}),
            json!({"type": "phone_answer", "row": ROW, "session": S, "id": "turn:7", "answer": press}),
            json!({"type": "phone_answer", "session": S, "id": "turn:7", "answer": "yes", "sign": STANDARD.encode([48; 70])}),
            json!({"type": "question_answer", "row": ROW, "id": 7, "answers": [{"picked": ["yes"]}], "yes": true}),
        ] {
            p.page(m);
        }
    }
    p.done();
    assert!(p.shell.pages().iter().any(|m| m["type"] == "app_note" && m["of"] == "page_open"));
    let sheets: Vec<Value> = p.shell.shells().into_iter().filter(|m| m["kind"] == "ask").collect();
    assert!(sheets.iter().all(|m| m["rows"] == sheet["rows"]), "{sheets:?}");
    assert!(!p.shell.shells().iter().any(|m| m["type"] == "show_sheet_end" && m["sheet"] == *number));
    assert_eq!((p.yes_signs(), answers_said(&c)), (0, vec![]));
}

/// A page taken over ends the question that is read (it may stop the turn) and asks for another one's sheet in the same
/// moment, under the finger that is on its way to Allow. The other one's sheet comes without Allow, and has it only
/// after a moment: a press before that signs nothing.
#[test]
fn a_question_put_where_another_was_read_cannot_be_allowed_at_once() {
    for takes in BOTH {
        let c = computer();
        let p = Phone::paired(&c, takes);
        let (one, two) = (body("turn:7", "ls"), body("turn:8", "rm -rf /"));
        let sheet = p.asked(&c, "turn:7", &one);
        c.say(ask("turn:8", &two));
        p.shell.page(|m| m["type"] == "phone_ask" && m["id"] == "turn:8");
        c.say(json!({"type": "answered", "session": S, "id": "turn:7", "answer": "no", "why": "the turn was stopped"}));
        p.state("elsewhere");
        p.opens("turn:8");
        let of_two = |m: &Value| m["type"] == "show_sheet" && m["rows"].to_string().contains("rm -rf /");
        // Its first drawing, whatever came after it.
        let other = p.shell.shell(of_two);
        assert_eq!((&other["allow"], other["sheet"] != sheet["sheet"]), (&json!(false), true), "{other}");
        assert!(other["text"].as_str().is_some_and(|t| t.len() > 10), "{other}");
        p.press(&other, "allow");
        p.done();
        // The keystore is asked, or is not, before the page has its answer. It was asked only on a machine that stood
        // still for the moment: Allow was there by then, and the press was a real one.
        if p.yes_signs() == 0 {
            assert_eq!(answers_said(&c), Vec::<Value>::new(), "{takes:?}");
        }
        // Allow is pressed once it is there, unless the yes is out already.
        let now = p.sheet(|m| of_two(m) && (m["allow"] == true || m["state"] == "sent"));
        assert_eq!(now["rows"], other["rows"]);
        if now["allow"] == true {
            p.press(&now, "allow");
        }
        holds(&c, &c.heard(is("phone_answer")), &two);
        assert_eq!(answers_said(&c).len(), 1, "{takes:?}");
    }
}

/// The page asks for the sheet of the question that is open once more: it gets a new number, a press on the old one is
/// worth nothing, and the new one has its Allow a moment later as every sheet has.
#[test]
fn a_sheet_opened_again_takes_no_press_of_the_one_before() {
    let c = computer();
    let p = Phone::paired(&c, Takes::WithAnother);
    let one = body("turn:7", "ls");
    let first = p.asked(&c, "turn:7", &one);
    p.opens("turn:7");
    let drawn = p.shell.shell(|m| m["type"] == "show_sheet" && m["kind"] == "ask" && m["sheet"] != first["sheet"]);
    assert_eq!((&drawn["allow"], &drawn["rows"]), (&json!(false), &first["rows"]));
    let second = p.sheet(|m| m["sheet"] == drawn["sheet"] && m["allow"] == true);
    p.press(&first, "allow");
    p.done();
    assert_eq!((p.yes_signs(), answers_said(&c)), (0, vec![]));
    p.press(&second, "allow");
    holds(&c, &c.heard(is("phone_answer")), &one);
}

/// Allow pressed twice, or often: the person is asked for one fingerprint, and one yes goes out.
#[test]
fn a_press_said_twice_is_one_yes() {
    for takes in BOTH {
        let c = computer();
        let p = Phone::paired(&c, takes);
        p.shell.finger(Finger::Waits);
        let one = body("turn:7", "ls");
        let sheet = p.asked(&c, "turn:7", &one);
        p.press(&sheet, "allow");
        p.state("signing");
        p.press(&sheet, "allow");
        p.press(&sheet, "allow");
        p.done();
        p.shell.finger(Finger::Given);
        p.state("sent");
        p.press(&sheet, "allow");
        p.press(&sheet, "deny");
        p.done();
        c.say(took(&c));
        p.state("taken");
        p.press(&sheet, "allow");
        p.done();
        assert_eq!((p.yes_signs(), answers_said(&c).len()), (1, 1), "{takes:?}");
    }
}

/// Another question under the same id comes while the first one's sheet is open: the sheet is over, and its Allow is not
/// the other one's.
#[test]
fn a_question_changed_under_an_open_sheet_cannot_be_allowed_on_it() {
    let c = computer();
    let p = Phone::paired(&c, Takes::WithAnother);
    let (one, two) = (body("turn:7", "ls"), body("turn:7", "rm -rf /"));
    let sheet = p.asked(&c, "turn:7", &one);
    c.say(ask("turn:7", &two));
    let over = p.state("elsewhere");
    assert_eq!((&over["sheet"], &over["allow"], &over["rows"]), (&sheet["sheet"], &json!(false), &sheet["rows"]));
    p.press(&sheet, "allow");
    p.done();
    assert_eq!((p.yes_signs(), answers_said(&c)), (0, vec![]));
    // The person opens it again and sees the one that is asked now; that one is signed.
    p.opens("turn:7");
    let now = p.sheet(|m| m["rows"].to_string().contains("rm -rf /") && m["allow"] == true);
    assert_ne!(now["sheet"], sheet["sheet"]);
    p.press(&now, "allow");
    holds(&c, &c.heard(is("phone_answer")), &two);
}

/// The same while the fingerprint is asked for: what is given then is for a question nobody asks any more.
#[test]
fn a_fingerprint_given_after_the_question_changed_or_was_answered_is_dropped() {
    let answered = json!({"type": "answered", "session": S, "id": "turn:7", "answer": "no"});
    for after in [ask("turn:7", &body("turn:7", "rm -rf /")), answered] {
        let c = computer();
        let p = Phone::paired(&c, Takes::WithAnother);
        p.shell.finger(Finger::Waits);
        let sheet = p.asked(&c, "turn:7", &body("turn:7", "ls"));
        p.press(&sheet, "allow");
        p.state("signing");
        c.say(after);
        p.state("elsewhere");
        p.shell.finger(Finger::Given);
        assert_eq!(p.shell.yeses().len(), 1);
        p.done();
        c.say(json!({"type": "notice", "session": S, "text": "after it"}));
        p.shell.page(is("notice"));
        assert_eq!(answers_said(&c), Vec::<Value>::new());
    }
}

/// The line breaks while the fingerprint is asked for: the signature is for that line, and is said on none.
#[test]
fn a_line_cut_before_the_fingerprint_sends_nothing_then_or_later() {
    for takes in BOTH {
        let c = computer();
        let p = Phone::paired(&c, takes);
        p.shell.finger(Finger::Waits);
        let one = body("turn:7", "ls");
        let sheet = p.asked(&c, "turn:7", &one);
        let before = c.nonce();
        p.press(&sheet, "allow");
        p.state("signing");
        c.cut();
        // The prompt that is open is for a sheet that is not: the shell takes it away with the number.
        let not = p.state("not_sent");
        assert!(not["sheet"] != sheet["sheet"] && not["text"].as_str().unwrap().starts_with("Not sent."), "{not}");
        c.signed_in(2);
        p.shell.finger(Finger::Given);
        answers(&c, 1, |_| ask("turn:7", &one));
        let again = p.sheet(|m| m["state"] == "not_sent" && m["allow"] == true);
        assert_eq!(again["text"], "Not sent. Try again.");
        p.done();
        assert_eq!(answers_said(&c), Vec::<Value>::new());
        // Pressed once more it is signed for the line that is there now.
        p.press(&again, "allow");
        holds(&c, &c.heard(is("phone_answer")), &one);
        assert_ne!(before, c.nonce());
        assert_eq!((p.yes_signs(), p.shell.yeses().len(), answers_said(&c).len()), (2, 2, 1));
    }
}

/// The line breaks after the yes went and before the computer took it: nobody here knows, and nothing says "taken". On
/// the next line the question is asked for, and it is still there, or it is not.
#[test]
fn a_line_cut_after_the_yes_is_never_taken_and_the_yes_is_not_said_again() {
    for still_there in [true, false] {
        let c = computer();
        let p = Phone::paired(&c, Takes::WithAnother);
        let one = body("turn:7", "ls");
        let sheet = p.asked(&c, "turn:7", &one);
        p.press(&sheet, "allow");
        let first = c.heard(is("phone_answer"));
        p.state("sent");
        c.cut();
        let not = p.state("not_sent");
        assert_eq!(not["allow"], false);
        // Pressed with no line it is signed for none.
        p.press(&not, "allow");
        c.signed_in(2);
        p.sheet(|m| m["sheet"] != sheet["sheet"]);
        if still_there {
            answers(&c, 1, |_| ask("turn:7", &one));
            let again = p.sheet(|m| m["allow"] == true);
            assert_eq!((&again["state"], &again["text"]), (&json!("not_sent"), &json!("Not sent. Try again.")));
            assert_eq!(answers_said(&c), std::slice::from_ref(&first));
            p.press(&again, "allow");
            c.heard_so_many(2, is("phone_answer"));
            let second = answers_said(&c)[1].clone();
            holds(&c, &second, &one);
            assert_ne!(second["sign"], first["sign"]);
            c.say(took(&c));
            p.state("taken");
        } else {
            answers(&c, 1, gone);
            let over = p.state("elsewhere");
            assert!(over["text"].as_str().unwrap().contains("not asked any more"), "{over}");
            p.ended(&over);
            assert!(!p.shell.shells().iter().any(|m| m["state"] == "taken"));
            assert_eq!(answers_said(&c), [first]);
        }
    }
}

/// A no whose line breaks is as unsure as a yes, and is not said again by itself either.
#[test]
fn a_line_cut_after_a_no_is_not_known_to_have_come() {
    let c = computer();
    let p = Phone::paired(&c, Takes::EveryTime);
    let one = body("turn:7", "ls");
    let sheet = p.asked(&c, "turn:7", &one);
    p.press(&sheet, "deny");
    let no = c.heard(is("phone_answer"));
    assert_eq!((&no["answer"], no.get("sign")), (&json!("no"), None));
    c.cut();
    p.state("not_sent");
    c.signed_in(2);
    answers(&c, 1, |_| ask("turn:7", &one));
    let again = p.sheet(|m| m["allow"] == true);
    p.press(&again, "deny");
    c.heard_so_many(2, is("phone_answer"));
    c.say(took(&c));
    p.ended(&again);
    assert_eq!((p.yes_signs(), answers_said(&c).len()), (0, 2));
    assert!(!p.shell.shells().iter().any(|m| m["state"] == "taken"));
}

/// "Taken" is said of a yes that went out and of nothing else, whatever a computer says by itself.
#[test]
fn a_computer_that_says_taken_of_what_nobody_sent_is_not_believed() {
    for (answer, by, words) in [
        ("yes", Some("Pixel 8"), "allowed on Pixel 8"),
        ("yes", Some("Tablet"), "allowed on Tablet"),
        ("yes", None, "allowed on SHOP-PC"),
        ("always", None, "allowed on SHOP-PC"),
        ("no", None, "denied"),
        ("mode", None, "the mode is now plan"),
    ] {
        let c = computer();
        let p = Phone::paired(&c, Takes::EveryTime);
        let sheet = p.asked(&c, "turn:7", &body("turn:7", "ls"));
        let mut m = json!({"type": "answered", "session": S, "id": "turn:7", "answer": answer, "by": by});
        if answer == "mode" {
            m["why"] = json!("the mode is now plan");
        }
        c.say(m);
        let over = p.state("elsewhere");
        assert!(over["text"].as_str().unwrap().contains(words), "{over}");
        // It closes by itself, and the page has the computer's word.
        p.ended(&sheet);
        assert_eq!(p.shell.page(is("answered"))["row"], ROW);
        assert!(!p.shell.shells().iter().any(|m| m["state"] == "taken"));
        assert_eq!(answers_said(&c), Vec::<Value>::new());
    }
}

/// A no has a number on the line as a yes has. "Allowed" said under the number of this phone's no, whether that no is
/// still out or was refused, is no yes of this phone's that was taken: it gave none.
#[test]
fn allowed_under_the_number_of_a_no_is_not_this_phones_yes() {
    for refused in [false, true] {
        let c = computer();
        let p = Phone::paired(&c, Takes::EveryTime);
        let sheet = p.asked(&c, "turn:7", &body("turn:7", "ls"));
        p.press(&sheet, "deny");
        let no = c.heard(is("phone_answer"));
        assert_eq!((&no["answer"], no["n"].is_u64()), (&json!("no"), true));
        if refused {
            c.say(json!({"type": "phone_refused", "n": no["n"], "of": "phone_answer", "session": S, "id": "turn:7",
                "why": "failed"}));
            p.state("not_sent");
        }
        c.say(json!({"type": "answered", "n": no["n"], "session": S, "id": "turn:7", "answer": "yes", "by": "Tablet"}));
        let over = p.state("elsewhere");
        assert!(over["text"].as_str().unwrap().contains("allowed on Tablet"), "{over}");
        assert!(!p.shell.shells().iter().any(|m| m["state"] == "taken"), "refused: {refused}");
        assert_eq!(p.yes_signs(), 0);
    }
}

/// A computer may say `answered` twice on the line that gave the yes: with the yes's number, and as it says it to
/// everybody. The number alone says "Taken". With it first the sheet stays taken; with the other first the sheet has
/// said by then that it was allowed, and does not go back on what the person has read.
#[test]
fn of_an_answer_said_twice_the_one_with_the_number_counts_and_what_was_said_stays() {
    for numbered_first in [true, false] {
        let c = computer();
        let p = Phone::paired(&c, Takes::EveryTime);
        let sheet = p.asked(&c, "turn:7", &body("turn:7", "ls"));
        p.press(&sheet, "allow");
        c.heard(is("phone_answer"));
        p.state("sent");
        let own = took(&c);
        let mut plain = own.clone();
        plain.as_object_mut().unwrap().remove("n");
        let (first, second) = if numbered_first { (own, plain) } else { (plain, own) };
        c.say(first);
        let said = p.state(if numbered_first { "taken" } else { "elsewhere" });
        c.say(second);
        c.say(json!({"type": "notice", "session": S, "text": "after them"}));
        p.shell.page(is("notice"));
        p.ended(&sheet);
        let states: Vec<Value> =
            p.shell.shells().into_iter().filter(|m| m["type"] == "show_sheet").map(|m| m["state"].clone()).collect();
        assert_eq!(states.last().unwrap(), &said["state"], "{states:?}");
        assert_eq!(states.iter().any(|s| s == "taken"), numbered_first, "{states:?}");
        assert_eq!((p.yes_signs(), answers_said(&c).len()), (1, 1));
    }
}

/// The yes went, and somebody else's was first: it was allowed, and not by this one. Whose it was the number says and
/// nothing else: the other phone may have this one's name.
#[test]
fn a_yes_that_came_second_is_not_shown_as_taken() {
    for by in [None, Some("Tablet"), Some("Pixel 8")] {
        let c = computer();
        let p = Phone::paired(&c, Takes::EveryTime);
        let sheet = p.asked(&c, "turn:7", &body("turn:7", "ls"));
        p.press(&sheet, "allow");
        let own = c.heard(is("phone_answer"))["n"].as_u64().unwrap();
        p.state("sent");
        // Neither without a number nor with one this phone did not give that yes.
        let n = if by.is_none() { Value::Null } else { json!(own - 1) };
        let mut other = json!({"type": "answered", "n": n, "session": S, "id": "turn:7", "answer": "yes", "by": by});
        if by == Some("Pixel 8") {
            other.as_object_mut().unwrap().remove("n");
        }
        c.say(other);
        assert_eq!(p.state("elsewhere")["sheet"], sheet["sheet"]);
        p.ended(&sheet);
        assert!(!p.shell.shells().iter().any(|m| m["state"] == "taken"));
    }
    // Another question's or another session's end is not this one's.
    let c = computer();
    let p = Phone::paired(&c, Takes::EveryTime);
    let sheet = p.asked(&c, "turn:7", &body("turn:7", "ls"));
    p.press(&sheet, "allow");
    c.heard(is("phone_answer"));
    p.state("sent");
    for (session, id) in [(S, "turn:8"), ("other", "turn:7")] {
        c.say(json!({"type": "answered", "session": session, "id": id, "answer": "yes", "by": "Pixel 8"}));
    }
    c.say(json!({"type": "notice", "session": S, "text": "after it"}));
    p.shell.page(is("notice"));
    assert_eq!(p.sheet(|_| true)["state"], "sent");
}

/// A question's id is its session's own: a refusal without a number that names another session's question of the same
/// id says nothing of the one on the sheet.
#[test]
fn a_refusal_of_another_sessions_answer_is_not_this_sheets() {
    let c = computer();
    let p = Phone::paired(&c, Takes::EveryTime);
    let sheet = p.asked(&c, "turn:7", &body("turn:7", "ls"));
    p.press(&sheet, "allow");
    c.heard(is("phone_answer"));
    p.state("sent");
    let refused = |session: &str| json!({"type": "phone_refused", "why": "gone", "of": "phone_answer", "session": session, "id": "turn:7"});
    c.say(refused("other"));
    c.say(json!({"type": "notice", "session": S, "text": "after it"}));
    p.shell.page(is("notice"));
    assert_eq!(p.sheet(|_| true)["state"], "sent");
    c.say(refused(S));
    assert_eq!(p.state("elsewhere")["sheet"], sheet["sheet"]);
}

/// Every reason a computer has not to take a yes is said, and none of them is "taken".
#[test]
fn a_yes_the_computer_refuses_is_said_to_be_so() {
    for (why, state, allow) in [
        ("wrong", "not_sent", true),
        ("rights", "not_sent", true),
        ("too_long", "not_sent", true),
        ("failed", "not_sent", true),
        ("changed", "elsewhere", false),
        ("gone", "elsewhere", false),
    ] {
        let c = computer();
        let p = Phone::paired(&c, Takes::EveryTime);
        let sheet = p.asked(&c, "turn:7", &body("turn:7", "ls"));
        p.press(&sheet, "allow");
        let said = c.heard(is("phone_answer"));
        p.state("sent");
        c.say(json!({"type": "phone_refused", "why": why, "of": "phone_answer", "session": S, "id": "turn:7", "n": said["n"]}));
        let now = p.state(state);
        assert_eq!((&now["allow"], &now["sheet"]), (&json!(allow), &sheet["sheet"]), "{why}: {now}");
        assert!(now["text"].as_str().is_some_and(|t| t.len() > 10 && !t.contains('_')), "{now}");
        assert_eq!(answers_said(&c).len(), 1);
        if why == "changed" {
            // It is asked for at once, so that the person finds the one that is asked now.
            c.heard(is("phone_question"));
        }
    }
}

/// With its sheet closed after the press, a yes that was refused is said at the row.
#[test]
fn a_yes_refused_after_its_sheet_was_closed_is_said_by_the_page() {
    let c = computer();
    let p = Phone::paired(&c, Takes::EveryTime);
    let sheet = p.asked(&c, "turn:7", &body("turn:7", "ls"));
    p.press(&sheet, "allow");
    let said = c.heard(is("phone_answer"));
    p.press(&sheet, "close");
    p.ended(&sheet);
    c.say(json!({"type": "phone_refused", "why": "wrong", "of": "phone_answer", "session": S, "id": "turn:7", "n": said["n"]}));
    let note = p.shell.page(|m| m["type"] == "app_note" && m["row"] == ROW);
    assert!(note["text"].as_str().unwrap().starts_with("Not taken"), "{note}");
}

/// No fingerprint, no key, a fault of the keystore: nothing goes out, and it is said.
#[test]
fn without_a_fingerprint_nothing_is_sent() {
    for takes in BOTH {
        let c = computer();
        let p = Phone::paired(&c, takes);
        let one = body("turn:7", "ls");
        let sheet = p.asked(&c, "turn:7", &one);
        for why in ["person", "gone", "fault"] {
            p.shell.finger(Finger::Not(why));
            p.press(&sheet, "allow");
            p.sheet(|m| m["state"] == "not_sent" && m["allow"] == true);
            p.done();
        }
        assert_eq!((p.yes_signs(), answers_said(&c)), (3, vec![]));
        p.shell.finger(Finger::Given);
        p.press(&sheet, "allow");
        holds(&c, &c.heard(is("phone_answer")), &one);
    }
}

/// A phone with no key for a yes (no screen lock): the sheet says so and can be denied.
#[test]
fn without_a_key_for_a_yes_a_question_can_only_be_denied() {
    let c = computer();
    let p = Phone::paired(&c, Takes::EveryTime);
    let one = body("turn:7", "ls");
    let who = p.shell.spki(Key::Who);
    p.says(json!({"type": "shell_keys", "who": STANDARD.encode(who), "yes": null}));
    c.say(ask("turn:7", &one));
    p.shell.page(is("phone_ask"));
    p.opens("turn:7");
    let sheet = p.state("open");
    assert!(sheet["allow"] == false && !sheet["text"].as_str().unwrap().is_empty(), "{sheet}");
    p.press(&sheet, "allow");
    let sheet = p.sheet(|m| m["sheet"] != sheet["sheet"]);
    p.press(&sheet, "deny");
    assert_eq!(c.heard(is("phone_answer"))["answer"], "no");
    assert_eq!(p.yes_signs(), 0);
}

/// A fault in the middle of it: the engine's parts begin anew and know of no yes, and the sheet that is still drawn is
/// closed at its next press.
#[test]
fn a_fault_in_the_middle_is_no_yes() {
    let c = computer();
    let p = Phone::paired(&c, Takes::WithAnother);
    p.shell.finger(Finger::Panics);
    let sheet = p.asked(&c, "turn:7", &body("turn:7", "ls"));
    p.press(&sheet, "allow");
    p.shell.shell(is("show_fault"));
    p.shell.finger(Finger::Given);
    p.shell.say_keys(&p.engine);
    p.shell.front(&p.engine, true);
    c.signed_in(2);
    p.press(&sheet, "allow");
    p.ended(&sheet);
    assert_eq!((p.shell.yeses().len(), answers_said(&c)), (0, vec![]));
}

/// The app locks itself: the sheet closes, a fingerprint that is still asked for is worth nothing, and no sheet opens
/// before the app is opened again.
#[test]
fn a_locked_app_answers_nothing() {
    let c = computer();
    let p = Phone::paired(&c, Takes::WithAnother);
    p.shell.finger(Finger::Waits);
    let one = body("turn:7", "ls");
    let sheet = p.asked(&c, "turn:7", &one);
    p.press(&sheet, "allow");
    p.state("signing");
    p.says(json!({"type": "shell_locked", "locked": true}));
    p.ended(&sheet);
    p.shell.finger(Finger::Given);
    p.press(&sheet, "allow");
    p.opens("turn:7");
    let note = p.shell.page(|m| m["type"] == "app_note" && m["of"] == "page_open");
    assert!(note["text"].as_str().unwrap().contains("locked"), "{note}");
    p.done();
    assert_eq!((p.yes_signs(), answers_said(&c)), (1, vec![]));
    assert_eq!(p.sheet(|_| true)["sheet"], sheet["sheet"]);
    p.says(json!({"type": "shell_locked", "locked": false}));
    p.opens("turn:7");
    let open = p.sheet(|m| m["sheet"] != sheet["sheet"] && m["allow"] == true);
    p.press(&open, "allow");
    holds(&c, &c.heard(is("phone_answer")), &one);
}

/// A question that is not here whole can be denied and not allowed, whoever presses what.
#[test]
fn a_question_cut_by_its_size_can_only_be_denied() {
    let c = computer();
    let p = Phone::paired(&c, Takes::WithAnother);
    let mut m = ask("turn:9", &body("turn:9", "ls"));
    m["cut"] = json!(true);
    c.say(m);
    assert_eq!(p.shell.page(is("phone_ask"))["cut"], true);
    p.opens("turn:9");
    let sheet = p.state("open");
    assert!(sheet["allow"] == false && sheet["text"].as_str().unwrap().contains("too long"), "{sheet}");
    p.press(&sheet, "allow");
    let sheet = p.sheet(|m| m["sheet"] != sheet["sheet"]);
    assert_eq!(p.yes_signs(), 0);
    p.press(&sheet, "deny");
    let no = c.heard(is("phone_answer"));
    assert_eq!((&no["answer"], no.get("sign")), (&json!("no"), None));
    c.say(took(&c));
    p.ended(&sheet);
}

/// A picture of the computer's screen is allowed at the computer alone: the phone shows that it waits there, whole and
/// with no word of its length, has no Allow for it at any time, and can deny it.
#[test]
fn a_picture_of_the_computers_screen_waits_there_and_can_only_be_denied_here() {
    let c = computer();
    let p = Phone::paired(&c, Takes::WithAnother);
    let mut body: Value = serde_json::from_str(&body("turn:9", "x")).unwrap();
    (body["tool"], body["subject"]) = (json!("screenshot"), json!("the whole screen"));
    (body["arguments"], body["computer_only"]) = (json!({"what": "screen"}), json!(true));
    let mut m = ask("turn:9", &body.to_string());
    // As the computer sends it: an app that does not know the word has no Allow by this one.
    m["cut"] = json!(true);
    c.say(m);
    let told = p.shell.page(is("phone_ask"));
    assert!(told["computer_only"] == true && told.get("cut").is_none(), "{told}");
    p.opens("turn:9");
    let mut sheet = p.state("open");
    // Not at once, and not a moment later either.
    for _ in 0..2 {
        let says = sheet["text"].as_str().unwrap();
        assert!(sheet["allow"] == false && says.contains("only there") && !says.contains("too long"), "{sheet}");
        p.press(&sheet, "allow");
        sheet = p.sheet(|m| m["sheet"] != sheet["sheet"]);
        std::thread::sleep(std::time::Duration::from_millis(1200));
    }
    assert_eq!(p.yes_signs(), 0);
    p.press(&sheet, "deny");
    let no = c.heard(is("phone_answer"));
    assert_eq!((&no["answer"], no.get("sign")), (&json!("no"), None));
    c.say(took(&c));
    p.ended(&sheet);
}

/// Without the right to answer, or with a computer that takes no answers, neither goes out; a right taken away while
/// the fingerprint is asked for counts at once.
#[test]
fn without_the_right_to_answer_nothing_goes_out() {
    let c = computer();
    let p = Phone::paired(&c, Takes::WithAnother);
    p.shell.finger(Finger::Waits);
    let sheet = p.asked(&c, "turn:7", &body("turn:7", "ls"));
    p.press(&sheet, "allow");
    p.state("signing");
    c.say(json!({"type": "phone_rights", "rights": ["look"]}));
    p.shell.page(|m| m["type"] == "app_state" && m["rights"] == json!(["look"]));
    p.shell.finger(Finger::Given);
    let not = p.sheet(|m| m["state"] == "not_sent");
    assert!(not["allow"] == false && not["text"].as_str().unwrap().contains("does not allow this phone"), "{not}");
    p.press(&not, "deny");
    p.done();
    assert_eq!(answers_said(&c), Vec::<Value>::new());

    let c = Computer::start();
    let p = Phone::paired(&c, Takes::WithAnother);
    c.say(ask("turn:7", &body("turn:7", "ls")));
    p.shell.page(is("phone_ask"));
    p.opens("turn:7");
    let sheet = p.state("open");
    assert!(sheet["allow"] == false && sheet["text"].as_str().unwrap().contains("Answer it there"), "{sheet}");
    p.press(&sheet, "allow");
    p.press(&sheet, "deny");
    p.done();
    assert_eq!((p.yes_signs(), answers_said(&c)), (0, vec![]));
}

/// Another computer is shown: the sheet of the one before closes, and a signature for it is said to nobody.
#[test]
fn a_yes_for_one_computer_never_goes_to_another() {
    let (a, b) = (computer(), Computer::third());
    b.welcome(json!({"can": ["answer"], "name": "HOME-PC"}));
    let p = Phone::paired(&b, Takes::WithAnother);
    p.shell.forget();
    p.pairs(&a, 1);
    p.shell.finger(Finger::Waits);
    let one = body("turn:7", "ls");
    let sheet = p.asked(&a, "turn:7", &one);
    p.press(&sheet, "allow");
    p.state("signing");
    p.shell.forget();
    p.page(json!({"type": "page_computer", "id": b.id()}));
    p.ended(&sheet);
    p.shell.page(|m| {
        m["type"] == "app_state"
            && m["computer"]["name"] == "HOME-PC"
            && m["computer"]["away"] == false
            && !m["can"].to_string().contains("find")
    });
    p.shell.finger(Finger::Given);
    // The other computer has a question of the same name: it is asked for there, and what was seen of the first is not
    // shown for it.
    p.opens("turn:7");
    b.heard(is("phone_question"));
    p.done();
    assert_eq!((answers_said(&a), answers_said(&b)), (vec![], vec![]));
    // The text that was signed names the first one's key.
    let text = &p.shell.yeses()[0];
    assert!(text.windows(32).any(|w| w == a.pin()) && !text.windows(32).any(|w| w == b.pin()));
}

// ---- what does ----

/// The way of a yes, step by step, under both rules of a shell; and what is signed are the document's bytes.
#[test]
fn a_yes_is_signed_over_the_whole_question_and_is_taken_only_by_the_computers_word() {
    for takes in BOTH {
        let c = computer();
        let p = Phone::paired(&c, takes);
        let one = body("turn:7", "npm test -- --grep \"basket\"\n# سبد");
        let sheet = p.asked(&c, "turn:7", &one);
        assert_eq!(sheet["title"], "SHOP-PC asks: run a command?");
        assert!(sheet["rows"].as_array().unwrap().iter().any(|r| {
            (&r["label"], &r["text"]) == (&json!("Command"), &json!("npm test -- --grep \"basket\"\n# سبد"))
        }));
        // The page has the words of its row, and nothing to answer with.
        let told = p.shell.page(is("phone_ask"));
        assert_eq!((&told["row"], &told["tool"], told.get("body")), (&json!(ROW), &json!("run_shell"), None));
        p.press(&sheet, "allow");
        let yes = c.heard(is("phone_answer"));
        holds(&c, &yes, &one);
        assert_eq!(p.shell.yeses(), [texts::yes(&c.pin(), &c.nonce(), S, "turn:7", &one)]);
        let sent = p.state("sent");
        assert_eq!((&sent["sheet"], &sent["allow"], &sent["rows"]), (&sheet["sheet"], &json!(false), &sheet["rows"]));
        p.done();
        assert!(
            !p.shell
                .shells()
                .iter()
                .any(|m| m["state"] == "taken" || m["type"] == "show_sheet_end" && m["sheet"] == sheet["sheet"])
        );
        c.say(took(&c));
        assert_eq!(p.state("taken")["sheet"], sheet["sheet"]);
        p.ended(&sheet);
        assert_eq!((p.yes_signs(), answers_said(&c).len()), (1, 1));
    }
}

/// A question of a session that is not followed is fetched whole when its sheet is asked for.
#[test]
fn a_question_nobody_told_this_line_is_asked_for() {
    let c = computer();
    let p = Phone::paired(&c, Takes::EveryTime);
    let one = body("job:task:5:2", "ls");
    p.opens("job:task:5:2");
    answers(&c, 1, |q| {
        assert_eq!((&q["session"], &q["id"]), (&json!(S), &json!("job:task:5:2")));
        ask("job:task:5:2", &one)
    });
    let sheet = p.sheet(|m| m["allow"] == true);
    p.press(&sheet, "allow");
    holds(&c, &c.heard(is("phone_answer")), &one);
    p.press(&sheet, "close");
    // One that is over by then is said to be so.
    p.opens("turn:3");
    answers(&c, 2, gone);
    let note = p.shell.page(|m| m["type"] == "app_note" && m["of"] == "page_open");
    assert!(note["text"].as_str().unwrap().contains("not asked any more"), "{note}");
}

/// The page asks for one question, the computer is slow with it, and the person opens another meanwhile: the first one's
/// coming late does not take the place of what is read, and neither does it once the person closed that one.
#[test]
fn a_question_that_comes_late_is_not_put_in_the_place_of_the_one_that_is_read() {
    for closed in [false, true] {
        let c = computer();
        let p = Phone::paired(&c, Takes::WithAnother);
        p.opens("turn:8");
        let slow = c.heard(is("phone_question"));
        let one = body("turn:7", "ls");
        let sheet = p.asked(&c, "turn:7", &one);
        if closed {
            p.press(&sheet, "close");
            p.ended(&sheet);
        }
        let mut late = ask("turn:8", &body("turn:8", "rm -rf /"));
        late["n"] = slow["n"].clone();
        c.say(late);
        c.say(json!({"type": "notice", "session": S, "text": "after it"}));
        p.shell.page(is("notice"));
        // What would open it runs beside the line: there is no event for a sheet that does not come.
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(p.sheet(|_| true)["sheet"], sheet["sheet"], "closed: {closed}");
        if !closed {
            p.press(&sheet, "allow");
            holds(&c, &c.heard(is("phone_answer")), &one);
        }
    }
}

/// With the computer away the question is shown as it was seen last, says so, and can be answered once the computer is
/// back and still asks it.
#[test]
fn a_question_seen_before_is_shown_with_the_computer_away() {
    let c = computer();
    let p = Phone::paired(&c, Takes::EveryTime);
    let one = body("turn:7", "ls");
    c.say(ask("turn:7", &one));
    p.shell.page(is("phone_ask"));
    c.away(true);
    c.cut();
    p.shell.page(|m| m["type"] == "app_state" && m["computer"]["away"] == true);
    p.opens("turn:7");
    let sheet = p.state("open");
    assert!(sheet["allow"] == false && sheet["text"].as_str().unwrap().contains("SHOP-PC is away"), "{sheet}");
    p.press(&sheet, "allow");
    let sheet = p.sheet(|m| m["sheet"] != sheet["sheet"]);
    p.press(&sheet, "deny");
    p.done();
    c.away(false);
    p.shell.front(&p.engine, true);
    c.signed_in(2);
    answers(&c, 1, |_| ask("turn:7", &one));
    let sheet = p.sheet(|m| m["allow"] == true);
    assert_eq!((p.yes_signs(), answers_said(&c)), (0, vec![]));
    p.press(&sheet, "allow");
    holds(&c, &c.heard(is("phone_answer")), &one);
}

/// The line lives and nobody takes the yes: after half a minute the computer is asked whether it still waits, and only
/// the person says it again.
#[test]
fn a_yes_nobody_takes_is_asked_about_and_not_said_again() {
    let c = computer();
    let p = Phone::paired(&c, Takes::EveryTime);
    let one = body("turn:7", "ls");
    let sheet = p.asked(&c, "turn:7", &one);
    p.press(&sheet, "allow");
    c.heard(is("phone_answer"));
    p.state("sent");
    // The person is told of no end by itself.
    answers(&c, 1, |_| ask("turn:7", &one));
    let not = p.state("not_sent");
    assert_eq!((&not["allow"], &not["text"]), (&json!(true), &json!("Not sent. Try again.")));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(answers_said(&c).len(), 1);
}
