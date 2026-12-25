//! A turn's part: what the web added, taken in before it; the chat held while it runs (the web queues the person's
//! messages meanwhile, and they join the turn at its next step); the answer being written shown on the web; the chat
//! let go once Arena has the turn's messages.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ca_arena::ArenaError;
use ca_arena::chats::{self, SyncRead};
use ca_llm::{Message, Role};

use crate::{ChatSync, from_arena};

/// How often a turn renews its hold on the chat (Arena lets it go after 90 s without).
const RENEW: Duration = Duration::from_secs(30);
/// How often a turn asks for what the person queued on the web.
const QUEUE_EVERY: Duration = if cfg!(test) { Duration::from_millis(20) } else { Duration::from_secs(3) };
/// How often a turn's start asks again while the web chat answers.
const ANSWERING_EVERY: Duration = if cfg!(test) { Duration::from_millis(20) } else { Duration::from_secs(2) };
/// How long a turn's start waits for the web chat's own answer to end.
const WEB_ANSWER_WAIT: Duration = Duration::from_secs(120);
/// The most messages one read gives.
const READ: usize = 200;
/// How long the end of a turn waits for its messages to reach Arena before it lets the chat go anyway.
const END_WAIT: Duration = Duration::from_secs(20);
/// How long a new session's first turn waits for its chat to be made and held: an Arena that answers has it done by
/// then; a slower one is done with behind the turn.
const OPEN_WAIT: Duration = Duration::from_millis(250);
/// How long a turn's end waits for a new chat's hold still on its way (past it, that hold lets itself go).
const OPENING_WAIT: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 5 });

/// What came in from the web chat before a turn.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Taken {
    /// The messages added, in order, as the session keeps them now.
    pub added: Vec<Message>,
    /// What the model reads changed beyond those added at its end (the web forked, or its messages went before some of
    /// the session's, or it compacted): read the session's history again.
    pub rebuilt: bool,
    /// Lines to tell the person.
    pub said: Vec<String>,
    /// How many of the web's messages could not be shown (no id, no role, nothing to read them by).
    pub skipped: usize,
    /// Why the web chat could not be read, in plain words, when Arena answered with something that is not a chat (not
    /// when it is out of reach, or the chat is gone: those have their own words).
    pub problem: Option<String>,
    /// What Arena's unreadable answer said exactly, for a log; never shown to the person as it is.
    pub detail: Option<String>,
    /// A page of the web chat none of whose messages could be kept, though Arena has more after it: how many of its
    /// messages could not be read or stored. The messages after it were not read.
    pub cut: Option<usize>,
}

impl Taken {
    pub fn any(&self) -> bool {
        !self.added.is_empty() || self.rebuilt
    }
}

impl ChatSync {
    pub fn chat_id(&self) -> Option<String> {
        if self.unsupported.load(Ordering::Relaxed) {
            return None;
        }
        let s = self.store.lock().ok()?;
        let link = s.chat_link(&self.session).ok()?;
        if link.off { None } else { link.chat }
    }

