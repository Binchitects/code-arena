//! A session kept in step with its chat in Arena, both ways.
//!
//! Each message the session keeps is sent in the background, in order, again until Arena has it (a lost connection,
//! Arena restarting): the chat is made at the first message, found again by the session's id, and every message
//! goes after the one Arena last gave an id for. A session that went back to before messages Arena has (`/rewind`)
//! sends on a branch of its own. When the web added after that message, Arena says what the session lacks, and
//! sending waits for it to be taken in at the next turn's start.

mod convert;
mod share;
mod turn;
mod watch;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ca_arena::chats::{self, Append, NewChat, SyncRead, SyncSummary};
use ca_arena::{ArenaClient, ArenaError};
use ca_session::Store;
use tokio::sync::Notify;

pub use convert::{from_arena, to_arena};
pub use share::Share;
pub use turn::Taken;
pub use watch::News;

/// The most messages one request sends.
pub const BATCH: usize = 200;
/// The longest wait between tries while Arena cannot be reached.
const RETRY_AT_MOST: Duration = Duration::from_secs(10);
/// How many times a rating Arena refuses (its account not allowed, a conflict, its own error) is sent before it is
/// left for this run.
const RATING_TRIES: u32 = 5;
/// How long a refused rating waits before it is sent again, doubled at each refusal: the tries are spread over a
/// quarter of a minute, however often the sync is poked meanwhile.
const RATING_WAIT: Duration = Duration::from_secs(1);
/// How long after a try Arena gave no answer to it is taken to be out of reach: a turn's start does not ask it
/// meanwhile, and a flush waits for one more try only briefly. Past it Arena is asked again as ever, so one that
/// answers again is found even when nothing waits to be sent.
const UNREACHED_FOR: Duration = if cfg!(test) { Duration::from_secs(1) } else { Duration::from_secs(5) };
/// How long a flush waits for one more try while Arena is out of reach: enough for an Arena that answers again, not
/// for a refused connection (which takes seconds on Windows).
const FLUSH_UNREACHED: Duration = Duration::from_millis(500);

/// What the session tells the person: a line, and whether it is a problem.
pub type Notice = Arc<dyn Fn(bool, String) + Send + Sync>;

/// The Core Intel scope the session's chat in Arena is locked to, as Arena last said it: none while it is not (or not
/// known yet). Read at each request to Arena's and Core Intel's tools.
pub type ChatScope = Arc<std::sync::RwLock<Option<String>>>;

/// Why no chat may be made now for a model (a Farzan project is still to be chosen), or none.
pub type Held = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

#[derive(Debug, Default)]
struct State {
    /// Arena has messages this session has not taken in: sending waits for the next turn's start.
    behind: Option<SyncRead>,
    /// "Arena cannot be reached" was said: not again until a send gets through.
    said_unreachable: bool,
    /// When the last try got no answer at all (the connection refused, none in time), until Arena answers again (a
    /// send, a read, a hold, or an error of its own).
    failed_at: Option<std::time::Instant>,
    /// The last error, for `/sync`.
    last_error: Option<String>,
    /// What was sent, for `/sync`.
    sent: usize,
    /// Sends that failed (Arena out of reach): a flush gives up at the first.
    failed: usize,
    /// The ratings Arena refused, by their answer's place and the rating as kept.
    rating_refused: std::collections::HashMap<(i64, Option<String>), Refused>,
}

/// A rating Arena refused: how many times, and when last.
#[derive(Debug, Clone, Copy)]
struct Refused {
    tries: u32,
    at: Instant,
}

impl Refused {
    /// When it may be sent again: [`RATING_WAIT`] after its first refusal, twice as long after each one more.
    fn due(&self) -> Instant {
        self.at + RATING_WAIT * 2u32.pow(self.tries.saturating_sub(1).min(16))
    }
}

impl State {
    /// What was refused of this rating of the answer at `seq` (none: nothing).
    fn refused(&self, seq: i64, rating: Option<&serde_json::Value>) -> Option<Refused> {
        self.rating_refused.get(&(seq, rating.map(|r| r.to_string()))).copied()
    }

    /// Whether this rating of the answer at `seq` was refused as often as it is sent: left until it changes, or the
    /// next run.
    fn rating_left(&self, seq: i64, rating: Option<&serde_json::Value>) -> bool {
        self.refused(seq, rating).is_some_and(|r| r.tries >= RATING_TRIES)
    }
}

