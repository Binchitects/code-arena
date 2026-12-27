//! Which session's driver a phone follows, and what goes between the two.
//!
//! - A driver is lent: by a program that has the session open (a window, a page, an editor), over the line on 127.0.0.1;
//!   or it is one of this process' own, a child (`ide --stdio --client phone`), for a session nobody has open. Both say
//!   and hear the same (docs/phone-protocol.md, "On the computer"), so one [`Lender`] stands for either.
//! - At most [`MOST`] are the process' own, those counted that were let go and have not ended yet: what would be one
//!   too many waits for such a one's end. One is let go, by the end of its input, once nobody follows it and nothing
//!   of it works; never while a turn runs.
//! - A question is kept for each line it was told on, by its string: a yes is taken for that string, on that
//!   line, with that line's own number, and for nothing else.
//!
//! Nothing here waits or reads a file: [`Follow`] is told what happened and says what to do ([`Do`]), in its order. The
//! desk (`serve.rs`) does it.

use std::collections::{HashMap, HashSet, VecDeque};
use std::process::Command;
use std::time::{Duration, Instant};

use ca_phone::wire::limits::BEGINS;
use ca_phone::wire::names::{self, About, Message, Right, Way};
use ca_phone::wire::{keys, shape, texts};
use serde_json::{Value, json};

use super::list::YOLO;
use super::passes::Refused;
use super::phones;
use crate::ide_phone::question;

/// The most drivers of its own the process has at once.
pub const MOST: usize = 3;
/// How long one of its own stays with nobody following and nothing at work: a phone whose line broke comes back to it.
const RESTS: Duration = Duration::from_secs(15);
/// How long words given to a driver count as its work while it has not said what became of them.
const TAKES_WITHIN: Duration = Duration::from_secs(60);
/// How long something that names no key may take to be seen as work.
const STIRS: Duration = Duration::from_secs(10);
/// How long a program that asked for a session has to lend it, before the phones that followed it are let go.
const JOINS_WITHIN: Duration = Duration::from_secs(30);
/// The bytes of the questions kept for one line, the oldest forgotten first, and the new sessions remembered by their
/// keys.
const QUESTIONS: usize = 8 * 1024 * 1024;
const NEWS: usize = 200;

/// The desk itself, where a lender is told who follows: no phone's line has this number.
const NOBODY: u64 = 0;

pub const GONE: &str = "This session is not there any more.";
const OVERTAKEN: &str = "Another session was opened before this one was there.";
const CLOSED: &str = "It was closed on the computer.";
const STOPPED: &str = "Its work stopped on the computer: open it again to go on.";
const NOT_OPENED: &str = "The session could not be opened on the computer.";
const FULL: &str = "Three sessions of your phones are at work already: wait for one, or stop it.";
const BUSY: &str = "Your phone works in this chat: wait, or stop it there.";

/// A phone's line, as far as what is said on it is signed or named.
#[derive(Clone, Default)]
pub struct Who {
    /// The phone's id, and the name it was paired under.
    pub id: String,
    pub name: String,
    /// Its key "yes" (SPKI in DER), the line's own number and the SHA-256 of the computer's public key.
    pub yes: Vec<u8>,
    pub nonce: [u8; 32],
    pub computer: [u8; 32],
}

/// What is to be done, in its order.
pub enum Do {
    /// Told on this line, whatever else waits for it.
    To(u64, Value),
    /// Of the session this line follows: it may be left out where the line is slow (`behind`).
    Of(u64, Value),
    /// Nobody has this session open: looked at, and begun if it may be ([`Follow::stands`]).
    Open(String),
    /// A line's `phone_new` that waited for room: begun now ([`Follow::new_one`]).
    New(u64, Value),
}

/// Whether one more driver of the process' own can be begun.
enum Room {
    Is,
    /// Once one that was let go has ended.
    Soon,
    No,
}

/// How a session that no lender has stands.
pub enum Stand {
    /// There is none.
    Gone,
    /// It can be read alone, and why.
    Read(String),
    /// A driver may be begun, with this.
    Free(Box<Command>),
}

/// Puts a message on its way to a lender; false when it takes none. Dropped, the lender is let go.
pub type Tells = Box<dyn Fn(&Value) -> bool + Send>;

/// What a lender says it has open (`lend_session`).
#[derive(Clone, Debug, Default, PartialEq)]
struct Has {
    session: String,
    mode: Option<String>,
    works: bool,
    ask: Option<String>,
    now: Option<String>,
}

/// What a row of the list says of a session that is lent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lent {
    pub ask: Option<String>,
    pub now: Option<String>,
}

struct Lender {
    tells: Tells,
    has: Option<Has>,
    own: Option<Own>,
    /// Told that somebody follows its session.
    followed: bool,
}

/// What is known of a driver of the process' own.
struct Own {
    began: Instant,
    /// The session it was begun for; none: a new one's.
    of: Option<String>,
    /// The first words of a new one.
    new: Option<New>,
    /// What it was given and has not said the end of, by key, and until when that counts.
    open: HashMap<String, Instant>,
    stirred: Option<Instant>,
    /// Since when it has nothing to do.
    rests: Option<Instant>,
}

struct New {
    name: (String, String),
    from: Value,
    words: Value,
}

#[derive(Default)]
struct Line {
    who: Who,
    follows: Option<Follows>,
    /// A session it asked for that can be read alone, and why.
    reads: Option<(String, String)>,
    /// The questions it was told, by session and id, the oldest first.
    asked: VecDeque<Asked>,
}

struct Follows {
    session: String,
    /// The number of the `phone_follow` that is not answered yet.
    n: Option<Value>,
    answered: bool,
    /// The lender.
    on: Option<u64>,
    /// It had the `state` that its lender told this line itself. What is said to everybody before that is the middle of
    /// something, and is in that `state` or comes after it for this line alone: it is left out.
    begun: bool,
}

/// A question as it was told on a line.
pub struct Asked {
    session: String,
    id: String,
    body: String,
    cut: bool,
}

/// An answer to a question that a line was told, looked at and found good.
pub struct Answer {
    pub yes: bool,
    pub of: [u8; 32],
    /// The phone's name.
    pub by: String,
}

/// What became of a phone's words for a new session.
enum Newly {
    /// Asked for on these lines, each with its number.
    Begins(Vec<(u64, Value)>),
    Is(String),
}

#[derive(Default)]
pub struct Follow {
    lines: HashMap<u64, Line>,
    lenders: HashMap<u64, Lender>,
    /// Those of its own whose input has ended, and what they had open: until they are gone nobody else opens that.
    ending: HashMap<u64, Option<String>>,
    /// The programs that wait for one of those to be gone.
    wanted: Vec<(u64, String)>,
    /// The sessions a program asked for and is about to lend.
    joins: HashMap<String, Instant>,
    news: HashMap<(String, String), Newly>,
    told: VecDeque<(String, String)>,
    /// What waits for a driver that was let go to end, as there are no more than [`MOST`] at once: the sessions asked
    /// for, and the new ones with their name, line and message.
    held: Vec<String>,
    held_new: Vec<((String, String), u64, Value)>,
    does: Vec<Do>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether a message writes in a session: what one in `yolo` takes from no phone.
fn writes(m: &Value) -> bool {
    match m["type"].as_str().unwrap_or("") {
        "question_answer" => m["skipped"] != true,
        w => ["phone_send", "agent_task_new", "queue_edit", "queue_move", "queue_now", "queue_continue"].contains(&w),
    }
}

fn no(why: &'static str, text: &str) -> Refused {
    Refused { why, text: text.into() }
}

fn not_followed() -> Refused {
    no("not_followed", "This session is not followed: open it first.")
}

impl Own {
    fn new(of: Option<String>, new: Option<New>) -> Own {
        Own { began: Instant::now(), of, new, open: HashMap::new(), stirred: None, rests: None }
    }

