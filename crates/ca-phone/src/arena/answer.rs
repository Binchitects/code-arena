//! An answer through Arena: the question written down and added, the turn held, the gateway's answer streamed, kept each
//! second and added, taken up after a cut; and the chat's queue.
//!
//! What is on the disk before each step, so that a kill between any two loses no words and sends none twice:
//!
//! | on the disk | what may be so in Arena | after a kill |
//! |---|---|---|
//! | the message in the queue | nothing | the queue is held |
//! | the same, `begun` | the question is on its way or there | Arena is asked by its `ref`: "not sent", or as below |
//! | an answer, `answering`, with what came | the question is there | the part, with "Ask again" and "Keep this part" |
//! | an answer, `answered` | the answer may be there | added again under the same `ref`, if the chat did not move |
//! | an answer, `beside` | the question is there and somebody wrote after it | it stays here |
//!
//! Nothing of the person's is sent by itself but the next message of a queue that is not held, after a whole answer.

use std::sync::Arc;
use std::time::{Duration, Instant};

use ca_arena::ArenaError;
use ca_arena::chats::{NewChat, SyncMessage, calls_of};
use ca_llm::{Completion, Finish, LlmError, Message, Request, Role, Sink, Usage};
use serde_json::{Value, json};
use tokio::sync::Notify;

use super::chats::{self, Chat, ChatError, Not, Read, hold, is_ours, load, not_added, read_of, start_of};
use super::{Clients, Seen, State, clients, signin};
use crate::Core;
use crate::keep::{Answer, Queue, Stage, Waiting};
use crate::list;
use crate::wire::limits;
use crate::words;
use crate::words::arena as says;

/// The row of an answer whose chat is not made yet.
pub(super) const NEW: &str = "n:";
/// How often what is lost on the way is tried by itself: only what adds an answer that is whole.
const TRIES: u32 = 3;
/// How much of a call's arguments and of its result goes to the model.
const CALL: usize = 200;
const RESULT: usize = 600;

/// The turn that is under way in a chat.
pub(super) struct Running {
    /// When it began, which is its name for a stop. None: the question is still on its way.
    pub at: Option<i64>,
    stop: Arc<Notify>,
    /// What came of the answer.
    pub text: String,
}

impl Running {
    pub fn end(&self) {
        self.stop.notify_one();
    }
}

/// What this phone's message is known by in Arena. The page's key alone could be another phone's too.
pub(super) fn reference(mark: &str, key: &str) -> String {
    format!("phone-{mark}:{key}")
}

/// The answer's: another one, as question and answer are looked for in one list.
fn of_answer(reference: &str) -> String {
    format!("{reference}:a")
}

// ---- what the page says ----

pub(super) async fn page(core: &Arc<Core>, chat: &str, m: &Value) {
    match m["type"].as_str().unwrap_or("") {
        "phone_send" => send(core, chat, m).await,
        "phone_stop" => {
            let state = core.arena.state();
            let run = state.chats.get(chat).and_then(|c| c.running.as_ref());
            if let Some(run) = run.filter(|r| r.at.is_some() && r.at == m["turn"].as_i64()) {
                run.end();
            }
        }
        "arena_again" => again(core, chat, m),
        "arena_keep" => keep_part(core, chat, m),
        name => queue(core, chat, name, m).await,
    }
}

fn refuse(core: &Core, chat: &str, m: &Value, reason: &str) {
    let row = core.list.row_of(chat);
    core.calls.page(&json!({"type": "refused", "row": row, "of": m["type"], "key": m["key"], "reason": reason}));
}

/// Words for a chat: written down, said to be taken, then sent, or put behind what waits.
async fn send(core: &Arc<Core>, chat: &str, m: &Value) {
    let (text, key) = (m["text"].as_str().unwrap_or(""), m["key"].as_str().unwrap_or(""));
    if text.trim().is_empty() {
        return refuse(core, chat, m, says::EMPTY);
    }
    let row = core.list.row_of(chat);
    let (id, waits) = {
        let mut state = core.arena.state();
        let c = state.chat(chat);
        if c.taken.iter().any(|k| k == key) || c.queue.items.iter().any(|w| w.key == key) {
            drop(state);
            // Said twice, it is taken once.
            return core.calls.page(&json!({"type": "took", "row": row, "key": key}));
        }
        let refused = if let Some(by) = &c.held {
            Some(says::held(by))
        } else if c.cut.as_ref().is_some_and(|(a, _)| !a.text.is_empty()) && !c.runs() {
            // The person says first what becomes of the part that came.
            Some(says::CUT.to_string())
        } else if !c.runs() && c.beside.iter().any(|a| a.stage == Stage::Answered) {
            // A question now would come between a question and its answer.
            Some(says::NOT_ADDED.to_string())
        } else {
            (c.queue.items.len() >= limits::ROWS).then(|| says::TOO_MANY_WAIT.to_string())
        };
        if let Some(reason) = refused {
            drop(state);
            return refuse(core, chat, m, &reason);
        }
        let id = c.queue.items.iter().map(|w| w.id + 1).max().unwrap_or(0).max(core.clock.now());
        let waiting = Waiting { id, key: key.into(), text: text.into(), begun: false };
        // Behind what runs, and behind a question that was not sent; before what is held, as the person sends it now.
        let waits = c.runs() || c.not_sent();
        if waits {
            c.queue.items.push(waiting);
        } else {
            c.queue.items.insert(0, waiting);
        }
        (id, waits)
    };
    if !write_queue(core, chat).await {
        core.arena.state().chat(chat).queue.items.retain(|w| w.id != id);
        return refuse(core, chat, m, words::NOT_KEPT);
    }
    {
        let mut state = core.arena.state();
        let taken = &mut state.chat(chat).taken;
        taken.push_back(key.to_string());
        if taken.len() > 200 {
            taken.pop_front();
        }
    }
    core.calls.page(&json!({"type": "took", "row": row, "key": key}));
    if waits {
        let m = json!({"type": "queued", "row": row, "id": id, "text": text, "later": true, "after": true, "key": key});
        core.calls.page(&m);
        say_queue(core, chat, None);
    } else {
        begin(core, chat, What::Message(id));
    }
}

