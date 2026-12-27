//! The channels one line carries beside the session: the same at both of its ends, with nothing here that reads or
//! writes. [`Channels::heard`] is given each `way` line that comes, [`Pieces::next`] gives each that is to go.
//!
//! # The rules
//!
//! - `way{ch, open: {…}}` begins channel `ch`. The window's numbers are odd and the host's even, each higher than the
//!   one before. At most [`MOST_OPEN`] are open at once: one more is answered `error`.
//! - `head: {…}` is the one word an end may say on a channel before its data, once; `data` is base64, [`PIECE`] bytes
//!   as sent and [`MOST_PIECE`] at most as taken.
//! - `end`: no more data of this end's; the other's goes on. `error: WHY`, after an `end` too: nothing more of either's,
//!   and what is still on its way is dropped. A channel is no more once each end has said one of them.
//! - `took: N`: the reader has done with N bytes more. No more than [`CREDIT`] go to a channel beyond that, so one that
//!   nobody reads holds up nobody else and fills no memory. A piece counts as [`LEAST`] bytes at least, there and here.
//! - Channel 0 is the line's own. `took: N` there: N bytes of data have arrived, whatever channel's. By it the sender
//!   knows how long a piece is on its way, and sends no more at once than the line takes without making the session's
//!   own lines wait ([`Pace`]). Any other word on it is the caller's ([`Heard::Word`]).
//! - An end that breaks a rule loses the line: [`Channels::heard`] says why.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};

/// The most data one line carries, as it is sent.
pub const PIECE: usize = 16 * 1024;
/// The most taken in one line.
const MOST_PIECE: usize = 32 * 1024;
/// The channels open at once, whoever opened them.
pub const MOST_OPEN: usize = 64;
/// The channels remembered at once, those refused among them: past it the other end is not one that keeps the rules.
const MOST_KEPT: usize = 512;
/// The most data on its way to one channel's reader, or waiting for it.
pub const CREDIT: usize = 2 * 1024 * 1024;
/// What a piece counts as at least, of its channel's credit: thousands of tiny ones would fill the memory all the same.
const LEAST: usize = 512;
/// How much of a channel's own data waits here to go before its writer waits.
const MOST_WAITING: usize = 64 * 1024;
/// The longest line taken: of a host, which is not trusted, and of a window, whose certificate may be long.
const MOST_LINE: (usize, usize) = (128 * 1024, 1024 * 1024);
/// The words waiting to go at once: past it the other end speaks and does not listen.
const MOST_WORDS: usize = 4096;

/// Which end of the line this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Window,
    Host,
}

impl End {
    /// Its channels' numbers are those that leave this when halved.
    fn odd(self) -> u64 {
        u64::from(self == End::Window)
    }
}

pub struct Channels {
    end: End,
    state: Mutex<State>,
    /// There may be something to send.
    more: Notify,
}

#[derive(Default)]
struct State {
    /// The number of the present link; what is of another is nobody's.
    link: u64,
    up: bool,
    open: HashMap<u64, Chan>,
    /// The channels with something to send, in turn.
    turns: VecDeque<u64>,
    /// The last number given here, and the last the other end gave.
    mine: u64,
    theirs: u64,
    /// The line that is next, where it was asked whether there is one.
    made: Option<String>,
    /// The words to go before any data.
    words: VecDeque<String>,
    /// The channels whose reader has taken what the other end was not told yet.
    takers: VecDeque<u64>,
    /// The bytes arrived and not told yet.
    arrived: u64,
    pace: Pace,
}

struct Chan {
    /// None: nobody reads it any more, and what comes is dropped.
    reader: Option<mpsc::UnboundedSender<Got>>,
    waiting: VecDeque<Bytes>,
    waits: usize,
    credit: usize,
    /// The bytes given to the reader that it has not taken, and those it took that the other end was not told.
    unread: usize,
    taken: usize,
    /// The other end's `head` was heard.
    headed: bool,
    /// `end` is to be said once nothing waits.
    ends: bool,
    /// Nobody reads here any more: `error` follows the `end`.
    quits: bool,
    /// Its last word is said here, and there.
    said: bool,
    heard: bool,
    /// `error` is said here.
    given_up: bool,
    in_turn: bool,
    room: Arc<Notify>,
}

impl Chan {
    fn new(reader: Option<mpsc::UnboundedSender<Got>>) -> Chan {
        Chan {
            reader,
            waiting: VecDeque::new(),
            waits: 0,
            credit: CREDIT,
            unread: 0,
            taken: 0,
            headed: false,
            ends: false,
            quits: false,
            said: false,
            heard: false,
            given_up: false,
            in_turn: false,
            room: Arc::default(),
        }
    }
}

/// What came on a channel.
#[derive(Debug, Clone, PartialEq)]
pub enum Got {
    Head(Value),
    Data(Bytes),
    /// No more of its data; what goes to it still goes.
    End,
    /// The other end gave it up, for this reason.
    Error(String),
    /// The line is no more.
    Cut,
}

/// What a line of the other end's was.
pub enum Heard {
    /// Done with here.
    Nothing,
    /// The other end opened a channel for this.
    Opened(Value, Channel),
    /// A word of the line's own.
    Word(Value),
}

/// Why no channel could be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shut {
    NoLine,
    Full,
}

/// One end of a channel: what goes and what comes.
pub struct Channel {
    pub tx: Tx,
    pub rx: Rx,
}