    /// What a phone gave it is its work until it says what became of it.
    fn given(&mut self, m: &Value, now: Instant) {
        let kind = m["type"].as_str().unwrap_or("");
        if let Some(key) = m["key"].as_str() {
            // The first words of a new one are answered within the time it had to begin.
            let until = now + TAKES_WITHIN;
            let until = if self.new.is_some() { until.min(self.began + BEGINS) } else { until };
            self.open.insert(key.into(), until);
        } else if ["queue_now", "queue_continue", "phone_answer", "question_answer"].contains(&kind) {
            self.stirred = Some(now + STIRS);
        }
    }
}

impl Lender {
    fn busy(&self, now: Instant) -> bool {
        let works = self.has.as_ref().is_some_and(|h| h.works);
        works
            || self.own.as_ref().is_some_and(|o| {
                o.new.is_some()
                    || o.open.values().any(|until| *until > now)
                    || o.stirred.is_some_and(|until| until > now)
            })
    }
}

impl Follow {
    /// What is to be done since this was last asked.
    pub fn does(&mut self) -> Vec<Do> {
        std::mem::take(&mut self.does)
    }

    pub fn comes(&mut self, line: u64, who: Who) {
        self.lines.insert(line, Line { who, ..Line::default() });
    }

    /// Its line ended: what was asked on it is forgotten, and it follows nothing.
    pub fn goes(&mut self, line: u64) {
        self.leaves(line);
        self.lines.remove(&line);
        for news in self.news.values_mut() {
            if let Newly::Begins(lines) = news {
                lines.retain(|(l, _)| *l != line);
            }
        }
    }

    /// The session a line follows.
    pub fn followed(&self, line: u64) -> Option<&str> {
        Some(self.lines.get(&line)?.follows.as_ref()?.session.as_str())
    }

    /// The session a line has open: followed, or read alone.
    pub fn asked_for(&self, line: u64) -> Option<&str> {
        let l = self.lines.get(&line)?;
        l.follows.as_ref().map(|f| f.session.as_str()).or(l.reads.as_ref().map(|r| r.0.as_str()))
    }

    /// The sessions lent, for their rows.
    pub fn lent(&self) -> HashMap<String, Lent> {
        let all = self.lenders.values().filter_map(|l| l.has.as_ref());
        all.map(|h| (h.session.clone(), Lent { ask: h.ask.clone(), now: h.now.clone() })).collect()
    }

    /// Whether some driver of the process' own must not be cut off.
    pub fn works(&self) -> bool {
        let now = Instant::now();
        self.lenders.values().any(|l| l.own.is_some() && l.busy(now))
    }

    /// Whether time alone may change something here.
    pub fn waits(&self) -> bool {
        !self.joins.is_empty() || self.lenders.values().any(|l| l.own.is_some())
    }

    /// Whether one more of its own can be begun, one that has nothing to do let go for it. One that was let go is a
    /// process until it has ended, and counts.
    fn room(&mut self) -> Room {
        let own = self.lenders.values().filter(|l| l.own.is_some()).count();
        if own + self.ending.len() < MOST {
            return Room::Is;
        }
        if !self.ending.is_empty() {
            return Room::Soon;
        }
        let now = Instant::now();
        let idle = self
            .lenders
            .iter()
            .filter(|(n, l)| l.own.is_some() && l.has.is_some() && !l.busy(now) && !self.read_by(**n));
        let longest = idle.min_by_key(|(_, l)| l.own.as_ref().and_then(|o| o.rests).unwrap_or(now)).map(|(n, _)| *n);
        match longest {
            Some(n) => {
                self.lets_go(n);
                Room::Soon
            }
            None => Room::No,
        }
    }

    /// What waited for room is tried again.
    fn again(&mut self) {
        for session in std::mem::take(&mut self.held) {
            let waits = |l: &Line| l.follows.as_ref().is_some_and(|f| f.session == session && f.on.is_none());
            if self.lines.values().any(waits) && !self.moves(&session) {
                self.does.push(Do::Open(session));
            }
        }
        for (name, line, m) in std::mem::take(&mut self.held_new) {
            if self.lines.contains_key(&line) {
                self.does.push(Do::New(line, m));
            } else {
                // Its line ended meanwhile: whoever else said these words is told, and may say them again.
                self.newly(name, Err(NOT_OPENED.into()));
            }
        }
    }

    fn read_by(&self, lender: u64) -> bool {
        self.lines.values().any(|l| l.follows.as_ref().is_some_and(|f| f.on == Some(lender)))
    }

    /// The lender of a session: a program that has it open before a driver of the process' own.
    fn lender_of(&self, session: &str) -> Option<u64> {
        let has = |l: &&Lender| l.has.as_ref().is_some_and(|h| h.session == session);
        let all = self.lenders.iter().filter(|(_, l)| has(l));
        all.min_by_key(|(n, l)| (l.own.is_some(), std::cmp::Reverse(**n))).map(|(n, _)| *n)
    }

    /// Whether a driver of its own for this session is on its way in or out.
    fn moves(&self, session: &str) -> bool {
        self.ending.values().any(|s| s.as_deref() == Some(session))
            || self.joins.contains_key(session)
            || self.held.iter().any(|s| s == session)
            || self
                .lenders
                .values()
                .any(|l| l.has.is_none() && l.own.as_ref().is_some_and(|o| o.of.as_deref() == Some(session)))
    }

    // A phone follows.

    /// `phone_follow`: its session's messages from now on, and no other's.
    pub fn follows(&mut self, line: u64, m: &Value) {
        if let Some(m) = self.overtaken(line) {
            self.does.push(Do::To(line, m));
        }
        self.leaves(line);
        let session = m["session"].as_str().unwrap_or("").to_string();
        let Some(l) = self.lines.get_mut(&line) else { return };
        l.reads = None;
        l.follows = Some(Follows {
            session: session.clone(),
            n: Some(m["n"].clone()),
            answered: false,
            on: None,
            begun: false,
        });
        match self.lender_of(&session) {
            Some(lender) => self.joins_line(line, lender),
            None if self.moves(&session) => {}
            None => self.does.push(Do::Open(session)),
        }
    }

    /// A `phone_follow` or `phone_leave` came before this line's last `phone_follow` was answered: that one is answered
    /// now by its number, before the newer one. One without a number could not be told from the answer that counts.
    pub fn overtaken(&mut self, line: u64) -> Option<Value> {
        let f = self.lines.get_mut(&line)?.follows.as_mut()?;
        let n = f.n.take().filter(|n| !f.answered && !n.is_null())?;
        Some(json!({"type": "phone_follow", "n": n, "session": f.session, "write": false, "error": OVERTAKEN}))
    }

