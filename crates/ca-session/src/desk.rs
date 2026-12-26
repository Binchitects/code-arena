//! What a phone is shown of the sessions (`phone_list`, `phone_find`): the list a page at a time by its index, the
//! sessions whose last turn went wrong, what the last turn came to, and a search of the text of every session that can
//! be stopped. All of it only reads.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ca_llm::Message;
use rusqlite::{ErrorCode, InterruptHandle, OptionalExtension, params};
use serde_json::Value;

use crate::{Result, SessionError, Store, Summary, row_summary};

/// The most messages of a turn that are looked at for its answer, or for the files it changed: a list waits for none
/// that is longer.
const LOOKED_AT: i64 = 2_000;

/// Ends a search of the store's from another thread: the one that runs, and those asked for after it.
pub struct Stop {
    handle: InterruptHandle,
    asked: AtomicBool,
}

impl Stop {
    pub fn now(&self) {
        self.asked.store(true, Ordering::SeqCst);
        self.handle.interrupt();
    }

    pub fn asked(&self) -> bool {
        self.asked.load(Ordering::SeqCst)
    }
}

/// A message that holds what was looked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// Its place among all of them: the search goes on from the one after it.
    pub place: usize,
    pub session: String,
    pub turn: i64,
    /// When it was written (milliseconds since 1970).
    pub at: i64,
    /// A line of it, round the words.
    pub text: String,
}

/// What a session's last turn came to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LastTurn {
    /// Its last answer's first line.
    pub first: Option<String>,
    /// The files it changed, and the lines of them.
    pub files: Option<Files>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Files {
    pub count: u64,
    pub added: u64,
    pub removed: u64,
}

impl Store {
    /// [`Store::newest`] of every folder from after a session on: `updated` as it was listed with, and its id. By the
    /// index, however far down that is.
    pub fn older(&self, updated: i64, id: &str, mut each: impl FnMut(Summary) -> Result<bool>) -> Result<()> {
        let mut q = self.db.prepare_cached(OLDER)?;
        for s in q.query_map(params![updated, id], row_summary)? {
            if !each(s?)? {
                break;
            }
        }
        Ok(())
    }

    /// A number that is another after any other connection wrote to the store.
    pub fn version(&self) -> Result<i64> {
        Ok(self.db.pragma_query_value(None, "data_version", |r| r.get(0))?)
    }

