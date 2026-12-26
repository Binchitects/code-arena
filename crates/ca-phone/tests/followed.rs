//! A session that is followed over a line that comes and goes, a run that is watched with the app behind, and what is said
//! of words nobody answered: a stand-in shell on one side, a bare computer on the other.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use ca_phone::{Clock, Engine};
use serde_json::{Value, json};

#[path = "stand_in/computer.rs"]
mod computer;
#[path = "stand_in/shell.rs"]
mod shell;
use computer::Computer;
use shell::StandIn;

struct Phone {
    engine: Arc<Engine>,
    shell: Arc<StandIn>,
    _folder: tempfile::TempDir,
}

fn is(name: &'static str) -> impl Fn(&Value) -> bool {
    move |m| m["type"] == name
}

/// The phone's own clock, set by the test.
struct Set(AtomicI64);

impl Clock for Set {
    fn now(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

impl Phone {
    fn paired(c: &Computer) -> Phone {
        Phone::paired_at(c, None)
    }

    fn paired_at(c: &Computer, clock: Option<Arc<Set>>) -> Phone {
        let (folder, shell) = (tempfile::tempdir().unwrap(), StandIn::new());
        let setup = json!({"folder": folder.path(), "name": "Pixel 8", "app": "2.13.0"});
        let engine = match clock {
            Some(clock) => Engine::start_with(serde_json::from_value(setup).unwrap(), shell.clone(), clock),
            None => Engine::start(setup.to_string().as_bytes(), shell.clone()),
        };
        let engine = Arc::new(engine.unwrap());
        shell.give_to(&engine);
        shell.say_keys(&engine);
        shell.front(&engine, true);
        let p = Phone { engine, shell, _folder: folder };
        p.says(json!({"type": "shell_code", "text": c.code()}));
        let sheet = p.shell.shell(is("show_sheet"))["sheet"].as_u64().unwrap();
        p.shell.press(&p.engine, sheet, "allow");
        c.signed_in(1);
        p.shell.page(|m| m["type"] == "app_state" && m["computer"]["away"] == false);
        p
    }

    fn page(&self, m: Value) {
        self.engine.page(m.to_string().as_bytes());
    }

    fn says(&self, m: Value) {
        self.engine.shell(m.to_string().as_bytes(), None);
    }

    fn done(&self, n: u64) {
        self.page(json!({"type": "phone_list", "n": n}));
        self.shell.page(|m| m["n"] == n);
    }
}

fn of_line(c: &Computer, line: usize, name: &str) -> Vec<Value> {
    c.all().into_iter().filter(|(l, m)| *l == line && m["type"] == name).map(|(_, m)| m).collect()
}

fn row(id: &str, state: &str) -> Value {
    json!({"id": id, "session": id, "kind": "chat", "state": state, "title": format!("The chat {id}"), "updated": 5,
        "follow": true, "write": true})
}

fn list(part: &str, rows: &[Value]) -> Value {
    json!({"type": "phone_list", "part": part, "rows": rows, "at": 5})
}

/// After a cut the session on the screen is followed again by itself, and the turn so far comes whole: the page gets it
/// as it is told, `state` first. Nothing that was said before is said again.
#[test]
fn what_the_page_shows_is_followed_again_on_the_next_line_and_the_turn_so_far_is_whole() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    p.page(json!({"type": "phone_follow", "row": "s:a1", "n": 4}));
    let asked = c.heard(is("phone_follow"));
    c.say(json!({"type": "phone_follow", "n": asked["n"], "session": "a1", "write": true}));
    assert_eq!(p.shell.page(is("phone_follow"))["n"], 4);
    assert_eq!(c.heard(is("in_front")), json!({"type": "in_front", "session": "a1", "front": true}));
    c.say(json!({"type": "turn_start", "session": "a1", "at": 7}));
    c.say(json!({"type": "text", "session": "a1", "delta": "The coupon was "}));
    p.shell.page(is("text"));
    p.page(json!({"type": "phone_stop", "row": "s:a1", "turn": 7}));
    c.heard(is("phone_stop"));
    p.shell.forget();
    c.cut();
    c.heard_so_many(2, is("phone_follow"));
    let again = of_line(&c, 2, "phone_follow");
    assert_eq!((again.len(), &again[0]["session"]), (1, &json!("a1")));
    // It has a number of the line's own, which the page is not told: it did not ask.
    assert!(again[0]["n"].as_u64() > asked["n"].as_u64(), "{again:?}");
    // As the computer tells one who comes in the middle of a turn.
    c.say(json!({"type": "phone_follow", "n": again[0]["n"], "session": "a1", "write": true}));
    c.say(json!({"type": "state", "session": "a1", "mode": "ask", "running": true, "turn_started_at": 7,
        "messages": [{"role": "user", "text": "Why?", "turn": 1, "q": 1}], "earlier": 0, "first_turn": 1}));
    c.say(json!({"type": "turn_start", "session": "a1", "at": 7}));
    c.say(json!({"type": "text", "session": "a1", "delta": "The coupon was taken off twice."}));
    p.shell.page(|m| m["type"] == "text" && m["delta"] == "The coupon was taken off twice.");
    let told: Vec<Value> =
        p.shell.pages().into_iter().filter(|m| m["row"] == "s:a1" && m["type"] != "app_note").collect();
    let names: Vec<&str> = told.iter().map(|m| m["type"].as_str().unwrap()).collect();
    assert_eq!(names, ["phone_follow", "state", "turn_start", "text"]);
    assert!(told.iter().all(|m| m.get("n").is_none_or(Value::is_null)));
    // The Stop whose line broke is said to be unsure, and is not said again.
    p.shell.page(|m| m["type"] == "app_note" && m["of"] == "phone_stop");
    assert_eq!(of_line(&c, 2, "phone_stop"), Vec::<Value>::new());
}

/// Left by the page, closed at the computer, or refused there: it is not followed on the next line. And of two the last
/// one is, though it was opened with no line there.
#[test]
fn what_is_not_shown_any_more_is_not_followed_again() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    let mut line = 1;
    let mut cut = |p: &Phone| {
        line += 1;
        p.shell.forget();
        c.cut();
        c.signed_in(line);
        p.shell.page(|m| m["type"] == "app_state" && m["computer"]["away"] == false);
        // Said after what a new line begins with.
        p.page(json!({"type": "jobs", "row": "s:x"}));
        c.heard_so_many(line - 1, is("jobs"));
        of_line(&c, line, "phone_follow")
    };
    let follow = |n: u64| p.page(json!({"type": "phone_follow", "row": "s:a1", "n": n}));
    follow(1);
    p.page(json!({"type": "phone_leave"}));
    c.heard(is("phone_leave"));
    assert_eq!(cut(&p), Vec::<Value>::new());

