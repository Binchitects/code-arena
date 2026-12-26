//! The session's side of a phone that follows it: what a phone says, and how the session stands for it.
//! docs/phone-protocol.md has each message.
//!
//! A phone's words reach a driver inside `lend` alone: from the phone process, over the pipes of a driver it started
//! (`ide --stdio --client phone`, [`for_driver`]) or over the line on which this program lends its session
//! (`phone/lend.rs`). They come to the driver's loop as [`LENT`] messages, names of the driver's own that no page, no
//! window and no editor can send ([`of_face`]). [`word`] reads one in the same step of the loop that then acts on it:
//! what it asks is looked at as things stand at that moment (the mode, the turn that runs, the question that is open),
//! and what is left is the driver's own message, said by the phone's line as if it were a face. So nothing can change
//! between the look and the act, and no phone's message has a way of its own through the session.
//!
//! - `phone_send{text, key, when}` becomes `send`. Refused in a yolo session, and words that begin with `/` or `!`.
//! - `phone_stop{turn}` becomes `stop` for that turn alone. One that comes when no turn runs holds what waits.
//! - `phone_answer{id, yes, of, by}` settles the question that is open under that id when its string is the one the
//!   phone was told (`question.rs`): once, never for always. `answered{id, answer, by, job?}` says so to every face.
//! - `phone_question{id}`, `phone_changes`, `phone_change{path, from?}` are answered to the line that asked.
//! - `question_answer` picks among the agent's choices; words of the phone's own with it need the right to write, and
//!   are refused in yolo.
//! - Everything else a phone may say is a message the driver has already; what would begin work is refused in yolo.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver. Its list of messages is empty, as what stands
//! there is every face's to say.

use std::collections::{HashSet, VecDeque};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use ca_phone::wire::names::{CHECKED_ANSWER, Kind, Right, Way};
use ca_phone::wire::shape;
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::ide::Asks;
use crate::ide_chat::times::TurnTimes;
use crate::ide_ext::{Area, Ctx, Shared, TurnEnd, kind, send, send_to, stamped};
use crate::phone::lend;
use crate::phone::passes::{Refused, answered_here, for_phone};

mod changes;
pub(crate) mod question;

/// This area in the driver.
pub struct Here;

impl Area for Here {
    fn start(sh: &Shared) {
        let phones = sh.kept.of::<Phones>();
        let title = title(sh);
        phones.stands.send_modify(|n| {
            *n = Now {
                session: sh.session.clone(),
                folder: sh.folder.clone(),
                title,
                mode: sh.mode_now(),
                asking: n.asking,
                // The person's tasks go on whatever session is opened.
                beside: n.beside & AGENTS,
                beside_since: n.beside_since,
                ..Now::default()
            };
        });
        sh.kept.of::<crate::ide_agents::Book>().tells(phones);
        lend::begin(sh);
        set(sh, &sh.settings, true);
    }

    async fn before_turn(ctx: &mut Ctx<'_>, _message: &str) {
        let phones = ctx.sh.kept.of::<Phones>();
        phones.stands.send_modify(|n| (n.state, n.since) = ("working", crate::ide_jobs::now_ms()));
    }

    async fn after_turn(ctx: &mut Ctx<'_>, end: &TurnEnd) {
        let state = match (end.stopped, &end.error) {
            (true, _) => "stopped",
            (_, Some(_)) => "failed",
            _ => "done",
        };
        // A session gets its title from its first words.
        let title = title(ctx.sh);
        let phones = ctx.sh.kept.of::<Phones>();
        phones.beside(GOAL, ctx.sh.goals.get().working());
        phones.stands.send_modify(|n| {
            (n.state, n.since) = (state, crate::ide_jobs::now_ms());
            n.title = title;
        });
    }

    /// Every change of the goal is said by a `tasks`.
    fn tasks(sh: &Shared, _v: &mut Value) {
        sh.kept.of::<Phones>().beside(GOAL, sh.goals.get().working());
    }

