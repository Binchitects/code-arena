//! Arena's chats: the list, a chat read on from its stamp, its messages in the page's shape, and who holds it.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use ca_arena::ArenaError;
use ca_arena::chats::{Append, ChatItem, SyncMessage, SyncRead, SyncSummary, calls_of, unread_role};
use serde_json::{Value, json};

use super::answer::{self, Running};
use super::{State, clients};
use crate::keep::{Answer, Queue, Stage};
use crate::list::{self, Goes};
use crate::thread::Page;
use crate::wire::limits;
use crate::words::arena as words;
use crate::{Core, No};

/// The most chats of the list that are asked for.
const LIST: usize = 1000;
/// The most messages of one read, which is Arena's own limit.
const READ: usize = 500;
/// The chats whose messages are held in memory at once.
const HELD: usize = 6;
/// The start of a call's result that is told.
const RESULT: usize = 16 * 1024;

/// Why Arena did not give it. `words::arena` makes the sentence of it.
#[derive(Debug, thiserror::Error)]
pub enum ChatError {
    #[error("not signed in")]
    NotSignedIn,
    #[error(transparent)]
    Arena(#[from] ca_arena::ArenaError),
    /// The key could not be opened.
    #[error(transparent)]
    Keystore(No),
    #[error("the app is locked")]
    Locked,
    /// Arena's own page has an answer under way in this chat.
    #[error("the chat is answering on the web")]
    OnTheWeb,
    #[error("not there yet")]
    NotYet,
}

/// What is held of a chat.
#[derive(Default)]
pub(super) struct Chat {
    /// What was read of it. Held while it is read on, so that it is read by one at a time.
    pub read: Arc<tokio::sync::Mutex<Read>>,
    used: Option<Instant>,
    /// What waits, the first one first. One whose turn had begun and that Arena has not is the question that was not
    /// sent.
    pub queue: Queue,
    /// Why the first one was not sent.
    pub why_not: Option<&'static str>,
    pub running: Option<Running>,
    /// A question that is in Arena and whose answer did not come, or only in part, and why.
    pub cut: Option<(Answer, &'static str)>,
    /// Answers that are whole and not in Arena: a [`Stage::Answered`] is still to be added, a [`Stage::Beside`] is not.
    pub beside: Vec<Answer>,
    /// The model the person chose for it.
    pub model: Option<String>,
    /// Who else works in it.
    pub held: Option<String>,
    /// The row its queue was written under last.
    pub row: Option<String>,
    /// The page's names of the last words that were taken: said twice, they are taken once.
    pub taken: VecDeque<String>,
}

impl Chat {
    /// Whether an answer is under way.
    pub fn runs(&self) -> bool {
        self.running.is_some()
    }

