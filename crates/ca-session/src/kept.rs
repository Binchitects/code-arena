//! What a session holds beside its messages, so that it outlives the program: what was typed and not sent, what
//! waited for a turn, the loops, watch and background commands it had. One text for a session and a kind; its meaning
//! is the caller's. Gone with its session. A build from before the table leaves it alone.

use rusqlite::{OptionalExtension as _, params};

use crate::{Result, Store};

pub(crate) const TABLES: &str = "CREATE TABLE IF NOT EXISTS kept (
  session TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  kind TEXT NOT NULL,
  value TEXT NOT NULL,
  PRIMARY KEY (session, kind)
) WITHOUT ROWID;";

impl Store {
    pub fn kept(&self, session: &str, kind: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row("SELECT value FROM kept WHERE session = ?1 AND kind = ?2", params![session, kind], |r| r.get(0))
            .optional()?)
    }

    /// `None`: nothing is held of that kind any more.
    pub fn set_kept(&self, session: &str, kind: &str, value: Option<&str>) -> Result<()> {
        match value {
            Some(v) => self.exec(
                "INSERT INTO kept (session, kind, value) VALUES (?1, ?2, ?3) \
                 ON CONFLICT (session, kind) DO UPDATE SET value = ?3",
                params![session, kind, v],
            )?,
            None => self.exec("DELETE FROM kept WHERE session = ?1 AND kind = ?2", params![session, kind])?,
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::Store;

    #[test]
    fn what_is_kept_is_read_back_by_the_next_to_open_the_store_and_goes_with_its_session() {
        let dir = tempfile::tempdir().expect("dir");
        let at = dir.path().join("s.db");
        let id = {
            let store = Store::open(&at).expect("open");
            let id = store.create("/w", "m", "ask").expect("session");
            store.set_kept(&id, "draft", Some("half")).expect("kept");
            store.set_kept(&id, "draft", Some("half a thought")).expect("kept again");
            id
        };
        let store = Store::open(&at).expect("open again");
        assert_eq!(store.kept(&id, "draft").expect("read").as_deref(), Some("half a thought"));
        assert_eq!(store.kept(&id, "queued").expect("read"), None);
        store.db.execute("DELETE FROM sessions WHERE id = ?1", [&id]).expect("deleted");
        assert_eq!(store.kept(&id, "draft").expect("read"), None);
    }
}