pub struct ChatSync {
    arena: ArenaClient,
    store: Arc<Mutex<Store>>,
    session: String,
    place: String,
    project: Option<String>,
    model: Mutex<String>,
    state: Mutex<State>,
    poke: Notify,
    idle: Notify,
    notice: Notice,
    /// The server has no chat sync: nothing is sent.
    unsupported: std::sync::atomic::AtomicBool,
    /// A turn holds the chat now.
    holding: std::sync::atomic::AtomicBool,
    hold_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// The answer being written, waiting to go; and whether one is on its way.
    draft_next: Mutex<Option<(String, String)>>,
    drafting: std::sync::atomic::AtomicBool,
    /// Which turn it is: a chat still being made for one that has ended is not held for it.
    turns: std::sync::atomic::AtomicU64,
    /// The count at the last turn's beginning (a turn may be ended more than once).
    begun: std::sync::atomic::AtomicU64,
    /// Held while a new chat's hold is asked for: a turn's end lets go after it, not before.
    opening: tokio::sync::Mutex<()>,
    /// The turn whose end stopped waiting for such a hold: it lets itself go when it comes.
    abandoned: std::sync::atomic::AtomicU64,
    /// The last turn's end, under way.
    ending: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// The stream of the web's changes is open.
    streaming: std::sync::atomic::AtomicBool,
    /// Held by a send and by a take-in: what one writes into the session the other must see whole (a send's ids
    /// marked before the web's messages are placed after them).
    io: tokio::sync::Mutex<()>,
    /// The scope the chat is locked to.
    scope: ChatScope,
    /// While it says why for the session's model, no chat is made (nothing is sent to one there is not).
    held: Mutex<Option<Held>>,
    /// The account the key signs in as (Arena's `userName`), asked once.
    account: Mutex<Option<String>>,
    /// The project the chat is to be in: one made is put in it before anything is sent to it, one there already
    /// before more is.
    project_on_make: Mutex<Option<String>>,
    /// The project Arena last took the chat into.
    placed: Mutex<Option<String>>,
    /// The next read of the chat has not been made yet (it goes without the stamp).
    first_read: std::sync::atomic::AtomicBool,
    /// The person was told that messages of the web chat could not be shown.
    told_skipped: std::sync::atomic::AtomicBool,
    /// The person was told that a page of the web chat could not be kept and the rest was left out.
    told_cut: std::sync::atomic::AtomicBool,
}

/// How a push ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pushed {
    /// Arena has everything.
    Done,
    /// The web added meanwhile: take it in first.
    Behind,
    /// Try again after this.
    Retry(Duration),
    /// Kept apart from Arena: nothing to do.
    Off,
}

