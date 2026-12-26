//! The Phones dialog (Code Arena: Phones…, the gear's menu, and the link under `phone.enabled` in the Settings editor):
//! phones switched on and off, one more added, what each may do, and where this computer answers them. Beside it, a
//! notice in the window when a phone asks to be let in while the dialog is closed.
//!
//! It speaks the words of `local>computer` (docs/phone-protocol.md). `phone_cli::window` in the program takes them off
//! the way to the session's driver and says them to the process that answers phones, which the first word starts. So:
//!
//! - nothing is said before the dialog is opened, nothing while `phone.enabled` is off, and nothing in a window on
//!   another computer, where nobody takes the words off;
//! - a window whose dialog was never opened is told of a phone that asks all the same, unasked: `phone_wants` and
//!   `phone_wants_end` come over the line on which its session is lent to that process, and the driver hands them on.
//!   Its answer goes the way of the dialog's words, which begin with the dialog;
//! - once the dialog was opened in a window, that window is told of each change and of each phone that asks for its
//!   life, with the dialog open or closed: `phones` is said again when phones went off and on, and once when the
//!   process went (a newer program takes its place). It hears of a phone twice then, under one number, and shows it once;
//! - `phone.enabled` is a setting like others: `set_setting`, and what counts is what `settings` says then.
//!
//! Letting a phone in takes two acts, so that haste lets nobody in: the person says that the digits are those the phone
//! shows, and only then can Allow be pressed. Both are kept with the number of the phone they are about, so a phone that
//! takes another's place on the screen begins anew. Nothing has the keys when the question comes: Enter does nothing.

use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use floem::action::exec_after;
use floem::context::PaintCx;
use floem::event::{Event, EventListener};
use floem::keyboard::{Key, NamedKey};
use floem::peniko::Color;
use floem::peniko::kurbo::Rect;
use floem::reactive::{
    Memo, RwSignal, SignalGet, SignalUpdate, SignalWith, create_effect, create_memo, create_rw_signal,
};
use floem::style::{CursorStyle, Style, TextOverflow};
use floem::views::{Decorators, container, dyn_container, dyn_stack, empty, h_stack, label, scroll, v_stack};
use floem::{AnyView, IntoView, View, ViewId};
use floem_renderer::Renderer;
use serde_json::{Value, json};

use crate::icons::icon;
use crate::layers::{self, Place};
use crate::state::{Send, Ui};
use crate::widgets::popup::{self, At};
use crate::widgets::{MONO_FONT, SEMIBOLD, dialog, look, mix, pressable, tip, toast};

/// The command that opens the dialog.
pub const PHONES: &str = "codeArena.phones";
/// The setting it switches.
const ENABLED: &str = "phone.enabled";
const LISTEN: &str = "phone.listen";

const WIDTH: f64 = 620.0;
/// The most room a code's squares take, their white edge with them.
const SQUARES: f64 = 260.0;
/// The white edge round a code, in squares: a camera needs it.
const EDGE: usize = 4;

/// What a phone may do; each holds the ones before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Right {
    Look,
    Answer,
    Work,
}

impl Right {
    const ALL: [Right; 3] = [Right::Look, Right::Answer, Right::Work];

    fn name(self) -> &'static str {
        match self {
            Right::Look => "look",
            Right::Answer => "answer",
            Right::Work => "work",
        }
    }

    /// The names said for it: its own and those of the ones it holds.
    fn names(self) -> Vec<&'static str> {
        Right::ALL.into_iter().filter(|r| *r <= self).map(Right::name).collect()
    }

    /// The most of those named; none named: none.
    fn of(names: &Value) -> Option<Right> {
        let named = |r: &Right| names.as_array().is_some_and(|all| all.iter().any(|n| n == r.name()));
        Right::ALL.into_iter().rev().find(named)
    }

    fn title(self) -> &'static str {
        match self {
            Right::Look => "Read and follow",
            Right::Answer => "Answer and stop",
            Right::Work => "Write and start",
        }
    }

    /// What it lets a phone do beyond the ones before.
    fn sentence(self) -> &'static str {
        match self {
            Right::Look => {
                "It sees your chats and what the agent does in them, the files it changed, and your schedules. With this alone it changes nothing."
            }
            Right::Answer => {
                "It also answers the agent's questions: it allows a command or a change once, denies it, or makes a choice. And it stops what runs."
            }
            Right::Work => {
                "It also writes in your chats, begins new chats and tasks in the folders you trust, and runs your schedules. A new chat or task asks before each command and change. A chat of yours, and a task beside it, go on in the mode you gave that chat, and a schedule runs as you set it up."
            }
        }
    }

    /// All that a paired phone may do, in the list.
    fn all_of_it(self) -> &'static str {
        match self {
            Right::Look => "Reads only",
            Right::Answer => "Reads and answers",
            Right::Work => "Reads, answers, writes",
        }
    }
}

/// What no right gives.
const NEVER: &str = "Whatever you choose, a phone cannot allow a thing for always, change your settings, what you trust or who is signed in, or use a terminal.";

/// A paired phone.
#[derive(Clone, Debug, PartialEq)]
pub struct Phone {
    id: String,
    name: String,
    right: Option<Right>,
    added: i64,
    seen: i64,
    here: bool,
}

/// A name or an address that came over the network: one line, what is hidden in it written out.
fn plain(v: &Value) -> String {
    ca_pets::names::line(v.as_str().unwrap_or(""), 64)
}

impl Phone {
    fn of(v: &Value) -> Option<Phone> {
        Some(Phone {
            id: v["id"].as_str()?.to_string(),
            name: plain(&v["name"]),
            right: Right::of(&v["rights"]),
            added: v["added"].as_i64().unwrap_or(0),
            seen: v["seen"].as_i64().unwrap_or(0),
            here: v["here"] == true,
        })
    }

    /// When it was here last.
    fn seen_words(&self, now: i64) -> String {
        if self.here {
            return "Connected now".into();
        }
        match self.seen {
            0 => format!("Not here since it was paired, {}", since(self.added, now)),
            at => format!("Last here {}", since(at, now)),
        }
    }
}

/// How long ago, and from a month on the day itself.
fn since(at: i64, now: i64) -> String {
    const DAY: i64 = 86_400_000;
    let ago = now.saturating_sub(at).max(0);
    if ago < 60_000 {
        return "a moment ago".into();
    }
    if ago > 30 * DAY {
        return day(at);
    }
    crate::tasks_panel::ago(ago as u64)
}

fn day(at: i64) -> String {
    let time = chrono::DateTime::from_timestamp_millis(at).filter(|_| at > 0);
    time.map_or("long ago".into(), |t| t.with_timezone(&chrono::Local).format("on %-d %B %Y").to_string())
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// The phones, and where this computer answers them, as `phones` said it last.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Said {
    phones: Vec<Phone>,
    addresses: Vec<String>,
    /// This computer's that count as public, where it has no other: the person may say that the network is theirs.
    public: Vec<String>,
    port: u64,
    /// What is wrong with it (no address, a port taken).
    text: String,
}

impl Said {
    fn of(m: &Value) -> Said {
        let all = |k: &str| m[k].as_array().cloned().unwrap_or_default();
        Said {
            phones: all("phones").iter().filter_map(Phone::of).collect(),
            addresses: all("addresses").iter().map(plain).collect(),
            public: all("public").iter().map(plain).collect(),
            port: m["port"].as_u64().unwrap_or(0),
            text: m["text"].as_str().unwrap_or("").to_string(),
        }
    }
}

/// A phone that asks to be let in.
#[derive(Clone, Debug, PartialEq)]
pub struct Want {
    number: u64,
    name: String,
    address: String,
    /// A new phone's; none: a paired one that was away for long.
    digits: Option<String>,
    /// When that one was here last.
    seen: i64,
    /// That one's id in the list, and what it may do. None: a program of before does not say it.
    id: Option<String>,
    right: Option<Right>,
}

impl Want {
    fn of(m: &Value) -> Option<Want> {
        Some(Want {
            number: m["number"].as_u64()?,
            name: Some(plain(&m["name"])).filter(|n| !n.is_empty()).unwrap_or("A phone with no name".into()),
            address: plain(&m["address"]),
            digits: m["digits"].as_str().map(spaced),
            seen: m["seen"].as_i64().unwrap_or(0),
            id: m["id"].as_str().map(str::to_string),
            right: Right::of(&m["rights"]),
        })
    }

    /// The same phone's question, told on the other way too: what one of them leaves out is no difference.
    fn same(&self, other: &Want) -> bool {
        let who = |w: &Want| (w.number, w.name.clone(), w.address.clone(), w.digits.clone(), w.seen);
        who(self) == who(other) && (self.id.is_none() || other.id.is_none() || self.id == other.id)
    }

    /// What it is offered in the question, and the most it can be given there. A new phone: all three, each to be
    /// switched off. One that was away: what it had, for the answer sets it anew, and what was taken from it meanwhile
    /// does not come back; one that is not known by its id, nor by its name and time, gets the least.
    fn offered(&self, said: &Said) -> Right {
        if self.digits.is_some() {
            return Right::Work;
        }
        if let Some(id) = &self.id {
            let now = said.phones.iter().find(|p| p.id == *id).map(|p| p.right.unwrap_or(Right::Look));
            return match (self.right, now) {
                (Some(had), Some(now)) => had.min(now),
                (had, now) => had.or(now).unwrap_or(Right::Look),
            };
        }
        let mut same = said.phones.iter().filter(|p| p.name == self.name && p.seen.max(p.added) == self.seen);
        match (same.next(), same.next()) {
            (Some(p), None) => p.right.unwrap_or(Right::Look),
            _ => Right::Look,
        }
    }
}

/// Six digits as both sides show them: 493 201.
fn spaced(digits: &str) -> String {
    let digits = ca_pets::names::line(digits, 8);
    match digits.is_ascii() && digits.len() == 6 {
        true => format!("{} {}", &digits[..3], &digits[3..]),
        false => digits,
    }
}

/// A code's squares, the dark ones laid together into as few boxes as is easily done: (x, y, width, height).
#[derive(Clone, Debug, PartialEq)]
struct Squares {
    size: usize,
    dark: Vec<(usize, usize, usize, usize)>,
}

impl Squares {
    /// From a text of `size` times `size` signs, row by row; none: that is no code.
    fn of(size: &Value, dark: &Value) -> Option<Squares> {
        let size = usize::try_from(size.as_u64()?).ok().filter(|s| (21..=177).contains(s))?;
        let signs = dark.as_str()?.as_bytes();
        if signs.len() != size * size || signs.iter().any(|c| !matches!(c, b'0' | b'1')) {
            return None;
        }
        let is_dark = |x: usize, y: usize| signs[y * size + x] == b'1';
        let mut dark: Vec<(usize, usize, usize, usize)> = Vec::new();
        // Where in `dark` the boxes that reach down to the row before are.
        let mut above: Vec<usize> = Vec::new();
        for y in 0..size {
            let (mut x, mut here) = (0, Vec::new());
            while x < size {
                let from = x;
                while x < size && is_dark(x, y) {
                    x += 1;
                }
                if x == from {
                    x += 1;
                    continue;
                }
                // The same run in the row above grows down by one.
                match above.iter().find(|at| dark[**at].0 == from && dark[**at].2 == x - from) {
                    Some(at) => {
                        dark[*at].3 += 1;
                        here.push(*at);
                    }
                    None => {
                        dark.push((from, y, x - from, 1));
                        here.push(dark.len() - 1);
                    }
                }
            }
            above = here;
        }
        Some(Squares { size, dark })
    }

    /// How large one square is drawn: whole pixels, so that all are the same.
    fn cell(&self) -> f64 {
        (SQUARES / (self.size + 2 * EDGE) as f64).floor().max(1.0)
    }

    fn side(&self) -> f64 {
        self.cell() * (self.size + 2 * EDGE) as f64
    }
}

/// The code on the screen.
#[derive(Clone, Debug, PartialEq)]
enum Code {
    /// Asked for with the word of this number.
    Asked {
        n: u64,
        again: bool,
    },
    Shown {
        text: String,
        squares: Option<Rc<Squares>>,
        again: bool,
    },
    /// It holds no more, or none came: why.
    Over(String),
}