    /// The question that was not sent.
    pub fn not_sent(&self) -> bool {
        self.running.is_none() && self.queue.items.first().is_some_and(|w| w.begun)
    }
}

impl State {
    pub(super) fn chat(&mut self, id: &str) -> &mut Chat {
        self.chats.entry(id.to_string()).or_default()
    }
}

/// The chat a row of the one list goes to through Arena.
pub(super) fn chat_of(core: &Core, row: &str) -> Option<String> {
    match core.list.goes(row) {
        Some(Goes::Arena { chat }) => Some(chat),
        _ => row.strip_prefix("c:").filter(|id| is_an_id(id)).map(str::to_string),
    }
}

/// Arena's ids are signs of a UUID. What goes into the path of a request is looked at: the page names the row.
fn is_an_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

// ---- what a kill left ----

/// What was kept, read once, before anything else of a chat. A queue goes on by hand alone.
pub(super) async fn load(core: &Arc<Core>) {
    core.arena.loaded.get_or_init(|| read_kept(core, None)).await;
}

/// `only`: the rows whose chats were not known when it was read first.
async fn read_kept(core: &Arc<Core>, only: Option<Vec<String>>) {
    let mark = super::signin::mark(core).await;
    let takes = |row: &str| only.as_ref().is_none_or(|o| o.iter().any(|r| r == row));
    let answers = core.keep.answers().await.unwrap_or_default();
    let is_known =
        |reference: &str| answers.iter().any(|a| !a.row.starts_with(answer::NEW) && a.reference == reference);
    let mut waiting = Vec::new();
    for row in core.keep.queues().await.unwrap_or_default().into_iter().filter(|r| takes(r)) {
        let Ok(mut queue) = core.keep.queue(&row).await else { continue };
        // Killed between the answer's line and the queue's: it is the same message.
        queue.items.retain(|w| !is_known(&answer::reference(&mark, &w.key)));
        waiting.extend(queue.items.iter().map(|w| answer::reference(&mark, &w.key)));
        queue.held = (!queue.items.is_empty()).then(|| "left".to_string());
        let mut state = core.arena.state();
        let Some(id) = chat_of(core, &row) else {
            state.unplaced.push(row);
            continue;
        };
        let chat = state.chat(&id);
        chat.why_not = Some(words::NOT_SENT);
        chat.queue = queue;
        chat.row = Some(row);
    }
    for a in answers {
        if a.row.starts_with(answer::NEW) {
            // Killed before its chat was known to be made: the words go back into the box of New.
            let there = waiting.contains(&a.reference);
            if !there && core.keep.draft(NEW_ROW).await.ok().flatten().is_none() {
                let _ = core.keep.set_draft(NEW_ROW, &a.question).await;
            }
            let _ = core.keep.drop_answer(&a.reference).await;
            continue;
        }
        if !takes(&a.row) {
            continue;
        }
        let mut state = core.arena.state();
        let Some(id) = chat_of(core, &a.row) else {
            state.unplaced.push(a.row);
            continue;
        };
        let chat = state.chat(&id);
        match a.stage {
            Stage::Asked | Stage::Answering => {
                let why = if a.text.is_empty() { words::NOT_ANSWERED } else { words::CUT };
                chat.cut = Some((a, why));
            }
            Stage::Answered | Stage::Beside => chat.beside.push(a),
        }
    }
    let holds = core.keep.fact(HOLDS).await.ok().flatten();
    if let Some(holds) = holds.filter(|_| only.is_none()).and_then(|h| serde_json::from_str(&h).ok()) {
        core.arena.state().holds = holds;
    }
}

const NEW_ROW: &str = "new";
const HOLDS: &str = "arena.holds";

/// Signed out: nothing of the account's chats stays here, and what still runs is stopped.
pub(super) async fn forget(core: &Arc<Core>) {
    let _one = core.arena.writes.lock().await;
    let chats = {
        let mut state = core.arena.state();
        state.followed = None;
        state.holds.clear();
        state.news.clear();
        state.unplaced.clear();
        std::mem::take(&mut state.chats)
    };
    chats.values().filter_map(|c| c.running.as_ref()).for_each(Running::end);
    for a in core.keep.answers().await.unwrap_or_default() {
        let _ = core.keep.drop_answer(&a.reference).await;
    }
    for row in core.keep.queues().await.unwrap_or_default() {
        let _ = core.keep.set_queue(&row, Queue::default()).await;
    }
    // The list, the threads and what was written for them, off the disk and off the screen.
    crate::list::forget(core, Some("arena")).await;
    let _ = core.keep.set_fact(HOLDS, "{}").await;
    let _ = core.keep.set_fact(MODEL, "").await;
}

// ---- who holds a chat ----

/// The turn is this phone's until then; written down, so that after a kill the phone knows its own hold from another's.
pub(super) async fn hold(core: &Arc<Core>, chat: &str, held: bool) {
    let _one = core.arena.writes.lock().await;
    let text = {
        let mut state = core.arena.state();
        let now = core.clock.now();
        state.holds.retain(|_, until| *until > now);
        if held {
            state.holds.insert(chat.to_string(), now + 90_000);
        } else {
            state.holds.remove(chat);
        }
        serde_json::to_string(&state.holds).unwrap_or_default()
    };
    let _ = core.keep.set_fact(HOLDS, &text).await;
}

/// Whether what holds this chat, as Arena says, is this phone's own turn.
pub(super) fn is_ours(state: &State, chat: &str, now: i64) -> bool {
    state.holds.get(chat).is_some_and(|until| *until > now)
}

/// The chats this phone holds, noted before Arena is asked who holds what: its answer may be older than a letting go
/// that came meanwhile, and would then tell of a computer that is none.
pub(super) fn ours(core: &Core) -> Vec<String> {
    let now = core.clock.now();
    core.arena.state().holds.iter().filter(|(_, until)| **until > now).map(|(chat, _)| chat.clone()).collect()
}

// ---- the list ----

fn when(at: Option<&str>) -> i64 {
    at.and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map_or(0, |t| t.timestamp_millis())
}

/// The list asked for anew; what comes goes to `list::arena`.
pub async fn look(core: &Arc<Core>) -> Result<(), ChatError> {
    load(core).await;
    let c = clients(core).await?;
    let before = ours(core);
    let asked = c.arena.chats_upto(LIST).await;
    core.arena.reached(core, asked.as_ref().map(drop));
    let found = match asked {
        Ok(found) => found,
        Err(e) => {
            if matches!(e, ArenaError::Net(_)) {
                list::arena_gone(core).await;
            }
            return Err(e.into());
        }
    };
    note_holders(core, &found.chats, &before);
    let chats = {
        let state = core.arena.state();
        let of = |c: ChatItem| {
            let known = state.chats.get(&c.id);
            // Arena's list does not say which message is the last: known of a chat that was read and is as it was.
            let read =
                known.and_then(|k| k.read.try_lock().ok()).filter(|r| r.stamp.is_some() && r.count == c.messages);
            let answer = read.as_ref().and_then(|r| r.messages.iter().rev().find(|m| m.role == "assistant"));
            list::Chat {
                held: known.and_then(|c| c.held.clone()),
                updated: when(c.updated_at.as_deref()),
                last: read.as_ref().and_then(|r| r.leaf()),
                first: answer.map(|m| start_of(m.text().trim(), 200).to_string()).filter(|t| !t.is_empty()),
                title: c.title,
                id: c.id,
            }
        };
        found.chats.into_iter().map(of).collect()
    };
    list::arena(core, true, chats, Vec::new()).await;
    // A session's row says only now which chat it goes to.
    let unplaced = std::mem::take(&mut core.arena.state().unplaced);
    if !unplaced.is_empty() {
        read_kept(core, Some(unplaced)).await;
    }
    Ok(())
}

/// Who holds which chat by the list; the page is told of the chats that have changed hands. `before`: this phone's own
/// holds as the list was asked for ([`ours`]).
pub(super) fn note_holders(core: &Arc<Core>, chats: &[ChatItem], before: &[String]) {
    let now = core.clock.now();
    let mut changed = Vec::new();
    {
        let mut state = core.arena.state();
        for c in chats {
            let is_ours = is_ours(&state, &c.id, now);
            if c.code_arena && !is_ours && before.contains(&c.id) {
                // The hold the list tells of may be this phone's, let go since: the next list says.
                continue;
            }
            let by = (c.code_arena && !is_ours).then(|| words::A_COMPUTER.to_string());
            if by.is_none() && !state.chats.contains_key(&c.id) {
                continue;
            }
            let chat = state.chat(&c.id);
            if chat.held != by && !chat.runs() {
                chat.held = by;
                changed.push(c.id.clone());
            }
        }
    }
    changed.iter().for_each(|c| answer::say_state(core, c));
}

// ---- one chat ----

/// What was read of a chat: its last messages, from [`Read::first`] on.
#[derive(Debug, Default)]
pub(super) struct Read {
    pub title: String,
    pub model: Option<String>,
    /// As long as nothing was read to its end: none, so that no "unchanged" hides what was not read.
    stamp: Option<String>,
    count: i64,
    /// Where the reading began: the message the summary covers. None: at the chat's beginning.
    base: Option<String>,
    pub summary: Option<SyncSummary>,
    pub messages: Vec<SyncMessage>,
    /// Messages Arena gave that could not be read.
    skipped: usize,
}

impl Read {
    /// The number of the first message held, counted from the chat's beginning.
    fn first(&self) -> i64 {
        (self.count - self.messages.len() as i64 - self.skipped as i64).max(0)
    }