/// A new chat, begun with these words. It is made under the words' own `ref`: asked for twice, it is there once.
pub(super) async fn begin_chat(core: &Arc<Core>, m: &Value) {
    let (text, key) = (m["text"].as_str().unwrap_or("").to_string(), m["key"].as_str().unwrap_or("").to_string());
    let told = |core: &Core, what: &str, v: &str| {
        let mut said = json!({"type": "arena_new", "n": m["n"], "key": m["key"]});
        said[what] = json!(v);
        core.calls.page(&said);
    };
    if text.trim().is_empty() {
        return told(core, "error", says::EMPTY);
    }
    let before = core.arena.state().news.get(&key).cloned();
    match before {
        Some(Some(row)) => return told(core, "row", &row),
        // It is being made, and is told once it is.
        Some(None) => return,
        None => drop(core.arena.state().news.insert(key.clone(), None)),
    }
    let reference = reference(&signin::mark(core).await, &key);
    let model = m["model"].as_str().map(str::to_string);
    let kept = core.keep.set_answer(Answer {
        reference: reference.clone(),
        row: format!("{NEW}{key}"),
        stage: Stage::Asked,
        model: model.clone().unwrap_or_default(),
        question: text.clone(),
        text: String::new(),
        began: core.clock.now(),
    });
    if kept.await.is_err() {
        core.arena.state().news.remove(&key);
        return told(core, "error", words::NOT_KEPT);
    }
    let (own, m) = (core.clone(), m.clone());
    core.run(async move {
        let made = make(&own, &reference, model).await;
        let mut told = json!({"type": "arena_new", "n": m["n"], "key": key});
        let name = key.clone();
        match made {
            Err(e) => {
                // The words are still in the page's box.
                let _ = own.keep.drop_answer(&reference).await;
                own.arena.state().news.remove(&key);
                told["error"] = json!(says::chat(&e));
                own.calls.page(&told);
            }
            Ok((id, model)) => {
                let number = own.clock.now();
                {
                    let mut state = own.arena.state();
                    let c = state.chat(&id);
                    c.model = Some(model);
                    c.taken.push_back(key.clone());
                    c.queue.items.push(Waiting { id: number, key, text: text.clone(), begun: false });
                }
                let _ = write_queue(&own, &id).await;
                let _ = own.keep.drop_answer(&reference).await;
                let title: String = text.lines().next().unwrap_or("").chars().take(80).collect();
                let row = list::Chat { id: id.clone(), title, updated: number, last: None, first: None, held: None };
                list::arena(&own, false, vec![row], Vec::new()).await;
                let row = own.list.row_of(&id);
                told["row"] = json!(row);
                own.calls.page(&told);
                own.arena.state().news.insert(name, Some(row));
                begin(&own, &id, What::Message(number));
            }
        }
    });
}

async fn make(core: &Arc<Core>, reference: &str, model: Option<String>) -> Result<(String, String), ChatError> {
    let c = clients(core).await?;
    let made = async {
        let model = match model {
            Some(m) => m,
            None => chats::usual_model(core, &c).await?,
        };
        let new = NewChat {
            reference: reference.to_string(),
            place: "Phone".into(),
            model: Some(model.clone()),
            title: None,
            project: None,
        };
        Ok::<_, ArenaError>((c.arena.make_chat(&new).await?.id, model))
    };
    let made = made.await;
    core.arena.reached(core, made.as_ref().map(drop));
    Ok(made?)
}

/// By the person's hand: a question that was not sent is sent, one without a whole answer is asked for it once more, and
/// an answer that Arena has not is added.
fn again(core: &Arc<Core>, chat: &str, m: &Value) {
    let what = {
        let state = core.arena.state();
        let c = state.chats.get(chat);
        if let Some(by) = c.and_then(|c| c.held.as_ref()) {
            let text = says::held(by);
            drop(state);
            return core.note(m, &text);
        }
        match c {
            Some(c) if c.runs() => return,
            Some(c) if c.cut.is_some() => Some(What::Again),
            Some(c) if c.not_sent() => Some(What::Message(c.queue.items[0].id)),
            Some(c) if c.beside.iter().any(|a| a.stage == Stage::Answered) => None,
            _ => {
                drop(state);
                return core.note(m, says::NOTHING_TO_ASK);
            }
        }
    };
    match what {
        Some(what) => begin(core, chat, what),
        None => {
            let own = core.clone();
            core.run(async move { settle(&own).await });
        }
    }
}

fn keep_part(core: &Arc<Core>, chat: &str, m: &Value) {
    let there = {
        let state = core.arena.state();
        state.chats.get(chat).is_some_and(|c| !c.runs() && c.cut.as_ref().is_some_and(|(a, _)| !a.text.is_empty()))
    };
    if there {
        begin(core, chat, What::Keep);
    } else {
        core.note(m, says::NOTHING_TO_KEEP);
    }
}

// ---- the queue ----

/// Writes a chat's queue down as it is now; whether it could.
async fn write_queue(core: &Arc<Core>, chat: &str) -> bool {
    let _one = core.arena.writes.lock().await;
    let row = core.list.row_of(chat);
    let (queue, was) = {
        let mut state = core.arena.state();
        let c = state.chat(chat);
        (c.queue.clone(), c.row.replace(row.clone()))
    };
    // The row has another name since: under the old one nothing may be left, or it would be sent once more.
    if let Some(was) = was.filter(|w| *w != row)
        && core.keep.set_queue(&was, Queue::default()).await.is_err()
    {
        return false;
    }
    core.keep.set_queue(&row, queue).await.is_ok()
}

/// What waits, in the page's shape.
pub(super) fn queue_of(c: &Chat) -> Value {
    let under_way = c.runs();
    let items: Vec<Value> = c
        .queue
        .items
        .iter()
        // The question that is on its way does not wait.
        .filter(|w| !(w.begun && under_way))
        .map(|w| json!({"id": w.id, "text": w.text, "later": true, "after": true, "again": w.begun}))
        .collect();
    let held = c.queue.held.as_ref().filter(|_| !items.is_empty());
    json!({"items": items, "held": held, "says": held.map(|h| says::queue(h))})
}

fn say_queue(core: &Core, chat: &str, about: Option<&Value>) {
    let row = core.list.row_of(chat);
    let mut state = core.arena.state();
    let mut m = queue_of(state.chat(chat));
    (m["type"], m["row"]) = (json!("queue"), json!(row));
    if let Some(about) = about {
        (m["n"], m["id"]) = (about["n"].clone(), about["id"].clone());
    }
    core.calls.page(&m);
}