/// A line of the other end's, as it is read: its words are looked at one by one.
#[derive(Deserialize)]
struct Line<'a> {
    ch: u64,
    #[serde(borrow, default)]
    data: Option<&'a str>,
    #[serde(default)]
    took: Option<u64>,
    #[serde(default)]
    end: Option<bool>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    open: Option<Value>,
    #[serde(default)]
    head: Option<Value>,
}

impl Channels {
    pub fn new(end: End) -> Arc<Channels> {
        Arc::new(Channels { end, state: Mutex::default(), more: Notify::new() })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A new link carries them: what the one before did has ended. The lines to be written to it.
    pub fn begin(self: &Arc<Self>) -> Pieces {
        let mut s = self.lock();
        let link = s.link + 1;
        *s = State { link, up: true, ..State::default() };
        drop(s);
        self.more.notify_waiters();
        Pieces { all: self.clone(), link }
    }

    /// The link is no more, and every channel with it (`link`: only if it is that one).
    pub fn ended(&self, link: Option<u64>) {
        let mut s = self.lock();
        if link.is_some_and(|l| l != s.link) {
            return;
        }
        let rooms: Vec<Arc<Notify>> = s.open.values().map(|c| c.room.clone()).collect();
        *s = State { link: s.link, ..State::default() };
        drop(s);
        rooms.iter().for_each(|r| r.notify_waiters());
    }

    pub fn up(&self) -> bool {
        self.lock().up
    }

    /// Until there is a link.
    pub async fn until_up(&self) {
        loop {
            let mut more = std::pin::pin!(self.more.notified());
            more.as_mut().enable();
            if self.up() {
                return;
            }
            more.await;
        }
    }

    /// The number of the present link, or of the last.
    pub fn link(&self) -> u64 {
        self.lock().link
    }

    /// Opens a channel for `what`.
    pub fn open(self: &Arc<Self>, what: &Value) -> Result<Channel, Shut> {
        let mut s = self.lock();
        if !s.up {
            return Err(Shut::NoLine);
        }
        if s.open.len() >= MOST_OPEN {
            return Err(Shut::Full);
        }
        s.mine = if s.mine == 0 { 2 - self.end.odd() } else { s.mine + 2 };
        let ch = s.mine;
        s.words.push_back(json!({"type": "way", "ch": ch, "open": what}).to_string());
        let channel = self.made(&mut s, ch);
        drop(s);
        self.more.notify_waiters();
        Ok(channel)
    }

    fn made(self: &Arc<Self>, s: &mut State, ch: u64) -> Channel {
        let (reader, from) = mpsc::unbounded_channel();
        let chan = Chan::new(Some(reader));
        let of = Of { all: self.clone(), link: s.link, ch };
        let tx = Tx { of: of.clone(), room: chan.room.clone(), done: false };
        s.open.insert(ch, chan);
        Channel { tx, rx: Rx { of, from, last: 0, over: false } }
    }

    /// A word of the line's own (channel 0), said before any data.
    pub fn say(&self, word: Value) {
        let mut s = self.lock();
        if !s.up {
            return;
        }
        // What it is stands first: the other end looks at a line's start alone.
        let mut line = json!({"type": "way", "ch": 0});
        if let (Some(l), Value::Object(w)) = (line.as_object_mut(), word) {
            l.extend(w);
        }
        s.words.push_back(line.to_string());
        drop(s);
        self.more.notify_waiters();
    }

    /// A `way` line of the other end's, on the link of that number (0: before any). `Err`: it breaks the rules, and the
    /// link is to end for that.
    pub fn heard(self: &Arc<Self>, link: u64, line: &str) -> Result<Heard, String> {
        let broken = |why: &str| Err(format!("it said what is no part of a channel ({why})"));
        let mut s = self.lock();
        if s.link != link {
            // What an earlier link still brings is nobody's.
            return Ok(Heard::Nothing);
        }
        if !s.up {
            return broken("neither side agreed to any");
        }
        if line.len() > if self.end == End::Window { MOST_LINE.0 } else { MOST_LINE.1 } {
            return broken("too long");
        }
        if s.words.len() > MOST_WORDS {
            return broken("it does not hear what it is told");
        }
        let Ok(l) = serde_json::from_str::<Line>(line) else {
            return broken("not to be read");
        };
        if l.ch == 0 {
            return match l.took {
                Some(n) if s.pace.took(n, Instant::now()) => {
                    drop(s);
                    self.more.notify_waiters();
                    Ok(Heard::Nothing)
                }
                Some(_) => broken("more has arrived than was sent"),
                None => Ok(Heard::Word(serde_json::from_str(line).unwrap_or(Value::Null))),
            };
        }
        if let Some(what) = l.open {
            if l.ch % 2 == self.end.odd() || l.ch <= s.theirs {
                return broken("a number that is not the next");
            }
            s.theirs = l.ch;
            if s.open.len() >= MOST_KEPT {
                return broken("too many at once");
            }
            if s.open.len() >= MOST_OPEN {
                // Refused; what it sends until it has heard so is dropped.
                s.words.push_back(json!({"type": "way", "ch": l.ch, "error": FULL}).to_string());
                s.open.insert(l.ch, Chan { said: true, given_up: true, ..Chan::new(None) });
                drop(s);
                self.more.notify_waiters();
                return Ok(Heard::Nothing);
            }
            return Ok(Heard::Opened(what, self.made(&mut s, l.ch)));
        }
        let known = l.ch <= if l.ch % 2 == self.end.odd() { s.mine } else { s.theirs };
        if !known {
            return broken("a channel nobody opened");
        }
        let ch = l.ch;
        let State { open, turns, arrived, words, .. } = &mut *s;
        let Some(c) = open.get_mut(&ch) else {
            // Its last words crossed with ours.
            return if l.took.is_some() || l.error.is_some() { Ok(Heard::Nothing) } else { broken("it is not open") };
        };
        if let Some(data) = l.data {
            if c.heard {
                return broken("data after its end");
            }
            let Some(bytes) = (data.len() <= MOST_PIECE / 3 * 4 + 4).then(|| STANDARD.decode(data).ok()).flatten()
            else {
                return broken("data that is no base64, or too much at once");
            };
            if bytes.is_empty() {
                return broken("data with nothing in it");
            }
            *arrived += bytes.len() as u64;
            if let Some(r) = &c.reader {
                if c.unread + c.taken + cost(bytes.len()) > CREDIT {
                    return broken("more than its reader has taken");
                }
                c.unread += cost(bytes.len());
                if r.send(Got::Data(bytes.into())).is_err() {
                    c.reader = None;
                }
            }
        } else if let Some(n) = l.took {
            c.credit = c.credit.saturating_add(usize::try_from(n).unwrap_or(usize::MAX));
            if c.credit > CREDIT {
                return broken("it took more than it was sent");
            }
            if !c.waiting.is_empty() && !std::mem::replace(&mut c.in_turn, true) {
                turns.push_back(ch);
            }
        } else if let Some(head) = l.head {
            if c.heard || std::mem::replace(&mut c.headed, true) {
                return broken("a word after its end, or a second one");
            }
            if let Some(r) = &c.reader {
                let _ = r.send(Got::Head(head));
            }
        } else if l.end == Some(true) {
            if c.heard {
                return broken("it ended twice");
            }
            c.heard = true;
            if let Some(r) = &c.reader {
                let _ = r.send(Got::End);
            }
        } else if let Some(why) = l.error {
            c.heard = true;
            if let Some(r) = c.reader.take() {
                let _ = r.send(Got::Error(why.chars().take(MOST_WHY).collect()));
            }
            if !std::mem::replace(&mut c.said, true) {
                words.push_back(json!({"type": "way", "ch": ch, "error": ""}).to_string());
            }
            c.waiting.clear();
            c.room.notify_waiters();
        } else {
            return broken("it says nothing");
        }
        if c.said && c.heard {
            open.remove(&ch);
        }
        drop(s);
        self.more.notify_waiters();
        Ok(Heard::Nothing)
    }

    /// Whether a line is to be written now: made, if there is one, so that a writer told of it does not wait for it with
    /// what it wrote before not sent yet.
    fn waits(&self, link: u64) -> bool {
        let mut s = self.lock();
        if !s.up || s.link != link {
            return false;
        }
        if s.made.is_none() {
            s.made = s.line();
        }
        s.made.is_some()
    }
}

/// What a piece of so many bytes counts as.
fn cost(bytes: usize) -> usize {
    bytes.max(LEAST)
}

/// Why the 65th was not opened.
const FULL: &str = "full";
/// The longest reason taken.
const MOST_WHY: usize = 500;

impl State {
    /// The next line to go, if any: words first, then what arrived, then a piece of the next channel's data.
    fn line(&mut self) -> Option<String> {
        if let Some(w) = self.words.pop_front() {
            return Some(w);
        }
        if self.arrived > 0 {
            let n = std::mem::take(&mut self.arrived);
            return Some(json!({"type": "way", "ch": 0, "took": n}).to_string());
        }
        while let Some(ch) = self.takers.pop_front() {
            let taken = self.open.get_mut(&ch).map_or(0, |c| std::mem::take(&mut c.taken));
            if taken > 0 {
                return Some(json!({"type": "way", "ch": ch, "took": taken}).to_string());
            }
        }
        while self.pace.room() {
            let ch = self.turns.pop_front()?;
            let Some(c) = self.open.get_mut(&ch) else { continue };
            c.in_turn = false;
            let Some(first) = c.waiting.front_mut() else {
                if !c.ends || std::mem::replace(&mut c.said, true) {
                    continue;
                }
                if c.heard {
                    self.open.remove(&ch);
                } else if c.quits {
                    c.given_up = true;
                    self.words.push_back(json!({"type": "way", "ch": ch, "error": ""}).to_string());
                }
                return Some(json!({"type": "way", "ch": ch, "end": true}).to_string());
            };
            let n = first.len().min(PIECE).min(c.credit);
            if c.credit < LEAST {
                // Its reader is behind: its turn comes again with a `took`.
                continue;
            }
            let piece = first.split_to(n);
            if first.is_empty() {
                c.waiting.pop_front();
            }
            c.waits -= n;
            c.credit -= cost(n);
            if !c.waiting.is_empty() || c.ends {
                c.in_turn = true;
                self.turns.push_back(ch);
            }
            if c.waits < MOST_WAITING {
                c.room.notify_waiters();
            }
            self.pace.sent(n, Instant::now());
            // As `json!` writes it, without going through the text letter by letter: base64 has nothing to escape.
            return Some(format!("{{\"type\":\"way\",\"ch\":{ch},\"data\":\"{}\"}}", STANDARD.encode(&piece)));
        }
        None
    }
}

/// The `way` lines to be written to one link, in order.
pub struct Pieces {
    all: Arc<Channels>,
    link: u64,
}

impl Pieces {
    /// The next line, without its end. The link's writer asks for it only when no line of the session's waits, and may
    /// drop the question for one that comes: what was not returned is not lost.
    pub async fn next(&mut self) -> String {
        loop {
            // Heard from before it is looked: what comes between the two wakes it all the same.
            let mut more = std::pin::pin!(self.all.more.notified());
            more.as_mut().enable();
            if let Some(l) = {
                let mut s = self.all.lock();
                if s.up && s.link == self.link { s.made.take().or_else(|| s.line()) } else { None }
            } {
                return l;
            }
            more.await;
        }
    }