/// How the window stands with the process that answers phones.
#[derive(Clone, Debug, PartialEq)]
enum Link {
    /// Nothing was said to it.
    None,
    /// `phones` was said, with this number.
    Asked(u64),
    Up,
    /// It did not come, or it went: why.
    Down(String),
}

/// The person's answer to a question on the screen, until the process says that the question is over.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Answered {
    number: u64,
    yes: bool,
}

/// This part's state.
#[derive(Clone, Copy)]
pub struct Phones {
    open: RwSignal<bool>,
    link: RwSignal<Link>,
    said: RwSignal<Rc<Said>>,
    code: RwSignal<Option<Code>>,
    wants: RwSignal<Vec<Want>>,
    /// The person said that the phone of this number shows the digits (or is in their hand).
    sure: RwSignal<Option<u64>>,
    /// The right chosen for the phone of this number, where it is not the one offered.
    chosen: RwSignal<Option<(u64, Right)>>,
    answered: RwSignal<Option<Answered>>,
    /// The switch was pressed, or phones went off, and it is not done yet: what it is to be.
    switching: RwSignal<Option<bool>>,
    /// The agent works: the switch waits for its turn's end.
    deferred: RwSignal<bool>,
    /// What was done, or could not be, and whether it is bad.
    note: RwSignal<Option<(String, bool)>>,
    /// The dialog was opened in this window: from then on it hears all the process says, with the dialog closed too.
    opened: RwSignal<bool>,
    /// The process was looked for once more by itself since the dialog was opened or phones were switched on.
    retried: RwSignal<bool>,
    /// Phones were on when the settings were said last.
    was_on: RwSignal<bool>,
    /// When phones went off with nobody to tell this window that what listened has ended.
    off_at: RwSignal<Option<i64>>,
    /// The time the dialog's words are written for; it goes on while the dialog is open.
    clock: RwSignal<i64>,
    /// The timer that moves the clock is set.
    ticking: RwSignal<bool>,
    /// It was there once: the program may hold its line of then, and refuse the first word after it went.
    known: RwSignal<bool>,
    /// The numbers that were answered here and are over: the other way may still tell of one of them, late.
    settled: RwSignal<Vec<u64>>,
    /// The notice in the window: the phone it is about, and the toast.
    notice: RwSignal<Option<(u64, u64)>>,
    /// The number of the last word said.
    last: RwSignal<u64>,
    /// The dialog's layer, which has the keys while it is open.
    view: RwSignal<Option<ViewId>>,
}

impl crate::ext::State for Phones {
    fn new(ui: Ui) -> Phones {
        let c = ui.scope;
        Phones {
            open: c.create_rw_signal(false),
            link: c.create_rw_signal(Link::None),
            said: c.create_rw_signal(Rc::new(Said::default())),
            code: c.create_rw_signal(None),
            wants: c.create_rw_signal(Vec::new()),
            sure: c.create_rw_signal(None),
            chosen: c.create_rw_signal(None),
            answered: c.create_rw_signal(None),
            switching: c.create_rw_signal(None),
            deferred: c.create_rw_signal(false),
            note: c.create_rw_signal(None),
            opened: c.create_rw_signal(false),
            retried: c.create_rw_signal(false),
            was_on: c.create_rw_signal(false),
            off_at: c.create_rw_signal(None),
            clock: c.create_rw_signal(0),
            ticking: c.create_rw_signal(false),
            known: c.create_rw_signal(false),
            settled: c.create_rw_signal(Vec::new()),
            notice: c.create_rw_signal(None),
            last: c.create_rw_signal(0),
            view: c.create_rw_signal(None),
        }
    }
}

fn me(ui: Ui) -> Phones {
    ui.state::<Phones>()
}

/// Sets a signal only when its value changes.
fn put<T: PartialEq + 'static>(signal: RwSignal<T>, value: T) {
    if signal.with_untracked(|was| *was != value) {
        signal.set(value);
    }
}

/// Whether phones are on, as the session said the settings last.
fn on(ui: Ui) -> bool {
    crate::settings::now(ui, "phone.enabled", None) == true
}

/// Says a word to the process, with a number of its own: that number. Every word goes through here, and none goes
/// while phones are off or from a window on another computer.
fn say(ui: Ui, send: &Send, mut word: Value) -> Option<u64> {
    if !on(ui) || crate::remote::is_on_host(ui) {
        return None;
    }
    let s = me(ui);
    let n = s.last.get_untracked() + 1;
    s.last.set(n);
    word["n"] = json!(n);
    send(word);
    Some(n)
}

/// The first word, which starts the process or finds it; again after it went.
fn begin(ui: Ui, send: &Send) {
    let s = me(ui);
    if matches!(s.link.get_untracked(), Link::None | Link::Down(_))
        && let Some(n) = say(ui, send, json!({"type": "phones"}))
    {
        s.link.set(Link::Asked(n));
    }
}

pub fn open(ui: Ui, send: &Send) {
    let s = me(ui);
    if !s.open.get_untracked() {
        popup::close(ui);
        put(s.note, None);
        put(s.retried, false);
        put(s.opened, true);
        s.clock.set(now());
        s.open.set(true);
        notice(ui);
        clock_goes(ui);
    }
    begin(ui, send);
}

/// How often the dialog's clock goes on while it is open: "5 min ago" is then never far from true.
const TICK: Duration = Duration::from_secs(15);
/// How long what listens for phones may go on after they were switched off: it looks at the settings by itself.
const ENDS_WITHIN: i64 = 60_000;

/// The clock's timer, one at a time, and none once the dialog is closed.
fn clock_goes(ui: Ui) {
    let s = me(ui);
    if s.ticking.get_untracked() {
        return;
    }
    s.ticking.set(true);
    exec_after(TICK, move |_| ticked(ui));
}

fn ticked(ui: Ui) {
    let s = me(ui);
    s.ticking.set(false);
    if s.open.get_untracked() {
        s.clock.set(now());
        clock_goes(ui);
    }
}

/// The code on the screen ends with the dialog, and on the way back from it.
fn code_away(ui: Ui, send: &Send) {
    let s = me(ui);
    if matches!(s.code.get_untracked(), Some(Code::Asked { .. } | Code::Shown { .. })) {
        say(ui, send, json!({"type": "phone_code_end"}));
    }
    put(s.code, None);
    put(s.note, None);
}

fn close(ui: Ui, send: &Send) {
    let s = me(ui);
    if !s.open.get_untracked() {
        return;
    }
    code_away(ui, send);
    put(s.sure, None);
    s.open.set(false);
    // A phone that still asks is told of in the window again.
    notice(ui);
}

/// A code asked for: for one more phone, or (`again`) for one that is paired and does not find this computer.
fn add(ui: Ui, send: &Send, again: bool) {
    let s = me(ui);
    let word = if again { json!({"type": "phone_code", "again": true}) } else { json!({"type": "phone_code"}) };
    put(s.note, None);
    if let Some(n) = say(ui, send, word) {
        s.code.set(Some(Code::Asked { n, again }));
    }
}

/// The right the question about this phone stands at, never more than it is offered. Followed.
fn right_for(s: Phones, w: &Want) -> Right {
    let most = s.said.with(|said| w.offered(said));
    let chosen = s.chosen.get().filter(|(n, _)| *n == w.number).map(|(_, r)| r);
    chosen.unwrap_or(most).min(most)
}

/// Let in with the right that is shown, or not. A yes counts only after the person said that this phone, by its
/// number, is the one before them; and only for a phone that still asks.
fn answer(ui: Ui, send: &Send, number: u64, yes: bool) {
    let s = me(ui);
    let Some(w) = s.wants.with_untracked(|all| all.iter().find(|w| w.number == number).cloned()) else { return };
    let waits = s.answered.with_untracked(|a| a.is_some_and(|a| a.number == number));
    if waits || (yes && s.sure.get_untracked() != Some(number)) {
        return;
    }
    let rights = if yes { floem::reactive::untrack(|| right_for(s, &w)).names() } else { Vec::new() };
    if say(ui, send, json!({"type": "phone_allow", "number": number, "rights": rights})).is_some() {
        s.answered.set(Some(Answered { number, yes }));
    }
}

/// A right's box pressed in the question: one that is taken away takes those after it along, one that is given brings
/// those before it. Reading alone cannot be taken away: that is Deny.
fn pressed(now: Right, box_of: Right) -> Right {
    match (box_of, now >= box_of) {
        (Right::Look, _) => now,
        (Right::Answer, true) => Right::Look,
        (Right::Work, true) => Right::Answer,
        (right, false) => right,
    }
}

/// Phones switched on or off: the person's setting, which the session writes and says.
fn switch(ui: Ui, send: &Send, to: bool) {
    let s = me(ui);
    if crate::remote::is_on_host(ui) || fixed(ui).is_some() {
        return;
    }
    put(s.note, None);
    put(s.deferred, false);
    s.switching.set(Some(to));
    send(json!({"type": "set_setting", "key": ENABLED, "value": to}));
}

/// The address that is offered where phones are answered on none: it counts as public, and the network may be the
/// person's own all the same.
fn offered(ui: Ui) -> Option<String> {
    me(ui).said.with(|said| if said.addresses.is_empty() { said.public.first().cloned() } else { None })
}

/// The person said that the network is theirs: the address is named in the setting, and what listens looks again.
fn answer_there(ui: Ui, send: &Send, address: &str) {
    if crate::remote::is_on_host(ui) {
        return;
    }
    send(json!({"type": "set_setting", "key": LISTEN, "value": [address]}));
}

/// Why the switch cannot be pressed: something else than the person's own file says it.
fn fixed(ui: Ui) -> Option<String> {
    let from = ui.state::<crate::settings::Settings>().said.with(|s| s.sources.get(ENABLED).cloned())?;
    match from.as_str()? {
        "managed" => Some("This is set by the file of whoever manages this computer.".into()),
        from => from.strip_prefix("env:").map(|name| format!("The environment variable {name} sets this.")),
    }
}

/// The settings were said: phones may be on or off since, by this dialog, a terminal or the file itself.
fn settings_came(ui: Ui, send: &Send) {
    let s = me(ui);
    if crate::remote::is_on_host(ui) {
        return;
    }
    let up = matches!(s.link.get_untracked(), Link::Up | Link::Asked(_));
    if on(ui) {
        if s.switching.get_untracked() == Some(true) {
            s.switching.set(None);
            put(s.deferred, false);
        }
        // Off that has not come to its end is taken back with it.
        if s.switching.get_untracked() == Some(false) && !s.deferred.get_untracked() && up {
            s.switching.set(None);
        }
        put(s.was_on, true);
        put(s.off_at, None);
        // A window that was told of phones is told again once they are on again, with the dialog closed too.
        let anew = s.opened.get_untracked() && s.link.get_untracked() == Link::None;
        if anew {
            put(s.retried, false);
        }
        if s.open.get_untracked() || anew {
            begin(ui, send);
        }
        // One that was told of before the settings were.
        notice(ui);
    } else {
        // Off, and no line whose end would tell this window that nothing listens any more: a minute is given.
        if s.was_on.get_untracked() && s.link.get_untracked() == Link::None {
            s.off_at.set(Some(now()));
        }
        put(s.was_on, false);
        // No answer goes out any more, and a window with no line of its own hears no end of the question.
        no_wants(s);
        notice(ui);
        if s.switching.get_untracked() != Some(true) {
            put(s.deferred, false);
            // What listens looks at the settings by itself, and ends then: until it did, that is what is said.
            put(s.switching, up.then_some(false));
        }
    }
}

/// No phone asks here any more, and nothing said of one holds.
fn no_wants(s: Phones) {
    put(s.wants, Vec::new());
    put(s.answered, None);
    put(s.sure, None);
    put(s.chosen, None);
}