    /// The last message both have.
    pub fn leaf(&self) -> Option<String> {
        self.messages.iter().rev().find_map(|m| m.id.clone()).or_else(|| self.base.clone())
    }

    fn facts(&mut self, r: &SyncRead) {
        self.title.clone_from(&r.title);
        self.model.clone_from(&r.model);
        self.count = r.count;
        self.summary.clone_from(&r.summary);
    }

    /// Reads on from what is held; whether anything came. Asked first for no message at all, a long chat says where its
    /// summary ends, and only what follows is read.
    pub async fn on(&mut self, arena: &ca_arena::ArenaClient, chat: &str) -> Result<bool, ChatError> {
        if self.stamp.is_none() {
            *self = Read::default();
            let r = arena.read_chat(chat, None, None, 0).await?.ok_or(ChatError::OnTheWeb)?;
            self.facts(&r);
            self.base = r.summary.as_ref().map(|s| s.up_to.clone());
            if r.count == 0 {
                self.stamp = Some(r.stamp);
                return Ok(true);
            }
        }
        let mut moved = false;
        // A chat that goes back and forth while it is read is not followed for ever.
        for _ in 0..1000 {
            let since = self.leaf();
            let asked = arena.read_chat(chat, since.as_deref(), self.stamp.as_deref(), READ).await?;
            let r = asked.ok_or(ChatError::OnTheWeb)?;
            if r.unchanged {
                return Ok(moved);
            }
            if r.fork {
                // Another branch is on the screen now: what is not on it goes.
                moved = true;
                let shared = r.base.as_ref().and_then(|b| self.messages.iter().position(|m| m.id.as_ref() == Some(b)));
                match shared {
                    Some(at) => self.messages.truncate(at + 1),
                    None => {
                        (self.messages, self.base, self.skipped) = (Vec::new(), r.base.clone(), 0);
                    }
                }
            }
            self.facts(&r);
            let came = !r.messages.is_empty();
            moved |= came || r.skipped > 0;
            self.skipped += r.skipped;
            self.messages.extend(r.messages);
            // The rest is asked for after the last one that could be read: with none, there is nowhere to go on from,
            // and the thread says that some could not be read.
            if !r.more || !came {
                self.stamp = (!r.more).then_some(r.stamp);
                return Ok(moved);
            }
            self.stamp = None;
        }
        Ok(moved)
    }