    /// `phone_leave`, another session, or the line's end.
    pub fn leaves(&mut self, line: u64) {
        let Some(l) = self.lines.get_mut(&line) else { return };
        l.reads = None;
        let Some(on) = l.follows.take().and_then(|f| f.on) else { return };
        self.left(on);
    }

    /// One line less follows a lender's session: it is told when that was the last.
    fn left(&mut self, lender: u64) {
        if self.read_by(lender) {
            return;
        }
        if let Some(l) = self.lenders.get_mut(&lender)
            // The desk hears what becomes of a new one's first words.
            && l.own.as_ref().is_none_or(|o| o.new.is_none())
            && std::mem::take(&mut l.followed)
            && let Some(h) = &l.has
        {
            (l.tells)(&json!({"type": "lend_leave", "session": h.session}));
        }
    }

    /// A line is given to a lender that has its session.
    fn joins_line(&mut self, line: u64, lender: u64) {
        let (Some(l), Some(on)) = (self.lines.get_mut(&line), self.lenders.get_mut(&lender)) else { return };
        let (Some(f), Some(has)) = (&mut l.follows, &on.has) else { return };
        (f.on, f.begun) = (Some(lender), false);
        on.followed = true;
        if let Some(own) = &mut on.own {
            own.rests = None;
        }
        if !std::mem::replace(&mut f.answered, true) {
            let why = not_written(has);
            let n = f.n.take().unwrap_or_default();
            let m = json!({"type": "phone_follow", "n": n, "session": f.session, "write": why.is_none(), "why": why});
            self.does.push(Do::To(line, m));
        }
        let m = json!({"type": "lend_follow", "session": f.session, "to": line});
        if !(on.tells)(&m) {
            self.gone(lender);
        }
    }

    /// How a session that nobody lends stands, for those who asked to follow it.
    pub fn stands(&mut self, session: &str, stand: Stand, start: impl FnOnce(u64, Command) -> std::io::Result<Tells>) {
        let (why, error) = match stand {
            Stand::Gone => (None, Some(GONE.to_string())),
            Stand::Read(why) => (Some(why), None),
            Stand::Free(c) => match self.room() {
                Room::No => (Some(FULL.to_string()), None),
                Room::Soon => return self.held.push(session.into()),
                Room::Is => match self.begins(*c, Some(session.into()), None, start) {
                    Ok(()) => return,
                    Err(e) => (None, Some(e)),
                },
            },
        };
        self.not_followed(session, why, error);
    }

    /// Those who asked for a session are told that it is not followed.
    fn not_followed(&mut self, session: &str, why: Option<String>, error: Option<String>) {
        for (number, l) in &mut self.lines {
            let Some(f) = l.follows.take_if(|f| f.session == session && f.on.is_none()) else { continue };
            let m = if f.answered {
                let why = why.as_ref().or(error.as_ref());
                json!({"type": "phone_leave", "session": session, "why": why})
            } else {
                json!({"type": "phone_follow", "n": f.n, "session": session, "write": false, "why": why, "error": error})
            };
            if let Some(why) = &why {
                l.reads = Some((session.into(), why.clone()));
            }
            self.does.push(Do::To(*number, m));
        }
    }

    fn begins(
        &mut self,
        c: Command,
        of: Option<String>,
        new: Option<New>,
        start: impl FnOnce(u64, Command) -> std::io::Result<Tells>,
    ) -> Result<(), String> {
        let number = super::serve::number();
        match start(number, c) {
            Ok(tells) => {
                let own = Some(Own::new(of, new));
                self.lenders.insert(number, Lender { tells, has: None, own, followed: false });
                Ok(())
            }
            Err(e) => {
                crate::log::line(&format!("a phone's session could not be started: {e}"));
                Err(NOT_OPENED.into())
            }
        }
    }

    // What a phone says to the session's driver.

    /// A message for the driver of a session, by a line whose phone may do `right`.
    pub fn said(&mut self, line: u64, right: Right, m: &Value) -> Result<(), Refused> {
        let l = self.lines.get(&line).ok_or_else(not_followed)?;
        let session = m["session"].as_str().unwrap_or("");
        let Some(f) = l.follows.as_ref().filter(|f| f.session == session) else {
            // A task has a row of its own in the list: what it did is read there, its session not followed.
            if m["type"] == "agent_task"
                && let Some(lender) = self.lender_of(session)
            {
                return self.passes_on(lender, line, right, m);
            }
            return Err(match &l.reads {
                Some((s, why)) if s == session => no("read_only", why),
                _ => not_followed(),
            });
        };
        let Some(lender) = f.on else {
            return Err(no("failed", "The session is being opened on the computer: say it again in a moment."));
        };
        let has = self.lenders.get(&lender).and_then(|l| l.has.as_ref());
        if writes(m)
            && let Some(why) = has.map_or(Some(CLOSED), not_written)
        {
            return Err(no("read_only", why));
        }
        self.passes_on(lender, line, right, m)
    }

    /// `phone_question`: the lender of a session answers it, followed or not.
    pub fn question(&mut self, line: u64, right: Right, m: &Value) -> Result<(), Refused> {
        let lender = self.lender_of(m["session"].as_str().unwrap_or(""));
        let lender = lender.ok_or_else(|| no("gone", "That question is not asked any more."))?;
        self.passes_on(lender, line, right, m)
    }

    fn passes_on(&mut self, lender: u64, line: u64, right: Right, m: &Value) -> Result<(), Refused> {
        let from = self.from(line, right);
        let Some(l) = self.lenders.get_mut(&lender) else { return Err(no("gone", CLOSED)) };
        let mut inner = m.clone();
        let session = inner.as_object_mut().and_then(|o| o.remove("session")).unwrap_or_default();
        if let Some(own) = &mut l.own {
            own.given(m, Instant::now());
        }
        if !(l.tells)(&json!({"type": "lend", "session": session, "m": inner, "from": from})) {
            self.gone(lender);
            return Err(no("gone", CLOSED));
        }
        Ok(())
    }

    fn from(&self, line: u64, right: Right) -> Value {
        let name = self.lines.get(&line).map_or("", |l| l.who.name.as_str());
        json!({"line": line, "name": name, "rights": phones::named(right)})
    }

    /// `phone_ask` was told on a line, `body` its string as it went.
    pub fn asked(&mut self, line: u64, m: &Value) {
        let Some(l) = self.lines.get_mut(&line) else { return };
        let text = |k: &str| m[k].as_str().unwrap_or("").to_string();
        let (session, id) = (text("session"), text("id"));
        l.asked.retain(|a| a.session != session || a.id != id);
        l.asked.push_back(Asked { session, id, body: text("body"), cut: m["cut"] == true });
        let mut bytes: usize = l.asked.iter().map(|a| a.body.len()).sum();
        while bytes > QUESTIONS
            && let Some(old) = l.asked.pop_front()
        {
            bytes -= old.body.len();
        }
    }