    /// Every change of the mode is said by a `status`, a turn running or not.
    fn status(sh: &Shared, _p: Option<&crate::session::Prepared>, v: &mut Value) {
        let Some(mode) = v["mode"].as_str() else { return };
        sh.kept.of::<Phones>().stands.send_if_modified(|n| {
            let other = n.mode != mode;
            if other {
                n.mode = mode.to_string();
            }
            other
        });
    }
}

/// The settings as they are now, at a session's start and at each change of them: with phones on, this program lends its
/// session, and sees to it that there is a process for phones; both on a thread of their own. Nothing at all where
/// phones are off and were. `now`: `sh` is the session the driver works in.
pub(crate) fn set(sh: &Shared, settings: &ca_settings::Settings, now: bool) {
    let on = crate::phone::on(settings);
    let was = sh.kept.of::<Phones>().on.send_replace(on);
    if lend::line::is().is_none() {
        return;
    }
    if on {
        lend::line::lends(sh, now);
    } else if was {
        crate::ide_chat::queue::phones_off(sh);
        lend::line::off(&sh.paths);
    }
}

fn title(sh: &Shared) -> String {
    let store = sh.store.lock().unwrap_or_else(PoisonError::into_inner);
    store.summary(&sh.session).map(|s| s.title).unwrap_or_default()
}

/// This computer's name, as a question's string has it.
pub(crate) fn computer() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(crate::account::machine_name)
}

/// How the session stands, for the phones' list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Now {
    pub session: String,
    pub folder: String,
    pub title: String,
    pub mode: String,
    /// One of the row's words; empty: it did nothing yet.
    pub state: &'static str,
    /// Since when, in milliseconds since the epoch.
    pub since: u64,
    /// How many questions of the agent's own wait for the person.
    pub asking: usize,
    /// What goes on with no turn running: [`AGENTS`], [`LOOPS`], [`QUEUE`], [`GOAL`]; and since when.
    pub beside: u8,
    pub beside_since: u64,
}

/// A sub-agent or a background task works.
pub(crate) const AGENTS: u8 = 1;
/// A loop runs again and again until it is stopped.
pub(crate) const LOOPS: u8 = 2;
/// What waits begins by itself.
pub(crate) const QUEUE: u8 = 4;
/// A goal is worked on, turn after turn.
pub(crate) const GOAL: u8 = 8;

/// What the driver keeps of the phones, for as long as it runs.
#[derive(Default)]
pub(crate) struct Phones {
    /// Phones are switched on.
    on: watch::Sender<bool>,
    stands: watch::Sender<Now>,
    seen: Mutex<Seen>,
}

#[derive(Default)]
struct Seen {
    /// Phones follow the session.
    followed: bool,
    /// The lines that said something here: each is a face to the areas that keep something of one.
    lines: HashSet<u64>,
    /// The names of the words taken last, the newest last: the same words sent again are not taken twice.
    keys: VecDeque<String>,
    /// What lines asked with a number of their own (`n`) and were not answered yet: the line, the answer's name, the
    /// number. The answer to that line holds the same.
    asked: VecDeque<(u64, &'static str, Value)>,
}

/// How many names of words are kept.
const KEYS: usize = 500;
/// How many numbers of questions not answered yet are kept.
const ASKED: usize = 64;

impl Phones {
    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a phone may be asked here at all: what a question would change is worked out for one then.
    pub fn on(&self) -> bool {
        *self.on.borrow() || crate::remote_face::phone()
    }

    /// Whether phones are switched on, as it changes.
    pub fn switch(&self) -> watch::Receiver<bool> {
        self.on.subscribe()
    }

    pub fn now(&self) -> Now {
        self.stands.borrow().clone()
    }

    /// Whether `what` of the work beside the turns goes on: a session of which some does is at work.
    pub fn beside(&self, what: u8, works: bool) {
        self.stands.send_if_modified(|n| {
            let is = if works { n.beside | what } else { n.beside & !what };
            if n.beside == 0 && is != 0 {
                n.beside_since = crate::ide_jobs::now_ms();
            }
            std::mem::replace(&mut n.beside, is) != is
        });
    }

    pub fn watch(&self) -> watch::Receiver<Now> {
        self.stands.subscribe()
    }