async fn queue(core: &Arc<Core>, chat: &str, name: &str, m: &Value) {
    let id = m["id"].as_i64();
    let mut next = None;
    let done = {
        let mut state = core.arena.state();
        let c = state.chat(chat);
        let runs = c.runs();
        // The question under way is not in the queue for the page.
        let at = c.queue.items.iter().position(|w| Some(w.id) == id && !(w.begun && runs));
        let q = &mut c.queue;
        let mut empty = false;
        let done = match (name, at) {
            ("queue_edit", Some(at)) => {
                let text = m["text"].as_str().unwrap_or("");
                empty = text.trim().is_empty();
                // Arena may have the words of one that had begun: under the same name they are not changed there.
                let free = !empty && !q.items[at].begun;
                if free {
                    q.items[at].text = text.to_string();
                }
                free
            }
            ("queue_cancel", Some(at)) => {
                q.items.remove(at);
                true
            }
            ("queue_move", Some(at)) => {
                let before = m["before"].as_i64();
                let w = q.items.remove(at);
                let to = before.and_then(|b| q.items.iter().position(|w| w.id == b)).unwrap_or(q.items.len());
                // Nothing goes before a question that is on its way or was not sent.
                let first = usize::from(q.items.first().is_some_and(|w| w.begun));
                q.items.insert(if w.begun { 0 } else { to.max(first) }, w);
                true
            }
            ("queue_now", Some(at)) => {
                let first = usize::from(q.items.first().is_some_and(|w| w.begun) && at > 0);
                let w = q.items.remove(at);
                next = (!runs && first == 0).then_some(What::Message(w.id));
                q.items.insert(first, w);
                true
            }
            ("queue_clear", _) => {
                q.items.retain(|w| w.begun && runs);
                true
            }
            ("queue_hold", _) => {
                q.held = Some("person".into());
                true
            }
            ("queue_continue", _) => {
                q.held = None;
                next = q.items.iter().find(|w| !w.begun || !runs).filter(|_| !runs).map(|w| What::Message(w.id));
                true
            }
            _ => false,
        };
        if q.items.iter().all(|w| w.begun && runs) && name != "queue_hold" {
            q.held = None;
        }
        if !c.not_sent() {
            c.why_not = None;
        }
        // A part of an answer waits for the person's word first; a chat another program works in is left alone.
        if c.held.is_some() || c.cut.as_ref().is_some_and(|(a, _)| !a.text.is_empty()) {
            next = None;
        }
        if done { Ok(()) } else { Err(if empty { says::EMPTY } else { says::WAITS_NO_MORE }) }
    };
    let row = core.list.row_of(chat);
    match done {
        Err(why) => {
            let told = json!({"type": "queue_error", "n": m["n"], "row": row, "id": m["id"], "reason": why});
            core.calls.page(&told);
        }
        Ok(()) => {
            if !write_queue(core, chat).await {
                core.note(m, words::NOT_KEPT);
            }
            say_queue(core, chat, Some(m));
            say_state(core, chat);
            if let Some(next) = next {
                begin(core, chat, next);
            }
        }
    }
}

// ---- how a chat stands ----

/// The answers that are on this phone and not in Arena, as messages after those Arena has.
pub(super) fn here(state: &State, chat: &str) -> Vec<Value> {
    let Some(c) = state.chats.get(chat) else { return Vec::new() };
    let mut out: Vec<Value> =
        c.beside.iter().map(|a| json!({"role": "assistant", "text": a.text, "ended": "beside"})).collect();
    if let Some((a, why)) = c.cut.as_ref().filter(|(a, _)| !a.text.is_empty() && !c.runs()) {
        out.push(json!({"role": "assistant", "text": a.text, "ended": "interrupted", "error": why}));
    }
    out
}

/// Tells the page how the chat stands (`arena_state`).
pub(super) fn say_state(core: &Core, chat: &str) {
    let row = core.list.row_of(chat);
    let mut state = core.arena.state();
    let c = state.chat(chat);
    let part = c.cut.as_ref().is_some_and(|(a, _)| !a.text.is_empty());
    let mut m = match (&c.running, &c.held) {
        (Some(run), _) => json!({"state": if run.at.is_some() { "answering" } else { "asked" }, "write": true}),
        (None, Some(by)) => json!({"state": "held", "by": by, "text": says::held(by), "write": false}),
        (None, None) if c.cut.is_some() => {
            let why = c.cut.as_ref().map(|(_, why)| *why);
            // With a part there the person chooses first; without one they may as well write on.
            json!({"state": "cut", "text": why, "write": !part, "again": true, "keep": part})
        }
        (None, None) if c.not_sent() => {
            let why = c.why_not.unwrap_or(says::NOT_SENT);
            json!({"state": "not_sent", "text": why, "write": true, "again": true})
        }
        (None, None) => match c.beside.last() {
            Some(a) if a.stage == Stage::Answered => {
                json!({"state": "beside", "text": says::NOT_ADDED, "write": false, "again": true})
            }
            Some(_) => json!({"state": "beside", "text": says::BESIDE, "write": true}),
            None => json!({"state": "idle", "write": true}),
        },
    };
    (m["type"], m["row"], m["model"]) = (json!("arena_state"), json!(row), json!(c.model));
    core.calls.page(&m);
}

/// The shell's lasting notice: there while any answer comes.
fn say_notice(core: &Core) {
    let any = core.arena.state().chats.values().any(Chat::runs);
    core.calls.shell(&json!({"type": "show_notice", "text": any.then_some(says::NOTICE)}));
}

// ---- a turn ----

/// What a turn is about.
enum What {
    /// A message of the queue, by its number.
    Message(i64),
    /// The question that is in Arena without its answer.
    Again,
    /// The part that came is added as the answer.
    Keep,
}

/// A turn begins as work of its own, unless one runs.
fn begin(core: &Arc<Core>, chat: &str, what: What) {
    let mut stop = Arc::new(Notify::new());
    {
        let mut state = core.arena.state();
        let c = state.chat(chat);
        if c.runs() {
            return;
        }
        c.running = Some(Running { at: None, stop: stop.clone(), text: String::new() });
        c.why_not = None;
    }
    let (own, chat) = (core.clone(), chat.to_string());
    core.run(async move {
        say_notice(&own);
        let mut what = what;
        loop {
            let went = turn(&own, &chat, what, &stop).await;
            let next = {
                let mut state = own.arena.state();
                // Signed out meanwhile: the chat is nobody's any more.
                let Some(c) = state.chats.get_mut(&chat).filter(|c| c.running.is_some()) else { break };
                if !went.goes_on() {
                    c.running = None;
                    let waits = c.queue.items.iter().any(|w| !w.begun);
                    if waits && c.queue.held.is_none() {
                        c.queue.held = Some(if went == Went::Stopped { "stopped" } else { "failed" }.into());
                    }
                    None
                } else {
                    let next = c.queue.items.first().filter(|_| c.queue.held.is_none()).map(|w| w.id);
                    match next {
                        Some(_) => {
                            // Another turn, another stop: one that came too late for the last does not end this.
                            stop = Arc::new(Notify::new());
                            c.running = Some(Running { at: None, stop: stop.clone(), text: String::new() });
                        }
                        None => c.running = None,
                    }
                    next
                }
            };
            write_queue(&own, &chat).await;
            say_queue(&own, &chat, None);
            say_state(&own, &chat);
            match next {
                Some(id) => what = What::Message(id),
                None => break,
            }
        }
        say_notice(&own);
        let _ = chats::look(&own).await;
        let mut state = own.arena.state();
        if state.is_idle() {
            state.open = None;
        }
    });
}

