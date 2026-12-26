//! What the person sent while a turn ran, as the faces show it waiting: each message numbered, changed or taken back
//! until it is read, and said to be read when it is. It waits in one of three ways:
//!
//! - **For this run**, `queued{id, text, ...}`: the turn reads it at its next step (it is put in the session's inbox).
//! - **For the turn's end**, `queued{id, text, later: true, ...}`: whole, what a running turn cannot read (a command,
//!   files), whatever else is to come of the work.
//! - **In the queue** (`send{when: "after"}`), `queued{id, text, later: true, after: true, ...}`: until the work is over,
//!   then as a turn of its own, one after the other (`session::line` decides when, and what holds it).
//!
//! The faces are told:
//!
//! - `queue{items, held?, waits?, says, id?}`: every message still waiting, in the order sent, the queue's last and in
//!   its own order: `{id, text, later, after?, again?, files_gone?, ...}`. `held`: nothing of the queue begins by itself,
//!   and why (`person`, `stopped`, `failed`, `left`, `refused`). `waits`: it waits for the `goal`, the `plan` or the
//!   `models`. `says`: how the queue stands, in words. `state` has `queued: items` and `queue: {held?, waits?, says}`.
//! - `took_in{id, q, text}` as the turn reads one at its next step, just before the notice that says so (the notice
//!   gains `took_in: id`, so a face that reads `took_in` does not take it in twice).
//! - Read as a turn of its own: that turn's `user{late: true}` has `queued: [id]`.
//!
//! They ask (each answered by `queue`, with the message's `id`, or by `queue_error{id, reason}`):
//!
//! - `queue_edit{id, text}`, `queue_cancel{id}`: until it is read.
//! - `queue_clear`: everything that waits; `{only: "after"}`: the queue alone; `{only: "now"}`: what waits for the
//!   running turn or its end alone.
//! - `queue_move{id, before}`: in the queue, before that one (null: last).
//! - `queue_now{id}`: of the queue. While a turn runs, into that run (words only); at rest, its turn begins.
//! - `queue_hold`, `queue_continue`.
//!
//! The inbox is the session's and may hold more than was sent here (what Arena's web chat queued), so a message
//! is found in it by its words, never by its place.

use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::{Map, Value, json};

use crate::ide_ext::{Sent, Shared, kind, send};
use crate::ide_phone::PHONE;
use crate::phone::phones;
use crate::session::left::{self, Words};
use crate::session::line::{FROM_A_PHONE, Held, Item, Line, PHONE_GONE, Waits};

/// One message waiting for the running turn, or its end.
#[derive(Debug, Clone, PartialEq)]
struct Waiting {
    id: u64,
    /// The message as the face sent it.
    msg: Value,
    /// What the thread shows.
    shown: String,
    /// What the model reads (what is in the inbox, for one read at the next step).
    model: String,
    /// It waits whole for the turn's end.
    later: bool,
    /// What the areas added to its `queued` (its quote, its files).
    fields: Map<String, Value>,
    /// The phone that sent it ([`PHONE`]).
    phone: Option<String>,
}

/// The phone a message is from, as the driver marked it.
fn phone_of(m: &Value) -> Option<String> {
    m[PHONE].as_str().map(str::to_string)
}

impl Waiting {
    fn item(&self) -> Value {
        let mut v = json!({"id": self.id, "text": self.shown, "later": self.later});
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
}

#[derive(Debug, Default)]
struct List {
    next: u64,
    waiting: Vec<Waiting>,
    /// The running turn's question number.
    q: usize,
    /// A turn runs.
    busy: bool,
    /// The messages that wait for the work to be over.
    line: Line,
    /// How the queue stood when the faces were told last.
    told: String,
}

impl List {
    fn number(&mut self) -> u64 {
        self.next += 1;
        self.next
    }
}

/// What waits, kept by the driver (`sh.kept.of::<Queue>()`).
#[derive(Debug, Default)]
pub struct Queue(Mutex<List>);

impl Queue {
    fn list(&self) -> MutexGuard<'_, List> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Numbers a message sent meanwhile and, unless it waits for the turn's end, puts it in the inbox for the
    /// turn's next step. Its number.
    fn wait(&self, inbox: &Mutex<Vec<String>>, sent: &Sent, later: bool) -> u64 {
        let mut l = self.list();
        let id = l.number();
        if !later && let Ok(mut i) = inbox.lock() {
            i.push(sent.model.clone());
        }
        let mut fields = sent.fields.clone();
        fields.remove("id");
        let (msg, shown, model) = (sent.msg.clone(), sent.shown.clone(), sent.model.clone());
        let phone = phone_of(&msg);
        l.waiting.push(Waiting { id, msg, shown, model, later, fields, phone });
        id
    }