    /// The agent asks the person to choose, until what is given back is let go of.
    pub fn asking(self: &std::sync::Arc<Self>) -> Asking {
        self.stands.send_modify(|n| n.asking += 1);
        Asking(self.clone())
    }

    /// Line `line` asked with the number `n` what a message named `answer` answers.
    fn asks(&self, line: u64, answer: &'static str, n: Value) {
        let mut seen = self.seen();
        if seen.asked.len() == ASKED {
            seen.asked.pop_front();
        }
        seen.asked.push_back((line, answer, n));
    }

    /// The number line `line` gave to what is answered by a message named `name`, once: the oldest such.
    pub fn number(&self, line: u64, name: &str) -> Option<Value> {
        let mut seen = self.seen();
        let at = seen.asked.iter().position(|(l, of, _)| *l == line && *of == name)?;
        seen.asked.remove(at).map(|(.., n)| n)
    }

    /// The line that asked first, by a number, for what a message named `name` answers. Some answers of the driver's go to
    /// every face, with no word of who asked (a sub-agent's work, a job stopped): they are that line's.
    pub fn asker(&self, name: &str) -> Option<u64> {
        const TO_EVERYONE: &[&str] =
            &["agent_task", "agent_task_stop", "agent_task_new", "job_stop", "loop_stop", "goal_pause", "goal_cancel"];
        let first = || self.seen().asked.iter().find(|(_, of, _)| *of == name).map(|(l, ..)| *l);
        TO_EVERYONE.contains(&name).then(first)?
    }