    /// Reads what comes before the first message held, from the chat's beginning.
    async fn beginning(&mut self, arena: &ca_arena::ArenaClient, chat: &str) -> Result<(), ChatError> {
        let Some(first) = self.messages.iter().find_map(|m| m.id.clone()).or(self.base.clone()) else { return Ok(()) };
        let mut before: Vec<SyncMessage> = Vec::new();
        loop {
            let since = before.iter().rev().find_map(|m| m.id.clone());
            let r = arena.read_chat(chat, since.as_deref(), None, READ).await?.ok_or(ChatError::OnTheWeb)?;
            let came = !r.messages.is_empty();
            for m in r.messages {
                if m.id.as_ref() == Some(&first) {
                    // The base is the last of those before; the first message held is held already.
                    if self.base.as_ref() == Some(&first)
                        && !self.messages.iter().any(|h| h.id.as_ref() == Some(&first))
                    {
                        before.push(m);
                    }
                    before.append(&mut self.messages);
                    self.messages = before;
                    self.base = None;
                    return Ok(());
                }
                before.push(m);
            }
            if !r.more || !came {
                return Ok(());
            }
        }
    }

    /// Messages of this phone's that Arena took.
    pub fn added(&mut self, given: Vec<SyncMessage>, took: &ca_arena::chats::Appended) {
        for (mut m, id) in given.into_iter().zip(&took.ids) {
            if !self.messages.iter().any(|h| h.id.as_ref() == Some(id)) {
                m.id = Some(id.clone());
                self.messages.push(m);
            }
        }
        (self.count, self.stamp) = (took.count, Some(took.stamp.clone()));
    }

