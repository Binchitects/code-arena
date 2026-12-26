//! The one list out of two sources: the computer's sessions and Arena's chats, joined by the chat's id, each row with
//! the way it goes (docs/phone-protocol.md, One list out of two).
//!
//! - **A way is named only while it answers** ([`List::goes`]): the computer from its first rows on until
//!   [`computer_gone`], Arena from [`arena`] until [`arena_gone`]. What is known of either stays, and is `kept` then.
//! - A chat that has a session on the computer shown is that session's row, by whichever way it goes, and keeps that name:
//!   the last list is on the disk (`keep`), so it does after a start too.
//! - The page is told a part of the list, and from then on each change of that part. What it was told stands in
//!   [`State::told`], so a page is never told a row twice, and none is left out when the order changes between two parts.
//! - The computer gives its list in parts as well. Of a time it has not told of yet nothing more is shown
//!   ([`Source::sure`]), or its rows would come in between those the person reads already.
//!
//! Each change goes one after the other (the gate): into memory, to the disk, to the page. So the page never hears of a
//! name the disk does not know.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::keep::{ARENA, FOUND, turn_of};
use crate::line::LineError;
use crate::wire::limits::ROWS;
use crate::words::lists as words_of;
use crate::{Core, held, thread, words};

/// What of the page's this part answers.
pub const PAGE: &[&str] = &["phone_list", "phone_find", "page_draft", "page_seen", "page_computer"];

/// The computer the person chose, kept by this name.
const CHOSEN: &str = "computer";
/// How long the list may be asked for anew.
const LOOK: Duration = Duration::from_secs(30);

/// What the list holds in memory.
#[derive(Default)]
pub struct List {
    /// One change after the other.
    gate: tokio::sync::Mutex<()>,
    state: Mutex<State>,
    /// Both sources are being asked anew.
    looking: AtomicBool,
    /// The threads of the newest sessions that are being fetched.
    pub(crate) filling: Mutex<thread::Filling>,
    /// Stand-ins for the line and for Arena, which are other lanes' work.
    #[cfg(test)]
    pub(crate) line: Mutex<Option<stand_in::Line>>,
    #[cfg(test)]
    pub(crate) chats: Mutex<Option<stand_in::Chats>>,
}

/// How a row is reached now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Goes {
    /// Through the computer that answers now.
    Computer { session: String },
    /// Through Arena.
    Arena { chat: String },
    /// Neither answers: what is kept can be read.
    Kept,
}

/// A chat as Arena's list has it: what lane H tells the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chat {
    pub id: String,
    pub title: String,
    pub updated: i64,
    /// Arena's id of its last message.
    pub last: Option<String>,
    /// The start of the last answer.
    pub first: Option<String>,
    /// Another program works in it, by its name.
    pub held: Option<String>,
}

/// The row of a session of the computer.
pub fn row_of_session(session: &str) -> String {
    format!("s:{session}")
}

/// The row of a chat that is in Arena alone.
pub fn row_of_chat(chat: &str) -> String {
    format!("c:{chat}")
}

/// The name of a row as its source told it. `s:` when it is a session itself, `j:` when it only runs in one.
pub(crate) fn name_of(source: &str, said: &Value) -> String {
    let id = said["id"].as_str().unwrap_or("");
    if source == ARENA {
        return row_of_chat(id);
    }
    if said["session"] == id {
        return row_of_session(id);
    }
    // A name has 128 bytes, as an id has: one that would be cut gets a sum in the place of its end, so no two are one.
    let name = format!("j:{id}");
    if name.len() <= crate::wire::names::ID {
        return name;
    }
    let sum: String = Sha256::digest(id).iter().take(8).map(|b| format!("{b:02x}")).collect();
    let mut end = crate::wire::names::ID - 1 - sum.len();
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}#{sum}", &name[..end])
}

/// The chat a session of a computer's is kept in step with.
pub(crate) fn chat_of<'a>(source: &str, said: &'a Value) -> Option<&'a str> {
    (source != ARENA && said["session"] == said["id"]).then(|| said["chat"].as_str())?.filter(|c| !c.is_empty())
}

fn time(said: &Value, field: &str) -> i64 {
    said[field].as_i64().unwrap_or(0)
}

/// One of the two sides, or a computer that is not shown.
#[derive(Default)]
struct Source {
    /// As it told them, by its own ids.
    rows: HashMap<String, Value>,
    /// It answers now.
    here: bool,
    /// When it was read last.
    read: i64,
    /// There is more, asked for with this.
    after: Option<String>,
    /// Every row of it from this time on is known; with none: all.
    horizon: Option<i64>,
    /// How often it told something.
    times: u64,
}

impl Source {
    /// Whether nothing of the source that is still unknown would come before a row of this time.
    fn sure(&self, updated: i64) -> bool {
        !self.here || self.horizon.is_none_or(|h| updated >= h)
    }

    /// Takes a `phone_list` of a computer's in. What it changed: the rows, and the ids that are no more.
    fn take_in(&mut self, m: &Value, now: i64) -> (Vec<Value>, Vec<String>) {
        let mut rows: Vec<Value> = m["rows"].as_array().cloned().unwrap_or_default();
        rows.retain(|r| r["id"].as_str().is_some_and(|id| !id.is_empty()));
        let ids: HashSet<String> = rows.iter().filter_map(|r| r["id"].as_str().map(str::to_string)).collect();
        let mut gone: Vec<String> =
            m["gone"].as_array().into_iter().flatten().filter_map(|g| g.as_str().map(str::to_string)).collect();
        for row in &mut rows {
            // A change may leave out what did not change: a session is not parted from its chat by that.
            if m["part"] == "change"
                && let Some(was) = row["id"].as_str().and_then(|id| self.rows.get(id))
                && row["chat"].is_null()
            {
                row["chat"] = was["chat"].clone();
                if row["upto"].is_null() {
                    row["upto"] = was["upto"].clone();
                }
            }
        }
        if m["part"] == "first" || m["part"] == "next" {
            let after = m["after"].as_str().filter(|a| !a.is_empty()).map(str::to_string);
            // What works, waits or went wrong comes before all others, whatever its time: a part that ends there says
            // nothing of the times. After them all go by their time, and one that failed long ago stands among them.
            let by_time = rows.iter().any(|r| rank(r) == REST)
                || m["part"] == "next" && self.horizon.is_some_and(|h| h != i64::MAX);
            let last = rows.last().filter(|_| by_time).map(|r| time(r, "updated"));
            let horizon = after.is_some().then(|| last.unwrap_or(i64::MAX));
            let from = if m["part"] == "first" { i64::MAX } else { self.horizon.unwrap_or(i64::MAX) };
            for (id, was) in &mut self.rows {
                if ids.contains(id) {
                    continue;
                }
                let updated = time(was, "updated");
                let within = horizon.is_none_or(|h| updated > h) && (from == i64::MAX || updated < from);
                if m["part"] == "first" && horizon.is_none() || rank(was) == REST && within {
                    gone.push(id.clone());
                } else if m["part"] == "first" && rank(was) != REST && last.is_some() {
                    // It would have been among the first: it does not work or wait any more.
                    if within {
                        gone.push(id.clone());
                        continue;
                    }
                    if rank(was) == WRONG {
                        // The computer does not put what failed long ago among the first.
                        continue;
                    }
                    was["state"] = json!("idle");
                    for k in ["ask", "now", "since"] {
                        was[k] = Value::Null;
                    }
                    rows.push(was.clone());
                }
            }
            (self.after, self.horizon) = (after, horizon);
        }
        for id in &gone {
            self.rows.remove(id);
        }
        for row in &rows {
            if let Some(id) = row["id"].as_str() {
                self.rows.insert(id.to_string(), row.clone());
            }
        }
        (self.here, self.read) = (true, now);
        self.times += 1;
        (rows, gone)
    }

    fn away(&mut self) {
        (self.here, self.after, self.horizon) = (false, None, None);
    }
}

/// Where a row stands: waiting, working, went wrong, and all others.
const WRONG: u8 = 2;
const REST: u8 = 3;
/// What went wrong waits for the person's look so long, as the computer has it too: then its time says where it stands.
const WRONG_FOR: i64 = 7 * 24 * 3600 * 1000;

fn rank(said: &Value) -> u8 {
    match said["state"].as_str() {
        Some("waiting") => 0,
        Some("working") => 1,
        Some("failed" | "interrupted") => WRONG,
        _ => REST,
    }
}

/// When it went wrong: looked at once, it is not under "Needs you" any more until it goes wrong again.
fn failed_at(said: &Value) -> i64 {
    said["since"].as_i64().unwrap_or_else(|| time(said, "updated"))
}

/// A row as the page is told it.
struct Shown {
    rank: u8,
    updated: i64,
    row: String,
    said: Value,
    /// Nothing unknown comes before it.
    sure: bool,
}

#[derive(Default)]
struct State {
    /// What the disk had was read.
    loaded: bool,
    computers: HashMap<String, Source>,
    /// Its rows: `id`, `title`, `updated`, `last`, `first`, `held`.
    arena: Source,
    /// The computer whose rows are shown, and whether the person chose it.
    shown: Option<String>,
    chosen: bool,
    /// The chats that have a session on the computer shown.
    joined: HashMap<String, String>,
    /// The names rows had until now.
    was: HashMap<String, String>,
    /// Rows that got their name just now.
    fresh: HashSet<String>,
    seen: HashMap<String, i64>,
    /// The page asked for the list.
    open: bool,
    /// It is to be told anew.
    anew: bool,
    told: HashMap<String, Value>,
    /// Every sure row from this time on was told; the least there is: all.
    low: i64,
}