/// How a turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Went {
    /// With a whole answer, wherever it is.
    Well,
    Stopped,
    Failed,
}

impl Went {
    fn goes_on(self) -> bool {
        self == Went::Well
    }
}

async fn turn(core: &Arc<Core>, chat: &str, what: What, stop: &Notify) -> Went {
    match what {
        What::Message(id) => {
            let Some(w) = begun(core, chat, id).await else { return Went::Failed };
            let reference = reference(&signin::mark(core).await, &w.key);
            say_state(core, chat);
            match sent(core, chat, &w, &reference).await {
                Ok(In { clients, question, model }) => {
                    let answer = Answer {
                        reference,
                        row: core.list.row_of(chat),
                        stage: Stage::Answering,
                        model,
                        question: w.text.clone(),
                        text: String::new(),
                        began: core.clock.now(),
                    };
                    // First the answer's line, then the queue's: a kill in between leaves both, and they are known to
                    // be one by the `ref`.
                    write_answer(core, chat, answer.clone()).await;
                    let before = {
                        let mut state = core.arena.state();
                        let c = state.chat(chat);
                        c.queue.items.retain(|q| q.id != w.id);
                        c.cut.take()
                    };
                    // A question before it that has no answer stays in the chat as it is.
                    if let Some((before, _)) = before {
                        let _ = core.keep.drop_answer(&before.reference).await;
                    }
                    write_queue(core, chat).await;
                    let row = core.list.row_of(chat);
                    let user = json!({"type": "user", "row": row, "text": w.text, "key": w.key, "queued": [w.id]});
                    core.calls.page(&user);
                    answered(core, chat, &clients, answer, &question, stop).await
                }
                Err(Unsent::There) => {
                    // Arena has it, and more after it: it was sent before, and the chat went on.
                    core.arena.state().chat(chat).queue.items.retain(|q| q.id != w.id);
                    chats::state(core, chat).await;
                    Went::Failed
                }
                Err(Unsent::Why(why)) => {
                    core.arena.state().chat(chat).why_not = Some(why);
                    Went::Failed
                }
            }
        }
        What::Again | What::Keep => {
            let Some((mut answer, _)) = core.arena.state().chat(chat).cut.take() else { return Went::Failed };
            let back = |answer: Answer, why| {
                core.arena.state().chat(chat).cut = Some((answer, why));
                Went::Failed
            };
            let c = match clients(core).await {
                Ok(c) => c,
                Err(e) => return back(answer, says::chat(&e)),
            };
            let question = match question_of(core, chat, &c, &answer).await {
                Ok(Where::Last(id)) => id,
                Ok(Where::Before) => {
                    // Somebody wrote after the question meanwhile: there is no place for another answer.
                    if answer.text.is_empty() {
                        let _ = core.keep.drop_answer(&answer.reference).await;
                    } else {
                        answer.stage = Stage::Beside;
                        put_beside(core, chat, answer).await;
                    }
                    chats::state(core, chat).await;
                    return Went::Failed;
                }
                Ok(Where::Answered) => {
                    // The part was kept already, and the line that said so was lost.
                    let _ = core.keep.drop_answer(&answer.reference).await;
                    chats::state(core, chat).await;
                    return Went::Well;
                }
                Ok(Where::Nowhere) => return back(answer, says::GONE),
                Err(e) => return back(answer, says::chat(&e)),
            };
            if matches!(what, What::Keep) {
                hold_turn(core, chat, &c).await;
                let added = add(core, chat, &c, answer, &question, As::Stopped).await;
                let_go(core, chat, &c).await;
                return if added { Went::Well } else { Went::Failed };
            }
            match somebody_holds(core, chat, &c).await {
                Ok(false) => {}
                Ok(true) => return back(answer, says::CUT),
                Err(e) => return back(answer, says::arena(&e)),
            }
            if hold_turn(core, chat, &c).await.is_none() {
                return back(answer, says::ON_THE_WEB);
            }
            answer.text.clear();
            if let Some(model) = core.arena.state().chat(chat).model.clone() {
                answer.model = model;
            }
            // Until now the part of before was kept: it goes as the new answer begins.
            write_answer(core, chat, answer.clone()).await;
            answered(core, chat, &c, answer, &question, stop).await
        }
    }
}

/// The message's turn begins: written down before anything of it goes to Arena.
async fn begun(core: &Arc<Core>, chat: &str, id: i64) -> Option<Waiting> {
    let w = {
        let mut state = core.arena.state();
        let items = &mut state.chat(chat).queue.items;
        let at = items.iter().position(|w| w.id == id)?;
        let mut w = items.remove(at);
        w.begun = true;
        items.insert(0, w.clone());
        w
    };
    write_queue(core, chat).await.then_some(w)
}

/// The question is in the chat, and this phone holds the turn.
struct In {
    clients: Clients,
    question: String,
    model: String,
}

