//! A row's thread, told to the page in one shape from wherever it is read: the computer, Arena, or the kept copy.
//!
//! What the page asks for the part before with (`before`) says whose part it was, so that a thread is read on where it was
//! begun when a side goes away or comes back in the middle of it:
//!
//! - `4`: before turn 4, as the computer numbers them. The kept copy of what it told has the same turns.
//! - `arena:ID|X`: `X` is Arena's own word for it (`arena::chats`), `ID` the message that is the first one on the screen:
//!   by that the kept copy finds its place.
//! - `kept:N`: before message N of the kept copy of a chat.
//!
//! Every page that was read is kept, and so are the last turns of the newest sessions ([`fill`]). An answer through Arena
//! that is on this phone alone stands after the kept copy, as Arena's part puts it after its own pages.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::arena::chats;
use crate::keep::{SWITCH, Stage, Turns};
use crate::line::LineError;
use crate::list::{Goes, ask, row_of_session};
use crate::wire::limits::PAGE_TURNS;
use crate::words::lists as words;
use crate::{Core, held, list};

pub const PAGE: &[&str] = &["phone_thread"];

/// The sessions whose last turns are fetched without being opened.
const NEWEST: usize = 30;
/// How long the computer's page waits for what was added to the chat in Arena.
const ADDED: Duration = Duration::from_secs(3);
/// The messages of a kept chat that are looked at for its last turns.
const LAST: usize = 200;

/// A page of a thread, as its source gives it (the line's `phone_thread`, or `arena::chats::thread`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    pub title: Option<String>,
    pub folder: Option<String>,
    pub mode: Option<String>,
    /// In the protocol's shape.
    pub messages: Vec<Value>,
    /// What the page asks for the one before with; none: this is the beginning.
    pub before: Option<String>,
}

/// Where the page wants to read on.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Before {
    End,
    Turn(i64),
    Arena { id: Option<String>, word: String },
    Kept(i64),
}

impl Before {
    fn read(text: Option<&str>) -> Before {
        let Some(text) = text.filter(|t| !t.is_empty()) else { return Before::End };
        if let Some(rest) = text.strip_prefix("arena:") {
            let (id, word) = rest.split_once('|').unwrap_or(("", rest));
            return Before::Arena { id: Some(id.to_string()).filter(|i| !i.is_empty()), word: word.into() };
        }
        if let Some(n) = text.strip_prefix("kept:").and_then(|n| n.parse().ok()) {
            return Before::Kept(n);
        }
        text.parse().map_or(Before::End, Before::Turn)
    }
}

/// The word for what comes before message `seq` of a kept chat.
pub(crate) fn kept_before(seq: i64) -> String {
    format!("kept:{seq}")
}

/// Arena's word for the part before, as the page gets it.
fn arena_before(page: &Page) -> Option<String> {
    let word = page.before.as_deref()?;
    let id = page.messages.first().and_then(|m| m["arena"].as_str()).unwrap_or("");
    let whole = format!("arena:{id}|{word}");
    // Longer than the page's word may be: without the id, and then the kept copy cannot go on in it.
    Some(if whole.len() <= crate::wire::names::ID { whole } else { format!("arena:|{word}") })
}

/// What is told, and which way it came.
struct Told {
    way: &'static str,
    page: Page,
    at: i64,
    error: Option<String>,
}

impl Told {
    fn nothing(way: &'static str, at: i64, error: &str) -> Told {
        Told { way, page: Page::default(), at, error: Some(error.into()) }
    }
}

pub async fn page(core: &Arc<Core>, m: &Value) {
    list::begin(core).await;
    let (own, m) = (core.clone(), m.clone());
    core.run(async move {
        let row = m["row"].as_str().unwrap_or("");
        let before = Before::read(m["before"].as_str());
        let told = read(&own, row, before).await;
        own.calls.page(&json!({
            "type": "phone_thread", "n": m["n"], "row": row, "way": told.way, "title": told.page.title,
            "folder": told.page.folder, "mode": told.page.mode, "messages": told.page.messages,
            "before": told.page.before, "at": told.at, "error": told.error,
        }));
        let _ = own.keep.looked(&kept_row(&own, row), own.clock.now()).await;
    });
}

/// The name a row's thread is kept under: other work of the computer's shows the thread of the session it runs in.
fn kept_row(core: &Core, row: &str) -> String {
    match core.list.goes(row) {
        Some(Goes::Computer { session }) => row_of_session(&session),
        _ => core.list.chat(row).0,
    }
}