    /// What the web added since the session last had it, written into the session. Nothing when there is nothing
    /// new, or when Arena cannot say now (it comes at the next turn).
    pub async fn take_in(&self) -> Taken {
        let Some(chat) = self.chat_id() else { return Taken::default() };
        let _one = self.io.lock().await;
        let mut taken = Taken::default();
        let mut pending = self.take_behind();
        loop {
            let had = self.store.lock().ok().and_then(|s| s.last_sent(&self.session).ok().flatten());
            let read = match pending.take() {
                Some(r) => r,
                None => {
                    let (since, stamp) = {
                        let Ok(s) = self.store.lock() else { return taken };
                        let since = s.last_sent(&self.session).ok().flatten().map(|(_, a)| a);
                        let stamp = s.chat_link(&self.session).ok().and_then(|l| l.stamp);
                        (since, stamp)
                    };
                    // The first read of a run goes without the stamp: Arena answers "nothing moved" to a stamp it
                    // knows whatever the messages asked for, and a session that stopped short in an older version
                    // (the stamp kept before its last pages came) would never go on.
                    // Spent only when a read has come back with messages: a first request that failed (Arena out of
                    // reach, an answer that could not be read) leaves the next one still the first.
                    let stamp = if self.first_read.load(Ordering::Acquire) { None } else { stamp };
                    // Asked with the stamp only while nothing is waiting here: a fresh read otherwise.
                    // Given up when another part of Code Arena finds meanwhile that Arena does not answer.
                    let read = tokio::select! {
                        biased;
                        r = self.arena.read_chat(&chat, since.as_deref(), stamp.as_deref(), READ) => r,
                        () = self.arena.went_silent() => return taken,
                    };
                    if read.is_ok() {
                        self.answered();
                    }
                    match read {
                        Ok(Some(r)) => {
                            self.first_read.store(false, Ordering::Release);
                            r
                        }
                        // The web chat is answering: its messages come when its answer ends.
                        Ok(None) => return taken,
                        Err(e) if chats::gone(&e) => {
                            self.gone();
                            return taken;
                        }
                        Err(ArenaError::Parse { message, .. }) => {
                            // In plain words for the person; what Arena sent exactly is in `detail`, for a log.
                            taken.problem = Some(
                                "Arena answered with something Code Arena could not read as a chat, so this chat's \
                                 messages from the web are not shown here (the answer may come from an Arena newer or \
                                 older than this Code Arena understands)"
                                    .to_string(),
                            );
                            taken.detail = Some(message);
                            return self.told(taken);
                        }
                        Err(_) => return taken,
                    }
                }
            };
            self.scoped(read.scope_id.as_deref());
            if read.unchanged {
                return taken;
            }
            let more = read.more;
            let skipped_before = taken.skipped;
            taken.skipped += read.skipped;
            let added = taken.added.len();
            if !self.write_in(&read, &mut taken) {
                break;
            }
            if !more {
                break;
            }
            // Pages go on after the last message kept: a page that kept nothing (an old Arena that ignores the
            // paging, messages that are not read) would be asked for again for ever.
            let now = self.store.lock().ok().and_then(|s| s.last_sent(&self.session).ok().flatten());
            if now == had && taken.added.len() == added && !read.fork {
                // A page of which nothing could be kept, because its messages could not be read or stored (not because
                // the session had them already): the rest after it is not asked for, and that is said, once.
                let lost = taken.skipped - skipped_before;
                if lost > 0 {
                    taken.cut = Some(lost);
                }
                break;
            }
        }
        // What waited here goes after what came in.
        self.poke();
        self.told(taken)
    }

    /// Says once, in plain words, that some of the web chat's messages could not be shown.
    fn told(&self, taken: Taken) -> Taken {
        if taken.skipped > 0 && !self.told_skipped.swap(true, Ordering::AcqRel) {
            let n = taken.skipped;
            (self.notice)(
                false,
                if n == 1 {
                    "1 message of this web chat could not be shown here: the rest is.".into()
                } else {
                    format!("{n} messages of this web chat could not be shown here: the rest are.")
                },
            );
        }
        if let Some(n) = taken.cut
            && !self.told_cut.swap(true, Ordering::AcqRel)
        {
            (self.notice)(
                true,
                match n {
                    1 => "1 message of this web chat could not be kept here, and the messages after it were left out."
                        .into(),
                    n => format!(
                        "{n} messages of this web chat could not be kept here, and the messages after them were left out."
                    ),
                },
            );
        }
        taken
    }