/// Why a question was not sent.
enum Unsent {
    Why(&'static str),
    /// It is in the chat since before, and something follows it.
    There,
}

impl From<ChatError> for Unsent {
    fn from(e: ChatError) -> Unsent {
        Unsent::Why(says::chat(&e))
    }
}

/// The question added to its chat: after a look at who works there, after what is new was read, and once, however often
/// it is sent.
async fn sent(core: &Arc<Core>, chat: &str, w: &Waiting, reference: &str) -> Result<In, Unsent> {
    let c = clients(core).await?;
    let went = send_with(core, chat, w, reference, &c).await;
    if went.is_err() {
        let_go(core, chat, &c).await;
    }
    let (question, model) = went?;
    Ok(In { clients: c, question, model })
}

/// An error of Arena's on the way, noted for whether it answers.
fn lost(core: &Core, e: ArenaError) -> Unsent {
    core.arena.reached(core, Err(&e));
    Unsent::Why(says::arena(&e))
}

async fn send_with(
    core: &Arc<Core>,
    chat: &str,
    w: &Waiting,
    reference: &str,
    c: &Clients,
) -> Result<(String, String), Unsent> {
    if somebody_holds(core, chat, c).await.map_err(|e| lost(core, e))? {
        return Err(Unsent::Why(says::NOT_SENT));
    }
    let read = read_of(core, chat);
    let mut r = read.lock().await;
    look_at(core, &mut r, chat, c).await?;
    let chosen = core.arena.state().chat(chat).model.clone();
    let model = match chosen.or_else(|| r.model.clone()) {
        Some(m) => m,
        None => chats::usual_model(core, c).await.map_err(|e| lost(core, e))?,
    };
    if !hold_turn(core, chat, c).await.ok_or(Unsent::Why(says::ON_THE_WEB))? {
        return Err(Unsent::Why(says::AWAY));
    }
    for _ in 0..2 {
        // Sent before, its answer lost on the way.
        if let Some(at) = r.place_of(reference) {
            let id = r.messages[at].id.clone().unwrap_or_default();
            return if at + 1 == r.messages.len() { Ok((id, model)) } else { Err(Unsent::There) };
        }
        let question = SyncMessage {
            role: "user".into(),
            content: json!(w.text),
            reference: Some(reference.to_string()),
            at: Some(now(core)),
            ..Default::default()
        };
        let parent = r.leaf();
        let given = [question];
        match c.arena.append(chat, parent.as_deref(), false, &given, None).await {
            Err(e @ ArenaError::Net(_)) => {
                core.arena.reached(core, Err(&e));
                return Err(Unsent::Why(says::MAYBE_SENT));
            }
            Err(e) => return Err(lost(core, e)),
            Ok(a) => match not_added(a) {
                Ok(done) => {
                    let id = done.ids.first().cloned().ok_or(Unsent::Why(says::UNREADABLE))?;
                    r.added(given.into(), &done);
                    return Ok((id, model));
                }
                Err(Not::OnTheWeb) => return Err(Unsent::Why(says::ON_THE_WEB)),
                // What is missing is taken in, then once more.
                Err(Not::Behind | Not::There) => {
                    r.on(&c.arena, chat).await?;
                }
            },
        }
    }
    Err(Unsent::Why(says::SOMEBODY_WRITES))
}

/// Whether another program works in the chat now. Arena refuses no second one, so it is looked first.
async fn somebody_holds(core: &Arc<Core>, chat: &str, c: &Clients) -> Result<bool, ArenaError> {
    loop {
        let before = chats::ours(core).iter().any(|id| id == chat);
        // A chat somebody works in was written in lately, so it is among the first of the list.
        let list = c.arena.chats(200).await?;
        let mut state = core.arena.state();
        let ours = is_ours(&state, chat, core.clock.now());
        let held = !ours && list.chats.iter().any(|c| c.id == chat && c.code_arena);
        if held && before {
            // This phone let go of it while Arena was asked: what it said may be of that hold.
            continue;
        }
        state.chat(chat).held = held.then(|| says::A_COMPUTER.to_string());
        return Ok(held);
    }
}

fn now(core: &Core) -> String {
    chrono::DateTime::from_timestamp_millis(core.clock.now()).unwrap_or_default().to_rfc3339()
}

/// This phone's turn from now on; none: Arena's own page answers there, `false`: Arena could not be asked.
async fn hold_turn(core: &Arc<Core>, chat: &str, c: &Clients) -> Option<bool> {
    let one = one_hold(core, chat);
    let _one = one.lock().await;
    // Written first: a hold nobody knows to be this phone's would shut its own chat for it.
    hold(core, chat, true).await;
    match c.arena.hold_turn(chat).await {
        Ok(true) => Some(true),
        Ok(false) => {
            hold(core, chat, false).await;
            None
        }
        Err(_) => Some(false),
    }
}

/// A turn is held, or let go, by one at a time.
fn one_hold(core: &Core, chat: &str) -> Arc<tokio::sync::Mutex<()>> {
    let mut state = core.arena.state();
    // Those nobody has in hand are made anew when they are wanted.
    state.holding.retain(|_, one| Arc::strong_count(one) > 1);
    state.holding.entry(chat.to_string()).or_default().clone()
}

/// What is left of a turn that is over: let go unless another began meanwhile, whose hold it would be.
async fn let_go_of_old(core: &Arc<Core>, chat: &str, c: &Clients) {
    let one = one_hold(core, chat);
    let _one = one.lock().await;
    if !core.arena.state().chats.get(chat).is_some_and(Chat::runs) {
        let_go(core, chat, c).await;
    }
}

async fn let_go(core: &Arc<Core>, chat: &str, c: &Clients) {
    let ours = is_ours(&core.arena.state(), chat, core.clock.now());
    // What this phone does not hold is not let go: it would be another program's.
    if ours && c.arena.end_turn(chat).await.is_ok() {
        hold(core, chat, false).await;
    }
}

enum Where {
    /// The question is the chat's last message.
    Last(String),
    /// This phone's answer to it follows it.
    Answered,
    /// Something else does.
    Before,
    Nowhere,
}

/// What is new in the chat taken in, and noted whether Arena answers.
async fn look_at(core: &Core, r: &mut Read, chat: &str, c: &Clients) -> Result<(), ChatError> {
    let went = r.on(&c.arena, chat).await;
    match &went {
        Ok(_) => core.arena.reached(core, Ok(())),
        Err(ChatError::Arena(e)) => core.arena.reached(core, Err(e)),
        Err(_) => {}
    }
    went.map(drop)
}

async fn question_of(core: &Arc<Core>, chat: &str, c: &Clients, a: &Answer) -> Result<Where, ChatError> {
    let read = read_of(core, chat);
    let mut r = read.lock().await;
    look_at(core, &mut r, chat, c).await?;
    Ok(match r.place_of(&a.reference) {
        Some(at) => match r.messages.get(at + 1) {
            None => Where::Last(r.messages[at].id.clone().unwrap_or_default()),
            Some(next) if next.reference == Some(of_answer(&a.reference)) => Where::Answered,
            Some(_) => Where::Before,
        },
        None => Where::Nowhere,
    })
}

// ---- the answer ----

/// Where the answer's words go: into memory and to the page in one step, so that whoever reads the one does not miss or
/// double the other.
struct ToPage {
    core: Arc<Core>,
    chat: String,
    row: String,
    thinks: Option<Instant>,
}

impl Sink for ToPage {
    fn text(&mut self, delta: &str) {
        if let Some(since) = self.thinks.take() {
            let ms = since.elapsed().as_millis() as u64;
            self.core.calls.page(&json!({"type": "thought", "row": self.row, "ms": ms}));
        }
        let mut state = self.core.arena.state();
        if let Some(run) = state.chats.get_mut(&self.chat).and_then(|c| c.running.as_mut()) {
            run.text.push_str(delta);
            for part in parts(delta) {
                self.core.calls.page(&json!({"type": "text", "row": self.row, "delta": part}));
            }
        }
    }