async fn read(core: &Arc<Core>, row: &str, before: Before) -> Told {
    let goes = core.list.goes(row);
    match (&before, goes) {
        (Before::Kept(_), _) => {}
        (Before::End, Some(Goes::Computer { session })) => return of_computer(core, &session, None).await,
        (Before::Turn(t), Some(Goes::Computer { session })) => return of_computer(core, &session, Some(*t)).await,
        (Before::End, Some(Goes::Arena { chat })) => return of_arena(core, row, &chat, &before).await,
        // Begun through Arena: it goes on there though the computer is back, whose turns are counted otherwise.
        (Before::Arena { .. }, _) => {
            if let Some(chat) = core.list.chat(row).1 {
                return of_arena(core, row, &chat, &before).await;
            }
        }
        _ => {}
    }
    match of_copy(core, &kept_row(core, row), &before).await {
        Some(told) => told,
        None => Told::nothing("kept", core.clock.now(), words::NOT_KEPT_HERE),
    }
}

// ---- the computer ----

async fn of_computer(core: &Arc<Core>, session: &str, before: Option<i64>) -> Told {
    let row = row_of_session(session);
    let mut q = json!({"type": "phone_thread", "session": session});
    if let Some(t) = before {
        q["before"] = json!(t);
    }
    let now = core.clock.now();
    // Whose answer it is: when another computer is shown by the time it came, it is not kept as that one's.
    let of = core.list.shown();
    let m = match ask(core, q).await {
        Ok(m) => m,
        Err(LineError::Refused(why, _)) if why == "gone" => return Told::nothing("computer", now, words::GONE),
        // It went away meanwhile, or could not.
        Err(_) => {
            let before = before.map_or(Before::End, Before::Turn);
            return match of_copy(core, &row, &before).await {
                Some(told) => told,
                None => Told::nothing("kept", now, words::COMPUTER_DID_NOT),
            };
        }
    };
    let text = |k: &str| m[k].as_str().map(str::to_string);
    let mut page = Page {
        title: text("title"),
        folder: text("folder"),
        mode: text("mode"),
        messages: m["messages"].as_array().cloned().unwrap_or_default(),
        before: (m["earlier"].as_i64().unwrap_or(0) > 0)
            .then(|| m["first_turn"].as_i64().map(|t| t.to_string()))
            .flatten(),
    };
    if core.list.shown() == of {
        keep_turns(core, session, before, &m).await;
    }
    if before.is_none() && m["error"].is_null() {
        added(core, &row, m["upto"].as_str(), &mut page.messages).await;
    }
    Told { way: "computer", page, at: now, error: text("error") }
}

/// Keeps a page the computer told of a session (`phone_thread`, or `state` of the one that is followed).
async fn keep_turns(core: &Core, session: &str, before: Option<i64>, m: &Value) {
    let Some(source) = core.list.shown().filter(|_| m["error"].is_null()) else { return };
    let first = m["first_turn"].as_i64().or_else(|| m["messages"][0]["turn"].as_i64());
    let page = Turns {
        source,
        facts: json!({"title": m["title"], "folder": m["folder"], "mode": m["mode"],
            "updated": core.list.updated(session)}),
        messages: m["messages"].as_array().cloned().unwrap_or_default(),
        first,
        whole: m["earlier"].as_i64().unwrap_or(0) == 0,
        read: core.clock.now(),
    };
    // A copy that cannot be written is only not there the next time.
    let _ = core.keep.set_turns(&row_of_session(session), before, page).await;
}

/// The computer `of` told the state of the session that is followed (`state`), with the last page of its thread: that
/// is kept, as a thread that was opened is.
pub async fn told(core: &Arc<Core>, of: &str, session: &str, m: &Value) {
    list::begin(core).await;
    // Told by the computer `of`: when another one is shown by now, it is not that one's to keep.
    if core.list.shown().as_deref() == Some(of) {
        keep_turns(core, session, None, m).await;
    }
}