    /// Words that were taken came to nothing after all: sent again they are new.
    pub fn forget(&self, key: &Value) {
        if let Some(key) = key.as_str() {
            self.seen().keys.retain(|k| k != key);
        }
    }
}

/// See [`Phones::asking`].
pub(crate) struct Asking(std::sync::Arc<Phones>);

impl Drop for Asking {
    fn drop(&mut self) {
        self.0.stands.send_modify(|n| n.asking = n.asking.saturating_sub(1));
    }
}

/// A phone's line is the face of this number and its own: far above any page's.
pub(crate) const PHONES: u64 = 1 << 48;

/// The key on a message that a phone sent, with the phone's name: the driver's own, never a face's ([`of_face`]).
pub(crate) const PHONE: &str = "_phone";

/// The messages of the phone process's line as they come to the loop.
const LENT: [&str; 3] = ["_lend", "_lend_follow", "_lend_leave"];

/// Another program wants the session: it goes there between turns alone. Said in a driver of the phone process' own.
pub(crate) const WANTED: &str = "_lend_wanted";

/// What the driver tells the teller alone (`phone/lend.rs`), among what it says to the faces: a phone follows this
/// session from here on, none does, and a question is wanted by its name.
pub(crate) const FOLLOWED: &str = "_phone_follows";
pub(crate) const LEFT: &str = "_phone_left";
pub(crate) const TOLD: &str = "_phone_asks";

/// A line of the phone process to a driver of its own (`ide --stdio --client phone`), as it goes on to the session:
/// what stands in the protocol's list for a program that lends a session, made anew, and nothing else.
pub fn for_driver(m: &Value) -> Option<Value> {
    let (what, mut m) = shape::read(Way::ComputerToLender, m).ok()?;
    let own = LENT.iter().find(|name| name[1..] == *what.name)?;
    m["type"] = json!(own);
    Some(m)
}

/// Whether a message is a line of the phone process's.
pub(crate) fn lent(m: &Value) -> bool {
    LENT.contains(&kind(m)) || kind(m) == WANTED
}

/// A face's message as the driver takes it. None: a name of the driver's own, which is not a face's to send. The one
/// face that says such names is the phone process, to a driver it started, and what it says is read before
/// ([`for_driver`]).
pub(crate) fn of_face(face: u64, mut m: Value) -> Option<Value> {
    if kind(&m).starts_with('_') && !(crate::remote_face::phone() && lent(&m)) {
        return None;
    }
    // Who sent it is not a face's to say.
    if let Some(o) = m.as_object_mut() {
        o.shift_remove(PHONE);
    }
    Some(stamped(m, face))
}

/// The driver works in another session: nobody follows this one here any more.
pub(crate) fn moved(was: &Shared) {
    leave(was);
}

fn leave(sh: &Shared) {
    let phones = sh.kept.of::<Phones>();
    let lines = {
        let mut seen = phones.seen();
        seen.followed = false;
        seen.asked.clear();
        std::mem::take(&mut seen.lines)
    };
    for line in lines {
        crate::ide_notify::seen(sh, Some(PHONES + line), &json!({"type": "bye"}));
    }
    send_to(&sh.out, Some(PHONES), json!({"type": LEFT}));
}

/// One of the phone process's lines, read as things stand now: what the driver is to do for it, as a message of its
/// own from the face it comes from; none when that is all of it. `running`: a turn runs and hears it.
pub(crate) fn word(sh: &Shared, asks: &Asks, m: &Value, running: bool) -> Option<(u64, Value)> {
    let session = m["session"].as_str().unwrap_or("");
    let ours = session == sh.session;
    match kind(m) {
        WANTED => {
            // A task, a loop and what goes on by itself would end with the program, as a turn would.
            let works = running || sh.kept.of::<Phones>().now().beside != 0;
            if works {
                return None;
            }
            crate::log::line("another program opens the session: the phone's driver ends");
            send(&sh.out, json!({"type": "remote_refused", "error": crate::remote_face::TAKEN_UP_PHONE}));
            crate::remote_face::ends_soon();
            Some((0, stamped(json!({"type": "quit"}), 0)))
        }
        "_lend_leave" => {
            if ours {
                leave(sh);
            }
            None
        }
        "_lend_follow" => {
            let face = PHONES + m["to"].as_u64()?;
            if !ours {
                let of = json!({"type": "phone_follow", "session": session});
                send_to(&sh.out, Some(face), elsewhere().told(&of));
                return None;
            }
            {
                let phones = sh.kept.of::<Phones>();
                let mut seen = phones.seen();
                seen.followed = true;
                seen.lines.insert(face - PHONES);
            }
            send_to(&sh.out, Some(face), json!({"type": FOLLOWED, "session": session}));
            Some((face, stamped(json!({"type": "state"}), face)))
        }
        _ => {
            let line = m["from"]["line"].as_u64()?;
            let face = PHONES + line;
            let mut said = m["m"].clone();
            said["session"] = json!(session);
            let from =
                From { face, name: m["from"]["name"].as_str().unwrap_or(""), right: right(&m["from"]["rights"]) };
            let done = if ours { read(sh, asks, &said, &from, running) } else { Err(elsewhere()) };
            match done {
                Ok(m) => m.map(|m| (face, stamped(m, face))),
                Err(why) => {
                    send_to(&sh.out, Some(face), why.told(&said));
                    None
                }
            }
        }
    }
}

/// The phone a message is from.
struct From<'a> {
    face: u64,
    name: &'a str,
    right: Right,
}

fn right(words: &Value) -> Right {
    Right::of(words.as_array().into_iter().flatten().filter_map(Value::as_str))
}

fn elsewhere() -> Refused {
    Refused::new("gone", "This program works in another session now.")
}

fn yolo(sh: &Shared) -> bool {
    sh.mode_now() == ca_agent::Mode::Yolo.name()
}

fn read_only() -> Refused {
    Refused::new(
        "read_only",
        "This session runs in yolo mode: a phone only reads it, stops it and answers its questions.",
    )
}