impl ChatSync {
    pub fn new(
        arena: ArenaClient,
        store: Arc<Mutex<Store>>,
        session: String,
        place: String,
        project: Option<String>,
        model: String,
        notice: Notice,
    ) -> Arc<Self> {
        Arc::new(ChatSync {
            arena,
            store,
            session,
            place,
            project,
            model: Mutex::new(model),
            state: Mutex::new(State::default()),
            poke: Notify::new(),
            idle: Notify::new(),
            notice,
            unsupported: std::sync::atomic::AtomicBool::new(false),
            holding: std::sync::atomic::AtomicBool::new(false),
            hold_task: Mutex::new(None),
            draft_next: Mutex::new(None),
            drafting: std::sync::atomic::AtomicBool::new(false),
            turns: std::sync::atomic::AtomicU64::new(0),
            begun: std::sync::atomic::AtomicU64::new(0),
            opening: tokio::sync::Mutex::new(()),
            abandoned: std::sync::atomic::AtomicU64::new(0),
            ending: Mutex::new(None),
            streaming: std::sync::atomic::AtomicBool::new(false),
            io: tokio::sync::Mutex::new(()),
            scope: Arc::new(std::sync::RwLock::new(None)),
            held: Mutex::new(None),
            account: Mutex::new(None),
            project_on_make: Mutex::new(None),
            placed: Mutex::new(None),
            first_read: std::sync::atomic::AtomicBool::new(true),
            told_skipped: std::sync::atomic::AtomicBool::new(false),
            told_cut: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// No chat is made while `held` says why for the session's model (none: made as ever).
    pub fn hold_while(&self, held: Option<Held>) {
        if let Ok(mut h) = self.held.lock() {
            *h = held;
        }
        self.poke();
    }

    /// The project (its id) the chat is to be in: a chat made from now on is put in it before its first message, and
    /// one there already before its next (asked again until Arena takes it); none: left as it is.
    pub fn put_in_on_make(&self, project: Option<String>) {
        if let Ok(mut p) = self.project_on_make.lock() {
            *p = project;
        }
        self.poke();
    }

    /// Why no chat may be made now, or none.
    fn held_now(&self) -> Option<String> {
        let model = self.model.lock().map(|m| m.clone()).unwrap_or_default();
        self.held.lock().ok().and_then(|h| h.as_ref().and_then(|h| h(&model)))
    }

    /// The scope the session's chat is locked to, kept current as Arena says it.
    pub fn scope(&self) -> ChatScope {
        Arc::clone(&self.scope)
    }

    /// What Arena said of the chat's scope (its id, or none).
    pub(crate) fn scoped(&self, id: Option<&str>) {
        if let Ok(mut s) = self.scope.write() {
            *s = id.map(str::to_string);
        }
    }

    /// Sends in the background from now on: at each [`poke`](Self::poke), and again until Arena has it all.
    pub fn start(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let me = Arc::clone(self);
        tokio::spawn(async move { me.run().await })
    }

    async fn run(self: Arc<Self>) {
        let mut wait = Duration::from_millis(500);
        loop {
            match self.push().await {
                Pushed::Done | Pushed::Behind | Pushed::Off => {
                    wait = Duration::from_millis(500);
                    self.idle.notify_waiters();
                    self.poke.notified().await;
                }
                Pushed::Retry(after) => {
                    let after = after.max(wait);
                    wait = (wait * 2).min(RETRY_AT_MOST);
                    self.idle.notify_waiters();
                    tokio::select! {
                        _ = tokio::time::sleep(after) => {}
                        _ = self.poke.notified() => {}
                    }
                }
            }
        }
    }

    /// Sends in the background once the server says it keeps chats ([`Feature::ChatSync`]); what it answered is
    /// kept in `caps_file`. A server without it is left alone, and said so once.
    pub fn start_checked(self: &Arc<Self>, caps_file: std::path::PathBuf) {
        let me = Arc::clone(self);
        tokio::spawn(async move {
            match me.arena.capabilities_kept(&caps_file).await {
                Ok(caps) if caps.has(ca_arena::Feature::ChatSync) => me.run().await,
                Ok(caps) => {
                    if let Ok(mut st) = me.state.lock() {
                        st.last_error = Some(format!(
                            "this Arena does not keep Code Arena's chats ({:?})",
                            caps.state(ca_arena::Feature::ChatSync)
                        ));
                    }
                    me.unsupported.store(true, std::sync::atomic::Ordering::Relaxed);
                    me.idle.notify_waiters();
                }
                // Not reached now: said as a send that failed, then tried as each send would be, from the loop.
                Err(e) => {
                    me.fail(&e);
                    me.idle.notify_waiters();
                    me.run().await
                }
            }
        });
    }

    /// The session kept something new: send it.
    pub fn poke(&self) {
        self.poke.notify_one();
    }

    pub fn set_model(&self, model: &str) {
        if let Ok(mut m) = self.model.lock() {
            *m = model.to_string();
        }
    }

    pub fn session(&self) -> &str {
        &self.session
    }

    /// The Arena it keeps the session with.
    pub fn arena(&self) -> &ArenaClient {
        &self.arena
    }

    /// The chat Arena keeps this session in, made now if it is not yet (the session needs a message first).
    pub async fn ensure_chat(&self) -> Option<String> {
        if let Some(c) = self.chat_id() {
            return Some(c);
        }
        self.flush(Duration::from_secs(10)).await;
        self.chat_id()
    }

    /// Waits at most `limit` for what the session kept to reach Arena (a one-shot run, before it ends). Ratings Arena
    /// refused and that wait their time are not waited for: Arena most likely refuses them again, and the next run
    /// sends them.
    /// Half a second at most when Arena gave no answer just now: one that answers again has it by then, while a
    /// refused connection would take seconds to fail (on Windows).
    pub async fn flush(&self, limit: Duration) -> bool {
        let limit = if self.out_of_reach() { limit.min(FLUSH_UNREACHED) } else { limit };
        let deadline = tokio::time::Instant::now() + limit;
        let failed = self.state.lock().map(|s| s.failed).unwrap_or(0);
        loop {
            if self.pending() == 0 {
                return true;
            }
            // All that is left are refused ratings that wait their time before they are sent again: left for the next
            // run.
            if self.waits_only() {
                return false;
            }
            let idle = self.idle.notified();
            self.poke();
            if tokio::time::timeout_at(deadline, idle).await.is_err() {
                return self.pending() == 0;
            }
            // The web added meanwhile, or Arena is out of reach: the rest goes with the next run.
            if self.state.lock().map(|s| s.behind.is_some() || s.failed > failed).unwrap_or(false) {
                return self.pending() == 0;
            }
        }
    }

    /// Whether all that waits to be sent are refused ratings whose time to be sent again has not come.
    fn waits_only(&self) -> bool {
        let Some(unsent) = self.store.lock().ok().and_then(|s| s.ratings_unsent(&self.session).ok()) else {
            return false;
        };
        let now = Instant::now();
        let waiting = match self.state.lock() {
            Ok(st) => unsent
                .iter()
                .filter_map(|(seq, _, r)| st.refused(*seq, r.as_ref()).filter(|r| r.tries < RATING_TRIES))
                .filter(|r| r.due() > now)
                .count(),
            Err(_) => return false,
        };
        waiting > 0 && waiting == self.pending()
    }

    /// A try got no answer a moment ago and Arena has not answered since: it is out of reach for now.
    pub(crate) fn out_of_reach(&self) -> bool {
        self.arena.silent()
            || self.state.lock().ok().and_then(|s| s.failed_at).is_some_and(|at| at.elapsed() < UNREACHED_FOR)
    }

    /// How many messages Arena does not have yet, the ratings of its answers it lacks counted with them.
    pub fn pending(&self) -> usize {
        if self.unsupported.load(std::sync::atomic::Ordering::Relaxed) {
            return 0;
        }
        let Ok(s) = self.store.lock() else { return 0 };
        if s.chat_link(&self.session).map(|l| l.off).unwrap_or(true) {
            return 0;
        }
        let plan = usize::from(
            s.plan_unsent(&self.session).ok().flatten().is_some()
                && s.chat_link(&self.session).is_ok_and(|l| l.chat.is_some()),
        );
        let unsent = s.ratings_unsent(&self.session).unwrap_or_default();
        let ratings = match self.state.lock() {
            Ok(st) => unsent.iter().filter(|(seq, _, r)| !st.rating_left(*seq, r.as_ref())).count(),
            Err(_) => unsent.len(),
        };
        s.unsent(&self.session, BATCH).map(|v| v.len()).unwrap_or(0) + plan + ratings
    }

    /// What the web added that this session lacks, as the last refused send said (taken by the take-in).
    pub fn take_behind(&self) -> Option<SyncRead> {
        self.state.lock().ok()?.behind.take()
    }

    /// The web added messages a send was refused for: they are taken in at the next take-in (left where they are).
    pub fn behind(&self) -> bool {
        self.state.lock().map(|s| s.behind.is_some()).unwrap_or(false)
    }

    /// Why Arena is not kept up now (out of reach, an error), until a send gets through again.
    pub fn trouble(&self) -> Option<String> {
        if self.unsupported.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        self.state.lock().ok()?.last_error.clone()
    }

    /// Kept here only: the person said so (`/sync off`), or this Arena keeps no chats.
    pub fn kept_here(&self) -> bool {
        self.unsupported.load(std::sync::atomic::Ordering::Relaxed)
            || self.store.lock().ok().and_then(|s| s.chat_link(&self.session).ok()).is_some_and(|l| l.off)
    }

    /// `/sync off` keeps the session here only; `/sync on` sends it again (to a new chat when its own was deleted).
    pub fn set_on(&self, on: bool) {
        if let Ok(s) = self.store.lock() {
            let _ = s.set_chat_off(&self.session, !on);
        }
        if on {
            self.poke();
        }
    }

    /// Where it stands, in words (`/sync`).
    pub fn describe(&self) -> String {
        let link = self.store.lock().ok().and_then(|s| s.chat_link(&self.session).ok()).unwrap_or_default();
        let st = self.state.lock();
        let (sent, err, behind) = st.map(|s| (s.sent, s.last_error.clone(), s.behind.is_some())).unwrap_or_default();
        let pending = self.pending();
        if self.unsupported.load(std::sync::atomic::Ordering::Relaxed) {
            return format!("Kept here only: {}.", err.unwrap_or_default());
        }
        match (&link.chat, link.off) {
            (_, true) => "Kept here only: this session is not sent to Arena (/sync on sends it again).".into(),
            (None, _) => "Not in Arena yet: the chat is made at the first message.".into(),
            (Some(c), false) => {
                let mut line = format!("Kept with the chat {}", self.address_of(c));
                if pending > 0 {
                    line.push_str(&format!("; {pending} message(s) on their way"));
                } else {
                    line.push_str("; Arena has every message");
                }
                if sent > 0 {
                    line.push_str(&format!(" ({sent} sent now)"));
                }
                if behind {
                    line.push_str("; the web added messages, taken in at the next turn");
                }
                line.push_str(if self.streaming() {
                    "; the web's messages come as they are written"
                } else {
                    "; the web chat is asked every few seconds"
                });
                if let Some(e) = err {
                    line.push_str(&format!("; last problem: {e}"));
                }
                line
            }
        }
    }

    /// A try Arena failed. It is out of reach only when it gave no answer (the connection refused, no answer in time,
    /// a name that does not resolve); one that answered with an error of its own (a 500, a 503 while it restarts) is
    /// asked as ever at the next turn's start.
    fn fail(&self, e: &ArenaError) -> Pushed {
        let unreached = matches!(e, ArenaError::Net(_));
        self.failed_try(e.to_string(), Some(unreached.then(std::time::Instant::now)))
    }

    /// A try that failed here (the session's store), not in Arena: whether Arena is in reach is left as it was.
    fn fail_here(&self, words: String) -> Pushed {
        self.failed_try(words, None)
    }

    /// A failed try, counted and kept for `/sync`, and said once until a send gets through. `unreached_at`, when
    /// given, is what Arena's reach is taken to be from now: out of reach since then, or answering.
    fn failed_try(&self, words: String, unreached_at: Option<Option<std::time::Instant>>) -> Pushed {
        let first = self
            .state
            .lock()
            .map(|mut s| {
                s.failed += 1;
                if let Some(at) = unreached_at {
                    s.failed_at = at;
                }
                s.last_error = Some(words.clone());
                !std::mem::replace(&mut s.said_unreachable, true)
            })
            .unwrap_or(false);
        if first {
            (self.notice)(
                true,
                format!("The chat in Arena is not kept up now ({words}); it is sent when Arena answers."),
            );
        }
        Pushed::Retry(Duration::from_secs(1))
    }

    /// Arena answered a read or a hold: it is asked again from now on. Being kept up again is said only once a send
    /// gets through ([`reached`](Self::reached)), so an Arena that answers those and refuses sends is not said to be
    /// back at each turn.
    pub(crate) fn answered(&self) {
        if let Ok(mut s) = self.state.lock() {
            s.failed_at = None;
        }
    }

    /// A send got through: Arena keeps the chat up again.
    fn reached(&self) {
        if let Ok(mut s) = self.state.lock() {
            if s.said_unreachable {
                (self.notice)(false, "Arena is reached again: the chat is kept up.".into());
            }
            s.said_unreachable = false;
            s.failed_at = None;
            s.last_error = None;
        }
    }

    /// The chat Arena keeps this session in, made the first time.
    async fn chat(&self) -> Result<Option<String>, Pushed> {
        self.chat_titled(None).await
    }

    /// The chat, made now when there is none yet, named by `words` (the person's first question, before the session
    /// keeps it): a first turn holds the chat as every other does, so the web queues meanwhile.
    pub(crate) async fn chat_for(&self, words: &str) -> Option<String> {
        if self.unsupported.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        let _one = self.io.lock().await;
        self.chat_titled(Some(words)).await.ok().flatten()
    }

    async fn chat_titled(&self, words: Option<&str>) -> Result<Option<String>, Pushed> {
        let (link, first) = {
            let Ok(s) = self.store.lock() else { return Err(Pushed::Off) };
            let link = s.chat_link(&self.session).map_err(|_| Pushed::Off)?;
            let first = s.unsent(&self.session, 1).ok().and_then(|v| v.into_iter().next());
            (link, first)
        };
        if link.off {
            return Err(Pushed::Off);
        }
        if let Some(c) = link.chat {
            return Ok(Some(c));
        }
        let text = match (&first, words) {
            (Some(f), _) => f.message.content.clone(),
            (None, Some(w)) if !w.trim().is_empty() => w.to_string(),
            _ => return Ok(None),
        };
        if self.held_now().is_some() {
            return Ok(None);
        }
        let title = text.lines().find(|l| !l.trim().is_empty()).map(|l| l.chars().take(80).collect());
        let new = NewChat {
            reference: self.session.clone(),
            place: self.place.clone(),
            model: self.model.lock().ok().map(|m| m.clone()),
            title,
            project: self.project.clone(),
        };
        match self.arena.make_chat(&new).await {
            Ok(made) => {
                self.reached();
                self.scoped(made.scope_id.as_deref());
                self.note_account().await;
                if let Ok(s) = self.store.lock() {
                    let _ = s.link_chat(&self.session, &made.id);
                    if let Some(a) = self.account.lock().ok().and_then(|a| a.clone()) {
                        let _ = s.set_chat_account(&self.session, &a);
                    }
                }
                // Put in its project at once (a draft may go to it before the first send); a send asks again.
                let _ = self.place(&made.id).await;
                Ok(Some(made.id))
            }
            Err(e) => Err(self.fail(&e)),
        }
    }

    /// The chat put in the project it is to be in, unless Arena has it there already: nothing is sent to it until
    /// Arena takes it.
    async fn place(&self, chat: &str) -> Result<(), Pushed> {
        let Some(want) = self.project_on_make.lock().ok().and_then(|p| p.clone()) else { return Ok(()) };
        if self.placed.lock().ok().is_some_and(|p| p.as_deref() == Some(want.as_str())) {
            return Ok(());
        }
        match self.arena.move_chat(chat, Some(&want)).await {
            Ok(()) => {
                if let Ok(mut p) = self.placed.lock() {
                    *p = Some(want);
                }
                Ok(())
            }
            Err(e) => Err(self.fail(&e)),
        }
    }

    /// Sends what Arena lacks, a batch at a time, then the last summary it lacks.
    pub async fn push(&self) -> Pushed {
        let _one = self.io.lock().await;
        // Nothing goes to Arena while the session is held (not even this question).
        if self.held_now().is_none() {
            self.note_account().await;
        }
        if self.state.lock().map(|s| s.behind.is_some()).unwrap_or(false) {
            return Pushed::Behind;
        }
        let chat = match self.chat().await {
            Ok(Some(c)) => c,
            Ok(None) => return Pushed::Done,
            Err(p) => return p,
        };
        if let Err(p) = self.place(&chat).await {
            return p;
        }
        loop {
            let (batch, parent, branch, messages) = {
                let Ok(s) = self.store.lock() else { return Pushed::Off };
                let batch = match s.unsent(&self.session, BATCH) {
                    Ok(b) => b,
                    Err(e) => return self.fail_here(e.to_string()),
                };
                let parent = s.last_sent(&self.session).ok().flatten().map(|(_, a)| a);
                let branch = s.chat_link(&self.session).map(|l| l.branch).unwrap_or(false);
                let model = self.model.lock().map(|m| m.clone()).unwrap_or_default();
                let messages: Vec<_> = batch.iter().map(|m| to_arena(&s, &self.session, m, &model)).collect();
                (batch, parent, branch, messages)
            };
            if batch.is_empty() {
                return match self.push_summary(&chat).await {
                    Pushed::Done => self.push_ratings(&chat).await,
                    other => other,
                };
            }
            match self.arena.append(&chat, parent.as_deref(), branch, &messages, None).await {
                Ok(Append::Done(done)) => {
                    self.reached();
                    let sent: Vec<(i64, String)> = batch.iter().map(|m| m.seq).zip(done.ids).collect();
                    if let Ok(s) = self.store.lock() {
                        let _ = s.mark_sent(&self.session, &sent);
                        let _ = s.set_chat_stamp(&self.session, Some(&done.stamp));
                    }
                    if let Ok(mut st) = self.state.lock() {
                        st.sent += sent.len();
                    }
                    if sent.len() < batch.len() {
                        return Pushed::Retry(Duration::from_secs(1));
                    }
                }
                Ok(Append::Behind(read)) => {
                    self.reached();
                    // Those it had already (sent before, their answer lost) are known by their ref.
                    if let Some(ids) = &read.ids
                        && !ids.is_empty()
                    {
                        let had: Vec<(i64, String)> = batch.iter().map(|m| m.seq).zip(ids.iter().cloned()).collect();
                        if let Ok(s) = self.store.lock() {
                            let _ = s.mark_sent(&self.session, &had);
                        }
                    }
                    if let Ok(mut st) = self.state.lock() {
                        st.behind = Some(*read);
                    }
                    return Pushed::Behind;
                }
                Ok(Append::Answering) => {
                    self.reached();
                    return Pushed::Retry(Duration::from_secs(5));
                }
                Err(e) if chats::gone(&e) => return self.gone(),
                Err(e) => return self.fail(&e),
            }
        }
    }

    /// The goal as it stands, when Arena lacks its latest change.
    async fn push_goal(&self, chat: &str) -> Pushed {
        let unsent = self.store.lock().ok().and_then(|s| s.goals_unsent(&self.session).ok().flatten());
        let Some(json) = unsent else { return Pushed::Done };
        let goals: Option<ca_agent::goal::Goals> = json.as_deref().and_then(|j| serde_json::from_str(j).ok());
        let body = goals.and_then(|g| g.current).map(|g| g.to_arena());
        match self.arena.put_goal(chat, body.as_ref()).await {
            Ok(_) | Err(ca_arena::ArenaError::Status { status: 400, .. }) => {
                if let Ok(s) = self.store.lock() {
                    let _ = s.goals_sent(&self.session, json.as_deref());
                }
                Pushed::Done
            }
            Err(e) if chats::gone(&e) => self.gone(),
            Err(e) => self.fail(&e),
        }
    }

    /// The plan, whole, when Arena lacks its latest change.
    async fn push_plan(&self, chat: &str) -> Pushed {
        let unsent = self.store.lock().ok().and_then(|s| s.plan_unsent(&self.session).ok().flatten());
        let Some(json) = unsent else { return Pushed::Done };
        let plan: Option<ca_tools::plan::Plan> = json.as_deref().and_then(|j| serde_json::from_str(j).ok());
        let body = plan.filter(|p| !p.is_empty()).map(|p| p.to_arena(&self.place));
        match self.arena.put_plan(chat, body.as_ref()).await {
            Ok(_) => {
                if let Ok(s) = self.store.lock() {
                    let _ = s.plan_sent(&self.session, json.as_deref());
                }
                self.push_goal(chat).await
            }
            Err(e) if chats::gone(&e) => self.gone(),
            // Arena refused this plan (its rules): said once, and not sent again until it changes.
            Err(ca_arena::ArenaError::Status { status: 400, message, .. }) => {
                if let Ok(s) = self.store.lock() {
                    let _ = s.plan_sent(&self.session, json.as_deref());
                }
                (self.notice)(true, format!("Arena did not take the plan: {message}"));
                Pushed::Done
            }
            Err(e) => self.fail(&e),
        }
    }

    async fn push_summary(&self, chat: &str) -> Pushed {
        let unsent = self.store.lock().ok().and_then(|s| s.unsent_summary(&self.session).ok().flatten());
        let Some(u) = unsent else { return self.push_plan(chat).await };
        let parent = self.store.lock().ok().and_then(|s| s.last_sent(&self.session).ok().flatten()).map(|(_, a)| a);
        let summary = SyncSummary { up_to: u.up_to.clone(), text: Some(u.text.clone()) };
        match self.arena.append(chat, parent.as_deref(), false, &[], Some(&summary)).await {
            Ok(Append::Done(_)) => {
                if let Ok(s) = self.store.lock() {
                    let _ = s.summary_sent(&self.session, u.through);
                }
                self.push_plan(chat).await
            }
            Ok(Append::Behind(read)) => {
                if let Ok(mut st) = self.state.lock() {
                    st.behind = Some(*read);
                }
                Pushed::Behind
            }
            Ok(Append::Answering) => Pushed::Retry(Duration::from_secs(5)),
            Err(e) if chats::gone(&e) => self.gone(),
            Err(e) => self.fail(&e),
        }
    }

    /// The person's ratings Arena lacks as they are now, each told to its answer there (one taken back is taken back
    /// there), once the answers are in Arena: a rating given while the session was kept here only, or while Arena was
    /// out of reach, goes when it is reached. Each is sent once: it is marked with what was sent, so only a rating
    /// changed since is sent again. One Arena refuses for good (it does not know the answer, or takes no such
    /// rating: 400, 404, 422) is said and not sent again until it changes; any other refusal (the account not allowed
    /// now, a conflict of the moment, Arena's own error) is tried again a few times, a second after the refusal and
    /// twice as long after each next one however often the sync is poked, the ratings after it sent meanwhile, then
    /// said once and left until it changes or the next run. A refused rating is no trouble of the
    /// chat's: the chat is kept up all the same. Arena out of reach is.
    async fn push_ratings(&self, chat: &str) -> Pushed {
        let unsent = match self.store.lock() {
            Ok(s) => s.ratings_unsent(&self.session),
            Err(_) => return Pushed::Off,
        };
        let unsent = match unsent {
            Ok(u) => u,
            Err(e) => return self.fail_here(e.to_string()),
        };
        // The soonest a refused rating may be sent again (none: none waits).
        let mut due: Option<Instant> = None;
        let mut wait = |at: Instant| due = Some(due.map_or(at, |d| d.min(at)));
        for (seq, message, rating) in unsent {
            match self.state.lock().map(|st| st.refused(seq, rating.as_ref())) {
                Ok(Some(r)) if r.tries >= RATING_TRIES => continue,
                Ok(Some(r)) if r.due() > Instant::now() => {
                    wait(r.due());
                    continue;
                }
                _ => {}
            }
            match self.arena.rate(chat, &message, rating.as_ref()).await {
                Ok(()) => self.reached(),
                Err(e) if chats::gone(&e) => return self.gone(),
                // Nothing there to take back, or a rating Arena will never take: done with all the same.
                Err(ca_arena::ArenaError::Status { status: 400 | 404 | 422, message: why, .. }) => {
                    if rating.is_some() {
                        (self.notice)(true, format!("Arena did not take the rating: {why}"));
                    }
                }
                Err(e @ (ca_arena::ArenaError::Refused(_) | ca_arena::ArenaError::Status { .. })) => {
                    let refused = self.state.lock().ok().map(|mut st| {
                        let key = (seq, rating.as_ref().map(|r| r.to_string()));
                        let now = Instant::now();
                        let r = st.rating_refused.entry(key).or_insert(Refused { tries: 0, at: now });
                        (r.tries, r.at) = (r.tries + 1, now);
                        *r
                    });
                    match refused {
                        Some(r) if r.tries < RATING_TRIES => wait(r.due()),
                        _ if rating.is_none() => {}
                        _ => (self.notice)(true, format!("Arena did not take the rating: {e}")),
                    }
                    continue;
                }
                Err(e) => return self.fail(&e),
            }
            // What was refused of this answer before is no longer what Arena has: given again, it is tried again.
            if let Ok(mut st) = self.state.lock() {
                st.rating_refused.retain(|(at, _), _| *at != seq);
            }
            if let Ok(s) = self.store.lock() {
                let _ = s.rating_sent(&self.session, seq, rating.as_ref());
            }
        }
        match due {
            Some(at) => Pushed::Retry(at.saturating_duration_since(Instant::now())),
            None => Pushed::Done,
        }
    }

    /// Which account the key signs in as, asked once (asked again next time when Arena did not answer).
    async fn note_account(&self) {
        if self.account.lock().map(|a| a.is_some()).unwrap_or(true) {
            return;
        }
        if let Ok(me) = self.arena.me().await
            && let Ok(mut a) = self.account.lock()
        {
            *a = Some(me.user_name);
        }
    }

    /// What is said when the session's chat is not found: another account's (made by a key of another person) or
    /// deleted on the web.
    fn gone_words(&self, made_by: Option<&str>, now: Option<&str>) -> String {
        match (made_by, now) {
            (Some(was), Some(is)) if was != is => format!(
                "This session's chat belongs to the Arena account `{was}`, and you are signed in as `{is}`: it is not deleted. \
                 Sign in with that account's key to see it. This session is kept here only (/sync on makes a new chat under `{is}`)."
            ),
            _ => "The chat was deleted in Arena: this session is kept here only (/sync on makes a new one).".into(),
        }
    }

    /// The chat was deleted on the web, or is another account's: this session is kept here only.
    fn gone(&self) -> Pushed {
        let now = self.account.lock().ok().and_then(|a| a.clone());
        let made_by = self.store.lock().ok().and_then(|s| s.chat_account(&self.session).ok().flatten());
        if let Ok(s) = self.store.lock() {
            let _ = s.forget_chat(&self.session);
            let _ = s.set_chat_off(&self.session, true);
        }
        (self.notice)(true, self.gone_words(made_by.as_deref(), now.as_deref()));
        Pushed::Off
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod old_shapes;