    /// One read of the web's, written into the session; `false` when it could not be placed (read again next time).
    fn write_in(&self, read: &SyncRead, taken: &mut Taken) -> bool {
        let Ok(s) = self.store.lock() else { return false };
        let id = &self.session;
        // Where the web's messages go: after `base`, the last message both have. A base this session does not know
        // changes nothing: the session is not cut back on a guess.
        let mut base_seq = match &read.base {
            Some(b) => match s.seq_by_arena(id, b).ok().flatten() {
                Some(seq) => Some(seq),
                None => return false,
            },
            None => None,
        };
        // The session's own messages, which Arena kept though its answer was lost: known by their ref, marked as sent
        // (in order, from the start of what came), and the web's follow them.
        let prefix = format!("{id}:");
        let mut ours: Vec<(i64, String)> = Vec::new();
        for m in &read.messages {
            let Some(seq) =
                m.reference.as_deref().and_then(|r| r.strip_prefix(&prefix)).and_then(|n| n.parse::<i64>().ok())
            else {
                break;
            };
            let Some(arena) = &m.id else { break };
            if s.arena_id(id, seq).ok().flatten().is_some() || s.summary(id).map(|x| seq >= x.messages).unwrap_or(true)
            {
                break;
            }
            ours.push((seq, arena.clone()));
        }
        let read_owned;
        let read = if ours.is_empty() {
            read
        } else {
            let _ = s.mark_sent(id, &ours);
            base_seq = ours.last().map(|(seq, _)| *seq);
            let mut r = read.clone();
            r.messages.drain(..ours.len());
            read_owned = r;
            &read_owned
        };
        let total = s.summary(id).map(|x| x.messages).unwrap_or(0);
        let after = base_seq.map(|b| b + 1).unwrap_or(0);
        // What the session has after the base: the web's side has moved past it.
        let mut kept: Vec<Message> = Vec::new();
        if after < total && (read.fork || !read.messages.is_empty()) {
            let page = s.unsent(id, 100_000).unwrap_or_default();
            if read.fork {
                // The web shows another branch (a question edited, an answer written again): the session follows it
                // from where they part; its own messages stay on their branch on the web.
                taken.said.push("The web chat went another way: this session follows it from where they part.".into());
            }
            // Not yet on the web: after the web's, sent next (a fork leaves them with the branch it left).
            if !read.fork {
                kept = page.into_iter().filter(|m| m.seq >= after).map(|m| m.message).collect();
            }
            let _ = s.truncate(id, after);
            // Following the web is not a branch of the session's own.
            let _ = s.set_chat_branch(id, false);
            taken.rebuilt = true;
        }
        for m in &read.messages {
            let (Some(arena), Some(msg)) = (&m.id, from_arena(m)) else {
                if !ca_arena::chats::unread_role(&m.role) {
                    taken.skipped += 1;
                }
                continue;
            };
            if s.seq_by_arena(id, arena).ok().flatten().is_some() {
                continue;
            }
            let begins = msg.role == Role::User && m.kind.as_deref() != Some("note");
            if s.append_from_arena(id, &msg, arena, begins).is_ok() {
                if msg.role == Role::User && !msg.content.is_empty() {
                    taken.said.push(format!("From the web: {}", first_line(&msg.content)));
                } else if msg.role == Role::Assistant && msg.tool_calls.is_empty() && !msg.content.trim().is_empty() {
                    taken.said.push(format!("Answered on the web:\n{}", msg.content.trim()));
                }
                taken.added.push(msg);
            } else {
                taken.skipped += 1;
            }
        }
        // The session's own, not on the web yet: after the web's, sent next.
        for m in &kept {
            let _ = s.append(id, m, m.role == Role::User && m.tool_call_id.is_none());
        }
        if let Some(sum) = &read.summary
            && let Some(text) = &sum.text
            && let Ok(Some(through)) = s.seq_by_arena(id, &sum.up_to)
        {
            let had = s.model_view(id).ok().and_then(|v| v.through);
            if had.is_none_or(|h| h < through) {
                let _ = s.compact_from_arena(id, through, text);
                taken.rebuilt = true;
            }
        }
        // The stamp says the session has all of the chat: not while pages are still to come (a read with it would be
        // answered "nothing moved", and they would never come).
        let _ = s.set_chat_stamp(id, (!read.more).then_some(read.stamp.as_str()));
        true
    }

