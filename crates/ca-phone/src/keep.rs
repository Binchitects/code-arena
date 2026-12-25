//! The kept copy: one SQLite file, on a thread of its own (`phone-keep`). What must outlive a kill is written here before
//! the step that needs it: Android ends a process without a word. Each call is one transaction: after a kill all of it is
//! there, or none.
//!
//! Two kinds of things are in it. *What the person wrote and nobody else has* (the boxes, the answers under way, the queues
//! of Arena's chats) stays until it is where it belongs. *Copies* (the list, the threads, the search) can be had again: with
//! the switch "Keep nothing on this phone" none is written, the ones not looked at for the longest go when there are more
//! than [`MOST`] bytes, and what is forgotten is in no file after ([`Keep::forget`]).
//!
//! A chat of Arena's that has a session on the computer is kept under the session's name. `names` leads from the chat's own
//! name there, so that whoever still says the old one means the new one.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};

use rusqlite::{Connection, OptionalExtension as _, params};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::{held, list};

/// The tables. A number that is not this one's makes the file anew, as all in it but drafts and answers is a copy: from
/// the first version given out on, a change comes with the step that takes those two along.
const NUMBER: i64 = 2;
const TABLES: &str = "
CREATE TABLE IF NOT EXISTS facts(name TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS drafts(row TEXT PRIMARY KEY, text TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS sending(
  row TEXT NOT NULL, key TEXT NOT NULL, text TEXT NOT NULL, PRIMARY KEY(row, key)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS answers(
  ref TEXT PRIMARY KEY, row TEXT NOT NULL, state TEXT NOT NULL, model TEXT NOT NULL,
  question TEXT NOT NULL, text TEXT NOT NULL, began INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS queues(row TEXT PRIMARY KEY, held TEXT) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS queued(
  row TEXT NOT NULL, place INTEGER NOT NULL, id INTEGER NOT NULL, key TEXT NOT NULL, text TEXT NOT NULL,
  begun INTEGER NOT NULL, PRIMARY KEY(row, place)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS names(was TEXT PRIMARY KEY, row TEXT NOT NULL, source TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS sources(source TEXT PRIMARY KEY, read INTEGER NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS rows(
  source TEXT NOT NULL, id TEXT NOT NULL, row TEXT NOT NULL, updated INTEGER NOT NULL, said TEXT NOT NULL,
  PRIMARY KEY(source, id)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS rows_by_row ON rows(row);
CREATE TABLE IF NOT EXISTS seen(row TEXT PRIMARY KEY, at INTEGER NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS threads(
  row TEXT NOT NULL, side INTEGER NOT NULL, source TEXT NOT NULL, facts TEXT NOT NULL, read INTEGER NOT NULL,
  used INTEGER NOT NULL, whole INTEGER NOT NULL, PRIMARY KEY(row, side)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS messages(
  id INTEGER PRIMARY KEY, row TEXT NOT NULL, seq INTEGER NOT NULL, said TEXT NOT NULL, UNIQUE(row, seq));
CREATE VIRTUAL TABLE IF NOT EXISTS messages_text USING fts5(text);
INSERT INTO messages_text(messages_text, rank) VALUES('secure-delete', 1);
";

/// The kept copy's size: the threads that were not looked at for the longest go first.
pub const MOST: u64 = 100 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum KeepError {
    #[error(transparent)]
    File(#[from] rusqlite::Error),
    #[error("the kept copy is closed")]
    Closed,
    /// Said by nothing here any more; the calls that did are whole.
    #[error("the kept copy does not have this yet")]
    NotYet,
}

type Kept<T> = Result<T, KeepError>;
type Job = Box<dyn FnOnce(&mut Connection) + Send>;

/// The way to the file. Its calls wait for its thread and hold up nobody else.
pub struct Keep {
    jobs: Mutex<Sender<Job>>,
    /// What was forgotten and the list in memory does not know of yet.
    forgotten: Mutex<Vec<Option<String>>>,
}

/// How far an answer through Arena is, as it is on the disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// The question is written and may be on its way.
    Asked,
    /// The question is in Arena, and [`Answer::text`] is what came of the answer.
    Answering,
    /// The answer is whole, and Arena has not said that it has it.
    Answered,
    /// It is whole and stays beside the chat, as somebody wrote there in between.
    Beside,
}

impl Stage {
    const ALL: [(Stage, &'static str); 4] = [
        (Stage::Asked, "asked"),
        (Stage::Answering, "answering"),
        (Stage::Answered, "answered"),
        (Stage::Beside, "beside"),
    ];

    fn name(self) -> &'static str {
        Stage::ALL.iter().find(|(s, _)| *s == self).map_or("", |(_, n)| n)
    }

    fn of(name: &str) -> Stage {
        Stage::ALL.iter().find(|(_, n)| *n == name).map_or(Stage::Asked, |(s, _)| *s)
    }
}

/// A question to a chat of Arena's and its answer, until Arena has both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// The `ref` both are added with: sent twice, they are there once.
    pub reference: String,
    pub row: String,
    pub stage: Stage,
    pub model: String,
    pub question: String,
    pub text: String,
    /// When, by the wall clock.
    pub began: i64,
}

/// A message that waits in the queue of an Arena chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    /// Its number, unique in its row.
    pub id: i64,
    /// The page's name for the words.
    pub key: String,
    pub text: String,
    /// Its turn had begun: after a kill it may be in the chat already.
    pub begun: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Queue {
    /// Why nothing of it begins by itself (`queue.held` of the protocol).
    pub held: Option<String>,
    /// In their order.
    pub items: Vec<Waiting>,
}

/// A page of a kept thread, its messages in the protocol's shape (`phone_thread.messages`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KeptThread {
    pub row: String,
    /// Title, folder, mode, and what its source needs to read on (Arena's stamp).
    pub facts: Value,
    /// The number of the first of `messages`, counted from the thread's beginning; of a thread that is kept by the ids of
    /// its messages ([`Keep::set_page`]) from a place of the copy's own, and `facts.whole` says whether it begins there.
    pub first: i64,
    pub messages: Vec<Value>,
    /// When it was read from its source.
    pub read: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub row: String,
    pub seq: i64,
    pub text: String,
}

impl Keep {
    /// Opens the file on its thread. `fault` is called when a job panicked: the thread has ended then.
    pub fn start(file: PathBuf, fault: impl Fn() + Send + 'static) -> std::io::Result<Keep> {
        let (jobs, todo) = channel();
        std::thread::Builder::new().name("phone-keep".into()).spawn(move || {
            let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&file, &todo)));
            if ran.is_err() {
                fault();
            }
        })?;
        Ok(Keep { jobs: Mutex::new(jobs), forgotten: Mutex::default() })
    }

    /// Runs `job` on the file's thread, after those asked for before it.
    async fn with<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> Kept<T> {
        let (tx, rx) = oneshot::channel();
        let job: Job = Box::new(move |db| {
            let _ = tx.send(job(db));
        });
        held(&self.jobs).send(job).map_err(|_| KeepError::Closed)?;
        Ok(rx.await.map_err(|_| KeepError::Closed)??)
    }

    // ---- small things ----

    /// One small thing kept by its name: a switch, when GitHub was looked at last.
    pub async fn fact(&self, name: &'static str) -> Kept<Option<String>> {
        self.with(move |db| db.query_row("SELECT value FROM facts WHERE name = ?1", [name], |r| r.get(0)).optional())
            .await
    }

    pub async fn set_fact(&self, name: &'static str, value: &str) -> Kept<()> {
        let value = value.to_string();
        self.with(move |db| {
            // "Keep nothing on this phone": what is there goes with the same press.
            let nothing = name == SWITCH && value == "off";
            if nothing {
                drop_aside(db);
            }
            let t = db.transaction()?;
            t.execute("INSERT OR REPLACE INTO facts VALUES(?1, ?2)", params![name, value])?;
            if nothing {
                drop_copies(&t)?;
            }
            t.commit()?;
            if nothing { shrink(db) } else { Ok(()) }
        })
        .await
    }

    // ---- what the person wrote ----

    /// What stands in a row's box.
    pub async fn draft(&self, row: &str) -> Kept<Option<String>> {
        let row = row.to_string();
        self.with(move |db| {
            db.query_row("SELECT text FROM drafts WHERE row = ?1", [now(db, &row)?], |r| r.get(0)).optional()
        })
        .await
    }

    /// An empty text: none.
    pub async fn set_draft(&self, row: &str, text: &str) -> Kept<()> {
        let (row, text) = (row.to_string(), text.to_string());
        self.with(move |db| {
            let row = now(db, &row)?;
            if text.is_empty() {
                return db.execute("DELETE FROM drafts WHERE row = ?1", [row]).map(drop);
            }
            db.execute("INSERT OR REPLACE INTO drafts VALUES(?1, ?2)", params![row, text]).map(drop)
        })
        .await
    }

    /// Words that are on their way to the computer, by the name they are sent under: said before they are sent, so that
    /// after a kill the same words are not sent under another name, and taken twice.
    pub async fn set_sending(&self, row: &str, key: &str, text: &str) -> Kept<()> {
        let (row, key, text) = (row.to_string(), key.to_string(), text.to_string());
        self.with(move |db| {
            db.execute("INSERT OR REPLACE INTO sending VALUES(?1, ?2, ?3)", params![now(db, &row)?, key, text])
                .map(drop)
        })
        .await
    }

    /// Those of a row the computer has not said to have: each key with its words.
    pub async fn sending(&self, row: &str) -> Kept<Vec<(String, String)>> {
        let row = row.to_string();
        self.with(move |db| {
            db.prepare("SELECT key, text FROM sending WHERE row = ?1 ORDER BY key")?
                .query_map([now(db, &row)?], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
        })
        .await
    }

    /// The session has them (`took`, `user`), or did not take them.
    pub async fn drop_sending(&self, key: &str) -> Kept<()> {
        let key = key.to_string();
        self.with(move |db| db.execute("DELETE FROM sending WHERE key = ?1", [key]).map(drop)).await
    }

    /// A row has another name from now on (`phone_list.rows[].was`): what is kept under the old one goes along, and so does
    /// what is still said under it. Words that stand in the new one's box already stay before those that come.
    pub async fn renamed(&self, was: &str, row: &str) -> Kept<()> {
        let (was, row) = (was.to_string(), row.to_string());
        self.with(move |db| {
            let t = db.transaction()?;
            rename(&t, "", &was, &row)?;
            t.commit()
        })
        .await
    }

    // ---- answers through Arena ----

    /// Written before the step that needs it: the question before it is sent, the stage before what comes next.
    pub async fn set_answer(&self, a: Answer) -> Kept<()> {
        self.with(move |db| {
            let row = now(db, &a.row)?;
            db.execute(
                "INSERT OR REPLACE INTO answers VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![a.reference, row, a.stage.name(), a.model, a.question, a.text, a.began],
            )
            .map(drop)
        })
        .await
    }

    /// Every answer Arena has not confirmed, the oldest first.
    pub async fn answers(&self) -> Kept<Vec<Answer>> {
        self.with(|db| {
            db.prepare("SELECT ref, row, state, model, question, text, began FROM answers ORDER BY began, ref")?
                .query_map([], |r| {
                    Ok(Answer {
                        reference: r.get(0)?,
                        row: r.get(1)?,
                        stage: Stage::of(&r.get::<_, String>(2)?),
                        model: r.get(3)?,
                        question: r.get(4)?,
                        text: r.get(5)?,
                        began: r.get(6)?,
                    })
                })?
                .collect()
        })
        .await
    }

    /// Arena has it, or the person does not want it any more.
    pub async fn drop_answer(&self, reference: &str) -> Kept<()> {
        let reference = reference.to_string();
        self.with(move |db| db.execute("DELETE FROM answers WHERE ref = ?1", [reference]).map(drop)).await
    }

    // ---- the queue of an Arena chat ----

    pub async fn queue(&self, row: &str) -> Kept<Queue> {
        let row = row.to_string();
        self.with(move |db| {
            let row = now(db, &row)?;
            let held =
                db.query_row("SELECT held FROM queues WHERE row = ?1", [&row], |r| r.get(0)).optional()?.flatten();
            let items = db
                .prepare("SELECT id, key, text, begun FROM queued WHERE row = ?1 ORDER BY place")?
                .query_map([&row], |r| {
                    Ok(Waiting { id: r.get(0)?, key: r.get(1)?, text: r.get(2)?, begun: r.get(3)? })
                })?
                .collect::<rusqlite::Result<_>>()?;
            Ok(Queue { held, items })
        })
        .await
    }

    /// The queue as it is from now on, whole.
    pub async fn set_queue(&self, row: &str, queue: Queue) -> Kept<()> {
        let row = row.to_string();
        self.with(move |db| {
            let t = db.transaction()?;
            let row = now(&t, &row)?;
            t.execute("DELETE FROM queues WHERE row = ?1", [&row])?;
            t.execute("DELETE FROM queued WHERE row = ?1", [&row])?;
            if queue.held.is_some() {
                t.execute("INSERT INTO queues VALUES(?1, ?2)", params![row, queue.held])?;
            }
            for (place, w) in (0i64..).zip(&queue.items) {
                let values = params![row, place, w.id, w.key, w.text, w.begun];
                t.execute("INSERT INTO queued VALUES(?1, ?2, ?3, ?4, ?5, ?6)", values)?;
            }
            t.commit()
        })
        .await
    }

    /// Every row with a queue: after a start each of them is held (`left`).
    pub async fn queues(&self) -> Kept<Vec<String>> {
        self.with(|db| {
            db.prepare("SELECT DISTINCT row FROM queued ORDER BY row")?.query_map([], |r| r.get(0))?.collect()
        })
        .await
    }

    // ---- the list ----

    /// The last rows a source told: a computer's id in hex digits, or `arena`.
    pub async fn rows(&self, source: &str) -> Kept<Vec<Value>> {
        let source = source.to_string();
        self.with(move |db| {
            let said: Vec<String> = db
                .prepare_cached("SELECT said FROM rows WHERE source = ?1 ORDER BY updated DESC, id")?
                .query_map([source], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(said.iter().filter_map(|s| serde_json::from_str(s).ok()).collect())
        })
        .await
    }

    /// Rows of a source that are new or changed, and the ids of those that are no more. `anew`: they are all of them.
    ///
    /// What is kept under a chat's own name goes to the name of the session that a computer's row says it has, in the
    /// same writing: after a kill it is under the one or the other, and never lost between them.
    pub async fn set_rows(&self, source: &str, anew: bool, rows: Vec<Value>, gone: Vec<String>) -> Kept<()> {
        let source = source.to_string();
        self.with(move |db| {
            let t = db.transaction()?;
            let keeping = keeping(&t)?;
            let mut ids = HashSet::new();
            for said in &rows {
                let Some(id) = said["id"].as_str() else { continue };
                ids.insert(id);
                let row = list::name_of(&source, said);
                if let Some(chat) = list::chat_of(&source, said) {
                    let chat = list::row_of_chat(chat);
                    // One that has a name already keeps it: `joined` says when it is another one's.
                    if now(&t, &chat)? == chat {
                        rename(&t, &source, &chat, &row)?;
                    }
                }
                if keeping {
                    t.prepare_cached("INSERT OR REPLACE INTO rows VALUES(?1, ?2, ?3, ?4, ?5)")?.execute(params![
                        source,
                        id,
                        row,
                        said["updated"].as_i64().unwrap_or(0),
                        said.to_string()
                    ])?;
                }
            }
            let mut gone = gone;
            if anew {
                let mut there = t.prepare_cached("SELECT id FROM rows WHERE source = ?1")?;
                let there = there.query_map([&source], |r| r.get::<_, String>(0))?;
                for id in there {
                    let id = id?;
                    if !ids.contains(id.as_str()) {
                        gone.push(id);
                    }
                }
            }
            for id in gone {
                let row = t
                    .query_row("SELECT row FROM rows WHERE source = ?1 AND id = ?2", params![source, id], |r| {
                        r.get::<_, String>(0)
                    })
                    .optional()?;
                let Some(row) = row else { continue };
                // The copy of what is not there any more goes too. What the person wrote for it stays.
                if source == ARENA {
                    drop_copy(&t, &now(&t, &row)?, Side::Places)?;
                } else {
                    drop_copy(&t, &row, Side::Turns)?;
                    // The session is gone, its chat in Arena is not.
                    unname(&t, "row = ?1", &row)?;
                }
                t.execute("DELETE FROM rows WHERE source = ?1 AND id = ?2", params![source, id])?;
            }
            t.commit()
        })
        .await
    }

    /// Which session's row each chat is shown in, for the chats of one computer.
    pub async fn names(&self, source: &str) -> Kept<Vec<(String, String)>> {
        let source = source.to_string();
        self.with(move |db| {
            db.prepare("SELECT was, row FROM names WHERE source = ?1")?
                .query_map([source], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
        })
        .await
    }

    /// The chats with the row each is shown in from now on, where that is another than it was. The chats another computer
    /// had a session of have their own names again: one computer is shown at a time.
    pub async fn joined(&self, source: &str, names: Vec<(String, String)>) -> Kept<()> {
        let source = source.to_string();
        self.with(move |db| {
            let t = db.transaction()?;
            unname(&t, "source NOT IN (?1, '')", &source)?;
            for (chat, row) in &names {
                rename(&t, &source, chat, row)?;
            }
            t.commit()
        })
        .await
    }

    /// The sources there are rows of, each with when it was read last.
    pub async fn sources(&self) -> Kept<Vec<(String, i64)>> {
        self.with(|db| {
            db.prepare("SELECT source, read FROM sources ORDER BY source")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
        })
        .await
    }

    /// A source was read at `read`, by this phone's clock.
    pub async fn set_read(&self, source: &str, read: i64) -> Kept<()> {
        let source = source.to_string();
        self.with(move |db| {
            if keeping(db)? {
                db.execute("INSERT OR REPLACE INTO sources VALUES(?1, ?2)", params![source, read])?;
            }
            Ok(())
        })
        .await
    }

    /// The rows that failed and were looked at, each with the time of the failure that was.
    pub async fn seen(&self) -> Kept<Vec<(String, i64)>> {
        self.with(|db| db.prepare("SELECT row, at FROM seen")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
            .await
    }

    pub async fn set_seen(&self, row: &str, at: i64) -> Kept<()> {
        let row = row.to_string();
        self.with(move |db| {
            if keeping(db)? {
                db.execute("INSERT OR REPLACE INTO seen VALUES(?1, ?2)", params![row, at])?;
            }
            Ok(())
        })
        .await
    }

    // ---- threads ----

    /// At most `most` messages of a kept thread that come before number `before`; without it the last ones. Of what
    /// [`Keep::set_thread`] was given, which Arena's chats are kept by; what the computer told is [`Keep::turns`]'s.
    pub async fn thread(&self, row: &str, before: Option<i64>, most: usize) -> Kept<Option<KeptThread>> {
        let row = row.to_string();
        self.with(move |db| {
            let row = now(db, &row)?;
            let Some(head) = head(db, &row, Side::Places)? else { return Ok(None) };
            let mut found: Vec<(i64, String)> = db
                .prepare_cached(
                    "SELECT seq, said FROM messages WHERE row = ?1 AND seq < ?2 ORDER BY seq DESC LIMIT ?3",
                )?
                .query_map(params![row, before.map_or(SPAN, |b| b.min(SPAN)), most as i64], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            found.reverse();
            Ok(Some(KeptThread {
                row,
                facts: head.facts,
                first: found.first().map_or(before.unwrap_or(0), |(seq, _)| *seq),
                messages: found.iter().filter_map(|(_, s)| serde_json::from_str(s).ok()).collect(),
                read: head.read,
            }))
        })
        .await
    }

    /// A page that was read, put to what is kept of the thread and into the search. What is kept has no hole: a page that
    /// does not reach what was there takes its place, and so does one that is of another branch of the chat.
    pub async fn set_thread(&self, page: KeptThread) -> Kept<()> {
        self.with(move |db| {
            let end = page.first.saturating_add(page.messages.len() as i64);
            if page.first < 0 || end > SPAN || !keeping(db)? {
                return Ok(());
            }
            let t = db.transaction()?;
            let row = now(&t, &page.row)?;
            if !page.messages.is_empty() {
                let mut from = page.first;
                let mut to = end;
                let id = |said: &Value| said["arena"].as_str().map(str::to_string);
                // The first message that is another than the one kept at its place.
                let other: Option<i64> = t
                    .prepare_cached(
                        "SELECT seq, said FROM messages WHERE row = ?1 AND seq >= ?2 AND seq < ?3 ORDER BY seq",
                    )?
                    .query_map(params![row, page.first, end], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?
                    .into_iter()
                    .find(|(seq, was)| {
                        let was = serde_json::from_str(was).ok().and_then(|v| id(&v));
                        let is = usize::try_from(seq - page.first).ok().and_then(|n| id(page.messages.get(n)?));
                        was.is_some() && is.is_some() && was != is
                    })
                    .map(|(seq, _)| seq);
                let there = |seq: i64| -> rusqlite::Result<bool> {
                    t.prepare_cached("SELECT 1 FROM messages WHERE row = ?1 AND seq = ?2")?.exists(params![row, seq])
                };
                if other.is_some() || !there(end)? {
                    to = SPAN;
                }
                // Another from its first message on: the two branches part before the page, and nobody knows where.
                if other == Some(page.first) || page.first > 0 && !there(page.first - 1)? {
                    from = 0;
                }
                drop_messages(&t, &row, from, to)?;
                put_messages(&t, &row, (page.first..).zip(&page.messages))?;
            }
            let first: Option<i64> =
                t.query_row("SELECT min(seq) FROM messages WHERE row = ?1 AND seq < ?2", params![row, SPAN], |r| {
                    r.get(0)
                })?;
            let head =
                Head { source: ARENA.into(), facts: page.facts, read: page.read, whole: first.unwrap_or(0) == 0 };
            set_head(&t, &row, Side::Places, &head)?;
            t.commit()?;
            prune(db, MOST)
        })
        .await
    }

    /// A page of a chat as Arena gave it, put to what is kept by Arena's ids of its messages: a page folds calls and
    /// their results into one message, so its places in the chat are not known. Read by [`Keep::thread`]. `before`: the
    /// message the page ends before; none: it is the chat's last. `begins`: the chat has nothing before it.
    ///
    /// Messages without an id are this phone's own, and not kept as Arena's. As with [`Keep::set_thread`] there is no hole
    /// and only one branch: what is older stays when the page's first message is kept in its very place.
    pub async fn set_page(
        &self,
        row: &str,
        before: Option<&str>,
        begins: bool,
        facts: Value,
        messages: Vec<Value>,
        read: i64,
    ) -> Kept<()> {
        let (row, before) = (row.to_string(), before.map(str::to_string));
        self.with(move |db| {
            let id = |said: &Value| said["arena"].as_str().filter(|id| !id.is_empty()).map(str::to_string);
            let (ids, messages): (Vec<String>, Vec<Value>) =
                messages.into_iter().filter_map(|m| Some((id(&m)?, m))).unzip();
            let Some(begin) = ids.first() else { return Ok(()) };
            if !keeping(db)? {
                return Ok(());
            }
            let t = db.transaction()?;
            let row = now(&t, &row)?;
            let kept: HashMap<String, i64> = t
                .prepare_cached("SELECT seq, said FROM messages WHERE row = ?1 AND seq < ?2")?
                .query_map(params![row, SPAN], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
                .collect::<Sql<Vec<_>>>()?
                .into_iter()
                .filter_map(|(seq, said)| Some((id(&serde_json::from_str(&said).ok()?)?, seq)))
                .collect();
            let (first, end) = match &before {
                Some(id) => {
                    // What it ends before is not kept (any more): nothing it could be put to.
                    let Some(at) = kept.get(id) else { return Ok(()) };
                    (at - ids.len() as i64, *at)
                }
                None => {
                    let shared = (0i64..).zip(&ids).find_map(|(n, id)| Some(kept.get(id)? - n));
                    (shared.unwrap_or(MIDDLE), SPAN)
                }
            };
            if first < 0 || first + ids.len() as i64 > SPAN {
                return Ok(());
            }
            let goes_on = kept.get(begin) == Some(&first);
            drop_messages(&t, &row, if goes_on { first } else { 0 }, end)?;
            put_messages(&t, &row, (first..).zip(&messages))?;
            let was = head(&t, &row, Side::Places)?;
            let whole = begins || goes_on && was.as_ref().is_some_and(|h| h.whole);
            // As old as its end is: an older part that is read later makes it no newer.
            let (mut facts, read) = match was.filter(|_| before.is_some()) {
                Some(h) => (h.facts, h.read),
                None => (facts, read),
            };
            facts["whole"] = json!(whole);
            set_head(&t, &row, Side::Places, &Head { source: ARENA.into(), facts, read, whole })?;
            t.commit()?;
            prune(db, MOST)
        })
        .await
    }

    /// The last `most` turns kept of what the computer told of a session, or those before turn `before`.
    pub async fn turns(&self, row: &str, before: Option<i64>, most: usize) -> Kept<Option<Turns>> {
        let row = row.to_string();
        self.with(move |db| {
            let row = now(db, &row)?;
            let Some(head) = head(db, &row, Side::Turns)? else { return Ok(None) };
            let end = before.map_or(i64::MAX, |b| place(b, 0));
            let turns: Vec<i64> = db
                .prepare_cached(
                    "SELECT DISTINCT seq / ?1 - 1 FROM messages WHERE row = ?2 AND seq >= ?1 AND seq < ?3
                     ORDER BY 1 DESC LIMIT ?4",
                )?
                .query_map(params![SPAN, row, end, most as i64], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let first = turns.last().copied();
            let said: Vec<String> = db
                .prepare_cached("SELECT said FROM messages WHERE row = ?1 AND seq >= ?2 AND seq < ?3 ORDER BY seq")?
                .query_map(params![row, first.map_or(end, |f| place(f, 0)), end], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let earliest: Option<i64> =
                db.query_row("SELECT min(seq) FROM messages WHERE row = ?1 AND seq >= ?2", params![row, SPAN], |r| {
                    r.get(0)
                })?;
            let begins = first.is_none_or(|f| earliest.is_some_and(|e| e >= place(f, 0)));
            Ok(Some(Turns {
                source: head.source,
                facts: head.facts,
                messages: said.iter().filter_map(|s| serde_json::from_str(s).ok()).collect(),
                first,
                whole: head.whole && begins,
                read: head.read,
            }))
        })
        .await
    }

    /// A page of the computer's, its messages numbered by their turns: read twice it is there once. `before`: as it was
    /// asked for; none: it is the thread's last, and what is kept from its first turn on is taken away for it.
    pub async fn set_turns(&self, row: &str, before: Option<i64>, page: Turns) -> Kept<()> {
        let row = row.to_string();
        self.with(move |db| {
            if !keeping(db)? {
                return Ok(());
            }
            let t = db.transaction()?;
            let row = now(&t, &row)?;
            let mut turn = page.first.unwrap_or(0);
            let mut nth = 0;
            let mut numbered = Vec::with_capacity(page.messages.len());
            for said in &page.messages {
                let of = said["turn"].as_i64().map_or(turn, |n| n.clamp(turn, 1 << 40));
                nth = if of == turn { nth } else { 0 };
                turn = of;
                numbered.push((place(turn, nth), said));
                nth += 1;
            }
            let from = numbered.first().map_or(SPAN, |(seq, _)| seq - seq % SPAN);
            let to = match before {
                None => i64::MAX,
                // Of a page in the middle there is only something to keep when what follows it is kept.
                Some(b) if !meets(&t, &row, b)? => return Ok(()),
                Some(b) => place(b, 0),
            };
            // What is older is of the same branch only when the page's first turn is kept with the same words; the numbers
            // alone go on without a hole in a session that was taken back, too.
            let said_in = |all: &mut dyn Iterator<Item = &Value>| -> Vec<(String, String)> {
                let text = |v: &Value| v.as_str().unwrap_or("").to_string();
                all.map(|m| (text(&m["role"]), text(&m["text"]))).collect()
            };
            let was: Vec<Value> = t
                .prepare_cached("SELECT said FROM messages WHERE row = ?1 AND seq >= ?2 AND seq < ?3 ORDER BY seq")?
                .query_map(params![row, from, from + SPAN], |r| r.get::<_, String>(0))?
                .filter_map(|s| s.ok().and_then(|s| serde_json::from_str(&s).ok()))
                .collect();
            let mut is = numbered.iter().take_while(|(seq, _)| *seq < from + SPAN).map(|(_, m)| *m);
            let same = !was.is_empty() && said_in(&mut was.iter()) == said_in(&mut is);
            drop_messages(&t, &row, if same { from } else { SPAN }, to)?;
            let older: bool = t.query_row(
                "SELECT EXISTS(SELECT 1 FROM messages WHERE row = ?1 AND seq >= ?2 AND seq < ?3)",
                params![row, SPAN, from],
                |r| r.get(0),
            )?;
            put_messages(&t, &row, numbered.into_iter())?;
            let was = head(&t, &row, Side::Turns)?;
            let whole = if older { was.as_ref().is_some_and(|h| h.whole) } else { page.whole };
            // The facts and the time are the last page's: an older one that is read later knows no more of the session, and
            // the copy's end is no newer by it.
            let (facts, read) = match was {
                Some(h) if before.is_some() => (h.facts, h.read),
                _ => (page.facts, page.read),
            };
            set_head(&t, &row, Side::Turns, &Head { source: page.source, facts, read, whole })?;
            t.commit()?;
            prune(db, MOST)
        })
        .await
    }

    /// When each copy of a thread was read: the computer's turns, and Arena's places.
    pub async fn copies(&self, row: &str) -> Kept<(Option<i64>, Option<i64>)> {
        let row = row.to_string();
        self.with(move |db| {
            let row = now(db, &row)?;
            Ok((head(db, &row, Side::Turns)?.map(|h| h.read), head(db, &row, Side::Places)?.map(|h| h.read)))
        })
        .await
    }

    /// The person looked at a thread: it goes last when room is made.
    pub async fn looked(&self, row: &str, at: i64) -> Kept<()> {
        let row = row.to_string();
        self.with(move |db| {
            let row = now(db, &row)?;
            db.execute("UPDATE threads SET used = max(used, ?2) WHERE row = ?1", params![row, at]).map(drop)
        })
        .await
    }

    /// The kept messages these words are in, best first, from hit number `after` on: [`FOUND`] at most.
    pub async fn find(&self, words: &str, after: usize) -> Kept<Vec<Hit>> {
        Ok(self.search(words, after, None).await?.into_iter().map(|f| f.hit).collect())
    }

    /// As [`Keep::find`], of the threads of the sources `of` alone, each with what is kept of its thread's head. Of a chat
    /// kept from both sides the copy read last is looked in.
    pub async fn search(&self, words: &str, after: usize, of: Option<Vec<String>>) -> Kept<Vec<Found>> {
        let Some(query) = query(words) else { return Ok(Vec::new()) };
        self.with(move |db| {
            let of = of.map(|of| json!(of).to_string());
            db.prepare_cached(
                "SELECT m.row, m.seq, snippet(messages_text, 0, '', '', '…', 24), t.facts, t.read
                 FROM messages_text
                 JOIN messages m ON m.id = messages_text.rowid
                 JOIN threads t ON t.row = m.row AND t.side = (m.seq >= ?1)
                 WHERE messages_text MATCH ?2
                   AND (?3 IS NULL OR t.source IN (SELECT value FROM json_each(?3)))
                   AND NOT EXISTS(SELECT 1 FROM threads o WHERE o.row = t.row AND (o.read, o.side) > (t.read, t.side))
                 ORDER BY rank, m.id LIMIT ?4 OFFSET ?5",
            )?
            .query_map(params![SPAN, query, of, FOUND as i64, after as i64], |r| {
                Ok(Found {
                    hit: Hit { row: r.get(0)?, seq: r.get(1)?, text: r.get(2)? },
                    facts: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
                    read: r.get(4)?,
                })
            })?
            .collect()
        })
        .await
    }

    /// The threads not looked at for the longest taken out until the copy is no larger than `most`. What the person
    /// wrote is never taken for room.
    pub async fn prune(&self, most: u64) -> Kept<()> {
        self.with(move |db| prune(db, most)).await
    }

    /// Everything of one source taken out ("Forget"); none: everything there is but the switches. No file holds a word of
    /// it after. `list::forget` does this and takes it off the screen.
    ///
    /// A computer: what is of a chat of Arena's (an answer it does not have yet, its queue, its box) goes back to the
    /// chat's own name. Arena: the answers under way and the queues go too, as nobody could send them any more.
    pub async fn forget(&self, source: Option<&str>) -> Kept<()> {
        let source = source.map(str::to_string);
        let what = source.clone();
        self.with(move |db| {
            drop_aside(db);
            let t = db.transaction()?;
            match source.as_deref() {
                None => {
                    for table in ["drafts", "sending", "answers", "queues", "queued", "names"] {
                        t.execute(&format!("DELETE FROM {table}"), [])?;
                    }
                    t.execute("DELETE FROM facts WHERE name NOT IN (?1, 'newer')", [SWITCH])?;
                    drop_copies(&t)?;
                }
                Some(ARENA) => {
                    for table in ["answers", "queues", "queued"] {
                        t.execute(&format!("DELETE FROM {table}"), [])?;
                    }
                    t.execute("DELETE FROM drafts WHERE row LIKE 'c:%'", [])?;
                    t.execute("DELETE FROM seen WHERE row LIKE 'c:%'", [])?;
                    drop_source(&t, ARENA)?;
                }
                Some(computer) => {
                    unname(&t, "source IN (?1, '')", computer)?;
                    for table in ["drafts", "sending", "seen"] {
                        t.execute(
                            &format!(
                                "DELETE FROM {table} WHERE (row LIKE 's:%' OR row LIKE 'j:%') AND NOT EXISTS(
                                   SELECT 1 FROM rows r WHERE r.row = {table}.row AND r.source <> ?1)"
                            ),
                            [computer],
                        )?;
                    }
                    t.execute("DELETE FROM facts WHERE name = 'computer' AND value = ?1", [computer])?;
                    drop_source(&t, computer)?;
                }
            }
            t.commit()?;
            shrink(db)
        })
        .await?;
        held(&self.forgotten).push(what);
        Ok(())
    }

    /// What was forgotten since this was asked last.
    pub(crate) fn forgotten(&self) -> Vec<Option<String>> {
        std::mem::take(&mut held(&self.forgotten))
    }
}

/// A computer's copy of a thread, by turns, as it told a page of it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Turns {
    /// The computer, by its id.
    pub source: String,
    /// Title, folder, mode, and `updated`: the time its row had when it was read.
    pub facts: Value,
    pub messages: Vec<Value>,
    /// The turn it begins with.
    pub first: Option<i64>,
    /// The thread has nothing before it.
    pub whole: bool,
    pub read: i64,
}

/// A [`Hit`] with the head of its thread.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub hit: Hit,
    pub facts: Value,
    pub read: i64,
}

/// The source that is no computer.
pub const ARENA: &str = "arena";
/// The switch "Keep nothing on this phone": the fact is `off` then. It is on unless it says so.
pub const SWITCH: &str = "keep";
/// How many hits one search gives.
pub const FOUND: usize = 100;

/// Where the numbers of the messages by turns begin. A message has its place in the chat for its number when Arena's
/// chats are kept, and `(turn + 1) * SPAN` and its place in the turn when the computer told it, so the two never meet, and
/// neither does one turn's with the next one's.
const SPAN: i64 = 1 << 20;
/// Where the copy of a chat begins that is kept by its messages' ids: there is room before it for what is older.
const MIDDLE: i64 = SPAN / 2;

/// The number of message `nth` of turn `turn`.
fn place(turn: i64, nth: i64) -> i64 {
    (turn.clamp(0, 1 << 41) + 1) * SPAN + nth.min(SPAN - 1)
}

/// The turn a message is of; none: it has its place in the chat for its number.
pub fn turn_of(seq: i64) -> Option<i64> {
    (seq >= SPAN).then(|| seq / SPAN - 1)
}

/// Which copy of a thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Places = 0,
    Turns = 1,
}

struct Head {
    source: String,
    facts: Value,
    read: i64,
    whole: bool,
}

type Sql<T> = rusqlite::Result<T>;

fn keeping(db: &Connection) -> Sql<bool> {
    let off: Option<String> =
        db.query_row("SELECT value FROM facts WHERE name = ?1", [SWITCH], |r| r.get(0)).optional()?;
    Ok(off.as_deref() != Some("off"))
}

/// The name a row has now: a chat's own leads to its session's, for who still has the old one in hand.
fn now(db: &Connection, row: &str) -> Sql<String> {
    if !row.starts_with("c:") {
        return Ok(row.into());
    }
    let to = db.prepare_cached("SELECT row FROM names WHERE was = ?1")?.query_row([row], |r| r.get(0)).optional()?;
    Ok(to.unwrap_or_else(|| row.into()))
}

fn head(db: &Connection, row: &str, side: Side) -> Sql<Option<Head>> {
    db.prepare_cached("SELECT source, facts, read, whole FROM threads WHERE row = ?1 AND side = ?2")?
        .query_row(params![row, side as i64], |r| {
            Ok(Head {
                source: r.get(0)?,
                facts: serde_json::from_str(&r.get::<_, String>(1)?).unwrap_or_default(),
                read: r.get(2)?,
                whole: r.get(3)?,
            })
        })
        .optional()
}

fn set_head(db: &Connection, row: &str, side: Side, h: &Head) -> Sql<()> {
    db.prepare_cached(
        "INSERT INTO threads VALUES(?1, ?2, ?3, ?4, ?5, ?5, ?6) ON CONFLICT(row, side) DO UPDATE SET
         source = ?3, facts = ?4, read = ?5, used = max(used, ?5), whole = ?6",
    )?
    .execute(params![row, side as i64, h.source, h.facts.to_string(), h.read, h.whole])
    .map(drop)
}

/// Whether the turns that are kept reach back to turn `turn`, and on from there.
fn meets(db: &Connection, row: &str, turn: i64) -> Sql<bool> {
    let ends: Option<(i64, i64)> = db
        .prepare_cached("SELECT min(seq), max(seq) FROM messages WHERE row = ?1 AND seq >= ?2")?
        .query_row(params![row, SPAN], |r| Ok(r.get::<_, Option<i64>>(0)?.zip(r.get(1)?)))?;
    Ok(ends.is_some_and(|(first, last)| first < place(turn + 1, 0) && last >= place(turn, 0)))
}

fn put_messages<'a>(db: &Connection, row: &str, messages: impl Iterator<Item = (i64, &'a Value)>) -> Sql<()> {
    let mut put = db.prepare_cached("INSERT INTO messages(row, seq, said) VALUES(?1, ?2, ?3)")?;
    let mut text = db.prepare_cached("INSERT INTO messages_text(rowid, text) VALUES(?1, ?2)")?;
    for (seq, said) in messages {
        let id = put.insert(params![row, seq, said.to_string()])?;
        // What a person looks for is what was said, not a call's output nor Code Arena's own notes.
        let of = matches!(said["role"].as_str(), Some("user" | "assistant")) && said["note"] != true;
        let words = said["typed"].as_str().or(said["text"].as_str()).unwrap_or("");
        if of && !words.is_empty() {
            text.execute(params![id, words])?;
        }
    }
    Ok(())
}

/// The messages numbered `from` to before `to`, with their words in the search.
fn drop_messages(db: &Connection, row: &str, from: i64, to: i64) -> Sql<()> {
    db.prepare_cached(
        "DELETE FROM messages_text WHERE rowid IN (SELECT id FROM messages WHERE row = ?1 AND seq >= ?2 AND seq < ?3)",
    )?
    .execute(params![row, from, to])?;
    db.prepare_cached("DELETE FROM messages WHERE row = ?1 AND seq >= ?2 AND seq < ?3")?
        .execute(params![row, from, to])
        .map(drop)
}

fn drop_copy(db: &Connection, row: &str, side: Side) -> Sql<()> {
    let (from, to) = if side == Side::Places { (0, SPAN) } else { (SPAN, i64::MAX) };
    drop_messages(db, row, from, to)?;
    db.execute("DELETE FROM threads WHERE row = ?1 AND side = ?2", params![row, side as i64]).map(drop)
}

/// The list, the threads and the search of one source.
fn drop_source(db: &Connection, source: &str) -> Sql<()> {
    let threads: Vec<(String, bool)> = db
        .prepare("SELECT row, side FROM threads WHERE source = ?1")?
        .query_map([source], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Sql<_>>()?;
    for (row, turns) in threads {
        drop_copy(db, &row, if turns { Side::Turns } else { Side::Places })?;
    }
    db.execute("DELETE FROM rows WHERE source = ?1", [source])?;
    db.execute("DELETE FROM sources WHERE source = ?1", [source]).map(drop)
}

/// The list, the threads and the search of every source.
fn drop_copies(db: &Connection) -> Sql<()> {
    for table in ["messages_text", "messages", "threads", "rows", "sources", "seen"] {
        db.execute(&format!("DELETE FROM {table}"), [])?;
    }
    Ok(())
}

/// A row has another name from now on, and whoever still says the old one means the new one.
fn rename(db: &Connection, source: &str, was: &str, row: &str) -> Sql<()> {
    let known = now(db, was)?;
    if known == row {
        return Ok(());
    }
    db.execute("INSERT OR REPLACE INTO names VALUES(?1, ?2, ?3)", params![was, row, source])?;
    if known == was {
        carry_box(db, was, row)?;
    }
    // Of another session of the same chat only what is the chat's goes along: its box is its own.
    carry_chat(db, &known, row)
}

/// The names of `which` (a condition on ?1) are no more, and what is of their chats has the chat's own name again.
fn unname(db: &Connection, which: &str, value: &str) -> Sql<()> {
    let names: Vec<(String, String)> = db
        .prepare(&format!("SELECT was, row FROM names WHERE {which}"))?
        .query_map([value], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Sql<_>>()?;
    for (chat, row) in names {
        db.execute("DELETE FROM names WHERE was = ?1", [&chat])?;
        carry_box(db, &row, &chat)?;
        carry_chat(db, &row, &chat)?;
    }
    Ok(())
}

/// What stands in the box. Words that stand under the new name already stay, and the others come after them.
fn carry_box(db: &Connection, was: &str, row: &str) -> Sql<()> {
    db.execute(
        "INSERT INTO drafts SELECT ?1, text FROM drafts WHERE row = ?2
         ON CONFLICT(row) DO UPDATE SET text = drafts.text || char(10, 10) || excluded.text WHERE text <> excluded.text",
        params![row, was],
    )?;
    db.execute("DELETE FROM drafts WHERE row = ?1", [was]).map(drop)
}

/// What is of a chat of Arena's: the answers under way, the queue, the copy of what Arena told.
fn carry_chat(db: &Connection, was: &str, row: &str) -> Sql<()> {
    let both = params![row, was];
    db.execute("UPDATE answers SET row = ?1 WHERE row = ?2", both)?;
    // The waiting ones of the old name come after those of the new one, with numbers that are free there.
    let (place, id): (i64, i64) = db.query_row(
        "SELECT coalesce(max(place) + 1, 0), coalesce(max(id) + 1, 0) FROM queued WHERE row = ?1",
        [row],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    db.execute(
        "UPDATE queued SET row = ?1, place = place + ?3, id = id + ?4 WHERE row = ?2",
        params![row, was, place, id],
    )?;
    db.execute("UPDATE OR IGNORE queues SET row = ?1 WHERE row = ?2", both)?;
    db.execute("DELETE FROM queues WHERE row = ?1", [was])?;
    if head(db, row, Side::Places)?.is_some() {
        return drop_copy(db, was, Side::Places);
    }
    db.execute("UPDATE messages SET row = ?1 WHERE row = ?2 AND seq < ?3", params![row, was, SPAN])?;
    db.execute("UPDATE threads SET row = ?1 WHERE row = ?2 AND side = 0", both).map(drop)
}

/// The search's language would read some of the person's signs as its own, so each word goes between quotes. It may go on:
/// `coup` finds a coupon. None: there is no letter or digit to look for.
fn query(words: &str) -> Option<String> {
    let words: Vec<String> = words
        .split_whitespace()
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .map(|w| format!("\"{}\"*", w.replace('"', "\"\"").replace('\0', "")))
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// What is in use of the file, without the room that was given back within it.
fn size(db: &Connection) -> Sql<u64> {
    let of = |name: &str| db.pragma_query_value(None, name, |r| r.get::<_, i64>(0));
    Ok(((of("page_count")? - of("freelist_count")?) * of("page_size")?).unsigned_abs())
}

fn prune(db: &mut Connection, most: u64) -> Sql<()> {
    let mut any = false;
    while size(db)? > most {
        let oldest: Option<String> = db
            .query_row("SELECT row FROM threads GROUP BY row ORDER BY max(used), row LIMIT 1", [], |r| r.get(0))
            .optional()?;
        let Some(row) = oldest else { break };
        let t = db.transaction()?;
        drop_copy(&t, &row, Side::Places)?;
        drop_copy(&t, &row, Side::Turns)?;
        t.commit()?;
        any = true;
    }
    if any { shrink(db) } else { Ok(()) }
}

/// Gives the free room back to the phone, and empties the log.
fn shrink(db: &Connection) -> Sql<()> {
    let mut vacuum = db.prepare("PRAGMA incremental_vacuum")?;
    let mut rows = vacuum.query([])?;
    while rows.next()?.is_some() {}
    empty_log(db)
}

/// The log holds what was written before it was taken out, until it is written over: it is made empty.
fn empty_log(db: &Connection) -> Sql<()> {
    db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
}

/// Before something is forgotten: a copy that was put aside because it could not be read may hold it too, and goes whole.
///
/// What is deleted after that is written over with zeros (`secure_delete`, and the search's own), and then the log is made
/// empty ([`shrink`]). After a kill in between, the log is made empty when the file is opened.
fn drop_aside(db: &Connection) {
    if let Some(file) = db.path() {
        for end in ENDS {
            let _ = std::fs::remove_file(aside(Path::new(file), end));
        }
    }
}

/// The three files of a copy.
const ENDS: [&str; 3] = ["", "-wal", "-shm"];

/// Where a file that cannot be read is put.
fn aside(file: &Path, end: &str) -> PathBuf {
    let mut to = file.as_os_str().to_owned();
    to.push(".broken");
    to.push(end);
    to.into()
}

fn open(file: &Path) -> rusqlite::Result<Connection> {
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let db = Connection::open(file)?;
    // What is deleted is written over, and room that is free can be given back. The second must be said before there is a
    // table.
    db.pragma_update(None, "secure_delete", "ON")?;
    db.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
    db.pragma_update(None, "journal_mode", "WAL")?;
    // What was written is there after a kill; after a dead battery all but the last moments may be.
    db.pragma_update(None, "synchronous", "NORMAL")?;
    // A phone has no folder for temporary files.
    db.pragma_update(None, "temp_store", "MEMORY")?;
    let number: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if number != 0 && number != NUMBER {
        return Err(rusqlite::Error::InvalidQuery);
    }
    db.execute_batch(TABLES)?;
    db.pragma_update(None, "user_version", NUMBER)?;
    // The log of a run that was killed may hold what that run had forgotten.
    let _ = empty_log(&db);
    Ok(db)
}

/// Whether the file itself is what is wrong, and not the storage it lies on.
fn broken(e: &rusqlite::Error) -> bool {
    use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
    matches!(e, rusqlite::Error::InvalidQuery) || matches!(e.sqlite_error_code(), Some(DatabaseCorrupt | NotADatabase))
}

fn work(file: &Path, todo: &Receiver<Job>) {
    let opened = open(file).or_else(|e| {
        if !broken(&e) {
            return Err(e);
        }
        // One that cannot be read is put aside, whole: a copy is made anew, and nobody is kept out for it.
        for end in ENDS {
            let mut from = file.as_os_str().to_owned();
            from.push(end);
            let _ = std::fs::rename(from, aside(file, end));
        }
        open(file)
    });
    // Without a file (the storage is full) every job is dropped, and who asked is told that the copy is closed.
    let Ok(mut db) = opened else { return };
    while let Ok(job) = todo.recv() {
        job(&mut db);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn keep(dir: &Path) -> Keep {
        Keep::start(dir.join("kept.db"), || {}).unwrap()
    }

    fn asked() -> Answer {
        Answer {
            reference: "r-1".into(),
            row: "c:1".into(),
            stage: Stage::Asked,
            model: "qwen3".into(),
            question: "سه نام؟".into(),
            text: String::new(),
            began: 5,
        }
    }

    #[tokio::test]
    async fn what_was_written_is_there_when_it_is_opened_again() {
        let dir = tempfile::tempdir().unwrap();
        let queue = Queue {
            held: Some("stopped".into()),
            items: [(7, "b"), (3, "a")]
                .map(|(id, t)| Waiting { id, key: format!("k{id}"), text: t.into(), begun: id == 3 })
                .into(),
        };
        {
            let k = keep(dir.path());
            k.set_draft("s:1", "halb").await.unwrap();
            k.set_draft("s:2", "x").await.unwrap();
            k.set_draft("s:2", "").await.unwrap();
            k.set_answer(asked()).await.unwrap();
            k.set_answer(Answer { stage: Stage::Answering, text: "Drei".into(), ..asked() }).await.unwrap();
            k.set_queue("c:1", queue.clone()).await.unwrap();
            k.set_fact("newer", "off").await.unwrap();
        }
        // The first one may still hold the file for a moment: both write to it as two programs would.
        let k = keep(dir.path());
        assert_eq!(k.draft("s:1").await.unwrap().as_deref(), Some("halb"));
        assert_eq!(k.draft("s:2").await.unwrap(), None);
        assert_eq!(k.answers().await.unwrap(), [Answer { stage: Stage::Answering, text: "Drei".into(), ..asked() }]);
        assert_eq!(k.queue("c:1").await.unwrap(), queue);
        assert_eq!(k.queues().await.unwrap(), ["c:1"]);
        assert_eq!(k.fact("newer").await.unwrap().as_deref(), Some("off"));
        k.drop_answer("r-1").await.unwrap();
        assert!(k.answers().await.unwrap().is_empty());
        k.set_queue("c:1", Queue::default()).await.unwrap();
        assert_eq!(k.queue("c:1").await.unwrap(), Queue::default());
    }

    #[tokio::test]
    async fn what_is_kept_of_a_chat_follows_its_rows_new_name() {
        let dir = tempfile::tempdir().unwrap();
        let k = keep(dir.path());
        k.set_draft("c:1", "halb").await.unwrap();
        k.set_answer(asked()).await.unwrap();
        k.renamed("c:1", "s:9").await.unwrap();
        assert_eq!(k.draft("s:9").await.unwrap().as_deref(), Some("halb"));
        assert_eq!(k.answers().await.unwrap()[0].row, "s:9");
        // Who still has the old name in hand writes into the new one's box, answer and queue, and nothing is under two names.
        k.set_draft("c:1", "halbes Wort").await.unwrap();
        k.set_answer(Answer { text: "Drei".into(), ..asked() }).await.unwrap();
        assert_eq!(k.draft("s:9").await.unwrap().as_deref(), Some("halbes Wort"));
        assert_eq!(k.answers().await.unwrap(), [Answer { row: "s:9".into(), text: "Drei".into(), ..asked() }]);
        // What stands in the new one's box already is not written over, and what comes is not lost.
        k.set_draft("c:2", "alt").await.unwrap();
        k.set_draft("s:8", "neu").await.unwrap();
        k.renamed("c:2", "s:8").await.unwrap();
        k.renamed("c:2", "s:8").await.unwrap();
        assert_eq!(k.draft("s:8").await.unwrap().as_deref(), Some("neu\n\nalt"));
    }

    #[tokio::test]
    async fn a_file_that_cannot_be_read_is_put_aside() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("kept.db"),
            "not a database, by far not one, and longer than its head is".repeat(4),
        )
        .unwrap();
        let k = keep(dir.path());
        k.set_draft("s:1", "x").await.unwrap();
        assert!(dir.path().join("kept.db.broken").exists());
    }

    // ---- the copy of a thread ----

    /// A page of a chat, by the ids its messages have in Arena.
    fn ids(first: i64, ids: &[&str]) -> KeptThread {
        let messages =
            ids.iter().map(|id| json!({"role": "user", "text": format!("text {id}"), "arena": id})).collect();
        KeptThread { row: "c:1".into(), facts: json!({}), first, messages, read: 5 }
    }

    async fn kept_ids(k: &Keep) -> (i64, Vec<String>) {
        let t = k.thread("c:1", None, 100).await.unwrap().unwrap();
        (t.first, t.messages.iter().map(|m| m["arena"].as_str().unwrap().to_string()).collect())
    }

    /// Two branches of a chat are never one thread, and what is kept has no hole.
    #[tokio::test]
    async fn a_copy_is_one_branch_of_a_chat_without_a_hole() {
        let dir = tempfile::tempdir().unwrap();
        let k = keep(dir.path());
        let is = |first: i64, ids: &str| (first, ids.split(' ').map(str::to_string).collect::<Vec<_>>());
        k.set_thread(ids(0, &["a", "b", "c", "d", "e", "f"])).await.unwrap();
        // The same once more, then the same end and more after it.
        k.set_thread(ids(2, &["c", "d"])).await.unwrap();
        k.set_thread(ids(4, &["e", "f", "g"])).await.unwrap();
        assert_eq!(kept_ids(&k).await, is(0, "a b c d e f g"));
        // Another answer in the middle: what followed the old one is not there any more.
        k.set_thread(ids(3, &["d", "x"])).await.unwrap();
        assert_eq!(kept_ids(&k).await, is(0, "a b c d x"));
        // A page that differs from its first message on: where the branches part is before it, and nobody knows where.
        k.set_thread(ids(3, &["y", "z"])).await.unwrap();
        assert_eq!(kept_ids(&k).await, is(3, "y z"));
        // Read back to what is known to be before it.
        k.set_thread(ids(0, &["a", "b", "w"])).await.unwrap();
        assert_eq!(kept_ids(&k).await, is(0, "a b w y z"));
        // Far after the end: what is kept begins there.
        k.set_thread(ids(9, &["p", "q"])).await.unwrap();
        assert_eq!(kept_ids(&k).await, is(9, "p q"));
    }

    /// Pages as Arena gives them, which say no places: found by the ids both have.
    #[tokio::test]
    async fn a_page_through_arena_is_put_where_its_messages_are() {
        let dir = tempfile::tempdir().unwrap();
        let k = keep(dir.path());
        let put = async |before: Option<&str>, begins: bool, read: i64, of: &str| {
            let messages = of.split(' ').map(|id| match id {
                // An answer that is on this phone alone.
                "-" => json!({"role": "assistant", "text": "mine"}),
                id => json!({"role": "user", "text": format!("text {id}"), "arena": id}),
            });
            k.set_page("c:1", before, begins, json!({"title": "A"}), messages.collect(), read).await.unwrap();
        };
        let kept = async || {
            let t = k.thread("c:1", None, 100).await.unwrap().unwrap();
            let ids: Vec<&str> = t.messages.iter().map(|m| m["arena"].as_str().unwrap()).collect();
            (ids.join(" "), t.facts["whole"] == true, t.read)
        };
        let is = |ids: &str, whole: bool, read: i64| (ids.to_string(), whole, read);
        put(None, false, 5, "e f g -").await;
        assert_eq!(kept().await, is("e f g", false, 5));
        // An older part read later: the copy is as old as its end.
        put(Some("e"), false, 9, "c d").await;
        put(Some("c"), true, 9, "a b").await;
        assert_eq!(kept().await, is("a b c d e f g", true, 5));
        // The chat went on.
        put(None, false, 20, "f g h i").await;
        assert_eq!(kept().await, is("a b c d e f g h i", true, 20));
        // Another branch from the middle of the page on.
        put(None, false, 21, "f g x").await;
        assert_eq!(kept().await, is("a b c d e f g x", true, 21));
        // It parts before the page: what is older may be of the other branch.
        put(None, false, 22, "y g x").await;
        assert_eq!(kept().await, is("y g x", false, 22));
        // Before a message the copy does not have: put nowhere.
        put(Some("e"), false, 23, "c d").await;
        assert_eq!(kept().await, is("y g x", false, 22));
        // Nothing in common: it begins anew, and has the whole chat.
        put(None, true, 24, "p q").await;
        assert_eq!(kept().await, is("p q", true, 24));
        assert_eq!(k.find("text", 0).await.unwrap().len(), 2);
    }

    /// A session taken back to an earlier question and gone on with further than it was: its old turns are of another
    /// branch, though their numbers go on without a hole.
    #[tokio::test]
    async fn a_session_that_was_taken_back_keeps_no_turn_of_before() {
        let dir = tempfile::tempdir().unwrap();
        let k = keep(dir.path());
        let page = |from: i64, to: i64, branch: &str| Turns {
            source: "aa11".into(),
            facts: json!({}),
            first: Some(from),
            messages: (from..=to)
                .flat_map(|t| {
                    let said = |role: &str, text: String| json!({"role": role, "text": text, "turn": t});
                    [said("user", "go on".into()), said("assistant", format!("{branch}{t}"))]
                })
                .collect(),
            ..Turns::default()
        };
        let kept = async || {
            let all = k.turns("s:1", None, 100).await.unwrap().unwrap().messages;
            let said = all.iter().filter(|m| m["role"] == "assistant").map(|m| m["text"].as_str().unwrap().to_string());
            said.collect::<Vec<_>>().join(" ")
        };
        k.set_turns("s:1", None, page(1, 4, "a")).await.unwrap();
        k.set_turns("s:1", None, page(4, 6, "a")).await.unwrap();
        assert_eq!(kept().await, "a1 a2 a3 a4 a5 a6");
        // Taken back to the second turn, and the page that is read begins after it.
        k.set_turns("s:1", None, page(4, 7, "b")).await.unwrap();
        assert_eq!(kept().await, "b4 b5 b6 b7");
        // A page that begins right after the last kept turn shows nothing of it: nobody knows whether it is the same.
        k.set_turns("s:1", None, page(8, 9, "c")).await.unwrap();
        assert_eq!(kept().await, "c8 c9");
    }

    #[tokio::test]
    async fn the_search_finds_a_chat_under_its_rows_new_name_alone() {
        let dir = tempfile::tempdir().unwrap();
        let k = keep(dir.path());
        k.set_thread(page("c:7", 0, &["the coupon", "another line"])).await.unwrap();
        k.set_rows("aa11", true, vec![session("1", Some("7"))], vec![]).await.unwrap();
        k.renamed("c:7", "s:1").await.unwrap();
        let hits = k.find("coupon", 0).await.unwrap();
        assert_eq!(hits.iter().map(|h| h.row.as_str()).collect::<Vec<_>>(), ["s:1"]);
        assert_eq!(k.thread("s:1", None, 9).await.unwrap().unwrap().messages.len(), 2);
    }

    /// A file of another make of the app, older or newer: put aside whole, and not read in halves.
    #[tokio::test]
    async fn a_file_with_other_tables_is_put_aside() {
        for number in [1, NUMBER + 1] {
            let dir = tempfile::tempdir().unwrap();
            let db = Connection::open(dir.path().join("kept.db")).unwrap();
            db.execute_batch("CREATE TABLE drafts(row TEXT PRIMARY KEY, words TEXT)").unwrap();
            db.pragma_update(None, "user_version", number).unwrap();
            drop(db);
            let k = keep(dir.path());
            k.set_draft("s:1", "x").await.unwrap();
            assert_eq!(k.draft("s:1").await.unwrap().as_deref(), Some("x"), "{number}");
            assert!(dir.path().join("kept.db.broken").exists(), "{number}");
        }
    }

    // ---- the rules of safety ----

    fn said(text: &str) -> Value {
        json!({"role": "user", "text": text})
    }

    fn page(row: &str, first: i64, texts: &[&str]) -> KeptThread {
        KeptThread {
            row: row.into(),
            facts: json!({"title": "A chat"}),
            first,
            messages: texts.iter().map(|t| said(t)).collect(),
            read: 5,
        }
    }

    fn session(id: &str, chat: Option<&str>) -> Value {
        json!({"id": id, "session": id, "kind": "chat", "state": "idle", "title": format!("title of {id}"),
            "updated": 7, "chat": chat, "follow": true, "write": true})
    }

    /// Whether a mark is anywhere in the files of the copy, as somebody who took the phone apart would look.
    fn on_disk(dir: &Path, mark: &str) -> Vec<String> {
        let mut found = Vec::new();
        for f in std::fs::read_dir(dir).unwrap() {
            let f = f.unwrap();
            let bytes = std::fs::read(f.path()).unwrap();
            if bytes.windows(mark.len()).any(|w| w.eq_ignore_ascii_case(mark.as_bytes())) {
                found.push(f.file_name().to_string_lossy().into_owned());
            }
        }
        found
    }

    /// Fills the copy with a mark in every place a source's words go.
    async fn marked(k: &Keep, mark: &str) {
        let row = json!({"title": mark, "id": "1", "session": "1", "chat": "7", "updated": 7});
        k.set_rows("aa11", true, vec![row], vec![]).await.unwrap();
        k.set_thread(page("s:1", 0, &[&format!("a {mark} b"), "other words", &mark.repeat(900)])).await.unwrap();
        k.set_thread(page("c:9", 0, &[&format!("b {mark} c")])).await.unwrap();
    }

    #[tokio::test]
    async fn what_was_forgotten_is_in_no_file() {
        const MARK: &str = "kzwqmark";
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("kept.db.broken"), format!("an older copy with {MARK}")).unwrap();
        let k = keep(dir.path());
        marked(&k, MARK).await;
        k.set_draft("s:1", MARK).await.unwrap();
        k.set_answer(Answer { question: MARK.into(), ..asked() }).await.unwrap();
        assert!(!on_disk(dir.path(), MARK).is_empty());
        k.forget(None).await.unwrap();
        assert_eq!(on_disk(dir.path(), MARK), Vec::<String>::new());
        assert!(k.rows("aa11").await.unwrap().is_empty() && k.answers().await.unwrap().is_empty());
        assert!(k.thread("s:1", None, 9).await.unwrap().is_none() && k.find(MARK, 0).await.unwrap().is_empty());
    }

    /// Killed after it was deleted and before the log was made empty: the next start does it.
    #[tokio::test]
    async fn what_was_deleted_before_a_kill_is_in_no_file_after_the_next_start() {
        const MARK: &str = "kzwqmark";
        let (there, left) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut db = open(&there.path().join("kept.db")).unwrap();
        let t = db.transaction().unwrap();
        put_messages(&t, "c:1", [(0, &said(MARK))].into_iter()).unwrap();
        t.commit().unwrap();
        drop_copies(&db).unwrap();
        // The files as they are at this moment are what a kill leaves.
        for f in std::fs::read_dir(there.path()).unwrap() {
            let f = f.unwrap();
            std::fs::copy(f.path(), left.path().join(f.file_name())).unwrap();
        }
        assert!(
            !on_disk(left.path(), MARK).is_empty(),
            "nothing was left to be cleaned: this looks at the wrong thing"
        );
        let k = keep(left.path());
        assert_eq!(k.draft("c:1").await.unwrap(), None);
        assert_eq!(on_disk(left.path(), MARK), Vec::<String>::new());
    }

    #[tokio::test]
    async fn with_the_switch_off_no_chat_is_on_the_phone_and_what_the_person_wrote_still_is() {
        const MARK: &str = "kzwqmark";
        let dir = tempfile::tempdir().unwrap();
        let k = keep(dir.path());
        marked(&k, MARK).await;
        k.set_fact("keep", "off").await.unwrap();
        assert_eq!(on_disk(dir.path(), MARK), Vec::<String>::new());
        marked(&k, MARK).await;
        assert_eq!(on_disk(dir.path(), MARK), Vec::<String>::new());
        assert!(k.rows("aa11").await.unwrap().is_empty() && k.thread("c:9", None, 9).await.unwrap().is_none());
        // Words that are nowhere else are no copy.
        k.set_draft("s:1", "halb").await.unwrap();
        k.set_answer(asked()).await.unwrap();
        assert_eq!(k.draft("s:1").await.unwrap().as_deref(), Some("halb"));
        assert_eq!(k.answers().await.unwrap().len(), 1);
        k.set_fact("keep", "on").await.unwrap();
        marked(&k, MARK).await;
        assert_eq!(k.rows("aa11").await.unwrap().len(), 1);
        // Forgetting everything does not switch the copy on again.
        k.set_fact("keep", "off").await.unwrap();
        k.forget(None).await.unwrap();
        assert_eq!(k.fact("keep").await.unwrap().as_deref(), Some("off"));
    }

    #[tokio::test]
    async fn one_source_forgotten_takes_nothing_of_the_other() {
        let dir = tempfile::tempdir().unwrap();
        let k = keep(dir.path());
        k.set_rows("aa11", true, vec![session("1", Some("7")), session("2", None)], vec![]).await.unwrap();
        k.set_rows("bb22", true, vec![session("3", None)], vec![]).await.unwrap();
        k.set_rows("arena", true, vec![json!({"id": "7", "title": "t", "updated": 1})], vec![]).await.unwrap();
        for row in ["s:1", "s:2", "s:3", "c:8"] {
            k.set_draft(row, &format!("draft of {row}")).await.unwrap();
        }
        let answer = Answer { row: "s:1".into(), stage: Stage::Answered, ..asked() };
        k.set_answer(answer).await.unwrap();
        k.set_thread(page("c:8", 0, &["of arena"])).await.unwrap();
        k.forget(Some("aa11")).await.unwrap();
        assert!(k.rows("aa11").await.unwrap().is_empty());
        assert_eq!((k.rows("bb22").await.unwrap().len(), k.rows("arena").await.unwrap().len()), (1, 1));
        assert_eq!(k.draft("s:2").await.unwrap(), None);
        assert_eq!(k.draft("s:3").await.unwrap().as_deref(), Some("draft of s:3"));
        // An answer Arena does not have yet is not the computer's: it and the draft go back to the chat.
        assert_eq!(k.answers().await.unwrap()[0].row, "c:7");
        assert_eq!(k.draft("c:7").await.unwrap().as_deref(), Some("draft of s:1"));
        assert!(k.thread("c:8", None, 9).await.unwrap().is_some());
        k.forget(Some("arena")).await.unwrap();
        assert!(k.answers().await.unwrap().is_empty() && k.thread("c:8", None, 9).await.unwrap().is_none());
        assert_eq!((k.draft("c:8").await.unwrap(), k.rows("arena").await.unwrap().len()), (None, 0));
        assert_eq!((k.draft("s:3").await.unwrap().is_some(), k.rows("bb22").await.unwrap().len()), (true, 1));
    }

    #[tokio::test]
    async fn the_oldest_go_first_and_never_what_the_person_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let k = keep(dir.path());
        let long = "many words of a chat ".repeat(4000);
        for n in 0..6 {
            k.set_thread(KeptThread { read: 10 + n, ..page(&format!("c:{n}"), 0, &[&long]) }).await.unwrap();
        }
        k.set_draft("c:0", "halb").await.unwrap();
        k.set_answer(asked()).await.unwrap();
        k.set_queue(
            "c:0",
            Queue { held: None, items: vec![Waiting { id: 1, key: "k".into(), text: "x".into(), begun: false }] },
        )
        .await
        .unwrap();
        k.prune(700_000).await.unwrap();
        let mut left = Vec::new();
        for n in 0..6 {
            left.push(k.thread(&format!("c:{n}"), None, 9).await.unwrap().is_some());
        }
        assert!(!left[0] && left[5], "{left:?}");
        assert!(left.is_sorted(), "an older one stayed and a newer one went: {left:?}");
        // Less than the file can be: every thread goes, and it ends.
        k.prune(1).await.unwrap();
        assert!(k.thread("c:5", None, 9).await.unwrap().is_none());
        assert_eq!(k.draft("c:0").await.unwrap().as_deref(), Some("halb"));
        assert_eq!((k.answers().await.unwrap().len(), k.queues().await.unwrap().len()), (1, 1));
        let size = std::fs::metadata(dir.path().join("kept.db")).unwrap().len();
        assert!(size < 300_000, "what was taken out is given back: {size}");
    }

    #[tokio::test]
    async fn no_words_of_the_person_are_a_command_of_the_search() {
        let dir = tempfile::tempdir().unwrap();
        let k = keep(dir.path());
        k.set_thread(page(
            "c:1",
            0,
            &["The coupon was taken off twice: total(basket)", "سبد خرید خالی است", "col:x -a"],
        ))
        .await
        .unwrap();
        for (words, hits) in [
            ("coupon", 1),
            ("COUP", 1),
            ("coupon twice", 1),
            ("coupon nowhere", 0),
            ("خرید", 1),
            ("\"coupon", 1),
            ("total(basket)", 1),
            ("text:coupon", 0),
            ("coupon OR nowhere", 0),
            ("col:x", 1),
            ("-a", 1),
            ("* ^ : ( \" AND", 0),
            ("NEAR(coupon", 0),
            ("", 0),
            ("   ", 0),
            ("***", 0),
        ] {
            assert_eq!(k.find(words, 0).await.unwrap().len(), hits, "{words:?}");
        }
        assert_eq!(k.find("coupon", 1).await.unwrap().len(), 0);
    }
}