impl State {
    fn computer(&self) -> Option<&Source> {
        self.shown.as_ref().and_then(|id| self.computers.get(id))
    }

    /// The name a row has now.
    fn now<'a>(&'a self, row: &'a str) -> std::borrow::Cow<'a, str> {
        match row.strip_prefix("c:").and_then(|chat| self.joined.get(chat)) {
            Some(session) => row_of_session(session).into(),
            None => row.into(),
        }
    }

    fn goes(&self, row: &str) -> Option<Goes> {
        let row = self.now(row);
        let (kind, id) = row.split_once(':').filter(|(_, id)| !id.is_empty())?;
        let computer = self.computer();
        let here = computer.is_some_and(|c| c.here);
        match kind {
            "s" => {
                // One that is not in the part of the list that is here (a hit of a search, a new one) is still the
                // computer's, and it says when it knows of none.
                if here {
                    return Some(Goes::Computer { session: id.into() });
                }
                let said = computer?.rows.get(id)?;
                let chat = said["chat"].as_str().filter(|c| self.arena.here && self.arena.rows.contains_key(*c));
                Some(chat.map_or(Goes::Kept, |c| Goes::Arena { chat: c.into() }))
            }
            // A new one may not be in the list yet.
            "c" if self.arena.here => Some(Goes::Arena { chat: id.into() }),
            "c" => self.arena.rows.contains_key(id).then_some(Goes::Kept),
            "j" => {
                let said = self.said(&row)?;
                let session = said["session"].as_str().filter(|_| here);
                Some(session.map_or(Goes::Kept, |s| Goes::Computer { session: s.into() }))
            }
            _ => None,
        }
    }

    /// A row of the computer's shown, as it told it.
    fn said(&self, row: &str) -> Option<&Value> {
        let source = self.shown.as_deref()?;
        let rows = &self.computer()?.rows;
        match row.split_once(':')? {
            ("s", id) => rows.get(id),
            ("j", id) => rows.get(id).or_else(|| rows.values().find(|r| name_of(source, r) == row)),
            _ => None,
        }
    }

    /// Works out which chats are sessions' rows. A chat two sessions have stays with the one that had it, else it is the
    /// newer one's. What changed, by names.
    fn join(&mut self) -> Vec<(String, String)> {
        let mut joined: HashMap<String, (String, i64)> = HashMap::new();
        if let (Some(source), Some(computer)) = (&self.shown, self.computer()) {
            for (id, said) in &computer.rows {
                let Some(chat) = chat_of(source, said) else { continue };
                let updated = if self.joined.get(chat) == Some(id) { i64::MAX } else { time(said, "updated") };
                let better = joined.get(chat).is_none_or(|(other, at)| (updated, id) > (*at, other));
                if better {
                    joined.insert(chat.into(), (id.clone(), updated));
                }
            }
        }
        let joined: HashMap<String, String> = joined.into_iter().map(|(chat, (id, _))| (chat, id)).collect();
        let mut changed = Vec::new();
        for (chat, session) in &joined {
            if self.joined.get(chat) == Some(session) {
                continue;
            }
            let (was, row) = (row_of_chat(chat), row_of_session(session));
            // The page may have it open or listed under its old name.
            if self.open && !self.joined.contains_key(chat) && self.arena.rows.contains_key(chat) {
                self.was.insert(row.clone(), was.clone());
                self.fresh.insert(row.clone());
            }
            changed.push((was, row));
        }
        self.was.retain(|row, was| {
            was.strip_prefix("c:").and_then(|c| joined.get(c)).is_some_and(|s| row_of_session(s) == *row)
        });
        self.joined = joined;
        changed
    }

    /// The whole list in its order.
    fn view(&self, now: i64) -> Vec<Shown> {
        let mut all = Vec::new();
        let computer = self.computer();
        let sure = |updated: i64| computer.is_none_or(|c| c.sure(updated));
        if let (Some(source), Some(c)) = (&self.shown, computer) {
            for said in c.rows.values() {
                let row = name_of(source, said);
                let chat = chat_of(source, said).and_then(|id| self.arena.rows.get(id));
                let mut m = json!({"row": row, "way": "computer", "was": self.was.get(&row)});
                for k in [
                    "kind",
                    "state",
                    "title",
                    "folder",
                    "now",
                    "since",
                    "updated",
                    "first",
                    "files",
                    "cost",
                    "cost_approx",
                    "open",
                    "follow",
                    "write",
                    "why",
                    "ask",
                ] {
                    m[k] = said[k].clone();
                }
                if let Some(chat) = chat
                    && !chat["last"].is_null()
                    && chat["last"] != said["upto"]
                {
                    m["updated"] = json!(time(said, "updated").max(time(chat, "updated")));
                }
                if !c.here {
                    match chat.filter(|_| self.arena.here) {
                        Some(chat) => through_arena(&mut m, chat),
                        None => {
                            // As it was seen last, and nothing can be done with it.
                            let both = chat.is_some();
                            let on_it_alone = said["session"].as_str().is_some() && row.starts_with("s:");
                            let why = match (both, on_it_alone) {
                                (true, _) => words_of::BOTH_AWAY,
                                (_, true) => words_of::ON_THE_COMPUTER,
                                _ => words_of::COMPUTER_AWAY,
                            };
                            kept(&mut m, why);
                        }
                    }
                }
                all.push(m);
            }
        }
        for (id, chat) in &self.arena.rows {
            if self.joined.contains_key(id) {
                continue;
            }
            let mut m = json!({"row": row_of_chat(id), "kind": "chat", "state": "idle", "title": chat["title"],
                "updated": chat["updated"], "first": chat["first"]});
            if self.arena.here {
                through_arena(&mut m, chat);
            } else {
                kept(&mut m, words_of::ARENA_AWAY);
            }
            all.push(m);
        }
        let mut all: Vec<Shown> = all
            .into_iter()
            .map(|mut said| {
                let row = said["row"].as_str().unwrap_or("").to_string();
                let mut rank = rank(&said);
                let at = failed_at(&said);
                if rank == WRONG && (self.seen.get(&row) == Some(&at) || at < now - WRONG_FOR) {
                    rank = REST;
                    said["seen"] = json!(true);
                }
                let updated = time(&said, "updated");
                Shown { rank, updated, row, said, sure: rank < REST || sure(updated) }
            })
            .collect();
        all.sort_by(|a, b| (a.rank, -a.updated, &a.row).cmp(&(b.rank, -b.updated, &b.row)));
        all
    }

    /// The head of a line to the page: when what it shows was read, and whether it is the kept copy.
    fn head(&self, part: &str, now: i64) -> Value {
        let computer = self.computer();
        let here = self.arena.here || computer.is_some_and(|c| c.here);
        let read = computer.map_or(0, |c| c.read).max(self.arena.read);
        let nothing = computer.is_none() && self.arena.rows.is_empty();
        let mut m =
            json!({"type": "phone_list", "part": part, "rows": [], "at": if here || nothing { now } else { read }});
        if !here && !nothing {
            m["old"] = json!(true);
        }
        m
    }

    /// The next rows the page does not have, [`ROWS`] at most, as a line of its own. `all`: those nobody is sure of too, as
    /// the computer did not say more.
    fn next(&mut self, part: &str, n: &Value, all: bool, now: i64) -> Value {
        if part == "first" {
            self.told.clear();
            self.fresh.clear();
            (self.open, self.anew) = (true, false);
        }
        let mut m = self.head(part, now);
        m["n"] = n.clone();
        let mut left = self.view(now);
        left.retain(|v| (v.sure || all) && !self.told.contains_key(&v.row));
        let more = left.len() > ROWS;
        left.truncate(ROWS);
        let last = left.last().map_or(i64::MAX, |v| if v.rank < REST { i64::MAX } else { v.updated });
        self.low = if more { last } else { i64::MIN };
        m["rows"] = left.iter().map(|v| v.said.clone()).collect();
        for v in left {
            self.told.insert(v.row, v.said);
        }
        self.end(&mut m);
        if all && m["rows"].as_array().is_none_or(Vec::is_empty) {
            // The computer has more and did not give it: the page is not sent round and round for it.
            m["after"] = Value::Null;
        }
        m
    }

    /// Whether there is more than the page was told stands on each line: a list that was whole need not stay so.
    fn end(&mut self, m: &mut Value) {
        if let Some(h) = self.computer().filter(|c| c.here && c.after.is_some()).and_then(|c| c.horizon) {
            self.low = self.low.max(h);
        }
        if self.low > i64::MIN {
            m["after"] = json!(self.told.len().to_string());
        }
    }