/// The process went, or phones are off: nothing it said holds any more.
fn link_gone(ui: Ui, send: &Send, why: String) {
    let s = me(ui);
    let was_up = s.link.get_untracked() == Link::Up;
    let is_on = on(ui);
    put(s.link, if is_on { Link::Down(why) } else { Link::None });
    if !is_on && s.switching.get_untracked() == Some(false) {
        s.switching.set(None);
    }
    // What was done before is not said beside the word that the process went.
    put(s.note, None);
    // Another process counts from the beginning: nothing said of a number holds for its phones.
    no_wants(s);
    put(s.settled, Vec::new());
    if s.code.with_untracked(Option::is_some) {
        let over = "What answers phones has ended, and this code with it. Show a new one.";
        put(s.code, is_on.then(|| Code::Over(over.into())));
    }
    notice(ui);
    put(s.off_at, None);
    // It may have made room for a newer version of itself: looked for once, with the dialog closed too, so that the
    // window goes on being told of phones; then only when it is asked for.
    if is_on && was_up && !s.retried.get_untracked() {
        s.retried.set(true);
        begin(ui, send);
    }
}

/// The window's notice as it has to be: one for the first phone that asks while the dialog is closed, else none.
/// True: a new one.
fn notice(ui: Ui) -> bool {
    let s = me(ui);
    let asks = (!s.open.get_untracked() && on(ui)).then(|| s.wants.with_untracked(|w| w.first().cloned())).flatten();
    let shown = s.notice.get_untracked();
    if shown.map(|(number, _)| number) == asks.as_ref().map(|w| w.number) {
        return false;
    }
    if let Some((_, id)) = shown {
        toast::dismiss(ui, id);
    }
    s.notice.set(asks.as_ref().map(|w| {
        let id = toast::warning_of(&notice_words(w)).source("Phones").sticky().action("Look at It…", open).show_in(ui);
        (w.number, id)
    }));
    asks.is_some()
}

/// The name last: one that is written from right to left would turn a sentence that begins with it.
fn notice_words(w: &Want) -> String {
    match w.digits {
        Some(_) => format!("A phone asks to be let in: {}.", w.name),
        None => format!("A phone that was away for a long time asks to be let in again: {}.", w.name),
    }
}

/// A phone asks. A window hears it on one way or on two, under the same number.
fn want_came(ui: Ui, w: Want) {
    let s = me(ui);
    if crate::remote::is_on_host(ui) || s.settled.with_untracked(|all| all.contains(&w.number)) {
        return;
    }
    let known = s.wants.with_untracked(|all| all.iter().find(|x| x.same(&w)).cloned());
    if let Some(known) = known {
        if known.id.is_none() && w.id.is_some() {
            s.wants.update(|all| all.iter_mut().filter(|x| x.number == w.number).for_each(|x| *x = w.clone()));
        }
        return;
    }
    // What was said of this number was said of another phone.
    put(s.sure, s.sure.get_untracked().filter(|n| *n != w.number));
    put(s.chosen, s.chosen.get_untracked().filter(|(n, _)| *n != w.number));
    s.wants.update(|all| {
        all.retain(|x| x.number != w.number);
        all.push(w.clone());
        all.sort_by_key(|w| w.number);
    });
    if s.open.get_untracked() {
        popup::close(ui);
    }
    // The one of whoever shows a code comes to who looks at it, here or in another window or a terminal: only a phone
    // that comes back by itself is told of on the desktop.
    let new = notice(ui) && w.digits.is_none();
    if new || s.open.get_untracked() {
        crate::notify::call(ui, "Code Arena: a phone waits for you", &notice_words(&w));
    }
}

/// It does not ask any more.
fn want_over(ui: Ui, number: u64) {
    let s = me(ui);
    let Some(w) = s.wants.with_untracked(|all| all.iter().find(|w| w.number == number).cloned()) else { return };
    let mine = s.answered.get_untracked().filter(|a| a.number == number);
    // Without an answer from here it may only be the session's own line that broke: on the next one the same phone, under
    // the same number, is told of anew.
    if mine.is_some() {
        s.settled.update(|all| all.push(number));
    }
    s.wants.update(|all| all.retain(|w| w.number != number));
    put(s.answered, s.answered.get_untracked().filter(|a| a.number != number));
    put(s.sure, s.sure.get_untracked().filter(|n| *n != number));
    if s.open.get_untracked() {
        s.note.set(Some(match mine {
            Some(Answered { yes: true, .. }) => (format!("Let in: {}.", w.name), false),
            Some(_) => (format!("Not let in: {}.", w.name), false),
            None => (format!("Not let in here, and it does not ask any more: {}.", w.name), false),
        }));
    }
    notice(ui);
}

/// Why a code is over, in words; none: the dialog goes back to the list.
fn over(why: &str) -> Option<&'static str> {
    match why {
        "used" => None,
        "two_phones" => Some(
            "Two phones came with this code: somebody else has read it. Neither was let in. Show a new one, where nobody else sees the screen.",
        ),
        "closed" => Some("A newer code was made in another window or a terminal, so this one is over."),
        _ => Some("The two minutes are over, and so is this code."),
    }
}

fn code_over(ui: Ui, why: &str) {
    let s = me(ui);
    // One that is asked for already is another: the end is of the one before it.
    if matches!(s.code.get_untracked(), Some(Code::Shown { again: false, .. })) {
        s.code.set(over(why).map(|w| Code::Over(w.into())));
    }
}

fn failed(ui: Ui, send: &Send, m: &Value) {
    let s = me(ui);
    let text = m["text"].as_str().unwrap_or("").to_string();
    let n = m["n"].as_u64();
    match m["of"].as_str().unwrap_or("") {
        // With no number it is no answer: the process went.
        "phones" if n.is_none() => link_gone(ui, send, text),
        "phones" => {
            if matches!(s.link.get_untracked(), Link::Asked(asked) if Some(asked) == n) {
                link_gone(ui, send, text);
                // Said on the line of a process that is gone: the next word starts one.
                if s.known.get_untracked() {
                    s.known.set(false);
                    begin(ui, send);
                }
            }
        }
        "phone_code" => {
            if matches!(s.code.get_untracked(), Some(Code::Asked { n: asked, .. }) if Some(asked) == n) {
                s.code.set(Some(Code::Over(text)));
            }
        }
        // The dialog may be closed by now: nobody waits for it.
        "phone_code_end" => {}
        of => {
            // Whatever went wrong, the process has settled it, or knows no such phone (any more): where no end was
            // heard, the question goes with this.
            if of == "phone_allow"
                && let Some(a) = s.answered.get_untracked()
            {
                put(s.answered, None);
                s.wants.update(|all| all.retain(|w| w.number != a.number));
                notice(ui);
            }
            if s.open.get_untracked() {
                s.note.set(Some((text, true)));
            }
        }
    }
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: Ui, _send: &Send) {
    layers::add(Place::Over, "phones", 30, layer);
    crate::commands::add(crate::commands::command(PHONES, "Code Arena", "Phones…", open));
    crate::menus::add(
        crate::menus::Menu::Manage,
        crate::menus::item(PHONES).title("Phones...").group("6_phones").order(1),
    );
    // After the settings' own part took them in.
    crate::ext::after("phones", |ui, m, send| {
        if m["type"] == "settings" {
            settings_came(ui, send);
        }
    });
}

/// The process' words, taken away from the rest of the window, and what the session says of the switch.
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let s = me(ui);
    match m["type"].as_str().unwrap_or("") {
        "phones" => {
            put(s.said, Rc::new(Said::of(m)));
            put(s.link, Link::Up);
            put(s.known, true);
        }
        "phone_code" => {
            if let Some(Code::Asked { n, again }) = s.code.get_untracked()
                && m["n"].as_u64() == Some(n)
            {
                let squares = Squares::of(&m["size"], &m["dark"]).map(Rc::new);
                let text = m["text"].as_str().unwrap_or("").to_string();
                s.code.set(Some(Code::Shown { text, squares, again }));
            }
        }
        "phone_code_end" => code_over(ui, m["why"].as_str().unwrap_or("")),
        "phone_wants" => {
            if let Some(w) = Want::of(m) {
                want_came(ui, w);
            }
        }
        "phone_wants_end" => want_over(ui, m["number"].as_u64().unwrap_or(0)),
        "phone_error" => failed(ui, send, m),
        "deferred" if m["key"] == ENABLED => {
            if s.switching.with_untracked(Option::is_some) {
                put(s.deferred, true);
            }
            return false;
        }
        "setting_refused" if m["key"] == ENABLED => {
            if s.switching.with_untracked(Option::is_some) {
                s.switching.set(None);
                put(s.deferred, false);
                s.note.set(Some((format!("Not switched: {}", m["error"].as_str().unwrap_or("")), true)));
            }
            return false;
        }
        _ => return false,
    }
    true
}

/// How phones stand on this computer: the line under the switch.
/// `may_listen`: phones went off less than a minute ago, and nobody tells this window when what listened has ended.
fn stands(is_on: bool, switching: Option<bool>, deferred: bool, link: &Link, said: &Said, may_listen: bool) -> String {
    match (switching, is_on, link) {
        (Some(_), ..) if deferred => "The agent works now: this is done when its turn ends.".into(),
        (Some(true), ..) => "Switching on…".into(),
        (Some(false), ..) => "Switching off… What listens for phones ends now.".into(),
        (None, false, _) if may_listen => "Phones are switched off. What listened for them ends within seconds.".into(),
        (None, false, _) if !said.phones.is_empty() => {
            "Phones cannot connect. Nothing listens for one. Those that are paired stay so for when it is on again."
                .into()
        }
        (None, false, _) => "Phones cannot connect. Nothing listens for one.".into(),
        (None, true, Link::Up) if said.addresses.is_empty() => said.text.clone(),
        (None, true, Link::Up) => {
            let at = format!("This computer listens on {}, port {}.", said.addresses.join(", "), said.port);
            if said.text.is_empty() { at } else { format!("{at} {}", said.text) }
        }
        (None, true, Link::Down(why)) => why.clone(),
        (None, true, _) => "Looking at where phones are answered…".into(),
    }
}

/// Whether what listened for phones may still do so at `at`, though they are off.
fn may_listen(off_at: Option<i64>, at: i64) -> bool {
    off_at.is_some_and(|off| at.saturating_sub(off) < ENDS_WITHIN)
}

// The views.

/// Words that go on in the next line where there is no more room.
fn words(ui: Ui, text: impl Fn() -> String + 'static) -> impl IntoView {
    let t = ui.colors;
    label(text).style(move |s| {
        s.font_size(look::TEXT_SM)
            .line_height(1.45)
            .color(t.get().desc)
            .text_overflow(TextOverflow::Wrap)
            .min_width(0.0)
    })
}

fn title(text: impl Fn() -> String + 'static) -> impl IntoView {
    label(text).style(|s| s.font_size(look::TEXT_LG).font_weight(*SEMIBOLD).text_overflow(TextOverflow::Wrap))
}

/// A button whose words may change; given up (dimmed, and a press does nothing) while `able` says no.
fn press(
    ui: Ui,
    words: impl Fn() -> String + 'static,
    primary: bool,
    able: impl Fn() -> bool + Copy + 'static,
    on: impl Fn() + 'static,
) -> impl IntoView {
    let t = ui.colors;
    let tone = if primary { dialog::Tone::Default } else { dialog::Tone::Other };
    pressable(label(words), move || {
        if able() {
            on();
        }
    })
    .style(move |s| {
        let mut c = t.get();
        if !able() {
            for colour in
                [&mut c.button_bg, &mut c.button_fg, &mut c.button2_bg, &mut c.button2_fg, &mut c.button_border]
            {
                *colour = mix(*colour, c.widget, 0.5);
            }
            (c.button_hover, c.button2_hover) = (c.button_bg, c.button2_bg);
        }
        let s = dialog::button_look(s, &c, tone, false).apply_if(!able(), |s| s.cursor(CursorStyle::Default));
        if primary { look::focus_ring_on_accent(s, &c) } else { look::focus_ring(s, &c) }
    })
}

fn filler() -> impl IntoView {
    empty().style(|s| s.flex_grow(1.0_f32))
}

/// The row at a page's foot.
fn foot(s: Style) -> Style {
    s.width_full().gap(look::GAP).items_center().margin_top(look::GAP_SM)
}