    /// A turn starts here: what the web added is taken in, then the chat is the session's until the turn ends (the web
    /// queues the person's messages meanwhile, and what it queues joins the turn through `inbox`). While the web chat
    /// is answering, the turn waits for its answer, at most two minutes.
    pub async fn begin_turn(self: &Arc<Self>, inbox: Option<Arc<Mutex<Vec<String>>>>, words: &str) -> Taken {
        // The last turn's end first: its letting go must not let go of this one.
        let ending = self.ending.lock().ok().and_then(|mut e| e.take());
        if let Some(e) = ending {
            let _ = e.await;
        }
        let turn = self.turns.fetch_add(1, Ordering::AcqRel) + 1;
        self.begun.store(turn, Ordering::SeqCst);
        // Out of reach (a try got no answer a moment ago): the turn does not wait for Arena, and its messages go when
        // it answers. A turn begun later asks it again.
        if self.out_of_reach() {
            self.poke();
            return Taken::default();
        }
        // A new session's chat has nothing to take in and nobody on it: it is made and held beside the turn.
        if self.chat_id().is_none() && self.new_session() {
            let (me, words) = (Arc::clone(self), words.to_string());
            let opening = tokio::spawn(async move { me.open(turn, &words, inbox).await });
            let _ = tokio::time::timeout(OPEN_WAIT, opening).await;
            return Taken::default();
        }
        let mut taken = self.take_in().await;
        // The take-in found it out of reach: not waited for a second time.
        if self.out_of_reach() {
            self.poke();
            return taken;
        }
        // A first turn makes the chat now, so it holds it as every turn does.
        let Some(chat) = self.chat_id().or(self.chat_for(words).await) else { return taken };
        let deadline = tokio::time::Instant::now() + WEB_ANSWER_WAIT;
        let mut said = false;
        loop {
            let held = self.arena.hold_turn(&chat).await;
            if held.is_ok() {
                self.answered();
            }
            match held {
                Ok(true) => break,
                Ok(false) if tokio::time::Instant::now() < deadline => {
                    if !said {
                        (self.notice)(
                            false,
                            "The web chat is answering: this turn starts when its answer ends.".into(),
                        );
                        said = true;
                    }
                    tokio::time::sleep(ANSWERING_EVERY).await;
                }
                Ok(false) => {
                    taken.said.push("The web chat is still answering: this turn goes on without its answer.".into());
                    return taken;
                }
                Err(e) if chats::gone(&e) => {
                    self.gone();
                    return taken;
                }
                // Out of reach: the turn goes on, and its messages go when Arena answers.
                Err(_) => return taken,
            }
        }
        if said {
            // Its answer came meanwhile.
            let more = self.take_in().await;
            taken.rebuilt |= more.rebuilt;
            taken.added.extend(more.added);
            taken.said.extend(more.said);
        }
        self.keep_hold(chat, inbox);
        taken
    }

    fn new_session(&self) -> bool {
        self.store.lock().ok().and_then(|s| s.summary(&self.session).ok()).is_some_and(|s| s.messages == 0)
    }

    /// The chat of a session's first turn, made and then held, unless the turn has ended meanwhile.
    async fn open(self: Arc<Self>, turn: u64, words: &str, inbox: Option<Arc<Mutex<Vec<String>>>>) {
        let Some(chat) = self.chat_for(words).await else { return };
        let _opening = self.opening.lock().await;
        let ended = || self.turns.load(Ordering::Acquire) != turn;
        if ended() || !matches!(self.arena.hold_turn(&chat).await, Ok(true)) {
            return;
        }
        self.answered();
        let abandoned = || self.abandoned.load(Ordering::SeqCst) == turn;
        // Its end stopped waiting and a later turn has begun since: the chat's hold is that one's now.
        if abandoned() && self.begun.load(Ordering::SeqCst) != turn {
            return;
        }
        // A turn that ended meanwhile waits for this and lets go after its messages, unless it stopped waiting.
        self.keep_hold(chat.clone(), inbox);
        if abandoned() && self.holding.swap(false, Ordering::SeqCst) {
            self.drop_hold();
            let _ = self.arena.end_turn(&chat).await;
        }
    }