    /// What changed since the page was told, as lines for it.
    fn changes(&mut self, now: i64) -> Vec<Value> {
        if !self.open {
            self.fresh.clear();
            return Vec::new();
        }
        if self.anew {
            return vec![self.next("first", &Value::Null, false, now)];
        }
        let view = self.view(now);
        let there: HashSet<&str> = view.iter().map(|v| v.row.as_str()).collect();
        let mut gone: Vec<String> = self.told.keys().filter(|r| !there.contains(r.as_str())).cloned().collect();
        for row in &self.fresh {
            gone.extend(self.was.get(row).filter(|w| !self.told.contains_key(*w)).cloned());
        }
        gone.sort_unstable();
        for row in &gone {
            self.told.remove(row);
        }
        let (mut changed, mut new) = (Vec::new(), 0);
        for v in view {
            let known = self.told.get(&v.row);
            if known == Some(&v.said) {
                continue;
            }
            if known.is_none() && !self.fresh.contains(&v.row) {
                let within = v.sure && (v.rank < REST || v.updated >= self.low);
                if !within {
                    continue;
                }
                // Many at once (the first rows of all): the page is told the first of them, and asks for the rest.
                if new == ROWS {
                    self.low = self.low.max(if v.rank < REST { i64::MAX } else { v.updated.saturating_add(1) });
                    continue;
                }
                new += 1;
            }
            self.told.insert(v.row, v.said.clone());
            changed.push(v.said);
        }
        self.fresh.clear();
        let mut lines = Vec::new();
        let (mut rows, mut gone) = (changed.chunks(ROWS), gone.chunks(1000));
        loop {
            let (rows, gone) = (rows.next(), gone.next());
            if rows.is_none() && gone.is_none() {
                return lines;
            }
            let mut m = self.head("change", now);
            m["rows"] = json!(rows.unwrap_or_default());
            if let Some(gone) = gone {
                m["gone"] = json!(gone);
            }
            self.end(&mut m);
            lines.push(m);
        }
    }

    /// What was taken off the disk.
    fn forget(&mut self, source: Option<&str>) {
        match source {
            None => *self = State { loaded: true, open: self.open, anew: true, ..State::default() },
            Some(ARENA) => self.arena = Source::default(),
            Some(id) => {
                self.computers.remove(id);
                if self.shown.as_deref() == Some(id) {
                    self.chosen = false;
                    let other = self.computers.iter().max_by_key(|(_, c)| (c.here, c.read)).map(|(id, _)| id.clone());
                    self.show(other);
                }
            }
        }
        self.join();
    }

    /// The computer shown is another.
    fn show(&mut self, id: Option<String>) {
        if self.shown != id {
            // The first computer of all adds its rows; another one's take the place of those that are there.
            self.anew |= self.shown.is_some();
            self.shown = id;
            self.joined.clear();
            self.was.clear();
        }
    }
}

/// A row that goes through Arena now.
fn through_arena(m: &mut Value, chat: &Value) {
    m["way"] = json!("arena");
    if let Some(title) = chat["title"].as_str().filter(|t| !t.is_empty()) {
        m["title"] = json!(title);
    }
    m["updated"] = json!(time(m, "updated").max(time(chat, "updated")));
    m["open"] = Value::Null;
    (m["follow"], m["write"], m["why"]) = (json!(true), json!(true), Value::Null);
    if let Some(by) = chat["held"].as_str() {
        let why = words_of::works_there(by);
        (m["state"], m["now"], m["ask"]) = (json!("working"), json!(why), Value::Null);
        (m["write"], m["why"]) = (json!(false), json!(why));
    } else if m["state"] == "working" {
        // Nobody says any more that it works.
        (m["state"], m["now"], m["since"]) = (json!("idle"), Value::Null, Value::Null);
    }
}

fn kept(m: &mut Value, why: &str) {
    (m["way"], m["open"]) = (json!("kept"), Value::Null);
    (m["follow"], m["write"], m["why"]) = (json!(false), json!(false), json!(why));
}

impl List {
    /// Which way what the person does with a row goes now. None: there is no such row.
    pub fn goes(&self, row: &str) -> Option<Goes> {
        held(&self.state).goes(row)
    }

    /// Whether a row is a chat that is in Arena alone.
    pub(crate) fn is_arenas(&self, row: &str) -> bool {
        held(&self.state).now(row).starts_with("c:")
    }

    /// The row a chat is shown in: its own, or its session's. Asked for each time: a chat may get a session meanwhile.
    pub fn row_of(&self, chat: &str) -> String {
        held(&self.state).now(&row_of_chat(chat)).into_owned()
    }

    /// The computer whose rows are shown: the one to be dialled. None: nobody chose one, and none was here yet.
    pub fn shown(&self) -> Option<String> {
        held(&self.state).shown.clone()
    }

    /// The name a row has now, and the chat it goes through Arena with, when Arena answers.
    pub(crate) fn chat(&self, row: &str) -> (String, Option<String>) {
        let s = held(&self.state);
        let row = s.now(row).into_owned();
        let chat = match row.split_once(':') {
            Some(("s", id)) => s.computer().and_then(|c| c.rows.get(id)).and_then(|r| r["chat"].as_str()),
            Some(("c", id)) => Some(id),
            _ => None,
        };
        let chat = chat.filter(|c| s.arena.here && (row.starts_with("c:") || s.arena.rows.contains_key(*c)));
        let chat = chat.map(str::to_string);
        (row, chat)
    }

    /// Arena's last message of a chat, by its id there.
    pub(crate) fn last_of(&self, chat: &str) -> Option<String> {
        held(&self.state).arena.rows.get(chat).and_then(|c| c["last"].as_str()).map(str::to_string)
    }

    /// The newest sessions that are at rest, of the computer that answers now: each with the time of its row.
    pub(crate) fn newest(&self, most: usize) -> Vec<(String, i64)> {
        let s = held(&self.state);
        let Some(c) = s.computer().filter(|c| c.here) else { return Vec::new() };
        let mut all: Vec<(String, i64)> = c
            .rows
            .iter()
            .filter(|(id, r)| r["session"] == id.as_str() && rank(r) > 1)
            .map(|(id, r)| (id.clone(), time(r, "updated")))
            .collect();
        all.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        all.truncate(most);
        all
    }

    /// The time a session's row of the computer shown has.
    pub(crate) fn updated(&self, session: &str) -> Option<i64> {
        held(&self.state).computer()?.rows.get(session).map(|r| time(r, "updated"))
    }

    /// Tells the page what changed. In the gate, so that the lines come in the order of the changes.
    fn tell(&self, core: &Core) {
        let lines = held(&self.state).changes(core.clock.now());
        for m in &lines {
            core.calls.page(m);
        }
    }
}

/// What the disk has of both sources, read once. To be called before the first line of the page's is taken; whoever needs
/// the list and is here calls it too.
pub async fn begin(core: &Arc<Core>) {
    let _gate = core.list.gate.lock().await;
    load(core).await;
}

/// In the gate.
async fn load(core: &Core) {
    let forgotten = core.keep.forgotten();
    {
        let mut s = held(&core.list.state);
        if s.loaded {
            forgotten.iter().for_each(|f| s.forget(f.as_deref()));
            return;
        }
    }
    let keep = &core.keep;
    // What cannot be read is not there: the sources tell it anew.
    // The computer the line goes to is the one shown: `paired.json` says which, and what was noted here counts only
    // where that file names none.
    let chosen = match crate::line::shown(core) {
        Some(id) => Some(id),
        None => keep.fact(CHOSEN).await.ok().flatten().filter(|c| !c.is_empty()),
    };
    let mut sources = Vec::new();
    let paired = crate::line::paired(core);
    for (id, read) in keep.sources().await.unwrap_or_default() {
        // A computer that was taken off this phone, whose kept rows a kill left behind: they are not shown, and go.
        if id != ARENA && paired.as_ref().is_some_and(|p| !p.contains(&id)) {
            let _ = keep.forget(Some(&id)).await;
            continue;
        }
        let rows = keep.rows(&id).await.unwrap_or_default();
        let rows = rows.into_iter().filter_map(|r| Some((r["id"].as_str()?.to_string(), r))).collect();
        sources.push((id, Source { rows, read, ..Source::default() }));
    }
    let seen = keep.seen().await.unwrap_or_default().into_iter().collect();
    let last = sources.iter().filter(|(id, _)| id != ARENA).max_by_key(|(_, s)| s.read).map(|(id, _)| id.clone());
    let shown = chosen.clone().or(last);
    let names = match &shown {
        Some(id) => keep.names(id).await.unwrap_or_default(),
        None => Vec::new(),
    };
    let names = {
        let mut s = held(&core.list.state);
        for (id, mut source) in sources {
            if id == ARENA {
                // Who works in a chat is known only while Arena says so.
                source.rows.values_mut().for_each(|r| r["held"] = Value::Null);
                s.arena = source;
            } else {
                s.computers.insert(id, source);
            }
        }
        (s.loaded, s.seen, s.chosen, s.shown) = (true, seen, chosen.is_some(), shown);
        let bare =
            |(was, row): (String, String)| Some((was.strip_prefix("c:")?.into(), row.strip_prefix("s:")?.into()));
        s.joined = names.into_iter().filter_map(bare).collect();
        s.join()
    };
    named(core, names).await;
}

/// The chats that are other rows' from now on, on the disk. In the gate, and before the page is told.
async fn named(core: &Core, names: Vec<(String, String)>) {
    let shown = held(&core.list.state).shown.clone();
    if let Some(id) = shown
        && !names.is_empty()
    {
        let _ = core.keep.joined(&id, names).await;
    }
}

/// The computer told rows (`phone_list`, asked for or by itself), or none is reachable any more (`computer_gone`).
pub async fn computer(core: &Arc<Core>, id: &str, m: &Value) {
    took(core, id, m, |_| true).await;
}

