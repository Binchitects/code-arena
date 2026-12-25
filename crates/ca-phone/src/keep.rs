//! The kept copy: one SQLite file, on a thread of its own (`phone-keep`). What must outlive a kill is written here before
//! the step that needs it: Android ends a process without a word.
//!
//! The drafts, the answers under way and the queues of Arena's chats work. The list, the threads and the search have
//! their tables and their calls, and say [`KeepError::NotYet`].

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};

use rusqlite::{Connection, OptionalExtension as _, params};
use serde_json::Value;
use tokio::sync::oneshot;

use crate::held;

/// The tables. A number that is not this one's makes the file anew, as all in it but drafts and answers is a copy: from
/// the first version given out on, a change comes with the step that takes those two along.
const NUMBER: i64 = 1;
const TABLES: &str = "
CREATE TABLE IF NOT EXISTS facts(name TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS drafts(row TEXT PRIMARY KEY, text TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS answers(
  ref TEXT PRIMARY KEY, row TEXT NOT NULL, state TEXT NOT NULL, model TEXT NOT NULL,
  question TEXT NOT NULL, text TEXT NOT NULL, began INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS queues(row TEXT PRIMARY KEY, held TEXT) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS queued(
  row TEXT NOT NULL, place INTEGER NOT NULL, id INTEGER NOT NULL, key TEXT NOT NULL, text TEXT NOT NULL,
  begun INTEGER NOT NULL, PRIMARY KEY(row, place)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS rows(
  source TEXT NOT NULL, id TEXT NOT NULL, updated INTEGER NOT NULL, said TEXT NOT NULL,
  PRIMARY KEY(source, id)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS threads(
  row TEXT PRIMARY KEY, facts TEXT NOT NULL, read INTEGER NOT NULL, used INTEGER NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS messages(
  id INTEGER PRIMARY KEY, row TEXT NOT NULL, seq INTEGER NOT NULL, said TEXT NOT NULL, UNIQUE(row, seq));
CREATE VIRTUAL TABLE IF NOT EXISTS messages_text USING fts5(text, row UNINDEXED, seq UNINDEXED);
";

/// The kept copy's size: the threads that were not looked at for the longest go first.
pub const MOST: u64 = 100 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum KeepError {
    #[error(transparent)]
    File(#[from] rusqlite::Error),
    #[error("the kept copy is closed")]
    Closed,
    #[error("the kept copy does not have this yet")]
    NotYet,
}

type Kept<T> = Result<T, KeepError>;
type Job = Box<dyn FnOnce(&mut Connection) + Send>;

/// The way to the file. Its calls wait for its thread and hold up nobody else.
pub struct Keep {
    jobs: Mutex<Sender<Job>>,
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
    /// The number of the first of `messages`, counted from the thread's beginning.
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
        Ok(Keep { jobs: Mutex::new(jobs) })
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
        self.with(move |db| db.execute("INSERT OR REPLACE INTO facts VALUES(?1, ?2)", params![name, value]).map(drop))
            .await
    }

    // ---- what the person wrote ----

    /// What stands in a row's box.
    pub async fn draft(&self, row: &str) -> Kept<Option<String>> {
        let row = row.to_string();
        self.with(move |db| db.query_row("SELECT text FROM drafts WHERE row = ?1", [row], |r| r.get(0)).optional())
            .await
    }

    /// An empty text: none.
    pub async fn set_draft(&self, row: &str, text: &str) -> Kept<()> {
        let (row, text) = (row.to_string(), text.to_string());
        self.with(move |db| {
            if text.is_empty() {
                return db.execute("DELETE FROM drafts WHERE row = ?1", [row]).map(drop);
            }
            db.execute("INSERT OR REPLACE INTO drafts VALUES(?1, ?2)", params![row, text]).map(drop)
        })
        .await
    }

    /// A row has another name from now on (`phone_list.rows[].was`): what is kept under the old one goes along, unless
    /// something is under the new one already.
    pub async fn renamed(&self, was: &str, row: &str) -> Kept<()> {
        let (was, row) = (was.to_string(), row.to_string());
        self.with(move |db| {
            let t = db.transaction()?;
            for table in ["drafts", "answers", "queues", "queued", "threads", "messages"] {
                let there: bool =
                    t.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE row = ?1)"), [&row], |r| r.get(0))?;
                if !there || table == "answers" {
                    t.execute(&format!("UPDATE {table} SET row = ?1 WHERE row = ?2"), [&row, &was])?;
                }
            }
            t.commit()
        })
        .await
    }

    // ---- answers through Arena ----

    /// Written before the step that needs it: the question before it is sent, the stage before what comes next.
    pub async fn set_answer(&self, a: Answer) -> Kept<()> {
        self.with(move |db| {
            db.execute(
                "INSERT OR REPLACE INTO answers VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![a.reference, a.row, a.stage.name(), a.model, a.question, a.text, a.began],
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

    // ---- lists and threads (lane K) ----

    /// The last rows a source told: a computer's id in hex digits, or `arena`.
    pub async fn rows(&self, _source: &str) -> Kept<Vec<Value>> {
        Err(KeepError::NotYet)
    }

    /// Rows of a source that are new or changed, and the ids of those that are no more. `anew`: they are all of them.
    pub async fn set_rows(&self, _source: &str, _anew: bool, _rows: Vec<Value>, _gone: Vec<String>) -> Kept<()> {
        Err(KeepError::NotYet)
    }

    /// At most `most` messages of a kept thread that come before number `before`; without it the last ones.
    pub async fn thread(&self, _row: &str, _before: Option<i64>, _most: usize) -> Kept<Option<KeptThread>> {
        Err(KeepError::NotYet)
    }

    /// A page that was read, put to what is kept of the thread and into the search.
    pub async fn set_thread(&self, _page: KeptThread) -> Kept<()> {
        Err(KeepError::NotYet)
    }

    /// The kept messages these words are in, best first, from hit number `after` on.
    pub async fn find(&self, _words: &str, _after: usize) -> Kept<Vec<Hit>> {
        Err(KeepError::NotYet)
    }

    /// The threads not looked at for the longest taken out until the copy is no larger than `most`.
    pub async fn prune(&self, _most: u64) -> Kept<()> {
        Err(KeepError::NotYet)
    }

    /// Everything of one source taken out ("Forget"); none: everything there is.
    pub async fn forget(&self, _source: Option<&str>) -> Kept<()> {
        Err(KeepError::NotYet)
    }
}

fn open(file: &Path) -> rusqlite::Result<Connection> {
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let db = Connection::open(file)?;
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
        for end in ["", "-wal", "-shm"] {
            let mut from = file.as_os_str().to_owned();
            from.push(end);
            let mut to = file.as_os_str().to_owned();
            to.push(".broken");
            to.push(end);
            let _ = std::fs::rename(from, to);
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
    use serde_json::json;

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
        // What stands in the new one's box already is not written over.
        k.set_draft("c:1", "alt").await.unwrap();
        k.renamed("c:1", "s:9").await.unwrap();
        assert_eq!(k.draft("s:9").await.unwrap().as_deref(), Some("halb"));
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
        k.set_rows("aa11", true, vec![session(&format!("1{mark}"), Some("7"))], vec![]).await.unwrap();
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