    follow(2);
    c.heard_so_many(2, is("phone_follow"));
    c.say(json!({"type": "phone_leave", "session": "a1", "why": "it was closed"}));
    p.shell.page(is("phone_leave"));
    assert_eq!(cut(&p), Vec::<Value>::new());

    follow(3);
    c.heard_so_many(3, is("phone_follow"));
    let n = c.all().into_iter().rev().find(|(_, m)| m["type"] == "phone_follow").unwrap().1["n"].clone();
    c.say(json!({"type": "phone_refused", "why": "gone", "of": "phone_follow", "session": "a1", "n": n}));
    p.shell.page(|m| m["type"] == "app_note" && m["n"] == 3);
    assert_eq!(cut(&p), Vec::<Value>::new());

    follow(4);
    p.page(json!({"type": "phone_follow", "row": "s:b2", "n": 5}));
    let again = cut(&p);
    assert_eq!((again.len(), &again[0]["session"]), (1, &json!("b2")));
}

/// A chat opened, left and opened again before the computer answered: what it says of the first time is about nothing
/// that is followed now, though it names the same session. The page, which did not count, hears nothing of it, and the
/// chat is followed on the next line.
#[test]
fn an_answer_to_a_follow_that_was_overtaken_changes_nothing() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    let last = |name: &'static str| c.all().into_iter().rev().find(|(_, m)| m["type"] == name).unwrap().1;
    let follow = || p.page(json!({"type": "phone_follow", "row": "s:a1"}));
    follow();
    let first = c.heard(is("phone_follow"))["n"].clone();
    p.page(json!({"type": "phone_leave"}));
    let left = c.heard(is("phone_leave"))["n"].clone();
    follow();
    c.heard_so_many(2, is("phone_follow"));
    let second = last("phone_follow")["n"].clone();
    assert!(first.is_u64() && left.is_u64() && second.is_u64() && first != second);
    p.shell.forget();
    let late = "Another chat was opened, or this one was left, before it was followed.";
    c.say(json!({"type": "phone_follow", "n": first, "session": "a1", "write": false, "error": late}));
    c.say(json!({"type": "phone_refused", "n": first, "of": "phone_follow", "session": "a1", "why": "gone"}));
    c.say(json!({"type": "phone_leave", "n": left, "session": "a1"}));
    c.say(json!({"type": "phone_follow", "n": second, "session": "a1", "write": true}));
    c.say(json!({"type": "notice", "session": "a1", "text": "after them"}));
    p.shell.page(is("notice"));
    let told: Vec<Value> = p.shell.pages().into_iter().filter(|m| m["type"] == "phone_follow").collect();
    assert_eq!((told.len(), &told[0]["write"], told[0].get("error")), (1, &json!(true), None), "{told:?}");
    assert!(!p.shell.pages().iter().any(|m| m["type"] == "app_note"), "{:?}", p.shell.pages());
    c.cut();
    c.heard_so_many(3, is("phone_follow"));
    assert_eq!(of_line(&c, 2, "phone_follow")[0]["session"], "a1");

    // The same where the page counts: it is told of each, and knows the one from the other.
    p.shell.forget();
    for n in [61, 62] {
        p.page(json!({"type": "phone_follow", "row": "s:a1", "n": n}));
    }
    c.heard_so_many(5, is("phone_follow"));
    let of_two = of_line(&c, 2, "phone_follow");
    c.say(json!({"type": "phone_follow", "n": of_two[1]["n"], "session": "a1", "write": false, "error": late}));
    c.say(json!({"type": "phone_follow", "n": of_two[2]["n"], "session": "a1", "write": true}));
    assert_eq!(p.shell.page(|m| m["type"] == "phone_follow" && m["n"] == 61)["error"], late);
    assert_eq!(p.shell.page(|m| m["type"] == "phone_follow" && m["n"] == 62)["write"], true);
    c.cut();
    c.heard_so_many(6, is("phone_follow"));
}

