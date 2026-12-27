//! A session followed from a phone: whose driver it is, what the phone may say to it, and the yes to its question.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ca_phone::wire::{keys, texts};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};

use super::*;

pub const ALL: [&str; 3] = ["look", "answer", "work"];

/// A phone as the door knows it: its key for a yes, and its line's own number.
pub struct Phone {
    name: String,
    spki: Vec<u8>,
    yes: EcdsaKeyPair,
    pub nonce: [u8; 32],
    computer: [u8; 32],
}

impl Phone {
    pub fn new(name: &str) -> Phone {
        let random = SystemRandom::new();
        let made = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &random).expect("made");
        let yes = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, made.as_ref(), &random).expect("read");
        let spki = keys::spki_of(yes.public_key().as_ref()).expect("a point");
        Phone { name: name.into(), spki, yes, nonce: [1; 32], computer: [2; 32] }
    }

    pub fn comes(&self, desk: &mut Desk, line: u64) {
        let b = |b: &[u8]| STANDARD.encode(b);
        desk.put(&json!({"line": line, "rights": ALL, "name": self.name, "id": keys::phone_id(&self.spki),
            "yes": b(&self.spki), "nonce": b(&self.nonce), "computer": b(&self.computer)}));
    }

    /// Its yes to the question of `ask` (`phone_ask`), with `body` as the string that was shown.
    pub fn says_yes(&self, ask: &Value, body: &str) -> Value {
        let text = |k: &str| ask[k].as_str().expect("text");
        let signed = texts::yes(&self.computer, &self.nonce, text("session"), text("id"), body);
        let sign = STANDARD.encode(self.yes.sign(&SystemRandom::new(), &signed).expect("signed").as_ref());
        json!({"type": "phone_answer", "session": ask["session"], "id": ask["id"], "answer": "yes", "sign": sign})
    }

    pub fn yes(&self, ask: &Value) -> Value {
        self.says_yes(ask, ask["body"].as_str().expect("body"))
    }
}

pub fn no(ask: &Value) -> Value {
    json!({"type": "phone_answer", "session": ask["session"], "id": ask["id"], "answer": "no"})
}

fn follow(session: &str) -> Value {
    json!({"type": "phone_follow", "session": session})
}

fn send(session: &str, words: &str, key: &str) -> Value {
    json!({"type": "phone_send", "session": session, "text": words, "key": key, "when": "now"})
}