/// A phone's message as the driver's own; none: it is answered. Else why it is not done.
fn read(sh: &Shared, asks: &Asks, said: &Value, from: &From<'_>, running: bool) -> Result<Option<Value>, Refused> {
    if said["type"] == "phone_answer" {
        return answer(sh, asks, said, from).map(|()| None);
    }
    let (what, mut m) = for_phone(from.right, said)?;
    let phones = sh.kept.of::<Phones>();
    phones.seen().lines.insert(from.face - PHONES);
    // Its answer to this line holds the line's own number for it (`lend.rs` puts it in), once it is known to be given.
    let answer = if what.name == "phone_question" { "phone_ask" } else { what.name };
    let answer = ca_phone::wire::names::find(Way::ComputerToPhone, answer).map(|a| a.name);
    let number = answer.zip(Some(m["n"].clone()).filter(|n| !n.is_null()));
    let numbered = || {
        if let Some((answer, n)) = number.clone() {
            phones.asks(from.face - PHONES, answer, n);
        }
    };
    if what.name == "phone_question" {
        numbered();
        let id = &m["id"];
        send_to(&sh.out, Some(from.face), json!({"type": TOLD, "session": sh.session, "id": id}));
        return Ok(None);
    }
    if answered_here(what) {
        return Err(Refused::new("wrong", "That is not a session's to answer."));
    }
    if let Some(o) = m.as_object_mut() {
        o.shift_remove("session");
        o.shift_remove("n");
    }
    // What begins work, or lets it go on: never in a session that asks nobody.
    let works = ["phone_send", "queue_edit", "queue_now", "queue_continue", "agent_task_new"];
    if works.contains(&what.name) && yolo(sh) {
        return Err(read_only());
    }
    // Sent again as its line broke before it heard: taken once.
    if let Some(key) = m["key"].as_str() {
        let mut seen = phones.seen();
        if seen.keys.iter().any(|k| k == key) {
            drop(seen);
            send_to(&sh.out, Some(from.face), json!({"type": "took", "session": sh.session, "key": key}));
            return Ok(None);
        }
        if seen.keys.len() == KEYS {
            seen.keys.pop_front();
        }
        seen.keys.push_back(key.to_string());
    }
    numbered();
    match what.name {
        "phone_send" => {
            let mut to = json!({"type": "send", "text": m["text"], "key": m["key"], PHONE: from.name});
            if m["when"] == "after" {
                to["when"] = json!("after");
            }
            Ok(Some(to))
        }
        "phone_stop" => {
            let now = sh.kept.of::<TurnTimes>().began_at();
            if running && now.is_some() && now == m["turn"].as_u64() {
                Ok(Some(json!({"type": "stop"})))
            } else {
                // Pressed as its turn ended: what waits does not go on against it, as after the person's own Stop. A
                // turn that runs by now is another's, and is left alone.
                if !running {
                    crate::ide_chat::queue::stop(sh);
                }
                Err(Refused::new("gone", "That turn is over."))
            }
        }
        "question_answer" => {
            // Words of the phone's own beside a choice are words written into the session: the model reads them. So
            // they need the right to write, as `phone_send` does (in auto-edit mode what they lead to changes files
            // unasked), and in yolo mode, where nobody is asked before anything, they are never taken.
            let own = |a: &Value| a["text"].as_str().is_some_and(|t| !t.trim().is_empty());
            let words = m["answers"].as_array().is_some_and(|all| all.iter().any(own));
            if words && from.right < Right::Work {
                return Err(Refused::new(
                    "rights",
                    "This phone may pick one of the choices, and add no words of its own: its rights are given on the \
                     computer.",
                ));
            }
            if words && yolo(sh) {
                return Err(Refused::new(
                    "read_only",
                    "This session runs in yolo mode: a phone picks one of the choices there, and adds no words of its own.",
                ));
            }
            let open = sh.kept.of::<crate::ide_question::Questions>().waits(m["id"].as_u64().unwrap_or(0));
            if open { Ok(Some(m)) } else { Err(Refused::new("gone", "It is not asked any more.")) }
        }
        "phone_changes" => {
            let (sh, face) = (sh.clone(), from.face);
            tokio::task::spawn_blocking(move || {
                let mut told = changes::files(&sh);
                told["session"] = json!(sh.session);
                send_to(&sh.out, Some(face), told);
            });
            Ok(None)
        }
        "phone_change" => {
            let (sh, face) = (sh.clone(), from.face);
            tokio::task::spawn_blocking(move || {
                let from = m["from"].as_u64().and_then(|n| usize::try_from(n).ok()).unwrap_or(0);
                let mut told = changes::file(&sh, m["path"].as_str().unwrap_or(""), from);
                told["session"] = json!(sh.session);
                send_to(&sh.out, Some(face), told);
            });
            Ok(None)
        }
        "queue_edit" => {
            m[PHONE] = json!(from.name);
            Ok(Some(m))
        }
        _ => Ok(Some(m)),
    }
}