/// What was added to the session's chat in Arena since the computer looked there last: after the message `upto`. Arena's
/// list may not say which message is a chat's last: then the chat is looked at.
async fn added(core: &Arc<Core>, row: &str, upto: Option<&str>, messages: &mut Vec<Value>) {
    let Some(chat) = core.list.chat(row).1 else { return };
    let last = core.list.last_of(&chat);
    let Some(upto) = upto else { return };
    let has = |id: &Value| id.is_string() && (id == upto || messages.iter().any(|m| m["arena"] == *id));
    if last.as_ref().is_some_and(|l| has(&json!(l))) {
        return;
    }
    let more = json!({"role": "mark", "text": words::NEWER_IN_ARENA});
    let Some(page) = tokio::time::timeout(ADDED, arena_page(core, &chat, None)).await.ok().flatten() else {
        // Arena did not say in time: that there is more is said all the same, when that is known.
        if last.is_some() {
            messages.push(more);
        }
        return;
    };
    // The message `upto` itself may be within another one: a call's result is.
    let from = page.messages.iter().rposition(|m| has(&m["arena"])).map(|at| at + 1);
    if !page.messages[from.unwrap_or(0)..].iter().any(|m| m["arena"].is_string()) {
        return;
    }
    keep_page(core, &chat, None, &page).await;
    match from {
        Some(from) => messages.extend(page.messages.into_iter().skip(from)),
        // More than one page of it.
        None => messages.push(more),
    }
}

// ---- Arena ----

async fn arena_page(core: &Arc<Core>, chat: &str, before: Option<&str>) -> Option<Page> {
    #[cfg(test)]
    if let Some(chats) = held(&core.list.chats).as_mut() {
        return chats(chat, before);
    }
    chats::thread(core, chat, before).await.ok()
}

/// Keeps a page of a chat as Arena gave it. `first`: the message that was the first one on the screen, when this is the
/// page before it.
async fn keep_page(core: &Core, chat: &str, first: Option<&str>, page: &Page) {
    let facts = json!({"title": page.title, "folder": page.folder, "mode": page.mode});
    let (begins, messages) = (page.before.is_none(), page.messages.clone());
    // A copy that cannot be written is only not there the next time.
    let _ = core.keep.set_page(&list::row_of_chat(chat), first, begins, facts, messages, core.clock.now()).await;
}

/// Arena's part told the page a chat's last turns by itself (`state` of the one that is followed): they are kept, as a
/// thread that was opened is.
pub async fn told_through_arena(core: &Arc<Core>, chat: &str, page: &Page) {
    list::begin(core).await;
    keep_page(core, chat, None, page).await;
}

async fn of_arena(core: &Arc<Core>, row: &str, chat: &str, before: &Before) -> Told {
    let (word, first) = match before {
        Before::Arena { id, word } => (Some(word.as_str()), id.as_deref()),
        _ => (None, None),
    };
    let now = core.clock.now();
    if let Some(mut page) = arena_page(core, chat, word).await {
        // Without the message it ends before nobody could say where it belongs.
        if word.is_none() || first.is_some() {
            keep_page(core, chat, first, &page).await;
        }
        page.before = arena_before(&page);
        return Told { way: "arena", page, at: now, error: None };
    }
    match of_copy(core, &core.list.chat(row).0, before).await {
        Some(told) => told,
        None => Told::nothing("kept", now, words::ARENA_DID_NOT),
    }
}

// ---- the kept copy ----

/// A page of what is kept of a row. None: nothing of it is.
async fn of_copy(core: &Core, row: &str, before: &Before) -> Option<Told> {
    let (turns, places) = core.keep.copies(row).await.ok()?;
    // At the end the copy that was read last; further back the one the reading began in.
    let by_turns = match before {
        Before::Turn(_) => true,
        Before::Kept(_) | Before::Arena { .. } => false,
        Before::End => turns > places,
    };
    let mut told = if by_turns { of_turns(core, row, before).await } else { of_places(core, row, before).await };
    if *before == Before::End {
        let own = not_in_arena(core, row, told.as_ref().map(|t| t.page.messages.as_slice()).unwrap_or_default()).await;
        if !own.is_empty() {
            let none = || Told { way: "kept", page: Page::default(), at: core.clock.now(), error: None };
            told.get_or_insert_with(none).page.messages.extend(own);
        }
    }
    told
}

/// What of an answer through Arena is on this phone alone, with its question where the copy has not got it: what came
/// before a cut or a kill, and what is whole and stays beside the chat. A question Arena may not have is not shown as said.
async fn not_in_arena(core: &Core, row: &str, copy: &[Value]) -> Vec<Value> {
    let mut own = Vec::new();
    for a in core.keep.answers().await.unwrap_or_default() {
        if a.row != row || a.text.is_empty() || a.stage == Stage::Asked {
            continue;
        }
        let asked = |m: &Value| m["role"] == "user" && m["text"] == a.question.as_str();
        if !copy.iter().chain(&own).any(asked) {
            own.push(json!({"role": "user", "text": a.question}));
        }
        let ended = if a.stage == Stage::Answering { "interrupted" } else { "beside" };
        own.push(json!({"role": "assistant", "text": a.text, "ended": ended}));
    }
    own
}