    /// `phone_answer`, held against what this line was asked: a yes by its signature.
    pub fn answers(&self, line: u64, m: &Value) -> Result<Answer, Refused> {
        let text = |k: &str| m[k].as_str().unwrap_or("");
        let (session, id) = (text("session"), text("id"));
        let l = self.lines.get(&line).ok_or_else(not_followed)?;
        let Some(a) = l.asked.iter().find(|a| a.session == session && a.id == id) else {
            let follows = l.follows.as_ref().is_some_and(|f| f.session == session);
            let gone = follows || id.starts_with("run:");
            return Err(if gone { no("gone", "That question is not asked any more.") } else { not_followed() });
        };
        let yes = text("answer") == "yes";
        if yes && serde_json::from_str::<Value>(&a.body).is_ok_and(|b| b["computer_only"] == true) {
            return Err(question::at_the_computer());
        }
        if yes && a.cut {
            return Err(no("too_long", "This question is too long to be shown whole: allow it on the computer."));
        }
        if yes {
            use base64::Engine as _;
            let sign = base64::engine::general_purpose::STANDARD.decode(text("sign")).unwrap_or_default();
            let signed = texts::yes(&l.who.computer, &l.who.nonce, session, id, &a.body);
            if keys::check(&l.who.yes, &signed, &sign).is_err() {
                return Err(no("wrong", "The yes was not signed by this phone for this question."));
            }
        }
        Ok(Answer { yes, of: texts::of_body(&a.body), by: l.who.name.clone() })
    }

    /// An answer found good goes to the session's driver, which looks at the question that is open now.
    pub fn answered(&mut self, line: u64, right: Right, m: &Value, a: &Answer) -> Result<(), Refused> {
        let lender = self.lender_of(m["session"].as_str().unwrap_or(""));
        let lender = lender.ok_or_else(|| no("gone", "That question is not asked any more."))?;
        let told = json!({"type": "phone_answer", "n": m["n"], "session": m["session"], "id": m["id"],
            "yes": a.yes, "of": hex(&a.of), "by": a.by});
        self.passes_on(lender, line, right, &told)
    }

    /// A question is settled: said to those who follow its session and to those who were asked it.
    /// Its number is that of the line which answered (`to`) alone.
    pub fn settled(&mut self, session: &str, m: &Value, to: Option<u64>) {
        let id = m["id"].as_str().unwrap_or("");
        for (number, l) in &mut self.lines {
            let mut m = m.clone();
            if to != Some(*number) {
                m.as_object_mut().map(|o| o.remove("n"));
            }
            let before = l.asked.len();
            l.asked.retain(|a| a.session != session || a.id != id);
            let follows = l.follows.as_ref().is_some_and(|f| f.session == session && f.begun);
            if l.asked.len() < before || to == Some(*number) {
                self.does.push(Do::To(*number, m));
            } else if follows {
                self.does.push(Do::Of(*number, m));
            }
        }
    }

    // What lenders say.

    /// A program lends its sessions.
    pub fn lends(&mut self, lender: u64, tells: Tells) {
        self.lenders.insert(lender, Lender { tells, has: None, own: None, followed: false });
    }

    pub fn heard(&mut self, lender: u64, m: &Value) {
        if m["type"] == "remote_refused" {
            let why = m["error"].as_str().unwrap_or(NOT_OPENED).to_string();
            return match self.lenders.get(&lender) {
                Some(l) if l.own.is_some() && l.has.is_some() => self.taken(lender),
                _ => self.fails(lender, &why),
            };
        }
        let Ok((what, m)) = shape::read(Way::LenderToComputer, m) else { return };
        match what.name {
            "lend_session" => self.has(lender, &m),
            "lend" => self.lent_said(lender, &m),
            "lend_want" => self.wants(lender, m["session"].as_str().unwrap_or("")),
            _ => {}
        }
    }

    fn has(&mut self, lender: u64, m: &Value) {
        let text = |k: &str| m[k].as_str().map(str::to_string);
        let has = text("session").map(|session| Has {
            session,
            mode: text("mode"),
            works: matches!(m["state"].as_str(), Some("working" | "waiting")),
            ask: text("ask"),
            now: text("now"),
        });
        let Some(l) = self.lenders.get_mut(&lender) else { return };
        // One of its own that comes with another session than the one it was begun for is of no use to who waits for
        // that one, and would wait with them for ever.
        if let Some(h) = has.as_ref().filter(|_| l.has.is_none())
            && l.own.as_ref().is_some_and(|own| own.new.is_none() && own.of.as_ref().is_some_and(|of| *of != h.session))
        {
            crate::log::line("a phone's session was not the one its driver opened: the driver is let go");
            return self.fails(lender, NOT_OPENED);
        }
        let was = std::mem::replace(&mut l.has, has.clone()).map(|h| h.session);
        let is = has.map(|h| h.session);
        if was == is {
            return;
        }
        l.followed = false;
        if let Some(was) = was {
            self.lost(lender, &was, CLOSED);
        }
        let Some(is) = is else { return };
        self.joins.remove(&is);
        self.words_begin(lender, &is);
        // Whoever follows it goes with the program that has it open, and the process' own driver of it is not needed.
        let best = self.lender_of(&is);
        if best != Some(lender) {
            return;
        }
        let others: Vec<u64> = self.lenders.iter().filter(|(n, _)| **n != lender).map(|(n, _)| *n).collect();
        let follows = |l: &Line| l.follows.as_ref().is_some_and(|f| f.session == is && f.on != Some(lender));
        let lines: Vec<u64> = self.lines.iter().filter(|(_, l)| follows(l)).map(|(n, _)| *n).collect();
        for line in lines {
            self.joins_line(line, lender);
        }
        for other in others {
            self.left(other);
        }
    }

    /// The first words of a new session go to its driver, which is followed for them by the desk itself.
    fn words_begin(&mut self, lender: u64, session: &str) {
        let Some(l) = self.lenders.get_mut(&lender) else { return };
        let Some(new) = l.own.as_mut().and_then(|o| {
            let new = o.new.as_ref().map(|n| (n.from.clone(), n.words.clone()));
            o.of = Some(session.into());
            new
        }) else {
            return;
        };
        l.followed = true;
        // Its work from here on, as any words a phone gives it: the turn they begin is said a moment after they are taken.
        if let Some(own) = &mut l.own {
            own.given(&new.1, Instant::now());
        }
        let taken = (l.tells)(&json!({"type": "lend_follow", "session": session, "to": NOBODY}))
            && (l.tells)(&json!({"type": "lend", "session": session, "m": new.1, "from": new.0}));
        if !taken {
            self.gone(lender);
        }
    }

    /// A lender's message for the phones that follow its session, or for one line.
    fn lent_said(&mut self, lender: u64, m: &Value) {
        let Some(l) = self.lenders.get_mut(&lender) else { return };
        let session = m["session"].as_str().unwrap_or("").to_string();
        // It speaks for what it has open and for nothing else.
        if l.has.as_ref().is_none_or(|h| h.session != session) {
            return;
        }
        let mut inner = m["m"].clone();
        let Some(what) = inner["type"].as_str().and_then(|t| names::find(Way::ComputerToPhone, t)) else { return };
        if what.about != About::Driver && what.name != "phone_refused" {
            return;
        }
        inner["session"] = json!(session);
        self.takes(lender, what, &inner);
        if what.name == "answered" {
            return self.settled(&session, &inner, m["to"].as_u64());
        }
        let Some(to) = m["to"].as_u64() else {
            // A number is one line's own.
            inner.as_object_mut().map(|o| o.remove("n"));
            let on = |l: &Line| l.follows.as_ref().is_some_and(|f| f.on == Some(lender) && f.begun);
            let lines: Vec<u64> = self.lines.iter().filter(|(_, l)| on(l)).map(|(n, _)| *n).collect();
            return self.does.extend(lines.into_iter().map(|n| Do::Of(n, inner.clone())));
        };
        let Some(line) = self.lines.get_mut(&to) else { return };
        let follows = line.follows.as_mut().filter(|f| f.on == Some(lender)).map(|f| f.begun |= what.name == "state");
        let follows = follows.is_some();
        if !inner["n"].is_null() || what.name == "phone_refused" || what.name == "phone_ask" && !follows {
            self.does.push(Do::To(to, inner));
        } else if follows {
            self.does.push(Do::Of(to, inner));
        }
    }