    /// The hold is no longer renewed.
    fn drop_hold(&self) {
        if let Ok(mut h) = self.hold_task.lock()
            && let Some(t) = h.take()
        {
            t.abort();
        }
    }

    /// The chat is held for this turn: kept so until the turn ends.
    fn keep_hold(self: &Arc<Self>, chat: String, inbox: Option<Arc<Mutex<Vec<String>>>>) {
        self.holding.store(true, Ordering::Relaxed);
        let me = Arc::clone(self);
        let task = tokio::spawn(async move { me.hold(chat, inbox).await });
        if let Ok(mut h) = self.hold_task.lock()
            && let Some(old) = h.replace(task)
        {
            old.abort();
        }
    }

    /// While the turn runs: the hold renewed, and the web's queue taken into the turn.
    async fn hold(self: Arc<Self>, chat: String, inbox: Option<Arc<Mutex<Vec<String>>>>) {
        let mut renewed = tokio::time::Instant::now();
        loop {
            tokio::time::sleep(QUEUE_EVERY).await;
            if renewed.elapsed() >= RENEW {
                let _ = self.arena.hold_turn(&chat).await;
                renewed = tokio::time::Instant::now();
            }
            if let Some(inbox) = &inbox
                && let Ok(q) = self.arena.take_queued(&chat).await
                && !q.is_empty()
                && let Ok(mut i) = inbox.lock()
            {
                i.extend(q.into_iter().map(|m| m.content));
            }
        }
    }

    /// The turn ended, in the background: the prompt does not wait for Arena (the next turn's start does).
    pub fn end_turn_soon(self: &Arc<Self>) {
        let me = Arc::clone(self);
        let task = tokio::spawn(async move { me.end_turn().await });
        if let Ok(mut e) = self.ending.lock() {
            *e = Some(task);
        }
    }

    /// The turn ended: the chat is let go once Arena has its messages (or after 20 s without).
    pub async fn end_turn(&self) {
        self.turns.fetch_add(1, Ordering::AcqRel);
        let begun = self.begun.load(Ordering::SeqCst);
        // A new chat's hold on its way lands first, so that it is let go here.
        if tokio::time::timeout(OPENING_WAIT, self.opening.lock()).await.is_err() {
            self.abandoned.store(begun, Ordering::SeqCst);
        }
        self.drop_hold();
        if !self.holding.swap(false, Ordering::SeqCst) {
            return;
        }
        // A draft on its way lands before the turn's end, which clears it there; one not sent yet is not needed now.
        if let Ok(mut d) = self.draft_next.lock() {
            d.take();
        }
        let until = tokio::time::Instant::now() + Duration::from_secs(5);
        while self.drafting.load(Ordering::Acquire) && tokio::time::Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        self.flush(END_WAIT).await;
        if let Some(chat) = self.chat_id() {
            let _ = self.arena.end_turn(&chat).await;
        }
    }

    /// The answer being written, as it stands: shown on the web while the turn holds the chat. One on its way at a
    /// time; a newer one replaces any not sent yet.
    pub fn draft(self: &Arc<Self>, text: &str, reasoning: &str) {
        if !self.holding.load(Ordering::Relaxed) {
            return;
        }
        if let Ok(mut d) = self.draft_next.lock() {
            *d = Some((text.to_string(), reasoning.to_string()));
        }
        if self.drafting.swap(true, Ordering::AcqRel) {
            return;
        }
        let me = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                let next = me.draft_next.lock().ok().and_then(|mut d| d.take());
                let Some((text, reasoning)) = next else { break };
                if let Some(chat) = me.chat_id() {
                    let _ = me.arena.draft(&chat, &text, &reasoning).await;
                }
            }
            me.drafting.store(false, Ordering::Release);
        });
    }
}

fn first_line(text: &str) -> String {
    let l = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    if l.chars().count() > 100 { format!("{}…", l.chars().take(99).collect::<String>()) } else { l.to_string() }
}