/// `still`: whether what was asked for is still wanted. The line may have given the list the same answer already, and a
/// change after it: then what stands is newer.
async fn took(core: &Arc<Core>, id: &str, m: &Value, still: impl Fn(&Source) -> bool) {
    if id.is_empty() || id == ARENA {
        return;
    }
    let _gate = core.list.gate.lock().await;
    load(core).await;
    let now = core.clock.now();
    let (rows, gone, names, chosen) = {
        let mut s = held(&core.list.state);
        let paired_now = !s.computers.contains_key(id);
        let source = s.computers.entry(id.to_string()).or_default();
        if !still(source) {
            return;
        }
        let (rows, gone) = source.take_in(m, now);
        // The one that answers is shown and stays it while it does, unless the person chose another. One that is new here
        // was paired just now, and that is a choice too.
        let other = s.shown.as_deref() != Some(id) && !s.computer().is_some_and(|c| c.here);
        let chosen = other && s.chosen && paired_now;
        if other && (!s.chosen || paired_now) {
            s.show(Some(id.to_string()));
        }
        (rows, gone, s.join(), chosen)
    };
    if chosen {
        let _ = core.keep.set_fact(CHOSEN, id).await;
    }
    // A copy that cannot be written is only not there the next time.
    let anew = m["part"] == "first" && m["after"].as_str().is_none_or(str::is_empty);
    let _ = core.keep.set_rows(id, anew, rows, gone).await;
    let _ = core.keep.set_read(id, now).await;
    named(core, names).await;
    core.list.tell(core);
    thread::fill(core);
}

pub async fn computer_gone(core: &Arc<Core>, id: &str) {
    let _gate = core.list.gate.lock().await;
    load(core).await;
    if let Some(c) = held(&core.list.state).computers.get_mut(id) {
        c.away();
    }
    core.list.tell(core);
}

/// Arena told its chats: all of them (`anew`), or those that changed.
pub async fn arena(core: &Arc<Core>, anew: bool, chats: Vec<Chat>, gone: Vec<String>) {
    let _gate = core.list.gate.lock().await;
    load(core).await;
    let now = core.clock.now();
    let rows: Vec<Value> = chats
        .into_iter()
        .filter(|c| !c.id.is_empty())
        .map(|c| {
            json!({"id": c.id, "title": c.title, "updated": c.updated, "last": c.last, "first": c.first,
                "held": c.held})
        })
        .collect();
    {
        let mut s = held(&core.list.state);
        if anew {
            s.arena.rows.clear();
        }
        for id in &gone {
            s.arena.rows.remove(id);
        }
        for r in &rows {
            if let Some(id) = r["id"].as_str() {
                s.arena.rows.insert(id.to_string(), r.clone());
            }
        }
        (s.arena.here, s.arena.read) = (true, now);
    }
    let _ = core.keep.set_rows(ARENA, anew, rows, gone).await;
    let _ = core.keep.set_read(ARENA, now).await;
    core.list.tell(core);
}

pub async fn arena_gone(core: &Arc<Core>) {
    let _gate = core.list.gate.lock().await;
    load(core).await;
    held(&core.list.state).arena.away();
    core.list.tell(core);
}

/// Another of the paired computers shown. The line dials [`List::shown`] after it.
pub async fn show(core: &Arc<Core>, id: &str) {
    let _gate = core.list.gate.lock().await;
    load(core).await;
    let names: HashMap<String, String> = core
        .keep
        .names(id)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(was, row)| Some((was.strip_prefix("c:")?.to_string(), row.strip_prefix("s:")?.to_string())))
        .collect();
    let names = {
        let mut s = held(&core.list.state);
        s.chosen = true;
        if s.shown.as_deref() != Some(id) {
            s.show(Some(id.to_string()));
            s.joined = names;
        }
        s.join()
    };
    if core.keep.set_fact(CHOSEN, id).await.is_err() {
        core.note(&json!({"type": "page_computer"}), words::NOT_KEPT);
    }
    let _ = core.keep.joined(id, names).await;
    core.list.tell(core);
}

/// "Forget": everything of a computer (by its id), of Arena (`arena`), or everything, off the disk and off the screen. To
/// be called when the line to it is closed, else it tells its rows once more. What `Keep::forget` alone takes off the disk
/// goes off the screen with the next thing that happens to the list.
pub async fn forget(core: &Arc<Core>, source: Option<&str>) {
    let _gate = core.list.gate.lock().await;
    load(core).await;
    if core.keep.forget(source).await.is_err() {
        core.note(&json!({"type": "shell_forget"}), words_of::NOT_FORGOTTEN);
    }
    load(core).await;
    core.list.tell(core);
}

/// Asks the computer, by the line.
pub(crate) async fn ask(core: &Core, m: Value) -> Result<Value, LineError> {
    #[cfg(test)]
    if let Some(line) = held(&core.list.line).as_mut() {
        return line(&m);
    }
    core.line.ask(m).await
}

pub async fn page(core: &Arc<Core>, m: &Value) {
    let text = |k: &str| m[k].as_str().unwrap_or("");
    begin(core).await;
    match text("type") {
        "phone_list" if text("after").is_empty() => {
            {
                let _gate = core.list.gate.lock().await;
                let m = held(&core.list.state).next("first", &m["n"], false, core.clock.now());
                core.calls.page(&m);
            }
            core.run(look(core.clone()));
        }
        "phone_list" => core.run(next(core.clone(), m["n"].clone())),
        "phone_find" => core.run(find(core.clone(), m.clone())),
        "page_draft" => {
            if core.keep.set_draft(text("row"), text("text")).await.is_err() {
                core.note(m, words::NOT_KEPT);
            }
        }
        "page_seen" => seen(core, text("row")).await,
        "page_computer" => show(core, text("id")).await,
        _ => core.note(m, words::NOT_YET),
    }
}

async fn seen(core: &Arc<Core>, row: &str) {
    let _gate = core.list.gate.lock().await;
    let at = {
        let mut s = held(&core.list.state);
        let row = s.now(row).into_owned();
        let Some(at) = s.said(&row).filter(|r| rank(r) == WRONG).map(failed_at) else { return };
        s.seen.insert(row.clone(), at);
        (row, at)
    };
    let _ = core.keep.set_seen(&at.0, at.1).await;
    core.list.tell(core);
}

/// Pulled down, or opened: both sources asked anew. What they say comes to the page as changes.
async fn look(core: Arc<Core>) {
    if core.list.looking.swap(true, Ordering::SeqCst) {
        return;
    }
    let asked = {
        let s = held(&core.list.state);
        s.shown.clone().zip(s.computer().filter(|c| c.here).map(|c| c.times))
    };
    if let Some((id, times)) = asked
        && let Ok(Ok(m)) = tokio::time::timeout(LOOK, ask(&core, json!({"type": "phone_list"}))).await
    {
        took(&core, &id, &m, |s| s.times == times).await;
    }
    // Why Arena did not answer is Arena's to say.
    let _ = tokio::time::timeout(LOOK, crate::arena::chats::look(&core)).await;
    core.list.looking.store(false, Ordering::SeqCst);
}

/// The next rows: those that are here, and when they are few and the computer has more, after its next part.
async fn next(core: Arc<Core>, n: Value) {
    let mut sure = false;
    loop {
        let more = {
            let _gate = core.list.gate.lock().await;
            let mut s = held(&core.list.state);
            let more = s.computer().filter(|c| c.here && !sure).and_then(|c| c.after.clone());
            let here = s.view(core.clock.now()).iter().filter(|v| v.sure && !s.told.contains_key(&v.row)).count();
            match more.filter(|_| here < ROWS) {
                Some(after) => s.shown.clone().map(|id| (id, after)),
                None => {
                    let m = s.next("next", &n, sure, core.clock.now());
                    core.calls.page(&m);
                    return;
                }
            }
        };
        let Some((id, after)) = more else { return };
        let asked = tokio::time::timeout(LOOK, ask(&core, json!({"type": "phone_list", "after": after}))).await;
        match asked {
            // An answer that leads nowhere is not asked for again.
            Ok(Ok(m)) if m["after"] != after.as_str() => {
                took(&core, &id, &m, |s| s.after.as_deref() == Some(after.as_str())).await;
            }
            _ => sure = true,
        }
    }
}

// ---- the search ----

/// Where a search on this phone goes on: `kept` in all that is here, `arena` in the chats that are Arena's alone; `t` in
/// the titles, `x` in the texts; from this one on.
struct Mark {
    arena: bool,
    texts: bool,
    from: usize,
}

impl Mark {
    fn read(after: &str) -> Option<Mark> {
        let (whose, rest) = after.split_once(':')?;
        let arena = match whose {
            "arena" => true,
            "kept" => false,
            _ => return None,
        };
        let texts = match rest.get(..1)? {
            "x" => true,
            "t" => false,
            _ => return None,
        };
        Some(Mark { arena, texts, from: rest[1..].parse().ok()? })
    }

    fn text(&self) -> String {
        let (whose, what) = (if self.arena { "arena" } else { "kept" }, if self.texts { "x" } else { "t" });
        format!("{whose}:{what}{}", self.from)
    }
}