    /// What a driver of the process' own says of the words it was given.
    fn takes(&mut self, lender: u64, what: &Message, m: &Value) {
        let Some(l) = self.lenders.get_mut(&lender) else { return };
        let Some(own) = &mut l.own else { return };
        let Some(key) = m["key"].as_str() else { return };
        let error = match what.name {
            "refused" => m["reason"].as_str().or(Some(NOT_OPENED)),
            "phone_refused" => m["text"].as_str().or(Some(NOT_OPENED)),
            _ => m["error"].as_str(),
        };
        if own.open.remove(key).is_some() && error.is_none() {
            // The turn they begin is said a moment later. Words that were not taken begin none.
            own.stirred = Some(Instant::now() + STIRS);
        }
        let Some(new) = own.new.take_if(|n| n.name.1 == key) else { return };
        let session = m["session"].as_str().unwrap_or("").to_string();
        let end = error.map_or(Ok(session), |e| Err(e.to_string()));
        self.newly(new.name, end);
        self.left(lender);
    }

    /// `lend_want`: a program is about to open a session that a driver of the process' own may have.
    fn wants(&mut self, lender: u64, session: &str) {
        let now = Instant::now();
        let has = |l: &Lender| {
            l.own.as_ref().is_some_and(|o| o.of.as_deref() == Some(session))
                || l.own.is_some() && l.has.as_ref().is_some_and(|h| h.session == session)
        };
        let own = self.lenders.iter().find(|(_, l)| has(l)).map(|(n, l)| (*n, l.has.is_none() || l.busy(now)));
        let ends = self.ending.values().any(|s| s.as_deref() == Some(session));
        let free = match own {
            Some((_, true)) => false,
            Some((n, false)) => {
                self.lets_go(n);
                return self.wanted.push((lender, session.into()));
            }
            None if ends => return self.wanted.push((lender, session.into())),
            None => true,
        };
        self.answers_want(lender, session, free);
    }

    fn answers_want(&mut self, lender: u64, session: &str, free: bool) {
        let Some(l) = self.lenders.get(&lender) else { return };
        let mut m = json!({"type": "lend_have", "session": session, "free": free});
        if !free {
            m["text"] = json!(BUSY);
        }
        (l.tells)(&m);
        if free && self.lines.values().any(|l| l.follows.as_ref().is_some_and(|f| f.session == session)) {
            self.joins.insert(session.into(), Instant::now() + JOINS_WITHIN);
        }
    }

    // Their end.

    /// A driver of its own is let go: its input ends, and so does it.
    fn lets_go(&mut self, lender: u64) {
        let Some(l) = self.lenders.remove(&lender) else { return };
        let session = l.has.as_ref().map(|h| h.session.clone()).or(l.own.and_then(|o| o.of));
        self.ending.insert(lender, session);
        for l in self.lines.values_mut() {
            if let Some(f) = l.follows.as_mut().filter(|f| f.on == Some(lender)) {
                f.on = None;
            }
        }
    }

    /// A lender's line, or its process, has ended.
    pub fn gone(&mut self, lender: u64) {
        self.ended(lender);
        self.again();
    }

    fn ended(&mut self, lender: u64) {
        self.wanted.retain(|(n, _)| *n != lender);
        if let Some(session) = self.ending.remove(&lender) {
            let Some(session) = session else { return };
            let (free, others): (Vec<_>, _) =
                std::mem::take(&mut self.wanted).into_iter().partition(|w| w.1 == session);
            self.wanted = others;
            for (n, _) in free {
                self.answers_want(n, &session, true);
            }
            let follows = |l: &Line| l.follows.as_ref().is_some_and(|f| f.session == session && f.on.is_none());
            if !self.moves(&session) && self.lines.values().any(follows) {
                self.does.push(Do::Open(session));
            }
            return;
        }
        if self.lenders.get(&lender).is_some_and(|l| l.own.is_some() && l.has.is_none()) {
            self.fails(lender, NOT_OPENED);
            self.ending.remove(&lender);
            return;
        }
        let Some(l) = self.lenders.remove(&lender) else { return };
        let why = if l.own.is_some() { STOPPED } else { CLOSED };
        if let Some(new) = l.own.and_then(|o| o.new) {
            self.newly(new.name, Err(STOPPED.into()));
        }
        if let Some(h) = l.has {
            self.lost(lender, &h.session, why);
        }
    }

    /// Another program took the session from one of its own, which ends by itself. Its words for that are for no phone:
    /// once it has ended the session is looked at anew, and those who follow it go with whoever has it, or read why not.
    fn taken(&mut self, lender: u64) {
        let new = self.lenders.get_mut(&lender).and_then(|l| l.own.as_mut()).and_then(|o| o.new.take());
        self.lets_go(lender);
        if let Some(new) = new {
            self.newly(new.name, Err(STOPPED.into()));
        }
    }

    /// One of its own never came to lend its session.
    fn fails(&mut self, lender: u64, why: &str) {
        let Some(l) = self.lenders.get_mut(&lender) else { return };
        let Some(own) = &mut l.own else { return };
        let (of, new) = (own.of.clone(), own.new.take());
        self.lets_go(lender);
        if let Some(new) = new {
            self.newly(new.name, Err(why.into()));
        }
        if let Some(session) = of {
            self.not_followed(&session, None, Some(why.into()));
        }
    }

    /// A lender has a session no more: those who followed it there go to another that has it, or are told why not.
    fn lost(&mut self, lender: u64, session: &str, why: &str) {
        let other = self.lender_of(session);
        let mut moved = Vec::new();
        for (number, l) in &mut self.lines {
            let Some(f) = l.follows.as_mut().filter(|f| f.on == Some(lender)) else { continue };
            f.on = None;
            if other.is_some() {
                moved.push(*number);
            } else if !self.joins.contains_key(session) {
                l.follows = None;
                self.does.push(Do::To(*number, json!({"type": "phone_leave", "session": session, "why": why})));
            }
        }
        if let Some(other) = other {
            moved.into_iter().for_each(|line| self.joins_line(line, other));
        }
    }

    // A new session.

    /// `phone_new`: whether its words are new. Those that came before are answered as they were.
    pub fn is_new(&mut self, line: u64, m: &Value) -> bool {
        let name = self.name_of(line, m);
        match self.news.get_mut(&name) {
            None => true,
            Some(Newly::Begins(lines)) => {
                lines.push((line, m["n"].clone()));
                false
            }
            Some(Newly::Is(session)) => {
                let m = json!({"type": "phone_new", "n": m["n"], "key": m["key"], "session": session});
                self.does.push(Do::To(line, m));
                false
            }
        }
    }