    /// A message of the queue goes into the running turn after all, under its number: in the inbox and among those
    /// that wait at once, as [`Queue::wait`] puts one, so that a step that reads it finds it waiting.
    fn put_in_run(&self, inbox: &Mutex<Vec<String>>, w: Waiting) {
        let mut l = self.list();
        if let Ok(mut i) = inbox.lock() {
            i.push(w.model.clone());
        }
        l.waiting.push(w);
    }

    /// The message of this number as it was sent, when it waits for the running turn.
    fn sent(&self, id: u64) -> Option<Value> {
        self.list().waiting.iter().find(|w| !w.later && w.id == id).map(|w| w.msg.clone())
    }

    /// The words of all that waits, as the model is to read them.
    fn words(&self) -> Vec<Words> {
        self.list().waiting.iter().map(|w| Words { text: w.model.clone(), phone: w.phone.clone() }).collect()
    }

    /// The session goes into yolo mode: what a phone sent for the running turn, and that did not read it yet, waits in
    /// the queue instead, before all others. Whether there was any.
    fn out_of_the_run(&self, inbox: &Mutex<Vec<String>>, after: i64) -> bool {
        let mut l = self.list();
        let Ok(mut i) = inbox.lock() else { return false };
        let mut out = Vec::new();
        let waiting = std::mem::take(&mut l.waiting);
        for w in waiting {
            // What is no more in the inbox the turn has read, in the mode before.
            let at = i.iter().position(|m| *m == w.model).filter(|_| w.phone.is_some() && !w.later);
            let Some(at) = at else {
                l.waiting.push(w);
                continue;
            };
            i.remove(at);
            let Waiting { id, mut msg, shown, fields, phone, .. } = w;
            if let Some(o) = msg.as_object_mut() {
                o.retain(|k, _| !k.starts_with('_'));
            }
            out.push(Item { msg, fields, phone, after, ..Item::new(id, &shown) });
        }
        let any = !out.is_empty();
        l.line.put_first(out);
        any
    }

    /// What still waits, as the faces are told it.
    fn items(&self) -> Vec<Value> {
        let l = self.list();
        l.waiting.iter().map(Waiting::item).chain(l.line.items().iter().map(Item::json)).collect()
    }

    /// The first message waiting for the next step with these words, taken out: the turn has read it.
    fn read(&self, model: &str) -> Option<(Waiting, usize)> {
        let mut l = self.list();
        let at = l.waiting.iter().position(|w| !w.later && w.model == model)?;
        Some((l.waiting.remove(at), l.q))
    }

    /// Every message that waited for the next step, taken out: the turn ended before reading them.
    fn unread(&self) -> Vec<u64> {
        let mut l = self.list();
        let (gone, kept) = std::mem::take(&mut l.waiting).into_iter().partition::<Vec<_>, _>(|w| !w.later);
        l.waiting = kept;
        gone.into_iter().map(|w| w.id).collect()
    }

    /// A message that waited for the turn's end, taken out: its words now, or none when it was taken back.
    fn due(&self, id: u64) -> Option<String> {
        let mut l = self.list();
        let at = l.waiting.iter().position(|w| w.later && w.id == id)?;
        Some(l.waiting.remove(at).model)
    }

    /// Changes a waiting message's words (as the thread shows them, and as the model reads them), or (`None`) takes it
    /// back. `false`: it waits no more (it was read).
    /// The words are `phone`'s then, or (none) the person's at this computer.
    fn change(&self, inbox: &Mutex<Vec<String>>, id: u64, text: Option<(&str, &str)>, phone: Option<&str>) -> bool {
        let mut l = self.list();
        let Some(at) = l.waiting.iter().position(|w| w.id == id) else { return false };
        if !l.waiting[at].later {
            // Read already when it is no more in the inbox: the turn took it at its step's start.
            let Ok(mut i) = inbox.lock() else { return false };
            let Some(inbox_at) = i.iter().position(|m| *m == l.waiting[at].model) else {
                return false;
            };
            match text {
                Some((_, model)) => i[inbox_at] = model.to_string(),
                None => {
                    i.remove(inbox_at);
                }
            }
        }
        match text {
            Some((shown, model)) => {
                let w = &mut l.waiting[at];
                (w.shown, w.model) = (shown.to_string(), model.to_string());
                w.phone = phone.map(str::to_string);
                if w.msg.is_object() {
                    w.msg["text"] = json!(shown);
                }
            }
            None => {
                l.waiting.remove(at);
            }
        }
        true
    }