    /// The sessions worked in since `since` whose last turn failed, was cut off or never said how it ended, newest
    /// first.
    pub fn went_wrong(&self, since: i64, most: usize) -> Result<Vec<Summary>> {
        let mut q = self.db.prepare_cached(
            "SELECT id, folder, title, model, mode, created, updated, messages, turns FROM sessions s
               WHERE updated >= ?1 AND messages > 0 AND
                 (SELECT CASE WHEN json_valid(details) THEN json_extract(details, '$.ended') END FROM messages m
                    WHERE m.session = s.id AND m.seq =
                      (SELECT MIN(seq) FROM messages WHERE session = s.id AND turn = s.turns))
                 IN ('failed', 'interrupted', 'running')
               ORDER BY updated DESC, rowid DESC LIMIT ?2",
        )?;
        let rows = q.query_map(params![since, most as i64], row_summary)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The folders sessions were worked in, the last worked in first: each with that session's model, and when.
    pub fn folders(&self) -> Result<Vec<(String, String, i64)>> {
        // Of a MAX the other columns are that row's own.
        let mut q = self.db.prepare_cached(
            "SELECT folder, model, MAX(updated) FROM sessions WHERE messages > 0 GROUP BY folder ORDER BY 3 DESC",
        )?;
        let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// What turn `turn` of a session came to, as far as its messages say.
    pub fn came_to(&self, id: &str, turn: i64) -> Result<LastTurn> {
        let mut q = self.db.prepare_cached(
            "SELECT body FROM messages WHERE session = ?1 AND turn = ?2 AND role = 'assistant' ORDER BY seq DESC LIMIT ?3",
        )?;
        let mut first = None;
        // Its last one may only have called tools.
        for body in q.query_map(params![id, turn, 20], |r| r.get::<_, String>(0))? {
            let line = |m: Message| m.content.lines().map(str::trim).find(|l| !l.is_empty()).map(str::to_string);
            first = Message::from_stored(&body?).and_then(line);
            if first.is_some() {
                break;
            }
        }
        let mut q = self.db.prepare_cached(
            "SELECT details FROM (SELECT seq, role, details FROM messages WHERE session = ?1 AND turn = ?2
                                    ORDER BY seq DESC LIMIT ?3)
               WHERE role = 'tool' AND details LIKE '%\"diff%'",
        )?;
        let mut paths = std::collections::HashSet::new();
        let mut files = Files::default();
        for details in q.query_map(params![id, turn, LOOKED_AT], |r| r.get::<_, String>(0))? {
            let Ok(d) = serde_json::from_str::<Value>(&details?) else { continue };
            let several = d["diffs"].as_array().into_iter().flatten();
            // A change of several files has its first one in `diff` too.
            let all: Vec<&Value> = if d["diffs"].is_array() { several.collect() } else { vec![&d["diff"]] };
            for f in all {
                let Some(path) = f["path"].as_str() else { continue };
                paths.insert(path.to_string());
                files.added += f["added"].as_u64().unwrap_or(0);
                files.removed += f["removed"].as_u64().unwrap_or(0);
            }
        }
        files.count = paths.len() as u64;
        Ok(LastTurn { first, files: (files.count > 0).then_some(files) })
    }

    /// What ends this store's searches from another thread.
    pub fn stop(&self) -> Arc<Stop> {
        Arc::new(Stop { handle: self.db.get_interrupt_handle(), asked: AtomicBool::new(false) })
    }

    /// The messages of all sessions that hold every word, or a word that begins with it: the best match first
    /// (`offset` of them passed over), and whether there are more. The model's own instructions are not looked in, as no
    /// thread shows them. Stopped, it is [`SessionError::Stopped`].
    pub fn find(&self, words: &str, offset: usize, most: usize, stop: &Stop) -> Result<(Vec<Hit>, bool)> {
        let query: Vec<String> = words
            .split_whitespace()
            .map(|w| w.replace('"', ""))
            // One with no letter and no digit is none the text is kept by, and would be held against all of it.
            .filter(|w| w.chars().any(char::is_alphanumeric))
            .map(|w| format!("\"{w}\"*"))
            .collect();
        if query.is_empty() {
            return Ok((Vec::new(), false));
        }
        self.found(&query.join(" "), offset, most, stop).map_err(|e| match e {
            SessionError::Sql(rusqlite::Error::SqliteFailure(f, _)) if f.code == ErrorCode::OperationInterrupted => {
                SessionError::Stopped
            }
            e => e,
        })
    }

    fn found(&self, query: &str, offset: usize, most: usize, stop: &Stop) -> Result<(Vec<Hit>, bool)> {
        let going = || if stop.asked() { Err(SessionError::Stopped) } else { Ok(()) };
        going()?;
        // Which ones first, by the index of the words alone: a line of the text is made for those that are shown.
        let mut q = self.db.prepare_cached(
            "SELECT rowid FROM messages_text WHERE messages_text MATCH ?1 ORDER BY rank LIMIT ?2 OFFSET ?3",
        )?;
        let rows = q.query_map(params![query, most as i64 + 1, offset as i64], |r| r.get::<_, i64>(0))?;
        let mut ids = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        let more = ids.len() > most;
        ids.truncate(most);
        let mut q = self.db.prepare_cached(
            "SELECT t.session, m.turn, m.at, snippet(messages_text, 0, '', '', '…', 16)
               FROM messages_text t JOIN messages m ON m.session = t.session AND m.seq = t.seq
               WHERE messages_text MATCH ?1 AND t.rowid = ?2 AND m.role != 'system'",
        )?;
        let mut hits = Vec::with_capacity(ids.len());
        for (n, id) in ids.into_iter().enumerate() {
            going()?;
            let hit = q
                .query_row(params![query, id], |r| {
                    let (session, turn, at, text) = (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
                    Ok(Hit { place: offset + n, session, turn, at, text })
                })
                .optional()?;
            hits.extend(hit);
        }
        Ok((hits, more))
    }
}

/// As `Store::newest` has them, those of the same moment in the same order.
const OLDER: &str = "SELECT id, folder, title, model, mode, created, updated, messages, turns FROM sessions
   WHERE updated <= ?1 AND messages > 0
     AND (updated < ?1 OR rowid < (SELECT rowid FROM sessions WHERE id = ?2))
   ORDER BY updated DESC, rowid DESC";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn asked(s: &Store, words: &str, updated: i64) -> String {
        let id = s.create("/w", "m", "ask").expect("create");
        s.append(&id, &Message::user(words), true).expect("append");
        s.db.execute("UPDATE sessions SET updated = ?2 WHERE id = ?1", params![id, updated]).expect("time");
        id
    }

    fn details(s: &Store, id: &str, seq: i64, v: Value) {
        s.merge_details(id, seq, v.as_object().expect("object")).expect("kept");
    }

    #[test]
    fn the_sessions_after_one_are_read_by_the_index_and_none_of_the_same_moment_is_left_out() {
        let s = Store::in_memory().expect("store");
        let ids: Vec<String> = [5, 5, 5, 4, 9].iter().map(|t| asked(&s, "x", *t)).collect();
        let after = |updated: i64, id: &str| {
            let mut out = Vec::new();
            s.older(updated, id, |x| {
                out.push(ids.iter().position(|i| *i == x.id).expect("one of them"));
                Ok(true)
            })
            .expect("read");
            out
        };
        assert_eq!(after(9, &ids[4]), [2, 1, 0, 3]);
        assert_eq!(after(5, &ids[1]), [0, 3]);
        // One that is not there: those before that moment.
        assert_eq!(after(5, "nobody's"), [3]);
        let mut q = s.db.prepare(&format!("EXPLAIN QUERY PLAN {OLDER}")).expect("plan");
        let plan: Vec<String> =
            q.query_map(params![5, "x"], |r| r.get(3)).and_then(Iterator::collect).expect("its steps");
        assert!(plan.iter().any(|p| p.contains("sessions_by_time (updated<?)")), "{plan:?}");
        assert!(!plan.iter().any(|p| p.contains("TEMP B-TREE")), "{plan:?}");
    }