/// The line that says what was done, or could not be. With `keeps` it has its room while there is nothing to say, so
/// that no button moves away from under the pointer as it comes and goes.
fn noted(ui: Ui, keeps: impl Fn() -> bool + 'static) -> impl IntoView {
    let (s, t) = (me(ui), ui.colors);
    label(move || s.note.get().map(|(text, _)| text).unwrap_or_default()).style(move |st| {
        let c = t.get();
        let bad = s.note.with(|n| n.as_ref().map(|(_, bad)| *bad));
        st.width_full()
            .font_size(look::TEXT_SM)
            .line_height(1.45)
            .text_overflow(TextOverflow::Wrap)
            .color(if bad == Some(true) { c.error } else { c.ok })
            .min_height(look::TEXT_SM as f64 * 1.45)
            .apply_if(bad.is_none() && !keeps(), |s| s.hide())
    })
}

/// The switch at the top of the list.
fn the_switch(ui: Ui, send: Send) -> impl IntoView {
    let (s, t) = (me(ui), ui.colors);
    // Where it is to be stands at once, before the session has written it.
    let on = crate::settings::memo(ui, "phone.enabled", || None);
    let lit = create_memo(move |_| s.switching.get().unwrap_or(on.get() == true));
    // While it goes off it can be switched on again.
    let able = create_memo(move |_| s.switching.get() != Some(true) && !s.deferred.get() && fixed(ui).is_none());
    let knob = empty().style(move |s| {
        let c = t.get();
        let knob = if lit.get() { c.button_fg } else { c.icon };
        let knob = if able.get() { knob } else { mix(knob, c.widget, 0.5) };
        s.width(14.0).height(14.0).border_radius(crate::PILL).background(knob)
    });
    pressable(container(knob), move || {
        if able.get_untracked() {
            switch(ui, &send, !lit.get_untracked());
        }
    })
    .style(move |s| {
        let c = t.get();
        let dim = |colour| if able.get() { colour } else { mix(colour, c.widget, 0.5) };
        let s = s
            .width(36.0)
            .height(look::H_SM)
            .padding_horiz(2.0)
            .items_center()
            .border(1.0)
            .border_radius(crate::PILL)
            // A theme of high contrast has the accent in its border alone.
            .border_color(dim(match lit.get() {
                true if c.button_border.a > 0 => c.button_border,
                true => c.button_bg,
                false => c.input_border,
            }))
            .background(dim(if lit.get() { c.button_bg } else { c.input_bg }))
            .flex_shrink(0.0_f32)
            .apply_if(lit.get(), |s| s.justify_end())
            .apply_if(able.get(), |s| s.cursor(CursorStyle::Pointer));
        look::focus_ring(s, &c)
    })
}

/// What a phone may do, in the list: a press opens the three to choose from.
fn chooser(ui: Ui, send: Send, id: String, right: Option<Right>) -> impl IntoView {
    let (s, t) = (me(ui), ui.colors);
    let shown = right.map_or("Nothing", Right::all_of_it);
    let view = h_stack((
        label(move || shown).style(|s| s.flex_grow(1.0_f32).min_width(0.0).text_ellipsis()),
        icon("chevron-down", 14.0).style(move |s| s.color(t.get().icon).flex_shrink(0.0_f32)),
    ));
    let at = view.id();
    let view = pressable(view, move || {
        let rows = Right::ALL.into_iter().map(|r| {
            let (send, id) = (send.clone(), id.clone());
            let run = move || {
                if right != Some(r) {
                    put(me(ui).note, None);
                    say(ui, &send, json!({"type": "phone_rights", "id": id, "rights": r.names()}));
                }
            };
            popup::entry(r.all_of_it(), run).radio(right == Some(r)).into()
        });
        let place = At::under(at);
        let place = match s.view.get_untracked() {
            Some(view) => place.back(view),
            None => place,
        };
        popup::open(ui, place, rows.collect());
    });
    let view = view.style(move |s| {
        let c = t.get();
        let s = s
            .width(176.0)
            .height(look::H_LG)
            .gap(4.0)
            .padding_horiz(look::GAP)
            .items_center()
            .flex_shrink(0.0_f32)
            .font_size(look::TEXT_SM)
            .border(1.0)
            .border_radius(look::R_MD)
            .border_color(c.input_border)
            .background(c.input_bg)
            .color(c.input_fg)
            .cursor(CursorStyle::Pointer);
        look::focus_ring(s, &c)
    });
    tip::tooltip(view, || label(|| "What this phone may do"))
}

/// What taking a phone away does not do.
const KEY_STAYS: &str = "If you signed in to Arena on a phone, its key for Arena still works: take that back in Arena, under Your account, API keys, where it is called \u{201c}Code Arena on\u{2026}\u{201d} with \u{201c}(phone)\u{201d} at its end.";

fn remove(ui: Ui, send: &Send, p: &Phone) {
    let (id, send) = (p.id.clone(), send.clone());
    let ask = dialog::ask(&format!("Remove {}?", p.name))
        .detail(&format!("It cannot connect to this computer any more, from this moment. {KEY_STAYS}"))
        .button("Remove")
        .destructive();
    ask_from(ui, ask, move || {
        say(ui, &send, json!({"type": "phone_remove", "id": id}));
    });
}

fn remove_all(ui: Ui, send: &Send) {
    let send = send.clone();
    let ask = dialog::ask("Remove every phone?")
        .detail(&format!(
            "None can connect any more, from this moment, and this computer gets a new key: no old code and no old pairing holds. {KEY_STAYS}"
        ))
        .button("Remove All")
        .destructive();
    ask_from(ui, ask, move || {
        say(ui, &send, json!({"type": "phone_remove", "all": true}));
    });
}

fn ask_from(ui: Ui, ask: dialog::Dialog, yes: impl FnOnce() + 'static) {
    let s = me(ui);
    let ask = match s.view.get_untracked() {
        Some(view) => ask.back(view),
        None => ask,
    };
    ask.open(ui, move |a| {
        if a.yes() {
            put(s.note, None);
            yes();
        }
    });
}

fn phone_row(ui: Ui, send: Send, p: Phone) -> AnyView {
    let t = ui.colors;
    let here = p.here;
    let clock = me(ui).clock;
    let (name, seen) = (p.name.clone(), p.clone());
    let mark = icon("device-mobile", 16.0).style(move |s| {
        let c = t.get();
        s.flex_shrink(0.0_f32).color(if here { c.ok } else { c.icon })
    });
    let who = v_stack((
        label(move || name.clone()).style(|s| s.font_weight(*SEMIBOLD).text_ellipsis().min_width(0.0).max_width_full()),
        label(move || seen.seen_words(clock.get())).style(move |s| {
            let c = t.get();
            s.font_size(look::TEXT_SM).color(if here { c.ok } else { c.desc })
        }),
    ))
    .style(|s| s.gap(2.0).flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0));
    let choose = chooser(ui, send.clone(), p.id.clone(), p.right);
    let away = crate::widgets::action(t, "trash", move || remove(ui, &send, &p));
    let away = tip::tooltip(away, || label(|| "Remove this phone"));
    h_stack((mark, who, choose, away))
        .style(move |s| {
            s.width_full()
                .gap(look::GAP_LG)
                .items_center()
                .padding_horiz(look::GAP_LG)
                .padding_vert(look::GAP)
                .hover(|s| s.background(t.get().list_hover))
        })
        .into_any()
}

/// The list of phones, or that there is none.
fn list(ui: Ui, send: Send) -> impl IntoView {
    let (s, t) = (me(ui), ui.colors);
    let phones = create_memo(move |_| s.said.with(|said| said.phones.clone()));
    let none = create_memo(move |_| phones.with(Vec::is_empty));
    let rows = dyn_stack(
        move || phones.get(),
        // Another row for a phone that changed: what it is built from is in its key.
        |p| (p.id.clone(), p.name.clone(), p.right, p.seen, p.here),
        move |p| phone_row(ui, send.clone(), p),
    )
    .style(|s| s.flex_col().width_full());
    let no_phone = words(ui, || "No phone is paired yet.".into())
        .style(move |s| s.padding(look::GAP_LG).apply_if(!none.get(), |s| s.hide()));
    scroll(v_stack((no_phone, rows)).style(|s| s.width_full())).style(move |s| {
        let c = t.get();
        s.width_full()
            .max_height((ui.window.get().1 - 330.0).clamp(80.0, 360.0))
            .border(1.0)
            .border_color(c.widget_border)
            .border_radius(look::R_LG)
    })
}

/// What can be pressed at any time.
fn always() -> bool {
    true
}

fn list_page(ui: Ui, send: Send) -> AnyView {
    let s = me(ui);
    let is_on = crate::settings::memo(ui, "phone.enabled", || None);
    let state = create_memo(move |_| {
        let link = s.link.get();
        let still = may_listen(s.off_at.get(), s.clock.get());
        s.said.with(|said| stands(is_on.get() == true, s.switching.get(), s.deferred.get(), &link, said, still))
    });
    let up = create_memo(move |_| is_on.get() == true && s.switching.get().is_none() && s.link.get() == Link::Up);
    let down = create_memo(move |_| {
        is_on.get() == true && s.switching.get().is_none() && matches!(s.link.get(), Link::Down(_))
    });
    let any = create_memo(move |_| up.get() && s.said.with(|said| !said.phones.is_empty()));
    let can_add = create_memo(move |_| up.get() && s.said.with(|said| !said.addresses.is_empty()));

    let switch_row = h_stack((
        the_switch(ui, send.clone()),
        v_stack((
            label(|| "Phones can connect to this computer").style(|s| s.font_weight(*SEMIBOLD)),
            words(ui, move || state.get()),
            words(ui, move || fixed(ui).unwrap_or_default())
                .style(move |s| s.apply_if(fixed(ui).is_none(), |s| s.hide())),
        ))
        .style(|s| s.gap(2.0).flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0)),
        container(press(ui, || "Try Again".into(), false, always, {
            let send = send.clone();
            move || begin(ui, &send)
        }))
        .style(move |s| s.flex_shrink(0.0_f32).apply_if(!down.get(), |s| s.hide())),
    ))
    .style(|s| s.width_full().gap(look::GAP_LG).items_start());

    let offer = create_memo(move |_| if up.get() { offered(ui) } else { None });
    let mine = send.clone();
    let offer_row = h_stack((
        words(ui, || "Only for a network of your own, at home or at work. Not on a server in the internet.".into())
            .style(|s| s.flex_grow(1.0_f32).flex_basis(0.0)),
        container(press(
            ui,
            move || format!("Answer on {}", offer.get().unwrap_or_default()),
            true,
            always,
            move || {
                if let Some(address) = offer.get_untracked() {
                    answer_there(ui, &mine, &address);
                }
            },
        ))
        .style(|s| s.flex_shrink(0.0_f32)),
    ))
    .style(move |s| s.width_full().gap(look::GAP_LG).items_center().apply_if(offer.get().is_none(), |s| s.hide()));

    let build = send.clone();
    let phones = dyn_container(
        move || up.get(),
        move |up| if up { list(ui, build.clone()).into_any() } else { empty().into_any() },
    )
    .style(move |s| s.width_full().apply_if(!up.get(), |s| s.hide()));

    let (more, again, all, done) = (send.clone(), send.clone(), send.clone(), send);
    let hidden_until = |shown: Memo<bool>| move |s: Style| s.flex_shrink(0.0_f32).apply_if(!shown.get(), |s| s.hide());
    let foot = h_stack((
        container(press(ui, || "Remove All…".into(), false, always, move || remove_all(ui, &all)))
            .style(hidden_until(any)),
        container(press(ui, || "Show the Code Again".into(), false, always, move || add(ui, &again, true)))
            .style(hidden_until(any)),
        filler(),
        container(press(ui, || "Add a Phone…".into(), true, always, move || add(ui, &more, false)))
            .style(hidden_until(can_add)),
        press(ui, || "Close".into(), false, always, move || close(ui, &done)),
    ))
    .style(foot);
    v_stack((
        title(|| "Phones".into()),
        words(ui, || {
            "With the Code Arena app on an Android phone you follow the work on this computer, answer it and write in it."
                .into()
        }),
        switch_row,
        offer_row,
        phones,
        noted(ui, move || any.get()),
        foot,
    ))
    .style(|s| s.width_full().gap(look::GAP_LG))
    .into_any()
}