/// `phone_answer` as the phone process says it once it has checked the signature: the question open now under that id is
/// settled, when it is the one the phone was told.
fn answer(sh: &Shared, asks: &Asks, said: &Value, from: &From<'_>) -> Result<(), Refused> {
    if from.right < Right::Answer {
        return Err(Refused::new("rights", "This phone may not do that: its rights are given on the computer."));
    }
    let text = |name: &str| {
        let most = CHECKED_ANSWER.iter().find(|f| f.name == name).map(|f| &f.kind);
        let Some(Kind::Text(most)) = most else { return None };
        said[name].as_str().filter(|t| t.len() <= *most)
    };
    let (Some(id), Some(of), Some(by), Some(yes)) = (text("id"), text("of"), text("by"), said["yes"].as_bool()) else {
        return Err(Refused::new("wrong", "The answer is not right."));
    };
    let (n, job) = asks.answered(id, yes, of)?;
    let mut told = json!({"type": "answered", "id": n, "answer": if yes { "yes" } else { "no" }, "by": by});
    if let Some(job) = &job {
        told["job"] = json!(job);
    }
    // The line that answered first, with its answer's number: by it alone the app knows its own, and one that answered
    // from its list follows nothing here. The process tells the other phones by it (`Teller`); the faces hear the second.
    let mut own = told.clone();
    (own["session"], own["n"]) = (json!(sh.session), said["n"].clone());
    send_to(&sh.out, Some(from.face), own);
    send(&sh.out, told);
    Ok(())
}

/// Whether every message a phone may say to a session goes on to one of the driver's: [`read`] names what is made
/// another, and the rest must be there under its own name.
#[cfg(test)]
fn passes_on(name: &str) -> bool {
    let made = ["phone_answer", "phone_send", "phone_stop", "phone_changes", "phone_change"];
    made.contains(&name) || crate::ide_ext::rule(name).is_some()
}

#[cfg(test)]
mod tests {
    use ca_phone::wire::names;

    use super::*;

    #[test]
    fn every_word_a_phone_has_for_a_session_is_one_the_driver_answers() {
        for m in names::own(Way::PhoneToComputer).iter().filter(|m| m.about == names::About::Driver) {
            assert!(passes_on(m.name), "{} would be dropped in silence", m.name);
        }
    }

    #[test]
    fn only_the_phone_process_says_what_is_the_driver_s_own_and_no_face_says_who_sent_it() {
        let lend = json!({"type": "lend", "session": "s", "m": {"type": "phone_send"}, "secret": 1,
            "from": {"line": 1, "name": "P", "rights": ["look"]}});
        let own = for_driver(&lend).expect("it goes on");
        assert_eq!(own["type"], "_lend");
        assert!(own.get("secret").is_none(), "made anew");
        for m in [&own, &json!({"type": "_lend_follow", "session": "s", "to": 1}), &json!({"type": "_settings_read"})] {
            // This process is no driver of the phone process's, so every face is one of the others.
            assert_eq!(of_face(1, m.clone()), None);
            assert_eq!(for_driver(m), None, "its own names are not the line's");
        }
        for m in [
            json!({"type": "send", "text": "x"}),
            json!({"type": "phone_send"}),
            json!({"type": "lend"}),
            json!({"type": "lend_hello", "ok": true, "lend": 1}),
            json!({"type": "quit"}),
        ] {
            assert_eq!(for_driver(&m), None, "{m}");
        }
        let forged = of_face(4, json!({"type": "send", "text": "x", PHONE: "Pixel", "_face": 9})).expect("a face's");
        assert!(forged.get(PHONE).is_none());
        assert_eq!(crate::ide_ext::asked_by(&forged), Some(4));
    }
}
