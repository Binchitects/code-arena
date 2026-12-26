//! The queue: the messages the person sent to be run once the work is over, each as a turn of its own, one after the
//! other in their order. One of each session, the same for the IDE's driver (`ide_chat::queue`) and the terminal's chat.
//!
//! What it decides, whoever drives it:
//!
//! - **When the next one begins** ([`Line::ready`]): when nothing runs, the queue is not held, and the work is over.
//!   It is not over while a goal is worked on (its end or pause is), nor while a proposed plan waits for the person's
//!   yes ([`Waits`]). What the agent asks in a turn, its sub-agents and a compaction are inside the turn. A background
//!   job is not waited for: it may never end; one that ends is told to the agent first.
//! - **When it is held** ([`Held`]): the person held it, stopped the answer, the answer failed, the message could not be
//!   sent, or Code Arena ended before these were. Then nothing begins by itself: the person continues it, runs one, or
//!   clears it. What the person sends besides runs as ever, and leaves the queue as it was.
//! - **That none is lost or run twice**: the next one is taken out as its turn begins ([`Line::begin`]) and is kept as
//!   begun until the turn is over ([`Line::ran`]); one that was not sent after all goes back to its place
//!   ([`Line::back`]). `session::left` keeps it all with the session, and says at the next start which were run.
//!
//! A message runs in the mode, with the model and in the project in force when its turn begins, as one typed then does:
//! a queue never brings back a mode that asks less than the one now chosen.

use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Map, Value, json};

use super::left::{InLine, Queued};

/// The most messages the queue takes.
pub const MOST: usize = 100;
/// The most they may be in all, with what goes with them, in bytes: it is written with the session at every change.
pub const MOST_BYTES: usize = 2_000_000;

/// Why the queue does not go on with a message whose files an earlier run had.
pub const FILES_GONE: &str = "its attached files were lost when Code Arena ended. Run that one now to send it \
                              without them, or remove it and send it again with them.";

/// Why it does not go on with a message a phone sent, in a session that is in yolo mode by now.
pub const FROM_A_PHONE: &str = "it is from a phone, and nothing from a phone begins in yolo mode. Choose another mode \
                                and continue, change its words to make them yours, or remove it.";

/// Why it does not go on with a message of a phone that was taken away since, or may not write any more.
pub const PHONE_GONE: &str = "it is from a phone that was taken away since, or that may not write any more. Change its \
                              words to make them yours, or remove it.";

/// How a queue stands that was held as phones were switched off.
const PHONES_OFF: &str = "Held, as phones were switched off and a phone's messages wait here: continue to send them all \
                          the same, change them, or remove them.";

/// A name for a message, its own in every run.
pub fn uid() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    format!("{now:x}-{:x}-{:x}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))
}

/// One message of the queue.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Item {
    /// Its number for the faces of this run.
    pub id: u64,
    pub uid: String,
    /// The words, as the person sees them.
    pub text: String,
    /// The message as the face sent it (null: the words are all of it).
    pub msg: Value,
    /// What the editor showed as it was sent, for the model.
    pub note: Option<String>,
    /// The session's last message as it was sent.
    pub after: i64,
    /// Its turn was begun, with this as the session's last message.
    pub began: Option<i64>,
    /// What the faces show with it (its quote, its files).
    pub fields: Map<String, Value>,
    /// Code Arena ended as its turn began: it may have been done already.
    pub again: bool,
    /// Code Arena ended since: the files sent with it are known by their names alone.
    pub files_gone: bool,
    /// The phone that sent it, by its name: put there by the driver alone, on what came from the phone process.
    pub phone: Option<String>,
}

impl Item {
    pub fn new(id: u64, text: &str) -> Item {
        Item { id, uid: uid(), text: text.to_string(), ..Default::default() }
    }

    /// Files or pictures go with it.
    pub fn has_files(&self) -> bool {
        self.msg["attachments"].as_array().is_some_and(|a| !a.is_empty())
    }

    /// A command (`/name`) or a `!command`: no words for a running turn to read.
    pub fn is_command(&self) -> bool {
        self.text.trim_start().starts_with(['/', '!'])
    }