    fn name_of(&self, line: u64, m: &Value) -> (String, String) {
        let id = self.lines.get(&line).map(|l| l.who.id.clone()).unwrap_or_default();
        (id, m["key"].as_str().unwrap_or("").into())
    }

    /// A new chat, or a background task in a session of its own, begun by `c`; or why it cannot be.
    pub fn new_one(
        &mut self,
        line: u64,
        right: Right,
        m: &Value,
        c: Result<Command, String>,
        start: impl FnOnce(u64, Command) -> std::io::Result<Tells>,
    ) {
        let name = self.name_of(line, m);
        // One that waited for room has its lines already.
        self.news.entry(name.clone()).or_insert_with(|| Newly::Begins(vec![(line, m["n"].clone())]));
        let words = if m["kind"] == "task" {
            json!({"type": "agent_task_new", "prompt": m["text"], "edits": m["edits"] == true, "key": m["key"]})
        } else {
            json!({"type": "phone_send", "text": m["text"], "key": m["key"], "when": "now"})
        };
        let new = New { name: name.clone(), from: self.from(line, right), words };
        let begun = match c.map(|c| (self.room(), c)) {
            Ok((Room::No, _)) => Err(FULL.into()),
            Ok((Room::Soon, _)) => return self.held_new.push((name, line, m.clone())),
            Ok((Room::Is, c)) => self.begins(c, None, Some(new), start),
            Err(why) => Err(why),
        };
        if let Err(why) = begun {
            self.newly(name, Err(why));
        }
    }

    /// What became of a new one, for every line that asked: the same words may be sent again when it was not begun.
    fn newly(&mut self, name: (String, String), end: Result<String, String>) {
        let lines = match self.news.remove(&name) {
            Some(Newly::Begins(lines)) => lines,
            _ => Vec::new(),
        };
        for (line, n) in lines {
            let mut m = json!({"type": "phone_new", "n": n, "key": name.1});
            match &end {
                Ok(session) => m["session"] = json!(session),
                Err(why) => m["error"] = json!(why),
            }
            self.does.push(Do::To(line, m));
        }
        if let Ok(session) = end {
            if self.told.len() >= NEWS
                && let Some(old) = self.told.pop_front()
            {
                self.news.remove(&old);
            }
            self.told.push_back(name.clone());
            self.news.insert(name, Newly::Is(session));
        }
    }

    // Time.