    fn reasoning(&mut self, _: &str) {
        self.thinks.get_or_insert_with(Instant::now);
    }
}

/// `text` in pieces that each fit one line.
fn parts(mut text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    while text.len() > limits::TEXT {
        let (a, b) = text.split_at(start_of(text, limits::TEXT).len());
        out.push(a);
        text = b;
    }
    out.push(text);
    out
}

/// The answer asked for, streamed, kept as it comes, and added.
async fn answered(
    core: &Arc<Core>,
    chat: &str,
    c: &Clients,
    mut answer: Answer,
    question: &str,
    stop: &Notify,
) -> Went {
    let row = core.list.row_of(chat);
    let began = Instant::now();
    let at = core.clock.now();
    if let Some(run) = &mut core.arena.state().chat(chat).running {
        (run.at, run.text) = (Some(at), String::new());
    }
    core.calls.page(&json!({"type": "turn_start", "row": row, "at": at, "now": at}));
    say_state(core, chat);
    let request = {
        let read = read_of(core, chat);
        let r = read.lock().await;
        Request {
            model: answer.model.clone(),
            messages: history(&r, question),
            tags: vec![format!("chat:{chat}")],
            what: Some("turn"),
            ..Default::default()
        }
    };
    let mut sink = ToPage { core: core.clone(), chat: chat.to_string(), row: row.clone(), thinks: None };
    let came: Option<Result<Completion, LlmError>> = tokio::select! {
        came = c.gateway.complete(&request, &mut sink) => Some(came),
        () = stop.notified() => None,
        () = write_down(core, chat, answer.clone()) => None,
        () = drafts(core, chat, c) => None,
    };
    // Signed out meanwhile: nothing of it is kept.
    let Some(text) = running_text(core, chat) else { return Went::Stopped };
    answer.text = text;
    let mut end = json!({
        "type": "turn_end", "row": row, "ok": true, "ms": began.elapsed().as_millis() as u64, "model": answer.model,
    });
    let cut = |answer: Answer, why: &'static str, end: &mut Value| {
        (end["ok"], end["error"]) = (json!(false), json!(why));
        core.arena.state().chat(chat).cut = Some((answer.clone(), why));
        answer
    };
    let went = match came {
        // The person stopped it: what came is the answer, marked so, as it is on the computer.
        None => {
            (end["ok"], end["stopped"]) = (json!(false), json!(true));
            if answer.text.is_empty() {
                core.arena.state().chat(chat).cut = Some((answer.clone(), says::NOT_ANSWERED));
                write_answer(core, chat, answer).await;
            } else {
                add(core, chat, c, answer, question, As::Stopped).await;
            }
            Went::Stopped
        }
        Some(Ok(done)) if done.finish != Finish::Dropped && !answer.text.trim().is_empty() => {
            end["usage"] = json!({"input": done.usage.prompt, "output": done.usage.completion});
            add(core, chat, c, answer, question, As::Whole(Some(done.usage))).await;
            Went::Well
        }
        Some(done) => {
            let why = match &done {
                Err(e) if answer.text.is_empty() => says::answer(e),
                Ok(done) if done.finish != Finish::Dropped => says::NO_WORDS,
                _ if answer.text.is_empty() => says::NOT_ANSWERED,
                _ => says::CUT,
            };
            let kept = cut(answer, why, &mut end);
            write_answer(core, chat, kept).await;
            Went::Failed
        }
    };
    let_go(core, chat, c).await;
    core.calls.page(&end);
    went
}

/// Each second what came of the answer, on the disk.
async fn write_down(core: &Arc<Core>, chat: &str, mut answer: Answer) {
    loop {
        tokio::time::sleep(core.arena.times.keep).await;
        // Signed out meanwhile: nothing of it is written any more.
        let Some(text) = running_text(core, chat) else { continue };
        if text.len() != answer.text.len() {
            answer.text = text;
            write_answer(core, chat, answer.clone()).await;
        }
    }
}

/// Every few seconds the answer as it stands, for Arena's page; and the turn held on to.
async fn drafts(core: &Arc<Core>, chat: &str, c: &Clients) {
    let (mut given, mut held_at) = (0, Instant::now());
    loop {
        tokio::time::sleep(core.arena.times.draft).await;
        let Some(text) = running_text(core, chat) else { continue };
        let renewed = if text.len() != given {
            given = text.len();
            // Not held any more: held anew, and the next draft goes.
            match c.arena.draft(chat, &text, "").await {
                Ok(false) => c.arena.hold_turn(chat).await.unwrap_or(false),
                went => went.is_ok(),
            }
        } else {
            held_at.elapsed() >= core.arena.times.renew && c.arena.hold_turn(chat).await.unwrap_or(false)
        };
        if renewed {
            held_at = Instant::now();
            hold(core, chat, true).await;
        }
    }
}

fn running_text(core: &Core, chat: &str) -> Option<String> {
    let state = core.arena.state();
    state.chats.get(chat).and_then(|c| c.running.as_ref()).map(|r| r.text.clone())
}

/// An answer written down, unless somebody signed out meanwhile: then the chat is nobody's any more.
async fn write_answer(core: &Arc<Core>, chat: &str, answer: Answer) -> bool {
    let _one = core.arena.writes.lock().await;
    let ours = {
        let state = core.arena.state();
        !matches!(state.account, Seen::Nobody) && state.chats.contains_key(chat)
    };
    ours && core.keep.set_answer(answer).await.is_ok()
}

/// What an answer is added as.
#[derive(Clone, Copy)]
enum As {
    Whole(Option<Usage>),
    /// The part that came before the person stopped it, or that they kept.
    Stopped,
}