/// Waits for what comes by itself.
pub fn until<T>(what: &str, mut is: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + NEVER;
    loop {
        if let Some(it) = is() {
            return it;
        }
        assert!(Instant::now() < end, "{what}: it did not come");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn text(m: &Value, session: &str) -> Value {
    json!({"type": "lend", "session": session, "m": m})
}

fn piece(words: &str) -> Value {
    json!({"type": "text", "delta": words})
}

/// A question of `session` as its driver asks it.
fn question(session: &str, id: &str, subject: &str) -> Value {
    let body = json!({"v": 1, "id": id, "session": session, "tool": "write_file", "subject": subject});
    json!({"type": "phone_ask", "id": id, "body": body.to_string()})
}

#[test]
fn a_followed_session_is_told_to_those_who_follow_it_and_to_nobody_else() {
    let home = Home::new();
    let mut desk = Desk::of(&home);
    desk.has(1, "s1", "idle");
    desk.has(2, "s2", "idle");
    for line in [1, 2, 3] {
        Phone::new(&format!("Phone {line}")).comes(&mut desk, line);
    }
    let f = desk.ask(1, follow("s1"));
    assert_eq!((&f["type"], &f["session"], &f["write"]), (&json!("phone_follow"), &json!("s1"), &json!(true)), "{f}");
    desk.begins(1, "s1", 1);
    desk.ask(2, follow("s1"));
    assert_eq!(desk.told(1), json!({"type": "lend_follow", "session": "s1", "to": 2}));
    desk.ask(3, follow("s2"));
    assert_eq!(desk.told(2), json!({"type": "lend_follow", "session": "s2", "to": 3}));

    // To one line, to all of them, each once it had its own state: before that it would be the middle of something. And
    // what a lender says of a session it does not have is nobody's.
    let state = json!({"type": "state", "mode": "ask", "running": false, "messages": []});
    desk.lends(1, text(&piece("the first alone"), "s1"));
    assert_eq!(desk.hear(1)["delta"], "the first alone");
    desk.lends(1, json!({"type": "lend", "session": "s1", "m": state, "to": 2}));
    desk.lends(1, text(&piece("one"), "s1"));
    desk.lends(1, text(&piece("not its own"), "s2"));
    desk.lends(1, text(&json!({"type": "phone_folders", "folders": []}), "s1"));
    assert_eq!(desk.hear(1)["delta"], "one");
    assert_eq!((desk.hear(2)["type"].clone(), desk.hear(2)["delta"].clone()), (json!("state"), json!("one")));
    assert!(!desk.heard(3, "text") && !desk.heard(1, "state") && !desk.heard(1, "phone_folders"));

    // What a phone says reaches its driver with the phone's name and rights, without the session's.
    desk.say(1, &send("s1", "Go on", "k1"));
    assert_eq!(
        desk.told(1),
        json!({"type": "lend", "session": "s1", "m": {"type": "phone_send", "text": "Go on", "key": "k1", "when": "now"},
            "from": {"line": 1, "name": "Phone 1", "rights": ALL}})
    );
    // Only of the session it follows.
    assert_eq!(desk.ask(1, send("s2", "Go on", "k2"))["why"], "not_followed");

    // Another session ends the one before; the lender hears when its last has gone.
    desk.ask(1, follow("s2"));
    assert_eq!(desk.told(2), json!({"type": "lend_follow", "session": "s2", "to": 1}));
    desk.lends(1, text(&piece("two"), "s1"));
    assert_eq!(desk.next(2, "text")["delta"], "two");
    assert!(!desk.heard(1, "text"));
    let left = desk.ask(2, json!({"type": "phone_leave"}));
    assert_eq!((&left["type"], &left["session"], &left["why"]), (&json!("phone_leave"), &json!("s1"), &Value::Null));
    assert_eq!(desk.told(1), json!({"type": "lend_leave", "session": "s1"}));
    desk.lends(1, text(&piece("three"), "s1"));
    assert!(!desk.heard(2, "text"));
    // One whose right to look is taken follows nothing any more, nor does one whose line ended.
    desk.may(3, &[]);
    desk.put(&json!({"line": 1, "gone": true}));
    assert_eq!(desk.told(2), json!({"type": "lend_leave", "session": "s2"}));

    // The program ends: who follows it is told so.
    desk.ask(2, follow("s1"));
    desk.told(1);
    desk.put(&json!({"lender": 1, "gone": true}));
    let left = desk.next(2, "phone_leave");
    assert!(left["session"] == "s1" && left["why"].as_str().is_some_and(|w| w.contains("closed")), "{left}");
    assert_eq!(desk.ask(2, send("s1", "Go on", "k3"))["why"], "not_followed");
}

/// Its row says that it is lent, what it waits with, and what it does.
#[test]
fn a_session_that_is_lent_can_be_followed_and_its_row_says_what_it_asks() {
    let home = Home::new();
    let s = home.store();
    let id = asked(&s, &home.trusted("shop"), "one", "two");
    let mut desk = Desk::of(&home);
    desk.may(1, &ALL);
    let row = |l: Value| l["rows"][0].clone();
    let r = row(desk.ask(1, json!({"type": "phone_list"})));
    assert_eq!((&r["follow"], &r["write"], &r["why"]), (&json!(true), &json!(true), &Value::Null), "{r}");
    // Open in a window that joined no phones: read there, no more; and no second driver begins.
    home.open_in("window", &id, "waiting");
    let r = row(desk.hear(1));
    assert_eq!((&r["open"], &r["follow"], &r["write"]), (&json!("window"), &json!(false), &json!(false)), "{r}");
    let f = desk.ask(1, follow(&id));
    assert!(f["write"] == false && f["why"].as_str().is_some_and(|w| w.contains("has not joined")), "{f}");
    // It joins.
    let m = json!({"type": "lend_session", "session": id, "folder": "/w", "mode": "ask", "state": "waiting",
        "ask": "p7", "now": "write_file x.txt"});
    desk.lends(1, m);
    let r = row(desk.hear(1));
    assert_eq!((&r["follow"], &r["write"], &r["why"]), (&json!(true), &json!(true), &Value::Null), "{r}");
    assert_eq!((&r["ask"], &r["now"]), (&json!("p7"), &json!("write_file x.txt")), "{r}");
}

#[test]
fn a_line_that_is_too_slow_is_told_that_it_is_behind_and_catches_up_with_the_state() {
    let home = Home::new();
    let mut desk = Desk::of(&home);
    desk.has(1, "s1", "working");
    for line in [1, 2] {
        desk.may(line, &ALL);
        desk.ask(line, follow("s1"));
        desk.begins(1, "s1", line);
    }
    desk.put(&json!({"line": 1, "stuck": true}));
    desk.lends(1, text(&piece("one"), "s1"));
    desk.lends(1, text(&question("s1", "p1", "a.txt"), "s1"));
    desk.lends(1, text(&question("s1", "p2", "b.txt"), "s1"));
    desk.lends(1, text(&json!({"type": "answered", "id": "p1", "answer": "no", "by": "the window"}), "s1"));
    // The other hears all of it meanwhile.
    for kind in ["text", "phone_ask", "phone_ask", "answered"] {
        assert_eq!(desk.hear(2)["type"], kind);
    }
    assert_eq!(desk.ask(2, json!({"type": "phone_folders"}))["type"], "phone_folders");
    desk.put(&json!({"line": 1, "stuck": false}));
    assert_eq!(desk.hear(1), json!({"type": "behind", "session": "s1"}));
    desk.lends(1, text(&piece("two"), "s1"));
    assert_eq!(desk.next(2, "text")["delta"], "two");
    assert!(!desk.heard(1, "text"), "nothing of it until its state is asked for");
    // Then it is asked anew the question that is open still, and hears all again.
    desk.say(1, &json!({"type": "state", "session": "s1"}));
    assert_eq!(desk.told(1)["m"], json!({"type": "state"}));
    assert_eq!(desk.told(1)["m"], json!({"type": "phone_question", "id": "p2"}));
    desk.lends(1, text(&piece("three"), "s1"));
    assert_eq!(desk.hear(1)["delta"], "three");
}

#[test]
fn what_is_open_where_it_cannot_be_shared_is_read_only_and_no_second_driver_starts() {
    let home = Home::new();
    home.bare_drivers();
    let s = home.store();
    let folder = home.trusted("shop");
    let id = asked(&s, &folder, "one", "two");
    let mut desk = Desk::of(&home);
    desk.may(1, &ALL);
    let refused = |desk: &mut Desk, id: &str, says: &str| {
        let f = desk.ask(1, follow(id));
        assert_eq!((&f["type"], &f["write"]), (&json!("phone_follow"), &json!(false)), "{f}");
        assert!(f["why"].as_str().is_some_and(|w| w.contains(says)), "{f}");
        let no = desk.ask(1, send(id, "Go on", "k"));
        assert_eq!((&no["why"], &no["text"]), (&json!("read_only"), &f["why"]), "{no}");
        // It is read all the same.
        assert_eq!(desk.ask(1, json!({"type": "phone_thread", "session": id}))["messages"][0]["text"], "one");
    };
    for (face, says) in [
        ("terminal", "terminal"),
        ("run", "nobody at it"),
        ("served task", "another agent"),
        ("remote window", "another computer"),
        ("held window", "goes on by itself"),
        ("something new", "Another Code Arena"),
    ] {
        home.open_in(face, &id, "idle");
        refused(&mut desk, &id, says);
    }
    // Nor for one whose folder the person did not trust, or whose folder is gone.
    let strange = home.0.path().join("strange");
    std::fs::create_dir_all(&strange).expect("folder");
    refused(&mut desk, &asked(&s, &strange.display().to_string(), "one", "two"), "not trusted");
    let away = home.trusted("away");
    let away_id = asked(&s, &away, "one", "two");
    std::fs::remove_dir_all(&away).expect("away");
    refused(&mut desk, &away_id, "folder is not there");
    let f = desk.ask(1, follow("nobody's"));
    assert!(f["error"].as_str().is_some_and(|e| e.contains("not there")), "{f}");
    assert!(home.driven().is_empty(), "nothing was begun: {:?}", home.driven());
}

/// A session nobody has open is taken up by a driver of the process' own, once, for whoever follows it; it is let go
/// after the last has left, and one who follows and leaves quickly leaves nothing behind.
#[test]
fn a_session_nobody_has_open_gets_one_driver_that_ends_when_nobody_follows() {
    let home = Home::new();
    home.bare_drivers();
    let folder = home.trusted("shop");
    let id = asked(&home.store(), &folder, "one", "two");
    let mut desk = Desk::of(&home);
    desk.may(1, &ALL);
    desk.may(2, &ALL);
    // Follows, leaves, follows again, before anything of it stands.
    desk.say(1, &follow(&id));
    desk.say(1, &json!({"type": "phone_leave"}));
    desk.say(1, &follow(&id));
    desk.say(2, &follow(&id));
    for line in [1, 2] {
        let f = desk.next(line, "phone_follow");
        assert_eq!((&f["write"], &f["error"]), (&json!(true), &Value::Null), "{f}");
        assert_eq!(desk.next(line, "state")["session"], json!(id));
    }
    let all = home.driven();
    assert_eq!(all.len(), 1, "{all:?}");
    let args = all[0][0].as_array().expect("arguments").clone();
    let after = |name: &str| args.iter().position(|a| a == name).and_then(|at| args.get(at + 1)).cloned();
    assert_eq!((after("--resume"), after("-C")), (Some(json!(id)), Some(json!(folder))), "{args:?}");
    assert_eq!((after("--client"), after("--mode")), (Some(json!("phone")), None), "{args:?}");

    desk.say(1, &send(&id, "Go on", "k1"));
    for line in [1, 2] {
        assert_eq!(desk.next(line, "took")["key"], "k1");
    }
    desk.say(1, &json!({"type": "phone_leave"}));
    desk.put(&json!({"line": 2, "gone": true}));
    until("its input ends", || home.driven()[0].last().filter(|l| *l == "end").cloned());
    // Followed again there is another.
    desk.say(1, &follow(&id));
    assert_eq!(desk.next(1, "state")["session"], json!(id));
    assert_eq!(home.driven().len(), 2);
}

/// The most the process runs at once are three; one that works is never let go for another.
#[test]
fn four_phones_on_four_sessions_have_three_drivers_and_none_at_work_is_cut_off() {
    let home = Home::new();
    home.bare_drivers();
    let (s, folder) = (home.store(), home.trusted("shop"));
    let ids: Vec<String> = (0..4).map(|n| asked(&s, &folder, &format!("one {n}"), "two")).collect();
    let mut desk = Desk::of(&home);
    for line in 1..=4 {
        desk.may(line, &ALL);
    }
    for (line, id) in (1..=3).zip(&ids) {
        desk.say(line, &follow(id));
        desk.next(line, "state");
    }
    // Three are followed: a fourth is not begun, and none of the three is taken for it.
    let full = desk.ask(4, follow(&ids[3]));
    assert!(full["write"] == false && full["why"].as_str().is_some_and(|w| w.contains("Three")), "{full}");
    // Two begin to work and all three are left: the one that does nothing makes room.
    for line in [1, 2] {
        desk.say(line, &send(&ids[line as usize - 1], "work", "k"));
        desk.next(line, "took");
    }
    for line in 1..=3 {
        desk.say(line, &json!({"type": "phone_leave"}));
    }
    desk.ask(3, json!({"type": "phone_thread", "session": ids[0]}));
    desk.say(4, &follow(&ids[3]));
    desk.next(4, "state");
    let of = |id: &str| {
        let all = home.driven();
        let its = |d: &Vec<Value>| d[0].as_array().is_some_and(|a| a.contains(&json!(id)));
        all.into_iter().filter(its).collect::<Vec<_>>()
    };
    until("the third is let go", || (of(&ids[2])[0].last() == Some(&json!("end"))).then_some(()));
    // The third session has no room now, whoever asks: the two that work go on, and the fourth is followed.
    let full = desk.ask(3, follow(&ids[2]));
    assert!(full["why"].as_str().is_some_and(|w| w.contains("Three")), "{full}");
    for id in &ids[..2] {
        assert!(of(id).len() == 1 && of(id)[0].last() != Some(&json!("end")), "{id} works still");
    }
    // Once one of them rests it is let go.
    desk.say(1, &follow(&ids[0]));
    desk.next(1, "state");
    desk.say(1, &send(&ids[0], "rest", "k2"));
    desk.next(1, "took");
    desk.say(1, &json!({"type": "phone_leave"}));
    until("it is let go", || (of(&ids[0])[0].last() == Some(&json!("end"))).then_some(()));
    assert!(of(&ids[1])[0].last() != Some(&json!("end")));
}

/// Words for a new chat that wait for room, as a driver that was let go has not ended yet, are begun for the right the
/// phone has when there is room, not for the one it had when it said them.
#[test]
fn a_new_chat_that_waited_for_room_is_not_begun_for_a_phone_whose_right_was_taken_away_meanwhile() {
    let home = Home::new();
    home.bare_drivers();
    let (s, slow, folder) = (home.store(), home.trusted("lingers"), home.trusted("shop"));
    let ids = [asked(&s, &slow, "one", "two"), asked(&s, &slow, "one", "two"), asked(&s, &folder, "one", "two")];
    let mut desk = Desk::of(&home);
    desk.may(1, &ALL);
    for id in &ids {
        desk.say(1, &follow(id));
        desk.next(1, "state");
    }
    // Three are there, and the two that nobody follows rest: one is let go for the new chat, and takes its time.
    let new = json!({"type": "phone_new", "n": 77, "kind": "chat", "folder": folder, "text": "hello", "key": "k1"});
    desk.say(1, &new);
    until("one is let go", || home.driven().iter().any(|d| d.last() == Some(&json!("end"))).then_some(()));
    assert_eq!(home.driven().len(), 3, "the fourth waits for its end");
    desk.may(1, &["look"]);
    desk.ask(1, json!({"type": "phone_list"}));
    std::fs::write(home.0.path().join("own/go"), "").expect("written");
    let no = desk.next(1, "phone_refused");
    assert_eq!(
        (&no["n"], &no["of"], &no["key"], &no["why"]),
        (&json!(77), &json!("phone_new"), &json!("k1"), &json!("rights"))
    );
    assert_eq!(home.driven().len(), 3, "nothing was begun for it");
}

#[test]
fn a_driver_that_dies_is_said_and_the_session_is_opened_again() {
    let home = Home::new();
    home.bare_drivers();
    let (s, folder) = (home.store(), home.trusted("shop"));
    let id = asked(&s, &folder, "one", "two");
    let mut desk = Desk::of(&home);
    desk.may(1, &ALL);
    desk.say(1, &follow(&id));
    desk.next(1, "state");
    desk.say(1, &send(&id, "die", "k"));
    let left = desk.next(1, "phone_leave");
    assert!(left["session"] == json!(id) && left["why"].as_str().is_some_and(|w| w.contains("stopped")), "{left}");
    desk.say(1, &follow(&id));
    desk.next(1, "state");
    // One that refuses to begin says why.
    let refuses = asked(&s, &home.trusted("refuses"), "one", "two");
    let f = desk.ask(1, follow(&refuses));
    assert_eq!((&f["write"], &f["error"]), (&json!(false), &json!("It does not begin here.")), "{f}");
    // One that ends while it begins: the phone is told, and may ask again.
    let early = asked(&s, &home.trusted("ends-early"), "one", "two");
    for _ in 0..2 {
        let f = desk.ask(1, follow(&early));
        assert!(f["write"] == false && f["error"].as_str().is_some_and(|e| e.contains("could not be opened")), "{f}");
    }
    // One that dies with the first words of a new chat: they are not taken, and may be said again.
    let new = json!({"type": "phone_new", "kind": "chat", "folder": folder, "text": "die", "key": "k9"});
    for _ in 0..2 {
        let no = desk.ask(1, new.clone());
        assert!(no["session"].is_null() && no["error"].as_str().is_some_and(|e| e.contains("stopped")), "{no}");
    }
    let begun = home.driven().len();
    assert_eq!(begun, 7, "one for each time it was asked for, and none beside");
}

/// A window opens a session the process has a driver for: it waits until that is gone, and the phone goes with it; a turn
/// at work is not cut off for it.
#[test]
fn a_program_that_opens_a_followed_session_gets_it_unless_a_turn_works_in_it() {
    let home = Home::new();
    home.bare_drivers();
    let (s, folder) = (home.store(), home.trusted("shop"));
    let id = asked(&s, &folder, "one", "two");
    let mut desk = Desk::of(&home);
    desk.may(1, &ALL);
    desk.say(1, &follow(&id));
    desk.next(1, "state");
    desk.say(1, &send(&id, "work", "k1"));
    desk.next(1, "took");
    // The driver says that it works a moment after that; the words it took count until then.
    let want = json!({"type": "lend_want", "session": id});
    desk.lends(7, want.clone());
    let have = desk.told(7);
    assert!(have["free"] == false && have["text"].as_str().is_some_and(|t| t.contains("Your phone works")), "{have}");
    desk.say(1, &send(&id, "rest", "k2"));
    desk.next(1, "took");
    let free = until("it rests", || {
        desk.lends(7, want.clone());
        Some(desk.told(7)).filter(|h| h["free"] == true)
    });
    assert_eq!(free, json!({"type": "lend_have", "session": id, "free": true}));
    assert_eq!(home.driven()[0].last(), Some(&json!("end")), "its driver was gone before the word");
    // The window has it now, and the phone follows it there without a word of its own.
    desk.has(7, &id, "idle");
    desk.begins(7, &id, 1);
    desk.lends(7, text(&piece("from the window"), &id));
    assert_eq!(desk.next(1, "text")["delta"], "from the window");
    assert_eq!(home.driven().len(), 1);
    // A session nobody drives is free at once.
    desk.lends(8, json!({"type": "lend_want", "session": "s9"}));
    assert_eq!(desk.told(8)["free"], true);
}

#[test]
fn a_new_chat_begins_in_a_trusted_folder_alone_in_ask_mode_and_once_for_its_key() {
    let home = Home::new();
    home.bare_drivers();
    let (s, folder) = (home.store(), home.trusted("shop"));
    let last = s.create(&folder, "the-model", "yolo").expect("create");
    user(&s, &last, "one");
    let strange = home.0.path().join("strange").display().to_string();
    std::fs::create_dir_all(&strange).expect("folder");
    asked(&s, &strange, "one", "two");
    let mut desk = Desk::of(&home);
    let phone = Phone::new("Pixel 8");
    phone.comes(&mut desk, 1);
    let all = desk.ask(1, json!({"type": "phone_folders"}));
    let paths: Vec<&Value> = all["folders"].as_array().expect("folders").iter().map(|f| &f["path"]).collect();
    assert_eq!(paths, [&json!(folder)], "{all}");
    let new = |folder: &str, words: &str, key: &str| json!({"type": "phone_new", "kind": "chat", "folder": folder, "text": words, "key": key});
    for at in [&strange, "/", &format!("{folder}/.."), &format!("{folder}/")] {
        let no = desk.ask(1, new(at, "hello", "k0"));
        assert!(no["error"].as_str().is_some_and(|e| e.contains("not trusted")), "{at}: {no}");
    }
    assert!(home.driven().is_empty());

    let first = desk.ask(1, new(&folder, "hello", "k1"));
    let session = first["session"].as_str().unwrap_or_else(|| panic!("{first}")).to_string();
    assert_eq!(first["key"], "k1");
    // Said again, as after a line that broke, on another line of the same phone: the same session, no other driver.
    phone.comes(&mut desk, 2);
    assert_eq!(desk.ask(2, new(&folder, "hello", "k1"))["session"], json!(session));
    let all = home.driven();
    assert_eq!(all.len(), 1);
    let args = all[0][0].as_array().expect("arguments").clone();
    let after = |name: &str| args.iter().position(|a| a == name).and_then(|at| args.get(at + 1)).cloned();
    // Not the mode of the last session there.
    assert_eq!((after("--mode"), after("--model")), (Some(json!("ask")), Some(json!("the-model"))), "{args:?}");
    assert_eq!(after("--resume"), None);
    let said = all[0].iter().find(|m| m["type"] == "lend").expect("the words");
    assert_eq!(said["m"], json!({"type": "phone_send", "text": "hello", "key": "k1", "when": "now"}));
    assert_eq!((&said["from"]["name"], &said["from"]["rights"]), (&json!("Pixel 8"), &json!(ALL)));

    // Words that were not taken are said so, and may be said again.
    let no = desk.ask(1, new(&folder, "refuse this", "k2"));
    assert_eq!((&no["error"], &no["session"]), (&json!("Not now."), &Value::Null), "{no}");
    assert!(desk.ask(1, new(&folder, "hello", "k2"))["session"].is_string());
    let task =
        json!({"type": "phone_new", "kind": "task", "folder": folder, "text": "tidy", "edits": true, "key": "k3"});
    assert!(desk.ask(1, task)["session"].is_string());
    let last = home.driven().pop().expect("a driver");
    let said = last.iter().find(|m| m["type"] == "lend").expect("the words");
    assert_eq!(said["m"], json!({"type": "agent_task_new", "prompt": "tidy", "edits": true, "key": "k3"}));
}

#[test]
fn a_session_in_yolo_is_watched_and_stopped_and_never_written_from_a_phone() {
    let home = Home::new();
    let mut desk = Desk::of(&home);
    desk.may(1, &ALL);
    let m = json!({"type": "lend_session", "session": "s1", "folder": "/w", "mode": "yolo", "state": "working"});
    desk.lends(1, m);
    let f = desk.ask(1, follow("s1"));
    assert!(f["write"] == false && f["why"].as_str().is_some_and(|w| w.contains("yolo")), "{f}");
    desk.told(1);
    for m in [
        send("s1", "Go on", "k"),
        json!({"type": "agent_task_new", "session": "s1", "prompt": "x", "edits": true, "key": "k"}),
        json!({"type": "queue_now", "session": "s1", "id": 1}),
    ] {
        assert_eq!(desk.ask(1, m.clone())["why"], "read_only", "{m}");
    }
    desk.say(1, &json!({"type": "phone_stop", "session": "s1", "turn": 7}));
    assert_eq!(desk.told(1)["m"], json!({"type": "phone_stop", "turn": 7}));
}

/// Whatever a phone says to a session, no word of it is a command to the program: neither a mode, a shell line nor trust.
#[test]
fn words_that_would_command_the_program_are_refused_before_any_driver_hears_them() {
    let home = Home::new();
    let mut desk = Desk::of(&home);
    desk.has(1, "s1", "idle");
    desk.may(1, &ALL);
    desk.ask(1, follow("s1"));
    desk.told(1);
    for words in ["/mode yolo", " !ls", "/trust yes", "!rm -rf .", "\t/mode yolo"] {
        let no = desk.ask(1, send("s1", words, "k"));
        assert_eq!(no["type"], "phone_refused", "{words}: {no}");
        assert_eq!((&no["key"], &no["why"]), (&json!("k"), &json!("words")), "{words}: {no}");
    }
    desk.say(1, &send("s1", "the last", "k9"));
    assert_eq!(desk.told(1)["m"]["text"], "the last", "it heard none of the others");
}

/// A yes holds for the string that was shown, on the line it was shown on, signed by the phone's own key; for nothing else.
#[test]
fn a_yes_is_taken_for_the_very_question_that_was_shown_on_that_line_and_no_other() {
    let home = Home::new();
    let mut desk = Desk::of(&home);
    desk.has(1, "s1", "waiting");
    let mut phone = Phone::new("Pixel 8");
    let mut other = Phone::new("Another");
    other.nonce = [9; 32];
    phone.comes(&mut desk, 1);
    other.comes(&mut desk, 2);
    // Its question alone, with nothing followed: as from a notification.
    desk.say(1, &json!({"type": "phone_question", "session": "s1", "id": "p1"}));
    assert_eq!(desk.told(1)["m"], json!({"type": "phone_question", "id": "p1"}));
    desk.lends(1, json!({"type": "lend", "session": "s1", "m": question("s1", "p1", "a.txt"), "to": 1}));
    let ask = desk.next(1, "phone_ask");
    assert!(!desk.heard(2, "phone_ask"));
    // Whoever was not asked cannot answer, however well it signs.
    let refused = |desk: &mut Desk, line: u64, m: Value, why: &str| {
        let no = desk.ask(line, m.clone());
        assert_eq!((&no["type"], &no["why"]), (&json!("phone_refused"), &json!(why)), "{m}: {no}");
    };
    refused(&mut desk, 2, other.yes(&ask), "not_followed");
    // Another string than the one that was shown, another line's number, another key, no signature at all.
    let changed = ask["body"].as_str().expect("body").replace("a.txt", "b.txt");
    refused(&mut desk, 1, phone.says_yes(&ask, &changed), "wrong");
    phone.nonce = [9; 32];
    let elsewhere = phone.yes(&ask);
    refused(&mut desk, 1, elsewhere, "wrong");
    phone.nonce = [1; 32];
    refused(&mut desk, 1, Phone::new("Pixel 8").yes(&ask), "wrong");
    let mut unsigned = no(&ask);
    unsigned["answer"] = json!("yes");
    refused(&mut desk, 1, unsigned, "wrong");

    // The question under that number is another one now: the yes to the one before is not a yes to it.
    let before = phone.yes(&ask);
    desk.lends(1, json!({"type": "lend", "session": "s1", "m": question("s1", "p1", "b.txt"), "to": 1}));
    let ask = desk.next(1, "phone_ask");
    refused(&mut desk, 1, before, "wrong");
    // Its line breaks and comes again with another number: what was signed for the old one is worth nothing, and
    // nothing was asked on the new one.
    let old = phone.yes(&ask);
    desk.put(&json!({"line": 1, "gone": true}));
    phone.nonce = [3; 32];
    phone.comes(&mut desk, 3);
    refused(&mut desk, 3, old.clone(), "not_followed");
    desk.lends(1, json!({"type": "lend", "session": "s1", "m": question("s1", "p1", "b.txt"), "to": 3}));
    let ask = desk.next(3, "phone_ask");
    refused(&mut desk, 3, old, "wrong");

    // The right one reaches the driver with the hash of what was shown, which it holds against what is open there.
    let mut yes = phone.yes(&ask);
    yes["n"] = json!(5);
    desk.say(3, &yes);
    let told = desk.told(1);
    let of: String = texts::of_body(ask["body"].as_str().expect("body")).iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(told["m"], json!({"type": "phone_answer", "n": 5, "id": "p1", "yes": true, "of": of, "by": "Pixel 8"}));
    assert_eq!(told["from"]["line"], 3);
    let settled = json!({"type": "answered", "n": 5, "id": "p1", "answer": "yes", "by": "Pixel 8"});
    desk.lends(1, json!({"type": "lend", "session": "s1", "m": settled, "to": 3}));
    assert_eq!(desk.next(3, "answered")["n"], 5);
    // Answered once: there is no second yes to it.
    refused(&mut desk, 3, phone.yes(&ask), "not_followed");
    // A no needs no signature, only the question.
    desk.lends(1, json!({"type": "lend", "session": "s1", "m": question("s1", "p2", "c.txt"), "to": 3}));
    let ask = desk.next(3, "phone_ask");
    desk.say(3, &no(&ask));
    assert_eq!(desk.told(1)["m"]["yes"], false);
    // One that was cut to fit cannot be allowed: what is not shown is not said yes to.
    let mut long = question("s1", "p3", "d.txt");
    long["cut"] = json!(true);
    desk.lends(1, json!({"type": "lend", "session": "s1", "m": long, "to": 3}));
    let ask = desk.next(3, "phone_ask");
    refused(&mut desk, 3, phone.yes(&ask), "too_long");
    // Nor a picture of the computer's screen, however well the yes is signed: that is said yes to there. The driver, whose
    // question it is, hears of a no alone.
    let mut screen = question("s1", "p4", "the whole screen");
    let body = json!({"v": 1, "id": "p4", "session": "s1", "tool": "screenshot", "computer_only": true});
    (screen["body"], screen["cut"]) = (json!(body.to_string()), json!(true));
    desk.lends(1, json!({"type": "lend", "session": "s1", "m": screen, "to": 3}));
    let ask = desk.next(3, "phone_ask");
    refused(&mut desk, 3, phone.yes(&ask), "failed");
    desk.say(3, &no(&ask));
    let told = desk.told(1);
    assert_eq!((&told["m"]["id"], &told["m"]["yes"]), (&json!("p4"), &json!(false)));
    // A phone that may look and no more is not heard.
    desk.may(3, &["look"]);
    refused(&mut desk, 3, no(&ask), "rights");
}

/// A question answered on the computer, or by another phone, is settled on every phone that was asked it.
#[test]
fn a_question_settled_elsewhere_is_settled_on_every_phone_that_was_asked_it() {
    let home = Home::new();
    let mut desk = Desk::of(&home);
    desk.has(1, "s1", "waiting");
    let phones = [Phone::new("One"), Phone::new("Two")];
    for (line, p) in (1..).zip(&phones) {
        p.comes(&mut desk, line);
    }
    desk.ask(1, follow("s1"));
    desk.begins(1, "s1", 1);
    desk.lends(1, text(&question("s1", "p1", "a.txt"), "s1"));
    let ask = desk.next(1, "phone_ask");
    // The second follows nothing: it was asked from its notification.
    desk.lends(1, json!({"type": "lend", "session": "s1", "m": question("s1", "p1", "a.txt"), "to": 2}));
    desk.next(2, "phone_ask");
    desk.lends(1, text(&json!({"type": "answered", "id": "p1", "answer": "no", "by": "the window"}), "s1"));
    for line in [1, 2] {
        let a = desk.next(line, "answered");
        assert_eq!((&a["session"], &a["id"], &a["by"]), (&json!("s1"), &json!("p1"), &json!("the window")), "{a}");
    }
    assert_eq!(desk.ask(1, phones[0].yes(&ask))["why"], "gone");
}