/// The view that draws a code's squares: dark on white in every theme, as cameras read them.
struct Drawn {
    id: ViewId,
    squares: Rc<Squares>,
}

impl View for Drawn {
    fn id(&self) -> ViewId {
        self.id
    }

    fn paint(&mut self, cx: &mut PaintCx) {
        let (cell, side) = (self.squares.cell(), self.squares.side());
        cx.fill(&Rect::new(0.0, 0.0, side, side), Color::rgb8(255, 255, 255), 0.0);
        let at = |n: usize| (n + EDGE) as f64 * cell;
        for (x, y, w, h) in &self.squares.dark {
            cx.fill(&Rect::new(at(*x), at(*y), at(x + w), at(y + h)), Color::rgb8(0, 0, 0), 0.0);
        }
    }
}

fn drawn(squares: Rc<Squares>) -> impl IntoView {
    let side = squares.side();
    Drawn { id: ViewId::new(), squares }.style(move |s| s.width(side).height(side).flex_shrink(0.0_f32))
}

/// The code's text in one line, with its Copy.
fn code_text(ui: Ui, text: String) -> impl IntoView {
    let t = ui.colors;
    let copied = create_rw_signal(false);
    let shown = text.clone();
    h_stack((
        label(move || shown.clone()).style(move |s| {
            let c = t.get();
            s.flex_grow(1.0_f32)
                .flex_basis(0.0)
                .min_width(0.0)
                .height(look::H_LG)
                .padding_horiz(look::GAP)
                .items_center()
                .font_family(MONO_FONT.to_string())
                .font_size(look::TEXT_XS)
                .text_ellipsis()
                .border(1.0)
                .border_radius(look::R_MD)
                .border_color(c.input_border)
                .background(c.input_bg)
                .color(c.input_fg)
        }),
        press(
            ui,
            move || if copied.get() { "Copied".into() } else { "Copy".into() },
            false,
            always,
            move || {
                popup::copy(ui, text.clone());
                put(copied, true);
            },
        ),
    ))
    .style(|s| s.width_full().gap(look::GAP).items_center())
}

fn code_page(ui: Ui, send: Send) -> AnyView {
    let s = me(ui);
    let code = create_memo(move |_| s.code.get());
    let again = create_memo(move |_| {
        matches!(code.get(), Some(Code::Asked { again: true, .. } | Code::Shown { again: true, .. }))
    });
    let is_over = create_memo(move |_| matches!(code.get(), Some(Code::Over(_))));
    let body = dyn_container(
        move || code.get(),
        move |code| match code {
            None => empty().into_any(),
            Some(Code::Asked { .. }) => {
                container(words(ui, || "Making a code…".into())).style(|s| s.height(SQUARES)).into_any()
            }
            Some(Code::Over(why)) => {
                let t = ui.colors;
                h_stack((
                    icon("warning", 16.0).style(move |s| s.color(t.get().notify_warning).flex_shrink(0.0_f32)),
                    label(move || why.clone()).style(|s| {
                        s.line_height(1.45)
                            .text_overflow(TextOverflow::Wrap)
                            .flex_grow(1.0_f32)
                            .flex_basis(0.0)
                            .min_width(0.0)
                    }),
                ))
                .style(|s| s.width_full().gap(look::GAP).items_start())
                .into_any()
            }
            Some(Code::Shown { text, squares, again }) => shown_code(ui, text, squares, again),
        },
    )
    .style(|s| s.width_full());
    let (new, back, done) = (send.clone(), send.clone(), send);
    let foot = h_stack((
        press(ui, || "Back".into(), false, always, move || code_away(ui, &back)),
        filler(),
        container(press(ui, || "Show a New Code".into(), true, always, move || add(ui, &new, false)))
            .style(move |s| s.apply_if(!is_over.get(), |s| s.hide())),
        press(ui, || "Close".into(), false, always, move || close(ui, &done)),
    ))
    .style(foot);
    v_stack((title(move || if again.get() { "The code again".into() } else { "Add a phone".into() }), body, foot))
        .style(|s| s.width_full().gap(look::GAP_LG))
        .into_any()
}

fn shown_code(ui: Ui, text: String, squares: Option<Rc<Squares>>, again: bool) -> AnyView {
    let steps: Vec<&'static str> = if again {
        vec![
            "For a phone that is paired already and does not find this computer any more: this gives it the present address.",
            "In the app on that phone, choose Connect a computer and point the camera at the squares.",
            "It lets no new phone in.",
        ]
    } else {
        vec![
            "1.  In the Code Arena app on the phone, choose Connect a computer and point the camera at the squares.",
            "2.  The phone then shows six digits, and so does this window. Compare them, and choose here what the phone may do.",
            "The code is good for one phone and for two minutes, or until you close this. Let nobody else see it.",
        ]
    };
    let steps = floem::views::v_stack_from_iter(steps.into_iter().map(|line| words(ui, move || line.into())))
        .style(|s| s.gap(look::GAP_LG).width_full());
    let side = v_stack((
        steps,
        filler(),
        words(ui, || "Without a camera, copy this text and paste it in the app:".into()),
        code_text(ui, text),
    ))
    .style(|s| s.gap(look::GAP).flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0));
    let picture = match squares {
        Some(squares) => drawn(squares).into_any(),
        None => empty().into_any(),
    };
    h_stack((picture, side)).style(|s| s.width_full().gap(20.0)).into_any()
}

/// A box to tick with its words, which are pressed with it.
fn tick(
    ui: Ui,
    on: impl Fn() -> bool + Copy + 'static,
    able: bool,
    words_of: impl IntoView + 'static,
    press: impl Fn() + 'static,
) -> impl IntoView {
    let t = ui.colors;
    let mark = container(icon("check", 14.0).style(move |s| s.apply_if(!on(), |s| s.hide()))).style(move |s| {
        let c = t.get();
        let dim = |colour| if able { colour } else { mix(colour, c.widget, 0.5) };
        s.width(18.0)
            .height(18.0)
            .flex_shrink(0.0_f32)
            .items_center()
            .justify_center()
            .border(1.0)
            .border_radius(look::R_SM)
            .border_color(dim(c.checkbox_border))
            .background(c.checkbox_bg)
            .color(dim(c.checkbox_fg))
    });
    let view = h_stack((mark, words_of));
    if !able {
        return view.style(|s| s.width_full().gap(look::GAP).items_start().padding_vert(look::GAP_SM)).into_any();
    }
    pressable(view, press)
        .style(move |s| {
            let c = t.get();
            let s = s
                .width_full()
                .gap(look::GAP)
                .items_start()
                .padding_vert(look::GAP_SM)
                .border_radius(look::R_SM)
                .cursor(CursorStyle::Pointer)
                .hover(move |s| s.background(c.list_hover));
            look::focus_ring(s, &c)
        })
        .into_any()
}

/// The question about a phone that asks to be let in.
fn ask_page(ui: Ui, send: Send, w: Want) -> AnyView {
    let (s, t) = (me(ui), ui.colors);
    let number = w.number;
    let right = {
        let w = w.clone();
        create_memo(move |_| right_for(s, &w))
    };
    let most = {
        let w = w.clone();
        create_memo(move |_| s.said.with(|said| w.offered(said)))
    };
    let sure = create_memo(move |_| s.sure.get() == Some(number));
    let answered = create_memo(move |_| s.answered.get().filter(|a| a.number == number));
    let others = create_memo(move |_| s.wants.with(|all| all.len().saturating_sub(1)));

    let (head, who, sure_words) = match &w.digits {
        Some(digits) => (
            "Does your phone show these digits?".to_string(),
            format!(
                "A phone that calls itself {} asks to be let in, from {}. A name can be made up, the digits cannot: if your phone shows others, or none, it is somebody else's. Then press Deny.",
                w.name, w.address
            ),
            format!("Yes, my phone shows {digits}"),
        ),
        None => (
            format!("Is it you who has {} now?", w.name),
            format!(
                "It is paired with this computer, was here last {}, and now asks to be let in again, from {}. If you lost it or gave it away, press Deny, then remove it from the list.",
                since(w.seen, now()),
                w.address
            ),
            "Yes, I have this phone in my hand".to_string(),
        ),
    };
    let digits = w.digits.clone();
    let shows = digits.is_some();
    let digits = label(move || digits.clone().unwrap_or_default()).style(move |s| {
        let c = t.get();
        s.width_full()
            .justify_center()
            .padding_vert(look::GAP_LG)
            .font_family(MONO_FONT.to_string())
            .font_size(34.0)
            .font_weight(*SEMIBOLD)
            .border(1.0)
            .border_color(c.widget_border)
            .border_radius(look::R_LG)
            .background(c.input_bg)
            .color(c.input_fg)
            .apply_if(!shows, |s| s.hide())
    });
    let is_sure = tick(
        ui,
        move || sure.get(),
        true,
        label(move || sure_words.clone()).style(|s| {
            s.font_weight(*SEMIBOLD).text_overflow(TextOverflow::Wrap).flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0)
        }),
        move || put(s.sure, (!sure.get_untracked()).then_some(number)),
    );
    let rights = floem::views::v_stack_from_iter(Right::ALL.into_iter().map(|r| {
        let said = v_stack((
            label(move || r.title()).style(|s| s.font_weight(*SEMIBOLD)),
            words(ui, move || r.sentence().into()),
        ))
        .style(|s| s.gap(2.0).flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0));
        let row = tick(
            ui,
            move || right.get() >= r,
            r != Right::Look,
            said,
            move || s.chosen.set(Some((number, pressed(right.get_untracked(), r)))),
        );
        // What this phone did not have is not given here.
        container(row).style(move |s| s.width_full().apply_if(most.get() < r, |s| s.hide()))
    }))
    .style(|s| s.width_full().gap(look::GAP_SM));
    let more = words(ui, || "That is what it had. You can give it more in the list, once it is let in.".into())
        .style(move |s| s.apply_if(most.get() == Right::Work, |s| s.hide()));
    let free = move || answered.get().is_none();
    let able = move || sure.get() && answered.get().is_none();
    let (deny, allow) = (send.clone(), send);
    let foot = h_stack((
        words(ui, move || match others.get() {
            0 => String::new(),
            1 => "One more phone asks after this one.".into(),
            n => format!("{n} more phones ask after this one."),
        })
        .style(|s| s.flex_grow(1.0_f32).flex_basis(0.0)),
        press(ui, || "Deny".into(), false, free, move || answer(ui, &deny, number, false)),
        press(
            ui,
            move || match answered.get() {
                Some(Answered { yes: true, .. }) => "Letting It In…".into(),
                _ => "Allow".into(),
            },
            true,
            able,
            move || answer(ui, &allow, number, true),
        ),
    ))
    .style(foot);
    v_stack((
        title(move || head.clone()),
        digits,
        words(ui, move || who.clone()),
        is_sure,
        label(|| "What it may do on this computer").style(|s| s.font_weight(*SEMIBOLD).margin_top(look::GAP_SM)),
        rights,
        more,
        words(ui, || NEVER.into()),
        noted(ui, || false),
        foot,
    ))
    .style(|s| s.width_full().gap(look::GAP_LG))
    .into_any()
}

/// In a window on another computer: what is there cannot be reached from here.
fn host_page(ui: Ui, send: Send) -> AnyView {
    let host = crate::remote::host_now().unwrap_or_default();
    let there = host.clone();
    let foot = h_stack((filler(), press(ui, || "Close".into(), false, always, move || close(ui, &send)))).style(foot);
    v_stack((
        title(|| "Phones".into()),
        words(ui, move || format!("This window works on {host}. Phones are switched on, added and removed on the computer itself, not from another one.")),
        words(ui, move || format!("For {there}: run code-arena phone on, then code-arena phone add, in a terminal there. For the computer you sit at: open a window on one of its own folders, and Phones in it.")),
        foot,
    ))
    .style(|s| s.width_full().gap(look::GAP_LG))
    .into_any()
}

/// Which page the dialog shows. A phone that asks comes before all else.
#[derive(Clone, Debug, PartialEq)]
enum Page {
    Closed,
    Host,
    Ask(Want),
    Code,
    List,
}