    /// Where the message this phone sent under `reference` is.
    pub fn place_of(&self, reference: &str) -> Option<usize> {
        self.messages.iter().rposition(|m| m.reference.as_deref() == Some(reference))
    }
}

/// What was read of a chat, for one at a time. The chats looked at longest ago are let go.
pub(super) fn read_of(core: &Core, chat: &str) -> Arc<tokio::sync::Mutex<Read>> {
    let mut state = core.arena.state();
    let c = state.chat(chat);
    c.used = Some(Instant::now());
    let read = c.read.clone();
    let mut used: Vec<(Instant, String)> =
        state.chats.iter().filter(|(_, c)| !c.runs()).filter_map(|(id, c)| Some((c.used?, id.clone()))).collect();
    used.sort();
    for (_, id) in used.iter().rev().skip(HELD) {
        let c = state.chat(id);
        (c.used, c.read) = (None, Arc::default());
    }
    read
}

/// A page of a chat, as `thread` tells it: the last turns, or those before `before`.
pub async fn thread(core: &Arc<Core>, chat: &str, before: Option<&str>) -> Result<Page, ChatError> {
    load(core).await;
    let c = clients(core).await?;
    let read = read_of(core, chat);
    let mut r = read.lock().await;
    let went = page(&mut r, &c, chat, before).await;
    core.arena.reached(core, went.as_ref().map(drop).map_err(arena_of));
    let mut page = went?;
    if before.is_none() {
        page.messages.extend(answer::here(&core.arena.state(), chat));
    }
    Ok(page)
}

/// The error of Arena's in it, for whether Arena answers; any other says that it was not asked.
fn arena_of(e: &ChatError) -> &ArenaError {
    static NOT_ASKED: ArenaError = ArenaError::Refused(String::new());
    match e {
        ChatError::Arena(e) => e,
        _ => &NOT_ASKED,
    }
}

async fn page(r: &mut Read, c: &super::Clients, chat: &str, before: Option<&str>) -> Result<Page, ChatError> {
    r.on(&c.arena, chat).await?;
    let before: Option<i64> = before.and_then(|b| b.parse().ok());
    if before.is_some_and(|b| b <= r.first()) && r.first() > 0 {
        r.beginning(&c.arena, chat).await?;
    }
    Ok(page_of(r, before))
}

/// The last turns before message number `before`: at most ten, and as many as fit a page.
fn page_of(r: &Read, before: Option<i64>) -> Page {
    let first = r.first();
    let end = before.map_or(r.messages.len(), |b| usize::try_from(b - first).unwrap_or(0).min(r.messages.len()));
    let told = shapes(&r.messages[..end], first);
    let size = |m: &(usize, Value)| m.1.to_string().len();
    // Turns begin with the person's words; what is before the first of them is one too.
    let mut starts: Vec<usize> = (0..told.len()).filter(|&i| i == 0 || told[i].1["role"] == "user").collect();
    let (mut from, mut room, mut turns) = (told.len(), limits::PAGE - 64 * 1024, 0);
    while let Some(at) = starts.pop() {
        let takes: usize = told[at..from].iter().map(size).sum();
        if turns == limits::PAGE_TURNS || turns > 0 && takes > room {
            break;
        }
        (from, room, turns) = (at, room.saturating_sub(takes), turns + 1);
    }
    let number = told.get(from).map_or(first, |(i, _)| first + *i as i64);
    let mut messages: Vec<Value> = told.into_iter().skip(from).map(|(_, m)| m).collect();
    if turns == 1 {
        // One turn alone goes whole, its longest texts cut.
        let whole = |m: &[Value]| m.iter().map(|m| m.to_string().len()).sum::<usize>();
        for most in [256, 64, 16, 4, 1].map(|kb| kb * 1024) {
            if whole(&messages) <= limits::PAGE - 64 * 1024 {
                break;
            }
            messages.iter_mut().for_each(|m| shorten(m, most));
        }
    }
    if r.skipped > 0 && before.is_none() {
        messages.push(json!({"role": "mark", "text": "Something in this chat could not be read here."}));
    }
    Page {
        title: Some(r.title.clone()).filter(|t| !t.is_empty()),
        folder: None,
        mode: None,
        messages,
        before: (number > 0).then(|| number.to_string()),
    }
}

/// `text`, at most `most` bytes of it.
pub(super) fn start_of(text: &str, most: usize) -> &str {
    let mut end = most.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn shorten(m: &mut Value, most: usize) {
    let cut = |v: &mut Value| {
        if let Some(t) = v.as_str().filter(|t| t.len() > most) {
            *v = json!(format!("{}…", start_of(t, most)));
        }
    };
    cut(&mut m["text"]);
    for c in m["tool_calls"].as_array_mut().into_iter().flatten() {
        cut(&mut c["text"]);
        if c["arguments"].to_string().len() > most {
            c["arguments"] = Value::Null;
        }
    }
}

/// The messages in the page's shape, each with its place among those given. A call has the start of its result in it,
/// as the computer tells one. The turn is named after the number of the message that began it: it stays the same while
/// older pages come.
fn shapes(messages: &[SyncMessage], first: i64) -> Vec<(usize, Value)> {
    let mut out: Vec<(usize, Value)> = Vec::new();
    let mut turn = first;
    let mut told = std::collections::HashSet::new();
    for (i, m) in messages.iter().enumerate() {
        if unread_role(&m.role) || told.contains(&i) {
            continue;
        }
        if m.role == "user" {
            turn = first + i as i64;
        }
        let mut v = json!({"role": m.role, "turn": turn, "text": m.text(), "arena": m.id});
        match m.role.as_str() {
            "user" if m.kind.as_deref() == Some("note") => v["note"] = json!(true),
            "assistant" => {
                let mut calls = Vec::new();
                for call in m.tool_calls.as_ref().map(|c| calls_of(c, m.id.as_deref())).unwrap_or_default() {
                    let arguments = serde_json::from_str(&call.arguments).unwrap_or_else(|_| json!(call.arguments));
                    let mut c = json!({"id": call.id, "name": call.name, "arguments": arguments});
                    // Its result is among the messages right after it.
                    let results = messages.iter().enumerate().skip(i + 1).take_while(|(_, r)| r.role == "tool");
                    if let Some((at, r)) = results.into_iter().find(|(_, r)| r.tool_call_id.as_ref() == Some(&call.id))
                    {
                        told.insert(at);
                        let text = r.text();
                        c["text"] = json!(start_of(&text, RESULT));
                        c["cut"] = json!(text.len() > RESULT);
                        c["status"] = json!("done");
                    }
                    calls.push(c);
                }
                if !calls.is_empty() {
                    v["tool_calls"] = json!(calls);
                }
                if m.prompt_tokens.is_some() || m.completion_tokens.is_some() {
                    v["usage"] = json!({"input": m.prompt_tokens, "output": m.completion_tokens, "ms": m.ms});
                }
                let last = messages.get(i + 1).is_none_or(|n| n.role == "user");
                if last {
                    v["ended"] = json!(match m.status.as_deref() {
                        None => "done",
                        Some("stopped") => "stopped",
                        Some(_) => "failed",
                    });
                }
            }
            "tool" => {
                let text = m.text();
                v["text"] = json!(start_of(&text, RESULT));
            }
            "user" => {}
            _ => v["role"] = json!("mark"),
        }
        out.push((i, v));
    }
    out
}

/// What the page asks about a chat it is to show: whether words can be sent, then how the chat is.
pub(super) async fn follow(core: &Arc<Core>, chat: &str, m: &Value) {
    core.arena.state().followed = Some(chat.to_string());
    let (own, chat, n) = (core.clone(), chat.to_string(), m["n"].clone());
    core.run(async move {
        let went = read_on(&own, &chat).await;
        let row = own.list.row_of(&chat);
        let said = match &went {
            Ok(_) => {
                let state = own.arena.state();
                let by = state.chats.get(&chat).and_then(|c| c.held.as_deref());
                json!({"write": by.is_none(), "why": by.map(words::held)})
            }
            Err(e) => json!({"write": false, "error": words::chat(e)}),
        };
        let mut told = json!({"type": "phone_follow", "n": n, "row": row});
        for k in ["write", "why", "error"] {
            told[k] = said[k].clone();
        }
        own.calls.page(&told);
        // What was read before is shown though Arena does not answer now.
        if went.is_ok() || read_of(&own, &chat).lock().await.stamp.is_some() {
            say(&own, &chat).await;
        }
    });
}

async fn read_on(core: &Arc<Core>, chat: &str) -> Result<bool, ChatError> {
    let c = clients(core).await?;
    let read = read_of(core, chat);
    let mut r = read.lock().await;
    let went = r.on(&c.arena, chat).await;
    core.arena.reached(core, went.as_ref().map(drop).map_err(arena_of));
    went
}

/// The chat on the screen changed in Arena: what is new is read and told.
pub(super) async fn moved(core: &Arc<Core>, chat: &str) {
    let runs = core.arena.state().chats.get(chat).is_some_and(Chat::runs);
    // While an answer comes, the page has all of it from its own stream.
    if !runs && read_on(core, chat).await.unwrap_or(false) {
        say(core, chat).await;
    }
}

/// `state`: the chat as it is, asked for once more.
pub(super) async fn state(core: &Arc<Core>, chat: &str) {
    let _ = read_on(core, chat).await;
    say(core, chat).await;
}

/// Tells the page the chat with its last turns, what waits in it, and how it stands.
async fn say(core: &Arc<Core>, chat: &str) {
    let read = read_of(core, chat);
    let r = read.lock().await;
    let page = page_of(&r, None);
    // The last turns of a chat that is only followed are kept, as those of one asked for as a thread are.
    crate::thread::told_through_arena(core, chat, &page).await;
    let row = core.list.row_of(chat);
    {
        // What came of an answer is put to it, and told, while no more of it can be told.
        let mut state = core.arena.state();
        let mut messages = page.messages;
        messages.extend(answer::here(&state, chat));
        let c = state.chat(chat);
        let at = c.running.as_ref().and_then(|run| run.at);
        if let Some(run) = c.running.as_ref().filter(|run| !run.text.is_empty()) {
            messages.push(json!({"role": "assistant", "text": run.text}));
        }
        let before = page.before.and_then(|b| b.parse::<i64>().ok());
        let mut m = json!({
            "type": "state", "row": row, "title": page.title, "model": c.model.as_ref().or(r.model.as_ref()),
            // An Arena chat has no mode: no tool runs in it from here.
            "mode": "chat", "running": at.is_some(), "turn_started_at": at, "now": core.clock.now(),
            "messages": messages, "earlier": before, "first_turn": before, "while_working": "queue",
        });
        let queue = answer::queue_of(c);
        m["queued"] = queue["items"].clone();
        m["queue"] = json!({"held": queue["held"], "says": queue["says"]});
        core.calls.page(&m);
    }
    drop(r);
    answer::say_state(core, chat);
}

// ---- models ----

const MODEL: &str = "arena.model";

/// The models Arena offers this person for a chat, the one a new chat begins with first.
pub(super) async fn models(core: &Arc<Core>, m: &Value) {
    let found = async {
        let c = clients(core).await?;
        let config = c.arena.config().await;
        core.arena.reached(core, config.as_ref().map(drop));
        Ok::<_, ChatError>(config?)
    };
    let mut told = json!({"type": "arena_models", "n": m["n"], "models": []});
    match found.await {
        Ok(config) => {
            let first = first_model(core, &config).await;
            let mut names: Vec<&str> =
                config["models"].as_array().into_iter().flatten().filter_map(|m| m["name"].as_str()).collect();
            names.sort_by_key(|n| Some(*n) != first.as_deref());
            told["models"] = names.iter().map(|n| json!({"id": n})).collect();
        }
        Err(e) => told["error"] = json!(words::chat(&e)),
    }
    core.calls.page(&told);
}

/// The model chosen last, when Arena still offers it; else Arena's own first.
async fn first_model(core: &Arc<Core>, config: &Value) -> Option<String> {
    let offered = |name: &str| config["models"].as_array().into_iter().flatten().any(|m| m["name"] == name);
    let last = core.keep.fact(MODEL).await.ok().flatten().filter(|m| offered(m));
    last.or_else(|| config["model"].as_str().map(str::to_string))
}

/// The model a chat goes on with that has none yet.
pub(super) async fn usual_model(core: &Arc<Core>, c: &super::Clients) -> Result<String, ArenaError> {
    let config = c.arena.config().await?;
    first_model(core, &config).await.ok_or(ArenaError::Parse { path: String::new(), message: String::new() })
}

pub(super) async fn choose(core: &Arc<Core>, chat: &str, m: &Value) {
    let model = m["model"].as_str().unwrap_or("").to_string();
    let _ = core.keep.set_fact(MODEL, &model).await;
    core.arena.state().chat(chat).model = Some(model);
    answer::say_state(core, chat);
}

/// Why an append did not add.
pub(super) enum Not {
    /// It is there, and the chat went on after it.
    There,
    Behind,
    OnTheWeb,
}

pub(super) fn not_added(a: Append) -> Result<ca_arena::chats::Appended, Not> {
    match a {
        Append::Done(done) => Ok(done),
        Append::Answering => Err(Not::OnTheWeb),
        Append::Behind(r) => match r.ids {
            Some(ids) if !ids.is_empty() => Err(Not::There),
            _ => Err(Not::Behind),
        },
    }
}