    #[test]
    fn what_went_wrong_lately_is_found_whatever_is_newer() {
        let s = Store::in_memory().expect("store");
        let how = ["ok", "failed", "running", "interrupted", "stopped", "failed"];
        let ids: Vec<String> = how
            .iter()
            .enumerate()
            .map(|(n, how)| {
                let id = asked(&s, "x", 10 - n as i64);
                details(&s, &id, 0, json!({"ended": how}));
                id
            })
            .collect();
        let wrong = |since: i64, most: usize| {
            let all = s.went_wrong(since, most).expect("read");
            all.iter().map(|x| ids.iter().position(|i| *i == x.id).expect("its")).collect::<Vec<_>>()
        };
        assert_eq!(wrong(6, 9), [1, 2, 3]);
        assert_eq!(wrong(0, 9), [1, 2, 3, 5]);
        assert_eq!(wrong(0, 1), [1]);
        // Asked again since: how that went is what counts.
        s.append(&ids[1], &Message::user("again"), true).expect("append");
        assert_eq!(wrong(6, 9), [2, 3]);
        s.db.execute("UPDATE messages SET details = '{not json' WHERE session = ?1", [&ids[2]]).expect("spoilt");
        assert_eq!(wrong(6, 9), [3]);
    }

    #[test]
    fn a_turn_came_to_its_answers_first_line_and_the_files_it_changed() {
        let s = Store::in_memory().expect("store");
        let id = asked(&s, "one", 1);
        assert_eq!(s.came_to(&id, 1).expect("read"), LastTurn::default());
        s.append(&id, &Message::assistant("\n  Done.  \nMore of it."), false).expect("answer");
        s.append(&id, &Message::tool("c1", "ok"), false).expect("result");
        s.append(&id, &Message::tool("c2", "ok"), false).expect("result");
        s.append(&id, &Message::assistant("  "), false).expect("nothing said");
        details(&s, &id, 2, json!({"diff": {"path": "a", "added": 2, "removed": 1, "lines": []}}));
        let two = json!([{"path": "a", "added": 1, "removed": 0}, {"path": "b", "added": 4, "removed": 4}]);
        details(&s, &id, 3, json!({"diff": {"path": "a", "added": 1, "removed": 0}, "diffs": two}));
        let came = s.came_to(&id, 1).expect("read");
        assert_eq!(came.first.as_deref(), Some("Done."));
        assert_eq!(came.files, Some(Files { count: 2, added: 7, removed: 5 }));
        s.append(&id, &Message::user("two"), true).expect("another turn");
        assert_eq!(s.came_to(&id, 2).expect("read"), LastTurn::default());
    }

    #[test]
    fn the_text_of_every_folder_is_searched_and_the_models_instructions_are_not() {
        let s = Store::in_memory().expect("store");
        let id = asked(&s, "the parser breaks", 1);
        s.append(&id, &Message::system("the parser's instructions"), false).expect("system");
        s.append(&id, &Message::user("the parsers are fine now"), true).expect("two");
        let stop = s.stop();
        let find = |words: &str, offset, most| s.find(words, offset, most, &stop).expect("found");
        let (hits, more) = find("pars", 0, 9);
        assert_eq!(
            (hits.iter().map(|h| h.turn).collect::<std::collections::BTreeSet<_>>(), more),
            ([1, 2].into(), false)
        );
        assert!(hits.iter().all(|h| h.session == id && h.text.contains("parser")), "{hits:?}");
        let pages: Vec<(usize, bool)> = (0..4).map(|n| find("pars", n, 1)).map(|(h, more)| (h.len(), more)).collect();
        assert_eq!(pages.iter().map(|p| p.0).sum::<usize>(), 2, "{pages:?}");
        assert_eq!(pages.iter().map(|p| p.1).collect::<Vec<_>>(), [true, true, false, false]);
        for words in ["", "\"", "(", "* -"] {
            assert_eq!(find(words, 0, 9), (vec![], false), "{words:?}");
        }
        assert_eq!(find("fine) OR (breaks", 0, 9).0, []);
    }

    #[test]
    fn a_search_that_is_stopped_says_so_and_the_store_is_read_on() {
        let s = Store::in_memory().expect("store");
        asked(&s, "the parser breaks", 1);
        let stop = s.stop();
        stop.now();
        assert!(matches!(s.find("parser", 0, 9, &stop), Err(SessionError::Stopped)));
        assert_eq!(s.find("parser", 0, 9, &s.stop()).expect("found").0.len(), 1);
    }
}