    /// Whether there is one now.
    pub fn ready(&self) -> bool {
        self.all.waits(self.link)
    }

    /// Those of a link that carries nothing beside the session: none ever comes.
    pub fn none(all: &Arc<Channels>) -> Pieces {
        Pieces { all: all.clone(), link: u64::MAX }
    }

    pub fn link(&self) -> u64 {
        self.link
    }
}

#[derive(Clone)]
struct Of {
    all: Arc<Channels>,
    link: u64,
    ch: u64,
}

impl Of {
    /// `f` on the channel while it is there, then whoever writes is told there may be more. `None`: it is no more.
    fn with<T>(&self, f: impl FnOnce(&mut Chan, &mut VecDeque<String>, &mut VecDeque<u64>) -> T) -> Option<T> {
        self.all_of(|c, words, turns, _| f(c, words, turns))
    }

    /// The same, with the channels whose reader took something.
    fn all_of<T>(
        &self,
        f: impl FnOnce(&mut Chan, &mut VecDeque<String>, &mut VecDeque<u64>, &mut VecDeque<u64>) -> T,
    ) -> Option<T> {
        let mut s = self.all.lock();
        if !s.up || s.link != self.link {
            return None;
        }
        let State { open, words, turns, takers, .. } = &mut *s;
        let c = open.get_mut(&self.ch)?;
        let t = f(c, words, turns, takers);
        if c.said && c.heard {
            open.remove(&self.ch);
        }
        drop(s);
        self.all.more.notify_waiters();
        Some(t)
    }