/// Followed.
fn page(ui: Ui) -> Page {
    let s = me(ui);
    if !s.open.get() {
        return Page::Closed;
    }
    if crate::remote::host(ui).is_some() {
        return Page::Host;
    }
    match s.wants.with(|all| all.first().cloned()) {
        Some(w) => Page::Ask(w),
        None if s.code.with(Option::is_some) => Page::Code,
        None => Page::List,
    }
}

/// The dialog's layer: the window dimmed under it while it is open; Escape or a press outside closes it. Nothing of it
/// is made while it is closed.
fn layer(ui: Ui, send: Send) -> AnyView {
    let (s, t) = (me(ui), ui.colors);
    let shown = create_memo(move |_| page(ui));
    let build = send.clone();
    let body = dyn_container(
        move || shown.get(),
        move |page| {
            let send = build.clone();
            let inside = match page {
                Page::Closed => return empty().into_any(),
                Page::Host => host_page(ui, send),
                Page::Ask(w) => ask_page(ui, send, w),
                Page::Code => code_page(ui, send),
                Page::List => list_page(ui, send),
            };
            // A small window scrolls it: Allow and Deny are never out of reach.
            scroll(container(inside).style(|s| s.width_full().padding(20.0)))
                .on_event_stop(EventListener::PointerDown, |_| {})
                .style(move |s| {
                    let c = t.get();
                    let (w, h) = ui.window.get();
                    s.width(WIDTH.min(w - 40.0).max(240.0))
                        .max_height((h - 40.0).max(160.0))
                        .border(1.0)
                        .border_color(c.widget_border)
                        .border_radius(look::R_XL)
                        .background(c.widget)
                        .color(c.fg)
                        .font_size(look::TEXT)
                        .apply(look::lift(Default::default(), &c, look::Lift::Panel))
                })
                .into_any()
        },
    );
    let layer = container(body).keyboard_navigable();
    let id = layer.id();
    s.view.set(Some(id));
    // The layer itself has the keys on each page: no button does, so Enter presses none.
    create_effect(move |_| {
        if shown.get() != Page::Closed {
            id.request_focus();
        }
    });
    let away = send.clone();
    layer
        .on_event_stop(EventListener::PointerDown, move |_| close(ui, &away))
        .on_event_cont(EventListener::KeyDown, move |e| {
            if let Event::KeyDown(k) = e
                && k.key.logical_key == Key::Named(NamedKey::Escape)
            {
                close(ui, &send);
            }
        })
        .style(move |st| {
            st.absolute()
                .inset(0.0)
                .items_center()
                .justify_center()
                .background(look::scrim())
                .apply_if(!s.open.get(), |s| s.hide())
        })
        .into_any()
}