/// An answer added after its question; whether it is in the chat now. It is on the disk before it goes, stays there
/// until Arena has it, and is never put on a branch of its own: when somebody wrote after the question it stays beside
/// the chat. A whole one is added later by itself; a part Arena did not take waits for the person's word again, as
/// nothing on the disk says that it is less than an answer.
async fn add(core: &Arc<Core>, chat: &str, c: &Clients, mut answer: Answer, question: &str, what: As) -> bool {
    let usage = if let As::Whole(usage) = what { usage } else { None };
    let is_part = matches!(what, As::Stopped);
    answer.stage = if is_part { Stage::Answering } else { Stage::Answered };
    write_answer(core, chat, answer.clone()).await;
    let given = SyncMessage {
        role: "assistant".into(),
        content: json!(answer.text),
        model: Some(answer.model.clone()),
        reference: Some(of_answer(&answer.reference)),
        at: Some(now(core)),
        status: is_part.then(|| "stopped".to_string()),
        prompt_tokens: usage.map(|u| u.prompt as i64),
        cached_tokens: usage.map(|u| u.cached as i64),
        completion_tokens: usage.map(|u| u.completion as i64),
        ..Default::default()
    };
    let given = [given];
    let mut wait = core.arena.times.again;
    for n in 1..=TRIES {
        match c.arena.append(chat, Some(question), false, &given, None).await {
            Ok(a) => match not_added(a) {
                Ok(done) => {
                    let read = read_of(core, chat);
                    read.lock().await.added(given.into(), &done);
                    let _ = core.keep.drop_answer(&answer.reference).await;
                    return true;
                }
                Err(Not::There) => {
                    // Added before, and the chat went on.
                    let _ = core.keep.drop_answer(&answer.reference).await;
                    return true;
                }
                Err(Not::Behind) => {
                    answer.stage = Stage::Beside;
                    put_beside(core, chat, answer).await;
                    return false;
                }
                Err(Not::OnTheWeb) => {}
            },
            Err(e) => {
                core.arena.reached(core, Err(&e));
                match e {
                    ArenaError::Net(_) | ArenaError::Status { status: 429 | 500..=599, .. } => {}
                    // A key that is refused now may be another one later.
                    ArenaError::Key(_) | ArenaError::Refused(_) => break,
                    // Arena never takes it.
                    ArenaError::Status { .. } | ArenaError::Parse { .. } => {
                        answer.stage = Stage::Beside;
                        put_beside(core, chat, answer).await;
                        return false;
                    }
                }
            }
        }
        if n < TRIES {
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(Duration::from_secs(30));
        }
    }
    if is_part {
        if let Some(c) = core.arena.state().chats.get_mut(chat) {
            c.cut = Some((answer, says::PART_NOT_ADDED));
        }
    } else {
        // It stays `answered`: added once Arena takes it again.
        put_beside(core, chat, answer).await;
    }
    false
}

/// Kept on this phone after the chat's own messages, with its stage.
async fn put_beside(core: &Arc<Core>, chat: &str, answer: Answer) {
    write_answer(core, chat, answer.clone()).await;
    // Signed out meanwhile: the chat is nobody's any more.
    if let Some(c) = core.arena.state().chats.get_mut(chat) {
        c.beside.retain(|a| a.reference != answer.reference);
        c.beside.push(answer);
    }
}

// ---- what was interrupted ----

/// Arena is asked what it has of what was interrupted: by a kill, or by a network that went. Nothing of the person's is
/// sent; an answer that is whole is added.
pub(super) async fn settle(core: &Arc<Core>) {
    load(core).await;
    let _one = core.arena.settling.lock().await;
    let open: Vec<String> = {
        let state = core.arena.state();
        let is = |c: &Chat| {
            !c.runs() && (c.not_sent() || c.cut.is_some() || c.beside.iter().any(|a| a.stage == Stage::Answered))
        };
        let mut open: Vec<String> = state.chats.iter().filter(|(_, c)| is(c)).map(|(id, _)| id.clone()).collect();
        // This phone's own holds of turns that are over: another could not write there for as long as they last.
        let now = core.clock.now();
        let held = state
            .holds
            .iter()
            .filter(|(id, until)| **until > now && !state.chats.get(*id).is_some_and(Chat::runs) && !open.contains(id));
        let held: Vec<String> = held.map(|(id, _)| id.clone()).collect();
        open.extend(held);
        open
    };
    if open.is_empty() {
        return;
    }
    let Ok(c) = clients(core).await else { return };
    let mark = signin::mark(core).await;
    for chat in open {
        let changed = settle_one(core, &chat, &c, &mark).await;
        let followed = {
            let state = core.arena.state();
            if state.chats.get(&chat).is_some_and(Chat::runs) {
                continue;
            }
            state.followed.as_ref() == Some(&chat)
        };
        let_go_of_old(core, &chat, &c).await;
        if changed && followed {
            // What stood after the chat's own messages is among them now, or the other way round.
            chats::state(core, &chat).await;
        } else {
            say_state(core, &chat);
        }
    }
}