    fn give_up(&self, why: &str) {
        self.with(|c, words, _| {
            c.reader = None;
            // Said after its `end` too: what the other end still sends is for nobody.
            if (!c.said || !c.heard) && !std::mem::replace(&mut c.given_up, true) {
                words.push_back(json!({"type": "way", "ch": self.ch, "error": why}).to_string());
            }
            c.said = true;
            c.waiting.clear();
        });
    }

    /// Nobody reads here any more: what was to go before that still goes.
    fn unread(&self) {
        let quits = self.with(|c, _, _| {
            c.reader = None;
            c.quits = true;
            // Nothing more comes, or `error` follows what waits.
            c.heard || (c.ends && !c.said)
        });
        if quits == Some(false) {
            self.give_up("");
        }
    }
}

/// The channel is no more: its reader hears why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gone;

/// What goes on a channel. Let go without its last word, it is given up.
pub struct Tx {
    of: Of,
    room: Arc<Notify>,
    done: bool,
}

impl Tx {
    /// The one word before the data.
    pub fn head(&self, head: &Value) {
        self.of.with(|c, words, _| {
            if !c.said {
                words.push_back(json!({"type": "way", "ch": self.of.ch, "head": head}).to_string());
            }
        });
    }

    /// Data to go, once there is room for it.
    pub async fn send(&mut self, data: Bytes) -> Result<(), Gone> {
        loop {
            let mut room = std::pin::pin!(self.room.notified());
            room.as_mut().enable();
            let put = self.of.with(|c, _, turns| {
                if c.said {
                    return Err(Gone);
                }
                if c.waits >= MOST_WAITING {
                    return Ok(false);
                }
                if !data.is_empty() {
                    c.waits += data.len();
                    c.waiting.push_back(data.clone());
                    if !std::mem::replace(&mut c.in_turn, true) {
                        turns.push_back(self.of.ch);
                    }
                }
                Ok(true)
            });
            if put.unwrap_or(Err(Gone))? {
                return Ok(());
            }
            room.await;
        }
    }

    /// Hears that nobody waits for this any more, while [`Tx`] is in use elsewhere.
    pub fn watch(&self) -> Watch {
        Watch { of: self.of.clone(), room: self.room.clone() }
    }

    /// No more goes; what waits still does.
    pub fn end(mut self) {
        self.done = true;
        self.of.with(|c, _, turns| {
            c.ends = !c.said;
            if c.ends && !std::mem::replace(&mut c.in_turn, true) {
                turns.push_back(self.of.ch);
            }
        });
    }

    /// Given up, for a reason the other end is told.
    pub fn error(mut self, why: &str) {
        self.done = true;
        self.of.give_up(why);
    }
}

impl Drop for Tx {
    fn drop(&mut self) {
        if !self.done {
            self.of.give_up("");
        }
    }
}

/// See [`Tx::watch`].
pub struct Watch {
    of: Of,
    room: Arc<Notify>,
}

impl Watch {
    /// The other end gave the channel up, or the line is gone. (Or this end has said its last word.)
    pub async fn given_up(&self) {
        loop {
            let mut room = std::pin::pin!(self.room.notified());
            room.as_mut().enable();
            let there = {
                let s = self.of.all.lock();
                s.up && s.link == self.of.link && s.open.get(&self.of.ch).is_some_and(|c| !c.said)
            };
            if !there {
                return;
            }
            room.await;
        }
    }
}

/// What comes on a channel. Let go before its last word, the channel is given up, but for what was said to go whole
/// ([`Tx::end`]).
pub struct Rx {
    of: Of,
    from: mpsc::UnboundedReceiver<Got>,
    /// The bytes given out last: done with when the next are asked for.
    last: usize,
    over: bool,
}

impl Rx {
    /// What comes next. Asking says that what was given before is done with. After its `End` there is only an `Error`
    /// or `Cut`, when both ends have said their last word among them.
    pub async fn next(&mut self) -> Got {
        self.done_with();
        match self.from.recv().await {
            Some(got) => {
                match &got {
                    Got::Data(d) => self.last = d.len(),
                    Got::End | Got::Error(_) => self.over = true,
                    _ => {}
                }
                got
            }
            None => {
                self.over = true;
                Got::Cut
            }
        }
    }