/// Opened with no line there, a chat is followed once there is one; and whether somebody looks is said with it.
#[test]
fn a_chat_opened_with_the_computer_away_is_followed_once_it_is_back() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    c.away(true);
    p.shell.forget();
    c.cut();
    p.shell.page(|m| m["type"] == "app_state" && m["computer"]["away"] == true);
    p.page(json!({"type": "phone_follow", "row": "s:a1", "n": 4}));
    p.shell.page(|m| m["type"] == "app_note" && m["n"] == 4);
    c.away(false);
    p.shell.front(&p.engine, true);
    c.signed_in(2);
    c.heard(is("phone_follow"));
    c.heard(|m| m["type"] == "in_front" && m["front"] == true);
    p.shell.front(&p.engine, false);
    c.heard(|m| m["type"] == "in_front" && m["front"] == false);
}

/// Messages were left out: the state is asked for, once until it comes.
#[test]
fn what_was_left_out_is_made_good_by_the_state() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    p.page(json!({"type": "phone_follow", "row": "s:a1"}));
    c.heard(is("phone_follow"));
    for _ in 0..3 {
        c.say(json!({"type": "behind", "session": "a1"}));
    }
    c.heard(is("state"));
    c.say(json!({"type": "notice", "session": "a1", "text": "after them"}));
    p.shell.page(is("notice"));
    p.done(70);
    p.page(json!({"type": "jobs", "row": "s:a1"}));
    c.heard(is("jobs"));
    assert_eq!(of_line(&c, 1, "state"), [json!({"type": "state", "session": "a1"})]);
    c.say(json!({"type": "state", "session": "a1", "mode": "ask", "running": false, "messages": [], "earlier": 0}));
    p.shell.page(is("state"));
    c.say(json!({"type": "behind", "session": "a1"}));
    c.heard_so_many(2, is("state"));
}

/// A run is watched: with the app behind the line stays past the half minute it has otherwise, dials again when it
/// breaks, and is let go when the run is over. The notice has nobody's words in it.
#[test]
fn a_run_that_is_watched_keeps_the_line_until_it_is_over() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    p.page(json!({"type": "page_watch", "row": "s:a1", "on": true, "n": 1}));
    c.heard_so_many(2, is("phone_list"));
    c.say(list("first", &[row("a1", "working"), row("b2", "idle")]));
    let notice = p.shell.shell(is("show_notice"));
    let text = notice["text"].as_str().unwrap();
    assert!(!text.is_empty() && !text.contains("a1") && !text.contains("SHOP-PC"), "{text}");
    p.done(70);
    p.shell.front(&p.engine, false);
    std::thread::sleep(ca_phone::line::BEHIND + Duration::from_secs(4));
    assert_eq!(c.connections(), 1);
    c.cut();
    c.signed_in(2);
    // It waits for a yes: that is not its end, and neither is another run's.
    c.say(list("first", &[row("a1", "waiting")]));
    c.say(list("change", &[row("b2", "done")]));
    c.say(json!({"type": "notice", "session": "a1", "text": "after them"}));
    p.shell.page(is("notice"));
    assert!(p.shell.shells().iter().filter(|m| m["type"] == "show_notice").all(|m| !m["text"].is_null()));
    c.say(list("change", &[row("a1", "done")]));
    p.shell.shell(|m| m["type"] == "show_notice" && m["text"].is_null());
    c.ended(2);
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(c.connections(), 2);
}