    /// What time alone changes, looked at every second while [`Follow::waits`].
    pub fn tick(&mut self, now: Instant) {
        let late: Vec<String> = self.joins.iter().filter(|(_, until)| **until <= now).map(|(s, _)| s.clone()).collect();
        for session in late {
            self.joins.remove(&session);
            self.not_followed(&session, None, Some(CLOSED.into()));
        }
        let read: HashSet<u64> = self.lines.values().filter_map(|l| l.follows.as_ref()?.on).collect();
        let (mut stuck, mut idle) = (Vec::new(), Vec::new());
        for (n, l) in &mut self.lenders {
            let rests = !l.busy(now) && !read.contains(n);
            let Some(own) = &mut l.own else { continue };
            own.open.retain(|_, until| *until > now);
            if l.has.is_none() {
                if now.saturating_duration_since(own.began) >= BEGINS {
                    stuck.push(*n);
                }
            } else if own.new.as_ref().is_some_and(|new| !own.open.contains_key(&new.name.1))
                && l.has.as_ref().is_some_and(|h| !h.works)
            {
                // It has the first words of a new one, says nothing of them and does nothing: it would count as at
                // work for ever, and its phone would wait as long.
                stuck.push(*n);
            } else if !rests {
                own.rests = None;
            } else if now.saturating_duration_since(*own.rests.get_or_insert(now)) >= RESTS {
                idle.push(*n);
            }
        }
        for n in stuck {
            crate::log::line("a phone's session did not begin in time: its driver is let go");
            self.fails(n, NOT_OPENED);
        }
        for n in idle {
            self.lets_go(n);
        }
    }
}

/// Why a session is not written in from a phone, by its mode.
fn not_written(has: &Has) -> Option<&'static str> {
    match has.mode.as_deref() {
        Some("yolo") => Some(YOLO),
        Some(_) => None,
        None => Some("Its mode is not known: words are sent to it on the computer alone."),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    /// One of the process' own, begun for a line that follows `s1`: its number.
    fn begun(f: &mut Follow) -> u64 {
        f.comes(1, Who::default());
        f.follows(1, &json!({"type": "phone_follow", "session": "s1"}));
        assert!(matches!(&f.does()[..], [Do::Open(s)] if s == "s1"));
        let number = Rc::new(RefCell::new(0));
        let its = number.clone();
        f.stands("s1", Stand::Free(Box::new(Command::new("nothing"))), move |n, _| {
            *its.borrow_mut() = n;
            Ok(Box::new(|_| true))
        });
        let n = *number.borrow();
        assert!(n > 0);
        n
    }

    fn has(f: &mut Follow, n: u64, state: &str) {
        f.heard(n, &json!({"type": "lend_session", "session": "s1", "folder": "/w", "mode": "ask", "state": state}));
    }

    fn told(f: &mut Follow) -> Vec<Value> {
        f.does().into_iter().filter_map(|d| if let Do::To(_, m) = d { Some(m) } else { None }).collect()
    }

    #[test]
    fn a_task_is_read_by_a_line_that_does_not_follow_its_session() {
        let mut f = Follow::default();
        let n = begun(&mut f);
        has(&mut f, n, "idle");
        f.comes(2, Who::default());
        f.does();
        let asks = |f: &mut Follow, what: &str, session: &str| {
            f.said(2, Right::Look, &json!({"type": what, "session": session, "id": "yours-1", "n": 7}))
        };
        assert!(asks(&mut f, "agent_task", "s1").is_ok());
        assert!(asks(&mut f, "agent_task", "s2").is_err(), "nobody has that session open");
        assert!(asks(&mut f, "agent_task_stop", "s1").is_err(), "to stop one, its chat is opened");
        f.heard(
            n,
            &json!({"type": "lend", "session": "s1", "to": 2, "m": {"type": "agent_task", "id": "yours-1", "n": 7}}),
        );
        assert!(told(&mut f).iter().any(|m| m["type"] == "agent_task" && m["n"] == 7));
    }

    #[test]
    fn a_driver_of_its_own_rests_a_while_and_one_that_works_is_never_let_go() {
        let mut f = Follow::default();
        let n = begun(&mut f);
        has(&mut f, n, "idle");
        assert!(!f.works());
        // Words given to it are its work before it says so itself.
        let send = json!({"type": "phone_send", "session": "s1", "text": "x", "key": "k", "when": "now"});
        assert!(f.said(1, Right::Work, &send).is_ok() && f.works());
        has(&mut f, n, "working");
        f.leaves(1);
        let now = Instant::now();
        f.tick(now + Duration::from_secs(3600));
        assert!(f.works() && f.lenders.contains_key(&n), "it works, however long that takes");
        has(&mut f, n, "waiting");
        assert!(f.works(), "a question is its work too: the turn goes on with the answer");
        has(&mut f, n, "idle");
        let later = now + Duration::from_secs(7200);
        f.tick(later);
        f.tick(later + RESTS - Duration::from_secs(1));
        assert!(f.lenders.contains_key(&n), "a phone whose line broke finds it");
        f.tick(later + RESTS);
        assert!(!f.lenders.contains_key(&n) && f.ending.contains_key(&n));
        // Followed again before it has ended: nobody else opens the session until then.
        f.does();
        f.follows(1, &json!({"type": "phone_follow", "session": "s1"}));
        assert!(f.does().is_empty());
        f.gone(n);
        assert!(matches!(&f.does()[..], [Do::Open(s)] if s == "s1"));
    }

    /// A session followed on `line` and begun, as far as it may be: the number of its driver, when one was begun.
    fn opened(f: &mut Follow, line: u64, session: &str) -> Option<u64> {
        f.follows(line, &json!({"type": "phone_follow", "session": session}));
        let mut number = None;
        for d in f.does() {
            let Do::Open(s) = d else { continue };
            let its = Rc::new(RefCell::new(None));
            let got = its.clone();
            f.stands(&s, Stand::Free(Box::new(Command::new("nothing"))), move |n, _| {
                *got.borrow_mut() = Some(n);
                Ok(Box::new(|_| true))
            });
            number = *its.borrow();
        }
        number
    }

    fn lends(f: &mut Follow, n: u64, session: &str, state: &str) {
        let m = json!({"type": "lend_session", "session": session, "folder": "/w", "mode": "ask", "state": state});
        f.heard(n, &m);
    }

    #[test]
    fn no_more_than_three_are_processes_at_once_though_one_was_let_go_and_has_not_ended() {
        let mut f = Follow::default();
        f.comes(1, Who { id: "p".into(), ..Who::default() });
        let mut all = Vec::new();
        for session in ["s1", "s2", "s3"] {
            let n = opened(&mut f, 1, session).expect("there is room");
            lends(&mut f, n, session, "idle");
            all.push(n);
        }
        // A fourth: one that rests is let go for it, and is a process still.
        assert_eq!(opened(&mut f, 1, "s4"), None, "not begun beside the three");
        let ends: Vec<u64> = f.ending.keys().copied().collect();
        assert_eq!((ends.len(), f.lenders.len()), (1, 2));
        assert!(told(&mut f).iter().all(|m| m["type"] != "phone_follow" || m["session"] != "s4"), "it waits");
        // New words wait the same way, and are begun once for their key.
        let new = json!({"type": "phone_new", "n": 5, "kind": "chat", "folder": "/w", "text": "x", "key": "k"});
        for _ in 0..2 {
            assert_eq!(f.is_new(1, &new), f.news.is_empty());
            if f.news.is_empty() {
                f.new_one(1, Right::Work, &new, Ok(Command::new("nothing")), |_, _| panic!("no room yet"));
            }
        }
        assert!(f.does().is_empty());
        // It has ended: the session is looked at again and begun, and the new words after it wait for the next end.
        f.gone(ends[0]);
        let does = f.does();
        assert!(matches!(&does[..], [Do::Open(s), Do::New(1, m)] if s == "s4" && m["key"] == "k"));
        let began = Rc::new(RefCell::new(0));
        let its = began.clone();
        f.stands("s4", Stand::Free(Box::new(Command::new("nothing"))), move |n, _| {
            *its.borrow_mut() = n;
            Ok(Box::new(|_| true))
        });
        assert!(*began.borrow() > 0 && f.lenders.len() == 3 && f.ending.is_empty());
        f.new_one(1, Right::Work, &new, Ok(Command::new("nothing")), |_, _| panic!("three are there"));
        assert_eq!((f.ending.len(), f.lenders.len(), f.held_new.len()), (1, 2, 1));
        // Its line ends before there is room: nothing is begun for it, and nothing of it is kept.
        f.goes(1);
        let ends: Vec<u64> = f.ending.keys().copied().collect();
        f.gone(ends[0]);
        assert!(f.does().is_empty() && f.news.is_empty() && f.held_new.is_empty() && f.held.is_empty());
    }

    #[test]
    fn the_first_words_of_a_new_chat_are_its_drivers_work_before_it_says_that_a_turn_runs() {
        let mut f = Follow::default();
        f.comes(1, Who { id: "p".into(), ..Who::default() });
        let new = json!({"type": "phone_new", "n": 5, "kind": "chat", "folder": "/w", "text": "x", "key": "k"});
        assert!(f.is_new(1, &new));
        let number = Rc::new(RefCell::new(0));
        let its = number.clone();
        f.new_one(1, Right::Work, &new, Ok(Command::new("nothing")), move |n, _| {
            *its.borrow_mut() = n;
            Ok(Box::new(|_| true))
        });
        let n = *number.borrow();
        lends(&mut f, n, "new1", "idle");
        assert!(f.works());
        f.heard(n, &json!({"type": "lend", "session": "new1", "m": {"type": "took", "key": "k"}, "to": 0}));
        assert_eq!(told(&mut f)[0]["session"], "new1");
        assert!(f.works(), "the words were taken, and their turn is said a moment later");
        // A program that would open it now is told to wait, and it is not let go for another session.
        f.lends(
            99,
            Box::new(|m| {
                assert_eq!(m["free"], false, "{m}");
                true
            }),
        );
        f.heard(99, &json!({"type": "lend_want", "session": "new1"}));
        assert!(f.lenders.contains_key(&n));
    }

    #[test]
    fn one_that_opens_another_session_than_it_was_begun_for_is_let_go_and_the_phone_is_told() {
        let mut f = Follow::default();
        let n = begun(&mut f);
        f.heard(
            n,
            &json!({"type": "lend_session", "session": "another", "folder": "/w", "mode": "ask", "state": "idle"}),
        );
        let said = told(&mut f);
        assert_eq!(
            (&said[0]["type"], &said[0]["session"], &said[0]["error"]),
            (&json!("phone_follow"), &json!("s1"), &json!(NOT_OPENED))
        );
        assert!(f.lenders.is_empty() && f.ending.contains_key(&n) && f.followed(1).is_none());
        // Asked for again once it has ended, the session is looked at anew.
        f.gone(n);
        f.follows(1, &json!({"type": "phone_follow", "session": "s1"}));
        assert!(matches!(&f.does()[..], [Do::Open(s)] if s == "s1"));
    }

    #[test]
    fn one_that_never_says_what_became_of_the_first_words_of_a_new_chat_is_let_go_and_the_phone_is_told() {
        let mut f = Follow::default();
        f.comes(1, Who { id: "p".into(), ..Who::default() });
        let new = json!({"type": "phone_new", "n": 5, "kind": "chat", "folder": "/w", "text": "x", "key": "k"});
        assert!(f.is_new(1, &new));
        let number = Rc::new(RefCell::new(0));
        let its = number.clone();
        f.new_one(1, Right::Work, &new, Ok(Command::new("nothing")), move |n, _| {
            *its.borrow_mut() = n;
            Ok(Box::new(|_| true))
        });
        let n = *number.borrow();
        lends(&mut f, n, "new1", "idle");
        let now = Instant::now();
        f.tick(now + TAKES_WITHIN - Duration::from_secs(5));
        assert!(f.works() && told(&mut f).is_empty());
        // While a turn runs in it nothing is cut, however long it says nothing of the words.
        lends(&mut f, n, "new1", "working");
        f.tick(now + Duration::from_secs(3600));
        assert!(f.lenders.contains_key(&n) && told(&mut f).is_empty());
        lends(&mut f, n, "new1", "idle");
        f.tick(now + Duration::from_secs(3600));
        let said = told(&mut f);
        assert_eq!(
            (&said[0]["type"], &said[0]["n"], &said[0]["error"]),
            (&json!("phone_new"), &json!(5), &json!(NOT_OPENED))
        );
        assert!(!f.works() && f.lenders.is_empty() && f.news.is_empty(), "the words may be said again");
    }

    #[test]
    fn the_first_words_of_a_new_chat_have_what_is_left_of_the_time_it_had_to_begin() {
        let new =
            New { from: Value::Null, words: json!({"type": "phone_send", "key": "k"}), name: ("p".into(), "k".into()) };
        let words = new.words.clone();
        let mut own = Own::new(None, Some(new));
        own.given(&words, own.began + BEGINS - Duration::from_secs(5));
        assert_eq!(own.open["k"], own.began + BEGINS, "phone_new is answered by then");
        own.given(&words, own.began);
        assert_eq!(own.open["k"], own.began + TAKES_WITHIN);
        // Words for a session that stands have their own time.
        own.new = None;
        own.given(&words, own.began + BEGINS);
        assert_eq!(own.open["k"], own.began + BEGINS + TAKES_WITHIN);
    }

    #[test]
    fn one_that_never_lends_its_session_is_let_go_and_the_phone_is_told() {
        let mut f = Follow::default();
        let n = begun(&mut f);
        f.tick(Instant::now() + BEGINS - Duration::from_secs(5));
        assert!(told(&mut f).is_empty() && f.lenders.contains_key(&n));
        f.tick(Instant::now() + BEGINS + Duration::from_secs(1));
        assert_eq!(told(&mut f)[0]["error"], NOT_OPENED);
        assert!(f.lenders.is_empty() && f.followed(1).is_none());
    }

    #[test]
    fn a_program_that_asked_for_a_session_and_never_came_with_it_leaves_no_phone_waiting() {
        let mut f = Follow::default();
        let n = begun(&mut f);
        has(&mut f, n, "idle");
        f.does();
        f.lends(99, Box::new(|_| true));
        f.heard(99, &json!({"type": "lend_want", "session": "s1"}));
        assert!(!f.lenders.contains_key(&n), "it is let go for it");
        f.gone(n);
        assert!(f.does().is_empty(), "nobody opens it meanwhile");
        f.tick(Instant::now() + JOINS_WITHIN + Duration::from_secs(1));
        assert_eq!(told(&mut f)[0]["why"], CLOSED);
        assert!(f.followed(1).is_none() && f.joins.is_empty());
    }

    fn lent(f: &mut Follow, n: u64, m: Value, to: Option<u64>) {
        f.heard(n, &json!({"type": "lend", "session": "s1", "m": m, "to": to}));
    }

    /// The messages for the line `to`, by their names.
    fn names_for(f: &mut Follow, to: u64) -> Vec<Value> {
        let its = f.does().into_iter().filter_map(|d| match d {
            Do::To(n, m) | Do::Of(n, m) if n == to => Some(m),
            _ => None,
        });
        its.collect()
    }

    #[test]
    fn a_follow_that_was_overtaken_is_answered_by_its_number_before_the_newer_one() {
        let mut f = Follow::default();
        f.comes(1, Who::default());
        f.follows(1, &json!({"type": "phone_follow", "n": 1, "session": "s1"}));
        f.follows(1, &json!({"type": "phone_follow", "n": 2, "session": "s1"}));
        let first = told(&mut f);
        assert_eq!((first.len(), &first[0]["n"], &first[0]["write"]), (1, &json!(1), &json!(false)));
        assert!(first[0]["error"].is_string());
        // `phone_leave` does as much; and one without a number is not answered.
        assert_eq!(f.overtaken(1).expect("answered")["n"], 2);
        f.leaves(1);
        f.follows(1, &json!({"type": "phone_follow", "session": "s1"}));
        f.follows(1, &json!({"type": "phone_follow", "n": 4, "session": "s1"}));
        assert!(told(&mut f).is_empty());
        // Answered once is answered.
        f.lends(7, Box::new(|_| true));
        has(&mut f, 7, "idle");
        assert_eq!(told(&mut f)[0]["n"], 4);
        assert!(f.overtaken(1).is_none());
    }

    #[test]
    fn what_is_said_to_everybody_waits_for_a_lines_own_state_with_each_lender_anew() {
        let mut f = Follow::default();
        f.comes(1, Who::default());
        f.comes(2, Who::default());
        f.lends(7, Box::new(|_| true));
        has(&mut f, 7, "working");
        let delta = |t: &str| json!({"type": "text", "text": t});
        for line in [1, 2] {
            f.follows(line, &json!({"type": "phone_follow", "n": line, "session": "s1"}));
        }
        f.does();
        lent(&mut f, 7, json!({"type": "state"}), Some(1));
        f.does();
        lent(&mut f, 7, delta("the end of a sentence"), None);
        let all = f.does();
        assert!(matches!(&all[..], [Do::Of(1, m)] if m["type"] == "text"), "the second has no state yet");
        lent(&mut f, 7, json!({"type": "state"}), Some(2));
        lent(&mut f, 7, delta("more"), None);
        let second: Vec<Value> = names_for(&mut f, 2).iter().map(|m| m["type"].clone()).collect();
        assert_eq!(second, ["state", "text"]);
        // Another program has the session: what it says to everybody waits for its own `state`.
        f.lends(8, Box::new(|_| true));
        has(&mut f, 8, "working");
        f.does();
        lent(&mut f, 8, delta("the middle"), None);
        assert!(f.does().is_empty());
        lent(&mut f, 8, json!({"type": "state"}), Some(1));
        lent(&mut f, 8, delta("whole"), None);
        assert_eq!(names_for(&mut f, 1).len(), 2);
    }

    #[test]
    fn a_session_taken_from_a_driver_of_its_own_is_looked_at_anew_and_the_drivers_words_reach_no_phone() {
        let mut f = Follow::default();
        let n = begun(&mut f);
        has(&mut f, n, "idle");
        f.does();
        f.heard(n, &json!({"type": "remote_refused", "error": "Written by the driver."}));
        assert!(f.does().is_empty() && f.ending.contains_key(&n));
        f.gone(n);
        assert!(matches!(&f.does()[..], [Do::Open(s)] if s == "s1"));
        f.stands("s1", Stand::Read("It is open in a terminal.".into()), |_, _| panic!("nothing is begun"));
        let said = told(&mut f);
        assert_eq!((&said[0]["type"], &said[0]["why"]), (&json!("phone_leave"), &json!("It is open in a terminal.")));
    }

    #[test]
    fn the_questions_kept_for_a_line_have_an_end() {
        let mut f = Follow::default();
        f.comes(1, Who::default());
        let ask = |id: usize| json!({"session": "s1", "id": id.to_string(), "body": "x".repeat(1024 * 1024)});
        for id in 0..20 {
            f.asked(1, &ask(id));
        }
        let kept: Vec<&str> = f.lines[&1].asked.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(kept, ["12", "13", "14", "15", "16", "17", "18", "19"]);
    }
}