    fn done_with(&mut self) {
        if self.last == 0 {
            return;
        }
        self.of.all_of(|c, _, _, takers| {
            c.unread -= cost(self.last);
            if !c.heard {
                if c.taken == 0 {
                    takers.push_back(self.of.ch);
                }
                c.taken += cost(self.last);
            }
        });
        self.last = 0;
    }
}

impl Drop for Rx {
    fn drop(&mut self) {
        if !self.over {
            self.of.unread();
        }
    }
}

/// How much data is on its way at once, so that a line of the session's never waits long behind it. The least a round
/// trip took is the line without us; as much more as now is over that is data that waits somewhere, and so much less is
/// sent. With 50 ms of delay a line of 26 MB/s is filled, and one of 20 Mbit/s adds some 40 ms at most.
struct Pace {
    sent: u64,
    arrived: u64,
    window: f64,
    /// When each piece went, by all that was sent with it.
    marks: VecDeque<(u64, Instant)>,
    least: Option<Duration>,
    /// This round trip's own: its least, where it ends, and whether the window was ever full in it.
    now_least: Option<Duration>,
    until: u64,
    full: bool,
}

const WINDOW: (f64, f64, f64) = (32.0 * 1024.0, 128.0 * 1024.0, 4.0 * 1024.0 * 1024.0);
/// How much longer than its least a round trip may be.
const OVER: Duration = Duration::from_millis(10);

impl Default for Pace {
    fn default() -> Pace {
        Pace {
            sent: 0,
            arrived: 0,
            window: WINDOW.1,
            marks: VecDeque::new(),
            least: None,
            now_least: None,
            until: 0,
            full: false,
        }
    }
}

impl Pace {
    fn room(&self) -> bool {
        ((self.sent - self.arrived) as f64) < self.window
    }

    fn sent(&mut self, n: usize, now: Instant) {
        self.sent += n as u64;
        self.marks.push_back((self.sent, now));
        self.full |= !self.room();
    }