/// Under `phone.enabled` in the Settings editor: the way to the dialog. Nothing under any other setting.
pub fn settings_link(ui: Ui, send: &Send, key: &str) -> AnyView {
    if key != ENABLED {
        return empty().style(|s| s.hide()).into_any();
    }
    let (t, send) = (ui.colors, send.clone());
    pressable(label(|| "Phones: add one, see what each may do"), move || open(ui, &send))
        .style(move |s| {
            let c = t.get();
            let s = s.margin_top(look::GAP).color(c.link).cursor(CursorStyle::Pointer).selectable(false);
            look::focus_ring(s, &c)
        })
        .into_any()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// The examples of the words, as docs/phone-protocol.md has them.
    fn examples(name: &str, way: &str) -> Vec<Value> {
        let file = format!("{}/../ca-cli/tests/fixtures/phone/{name}.jsonl", env!("CARGO_MANIFEST_DIR"));
        let text = std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{file}: {e}"));
        let lines = text.lines().map(|l| serde_json::from_str::<Value>(l).expect("json"));
        let found: Vec<Value> = lines.filter(|l| l["way"] == way).map(|l| l["m"].clone()).collect();
        assert!(!found.is_empty(), "{name} has no example {way}");
        found
    }

    const TOLD: &str = "computer>local";
    const SAID: &str = "local>computer";
    /// What comes over the line a session is lent on, handed on by the driver.
    const LENT: &str = "computer>lender";

    struct Window {
        ui: Ui,
        send: Send,
        sent: Rc<RefCell<Vec<Value>>>,
    }

    impl Window {
        fn new() -> Window {
            let ui = Ui::new();
            let sent = Rc::new(RefCell::new(Vec::new()));
            let to = sent.clone();
            let send: Send = Rc::new(move |m| to.borrow_mut().push(m));
            crate::ext::register(ui, &send);
            sent.borrow_mut().clear();
            Window { ui, send, sent }
        }

        /// With phones on, the dialog open and the process there.
        fn up() -> Window {
            let w = Window::new();
            w.set(true);
            open(w.ui, &w.send);
            w.answers_phones();
            w
        }

        fn hears(&self, m: &Value) {
            self.ui.take(m, &self.send);
            crate::ext::taken(self.ui, m, &self.send);
        }

        fn set(&self, on: bool) {
            self.hears(
                &json!({"type": "settings", "values": {"phone.enabled": on}, "sources": {"phone.enabled": "/s"}}),
            );
        }

        fn answers_phones(&self) {
            let mut m = examples("phones", TOLD).remove(0);
            m["n"] = self.words().pop().expect("a word was said")["n"].clone();
            self.hears(&m);
        }

        /// The words for the process that were said since the last look.
        fn words(&self) -> Vec<Value> {
            let mut all = self.sent.take();
            all.retain(|m| m["type"].as_str().is_some_and(|t| t.starts_with("phone")));
            all
        }

        /// The same, without the numbers.
        fn plain_words(&self) -> Vec<Value> {
            let mut all = self.words();
            for m in &mut all {
                let n = m.as_object_mut().and_then(|m| m.remove("n"));
                assert!(n.is_some_and(|n| n.as_u64() > Some(0)), "a word without a number");
            }
            all
        }

        fn state(&self) -> Phones {
            me(self.ui)
        }

        fn page(&self) -> Page {
            page(self.ui)
        }

        fn code(&self) -> Option<Code> {
            self.state().code.get_untracked()
        }

        /// A code asked for and shown.
        fn shows_code(&self) {
            add(self.ui, &self.send, false);
            let mut m = examples("phone_code", TOLD).remove(0);
            m["n"] = self.words().pop().expect("asked")["n"].clone();
            m["size"] = json!(21);
            m["dark"] = json!("1".repeat(21 * 21));
            self.hears(&m);
            assert!(matches!(self.code(), Some(Code::Shown { .. })));
        }

        fn note(&self) -> Option<(String, bool)> {
            self.state().note.get_untracked()
        }

        fn stands(&self) -> String {
            let s = self.state();
            stands(
                on(self.ui),
                s.switching.get_untracked(),
                s.deferred.get_untracked(),
                &s.link.get_untracked(),
                &s.said.get_untracked(),
                may_listen(s.off_at.get_untracked(), s.clock.get_untracked()),
            )
        }
    }

    #[test]
    fn nothing_is_said_before_the_dialog_is_opened_nor_while_phones_are_off() {
        let w = Window::new();
        w.set(true);
        w.set(false);
        w.set(true);
        w.hears(&json!({"type": "turn_end", "ok": true}));
        assert_eq!(w.words(), Vec::<Value>::new());
        w.set(false);
        open(w.ui, &w.send);
        add(w.ui, &w.send, false);
        answer(w.ui, &w.send, 1, true);
        close(w.ui, &w.send);
        assert_eq!(w.words(), Vec::<Value>::new());
        // On, and open: one word, said once.
        w.set(true);
        open(w.ui, &w.send);
        open(w.ui, &w.send);
        w.set(true);
        assert_eq!(w.plain_words(), examples("phones", SAID));
    }

    #[test]
    fn on_another_computer_the_dialog_says_nothing_and_switches_nothing() {
        let w = Window::new();
        w.set(true);
        w.hears(&json!({"type": "remote_link", "host": "shop", "state": "up"}));
        open(w.ui, &w.send);
        assert_eq!(w.page(), Page::Host);
        w.set(true);
        switch(w.ui, &w.send, false);
        add(w.ui, &w.send, true);
        close(w.ui, &w.send);
        let of_ours =
            |m: &Value| m["type"] == "set_setting" || m["type"].as_str().is_some_and(|t| t.starts_with("phone"));
        assert!(!w.sent.borrow().iter().any(of_ours), "{:?}", w.sent.borrow());
    }

    #[test]
    fn the_words_said_are_those_of_the_protocol() {
        let w = Window::up();
        let id = "d809597228821beb60cfad38a0412020";
        add(w.ui, &w.send, false);
        add(w.ui, &w.send, true);
        assert_eq!(w.plain_words(), examples("phone_code", SAID));
        code_away(w.ui, &w.send);
        assert_eq!(w.plain_words(), examples("phone_code_end", SAID));
        w.hears(&examples("phone_wants", TOLD)[0]);
        w.state().sure.set(Some(1));
        answer(w.ui, &w.send, 1, true);
        // The examples have one number for both; the process never gives one twice.
        let other = Window::up();
        other.hears(&examples("phone_wants", TOLD)[0]);
        answer(other.ui, &other.send, 1, false);
        let said: Vec<Value> = w.plain_words().into_iter().chain(other.plain_words()).collect();
        assert_eq!(said, examples("phone_allow", SAID));
        say(w.ui, &w.send, json!({"type": "phone_rights", "id": id, "rights": Right::Look.names()}));
        assert_eq!(w.plain_words(), examples("phone_rights", SAID));
        let p = w.state().said.get_untracked().phones[0].clone();
        remove(w.ui, &w.send, &p);
        assert_eq!(w.words(), Vec::<Value>::new(), "asked first");
        dialog::choose(w.ui, 0);
        remove_all(w.ui, &w.send);
        dialog::choose(w.ui, 0);
        assert_eq!(w.plain_words(), examples("phone_remove", SAID));
        remove_all(w.ui, &w.send);
        dialog::cancel(w.ui);
        assert_eq!(w.words(), Vec::<Value>::new());
    }

    #[test]
    fn a_phone_is_let_in_only_after_the_person_said_that_its_digits_are_the_same() {
        let w = Window::up();
        w.shows_code();
        w.hears(&examples("phone_wants", TOLD)[0]);
        let Page::Ask(want) = w.page() else { panic!("{:?}", w.page()) };
        assert_eq!((want.digits.as_deref(), want.name.as_str()), (Some("124 787"), "Pixel 8"));
        answer(w.ui, &w.send, 1, true);
        assert_eq!(w.words(), Vec::<Value>::new());
        w.state().sure.set(Some(1));
        answer(w.ui, &w.send, 1, true);
        // Pressed twice: said once.
        answer(w.ui, &w.send, 1, true);
        answer(w.ui, &w.send, 1, false);
        assert_eq!(w.words().len(), 1);
        w.hears(&json!({"type": "phone_wants_end", "number": 1}));
        w.hears(&json!({"type": "phone_code_end", "why": "used"}));
        assert_eq!((w.page(), w.note()), (Page::List, Some(("Let in: Pixel 8.".into(), false))));
    }

    #[test]
    fn a_phone_that_takes_anothers_place_is_asked_about_anew() {
        let w = Window::up();
        let ask = |number: u64, name: &str| json!({"type": "phone_wants", "number": number, "name": name, "address": "10.0.0.2", "digits": "111222"});
        w.hears(&ask(4, "Mine"));
        w.hears(&ask(5, "Another"));
        // One at a time, the first one first.
        assert!(matches!(w.page(), Page::Ask(want) if want.number == 4));
        w.state().sure.set(Some(4));
        w.state().chosen.set(Some((4, Right::Look)));
        w.hears(&json!({"type": "phone_wants_end", "number": 4}));
        assert!(matches!(w.page(), Page::Ask(want) if want.number == 5));
        answer(w.ui, &w.send, 4, true);
        answer(w.ui, &w.send, 5, true);
        assert_eq!(w.words(), Vec::<Value>::new());
        // The same number from a process that began anew is another phone.
        w.state().sure.set(Some(5));
        w.hears(&ask(5, "A third"));
        answer(w.ui, &w.send, 5, true);
        assert_eq!(w.words(), Vec::<Value>::new());
        let Page::Ask(want) = w.page() else { panic!() };
        assert_eq!(right_for(w.state(), &want), Right::Work);
    }

    #[test]
    fn a_phone_that_was_away_is_offered_what_it_had_and_never_more() {
        let said = |rights: &[&str], seen: i64| {
            Said::of(&json!({"phones": [{"id": "a", "name": "Pixel 8", "rights": rights, "added": 5, "seen": seen}]}))
        };
        let away = Want::of(&examples("phone_wants", TOLD)[1]).expect("want");
        assert_eq!((away.digits.clone(), away.seen), (None, 1_795_230_600_000));
        // Its rights come with the question: no list is needed. What was taken from it since does not come back.
        assert_eq!((away.id.as_deref(), away.right), (Some("d809597228821beb60cfad38a0412020"), Some(Right::Answer)));
        assert_eq!(away.offered(&Said::default()), Right::Answer);
        let with_id = |rights: &[&str]| {
            let mut all = said(rights, 7);
            all.phones[0].id = "d809597228821beb60cfad38a0412020".into();
            all
        };
        assert_eq!(away.offered(&with_id(&["look"])), Right::Look);
        assert_eq!(away.offered(&with_id(&["look", "answer", "work"])), Right::Answer);
        assert_eq!(Want { right: None, ..away.clone() }.offered(&with_id(&["look", "answer"])), Right::Answer);
        assert_eq!(Want { right: None, ..away.clone() }.offered(&Said::default()), Right::Look);
        // Another phone by the same name and time is not taken for it.
        assert_eq!(away.offered(&said(&["look", "answer", "work"], away.seen)), Right::Answer);
        // From a program that does not say them: by its name and time.
        let away = Want { id: None, right: None, ..away };
        assert_eq!(away.offered(&said(&["look", "answer"], away.seen)), Right::Answer);
        assert_eq!(away.offered(&said(&["look", "answer", "work"], away.seen)), Right::Work);
        // Not known by its name and its time, or two like it: the least.
        assert_eq!(away.offered(&said(&["look", "answer", "work"], 7)), Right::Look);
        let mut two = said(&["look", "answer", "work"], away.seen);
        two.phones.push(two.phones[0].clone());
        assert_eq!(away.offered(&two), Right::Look);
        assert_eq!(Want::of(&examples("phone_wants", TOLD)[0]).expect("want").offered(&two), Right::Work);
    }

    #[test]
    fn a_right_brings_those_before_it_and_takes_those_after_it_along() {
        use Right::{Answer, Look, Work};
        assert_eq!([Look, Answer, Work].map(|r| pressed(Work, r)), [Work, Look, Answer]);
        assert_eq!([Look, Answer, Work].map(|r| pressed(Look, r)), [Look, Answer, Work]);
        assert_eq!([Look, Answer, Work].map(|r| pressed(Answer, r)), [Answer, Look, Work]);
        assert_eq!(Work.names(), ["look", "answer", "work"]);
        assert_eq!(Right::of(&json!(["look", "answer"])), Some(Answer));
        assert_eq!((Right::of(&json!([])), Right::of(&json!(["root"])), Right::of(&json!(null))), (None, None, None));
    }

    #[test]
    fn a_phone_that_asks_while_the_dialog_is_closed_is_told_of_in_the_window() {
        let w = Window::up();
        close(w.ui, &w.send);
        assert_eq!(w.words(), Vec::<Value>::new(), "no code, nothing to end");
        let before = toast::count(w.ui);
        let away = &examples("phone_wants", TOLD)[1];
        w.hears(away);
        w.hears(away);
        assert_eq!(toast::count(w.ui), before + 1);
        // It opens the dialog, and is gone with that; closed with no answer, it is told of again.
        open(w.ui, &w.send);
        assert!(matches!(w.page(), Page::Ask(want) if want.number == 2));
        assert_eq!(toast::count(w.ui), before);
        close(w.ui, &w.send);
        assert_eq!(toast::count(w.ui), before + 1);
        // Answered elsewhere, or the phone went.
        w.hears(&json!({"type": "phone_wants_end", "number": 2}));
        assert_eq!(toast::count(w.ui), before);
        // And when the process ends with it.
        w.hears(away);
        w.hears(&json!({"type": "phone_error", "n": null, "of": "phones", "text": "Phones are answered no more."}));
        assert_eq!(toast::count(w.ui), before);
    }

    #[test]
    fn a_window_that_was_told_of_phones_is_told_again_after_the_process_changed_or_phones_went_off_and_on() {
        let w = Window::up();
        close(w.ui, &w.send);
        let gone = json!({"type": "phone_error", "n": null, "of": "phones", "text": "Phones are answered no more."});
        let away = &examples("phone_wants", TOLD)[1];
        let before = toast::count(w.ui);
        // A newer program took the place of the process while the dialog was closed: it is found again, and a phone
        // that comes back then is told of.
        w.hears(&gone);
        w.answers_phones();
        w.set(true);
        assert_eq!((w.words(), w.state().link.get_untracked()), (Vec::new(), Link::Up), "asked once");
        w.hears(away);
        assert_eq!(toast::count(w.ui), before + 1);
        // Gone once more, at once: not looked for a second time by itself.
        w.hears(&gone);
        assert_eq!((toast::count(w.ui), w.words()), (before, Vec::new()));
        // Phones switched off and on again in the Settings page or a terminal.
        let w = Window::up();
        close(w.ui, &w.send);
        w.set(false);
        w.hears(&gone);
        assert_eq!(w.words(), Vec::<Value>::new());
        w.set(true);
        assert_eq!(w.plain_words(), examples("phones", SAID));
        // A window whose dialog was never opened says nothing, whatever happens.
        let w = Window::new();
        w.set(true);
        w.hears(&gone);
        w.set(false);
        w.set(true);
        assert_eq!(w.words(), Vec::<Value>::new());
    }

    #[test]
    fn what_a_right_gives_is_said_as_it_is() {
        // A task beside a chat works in that chat's mode, and a schedule in its own: not everything a phone begins asks.
        let work = Right::Work.sentence();
        assert!(!work.contains("What it begins asks before each command and change"), "{work}");
        assert!(work.contains("A new chat or task asks before each command and change"), "{work}");
        assert!(work.contains("a schedule runs as you set it up"), "{work}");
    }

    #[test]
    fn off_in_a_window_that_was_not_told_of_phones_does_not_say_that_nothing_listens_at_once() {
        // Never on in this window's time: nothing listens.
        let w = Window::new();
        open(w.ui, &w.send);
        assert_eq!(w.stands(), "Phones cannot connect. Nothing listens for one.");
        // On, the dialog never opened, then off in the Settings page: what listens may do so for a minute more, and
        // nobody tells this window when it ended.
        let w = Window::new();
        w.set(true);
        w.set(false);
        open(w.ui, &w.send);
        assert!(w.stands().starts_with("Phones are switched off. What listened"), "{}", w.stands());
        // Other settings said meanwhile change nothing of it.
        w.set(false);
        assert!(w.stands().starts_with("Phones are switched off. What listened"), "{}", w.stands());
        // The minute is counted from when they went off, by the dialog's clock.
        let off = w.state().off_at.get_untracked().expect("off");
        assert!(may_listen(Some(off), off + ENDS_WITHIN - 1));
        assert!(!may_listen(Some(off), off + ENDS_WITHIN) && !may_listen(None, off));
        w.state().clock.set(off + ENDS_WITHIN);
        assert_eq!(w.stands(), "Phones cannot connect. Nothing listens for one.");
        // A window that was told: its line's end says it, and no minute is waited for.
        let w = Window::up();
        w.set(false);
        assert_eq!(w.state().off_at.get_untracked(), None);
    }

    #[test]
    fn the_dialogs_clock_goes_on_while_it_is_open_and_no_longer() {
        use floem::action::timers_armed;
        let w = Window::new();
        let s = w.state();
        w.set(true);
        w.set(false);
        assert!(!s.ticking.get_untracked(), "no timer of its own before the dialog is opened, on or off");
        let start = timers_armed();
        open(w.ui, &w.send);
        open(w.ui, &w.send);
        assert!(s.clock.get_untracked() > 0);
        assert_eq!(timers_armed(), start + 1);
        // A tick: the words of the list are written for the new time, and the next tick is set.
        s.clock.set(1);
        ticked(w.ui);
        assert!(s.clock.get_untracked() > 1);
        assert_eq!(timers_armed(), start + 2);
        // Closed and opened again before the tick: still one timer. Closed at the tick: none after it.
        close(w.ui, &w.send);
        open(w.ui, &w.send);
        assert_eq!(timers_armed(), start + 2);
        close(w.ui, &w.send);
        s.clock.set(1);
        ticked(w.ui);
        assert_eq!((s.clock.get_untracked(), timers_armed()), (1, start + 2));
    }

    #[test]
    fn a_window_whose_dialog_was_never_opened_tells_of_a_phone_that_asks_and_can_answer_it() {
        let w = Window::new();
        w.set(true);
        let before = toast::count(w.ui);
        let away = &examples("phone_wants", LENT)[1];
        w.hears(away);
        assert_eq!((toast::count(w.ui), w.words()), (before + 1, Vec::new()), "told of, and nothing said");
        // It went, or was answered elsewhere: the notice goes, and still nothing is said.
        w.hears(&json!({"type": "phone_wants_end", "number": 2}));
        assert_eq!((toast::count(w.ui), w.words()), (before, Vec::new()));
        w.hears(away);
        assert_eq!(toast::count(w.ui), before + 1);
        open(w.ui, &w.send);
        assert!(matches!(w.page(), Page::Ask(want) if want.number == 2));
        // The dialog's first word, and with its answer the phone comes a second time, under its number.
        assert_eq!(w.plain_words(), examples("phones", SAID));
        w.state().sure.set(Some(2));
        w.state().chosen.set(Some((2, Right::Work)));
        w.hears(&examples("phones", TOLD)[0]);
        w.hears(&examples("phone_wants", TOLD)[1]);
        assert_eq!(w.state().wants.with_untracked(Vec::len), 1);
        answer(w.ui, &w.send, 2, true);
        // What it had, though more was pressed.
        assert_eq!(w.plain_words(), [json!({"type": "phone_allow", "number": 2, "rights": ["look", "answer"]})]);
        // Its end is told twice too.
        w.hears(&json!({"type": "phone_wants_end", "number": 2}));
        w.hears(&json!({"type": "phone_wants_end", "number": 2}));
        assert_eq!((w.page(), w.note()), (Page::List, Some(("Let in: Pixel 8.".into(), false))));
        close(w.ui, &w.send);
        assert_eq!(toast::count(w.ui), before);
    }

    #[test]
    fn a_phone_told_of_on_two_ways_is_one_question_whichever_way_is_the_later() {
        let w = Window::up();
        let end = json!({"type": "phone_wants_end", "number": 1});
        let (own, lent) = (&examples("phone_wants", TOLD)[0], &examples("phone_wants", LENT)[0]);
        w.hears(own);
        w.state().sure.set(Some(1));
        w.hears(lent);
        assert_eq!(w.state().sure.get_untracked(), Some(1), "what was ticked stays");
        // Ended on the dialog's line: what the other way says of it later changes nothing.
        answer(w.ui, &w.send, 1, true);
        w.hears(&end);
        let note = Some(("Let in: Pixel 8.".to_string(), false));
        w.hears(lent);
        assert_eq!((w.page(), w.note()), (Page::List, note.clone()));
        w.hears(&end);
        assert_eq!((w.page(), w.note()), (Page::List, note));
        // Not answered, and the session's own line broke: the phone asks still, and is told of on the next one.
        let mut tablet = lent.clone();
        tablet["number"] = json!(7);
        let broke = json!({"type": "phone_wants_end", "number": 7});
        w.hears(&tablet);
        w.hears(&broke);
        assert_eq!(w.page(), Page::List);
        w.hears(&tablet);
        assert!(matches!(w.page(), Page::Ask(_)), "{:?}", w.page());
        w.hears(&broke);
        // Another process counts from the beginning: its first phone asks, told on the other way alone at first.
        close(w.ui, &w.send);
        let before = toast::count(w.ui);
        w.hears(&json!({"type": "phone_error", "n": null, "of": "phones", "text": "Phones are answered no more."}));
        w.hears(lent);
        assert_eq!(toast::count(w.ui), before + 1);
        // One that names the phone after one that did not is the same phone's.
        let away = &examples("phone_wants", LENT)[1];
        let mut without = away.clone();
        without.as_object_mut().expect("fields").retain(|k, _| k != "id" && k != "rights");
        w.hears(&without);
        w.state().sure.set(Some(2));
        w.hears(away);
        let of = |n: u64| w.state().wants.with_untracked(|all| all.iter().find(|w| w.number == n).cloned());
        assert_eq!(of(2).expect("asks").right, Some(Right::Answer));
        w.hears(&without);
        assert_eq!(of(2).expect("asks").right, Some(Right::Answer));
        assert_eq!(w.state().sure.get_untracked(), Some(2));
    }

    #[test]
    fn with_phones_off_or_on_another_computer_no_phone_is_told_of() {
        let away = &examples("phone_wants", LENT)[1];
        // Switched off while one asks, in a window with no line of its own: nobody else says that it is over.
        let w = Window::new();
        let before = toast::count(w.ui);
        w.set(true);
        w.hears(away);
        assert_eq!(toast::count(w.ui), before + 1);
        w.set(false);
        assert_eq!((toast::count(w.ui), w.state().wants.with_untracked(Vec::len)), (before, 0));
        // Told of before the settings were: shown once they are there.
        let w = Window::new();
        let before = toast::count(w.ui);
        w.hears(away);
        assert_eq!(toast::count(w.ui), before);
        w.set(true);
        assert_eq!((toast::count(w.ui), w.words()), (before + 1, Vec::new()));
        // A window on another computer could not answer it.
        let w = Window::new();
        let before = toast::count(w.ui);
        w.set(true);
        w.hears(&json!({"type": "remote_link", "host": "shop", "state": "up"}));
        w.hears(away);
        assert_eq!((toast::count(w.ui), w.words()), (before, Vec::new()));
    }

    #[test]
    fn an_answer_to_a_phone_that_asks_no_more_takes_the_question_away() {
        let w = Window::up();
        w.hears(&examples("phone_wants", LENT)[1]);
        answer(w.ui, &w.send, 2, false);
        assert_eq!(w.words().len(), 1);
        let why = "That phone does not ask any more.";
        w.hears(&json!({"type": "phone_error", "n": 2, "of": "phone_allow", "text": why}));
        assert_eq!((w.page(), w.note()), (Page::List, Some((why.into(), true))));
    }

    #[test]
    fn a_code_ends_with_the_dialog_and_says_why_it_ended() {
        let w = Window::up();
        w.shows_code();
        assert_eq!(w.page(), Page::Code);
        close(w.ui, &w.send);
        assert_eq!(w.plain_words(), examples("phone_code_end", SAID));
        assert_eq!(w.code(), None);
        open(w.ui, &w.send);
        for (why, words) in [("two_phones", "somebody else"), ("old", "two minutes"), ("closed", "another window")] {
            w.shows_code();
            w.hears(&json!({"type": "phone_code_end", "why": why}));
            assert!(matches!(w.code(), Some(Code::Over(t)) if t.contains(words)), "{why}: {:?}", w.code());
        }
        // The answer to another word than the last is no code to show; the end of the one before is not this one's.
        add(w.ui, &w.send, false);
        w.hears(&json!({"type": "phone_code_end", "why": "closed"}));
        w.hears(&json!({"type": "phone_code", "n": 1, "text": "CODEARENA1:old"}));
        assert!(matches!(w.code(), Some(Code::Asked { .. })));
        // No address to answer on: the process' own words.
        let n = w.words().pop().expect("asked")["n"].clone();
        w.hears(&json!({"type": "phone_error", "n": n, "of": "phone_code", "text": "No address."}));
        assert_eq!(w.code(), Some(Code::Over("No address.".into())));
    }

    #[test]
    fn switched_on_phones_are_asked_for_only_once_the_setting_holds() {
        let w = Window::new();
        open(w.ui, &w.send);
        switch(w.ui, &w.send, true);
        assert_eq!(w.sent.take(), [json!({"type": "set_setting", "key": "phone.enabled", "value": true})]);
        assert_eq!(w.stands(), "Switching on…");
        w.hears(&json!({"type": "deferred", "of": "set_setting", "key": "phone.enabled"}));
        assert!(w.stands().contains("when its turn ends"));
        // Other settings are said meanwhile: it is off still.
        w.set(false);
        assert_eq!(w.words(), Vec::<Value>::new());
        w.set(true);
        assert_eq!(w.words().len(), 1);
        assert_eq!(w.state().link.get_untracked(), Link::Asked(1));
        // Refused: it is said, and stays off.
        let w = Window::new();
        open(w.ui, &w.send);
        switch(w.ui, &w.send, true);
        w.hears(&json!({"type": "setting_refused", "key": "phone.enabled", "error": "read-only"}));
        assert_eq!(w.note(), Some(("Not switched: read-only".into(), true)));
        assert!(w.stands().starts_with("Phones cannot connect."));
    }

    #[test]
    fn switched_off_it_is_said_that_nothing_listens_only_when_nothing_does() {
        let w = Window::up();
        assert_eq!(w.stands(), "This computer listens on 192.168.1.20, port 47931.");
        switch(w.ui, &w.send, false);
        w.set(false);
        assert!(w.stands().starts_with("Switching off"), "{}", w.stands());
        let gone = json!({"type": "phone_error", "n": null, "of": "phones", "text": "Phones are answered no more."});
        w.hears(&gone);
        assert!(w.stands().starts_with("Phones cannot connect. Nothing listens for one. Those that are paired stay"));
        assert_eq!(w.words(), Vec::<Value>::new(), "nothing is looked for while phones are off");
        // Off by a terminal or the file: the same.
        let w = Window::up();
        w.set(false);
        assert!(w.stands().starts_with("Switching off"));
        // On again before what listens saw it.
        w.set(true);
        assert!(w.stands().starts_with("This computer listens"));
    }

    #[test]
    fn a_process_that_went_is_looked_for_once_and_then_when_the_person_asks() {
        let w = Window::up();
        let gone = json!({"type": "phone_error", "n": null, "of": "phones", "text": "Phones are answered no more."});
        w.hears(&gone);
        // The program says it on the line of before, and is refused: the next word is said at once, and starts one.
        let n = w.words().pop().expect("asked")["n"].clone();
        w.hears(&json!({"type": "phone_error", "n": n, "of": "phones", "text": "It has gone. Try again."}));
        w.answers_phones();
        assert_eq!(w.state().link.get_untracked(), Link::Up);
        w.state().note.set(Some(("Let in: Pixel 8.".into(), false)));
        w.hears(&gone);
        assert_eq!((w.words().len(), w.stands()), (0, "Phones are answered no more.".into()));
        assert_eq!(w.note(), None, "what was done before the process went is not left standing");
        begin(w.ui, &w.send);
        let n = w.words().pop().expect("asked")["n"].clone();
        w.hears(&json!({"type": "phone_error", "n": n, "of": "phones", "text": "It has gone. Try again."}));
        let n = w.words().pop().expect("asked again")["n"].clone();
        w.hears(&json!({"type": "phone_error", "n": n, "of": "phones", "text": "It did not come."}));
        assert_eq!((w.words().len(), w.stands()), (0, "It did not come.".into()));
    }

    #[test]
    fn what_could_not_be_done_is_said_in_the_dialog() {
        let w = Window::up();
        w.hears(&examples("phone_error", TOLD)[0]);
        assert_eq!(w.note(), Some(("There is no such phone.".into(), true)));
        w.hears(&examples("phone_wants", TOLD)[0]);
        w.state().sure.set(Some(1));
        answer(w.ui, &w.send, 1, true);
        w.hears(&json!({"type": "phone_wants_end", "number": 1}));
        w.hears(&json!({"type": "phone_error", "of": "phone_allow", "text": "The disk is full."}));
        assert_eq!(w.note(), Some(("The disk is full.".into(), true)), "and not that it is let in");
    }

    #[test]
    fn a_name_from_the_network_is_one_line_with_nothing_hidden_in_it() {
        let w =
            Want::of(&json!({"number": 1, "name": "Pixel\n8 \u{202e}evil", "address": "10.0.0.2", "digits": "493201"}));
        let w = w.expect("want");
        assert!(!w.name.contains(['\n', '\u{202e}']), "{:?}", w.name);
        assert_eq!(w.digits.as_deref(), Some("493 201"));
        let none = Want::of(&json!({"number": 1, "name": "", "address": "10.0.0.2"})).expect("want");
        assert_eq!(none.name, "A phone with no name");
    }

    #[test]
    fn when_a_phone_was_here_last_is_said_in_words() {
        const HOUR: i64 = 3_600_000;
        let now = 1_798_230_600_000;
        let p = |seen: i64, here: bool| {
            Phone::of(&json!({"id": "a", "name": "P", "rights": ["look"], "added": now - 48 * HOUR, "seen": seen, "here": here}))
                .expect("phone")
        };
        assert_eq!(p(now, true).seen_words(now), "Connected now");
        assert_eq!(p(now - 5, false).seen_words(now), "Last here a moment ago");
        assert_eq!(p(now - 5 * HOUR, false).seen_words(now), "Last here 5 h ago");
        assert_eq!(p(0, false).seen_words(now), "Not here since it was paired, 2 d ago");
        let old = p(now - 40 * 24 * HOUR, false).seen_words(now);
        assert!(old.starts_with("Last here on ") && old.ends_with(" 2026"), "{old}");
    }

    #[test]
    fn a_codes_squares_are_drawn_each_where_it_is() {
        // A pattern with runs, holes and columns.
        let size = 25;
        let dark: String =
            (0..size * size).map(|i| if (i * i + i / size) % 3 == 0 || i % size < 2 { '1' } else { '0' }).collect();
        let squares = Squares::of(&json!(size), &json!(dark)).expect("squares");
        let mut back = vec![0u8; size * size];
        for (x, y, w, h) in &squares.dark {
            for at in (*y..y + h).flat_map(|y| (*x..x + w).map(move |x| y * size + x)) {
                back[at] += 1;
            }
        }
        let back: String = back.iter().map(|n| char::from(b'0' + n)).collect();
        assert_eq!(back, dark, "each dark square once, and no light one");
        assert!(squares.dark.contains(&(0, 0, 2, size)) || squares.dark.len() < size * size / 2);
        assert_eq!(squares.cell().fract(), 0.0);
        assert!(squares.side() <= SQUARES);
        for bad in [(json!(25), json!("1")), (json!(3), json!("1".repeat(9))), (json!(21), json!("2".repeat(441)))] {
            assert_eq!(Squares::of(&bad.0, &bad.1), None);
        }
    }

    #[test]
    fn an_address_that_counts_as_public_is_offered_and_named_in_the_setting_by_one_press() {
        let w = Window::up();
        assert_eq!(offered(w.ui), None, "answered on another one");
        let m = examples("phones", TOLD).pop().expect("the one with no address");
        w.hears(&m);
        assert_eq!(offered(w.ui).as_deref(), Some("172.10.0.225"));
        assert!(w.stands().contains("counts as a public one"), "{}", w.stands());
        w.sent.take();
        answer_there(w.ui, &w.send, "172.10.0.225");
        assert_eq!(w.sent.take(), [json!({"type": "set_setting", "key": "phone.listen", "value": ["172.10.0.225"]})]);
    }

    #[test]
    fn the_dialog_is_reached_by_its_command_the_gear_and_its_setting() {
        let w = Window::new();
        crate::commands::run(w.ui, &w.send, PHONES);
        assert_eq!(w.page(), Page::List);
        let rows = crate::menus::rows(w.ui, crate::menus::Menu::Manage);
        let there = |r: &crate::menus::Row| matches!(r, crate::menus::Row::Entry { title, command: Some(c), .. } if title == "Phones..." && c == PHONES);
        assert!(rows.iter().any(there));
        assert!(ca_settings::schema::find(ENABLED).is_some());
    }
}