fn copied(facts: &Value, read: i64, messages: Vec<Value>, before: Option<String>) -> Told {
    let text = |k: &str| facts[k].as_str().map(str::to_string);
    let page = Page { title: text("title"), folder: text("folder"), mode: text("mode"), messages, before };
    let error = page.messages.is_empty().then(|| words::EARLIER_NOT_KEPT.to_string());
    Told { way: "kept", page, at: read, error }
}

async fn of_turns(core: &Core, row: &str, before: &Before) -> Option<Told> {
    let turn = if let Before::Turn(t) = before { Some(*t) } else { None };
    let t = core.keep.turns(row, turn, PAGE_TURNS).await.ok()??;
    // More of it is on the computer, though not here: asked for, it is given when the computer answers then.
    let more = t.first.filter(|_| !t.whole).map(|f| f.to_string());
    let mut told = copied(&t.facts, t.read, t.messages, more);
    if turn.is_none() {
        // A session with no messages yet is no copy that ends.
        told.error = None;
    }
    Some(told)
}

async fn of_places(core: &Core, row: &str, before: &Before) -> Option<Told> {
    let seq = match before {
        Before::Kept(n) => Some(*n),
        Before::Arena { id, .. } => {
            // Where the message that was the first one on the screen is; without it nobody can say what came before.
            let all = core.keep.thread(row, None, usize::MAX >> 1).await.ok()??;
            let at = id.as_deref().and_then(|id| all.messages.iter().position(|m| m["arena"] == id));
            match at {
                Some(at) => Some(all.first + at as i64),
                None => return Some(copied(&all.facts, all.read, Vec::new(), None)),
            }
        }
        _ => None,
    };
    let mut t = core.keep.thread(row, seq, LAST).await.ok()??;
    let from = last_turns(&t.messages);
    t.messages.drain(..from);
    let first = t.first + from as i64;
    let whole = t.facts["whole"] == true;
    let mut told = copied(&t.facts, t.read, t.messages, None);
    if !told.page.messages.is_empty() && first > 0 {
        // Before the beginning of the chat there is nothing to ask for; before that of the copy it is said that more is.
        let begins = whole && core.keep.thread(row, Some(first), 1).await.ok()??.messages.is_empty();
        told.page.before = (!begins).then(|| kept_before(first));
    }
    if seq.is_none() {
        told.error = None;
    }
    Some(told)
}

/// Where the last turns begin: at a question of the person's.
fn last_turns(messages: &[Value]) -> usize {
    let questions = messages.iter().enumerate().filter(|(_, m)| m["role"] == "user" && m["note"] != true);
    let begins: Vec<usize> = questions.map(|(at, _)| at).collect();
    if begins.len() < PAGE_TURNS { 0 } else { begins[begins.len() - PAGE_TURNS] }
}

// ---- fetched without being opened ----

/// How far that is.
#[derive(Default)]
pub(crate) struct Filling {
    pub(crate) runs: bool,
    /// To be looked at once more after.
    again: bool,
    /// The sessions the computer did not give, with the time of their rows: not asked for again until that changes.
    not_given: HashMap<String, i64>,
}

/// Fetches the last turns of the newest sessions, those that changed since they were kept, one after the other. Work of
/// its own; asked for while it runs, it looks once more after.
pub(crate) fn fill(core: &Arc<Core>) {
    {
        let mut filling = held(&core.list.filling);
        if filling.runs {
            filling.again = true;
            return;
        }
        filling.runs = true;
    }
    let own = core.clone();
    core.run(async move {
        loop {
            fill_once(&own).await;
            let mut filling = held(&own.list.filling);
            if !std::mem::take(&mut filling.again) {
                filling.runs = false;
                return;
            }
        }
    });
}