    /// `n` bytes more have arrived there. False: more than were sent.
    fn took(&mut self, n: u64, now: Instant) -> bool {
        let Some(arrived) = self.arrived.checked_add(n).filter(|a| *a <= self.sent) else { return false };
        self.arrived = arrived;
        while let Some((_, at)) = self.marks.front().filter(|(end, _)| *end <= arrived) {
            let trip = now.saturating_duration_since(*at).max(Duration::from_micros(100));
            self.least = Some(self.least.map_or(trip, |l| l.min(trip)));
            self.now_least = Some(self.now_least.map_or(trip, |l| l.min(trip)));
            self.marks.pop_front();
        }
        if arrived >= self.until
            && let (Some(least), Some(now_least)) = (self.least, self.now_least.take())
        {
            let by = ((least + OVER).as_secs_f64() / now_least.as_secs_f64()).min(2.0);
            // One that was never full says nothing of what the line takes.
            if by < 1.0 || self.full {
                self.window = (self.window * by).clamp(WINDOW.0, WINDOW.2);
            }
            (self.full, self.until) = (!self.room(), self.sent);
        }
        true
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The two ends of a line joined in memory: each end's words, and the lines carried from one to the other.
    pub fn joined(
        window: Arc<Channels>,
        host: Arc<Channels>,
    ) -> (mpsc::UnboundedReceiver<Heard>, mpsc::UnboundedReceiver<Heard>) {
        let (mut to_host, mut to_window) = (window.begin(), host.begin());
        let (at_w, at_h) = (to_host.link(), to_window.link());
        let ((a, at_window), (b, at_host)) = (mpsc::unbounded_channel(), mpsc::unbounded_channel());
        tokio::spawn(async move {
            loop {
                let l = to_host.next().await;
                match host.heard(at_h, &l).expect("the window keeps the rules") {
                    Heard::Nothing => {}
                    h => drop(b.send(h)),
                }
            }
        });
        tokio::spawn(async move {
            loop {
                let l = to_window.next().await;
                match window.heard(at_w, &l).expect("the host keeps the rules") {
                    Heard::Nothing => {}
                    h => drop(a.send(h)),
                }
            }
        });
        (at_window, at_host)
    }

    /// A writer sends what it wrote once no line stands ready: one that is said to and never comes holds it back.
    #[tokio::test]
    async fn what_is_said_to_be_ready_is_there() {
        let w = Channels::new(End::Window);
        let mut p = w.begin();
        let a = w.open(&json!({"file": "a"})).expect("open");
        assert!(p.ready());
        p.next().await;
        assert!(!p.ready());
        for l in [json!({"ch": 1, "data": STANDARD.encode([7; 600])}), json!({"ch": 1, "end": true})] {
            w.heard(1, &l.to_string()).expect("in order");
        }
        let Channel { tx, mut rx } = a;
        assert_eq!(rx.next().await, Got::Data(vec![7; 600].into()));
        assert_eq!(rx.next().await, Got::End);
        tx.end();
        // Whatever is left of it: each line said to be ready comes at once, and there is an end of them.
        let mut n = 0;
        while p.ready() {
            let next = p.next();
            tokio::time::timeout(Duration::from_secs(5), next).await.expect("it is there");
            n += 1;
        }
        assert!(n >= 2, "{n}");
        assert!(tokio::time::timeout(Duration::from_millis(50), p.next()).await.is_err(), "and none that was not said");
    }

    async fn opened(from: &mut mpsc::UnboundedReceiver<Heard>) -> (Value, Channel) {
        match tokio::time::timeout(Duration::from_secs(20), from.recv()).await.expect("in time") {
            Some(Heard::Opened(v, c)) => (v, c),
            _ => panic!("nothing was opened"),
        }
    }

    /// The lines that are to go now, none of them waited for.
    fn now(p: &mut Pieces) -> Vec<String> {
        let mut all = Vec::new();
        while p.ready() {
            let mut next = std::pin::pin!(p.next());
            let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
            match next.as_mut().poll(&mut cx) {
                std::task::Poll::Ready(l) => all.push(l),
                std::task::Poll::Pending => break,
            }
        }
        all
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_channel_carries_both_ways_to_each_end_s_last_word() {
        let (w, h) = (Channels::new(End::Window), Channels::new(End::Host));
        let (_at_window, mut at_host) = joined(w.clone(), h.clone());
        let mut c = w.open(&json!({"file": "/a"})).expect("open");
        let (what, mut there) = opened(&mut at_host).await;
        assert_eq!(what, json!({"file": "/a"}));
        let all: Vec<u8> = (0..700_000u32).map(|n| (n % 251) as u8).collect();
        let sent = all.clone();
        let sender = tokio::spawn(async move {
            there.tx.head(&json!({"size": 7}));
            for p in sent.chunks(50_000) {
                there.tx.send(Bytes::copy_from_slice(p)).await.expect("sent");
            }
            there.tx.end();
            // Its own way in is open still.
            there.rx.next().await
        });
        assert_eq!(c.rx.next().await, Got::Head(json!({"size": 7})));
        let mut got = Vec::new();
        loop {
            match c.rx.next().await {
                Got::Data(d) => got.extend_from_slice(&d),
                Got::End => break,
                other => panic!("{other:?}"),
            }
        }
        assert!(got == all, "{} of {}", got.len(), all.len());
        c.tx.send(Bytes::from_static(b"thanks")).await.expect("sent");
        c.tx.end();
        assert_eq!(sender.await.expect("sender"), Got::Data(Bytes::from_static(b"thanks")));
        // Both have said their last word: neither end keeps anything of it.
        let end = Instant::now() + Duration::from_secs(20);
        while w.lock().open.len() + h.lock().open.len() > 0 {
            assert!(Instant::now() < end, "a channel is left behind");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_nobody_reads_holds_up_no_other_and_is_sent_no_more_than_its_credit() {
        let (w, h) = (Channels::new(End::Window), Channels::new(End::Host));
        let (_at_window, mut at_host) = joined(w.clone(), h.clone());
        let idle = w.open(&json!({"port": 1})).expect("open");
        let (_, mut stuck) = opened(&mut at_host).await;
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = count.clone();
        let full = tokio::spawn(async move {
            while stuck.tx.send(Bytes::from(vec![0u8; 64 * 1024])).await.is_ok() {
                counted.fetch_add(64 * 1024, std::sync::atomic::Ordering::SeqCst);
            }
        });
        let mut c = w.open(&json!({"port": 2})).expect("open");
        let (_, mut busy) = opened(&mut at_host).await;
        tokio::spawn(async move {
            for _ in 0..200 {
                busy.tx.send(Bytes::from(vec![1u8; 64 * 1024])).await.expect("sent");
            }
            busy.tx.end();
        });
        let mut n = 0;
        while let Got::Data(d) = c.rx.next().await {
            n += d.len();
        }
        assert_eq!(n, 200 * 64 * 1024, "all of the other came");
        let sent = count.load(std::sync::atomic::Ordering::SeqCst);
        assert!((CREDIT..=CREDIT + MOST_WAITING + 64 * 1024).contains(&sent), "{sent}");
        assert!(!full.is_finished());
        drop(idle);
        tokio::time::timeout(Duration::from_secs(20), full).await.expect("it hears that nobody reads").expect("task");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_reader_that_goes_away_stops_the_sender_and_a_reason_is_heard() {
        let (w, h) = (Channels::new(End::Window), Channels::new(End::Host));
        let (mut at_window, _at_host) = joined(w.clone(), h.clone());
        // A question whose own words are all said, given up while the answer comes: the answerer hears it.
        let c = h.open(&json!({"arena": 1})).expect("open");
        let (_, mut there) = opened(&mut at_window).await;
        c.tx.end();
        assert_eq!(there.rx.next().await, Got::End);
        there.tx.send(Bytes::from_static(b"a part")).await.expect("sent");
        drop(c.rx);
        tokio::time::timeout(Duration::from_secs(20), there.tx.watch().given_up()).await.expect("it hears so");
        assert_eq!(there.rx.next().await, Got::Error(String::new()));
        assert_eq!(there.tx.send(Bytes::from_static(b"more")).await, Err(Gone));
        // An answer said to its end by one who reads no more comes whole.
        let mut c = h.open(&json!({"arena": 3})).expect("open");
        let (_, there) = opened(&mut at_window).await;
        let Channel { mut tx, rx } = there;
        tx.send(Bytes::from(vec![5u8; 60_000])).await.expect("sent");
        tx.end();
        drop(rx);
        let mut n = 0;
        while let Got::Data(d) = c.rx.next().await {
            n += d.len();
        }
        assert_eq!(n, 60_000);
        assert_eq!(c.rx.next().await, Got::Error(String::new()));
        // And a reason.
        let mut c = h.open(&json!({"arena": 2})).expect("open");
        let (_, there) = opened(&mut at_window).await;
        there.tx.error("no");
        assert_eq!(c.rx.next().await, Got::Error("no".into()));
        assert_eq!(c.tx.send(Bytes::from_static(b"x")).await, Err(Gone));
    }

    #[tokio::test]
    async fn what_a_link_carried_ends_with_it_and_the_next_begins_anew() {
        let w = Channels::new(End::Window);
        assert_eq!(w.open(&json!({})).err(), Some(Shut::NoLine));
        assert!(w.heard(0, r#"{"type":"way","ch":2,"open":{}}"#).is_err(), "nothing was agreed");
        let mut first = w.begin();
        let mut c = w.open(&json!({"n": 1})).expect("open");
        assert_eq!(now(&mut first), [r#"{"type":"way","ch":1,"open":{"n":1}}"#]);
        // The end of another link is not this one's.
        w.ended(Some(first.link() + 1));
        assert!(w.up());
        w.ended(None);
        assert_eq!(c.rx.next().await, Got::Cut);
        assert_eq!(c.tx.send(Bytes::from_static(b"x")).await, Err(Gone));
        assert_eq!(w.open(&json!({})).err(), Some(Shut::NoLine));
        let mut second = w.begin();
        // What is left of the first says nothing on the second.
        drop(c);
        let _c = w.open(&json!({"n": 2})).expect("open");
        assert!(!first.ready());
        assert_eq!(now(&mut second), [r#"{"type":"way","ch":1,"open":{"n":2}}"#]);
        assert!(tokio::time::timeout(Duration::from_millis(50), first.next()).await.is_err());
    }

    #[test]
    fn the_65th_is_refused_and_what_it_still_sends_is_dropped() {
        let w = Channels::new(End::Window);
        let mut p = w.begin();
        let mut open = Vec::new();
        for n in 1..=MOST_OPEN as u64 {
            match w.heard(1, &json!({"type": "way", "ch": n * 2, "open": {}}).to_string()) {
                Ok(Heard::Opened(_, c)) => open.push(c),
                _ => panic!("{n} was not opened"),
            }
        }
        assert_eq!(w.open(&json!({})).err(), Some(Shut::Full), "whoever opens it");
        let over = MOST_OPEN as u64 * 2 + 2;
        assert!(matches!(w.heard(1, &json!({"type": "way", "ch": over, "open": {}}).to_string()), Ok(Heard::Nothing)));
        assert_eq!(now(&mut p), [format!(r#"{{"type":"way","ch":{over},"error":"full"}}"#)]);
        for l in [json!({"type": "way", "ch": over, "data": "AAAA"}), json!({"type": "way", "ch": over, "error": ""})] {
            assert!(matches!(w.heard(1, &l.to_string()), Ok(Heard::Nothing)), "{l}");
        }
        assert_eq!(w.lock().open.len(), MOST_OPEN);
        // One let go makes room.
        now(&mut p);
        open.pop();
        assert_eq!(now(&mut p).len(), 1);
        w.heard(1, &json!({"type": "way", "ch": over - 2, "error": ""}).to_string()).map(|_| ()).expect("heard");
        assert!(w.open(&json!({})).is_ok());
    }

    #[test]
    fn a_line_that_breaks_the_rules_ends_the_line() {
        let piece = |n: usize| STANDARD.encode(vec![0u8; n]);
        let much = piece(MOST_PIECE + 3);
        for (line, why) in [
            (json!({"ch": 4, "data": "AAAA"}), "nobody opened"),
            (json!({"ch": 5, "took": 1}), "nobody opened"),
            (json!({"ch": 2, "data": "A"}), "no base64"),
            (json!({"ch": 2, "data": "!!!!"}), "no base64"),
            (json!({"ch": 2, "data": much}), "too much at once"),
            (json!({"ch": 2, "data": 7}), "not to be read"),
            (json!({"ch": 2, "data": ""}), "nothing in it"),
            (json!({"ch": 2, "took": 1}), "took more"),
            (json!({"ch": 2, "head": {}, "pad": "x".repeat(MOST_LINE.0)}), "too long"),
            (json!({"ch": 0, "took": 1}), "more has arrived"),
            (json!({"ch": 2}), "says nothing"),
            (json!({"ch": 2, "end": false}), "says nothing"),
            (json!({"data": "AAAA"}), "not to be read"),
            (json!({"ch": -1, "data": "AAAA"}), "not to be read"),
            // Opened again, by a number of ours, or by one before.
            (json!({"ch": 2, "open": {}}), "not the next"),
            (json!({"ch": 3, "open": {}}), "not the next"),
        ] {
            let w = Channels::new(End::Window);
            let _p = w.begin();
            let Ok(Heard::Opened(_, _c)) = w.heard(1, r#"{"type":"way","ch":2,"open":{}}"#) else { panic!("opened") };
            let mut l = line.clone();
            l["type"] = json!("way");
            let e = w.heard(1, &l.to_string()).err().unwrap_or_else(|| panic!("taken: {line}"));
            assert!(e.contains(why), "{line}: {e}");
        }
        // After its end, and once it is no more.
        let w = Channels::new(End::Window);
        let mut p = w.begin();
        let Ok(Heard::Opened(_, c)) = w.heard(1, r#"{"type":"way","ch":2,"open":{}}"#) else { panic!("opened") };
        assert!(w.heard(1, r#"{"type":"way","ch":2,"end":true}"#).is_ok());
        assert!(w.heard(1, r#"{"type":"way","ch":2,"data":"AAAA"}"#).is_err());
        assert!(w.heard(1, r#"{"type":"way","ch":2,"end":true}"#).is_err());
        c.tx.end();
        assert_eq!(now(&mut p), [r#"{"type":"way","ch":2,"end":true}"#]);
        assert!(w.heard(1, r#"{"type":"way","ch":2,"data":"AAAA"}"#).is_err());
        assert!(w.heard(1, r#"{"type":"way","ch":2,"error":""}"#).is_ok(), "it crossed with ours");
        // More than its reader has taken.
        let w = Channels::new(End::Window);
        let _p = w.begin();
        let Ok(Heard::Opened(_, _c)) = w.heard(1, r#"{"type":"way","ch":2,"open":{}}"#) else { panic!("opened") };
        let line = json!({"type": "way", "ch": 2, "data": piece(MOST_PIECE)}).to_string();
        for _ in 0..CREDIT / MOST_PIECE {
            w.heard(1, &line).map(|_| ()).expect("within it");
        }
        assert!(w.heard(1, &line).is_err_and(|e| e.contains("has taken")));
        // By tiny pieces: as many as would fill it at their least, and a second `head`.
        let w = Channels::new(End::Window);
        let _p = w.begin();
        let Ok(Heard::Opened(_, _c)) = w.heard(1, r#"{"type":"way","ch":2,"open":{}}"#) else { panic!("opened") };
        assert!(w.heard(1, r#"{"type":"way","ch":2,"head":{}}"#).is_ok());
        assert!(w.heard(1, r#"{"type":"way","ch":2,"head":{}}"#).is_err());
        let tiny = r#"{"type":"way","ch":2,"data":"AA=="}"#;
        assert_eq!((0..CREDIT).position(|_| w.heard(1, tiny).is_err()), Some(CREDIT / LEAST));
        // One that speaks and never hears what it is told.
        let w = Channels::new(End::Window);
        let _p = w.begin();
        let spoke = (1..=2 * MOST_WORDS as u64).position(|n| {
            let Ok(Heard::Opened(..)) = w.heard(1, &json!({"type": "way", "ch": n * 2, "open": {}}).to_string()) else {
                return true;
            };
            w.heard(1, &json!({"type": "way", "ch": n * 2, "error": ""}).to_string()).is_err()
        });
        assert_eq!(spoke, Some(MOST_WORDS));
        // Opened by the hundred, whatever they are answered.
        let w = Channels::new(End::Window);
        let _p = w.begin();
        let broke = (1..=MOST_KEPT as u64 + 1)
            .position(|n| w.heard(1, &json!({"type": "way", "ch": n * 2, "open": {}}).to_string()).is_err());
        assert_eq!(broke, Some(MOST_KEPT));
    }

    #[test]
    fn words_go_before_data_and_a_question_dropped_half_way_loses_nothing() {
        let w = Channels::new(End::Window);
        let mut p = w.begin();
        let mut c = w.open(&json!({})).expect("open");
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(std::pin::pin!(c.tx.send(Bytes::from(vec![7u8; PIECE + 5]))).as_mut().poll(&mut cx).is_ready());
        w.say(json!({"hello": {}}));
        assert_eq!(now(&mut p).iter().map(|l| l.len() > 200).collect::<Vec<_>>(), [false, false, true, false]);
        // Asked with nothing there, and dropped; then something is.
        assert!(std::pin::pin!(p.next()).as_mut().poll(&mut cx).is_pending());
        assert!(std::pin::pin!(c.tx.send(Bytes::from_static(b"abc"))).as_mut().poll(&mut cx).is_ready());
        assert_eq!(now(&mut p), [r#"{"type":"way","ch":1,"data":"YWJj"}"#]);
    }

    /// A line of `rate` bytes a second with `delay` there and back, always given as much as may go: the most a line of
    /// the session's waits behind the data once it has settled, and the rate reached.
    fn played(rate: f64, delay: f64) -> (f64, f64) {
        let start = Instant::now();
        let at = |t: f64| start + Duration::from_secs_f64(t);
        let mut pace = Pace::default();
        let (mut now, mut free, mut waits, mut done) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        let mut acks: VecDeque<(f64, u64)> = VecDeque::new();
        while now < 60.0 {
            while pace.room() {
                pace.sent(PIECE, at(now));
                free = free.max(now) + PIECE as f64 / rate;
                acks.push_back((free + delay, PIECE as u64));
                if now > 30.0 {
                    waits = waits.max(free - now);
                    done += PIECE as f64;
                }
            }
            let (t, n) = acks.pop_front().expect("something is on its way");
            now = t;
            assert!(pace.took(n, at(now)));
        }
        (waits, done / 30.0)
    }

    #[test]
    fn a_slow_line_keeps_the_session_s_words_quick_and_a_fast_one_is_used() {
        for (rate, most) in [(2_500_000.0, 0.045), (12_500_000.0, 0.045), (625_000.0, 0.08)] {
            let (waits, _) = played(rate, 0.05);
            assert!(waits < most, "at {rate} bytes a second a line waits {waits} s");
        }
        let (_, got) = played(12_500_000.0, 0.05);
        assert!(got > 6_000_000.0, "100 Mbit/s gave {got}");
        let (_, got) = played(1e9, 0.05);
        assert!(got > 25_000_000.0, "a fast line gave {got}");
    }
}