/// Six hours by the phone's clock, and the run is not watched any more though it still works: the notice ends, and the
/// line is let go as with nothing watched.
#[test]
fn a_run_is_watched_for_six_hours_and_no_longer() {
    let c = Computer::start();
    let clock = Arc::new(Set(AtomicI64::new(1_798_230_600_000)));
    let p = Phone::paired_at(&c, Some(clock.clone()));
    p.page(json!({"type": "page_watch", "row": "s:a1", "on": true, "n": 1}));
    c.heard_so_many(2, is("phone_list"));
    c.say(list("first", &[row("a1", "working")]));
    p.shell.shell(|m| m["type"] == "show_notice" && !m["text"].is_null());
    p.done(70);
    let over = |m: &Value| m["type"] == "show_notice" && m["text"].is_null();
    // It is looked at after each line of the computer's: after the second one came, it was for the first.
    let said = |text: &str| {
        for text in [text.to_string(), format!("{text}, once more")] {
            c.say(json!({"type": "notice", "session": "a1", "text": text}));
            p.shell.page(|m| m["type"] == "notice" && m["text"] == text.as_str());
        }
    };
    clock.0.fetch_add(6 * 3600 * 1000 - 1, Ordering::SeqCst);
    said("a moment before");
    assert!(!p.shell.shells().iter().any(over), "{:?}", p.shell.shells());
    clock.0.fetch_add(1, Ordering::SeqCst);
    said("six hours");
    p.shell.shell(over);
    assert!(!p.shell.pages().iter().any(is("app_note")), "{:?}", p.shell.pages());
    p.shell.front(&p.engine, false);
    c.ended(1);
}

/// Another computer is shown, here by pairing with it: no line goes to the one before, so its run is not watched any
/// more, and the notice ends then and not six hours later.
#[test]
fn a_run_of_a_computer_that_is_not_shown_any_more_is_not_watched() {
    let (a, b) = (Computer::start(), Computer::other(([127, 0, 0, 1], 0).into()));
    let p = Phone::paired(&a);
    p.page(json!({"type": "page_watch", "row": "s:a1", "on": true, "n": 1}));
    a.heard_so_many(2, is("phone_list"));
    a.say(list("first", &[row("a1", "working")]));
    p.shell.shell(|m| m["type"] == "show_notice" && !m["text"].is_null());
    p.done(70);
    p.shell.forget();
    p.says(json!({"type": "shell_code", "text": b.code()}));
    let sheet = p.shell.shell(is("show_sheet"))["sheet"].as_u64().unwrap();
    p.shell.press(&p.engine, sheet, "allow");
    b.signed_in(1);
    a.ended(1);
    p.shell.shell(|m| m["type"] == "show_notice" && m["text"].is_null());
    // Behind, the line to the other one is let go as with nothing watched.
    p.shell.front(&p.engine, false);
    b.ended(1);
}

/// The computer refuses the phone in a way that no waiting changes: it is not dialled again until the person does
/// something, so nothing would say when the run is over, and it is not watched any more.
#[test]
fn a_run_of_a_computer_that_refuses_this_phone_for_good_is_not_watched() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    p.page(json!({"type": "page_watch", "row": "s:a1", "on": true, "n": 1}));
    c.heard_so_many(2, is("phone_list"));
    c.say(list("first", &[row("a1", "working")]));
    p.shell.shell(|m| m["type"] == "show_notice" && !m["text"].is_null());
    p.done(70);
    p.shell.front(&p.engine, false);
    c.lets(computer::Lets::Not("denied"));
    c.cut();
    c.ended(2);
    p.shell.shell(|m| m["type"] == "show_notice" && m["text"].is_null());
}