async fn fill_once(core: &Arc<Core>) {
    if core.keep.fact(SWITCH).await.ok().flatten().as_deref() == Some("off") {
        return;
    }
    for (session, updated) in core.list.newest(NEWEST) {
        let row = row_of_session(&session);
        // By the time of its row, which is the computer's: this phone's clock may be another.
        let kept = core.keep.turns(&row, None, 0).await.ok().flatten();
        let not_given = held(&core.list.filling).not_given.get(&session) == Some(&updated);
        if not_given || kept.is_some_and(|k| k.facts["updated"] == updated) {
            continue;
        }
        let of = core.list.shown();
        match ask(core, json!({"type": "phone_thread", "session": session})).await {
            // Another computer is shown by now: the rest is that one's to ask for.
            Ok(_) if core.list.shown() != of => return,
            Ok(m) if m["error"].is_null() => keep_turns(core, &session, None, &m).await,
            Ok(_) | Err(LineError::Refused(..)) => {
                held(&core.list.filling).not_given.insert(session, updated);
            }
            Err(_) => return,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::list::stand_in::Phone;
    use crate::list::{Chat, arena, arena_gone, computer, computer_gone};

    const PC: &str = "f9c02884";

    fn q(turn: i64, text: &str) -> Value {
        json!({"role": "user", "text": text, "turn": turn, "q": turn})
    }

    fn a(turn: i64, text: &str, arena: Option<&str>) -> Value {
        json!({"role": "assistant", "text": text, "turn": turn, "arena": arena})
    }

    /// A session of the computer's with this many turns, as `phone_thread` gives a part of it.
    fn of_session(turns: i64, m: &Value) -> Value {
        let end = m["before"].as_i64().unwrap_or(turns + 1);
        let from = (end - 10).max(1);
        let messages: Vec<Value> = (from..end)
            .flat_map(|t| [q(t, &format!("question {t}")), a(t, &format!("answer {t}"), Some(&format!("m{t}")))])
            .collect();
        json!({"type": "phone_thread", "session": m["session"], "title": "Fix the total", "folder": "/shop", "mode": "ask",
            "messages": messages, "earlier": from - 1, "first_turn": from, "upto": format!("m{turns}")})
    }

    /// The computer has the session 1, of 25 turns, and gives it; how often it was asked.
    async fn at_the_computer(p: &Phone, chat: Option<&str>) -> Arc<AtomicUsize> {
        let asked = Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        *held(&p.core.list.line) = Some(Box::new(move |m| {
            if m["type"] != "phone_thread" {
                return Err(LineError::Away);
            }
            count.fetch_add(1, Ordering::SeqCst);
            Ok(of_session(25, m))
        }));
        let row = json!({"id": "1", "session": "1", "kind": "chat", "state": "idle", "title": "Fix the total",
            "updated": 9, "chat": chat, "upto": "m25", "follow": true, "write": true});
        computer(&p.core, PC, &json!({"type": "phone_list", "part": "first", "rows": [row], "at": 1})).await;
        // The newest sessions are fetched by themselves; the tests begin when that is over.
        let filled = async {
            while held(&p.core.list.filling).runs {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(30), filled).await.unwrap();
        asked
    }

    fn chat(last: &str) -> Chat {
        let title = "Fix the total".into();
        Chat { id: "7".into(), title, updated: 9, last: Some(last.into()), first: None, held: None }
    }

    /// Arena has the chat, one message a place, with words of its own for the part before.
    fn in_arena(p: &Phone, count: usize) {
        *held(&p.core.list.chats) = Some(Box::new(move |chat, before| {
            assert_eq!(chat, "7");
            let end = before.map_or(count, |b| b.strip_prefix("place ").unwrap().parse().unwrap());
            let from = end.saturating_sub(4);
            let messages = (from..end)
                .map(|n| {
                    let role = if n % 2 == 0 { "user" } else { "assistant" };
                    json!({"role": role, "text": format!("message {n}"), "arena": format!("m{n}")})
                })
                .collect();
            let before = (from > 0).then(|| format!("place {from}"));
            Some(Page { title: Some("Fix the total".into()), messages, before, ..Page::default() })
        }));
    }

    async fn asked(p: &Phone, before: Option<&str>) -> Value {
        page(&p.core, &json!({"type": "phone_thread", "n": 3, "row": "s:1", "before": before})).await;
        p.page(|m| m["type"] == "phone_thread").await
    }

    fn texts(m: &Value) -> Vec<&str> {
        m["messages"].as_array().unwrap().iter().map(|m| m["text"].as_str().unwrap()).collect()
    }

    #[tokio::test]
    async fn a_thread_is_read_from_the_computer_and_again_from_the_copy_in_one_shape() {
        let dir = tempfile::tempdir().unwrap();
        let there = {
            let p = Phone::start(dir.path(), 1000);
            at_the_computer(&p, None).await;
            let there = asked(&p, None).await;
            assert_eq!(
                (&there["way"], &there["before"], &there["at"]),
                (&json!("computer"), &json!("16"), &json!(1000))
            );
            assert_eq!((texts(&there).len(), texts(&there)[0]), (20, "question 16"));
            assert!(crate::wire::shape::read(crate::wire::names::Way::EngineToPage, &there).is_ok());
            there
        };
        let p = Phone::start(dir.path(), 5000);
        let mut kept = asked(&p, None).await;
        assert_eq!((&kept["way"], &kept["at"]), (&json!("kept"), &json!(1000)));
        kept["way"] = json!("computer");
        assert_eq!(kept, there);
    }

    /// The computer goes away while the person reads back: the word it gave for the part before opens the copy there.
    #[tokio::test]
    async fn reading_back_goes_on_in_the_copy_when_the_computer_goes_away() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        at_the_computer(&p, None).await;
        let one = asked(&p, None).await;
        let two = asked(&p, one["before"].as_str()).await;
        assert_eq!((texts(&two)[0], &two["before"]), ("question 6", &json!("6")));
        computer_gone(&p.core, PC).await;
        let again = asked(&p, one["before"].as_str()).await;
        assert_eq!((&again["way"], texts(&again)), (&json!("kept"), texts(&two)));
        // Further back nothing is kept, and it is not said to be the beginning.
        assert_eq!(again["before"], "6");
        let none = asked(&p, Some("6")).await;
        assert_eq!((texts(&none).len(), &none["error"]), (0, &json!(words::EARLIER_NOT_KEPT)));
        // With the computer back it goes on there, to the beginning.
        at_the_computer(&p, None).await;
        let three = asked(&p, Some("6")).await;
        assert_eq!((texts(&three)[0], three.get("before")), ("question 1", None));
        computer_gone(&p.core, PC).await;
        assert_eq!(asked(&p, Some("6")).await.get("before"), None);
    }

    #[tokio::test]
    async fn the_same_page_read_twice_is_there_once_and_a_hole_is_never_shown() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        at_the_computer(&p, None).await;
        asked(&p, None).await;
        asked(&p, None).await;
        assert_eq!(p.core.keep.find("question", 0).await.unwrap().len(), 10);
        let all = |p: &Phone| {
            let core = p.core.clone();
            async move {
                let t = core.keep.turns("s:1", None, 100).await.unwrap().unwrap();
                t.messages.iter().filter_map(|m| m["turn"].as_i64()).collect::<std::collections::BTreeSet<_>>()
            }
        };
        // Two more turns: what is kept goes on.
        told(&p.core, PC, "1", &of_session(27, &json!({}))).await;
        assert_eq!(all(&p).await, (16..=27).collect());
        // Many more: what was kept has a hole after it, and goes.
        told(&p.core, PC, "1", &of_session(60, &json!({}))).await;
        assert_eq!(all(&p).await, (51..=60).collect());
        // Taken back to an earlier question on the computer: what came after is not there any more.
        told(&p.core, PC, "1", &of_session(55, &json!({}))).await;
        assert_eq!(all(&p).await, (46..=55).collect());
        // A part in the middle whose end nothing kept meets is only shown.
        let middle = Turns { first: Some(1), messages: vec![q(1, "x")], source: PC.into(), ..Turns::default() };
        p.core.keep.set_turns("s:1", Some(11), middle).await.unwrap();
        assert_eq!(all(&p).await, (46..=55).collect());
    }

    #[tokio::test]
    async fn a_chat_read_through_arena_is_read_on_in_its_copy() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        at_the_computer(&p, Some("7")).await;
        in_arena(&p, 12);
        arena(&p.core, true, vec![chat("m11")], vec![]).await;
        computer_gone(&p.core, PC).await;
        p.at(2000);
        let one = asked(&p, None).await;
        assert_eq!((&one["way"], &one["before"]), (&json!("arena"), &json!("arena:m8|place 8")));
        let two = asked(&p, one["before"].as_str()).await;
        assert_eq!((&two["way"], texts(&two)[0]), (&json!("arena"), "message 4"));
        let three = asked(&p, two["before"].as_str()).await;
        assert_eq!((&three["way"], texts(&three)[0], three.get("before")), (&json!("arena"), "message 0", None));
        // The computer is back in the middle of it: its turns are counted otherwise, so it goes on through Arena.
        at_the_computer(&p, Some("7")).await;
        assert_eq!(asked(&p, one["before"].as_str()).await["way"], "arena");
        computer_gone(&p.core, PC).await;
        arena_gone(&p.core).await;
        let kept = asked(&p, one["before"].as_str()).await;
        assert_eq!((&kept["way"], texts(&kept).last()), (&json!("kept"), Some(&"message 7")));
        // A place the copy does not have.
        let lost = asked(&p, Some("arena:other|place 8")).await;
        assert_eq!((texts(&lost).len(), &lost["error"]), (0, &json!(words::EARLIER_NOT_KEPT)));
        // At its end the copy that was read last is shown: Arena's here, whole and with no beginning before its own.
        let end = asked(&p, None).await;
        assert_eq!((texts(&end)[0], texts(&end).last(), end.get("before")), ("message 0", Some(&"message 11"), None));
        assert_eq!((&end["way"], &end["title"], &end["at"]), (&json!("kept"), &json!("Fix the total"), &json!(2000)));
        assert_eq!(p.core.keep.find("message 4", 0).await.unwrap().len(), 1);
    }

    /// A chat of Arena's alone, opened once: it is there with everything away, after a start too, and so is what came of
    /// an answer when the app was ended in the middle of it.
    #[tokio::test]
    async fn a_chat_of_arenas_alone_is_kept_with_what_came_of_an_answer() {
        let dir = tempfile::tempdir().unwrap();
        let of = |stage, question: &str, text: &str| crate::keep::Answer {
            reference: format!("r-{question}"),
            row: "c:7".into(),
            stage,
            model: "m".into(),
            question: question.into(),
            text: text.into(),
            began: 5,
        };
        let row = json!({"type": "phone_thread", "row": "c:7"});
        {
            let p = Phone::start(dir.path(), 1000);
            in_arena(&p, 6);
            arena(&p.core, true, vec![chat("m5")], vec![]).await;
            page(&p.core, &row).await;
            assert_eq!(p.page(|m| m["type"] == "phone_thread").await["way"], "arena");
            p.core.keep.set_answer(of(Stage::Answering, "And now?", "Half of")).await.unwrap();
        }
        let p = Phone::start(dir.path(), 5000);
        page(&p.core, &row).await;
        let m = p.page(|m| m["type"] == "phone_thread").await;
        assert_eq!((&m["way"], &m["at"], m.get("error")), (&json!("kept"), &json!(1000), None));
        assert_eq!(texts(&m), ["message 2", "message 3", "message 4", "message 5", "And now?", "Half of"]);
        assert_eq!(m["messages"][5]["ended"], "interrupted");
        // One whose question the copy has, and one that may not have reached Arena.
        p.core.keep.drop_answer("r-And now?").await.unwrap();
        p.core.keep.set_answer(of(Stage::Beside, "message 4", "Mine")).await.unwrap();
        p.core.keep.set_answer(of(Stage::Asked, "Sent?", "")).await.unwrap();
        page(&p.core, &row).await;
        let m = p.page(|m| m["type"] == "phone_thread").await;
        assert_eq!(texts(&m)[3..], ["message 5", "Mine"]);
        assert_eq!(m["messages"][4]["ended"], "beside");
        // A chat nothing is kept of but that.
        p.core
            .keep
            .set_answer(crate::keep::Answer { row: "c:8".into(), ..of(Stage::Answering, "New", "A") })
            .await
            .unwrap();
        page(&p.core, &json!({"type": "phone_thread", "row": "c:8"})).await;
        assert_eq!(texts(&p.page(|m| m["type"] == "phone_thread").await), ["New", "A"]);
    }

    /// What Arena's part tells the page by itself is kept as well, but for what is no message of Arena's.
    #[tokio::test]
    async fn what_arenas_part_tells_by_itself_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        let messages = vec![
            json!({"role": "user", "text": "Q", "arena": "m1"}),
            json!({"role": "assistant", "text": "on this phone alone"}),
        ];
        told_through_arena(&p.core, "7", &Page { messages, ..Page::default() }).await;
        assert_eq!(p.core.keep.thread("c:7", None, 9).await.unwrap().unwrap().messages.len(), 1);
        p.core.keep.set_fact(SWITCH, "off").await.unwrap();
        told_through_arena(&p.core, "8", &Page { messages: vec![json!({"arena": "m1"})], ..Page::default() }).await;
        assert!(p.core.keep.thread("c:8", None, 9).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn what_was_added_in_arena_stands_after_the_computers_page() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        at_the_computer(&p, Some("7")).await;
        // The computer has the chat up to m25, and Arena two more.
        in_arena(&p, 28);
        arena(&p.core, true, vec![chat("m27")], vec![]).await;
        let m = asked(&p, None).await;
        assert_eq!((&m["way"], &texts(&m)[19..]), (&json!("computer"), &["answer 25", "message 26", "message 27"][..]));
        // More than a page of it: said, and not left out without a word.
        in_arena(&p, 60);
        arena(&p.core, true, vec![chat("m59")], vec![]).await;
        let m = asked(&p, None).await;
        let last = m["messages"].as_array().unwrap().last().unwrap();
        assert_eq!((&last["role"], &last["text"]), (&json!("mark"), &json!(words::NEWER_IN_ARENA)));
        // Nothing new there: nothing is said.
        arena(&p.core, true, vec![chat("m25")], vec![]).await;
        assert_eq!(texts(&asked(&p, None).await).last(), Some(&"answer 25"));
        // Arena's list does not say which message is the last, as of a chat that was never read here: it is looked at.
        let unknown = || vec![Chat { last: None, ..chat("") }];
        arena(&p.core, true, unknown(), vec![]).await;
        in_arena(&p, 26);
        assert_eq!(texts(&asked(&p, None).await).last(), Some(&"answer 25"));
        in_arena(&p, 28);
        assert_eq!(texts(&asked(&p, None).await).last(), Some(&"message 27"));
        // What was added is there with both away, too.
        computer_gone(&p.core, PC).await;
        arena_gone(&p.core).await;
        assert_eq!(texts(&asked(&p, None).await).last(), Some(&"message 27"));
        // Arena does not say: nothing is made up.
        at_the_computer(&p, Some("7")).await;
        arena(&p.core, true, unknown(), vec![]).await;
        *held(&p.core.list.chats) = Some(Box::new(|_, _| None));
        assert_eq!(texts(&asked(&p, None).await).last(), Some(&"answer 25"));
    }

    #[tokio::test]
    async fn the_newest_sessions_are_fetched_once_and_nothing_is_with_the_switch_off() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        let count = at_the_computer(&p, None).await;
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert!(p.core.keep.turns("s:1", None, 10).await.unwrap().is_some());
        fill_once(&p.core).await;
        assert_eq!(count.load(Ordering::SeqCst), 1, "it did not change since");
        p.core.keep.set_fact(SWITCH, "off").await.unwrap();
        assert!(p.core.keep.turns("s:1", None, 10).await.unwrap().is_none());
        fill_once(&p.core).await;
        assert_eq!(count.load(Ordering::SeqCst), 1);
        // One the computer does not give is asked for once, until its row changes.
        p.core.keep.set_fact(SWITCH, "on").await.unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let own = count.clone();
        *held(&p.core.list.line) = Some(Box::new(move |_| {
            own.fetch_add(1, Ordering::SeqCst);
            Err(LineError::Refused("failed".into(), None))
        }));
        fill_once(&p.core).await;
        fill_once(&p.core).await;
        assert_eq!(count.load(Ordering::SeqCst), 1);
        p.core.keep.set_fact(SWITCH, "off").await.unwrap();
        at_the_computer(&p, None).await;
        // It can still be read from the computer.
        assert_eq!(texts(&asked(&p, None).await).len(), 20);
        computer_gone(&p.core, PC).await;
        let none = asked(&p, None).await;
        assert_eq!((texts(&none).len(), &none["error"]), (0, &json!(words::NOT_KEPT_HERE)));
    }

    #[tokio::test]
    async fn why_a_thread_is_not_there_is_said() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        assert_eq!(asked(&p, None).await["error"], words::NOT_KEPT_HERE);
        at_the_computer(&p, None).await;
        *held(&p.core.list.line) = Some(Box::new(|_| Err(LineError::Refused("gone".into(), None))));
        assert_eq!(asked(&p, None).await["error"], words::GONE);
        // The line breaks while it is asked: the copy is shown.
        *held(&p.core.list.line) = Some(Box::new(|_| Err(LineError::Away)));
        let kept = asked(&p, None).await;
        assert_eq!((&kept["way"], texts(&kept).len(), kept.get("error")), (&json!("kept"), 20, None));
    }

    #[test]
    fn where_to_read_on_is_read_as_it_was_said() {
        for (text, is) in [
            (None, Before::End),
            (Some(""), Before::End),
            (Some("4"), Before::Turn(4)),
            (Some("kept:12"), Before::Kept(12)),
            (Some("arena:m1|a|b"), Before::Arena { id: Some("m1".into()), word: "a|b".into() }),
            (Some("arena:|x"), Before::Arena { id: None, word: "x".into() }),
        ] {
            assert_eq!(Before::read(text), is, "{text:?}");
        }
        let page = |id: &str, word: &str| Page {
            messages: vec![json!({"arena": id})],
            before: Some(word.into()),
            ..Page::default()
        };
        assert_eq!(arena_before(&page("m1", "x")).as_deref(), Some("arena:m1|x"));
        assert_eq!(
            arena_before(&page(&"m".repeat(100), &"w".repeat(100))).unwrap(),
            format!("arena:|{}", "w".repeat(100))
        );
    }
}