    fn bytes(&self) -> usize {
        self.text.len() + self.msg.to_string().len() + self.note.as_deref().map_or(0, str::len)
    }

    /// As the faces are told it.
    pub fn json(&self) -> Value {
        let mut v = json!({"id": self.id, "text": self.text, "later": true, "after": true});
        if self.again {
            v["again"] = json!(true);
        }
        if self.files_gone {
            v["files_gone"] = json!(true);
        }
        if let Some(phone) = &self.phone {
            v["phone"] = json!(phone);
        }
        if let Some(o) = v.as_object_mut() {
            for (k, f) in &self.fields {
                o.entry(k.clone()).or_insert_with(|| f.clone());
            }
        }
        v
    }

    fn kept(&self) -> Queued {
        let mut fields = self.fields.clone();
        // The small pictures are not written at every change: a restart shows the names.
        for file in fields.get_mut("attachments").and_then(Value::as_array_mut).into_iter().flatten() {
            if let Some(o) = file.as_object_mut() {
                o.remove("thumb");
            }
        }
        Queued {
            text: self.text.clone(),
            after: self.after,
            phone: self.phone.clone(),
            line: Some(InLine {
                uid: self.uid.clone(),
                msg: self.msg.clone(),
                fields,
                note: self.note.clone(),
                began: self.began,
                again: self.again,
                ..Default::default()
            }),
        }
    }
}

/// Why nothing of the queue begins by itself.
#[derive(Debug, Clone, PartialEq)]
pub enum Held {
    /// The person said so.
    Person,
    /// The person stopped the answer.
    Stopped,
    /// The answer failed.
    Failed,
    /// Code Arena ended before they were sent.
    Left,
    /// The first of them could not be sent, and why.
    Refused(String),
    /// Phones were switched off while words of a phone's waited here.
    PhonesOff,
}

impl Held {
    /// Its word in the protocol.
    pub fn name(&self) -> &'static str {
        match self {
            Held::Person => "person",
            Held::Stopped => "stopped",
            Held::Failed => "failed",
            Held::Left => "left",
            Held::Refused(why) if why == FROM_A_PHONE => "yolo",
            Held::Refused(_) | Held::PhonesOff => "refused",
        }
    }
}

/// The work the queue waits for when no turn runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waits {
    /// A goal is worked on: its end or its pause.
    Goal,
    /// A proposed plan waits for the person's yes, or their changes.
    Plan,
    /// The models are still being asked for.
    Models,
}

impl Waits {
    pub fn name(self) -> &'static str {
        match self {
            Waits::Goal => "goal",
            Waits::Plan => "plan",
            Waits::Models => "models",
        }
    }
}

/// The messages that wait for the work to be over.
#[derive(Debug, Default)]
pub struct Line {
    items: Vec<Item>,
    /// The one whose turn runs.
    running: Option<Item>,
    held: Option<Held>,
    /// The person asked for this one now: it begins though the queue is held.
    one: Option<u64>,
    /// The person continued the queue though the work is not over: the next one begins.
    anyway: bool,
}

impl Line {
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn held(&self) -> Option<&Held> {
        self.held.as_ref()
    }

    /// The one whose turn runs.
    pub fn running(&self) -> Option<&Item> {
        self.running.as_ref()
    }

    /// Adds a message at the end; why not, when it is not taken.
    pub fn add(&mut self, item: Item) -> Result<(), String> {
        if self.items.len() >= MOST {
            return Err(format!("{MOST} messages wait in the queue already: remove some, or let them run."));
        }
        if self.items.iter().map(Item::bytes).sum::<usize>() + item.bytes() > MOST_BYTES {
            return Err("The queue is full: what waits in it and this message are more than it keeps (2 MB).".into());
        }
        self.items.push(item);
        Ok(())
    }

    fn at(&self, id: u64) -> Option<usize> {
        self.items.iter().position(|i| i.id == id)
    }