/// Whether anything of the chat is another thing now.
async fn settle_one(core: &Arc<Core>, chat: &str, c: &Clients, mark: &str) -> bool {
    let (question, answers, cut) = {
        let mut state = core.arena.state();
        let chat = state.chat(chat);
        let question = chat.queue.items.first().filter(|w| w.begun && !chat.runs()).cloned();
        let answers: Vec<Answer> = chat.beside.iter().filter(|a| a.stage == Stage::Answered).cloned().collect();
        let cut = chat.cut.as_ref().filter(|_| !chat.runs()).map(|(a, _)| a.clone());
        (question, answers, cut)
    };
    let mut changed = false;
    for mut a in answers {
        match question_of(core, chat, c, &a).await {
            Err(_) => return changed,
            Ok(Where::Last(id)) => {
                core.arena.state().chat(chat).beside.retain(|b| b.reference != a.reference);
                changed |= add(core, chat, c, a, &id, As::Whole(None)).await;
            }
            Ok(Where::Answered) => {
                // Arena took it, and the line that said so was lost.
                core.arena.state().chat(chat).beside.retain(|b| b.reference != a.reference);
                let _ = core.keep.drop_answer(&a.reference).await;
                changed = true;
            }
            Ok(Where::Before | Where::Nowhere) => {
                a.stage = Stage::Beside;
                put_beside(core, chat, a).await;
                changed = true;
            }
        }
    }
    if let Some(mut a) = cut {
        let place = question_of(core, chat, c, &a).await;
        if let Ok(Where::Answered | Where::Before) = place {
            {
                let mut state = core.arena.state();
                let c = state.chat(chat);
                // The person pressed one of the two meanwhile.
                if c.runs() || c.cut.take().is_none() {
                    return changed;
                }
            }
            if matches!(place, Ok(Where::Before)) && !a.text.is_empty() {
                a.stage = Stage::Beside;
                put_beside(core, chat, a).await;
            } else {
                let _ = core.keep.drop_answer(&a.reference).await;
            }
            changed = true;
        }
    }
    let Some(w) = question else { return changed };
    let reference = reference(mark, &w.key);
    let read = read_of(core, chat);
    let found = {
        let mut r = read.lock().await;
        if look_at(core, &mut r, chat, c).await.is_err() {
            return changed;
        }
        r.place_of(&reference).map(|at| at + 1 == r.messages.len())
    };
    let Some(last) = found else { return changed };
    let known = read.lock().await.model.clone();
    let model = core.arena.state().chat(chat).model.clone().or(known).unwrap_or_default();
    // It is in the chat: not a message that waits, but a question, and one without its answer when nothing follows it.
    let answer = Answer {
        reference,
        row: core.list.row_of(chat),
        stage: Stage::Answering,
        model,
        question: w.text.clone(),
        text: String::new(),
        began: core.clock.now(),
    };
    if last {
        write_answer(core, chat, answer.clone()).await;
    }
    {
        let mut state = core.arena.state();
        let c = state.chat(chat);
        if c.runs() {
            return changed;
        }
        c.queue.items.retain(|q| q.id != w.id);
        if c.queue.items.is_empty() {
            c.queue.held = None;
        }
        c.why_not = None;
        if last {
            c.cut = Some((answer, says::NOT_ANSWERED));
        }
    }
    write_queue(core, chat).await;
    say_queue(core, chat, None);
    true
}

// ---- what the model reads ----

const SYSTEM: &str = "You answer in a chat that is read on a phone. You have no tools here: you cannot read or change files, run commands or search the web, and you do not pretend to. What stands in square brackets in the messages before says in short what was done with tools elsewhere.";
const SUMMARY: &str =
    "The earlier part of this conversation was compacted: its messages are not shown, this summary stands for them.";

/// The chat down to the question, for a model without tools: the summary in place of what it covers, a call and its
/// result as short text, and two messages of one side after each other as one, as some models take no others.
fn history(r: &Read, question: &str) -> Vec<Message> {
    let after = r.summary.as_ref().and_then(|s| r.messages.iter().position(|m| m.id.as_ref() == Some(&s.up_to)));
    let end = r.messages.iter().position(|m| m.id.as_deref() == Some(question)).map_or(r.messages.len(), |at| at + 1);
    let from = after.map_or(0, |at| (at + 1).min(end));
    let mut system = SYSTEM.to_string();
    if let Some(text) = r.summary.as_ref().and_then(|s| s.text.as_ref()) {
        system.push_str(&format!("\n\n{SUMMARY}\n<summary>\n{text}\n</summary>"));
    }
    let mut out: Vec<Message> = vec![Message::system(system)];
    for m in &r.messages[from..end] {
        let mut text = m.text();
        let role = match m.role.as_str() {
            "user" => Role::User,
            "assistant" => {
                for call in m.tool_calls.as_ref().map(|c| calls_of(c, None)).unwrap_or_default() {
                    text.push_str(&format!("\n[called {}: {}]", call.name, short(&call.arguments, CALL)));
                }
                Role::Assistant
            }
            // A result is something the model was given, not something it said.
            "tool" => {
                text = format!("[result of {}: {}]", m.name.as_deref().unwrap_or("a tool"), short(&text, RESULT));
                Role::User
            }
            _ => continue,
        };
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        match out.last_mut().filter(|l| l.role == role) {
            Some(last) => {
                last.content.push_str("\n\n");
                last.content.push_str(text);
            }
            None if role == Role::User => out.push(Message::user(text)),
            None => out.push(Message::assistant(text)),
        }
    }
    out
}

fn short(text: &str, most: usize) -> String {
    let text = text.trim();
    let start = start_of(text, most);
    if start.len() == text.len() { text.to_string() } else { format!("{start}…") }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn said(role: &str, text: &str) -> SyncMessage {
        SyncMessage {
            role: role.into(),
            content: json!(text),
            id: Some(format!("{role}-{text}")),
            ..Default::default()
        }
    }

    #[test]
    fn a_call_of_the_computers_goes_to_the_model_as_short_text_and_no_tool_with_it() {
        let mut r = Read::default();
        let mut call = said("assistant", "I look.");
        call.tool_calls =
            Some(json!([{"id": "c1", "function": {"name": "read_file", "arguments": "{\"path\":\"a\"}"}}]));
        let mut result = said("tool", &"x".repeat(5000));
        result.name = Some("read_file".into());
        r.messages = vec![said("user", "one"), call, result, said("assistant", "It is so."), said("user", "two")];
        let h = history(&r, "user-two");
        let roles: Vec<Role> = h.iter().map(|m| m.role).collect();
        assert_eq!(roles, [Role::System, Role::User, Role::Assistant, Role::User, Role::Assistant, Role::User]);
        assert_eq!(h[2].content, "I look.\n[called read_file: {\"path\":\"a\"}]");
        assert!(h[3].content.starts_with("[result of read_file: xxx") && h[3].content.len() < 700);
        assert!(h.iter().all(|m| m.tool_calls.is_empty() && m.tool_call_id.is_none()));
    }

    #[test]
    fn a_summary_stands_for_what_it_covers_and_what_follows_the_question_is_left_out() {
        let mut r = Read::default();
        r.messages = vec![said("user", "old"), said("assistant", "older"), said("user", "q"), said("user", "later")];
        let up_to = "assistant-older".to_string();
        r.summary = Some(ca_arena::chats::SyncSummary { up_to, text: Some("They spoke of old things.".into()) });
        let h = history(&r, "user-q");
        assert_eq!(h.len(), 2);
        assert!(h[0].content.contains("They spoke of old things."));
        assert_eq!(h[1].content, "q");
    }

    #[test]
    fn a_long_piece_is_told_in_parts_that_fit_and_none_is_lost() {
        let text = "é".repeat(limits::TEXT);
        let told = parts(&text);
        assert!(told.len() > 1 && told.iter().all(|p| p.len() <= limits::TEXT));
        assert_eq!(told.concat(), text);
    }
}