async fn find(core: Arc<Core>, m: Value) {
    let words = m["words"].as_str().unwrap_or("").to_string();
    let after = m["after"].as_str().filter(|a| !a.is_empty());
    let mut told = json!({"type": "phone_find", "n": m["n"], "words": words, "way": "computer"});
    let mark = after.and_then(Mark::read);
    let here = held(&core.list.state).computer().is_some_and(|c| c.here);
    if mark.is_none() && here {
        let mut q = json!({"type": "phone_find", "words": words});
        if let Some(a) = after {
            q["after"] = json!(a);
        }
        let found = ask(&core, q).await.unwrap_or_else(|_| json!({"error": ""}));
        let mut hits: Vec<Value> = found["hits"].as_array().into_iter().flatten().filter_map(of_computer).collect();
        // What it found before a fault stands, and why there is no more of it is said with it.
        if found["error"].is_null() || !hits.is_empty() {
            told["error"] = found["error"].clone();
            told["after"] = found["after"].clone();
            if found["after"].as_str().is_none_or(str::is_empty) {
                // The computer does not look into the chats that are in Arena alone.
                let mark = Mark { arena: true, texts: false, from: 0 };
                if hits.len() < ROWS {
                    let (more, next) = local(&core, &words, mark, ROWS - hits.len()).await;
                    hits.extend(more);
                    told["after"] = json!(next.map(|n| n.text()));
                } else {
                    told["after"] = json!(mark.text());
                }
            }
            told["hits"] = json!(hits);
            return core.calls.page(&told);
        }
    }
    // The computer may have begun and gone away: what it had found stands, and this phone begins with its own.
    let begins = mark.is_none();
    let mark = mark.unwrap_or(Mark { arena: false, texts: false, from: 0 });
    if !mark.arena {
        told["way"] = json!("kept");
        if begins {
            told["error"] = json!(words_of::ONLY_KEPT);
        }
    }
    let (hits, next) = local(&core, &words, mark, ROWS).await;
    (told["hits"], told["after"]) = (json!(hits), json!(next.map(|n| n.text())));
    core.calls.page(&told);
}

/// A hit of the computer's: the page opens it by its turn.
fn of_computer(hit: &Value) -> Option<Value> {
    let mut m = json!({"row": row_of_session(hit["session"].as_str()?)});
    for k in ["title", "folder", "text", "at"] {
        m[k] = hit[k].clone();
    }
    m["before"] = json!(hit["turn"].as_i64().map(|t| (t + 1).to_string()));
    Some(m)
}

/// Looks on this phone: the titles and folders of the list first, then the kept texts.
async fn local(core: &Core, words: &str, mut mark: Mark, most: usize) -> (Vec<Value>, Option<Mark>) {
    let mut hits = Vec::new();
    let wanted: Vec<String> = words.to_lowercase().split_whitespace().map(str::to_string).collect();
    if wanted.is_empty() {
        return (hits, None);
    }
    let (view, sources) = {
        let s = held(&core.list.state);
        let mut sources = vec![ARENA.to_string()];
        sources.extend(s.shown.clone().filter(|_| !mark.arena));
        (s.view(core.clock.now()), sources)
    };
    if !mark.texts {
        let found = view.iter().filter(|v| {
            let text = |k: &str| v.said[k].as_str().unwrap_or("").to_lowercase();
            let all = format!("{} {}", text("title"), text("folder"));
            (!mark.arena || v.row.starts_with("c:")) && wanted.iter().all(|w| all.contains(w))
        });
        for v in found.skip(mark.from) {
            if hits.len() == most {
                return (hits, Some(Mark { from: mark.from + most, ..mark }));
            }
            let text = v.said["first"].as_str().or(v.said["title"].as_str()).unwrap_or("");
            hits.push(json!({"row": v.row, "title": v.said["title"], "folder": v.said["folder"], "text": text,
                "at": v.updated}));
        }
        mark = Mark { texts: true, from: 0, ..mark };
    }
    let heads: HashMap<&str, &Value> = view.iter().map(|v| (v.row.as_str(), &v.said)).collect();
    loop {
        let found = core.keep.search(words, mark.from, Some(sources.clone())).await.unwrap_or_default();
        let last = found.len() < FOUND;
        for f in found {
            if hits.len() == most {
                return (hits, Some(mark));
            }
            mark.from += 1;
            // A session that is in Arena too was looked into by the computer.
            if mark.arena && !f.hit.row.starts_with("c:") {
                continue;
            }
            let head = heads.get(f.hit.row.as_str()).copied().unwrap_or(&f.facts);
            hits.push(json!({
                "row": f.hit.row, "title": head["title"].as_str().unwrap_or(""), "folder": head["folder"],
                "text": f.hit.text, "at": head["updated"],
                "before": turn_of(f.hit.seq).map_or_else(|| thread::kept_before(f.hit.seq + 1), |t| (t + 1).to_string()),
            }));
        }
        if last {
            return (hits, None);
        }
    }
}