    pub fn get(&self, id: u64) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }

    /// Changes a message's words: what went with it stays with it. They are the person's own at this computer then,
    /// also when a phone sent the message ([`Line::sent_by`] says otherwise). Why not, when it is not changed.
    pub fn edit(&mut self, id: u64, text: &str) -> Result<(), String> {
        let text = text.trim();
        let Some(at) = self.at(id) else { return Err("It does not wait any more.".into()) };
        if text.is_empty() {
            return Err("A message has words: remove it instead.".into());
        }
        let was = self.items.iter().map(Item::bytes).sum::<usize>();
        if was + 2 * text.len() > MOST_BYTES + self.items[at].bytes() {
            return Err("These words are more than the queue keeps (2 MB in all).".into());
        }
        let item = &mut self.items[at];
        item.text = text.to_string();
        item.phone = None;
        if item.msg.is_object() {
            item.msg["text"] = json!(text);
        }
        Ok(())
    }

    /// Whose the words of a message are now: a phone's, or (none) the person's at this computer.
    pub fn sent_by(&mut self, id: u64, phone: Option<&str>) {
        if let Some(at) = self.at(id) {
            self.items[at].phone = phone.map(str::to_string);
        }
    }

    /// Takes a message out. The queue is held no more once nothing waits in it.
    pub fn take(&mut self, id: u64) -> Option<Item> {
        let item = self.items.remove(self.at(id)?);
        self.emptied();
        Some(item)
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.emptied();
    }

    fn emptied(&mut self) {
        if self.one.is_some_and(|id| self.at(id).is_none()) {
            self.one = None;
        }
        if self.items.is_empty() {
            (self.held, self.anyway) = (None, false);
        }
    }

    /// Puts a message before another (none: last). By the other's name, not by a place, so that two who move at once
    /// each get what they saw. `false`: one of the two does not wait any more.
    pub fn put_before(&mut self, id: u64, before: Option<u64>) -> bool {
        let Some(from) = self.at(id) else { return false };
        if before == Some(id) {
            return true;
        }
        if before.is_some_and(|b| self.at(b).is_none()) {
            return false;
        }
        let item = self.items.remove(from);
        let to = before.and_then(|b| self.at(b)).unwrap_or(self.items.len());
        self.items.insert(to, item);
        true
    }

    /// The person holds it. `false`: nothing waits.
    pub fn hold(&mut self) -> bool {
        self.hold_for(Held::Person)
    }

    pub fn hold_for(&mut self, why: Held) -> bool {
        if self.items.is_empty() {
            return false;
        }
        (self.held, self.one, self.anyway) = (Some(why), None, false);
        true
    }

    /// The person continues it: the next one begins as soon as nothing runs, though a goal or a plan is open.
    pub fn go_on(&mut self) -> bool {
        self.held = None;
        self.anyway = !self.items.is_empty();
        self.anyway
    }

    /// This one now, or as soon as nothing runs: it goes first, and a queue that was held is so after it.
    pub fn now(&mut self, id: u64) -> bool {
        let first = self.items.first().map(|i| i.id);
        if !self.put_before(id, first) {
            return false;
        }
        self.one = Some(id);
        true
    }

    /// Whether the next one begins, now that nothing runs and nobody else has a turn to begin.
    pub fn ready(&self, waits: Option<Waits>) -> bool {
        if self.items.is_empty() {
            return false;
        }
        let asked = self.one.is_some() || self.anyway && self.held.is_none();
        match waits {
            // Before the session knows its models nothing can be sent.
            Some(Waits::Models) => false,
            Some(_) => asked,
            None => asked || self.held.is_none(),
        }
    }

    /// The one that begins next lost its files as Code Arena ended, and the person did not ask for it by itself: the
    /// queue is held for that, so that it is not run without them unseen. Whether it is held so now.
    pub fn lacks_files(&mut self) -> bool {
        let asked = self.one.and_then(|id| self.at(id));
        let lacks = asked.is_none() && self.items.first().is_some_and(|i| i.files_gone);
        if lacks {
            self.hold_for(Held::Refused(FILES_GONE.into()));
        }
        lacks
    }

    /// The one that begins next came from a phone, and nothing from one begins in yolo mode, nor anything from one that
    /// may not write here any more (`gone`, asked with its name). The queue is held for that, also when the person asked
    /// for that one by itself. Whether it is held so now.
    pub fn phone_held(&mut self, yolo: bool, gone: impl FnOnce(&str) -> bool) -> bool {
        let next = self.one.and_then(|id| self.at(id)).unwrap_or(0);
        let Some(phone) = self.items.get(next).and_then(|i| i.phone.as_deref()) else { return false };
        let why = if yolo {
            FROM_A_PHONE
        } else if gone(phone) {
            PHONE_GONE
        } else {
            return false;
        };
        self.hold_for(Held::Refused(why.into()));
        true
    }

    /// The next one, whose turn begins now: it is no longer among those that wait. `seq`: the session's last message.
    pub fn begin(&mut self, seq: i64) -> Option<Item> {
        if self.items.is_empty() {
            return None;
        }
        // The one the person asked for, wherever another face has put it since.
        let at = self.one.and_then(|id| self.at(id)).unwrap_or(0);
        let mut item = self.items.remove(at);
        item.began = Some(seq);
        (self.one, self.anyway) = (None, false);
        self.running = Some(item.clone());
        self.emptied();
        Some(item)
    }

    /// The turn of the one begun is over, however it went.
    pub fn ran(&mut self) {
        self.running = None;
    }

    /// The one begun was not sent after all: first in the queue again, which is held for that.
    pub fn back(&mut self, why: String) {
        let Some(mut item) = self.running.take() else { return };
        item.began = None;
        self.items.insert(0, item);
        self.hold_for(Held::Refused(why));
    }

    /// A turn ended, of the queue's or any other. One the person stopped, or that failed, holds the queue; one that is
    /// held already stays so for the reason it has. Either way the one asked for meanwhile ([`Line::now`]) is asked for
    /// no more: it would begin by itself against the Stop.
    pub fn ended(&mut self, stopped: bool, failed: bool) {
        if !(stopped || failed) {
            return;
        }
        (self.one, self.anyway) = (None, false);
        if self.held.is_none() {
            self.hold_for(if stopped { Held::Stopped } else { Held::Failed });
        }
    }

    /// What is kept with the session: the one whose turn runs first, as begun.
    pub fn kept(&self) -> Vec<Queued> {
        self.running.iter().chain(&self.items).map(Item::kept).collect()
    }

    /// What an earlier run left, before what waits here, held: each numbered by `number`.
    pub fn take_in(&mut self, left: Vec<Queued>, mut number: impl FnMut() -> u64) {
        if left.is_empty() {
            return;
        }
        let left = left.into_iter().map(|q| {
            let line = q.line.unwrap_or_default();
            let mut item = Item {
                id: number(),
                uid: line.uid,
                text: q.text,
                msg: line.msg,
                fields: line.fields,
                note: line.note,
                after: q.after,
                again: line.again,
                phone: q.phone,
                ..Default::default()
            };
            item.files_gone = item.has_files();
            item
        });
        let had = std::mem::take(&mut self.items);
        self.items = left.chain(had).collect();
        self.hold_for(Held::Left);
    }

    /// What waits taken out to be another session's (`/clear` in the queue: what follows it was meant for after it).
    pub fn give(&mut self) -> Vec<Item> {
        let items = std::mem::take(&mut self.items);
        self.running = None;
        self.emptied();
        items
    }

    pub fn put(&mut self, items: Vec<Item>) {
        self.items.extend(items);
    }

    /// Messages that wait from now on before all others.
    pub fn put_first(&mut self, items: Vec<Item>) {
        self.items.splice(0..0, items);
    }

    /// How the queue stands, in words for the person. `busy`: a turn runs.
    pub fn says(&self, waits: Option<Waits>, busy: bool) -> String {
        let one = self.items.len() == 1;
        let runs = if one { "It runs" } else { "They run one after the other" };
        match (&self.held, waits) {
            (Some(Held::Person), _) => "Held: nothing here starts until you continue.".into(),
            (Some(Held::Stopped), _) => "Held, as you stopped the answer: continue, or clear.".into(),
            (Some(Held::Failed), _) => "Held, as the last answer failed: continue, or clear.".into(),
            (Some(Held::Left), _) => "Held: Code Arena ended before these were sent. Continue, or clear.".into(),
            (Some(Held::Refused(why)), _) => format!("Held, as the first could not be sent: {why}"),
            (Some(Held::PhonesOff), _) => PHONES_OFF.into(),
            (None, Some(Waits::Goal)) => format!("{runs} when the goal is met or paused."),
            (None, Some(Waits::Plan)) if !busy => format!("{runs} once you have answered the plan."),
            (None, Some(Waits::Models)) => format!("{runs} once the models are listed."),
            (None, _) => format!("{runs} when this answer is over."),
        }
    }

    /// `/queued [WORDS]`, typed: what is said, and whether the queue is another now.
    pub fn typed(&mut self, rest: &str, says: &str) -> (String, bool) {
        const HOW: &str = "/queued send continues the queue, hold holds it, discard clears it; now N runs one next, drop N \
                           removes it, up N and down N move it, edit N WORDS changes it.";
        let rest = rest.trim();
        let (word, more) = rest.split_once(char::is_whitespace).map_or((rest, ""), |(a, b)| (a, b.trim()));
        if self.items.is_empty() {
            return ("No message waits in the queue.".into(), false);
        }
        let (n, words) = more.split_once(char::is_whitespace).map_or((more, ""), |(a, b)| (a, b.trim()));
        let at = n.trim_start_matches('#').parse::<usize>().ok().and_then(|n| n.checked_sub(1));
        let id = |i: usize| self.items.get(i).map(|i| i.id);
        let none = || (format!("Say which, from 1 to {}.", self.items.len()), false);
        match word {
            "" | "list" => (format!("{}\n{says}\n{HOW}", self.words()), false),
            "send" | "continue" => {
                self.go_on();
                ("The queue goes on.".into(), true)
            }
            "hold" => {
                self.hold();
                ("The queue is held.".into(), true)
            }
            "discard" | "clear" => {
                self.clear();
                ("Dropped.".into(), true)
            }
            "now" | "drop" | "up" | "down" | "edit" => {
                let Some((at, id)) = at.and_then(|at| Some((at, id(at)?))) else { return none() };
                match word {
                    "now" => {
                        self.now(id);
                        ("It runs next.".into(), true)
                    }
                    "drop" => {
                        self.take(id);
                        ("Dropped.".into(), true)
                    }
                    "edit" => match self.edit(id, words) {
                        Ok(()) => ("Changed.".into(), true),
                        Err(why) => (why, false),
                    },
                    _ => {
                        let before = if word == "up" { at.checked_sub(1) } else { Some(at + 2) };
                        let before = before.map_or(Some(id), |b| self.items.get(b).map(|i| i.id));
                        self.put_before(id, before);
                        (self.words(), true)
                    }
                }
            }
            _ => (HOW.into(), false),
        }
    }

    /// The messages, numbered by their place.
    pub fn words(&self) -> String {
        let line = |(i, q): (usize, &Item)| {
            let mut with = String::new();
            if q.again {
                with.push_str(" (its turn had begun when Code Arena ended: it may be done)");
            }
            if q.files_gone {
                with.push_str(" (its files are not at hand any more: send it again with them)");
            }
            if let Some(phone) = &q.phone {
                with.push_str(&format!(" (from the phone {phone})"));
            }
            format!("{}. {}{with}", i + 1, q.text)
        };
        self.items.iter().enumerate().map(line).collect::<Vec<_>>().join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(texts: &[&str]) -> Line {
        let mut l = Line::default();
        for (i, t) in texts.iter().enumerate() {
            l.add(Item::new(i as u64 + 1, t)).expect("taken");
        }
        l
    }

    #[test]
    fn a_phones_message_begins_nothing_in_yolo_also_when_asked_for_and_changed_here_it_is_the_persons() {
        let mut l = line(&["mine", "theirs"]);
        l.sent_by(2, Some("Pixel"));
        assert!(!l.phone_held(true, |_| true), "the person's own goes first");
        assert_eq!(l.items()[1].json()["phone"], "Pixel");
        assert!(l.now(2) && l.phone_held(true, |_| false), "asked for by itself");
        assert!(!l.ready(None) && l.says(None, false).contains("from a phone"), "{}", l.says(None, false));
        // Continued with nothing else changed, it is held again.
        assert!(l.go_on() && l.ready(None) && l.phone_held(true, |_| false) && !l.ready(None));
        assert_eq!(l.held().map(Held::name), Some("yolo"));
        // In a mode that asks, the words of a phone that is paired begin, those of one taken away do not.
        assert!(l.go_on() && !l.phone_held(false, |name| name != "Pixel"));
        assert!(l.phone_held(false, |name| name == "Pixel") && !l.ready(None));
        assert!(l.says(None, false).contains("taken away"), "{}", l.says(None, false));
        let kept = l.kept();
        assert_eq!((kept[0].phone.as_deref(), kept[1].phone.as_deref()), (Some("Pixel"), None));
        let mut next = Line::default();
        next.take_in(kept, || 9);
        assert_eq!(next.items()[0].phone.as_deref(), Some("Pixel"), "in the next run too");
        l.edit(2, "mine now").expect("changed");
        assert!(l.go_on() && !l.phone_held(true, |_| true) && l.ready(None));
    }

    fn texts(l: &Line) -> Vec<&str> {
        l.items().iter().map(|i| i.text.as_str()).collect()
    }

    #[test]
    fn they_run_in_their_order_one_turn_each() {
        let mut l = line(&["one", "two"]);
        assert!(l.ready(None));
        assert_eq!(l.begin(4).map(|i| (i.text, i.began)), Some(("one".into(), Some(4))));
        // While its turn runs it is kept as begun, and is none of those that wait.
        assert_eq!(texts(&l), ["two"]);
        let kept = l.kept();
        assert_eq!(kept.iter().map(|q| q.text.as_str()).collect::<Vec<_>>(), ["one", "two"]);
        assert_eq!(kept.iter().map(|q| q.line.as_ref().expect("line").began).collect::<Vec<_>>(), [Some(4), None]);
        l.ran();
        l.ended(false, false);
        assert_eq!(l.kept().len(), 1);
        assert_eq!(l.begin(6).map(|i| i.text).as_deref(), Some("two"));
        l.ran();
        assert!(!l.ready(None) && l.begin(8).is_none() && l.kept().is_empty());
    }

    #[test]
    fn a_stop_or_a_failure_holds_it_until_the_person_continues() {
        for (stopped, failed, name) in [(true, false, "stopped"), (false, true, "failed")] {
            let mut l = line(&["one", "two"]);
            l.ended(stopped, failed);
            assert!(!l.ready(None));
            assert_eq!(l.held().map(Held::name), Some(name));
            // What is sent besides runs, and leaves it held; one more in the queue starts nothing.
            l.ended(false, false);
            l.add(Item::new(9, "three")).expect("taken");
            assert!(!l.ready(None));
            assert!(l.go_on() && l.ready(None));
        }
        let mut l = line(&[]);
        l.ended(true, false);
        l.add(Item::new(1, "after")).expect("taken");
        assert!(l.ready(None), "nothing waited as the answer was stopped: nothing is held");
        assert!(l.hold() && !l.ready(None));
        assert!(l.take(1).is_some() && l.held().is_none(), "an empty queue is not held");
        assert!(!l.hold(), "nothing to hold");
    }

    #[test]
    fn it_waits_for_the_goal_and_the_plan_unless_the_person_continues() {
        for waits in [Waits::Goal, Waits::Plan] {
            let mut l = line(&["one", "two"]);
            assert!(!l.ready(Some(waits)));
            l.go_on();
            assert!(l.ready(Some(waits)));
            l.begin(0);
            l.ran();
            assert!(!l.ready(Some(waits)), "one, not all of them");
            assert!(l.ready(None));
        }
        let mut l = line(&["one"]);
        l.go_on();
        assert!(!l.ready(Some(Waits::Models)), "nothing can be sent yet");
    }

    #[test]
    fn one_run_now_leaves_a_held_queue_held() {
        let mut l = line(&["one", "two", "three"]);
        l.hold();
        assert!(l.now(3));
        assert_eq!(texts(&l), ["three", "one", "two"]);
        assert!(l.ready(None) && l.ready(Some(Waits::Plan)));
        assert_eq!(l.begin(0).map(|i| i.text).as_deref(), Some("three"));
        l.ran();
        assert!(!l.ready(None));
        assert!(!l.now(3), "it waits no more");
        // Asked for, then taken back: it starts no other.
        assert!(l.now(2) && l.take(2).is_some() && !l.ready(None));
    }

    #[test]
    fn one_asked_for_of_a_held_queue_does_not_begin_after_a_stop_or_a_failure() {
        for (stopped, failed) in [(true, false), (false, true)] {
            // Held by the person; one is asked for while another turn runs (a command, in the terminal), or just as
            // another message begins a turn. That turn is stopped, or fails.
            let mut l = line(&["one", "two", "three"]);
            l.hold();
            assert!(l.now(3) && l.ready(None));
            l.ended(stopped, failed);
            assert!(!l.ready(None) && !l.ready(Some(Waits::Plan)), "nothing begins by itself after it");
            assert_eq!(l.held(), Some(&Held::Person), "held for the reason it had");
            assert_eq!(texts(&l), ["three", "one", "two"], "and nothing is lost");
            // Asked for again, it begins.
            assert!(l.now(3) && l.ready(None));
            // A turn that ends well leaves it asked for.
            l.ended(false, false);
            assert!(l.ready(None));
        }
    }

    #[test]
    fn the_one_asked_for_now_begins_though_another_face_moved_one_before_it() {
        let mut l = line(&["one", "two", "three"]);
        l.hold();
        assert!(l.now(3));
        // Another face, a moment later: the first goes back to the top.
        assert!(l.put_before(1, Some(3)));
        assert_eq!(texts(&l), ["one", "three", "two"]);
        assert!(l.ready(None));
        assert_eq!(l.begin(0).map(|i| i.text).as_deref(), Some("three"), "not one the held queue was not asked for");
        l.ran();
        assert_eq!(texts(&l), ["one", "two"]);
        assert!(!l.ready(None), "held as before");
        // The one asked for was taken back meanwhile: nothing begins.
        assert!(l.now(2));
        assert!(l.take(2).is_some());
        assert!(!l.ready(None));
    }

    #[test]
    fn one_whose_files_were_lost_holds_the_queue_until_it_is_asked_for_or_removed() {
        let mut l = line(&["one"]);
        let with = Item { msg: json!({"type": "send", "attachments": ["f1"]}), ..Item::new(0, "look at this") };
        let left = vec![with.kept(), Item::new(0, "two").kept()];
        let mut n = 10;
        l.take_in(left, || {
            n += 1;
            n
        });
        assert_eq!(texts(&l), ["look at this", "two", "one"]);
        assert!(l.items()[0].files_gone && !l.items()[1].files_gone);
        // Continued: it does not run without its files unseen.
        l.go_on();
        assert!(l.ready(None) && l.lacks_files());
        assert_eq!(l.held(), Some(&Held::Refused(FILES_GONE.into())));
        assert!(!l.ready(None));
        l.go_on();
        assert!(l.lacks_files(), "continued again: held again");
        // Asked for by itself, it runs as it is, and the rest go on after it.
        assert!(l.now(11));
        assert!(l.ready(None) && !l.lacks_files());
        assert_eq!(l.begin(0).map(|i| i.text).as_deref(), Some("look at this"));
        l.ran();
        l.go_on();
        assert!(l.ready(None) && !l.lacks_files());
        // Removed instead: the queue goes on.
        let mut l = Line::default();
        l.take_in(vec![with.kept(), Item::new(0, "two").kept()], || {
            n += 1;
            n
        });
        let first = l.items()[0].id;
        l.go_on();
        assert!(l.lacks_files());
        l.take(first);
        l.go_on();
        assert!(l.ready(None) && !l.lacks_files());
    }

    #[test]
    fn two_who_change_it_at_once_each_get_what_they_saw() {
        let mut l = line(&["a", "b", "c"]);
        assert!(l.put_before(3, Some(1)));
        // The other had seen a, b, c: "b before a".
        assert!(l.put_before(2, Some(1)));
        assert_eq!(texts(&l), ["c", "b", "a"]);
        assert!(l.put_before(3, None));
        assert_eq!(texts(&l), ["b", "a", "c"]);
        assert!(l.put_before(1, Some(1)), "where it is");
        l.take(2);
        assert!(!l.put_before(3, Some(2)), "gone meanwhile: nothing is moved");
        assert!(l.edit(2, "x").is_err() && l.take(2).is_none());
        assert_eq!(texts(&l), ["a", "c"]);
    }

    #[test]
    fn a_message_changed_keeps_what_went_with_it() {
        let mut l = Line::default();
        let msg = json!({"type": "send", "text": "why", "quote": "a part", "attachments": [{"id": "f"}]});
        l.add(Item { msg, ..Item::new(1, "why") }).expect("taken");
        l.edit(1, " why so ").expect("changed");
        assert!(l.edit(1, "  ").is_err());
        let i = l.get(1).expect("there");
        assert_eq!((i.text.as_str(), &i.msg["text"], &i.msg["quote"]), ("why so", &json!("why so"), &json!("a part")));
        assert!(i.has_files());
    }

    #[test]
    fn it_takes_so_many_and_so_much() {
        let mut l = Line::default();
        for i in 0..MOST {
            l.add(Item::new(i as u64, "x")).expect("taken");
        }
        assert!(l.add(Item::new(999, "x")).expect_err("full").contains("100 messages"));
        let mut l = line(&["a"]);
        let long = "x".repeat(MOST_BYTES);
        assert!(l.add(Item::new(2, &long)).expect_err("full").contains("2 MB"));
        assert!(l.edit(1, &long).is_err());
        assert_eq!(texts(&l), ["a"]);
    }

    #[test]
    fn one_that_was_not_sent_goes_back_first_and_holds_the_rest() {
        let mut l = line(&["one", "two"]);
        l.begin(3);
        l.back("Pick the project first.".into());
        assert_eq!(texts(&l), ["one", "two"]);
        assert_eq!(l.items()[0].began, None);
        assert!(!l.ready(None));
        assert!(l.says(None, false).contains("Pick the project first."));
        let mut l = line(&["only"]);
        l.begin(3);
        l.back("No".into());
        assert_eq!((texts(&l), l.held().map(Held::name)), (vec!["only"], Some("refused")));
    }

    #[test]
    fn what_was_left_comes_first_and_is_held() {
        let mut was = line(&["one", "two"]);
        was.begin(3);
        let mut left = was.kept();
        for q in &mut left {
            let line = q.line.as_mut().expect("line");
            line.again = line.began.take().is_some();
        }
        left[1].line.as_mut().expect("line").msg = json!({"attachments": [{"id": "f"}]});
        let mut l = line(&["new"]);
        let mut n = 10;
        l.take_in(left, || {
            n += 1;
            n
        });
        assert_eq!(texts(&l), ["one", "two", "new"]);
        assert_eq!(l.held(), Some(&Held::Left));
        let v: Vec<Value> = l.items().iter().map(Item::json).collect();
        assert_eq!((&v[0]["again"], &v[1]["files_gone"], v[2].get("again")), (&json!(true), &json!(true), None));
        assert!(l.words().contains("it may be done"));
    }

    #[test]
    fn it_is_changed_by_what_is_typed() {
        let mut l = line(&["one", "two", "three"]);
        assert!(l.typed("", "Runs.").0.starts_with("1. one\n2. two\n3. three\nRuns.\n"));
        l.typed("up 3", "");
        assert_eq!(texts(&l), ["one", "three", "two"]);
        l.typed("up 1", "");
        assert_eq!(texts(&l), ["one", "three", "two"]);
        l.typed("down 1", "");
        l.typed("down 1", "");
        assert_eq!(texts(&l), ["one", "three", "two"], "down and down again are two different messages");
        l.typed("down 3", "");
        assert_eq!(texts(&l), ["one", "three", "two"]);
        l.typed("edit 2 four", "");
        l.typed("drop 1", "");
        assert_eq!(texts(&l), ["four", "two"]);
        assert!(l.typed("drop 7", "").0.contains("1 to 2"));
        l.typed("hold", "");
        assert!(!l.ready(None));
        l.typed("now 2", "");
        assert_eq!(texts(&l), ["two", "four"]);
        l.typed("send", "");
        assert!(l.ready(None));
        l.typed("discard", "");
        assert!(l.is_empty());
        assert_eq!(l.typed("send", "").0, "No message waits in the queue.");
    }
}