/// Six hours are over with the app in front and the computer away, so that no line of its is read: the notice ends all
/// the same, the next time the line is looked at.
#[test]
fn a_run_is_watched_no_longer_than_six_hours_with_the_computer_away_too() {
    let c = Computer::start();
    let clock = Arc::new(Set(AtomicI64::new(1_798_230_600_000)));
    let p = Phone::paired_at(&c, Some(clock.clone()));
    p.page(json!({"type": "page_watch", "row": "s:a1", "on": true, "n": 1}));
    c.heard_so_many(2, is("phone_list"));
    c.say(list("first", &[row("a1", "working")]));
    p.shell.shell(|m| m["type"] == "show_notice" && !m["text"].is_null());
    p.done(70);
    c.away(true);
    c.cut();
    p.shell.page(|m| m["type"] == "app_state" && m["computer"]["away"] == true);
    assert!(!p.shell.shells().iter().any(|m| m["type"] == "show_notice" && m["text"].is_null()));
    clock.0.fetch_add(6 * 3600 * 1000, Ordering::SeqCst);
    // The network changed: it is dialled at once, and looked at.
    p.says(json!({"type": "shell_network", "up": true}));
    p.shell.shell(|m| m["type"] == "show_notice" && m["text"].is_null());
}

/// Nothing is watched that does not work, and what the person or Android ended is ended.
#[test]
fn watching_ends_when_there_is_nothing_to_watch_or_nobody_wants_it() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    for (so_many, rows) in [(2, vec![row("a1", "done")]), (3, vec![row("b2", "working")])] {
        p.shell.forget();
        p.page(json!({"type": "page_watch", "row": "s:a1", "on": true, "n": 5}));
        c.heard_so_many(so_many, is("phone_list"));
        c.say(list("first", &rows));
        p.shell.page(|m| m["type"] == "app_note" && m["of"] == "page_watch" && m["n"] == 5);
        p.shell.shell(|m| m["type"] == "show_notice" && m["text"].is_null());
    }
    p.shell.forget();
    p.page(json!({"type": "page_watch", "row": "s:b2", "on": true}));
    p.page(json!({"type": "page_watch", "row": "s:b2", "on": false}));
    p.shell.shell(|m| m["type"] == "show_notice" && m["text"].is_null());
    p.page(json!({"type": "page_watch", "row": "s:b2", "on": true}));
    p.done(80);
    p.shell.front(&p.engine, false);
    p.says(json!({"type": "shell_watch_ended"}));
    // Let go after the half minute, as with nothing watched.
    c.ended(1);
}

/// Half a minute with nothing said of it on a line that lives: whatever has a number or a key is said to have no answer,
/// each once, and what a session's own messages answered is not.
#[test]
fn whatever_is_never_answered_is_said_to_be_so() {
    let c = Computer::start();
    let p = Phone::paired(&c);
    let row = "s:a1";
    p.page(json!({"type": "phone_send", "row": row, "text": "one", "key": "k1", "when": "now", "n": 1}));
    p.page(json!({"type": "queue_clear", "row": row, "n": 2}));
    p.page(json!({"type": "queue_hold", "row": "s:b2", "n": 3}));
    p.page(json!({"type": "phone_changes", "row": row, "n": 4}));
    p.page(json!({"type": "phone_stop", "row": row, "turn": 7}));
    p.page(json!({"type": "phone_flows", "n": 6}));
    let flows = c.heard(is("phone_flows"));
    c.say(json!({"type": "phone_flows", "n": flows["n"], "flows": []}));
    // The queue as it stands is the answer to every word about it, with a number or without.
    c.say(json!({"type": "queue", "session": "b2", "items": [], "held": true}));
    p.shell.page(is("queue"));
    for n in [1, 2, 4] {
        let note = p.shell.page(|m| m["type"] == "app_note" && m["n"] == n);
        assert!(note["text"].as_str().unwrap().contains("SHOP-PC"), "{note}");
    }
    let sent = p.shell.page(|m| m["type"] == "app_note" && m["key"] == "k1");
    assert!(sent["text"].as_str().unwrap().contains("has not said that it has these words"), "{sent}");
    p.shell.page(|m| m["type"] == "app_note" && m["of"] == "phone_stop");
    let notes: Vec<Value> = p.shell.pages().into_iter().filter(|m| m["type"] == "app_note").collect();
    assert_eq!(notes.len(), 4, "{notes:?}");
    assert_eq!((c.connections(), of_line(&c, 1, "phone_send").len()), (1, 1));
}