    /// Takes back everything that waits for the running turn or its end.
    fn clear(&self, inbox: &Mutex<Vec<String>>) {
        let mut l = self.list();
        if let Ok(mut i) = inbox.lock() {
            for w in l.waiting.iter().filter(|w| !w.later) {
                if let Some(at) = i.iter().position(|m| *m == w.model) {
                    i.remove(at);
                }
            }
        }
        l.waiting.clear();
    }
}

/// What waits is kept with the session, so that what the program ends before reading is there again
/// (`session::left`).
fn keep(sh: &Shared) {
    let queue = sh.kept.of::<Queue>();
    let (words, line) = (queue.words(), queue.list().line.kept());
    if let Ok(s) = sh.store.lock() {
        left::keep_words(&s, &sh.session, &words, &line);
    }
}

/// A message sent while a turn runs, waiting: numbered (its `queued` says the number) and, unless it waits for
/// the turn's end, put in the inbox.
pub fn wait(sh: &Shared, sent: &mut Sent, later: bool) {
    let id = sh.kept.of::<Queue>().wait(&sh.inbox, sent, later);
    keep(sh);
    sent.fields.insert("id".into(), json!(id));
}

/// A turn begins: its question number, for `took_in`.
pub fn turn_begins(sh: &Shared, q: usize) {
    let queue = sh.kept.of::<Queue>();
    let mut l = queue.list();
    (l.q, l.busy) = (q, true);
}

/// A turn is over: one the person stopped, or that failed, holds the queue. Whether the queue goes on by itself.
pub fn turn_ends(sh: &Shared, stopped: bool, failed: bool) -> bool {
    let queue = sh.kept.of::<Queue>();
    let mut l = queue.list();
    l.busy = false;
    l.line.ended(stopped, failed);
    l.line.ready(waits(sh))
}

/// The work the queue waits for when nothing runs.
fn waits(sh: &Shared) -> Option<Waits> {
    if sh.goals.get().working() {
        Some(Waits::Goal)
    } else if sh.plan.get().review.as_deref() == Some(ca_tools::plan::PROPOSED) {
        Some(Waits::Plan)
    } else {
        None
    }
}

/// Between turns, with nothing else to begin: whether the next of the queue does. `hinders`: why no message could be
/// sent now (the models being asked for; or, for good, the words of why). The faces are told when how the queue stands
/// has changed.
pub fn ready(sh: &Shared, hinders: Option<Hinders>) -> bool {
    let queue = sh.kept.of::<Queue>();
    let waits = match &hinders {
        Some(Hinders::Asking) => Some(Waits::Models),
        _ => waits(sh),
    };
    let mut l = queue.list();
    let mut ready = l.line.ready(waits);
    if ready && let Some(Hinders::Never(why)) = hinders {
        l.line.hold_for(Held::Refused(why));
        ready = false;
    }
    if ready && (l.line.lacks_files() || l.line.phone_held(yolo(sh), |name| phones::gone(&sh.paths.data, name))) {
        ready = false;
    }
    if !ready && !l.line.is_empty() && l.line.says(waits, false) != l.told {
        drop(l);
        said_as(sh, None, waits);
    }
    ready
}

fn yolo(sh: &Shared) -> bool {
    sh.mode.as_ref().is_some_and(|m| m.get() == ca_agent::Mode::Yolo)
}

/// The session is in yolo mode, or is in it in a moment: nothing a phone sent begins there or is read by its turn. What
/// waited for the turn goes back to the queue, which is held and says why.
pub fn in_yolo(sh: &Shared) {
    let queue = sh.kept.of::<Queue>();
    // Looked at whenever the driver has nothing to do: most of the time nothing here is a phone's.
    let any = {
        let l = queue.list();
        l.waiting.iter().any(|w| w.phone.is_some())
            || l.line.held().is_none() && l.line.items().iter().any(|i| i.phone.is_some())
    };
    if !any {
        return;
    }
    let after = sh.store.lock().map(|s| left::last_seq(&s, &sh.session)).unwrap_or(-1);
    let moved = queue.out_of_the_run(&sh.inbox, after);
    if queue.list().line.phone_held(true, |_| false) || moved {
        keep(sh);
        said(sh, None);
    }
}

/// Phones were switched off: who did that expects nothing more of a phone. What one sent for the running turn, and that
/// did not read yet, goes back to the queue, and a queue with a phone's words in it is held until the person at the
/// computer continues it, changes them or removes them. Called from the thread that saw the settings change.
pub fn phones_off(sh: &Shared) {
    let queue = sh.kept.of::<Queue>();
    let any = {
        let l = queue.list();
        l.waiting.iter().any(|w| w.phone.is_some()) || l.line.items().iter().any(|i| i.phone.is_some())
    };
    if !any {
        return;
    }
    let after = sh.store.lock().map(|s| left::last_seq(&s, &sh.session)).unwrap_or(-1);
    queue.out_of_the_run(&sh.inbox, after);
    queue.list().line.hold_for(Held::PhonesOff);
    keep(sh);
    said(sh, None);
}

/// Why no message can be sent now.
pub enum Hinders {
    /// The models are being asked for.
    Asking,
    /// Until the person does something, and what.
    Never(String),
}

/// The next of the queue begins: the message to send, `late` and numbered as one that waited for a turn's end. It is
/// kept as begun until [`ran`].
pub fn begin(sh: &Shared) -> Option<Value> {
    let seq = sh.store.lock().map(|s| left::last_seq(&s, &sh.session)).unwrap_or(-1);
    let queue = sh.kept.of::<Queue>();
    let item = queue.list().line.begin(seq)?;
    keep(sh);
    said(sh, None);
    let mut m = if item.msg.is_object() { item.msg } else { json!({"type": "send"}) };
    m["text"] = json!(item.text);
    m["late"] = json!(true);
    m["queued"] = json!(item.id);
    if let Some(note) = item.note {
        m[NOTE] = json!(note);
    }
    // The face that sent it was told it is queued, and holds its words no more.
    if let Some(o) = m.as_object_mut() {
        o.remove("key");
        o.remove("when");
    }
    Some(m)
}

/// What the editor showed as a message was queued, on that message as it is sent on: the driver's own, never a face's.
pub const NOTE: &str = "_note";

/// The one begun was sent and its turn is over, or (`refused`) it was not sent after all: it waits again, first, and
/// the queue is held.
pub fn ran(sh: &Shared, refused: Option<String>) {
    let queue = sh.kept.of::<Queue>();
    {
        let mut l = queue.list();
        if l.line.running().is_none() {
            return;
        }
        match refused {
            Some(why) => l.line.back(why),
            None => l.line.ran(),
        }
    }
    keep(sh);
    said(sh, None);
}

/// A message for the queue: after what waits in it. `false`: it was refused, and the face that sent it told why.
pub fn after(sh: &Shared, m: &Value, text: String) -> bool {
    let mut sent = Sent::new(m, text, true);
    crate::ide_ext::shape(sh, &mut sent);
    let mut msg = m.clone();
    if let Some(o) = msg.as_object_mut() {
        o.retain(|k, _| !k.starts_with('_'));
    }
    let after = sh.store.lock().map(|s| left::last_seq(&s, &sh.session)).unwrap_or(-1);
    let queue = sh.kept.of::<Queue>();
    let mut l = queue.list();
    let id = l.number();
    let mut fields = sent.fields.clone();
    // The key is the sending face's, to know its message by as it is queued: no later message carries it.
    for k in ["id", "key"] {
        fields.remove(k);
    }
    let note = crate::ide_editor::queued_note(sh, &sent.model);
    let item = Item { msg, note, after, fields, phone: phone_of(m), ..Item::new(id, &sent.shown) };
    let mut told = item.json();
    if let Err(why) = l.line.add(item) {
        drop(l);
        crate::ide_ext::refuse(&sh.out, m, &why);
        sh.kept.of::<crate::ide_phone::Phones>().forget(&m["key"]);
        return false;
    }
    drop(l);
    keep(sh);
    told["type"] = json!("queued");
    if !m["key"].is_null() {
        told["key"] = m["key"].clone();
    }
    send(&sh.out, told);
    said(sh, Some(id));
    true
}

/// Whether a message for after the work waits though nothing runs: others wait before it.
pub fn takes(sh: &Shared, m: &Value) -> bool {
    !sh.kept.of::<Queue>().list().line.is_empty() && !is_command(sh, m["text"].as_str().unwrap_or("").trim())
}

/// `/queued` alone or with words, and no command or skill of the person's own by that name.
fn is_command(sh: &Shared, line: &str) -> bool {
    line.split_whitespace().next() == Some("/queued") && ca_agent::library::load(&sh.sources).slash("/queued").is_none()
}

/// `/queued` sent while a turn runs: answered at once, as it is about what waits now. `false`: it is not that.
pub fn command(sh: &Shared, line: &str) -> bool {
    let is = is_command(sh, line);
    if is {
        typed(sh, line.strip_prefix("/queued").unwrap_or("").trim());
    }
    is
}

/// Stop, between two turns: the queue does not go on, and one of a held queue that was asked for does not begin.
pub fn stop(sh: &Shared) {
    let queue = sh.kept.of::<Queue>();
    let mut l = queue.list();
    if l.line.is_empty() {
        return;
    }
    l.line.ended(true, false);
    drop(l);
    said(sh, None);
}

/// What an earlier run left is this one's queue, held until the person continues it.
pub fn take_up(sh: &Shared) {
    let left = sh.store.lock().map(|s| left::queue_left(&s, &sh.session)).unwrap_or_default();
    let queue = sh.kept.of::<Queue>();
    let mut l = queue.list();
    let List { next, line, .. } = &mut *l;
    line.take_in(left, || {
        *next += 1;
        *next
    });
}

/// The session is another. The queue stays with the one it was made in, held there until that is taken up again; or,
/// when a message of the queue itself began this one (`/clear`), what followed it was meant for here and comes along.
pub fn moved(was: &Shared, now: &Shared) {
    let queue = was.kept.of::<Queue>();
    let (own, rest) = {
        let mut l = queue.list();
        (l.line.running().is_some(), l.line.give())
    };
    let stays = !own && !rest.is_empty();
    if own {
        keep(was);
    }
    take_up(now);
    if own {
        queue.list().line.put(rest);
    }
    keep(now);
    if stays {
        crate::ide_ext::say(
            &now.out,
            "The queue stays with the session it was made in: it is there when you open that one.",
        );
    }
}

/// What a late face is told of a queue an earlier run left, once more than its items: how to have it without a list.
pub fn left_notice(sh: &Shared) -> Option<Value> {
    let queue = sh.kept.of::<Queue>();
    let l = queue.list();
    (l.line.held() == Some(&Held::Left)).then(|| {
        json!({"type": "notice", "of": "queued", "text": format!(
            "These messages still waited when Code Arena ended, and were not sent:\n{}\n/queued send sends them, \
             /queued discard drops them.",
            l.line.words()
        )})
    })
}

/// `/queued`, typed.
pub fn typed(sh: &Shared, rest: &str) {
    let queue = sh.kept.of::<Queue>();
    // While a turn runs, one asked for now goes into it.
    let into = {
        let l = queue.list();
        let n = rest.strip_prefix("now").and_then(|n| n.trim().trim_start_matches('#').parse::<usize>().ok());
        n.filter(|_| l.busy).and_then(|n| l.line.items().get(n.checked_sub(1)?).map(|i| i.id))
    };
    if let Some(id) = into {
        let done = now(sh, id);
        crate::ide_ext::say(&sh.out, done.as_ref().err().map_or("It goes into this run.", String::as_str));
        if done.is_ok() {
            keep(sh);
            said(sh, Some(id));
        }
        return;
    }
    let (words, changed) = {
        let mut l = queue.list();
        let says = l.line.says(waits(sh), l.busy);
        l.line.typed(rest, &says)
    };
    crate::ide_ext::say(&sh.out, &words);
    if changed {
        keep(sh);
        said(sh, None);
    }
}

/// The turn read a message at its step's start (its notice says so): `took_in`, and the field the notice gains.
pub fn read(sh: &Shared, notice: &str) -> Option<u64> {
    let model = notice.strip_prefix("› ")?.strip_suffix("(sent while it worked)")?.trim_end();
    let (w, q) = sh.kept.of::<Queue>().read(model)?;
    keep(sh);
    send(&sh.out, json!({"type": "took_in", "id": w.id, "q": q, "text": w.shown}));
    Some(w.id)
}

/// The messages the turn did not read, now said again as a turn of their own: their numbers.
pub fn unread(sh: &Shared) -> Vec<u64> {
    let ids = sh.kept.of::<Queue>().unread();
    keep(sh);
    ids
}

/// A message that waited whole for the turn's end and is now sent: its words as they are now, or none when the
/// person took it back. One that was not numbered here is sent as it is, and so is the queue's, just begun.
pub fn due(sh: &Shared, m: &Value) -> Option<String> {
    match m["queued"].as_u64() {
        Some(id) if sh.kept.of::<Queue>().list().line.running().is_some_and(|i| i.id == id) => {
            Some(m["text"].as_str().unwrap_or("").to_string())
        }
        Some(id) => {
            let words = sh.kept.of::<Queue>().due(id);
            keep(sh);
            words
        }
        None => Some(m["text"].as_str().unwrap_or("").to_string()),
    }
}

/// What waits, as `state` and a late face have it.
pub fn items(sh: &Shared) -> Value {
    json!(sh.kept.of::<Queue>().items())
}

/// `state` for a face that comes while a turn runs, made as that began: the queue as it is now.
pub fn put(sh: &Shared, v: &mut Value) {
    let mut all = match v["queued"].take() {
        Value::Array(all) => all,
        _ => Vec::new(),
    };
    all.retain(|i| i["after"] != true);
    all.extend(sh.kept.of::<Queue>().list().line.items().iter().map(Item::json));
    v["queued"] = json!(all);
    v["queue"] = stands(sh);
}

/// How the queue stands: `{held?, waits?, says}`, nothing of an empty one.
pub fn stands(sh: &Shared) -> Value {
    stands_as(sh, waits(sh))
}

fn stands_as(sh: &Shared, waits: Option<Waits>) -> Value {
    let queue = sh.kept.of::<Queue>();
    let l = queue.list();
    let mut v = json!({});
    if l.line.is_empty() {
        return v;
    }
    v["says"] = json!(l.line.says(waits, l.busy));
    if let Some(h) = l.line.held() {
        v["held"] = json!(h.name());
    } else if let Some(w) = waits {
        v["waits"] = json!(w.name());
    }
    v
}

/// Tells every face what waits now.
pub fn said(sh: &Shared, id: Option<u64>) {
    said_as(sh, id, waits(sh));
}

fn said_as(sh: &Shared, id: Option<u64>, waits: Option<Waits>) {
    let mut v = stands_as(sh, waits);
    let goes_on = {
        let queue = sh.kept.of::<Queue>();
        let mut l = queue.list();
        l.told = v["says"].as_str().unwrap_or("").to_string();
        // One that was taken out to begin is not in it any more, and its turn has not begun yet, or is not over yet:
        // between two turns of the queue the session is at work.
        l.line.ready(waits) || l.line.running().is_some()
    };
    sh.kept.of::<crate::ide_phone::Phones>().beside(crate::ide_phone::QUEUE, goes_on);
    v["type"] = json!("queue");
    v["items"] = items(sh);
    if let Some(id) = id {
        v["id"] = json!(id);
    }
    send(&sh.out, v);
}

/// A message of the queue for the turn that runs, to read at its next step; at rest its turn begins next.
fn now(sh: &Shared, id: u64) -> Result<(), String> {
    const GONE: &str = "It does not wait any more.";
    let queue = sh.kept.of::<Queue>();
    let mut l = queue.list();
    if !l.busy {
        return if l.line.now(id) { Ok(()) } else { Err(GONE.into()) };
    }
    let item = l.line.get(id).ok_or(GONE)?;
    if item.is_command() {
        return Err("A command cannot go into a run: it runs when the answer is over.".into());
    }
    if item.has_files() {
        return Err("A message with files cannot go into a run: it runs when the answer is over.".into());
    }
    if item.phone.is_some() && yolo(sh) {
        return Err(format!("It cannot go into this run: {FROM_A_PHONE}"));
    }
    if item.phone.as_deref().is_some_and(|name| phones::gone(&sh.paths.data, name)) {
        return Err(format!("It cannot go into this run: {PHONE_GONE}"));
    }
    let item = l.line.take(id).ok_or(GONE)?;
    drop(l);
    let mut msg = item.msg;
    if msg.is_object() {
        // Its line is in the folder's history since it was queued.
        msg["late"] = json!(true);
    }
    let mut sent = Sent::new(&msg, item.text, true);
    crate::ide_ext::shape(sh, &mut sent);
    let (shown, model) = (sent.shown, sent.model);
    queue
        .put_in_run(&sh.inbox, Waiting { id, msg, shown, model, later: false, fields: item.fields, phone: item.phone });
    Ok(())
}

/// The faces' requests: `queue_edit`, `queue_cancel`, `queue_clear`, `queue_move`, `queue_now`, `queue_hold`,
/// `queue_continue`.
pub fn asked(sh: &Shared, m: &Value) -> bool {
    const GONE: &str = "It does not wait any more.";
    const WHICH: &str = "Nothing was cleared: `only` is \"after\" (the queue) or \"now\" (what waits for this answer).";
    let queue = sh.kept.of::<Queue>();
    let id = m["id"].as_u64().unwrap_or(0);
    let of_line = || queue.list().line.get(id).is_some();
    let yes = |done: bool| if done { Ok(()) } else { Err(GONE.to_string()) };
    let done: Result<(), String> = match kind(m) {
        "queue_edit" => match m["text"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
            Some(t) if of_line() => {
                let mut l = queue.list();
                let done = l.line.edit(id, t);
                if done.is_ok() {
                    l.line.sent_by(id, phone_of(m).as_deref());
                }
                done
            }
            Some(t) => {
                // The quote and the lines of files that go with it stay with it.
                let mut sent = Sent::new(&queue.sent(id).unwrap_or_default(), t.to_string(), true);
                if sent.msg.is_object() {
                    sent.msg["late"] = json!(true);
                    crate::ide_ext::shape(sh, &mut sent);
                }
                yes(queue.change(&sh.inbox, id, Some((t, &sent.model)), phone_of(m).as_deref()))
            }
            None => Err("A message has words: remove it instead.".into()),
        },
        "queue_cancel" => {
            let taken = queue.list().line.take(id).is_some();
            yes(taken || queue.change(&sh.inbox, id, None, None))
        }
        // A word this version does not know clears nothing: it may have meant less than everything.
        "queue_clear" => match (m["only"].is_null(), m["only"].as_str()) {
            (true, _) => {
                queue.list().line.clear();
                queue.clear(&sh.inbox);
                Ok(())
            }
            (_, Some("after")) => {
                queue.list().line.clear();
                Ok(())
            }
            (_, Some("now")) => {
                queue.clear(&sh.inbox);
                Ok(())
            }
            _ => Err(WHICH.into()),
        },
        "queue_move" => yes(queue.list().line.put_before(id, m["before"].as_u64())),
        "queue_now" => now(sh, id),
        // Both are so when there is nothing to hold or to continue: another face was there first.
        "queue_hold" => {
            queue.list().line.hold();
            Ok(())
        }
        "queue_continue" => {
            queue.list().line.go_on();
            Ok(())
        }
        _ => return false,
    };
    match done {
        Ok(()) => {
            keep(sh);
            said(sh, m["id"].as_u64());
        }
        Err(why) => send(&sh.out, json!({"type": "queue_error", "id": m["id"], "reason": why})),
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(text: &str) -> Sent {
        Sent::new(&Value::Null, text.to_string(), true)
    }

    #[test]
    fn a_message_waiting_is_changed_or_taken_back_until_the_turn_reads_it() {
        let (q, inbox) = (Queue::default(), Mutex::new(Vec::new()));
        let a = q.wait(&inbox, &sent("and the tests"), false);
        // Arena's web chat put one in between.
        inbox.lock().expect("inbox").push("from the web".into());
        let b = q.wait(&inbox, &sent("then commit"), false);
        let c = q.wait(&inbox, &sent("/explain it"), true);
        assert_eq!(
            *inbox.lock().expect("inbox"),
            ["and the tests", "from the web", "then commit"],
            "a command waits apart"
        );
        assert!(q.change(&inbox, b, Some(("then commit and push", "then commit and push")), None));
        assert_eq!(*inbox.lock().expect("inbox"), ["and the tests", "from the web", "then commit and push"]);
        assert!(q.change(&inbox, a, None, None));
        assert_eq!(*inbox.lock().expect("inbox"), ["from the web", "then commit and push"]);
        assert!(q.change(&inbox, c, Some(("/explain the parser", "/explain the parser")), None));
        // The turn's next step reads the inbox: what waited is read and can no longer change.
        std::mem::take(&mut *inbox.lock().expect("inbox"));
        assert!(!q.change(&inbox, b, Some(("no", "no")), None), "read already");
        assert!(!q.change(&inbox, 99, None, None), "none such");
        assert_eq!(q.read("then commit and push").map(|(w, _)| w.id), Some(b));
        assert_eq!(q.read("then commit and push"), None, "read once");
        let ids: Vec<u64> = q.items().iter().filter_map(|i| i["id"].as_u64()).collect();
        assert_eq!(ids, [c]);
        assert_eq!(q.due(c).as_deref(), Some("/explain the parser"));
        assert_eq!(q.due(c), None, "sent once");
    }

    #[test]
    fn what_the_turn_did_not_read_is_said_again_and_clear_takes_all_back() {
        let (q, inbox) = (Queue::default(), Mutex::new(Vec::new()));
        let a = q.wait(&inbox, &sent("one"), false);
        let later = q.wait(&inbox, &sent("/two"), true);
        let b = q.wait(&inbox, &sent("three"), false);
        assert_eq!(q.unread(), [a, b]);
        assert_eq!(q.items().len(), 1, "the command still waits");
        q.wait(&inbox, &sent("four"), false);
        q.clear(&inbox);
        assert!(q.items().is_empty());
        assert_eq!(
            *inbox.lock().expect("inbox"),
            ["one", "three"],
            "the inbox is the driver's to empty at the turn's end"
        );
        assert_eq!(q.due(later), None, "taken back");
    }

    #[test]
    fn one_of_the_queue_sent_into_the_run_is_read_under_its_number_once() {
        let (q, inbox) = (Queue::default(), Mutex::new(Vec::new()));
        let w = Waiting {
            id: 7,
            msg: Value::Null,
            shown: "mind the tests".into(),
            model: "mind the tests".into(),
            later: false,
            fields: Map::new(),
            phone: None,
        };
        q.put_in_run(&inbox, w);
        assert_eq!(*inbox.lock().expect("inbox"), ["mind the tests"]);
        assert_eq!(q.words(), [Words { text: "mind the tests".into(), phone: None }]);
        // The step reads the inbox, and says so: it waits no more, and is not kept to be offered again.
        std::mem::take(&mut *inbox.lock().expect("inbox"));
        assert_eq!(q.read("mind the tests").map(|(w, _)| w.id), Some(7));
        assert!(q.words().is_empty() && q.unread().is_empty());
    }

    #[test]
    fn what_a_phone_sent_for_the_turn_waits_in_the_queue_once_the_session_goes_into_yolo() {
        let (q, inbox) = (Queue::default(), Mutex::new(Vec::new()));
        let phone = |t: &str| Sent::new(&json!({"type": "send", "text": t, PHONE: "Pixel"}), t.into(), true);
        let read = q.wait(&inbox, &phone("read already"), false);
        std::mem::take(&mut *inbox.lock().expect("inbox"));
        let mine = q.wait(&inbox, &sent("mine"), false);
        let (a, b) = (q.wait(&inbox, &phone("one"), false), q.wait(&inbox, &phone("two"), false));
        assert_eq!(q.words()[2], Words { text: "one".into(), phone: Some("Pixel".into()) });
        assert!(q.out_of_the_run(&inbox, 4));
        assert_eq!(*inbox.lock().expect("inbox"), ["mine"]);
        let l = q.list();
        assert_eq!(l.waiting.iter().map(|w| w.id).collect::<Vec<_>>(), [read, mine]);
        let queued: Vec<_> = l.line.items().iter().map(|i| (i.id, i.phone.as_deref(), i.msg.get(PHONE))).collect();
        assert_eq!(queued, [(a, Some("Pixel"), None), (b, Some("Pixel"), None)]);
        drop(l);
        assert!(!q.out_of_the_run(&inbox, 4));
    }

    #[test]
    fn an_item_has_what_the_areas_added_to_it() {
        let (q, inbox) = (Queue::default(), Mutex::new(Vec::new()));
        let mut s = sent("look here");
        s.fields.insert("quote".into(), json!("a part"));
        s.fields.insert("id".into(), json!("not this"));
        let id = q.wait(&inbox, &s, false);
        assert_eq!(q.items(), [json!({"id": id, "text": "look here", "later": false, "quote": "a part"})]);
    }
}