/// A core without an engine, for the tests of the lists: its page's lines written down.
#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod stand_in {
    use std::path::Path;
    use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, OnceLock, Weak};
    use std::time::{Duration, Instant};

    use serde_json::{Value, json};

    use crate::line::LineError;
    use crate::thread::Page;
    use crate::{Calls, Clock, Core, Folder, Keep, Key, Setup, Shell, held};

    /// The computer, as the line asks it.
    pub type Line = Box<dyn FnMut(&Value) -> Result<Value, LineError> + Send>;
    /// Arena's thread of a chat, before a word of its own; none: it did not give it.
    pub type Chats = Box<dyn FnMut(&str, Option<&str>) -> Option<Page> + Send>;

    #[derive(Default)]
    struct Seen(Mutex<Vec<Value>>);

    impl Shell for Seen {
        fn to_page(&self, lines: &str) {
            held(&self.0).extend(lines.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()));
        }
        fn to_shell(&self, _: &str) {}
        fn sign(&self, _: u64, _: Key, _: u64, _: &[u8]) {}
        fn wrap(&self, _: u64, _: bool, _: &[u8]) {}
    }

    /// A clock that says what the test says.
    #[derive(Default)]
    pub struct Hand(AtomicI64);

    impl Clock for Hand {
        fn now(&self) -> i64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    pub struct Phone {
        pub core: Arc<Core>,
        pub clock: Arc<Hand>,
        seen: Arc<Seen>,
        marks: AtomicU64,
    }

    impl Phone {
        /// The app started on `folder`, at `now`.
        pub fn start(folder: &Path, now: i64) -> Phone {
            let seen = Arc::new(Seen::default());
            let clock = Arc::new(Hand(AtomicI64::new(now)));
            let setup = json!({"folder": folder, "name": "Pixel 8", "app": "2.13.0"});
            let setup: Setup = serde_json::from_value(setup).unwrap();
            let folder = Folder::new(setup.folder.clone());
            let core = Arc::new(Core {
                setup,
                keep: Keep::start(folder.kept(), || {}).unwrap(),
                folder,
                clock: clock.clone(),
                calls: Calls::start(seen.clone(), || {}),
                line: Default::default(),
                list: Default::default(),
                arena: Default::default(),
                runtime: tokio::runtime::Handle::current(),
                inner: Weak::new(),
                roots: OnceLock::new(),
                dropped: AtomicU64::new(0),
            });
            Phone { core, clock, seen, marks: AtomicU64::new(0) }
        }

        pub fn at(&self, now: i64) {
            self.clock.0.store(now, Ordering::SeqCst);
        }

        /// The first line for the page `is` holds for, waited for, and taken with all before it.
        pub async fn page(&self, is: impl Fn(&Value) -> bool) -> Value {
            let until = Instant::now() + Duration::from_secs(30);
            loop {
                {
                    let mut seen = held(&self.seen.0);
                    if let Some(at) = seen.iter().position(&is) {
                        return seen.drain(..=at).next_back().unwrap();
                    }
                    assert!(Instant::now() < until, "it did not come: {seen:?}");
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }

        /// Every line for the page that was said until now and not taken.
        pub async fn told(&self) -> Vec<Value> {
            let mark = format!("mark {}", self.marks.fetch_add(1, Ordering::SeqCst));
            self.core.calls.page(&json!({"type": "app_words", "text": mark}));
            let until = Instant::now() + Duration::from_secs(30);
            loop {
                {
                    let mut seen = held(&self.seen.0);
                    if let Some(at) = seen.iter().position(|m| m["text"] == mark.as_str()) {
                        let mut all: Vec<Value> = seen.drain(..=at).collect();
                        all.pop();
                        return all;
                    }
                    assert!(Instant::now() < until, "the mark did not come");
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }
    }

    impl Drop for Phone {
        fn drop(&mut self) {
            self.core.calls.stop();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::stand_in::Phone;
    use super::*;

    const PC: &str = "f9c02884";

    fn session(id: &str, updated: i64, chat: Option<&str>) -> Value {
        json!({"id": id, "session": id, "kind": "chat", "state": "idle", "title": format!("Session {id}"),
            "folder": "/home/sara/shop", "updated": updated, "chat": chat, "upto": chat.map(|_| "5"),
            "open": "window", "follow": true, "write": true})
    }

    fn first(rows: &[Value]) -> Value {
        json!({"type": "phone_list", "part": "first", "rows": rows, "at": 1})
    }

    fn change(rows: &[Value], gone: &[&str]) -> Value {
        json!({"type": "phone_list", "part": "change", "rows": rows, "gone": gone, "at": 1})
    }

    fn chat(id: &str, updated: i64) -> Chat {
        Chat {
            id: id.into(),
            title: format!("Chat {id}"),
            updated,
            last: Some("5".into()),
            first: Some("Drei.".into()),
            held: None,
        }
    }

    async fn asked(p: &Phone, m: Value) -> Value {
        page(&p.core, &m).await;
        p.page(|l| l["type"] == m["type"] && l["n"] == m["n"]).await
    }

    fn names(m: &Value) -> Vec<&str> {
        m["rows"].as_array().unwrap().iter().map(|r| r["row"].as_str().unwrap()).collect()
    }

    fn row<'a>(m: &'a Value, name: &str) -> &'a Value {
        m["rows"].as_array().unwrap().iter().find(|r| r["row"] == name).unwrap_or_else(|| panic!("no {name} in {m}"))
    }

    // ---- the rules of safety ----

    /// No way is named that does not answer now: what the person does with a row would be lost, or go astray.
    #[tokio::test]
    async fn a_way_is_named_only_while_it_answers() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        let c = &p.core;
        assert_eq!(c.list.goes("s:1"), None);
        computer(c, PC, &first(&[session("1", 9, Some("7")), session("2", 8, None)])).await;
        arena(c, true, vec![chat("7", 9), chat("8", 5)], vec![]).await;
        let goes = |row: &str| c.list.goes(row);
        let to = |s: &str| Some(Goes::Computer { session: s.into() });
        let through = |s: &str| Some(Goes::Arena { chat: s.into() });
        assert_eq!((goes("s:1"), goes("s:2"), goes("c:8")), (to("1"), to("2"), through("8")));
        computer_gone(c, PC).await;
        assert_eq!((goes("s:1"), goes("s:2"), goes("c:8")), (through("7"), Some(Goes::Kept), through("8")));
        arena_gone(c).await;
        assert_eq!((goes("s:1"), goes("s:2"), goes("c:8")), (Some(Goes::Kept), Some(Goes::Kept), Some(Goes::Kept)));
        computer(c, PC, &change(&[], &[])).await;
        assert_eq!((goes("s:1"), goes("c:8")), (to("1"), Some(Goes::Kept)));
        for none in ["", "s:", "c:", "x", "j:nobody"] {
            assert_eq!(goes(none), None, "{none:?}");
        }
        // A session of the chat that nobody knows here, with the computer away: no such row.
        computer_gone(c, PC).await;
        assert_eq!((goes("s:99"), goes("c:99")), (None, None));
    }

    /// Another computer that goes takes nothing of the one that is shown.
    #[tokio::test]
    async fn another_computers_going_does_not_take_the_shown_one_away() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        computer(&p.core, PC, &first(&[session("1", 9, None)])).await;
        computer_gone(&p.core, "another").await;
        assert_eq!(p.core.list.goes("s:1"), Some(Goes::Computer { session: "1".into() }));
    }

    #[tokio::test]
    async fn a_chat_on_both_sides_is_one_row_with_one_name() {
        let dir = tempfile::tempdir().unwrap();
        {
            let p = Phone::start(dir.path(), 1000);
            computer(&p.core, PC, &first(&[session("1", 9, Some("7"))])).await;
            arena(&p.core, true, vec![chat("7", 12)], vec![]).await;
            let list = asked(&p, json!({"type": "phone_list", "n": 1})).await;
            assert_eq!((names(&list), &row(&list, "s:1")["way"]), (vec!["s:1"], &json!("computer")));
            assert_eq!(p.core.list.row_of("7"), "s:1");
            computer_gone(&p.core, PC).await;
            let told = p.page(|m| m["part"] == "change").await;
            assert_eq!((names(&told), &row(&told, "s:1")["way"]), (vec!["s:1"], &json!("arena")));
            assert!(told["gone"].as_array().is_none_or(Vec::is_empty), "{told}");
        }
        // After a start, before the computer or Arena has said a word.
        let p = Phone::start(dir.path(), 2000);
        let list = asked(&p, json!({"type": "phone_list", "n": 2})).await;
        assert_eq!((names(&list), &row(&list, "s:1")["way"]), (vec!["s:1"], &json!("kept")));
        assert_eq!((p.core.list.row_of("7"), p.core.list.goes("s:1")), ("s:1".into(), Some(Goes::Kept)));
        assert_eq!((&list["old"], &list["at"]), (&json!(true), &json!(1000)));
        arena(&p.core, true, vec![chat("7", 12)], vec![]).await;
        assert_eq!(p.core.list.goes("s:1"), Some(Goes::Arena { chat: "7".into() }));
    }

    /// The chat of Arena's that gets a session: the row says its old name, what the person wrote is under the new one, and
    /// both names lead to it.
    #[tokio::test]
    async fn a_chat_that_gets_a_session_takes_what_was_written_along() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        arena(&p.core, true, vec![chat("7", 9)], vec![]).await;
        assert_eq!(names(&asked(&p, json!({"type": "phone_list", "n": 1})).await), ["c:7"]);
        page(&p.core, &json!({"type": "page_draft", "row": "c:7", "text": "halb"})).await;
        computer(&p.core, PC, &first(&[session("1", 9, Some("7"))])).await;
        let told = p.page(|m| m["part"] == "change").await;
        assert_eq!((names(&told), &told["gone"]), (vec!["s:1"], &json!(["c:7"])));
        assert_eq!(row(&told, "s:1")["was"], "c:7");
        assert_eq!(p.core.keep.draft("s:1").await.unwrap().as_deref(), Some("halb"));
        // A line that was on its way under the old name.
        page(&p.core, &json!({"type": "page_draft", "row": "c:7", "text": "halb und halb"})).await;
        assert_eq!(p.core.keep.draft("s:1").await.unwrap().as_deref(), Some("halb und halb"));
        assert_eq!(p.core.list.goes("c:7"), Some(Goes::Computer { session: "1".into() }));
    }

    // ---- what is shown ----

    fn with(mut row: Value, fields: Value) -> Value {
        for (k, v) in fields.as_object().unwrap() {
            row[k] = v.clone();
        }
        row
    }

    fn state(id: &str, updated: i64, state: &str) -> Value {
        with(session(id, updated, None), json!({"state": state}))
    }

    fn part(part: &str, rows: &[Value], after: Option<&str>) -> Value {
        json!({"type": "phone_list", "part": part, "rows": rows, "after": after, "at": 1})
    }

    /// The computer answers with these, one after the other, and then not any more.
    fn answers(p: &Phone, mut with: Vec<Result<Value, LineError>>) {
        with.reverse();
        *held(&p.core.list.line) = Some(Box::new(move |m| {
            // The list asked for anew and the threads fetched, beside what the test is about.
            if m["type"] != "phone_find" && m["after"].is_null() {
                return Err(LineError::Away);
            }
            with.pop().unwrap_or(Err(LineError::Away))
        }));
    }

    #[tokio::test]
    async fn what_waits_comes_first_then_what_works_then_what_failed_then_the_newest() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        let rows = [
            state("old", 1, "done"),
            state("new", 9, "stopped"),
            state("fails", 3, "failed"),
            state("works", 4, "working"),
            state("waits", 2, "waiting"),
            with(state("task", 8, "done"), json!({"id": "task:x", "session": "new", "kind": "task"})),
        ];
        computer(&p.core, PC, &first(&rows)).await;
        arena(&p.core, true, vec![chat("7", 5)], vec![]).await;
        let list = asked(&p, json!({"type": "phone_list", "n": 1})).await;
        assert_eq!(names(&list), ["s:waits", "s:works", "s:fails", "s:new", "j:task:x", "c:7", "s:old"]);
        assert_eq!((&list["part"], &list["at"], list.get("old")), (&json!("first"), &json!(1000), None));
        // Looked at once, it is a row like the others, and so it is after a start.
        page(&p.core, &json!({"type": "page_seen", "row": "s:fails"})).await;
        page(&p.core, &json!({"type": "page_seen", "row": "s:waits"})).await;
        let list = asked(&p, json!({"type": "phone_list", "n": 2})).await;
        assert_eq!(names(&list), ["s:waits", "s:works", "s:new", "j:task:x", "c:7", "s:fails", "s:old"]);
        drop(p);
        let p = Phone::start(dir.path(), 2000);
        let list = asked(&p, json!({"type": "phone_list", "n": 3})).await;
        assert_eq!(names(&list)[5], "s:fails");
        // It failed once more.
        computer(&p.core, PC, &change(&[state("fails", 11, "failed")], &[])).await;
        let list = asked(&p, json!({"type": "phone_list", "n": 4})).await;
        assert_eq!(names(&list)[2], "s:fails");
        // The task's row leads to the session it runs in.
        assert_eq!(p.core.list.goes("j:task:x"), Some(Goes::Computer { session: "new".into() }));
    }

    /// The example lines of the protocol, in the order they would come.
    #[tokio::test]
    async fn the_examples_of_the_protocol_make_the_list() {
        const CHAT: &str = "0b8f6f0e-5a3c-4a53-9a63-2f1f0c0c9d11";
        let text = include_str!("../../ca-cli/tests/fixtures/phone/phone_list.jsonl");
        let told: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|l| l["way"] == "computer>phone")
            .map(|l| l["m"].clone())
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        arena(&p.core, true, vec![Chat { last: Some("5513".into()), ..chat(CHAT, 1_798_230_700_000) }], vec![]).await;
        for m in &told {
            computer(&p.core, PC, m).await;
        }
        let list = asked(&p, json!({"type": "phone_list", "n": 1})).await;
        // The change names neither the chat nor its last message: the row is still both sides'.
        assert_eq!(names(&list), ["s:7f3a9c1e", "j:schedule:nightly:20261225-0300"]);
        let r = &list["rows"][0];
        assert_eq!((&r["state"], &r["now"], r.get("ask")), (&json!("working"), &json!("Runs npm test"), None));
        // Arena knows a newer message of it: the later time.
        assert_eq!(r["updated"], 1_798_230_700_000i64);
        for m in p.told().await.iter().chain([&list]) {
            assert!(crate::wire::shape::read(crate::wire::names::Way::EngineToPage, m).is_ok(), "{m}");
        }
    }

    #[tokio::test]
    async fn a_row_through_arena_says_what_arena_knows() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        let rows = [
            with(session("1", 9, Some("7")), json!({"state": "working", "now": "Runs npm test"})),
            session("2", 8, None),
        ];
        computer(&p.core, PC, &first(&rows)).await;
        arena(&p.core, true, vec![chat("7", 9), chat("8", 5)], vec![]).await;
        computer_gone(&p.core, PC).await;
        let list = asked(&p, json!({"type": "phone_list", "n": 1})).await;
        // It is not said to work when nobody says so any more, nor to be open.
        let one = row(&list, "s:1");
        assert_eq!((&one["way"], &one["state"], &one["write"]), (&json!("arena"), &json!("idle"), &json!(true)));
        assert_eq!((&one["title"], one.get("now"), one.get("open")), (&json!("Chat 7"), None, None));
        let two = row(&list, "s:2");
        assert_eq!((&two["way"], &two["write"], &two["follow"]), (&json!("kept"), &json!(false), &json!(false)));
        assert_eq!(two["why"], words_of::ON_THE_COMPUTER);
        assert_eq!(list.get("old"), None);
        // Another program is in it: the box is closed.
        let held = Chat { held: Some("SHOP-PC".into()), ..chat("7", 9) };
        arena(&p.core, false, vec![held], vec![]).await;
        let told = p.page(|m| m["part"] == "change").await;
        let one = row(&told, "s:1");
        assert_eq!((&one["write"], &one["why"]), (&json!(false), &json!("SHOP-PC works in this chat.")));
        assert_eq!(told["rows"].as_array().unwrap().len(), 1);
        p.at(5000);
        arena_gone(&p.core).await;
        let told = p.page(|m| m["part"] == "change").await;
        assert_eq!((&told["old"], &told["at"]), (&json!(true), &json!(1000)));
        assert_eq!(names(&told), ["s:1", "c:8"]);
        assert_eq!(row(&told, "s:1")["why"], words_of::BOTH_AWAY);
        assert_eq!(row(&told, "c:8")["why"], words_of::ARENA_AWAY);
    }

    // ---- told in parts ----

    #[tokio::test]
    async fn a_long_list_is_told_in_parts_and_no_row_twice_or_never() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        let chats: Vec<Chat> = (0..230).map(|n| chat(&format!("{n:03}"), 1000 - n)).collect();
        arena(&p.core, true, chats, vec![]).await;
        let list = asked(&p, json!({"type": "phone_list", "n": 1})).await;
        assert_eq!((names(&list).len(), names(&list)[99]), (100, "c:099"));
        // One moves up between two parts, and one the page does not have yet changes.
        arena(&p.core, false, vec![chat("150", 2000), chat("200", 799)], vec![]).await;
        let told = p.page(|m| m["part"] == "change").await;
        assert_eq!(names(&told), ["c:150"]);
        let two = asked(&p, json!({"type": "phone_list", "n": 2, "after": list["after"]})).await;
        assert_eq!((names(&two).len(), names(&two)[0]), (100, "c:100"));
        let three = asked(&p, json!({"type": "phone_list", "n": 3, "after": two["after"]})).await;
        assert_eq!((names(&three).len(), three.get("after")), (29, None));
        let mut all: Vec<&str> = [&list, &told, &two, &three].into_iter().flat_map(names).collect();
        all.sort_unstable();
        let count = all.len();
        all.dedup();
        assert_eq!((count, all.len()), (230, 230));
        // What the page has all of, it is told every change of.
        arena(&p.core, false, vec![chat("new", 1)], vec!["000".into()]).await;
        let told = p.page(|m| m["part"] == "change").await;
        assert_eq!((names(&told), &told["gone"]), (vec!["c:new"], &json!(["c:000"])));
        // Nothing changed: nothing is told.
        arena(&p.core, false, vec![chat("new", 1)], vec![]).await;
        assert_eq!(p.told().await, Vec::<Value>::new());
    }

    /// Rows older than what the computer told of so far would stand where its own come later.
    #[tokio::test]
    async fn the_computers_next_part_is_asked_for_before_older_rows_are_shown() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        arena(&p.core, true, vec![chat("7", 95), chat("8", 50)], vec![]).await;
        let rows = [state("waits", 3, "waiting"), session("1", 100, None), session("2", 90, None)];
        computer(&p.core, PC, &part("first", &rows, Some("90:2"))).await;
        let list = asked(&p, json!({"type": "phone_list", "n": 1})).await;
        assert_eq!(names(&list), ["s:waits", "s:1", "c:7", "s:2"]);
        assert!(list["after"].is_string());
        answers(
            &p,
            vec![
                Ok(part("next", &[session("3", 80, None), session("4", 40, None)], Some("40:4"))),
                Ok(part("next", &[session("5", 30, None)], None)),
            ],
        );
        let two = asked(&p, json!({"type": "phone_list", "n": 2, "after": list["after"]})).await;
        assert_eq!((names(&two), two.get("after")), (vec!["s:3", "c:8", "s:4", "s:5"], None));
        // The last part named no row that waits, as the first one had: it is still there.
        assert_eq!(p.core.list.goes("s:waits"), Some(Goes::Computer { session: "waits".into() }));
        let list = asked(&p, json!({"type": "phone_list", "n": 3})).await;
        assert_eq!(names(&list).len(), 8);
    }

    #[tokio::test]
    async fn a_part_the_computer_does_not_give_is_not_asked_for_without_end() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        arena(&p.core, true, vec![chat("8", 50)], vec![]).await;
        computer(&p.core, PC, &part("first", &[session("1", 100, None)], Some("100:1"))).await;
        let list = asked(&p, json!({"type": "phone_list", "n": 1})).await;
        assert_eq!(names(&list), ["s:1"]);
        // It does not answer: what is here is shown, and then it is over.
        let two = asked(&p, json!({"type": "phone_list", "n": 2, "after": list["after"]})).await;
        assert_eq!(names(&two), ["c:8"]);
        let three = asked(&p, json!({"type": "phone_list", "n": 3, "after": "2"})).await;
        assert_eq!((names(&three).len(), three.get("after")), (0, None));
        // One that leads nowhere is not followed.
        *held(&p.core.list.line) = Some(Box::new(|_| Ok(part("next", &[], Some("100:1")))));
        asked(&p, json!({"type": "phone_list", "n": 4, "after": "2"})).await;
    }

    /// What the last list had and this one has not: gone when this one would have named it, else kept as it was.
    #[tokio::test]
    async fn a_new_first_part_takes_away_only_what_it_would_have_named() {
        let dir = tempfile::tempdir().unwrap();
        {
            let p = Phone::start(dir.path(), 1000);
            let rows =
                [state("w", 5, "waiting"), session("a", 100, None), session("b", 90, None), session("c", 20, None)];
            computer(&p.core, PC, &first(&rows)).await;
        }
        let p = Phone::start(dir.path(), 2000);
        computer(&p.core, PC, &part("first", &[session("a", 100, None), session("d", 50, None)], Some("50:d"))).await;
        computer_gone(&p.core, PC).await;
        let list = asked(&p, json!({"type": "phone_list", "n": 1})).await;
        assert_eq!(names(&list), ["s:a", "s:d", "s:c", "s:w"]);
        assert_eq!(row(&list, "s:w")["state"], "idle");
        assert_eq!(p.core.keep.rows(PC).await.unwrap().len(), 4);
    }

    /// One that failed long ago stands where its time puts it, at the computer and here: it does not come to the top when
    /// the person reads back to it, and a part that ends with it does not hide the others.
    #[tokio::test]
    async fn what_failed_long_ago_is_not_under_what_waits_for_the_person() {
        const DAY: i64 = 24 * 3600 * 1000;
        let now = 100 * DAY;
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), now);
        let rows = [
            state("late", now - DAY, "failed"),
            session("a", now - 2 * DAY, None),
            state("long ago", now - 20 * DAY, "interrupted"),
        ];
        computer(&p.core, PC, &part("first", &rows, Some("x"))).await;
        let list = asked(&p, json!({"type": "phone_list", "n": 1})).await;
        assert_eq!(names(&list), ["s:late", "s:a", "s:long ago"]);
        answers(
            &p,
            vec![
                Ok(part("next", &[state("older", now - 30 * DAY, "failed")], Some("y"))),
                Ok(part("next", &[session("b", now - 40 * DAY, None)], None)),
            ],
        );
        let two = asked(&p, json!({"type": "phone_list", "n": 2, "after": list["after"]})).await;
        assert_eq!((names(&two), two.get("after")), (vec!["s:older", "s:b"], None));
        // The list anew does not name it, and it is not said to be well for that.
        computer(&p.core, PC, &part("first", &rows[..2], Some("x"))).await;
        let list = asked(&p, json!({"type": "phone_list", "n": 3, "after": null})).await;
        assert_eq!(names(&list), ["s:late", "s:a"]);
        computer_gone(&p.core, PC).await;
        let list = asked(&p, json!({"type": "phone_list", "n": 4})).await;
        assert_eq!(row(&list, "s:older")["state"], "failed");
    }

    #[tokio::test]
    async fn the_first_rows_of_all_come_as_a_change_and_not_all_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        let empty = asked(&p, json!({"type": "phone_list", "n": 1})).await;
        assert_eq!((names(&empty).len(), empty.get("old"), empty.get("after")), (0, None, None));
        arena(&p.core, true, (0..250).map(|n| chat(&format!("{n:03}"), 1000 - n)).collect(), vec![]).await;
        let told = p.told().await;
        assert_eq!((told.len(), names(&told[0]).len()), (1, 100));
        let two = asked(&p, json!({"type": "phone_list", "n": 2, "after": told[0]["after"]})).await;
        assert_eq!((names(&two).len(), names(&two)[0]), (100, "c:100"));
    }

    // ---- several computers, and forgetting ----

    #[tokio::test]
    async fn one_computer_is_shown_and_the_person_chooses_which() {
        let dir = tempfile::tempdir().unwrap();
        {
            let p = Phone::start(dir.path(), 1000);
            computer(&p.core, PC, &first(&[session("1", 9, Some("7"))])).await;
            computer(&p.core, "bb22", &first(&[session("2", 9, Some("7"))])).await;
            arena(&p.core, true, vec![chat("7", 9)], vec![]).await;
            assert_eq!(p.core.list.shown().as_deref(), Some(PC));
            let list = asked(&p, json!({"type": "phone_list", "n": 1})).await;
            assert_eq!(names(&list), ["s:1"]);
            page(&p.core, &json!({"type": "page_computer", "id": "bb22"})).await;
            let list = p.page(|m| m["part"] == "first").await;
            assert_eq!((names(&list), p.core.list.row_of("7")), (vec!["s:2"], "s:2".into()));
            // The one that is not shown says something: nothing of it is on the screen.
            computer(&p.core, PC, &change(&[session("3", 10, None)], &[])).await;
            assert_eq!(p.told().await, Vec::<Value>::new());
        }
        let p = Phone::start(dir.path(), 2000);
        begin(&p.core).await;
        computer(&p.core, PC, &change(&[], &[])).await;
        assert_eq!(p.core.list.shown().as_deref(), Some("bb22"), "the person's choice stays");
        // One that was never here was paired just now: that is what the person looks at, and so after a start.
        computer_gone(&p.core, PC).await;
        computer(&p.core, "cc33", &first(&[session("9", 9, None)])).await;
        assert_eq!(p.core.list.shown().as_deref(), Some("cc33"));
        drop(p);
        let p = Phone::start(dir.path(), 3000);
        begin(&p.core).await;
        assert_eq!(p.core.list.shown().as_deref(), Some("cc33"));
    }

    #[tokio::test]
    async fn what_is_forgotten_goes_off_the_screen_too() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        computer(&p.core, PC, &first(&[session("1", 9, Some("7")), session("2", 8, None)])).await;
        arena(&p.core, true, vec![chat("7", 9)], vec![]).await;
        asked(&p, json!({"type": "phone_list", "n": 1})).await;
        forget(&p.core, Some(PC)).await;
        let list = p.page(|m| m["part"] == "first").await;
        assert_eq!((names(&list), p.core.list.shown()), (vec!["c:7"], None));
        // Taken off the disk by another part of the app: nothing of it is shown again.
        p.core.keep.forget(Some(ARENA)).await.unwrap();
        let list = asked(&p, json!({"type": "phone_list", "n": 2})).await;
        assert_eq!((names(&list).len(), p.core.list.goes("c:7")), (0, None));
        arena(&p.core, true, vec![chat("7", 9)], vec![]).await;
        forget(&p.core, None).await;
        let list = p.page(|m| m["part"] == "first").await;
        assert_eq!((names(&list).len(), p.core.list.goes("c:7")), (0, None));
        drop(p);
        let p = Phone::start(dir.path(), 2000);
        let list = asked(&p, json!({"type": "phone_list", "n": 2})).await;
        assert_eq!(names(&list).len(), 0);
    }

    #[test]
    fn no_two_rows_have_one_name() {
        let long = |end: &str| json!({"id": format!("task:{}{end}", "é".repeat(60)), "session": "1"});
        let (a, b) = (name_of(PC, &long("ab")), name_of(PC, &long("cd")));
        assert!(a.len() <= 128 && a != b, "{a}");
        assert_eq!(name_of(PC, &json!({"id": "task:x", "session": "1"})), "j:task:x");
        assert_eq!(name_of(PC, &json!({"id": "1", "session": "1"})), "s:1");
        // Work that says no session is no session.
        assert_eq!(name_of(PC, &json!({"id": "1"})), "j:1");
    }

    // ---- the search ----

    #[tokio::test]
    async fn the_computer_is_asked_and_then_arenas_own_chats_are_looked_in_here() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        computer(&p.core, PC, &first(&[session("1", 9, None)])).await;
        arena(&p.core, true, vec![Chat { title: "The coupon".into(), ..chat("8", 5) }], vec![]).await;
        let hit = json!({"session": "1", "title": "Session 1", "turn": 4, "text": "…The coupon was…", "at": 9});
        answers(
            &p,
            vec![
                Ok(json!({"type": "phone_find", "words": "coupon", "hits": [hit], "after": "20"})),
                Ok(json!({"type": "phone_find", "words": "coupon", "hits": []})),
            ],
        );
        let one = asked(&p, json!({"type": "phone_find", "n": 1, "words": "coupon"})).await;
        assert_eq!((&one["way"], &one["after"], one.get("error")), (&json!("computer"), &json!("20"), None));
        assert_eq!((&one["hits"][0]["row"], &one["hits"][0]["before"]), (&json!("s:1"), &json!("5")));
        let two = asked(&p, json!({"type": "phone_find", "n": 2, "words": "coupon", "after": "20"})).await;
        assert_eq!((&two["hits"][0]["row"], two.get("after")), (&json!("c:8"), None));
    }

    #[tokio::test]
    async fn with_the_computer_away_this_phone_is_searched_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        computer(&p.core, PC, &first(&[session("1", 9, None), session("2", 8, None)])).await;
        let mut messages = vec![json!({"role": "user", "text": "The coupon was taken off twice.", "turn": 4})];
        messages.push(json!({"role": "assistant", "text": "I look.", "turn": 4}));
        let m = json!({"messages": messages, "earlier": 3, "first_turn": 4, "title": "Session 1"});
        thread::told(&p.core, PC, "1", &m).await;
        let more: Vec<Value> =
            (0..130).map(|n| json!({"role": "user", "text": format!("shop {n}"), "turn": n})).collect();
        thread::told(&p.core, PC, "2", &json!({"messages": more, "earlier": 0, "first_turn": 0})).await;
        computer_gone(&p.core, PC).await;
        let found = asked(&p, json!({"type": "phone_find", "n": 1, "words": "Coupon"})).await;
        assert_eq!((&found["way"], &found["error"]), (&json!("kept"), &json!(words_of::ONLY_KEPT)));
        let hit = &found["hits"][0];
        assert_eq!((&hit["row"], &hit["before"], &hit["title"]), (&json!("s:1"), &json!("5"), &json!("Session 1")));
        // The folder of both first, then the texts, in parts.
        let one = asked(&p, json!({"type": "phone_find", "n": 2, "words": "shop"})).await;
        let hits = one["hits"].as_array().unwrap();
        assert_eq!((hits.len(), &hits[0]["row"], &hits[1]["row"]), (100, &json!("s:1"), &json!("s:2")));
        assert_eq!((hits[1].get("before"), hits[2]["before"].is_string()), (None, true));
        let two = asked(&p, json!({"type": "phone_find", "n": 3, "words": "shop", "after": one["after"]})).await;
        assert_eq!((two["hits"].as_array().unwrap().len(), two.get("after")), (32, None));
        for words in ["\"", "* AND", " "] {
            let none = asked(&p, json!({"type": "phone_find", "n": 4, "words": words})).await;
            assert_eq!(none["hits"], json!([]), "{words}");
        }
    }

    /// A search that did not end in time tells what it found until then, and why there is no more: both reach the page.
    /// One that found nothing until then goes on in the kept copy, and says that.
    #[tokio::test]
    async fn what_a_search_found_before_its_fault_is_shown_with_the_fault() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        computer(&p.core, PC, &first(&[session("1", 9, None)])).await;
        let late = "The search did not end in time.";
        let hit = json!({"session": "1", "title": "Session 1", "folder": "/home/sara/shop", "turn": 4, "text": "…coupon…",
            "at": 5});
        *held(&p.core.list.line) = Some(Box::new(move |q| {
            let hits = if q["words"] == "coupon" { vec![hit.clone()] } else { vec![] };
            Ok(json!({"type": "phone_find", "words": q["words"], "hits": hits, "error": late}))
        }));
        let found = asked(&p, json!({"type": "phone_find", "n": 1, "words": "coupon"})).await;
        assert_eq!((&found["way"], &found["error"]), (&json!("computer"), &json!(late)), "{found}");
        assert_eq!((&found["hits"][0]["row"], &found["hits"][0]["before"]), (&json!("s:1"), &json!("5")));
        let none = asked(&p, json!({"type": "phone_find", "n": 2, "words": "basket"})).await;
        assert_eq!((&none["way"], &none["error"]), (&json!("kept"), &json!(words_of::ONLY_KEPT)), "{none}");
    }
}
