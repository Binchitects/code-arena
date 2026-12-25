//! The one list out of two sources: the computer's sessions and Arena's chats, joined by the chat's id, each row with
//! the way it goes (docs/phone-protocol.md, One list out of two). Lane K's. Nothing is joined yet: the list is empty.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::Core;
use crate::words;

/// What of the page's this part answers.
pub const PAGE: &[&str] = &["phone_list", "phone_find", "page_draft", "page_seen", "page_computer"];

/// What the list holds in memory.
#[derive(Default)]
pub struct List {}

/// How a row is reached now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Goes {
    /// Through the computer that answers now.
    Computer { session: String },
    /// Through Arena.
    Arena { chat: String },
    /// Neither answers: what is kept can be read.
    Kept,
}

/// A chat as Arena's list has it: what lane H tells the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chat {
    pub id: String,
    pub title: String,
    pub updated: i64,
    /// Arena's id of its last message.
    pub last: Option<String>,
    /// The start of the last answer.
    pub first: Option<String>,
    /// Another program works in it, by its name.
    pub held: Option<String>,
}

/// The row of a session of the computer.
pub fn row_of_session(session: &str) -> String {
    format!("s:{session}")
}

/// The row of a chat that is in Arena alone.
pub fn row_of_chat(chat: &str) -> String {
    format!("c:{chat}")
}

impl List {
    /// Which way what the person does with a row goes now. None: there is no such row.
    pub fn goes(&self, _row: &str) -> Option<Goes> {
        None
    }

    /// The row a chat is shown in: its own, or its session's.
    pub fn row_of(&self, chat: &str) -> String {
        row_of_chat(chat)
    }
}

/// The computer told rows (`phone_list`, asked for or by itself), or none is reachable any more (`computer_gone`).
pub async fn computer(_core: &Arc<Core>, _id: &str, _m: &Value) {}
pub async fn computer_gone(_core: &Arc<Core>, _id: &str) {}

/// Arena told its chats: all of them (`anew`), or those that changed.
pub async fn arena(_core: &Arc<Core>, _anew: bool, _chats: Vec<Chat>, _gone: Vec<String>) {}
pub async fn arena_gone(_core: &Arc<Core>) {}

pub async fn page(core: &Arc<Core>, m: &Value) {
    let text = |k: &str| m[k].as_str().unwrap_or("");
    match text("type") {
        "phone_list" => {
            core.calls
                .page(&json!({"type": "phone_list", "n": m["n"], "part": "first", "rows": [], "at": core.clock.now()}));
        }
        "phone_find" => core.calls.page(&json!({
            "type": "phone_find", "n": m["n"], "words": m["words"], "way": "kept", "hits": [], "error": words::NOT_YET,
        })),
        "page_draft" => {
            if core.keep.set_draft(text("row"), text("text")).await.is_err() {
                core.note(m, words::NOT_KEPT);
            }
        }
        _ => core.note(m, words::NOT_YET),
    }
}

/// A core without an engine, for the tests of the lists: its page's lines written down.
#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod stand_in {
    use std::path::Path;
    use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, OnceLock, Weak};
    use std::time::{Duration, Instant};

    use serde_json::{Value, json};

    use crate::{Calls, Clock, Core, Folder, Keep, Key, Setup, Shell, held};

    #[derive(Default)]
    struct Seen(Mutex<Vec<Value>>);

    impl Shell for Seen {
        fn to_page(&self, lines: &str) {
            held(&self.0).extend(lines.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()));
        }
        fn to_shell(&self, _: &str) {}
        fn sign(&self, _: u64, _: Key, _: u64, _: &[u8]) {}
        fn wrap(&self, _: u64, _: bool, _: &[u8]) {}
    }

    /// A clock that says what the test says.
    #[derive(Default)]
    pub struct Hand(AtomicI64);

    impl Clock for Hand {
        fn now(&self) -> i64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    pub struct Phone {
        pub core: Arc<Core>,
        pub clock: Arc<Hand>,
        seen: Arc<Seen>,
        marks: AtomicU64,
    }

    impl Phone {
        /// The app started on `folder`, at `now`.
        pub fn start(folder: &Path, now: i64) -> Phone {
            let seen = Arc::new(Seen::default());
            let clock = Arc::new(Hand(AtomicI64::new(now)));
            let setup = json!({"folder": folder, "name": "Pixel 8", "app": "2.13.0"});
            let setup: Setup = serde_json::from_value(setup).unwrap();
            let folder = Folder::new(setup.folder.clone());
            let core = Arc::new(Core {
                setup,
                keep: Keep::start(folder.kept(), || {}).unwrap(),
                folder,
                clock: clock.clone(),
                calls: Calls::start(seen.clone(), || {}),
                line: Default::default(),
                list: Default::default(),
                arena: Default::default(),
                runtime: tokio::runtime::Handle::current(),
                inner: Weak::new(),
                roots: OnceLock::new(),
                dropped: AtomicU64::new(0),
            });
            Phone { core, clock, seen, marks: AtomicU64::new(0) }
        }

        pub fn at(&self, now: i64) {
            self.clock.0.store(now, Ordering::SeqCst);
        }

        /// The first line for the page `is` holds for, waited for, and taken with all before it.
        pub async fn page(&self, is: impl Fn(&Value) -> bool) -> Value {
            let until = Instant::now() + Duration::from_secs(30);
            loop {
                {
                    let mut seen = held(&self.seen.0);
                    if let Some(at) = seen.iter().position(&is) {
                        return seen.drain(..=at).next_back().unwrap();
                    }
                    assert!(Instant::now() < until, "it did not come: {seen:?}");
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }

        /// Every line for the page that was said until now and not taken.
        pub async fn told(&self) -> Vec<Value> {
            let mark = format!("mark {}", self.marks.fetch_add(1, Ordering::SeqCst));
            self.core.calls.page(&json!({"type": "app_words", "text": mark}));
            let until = Instant::now() + Duration::from_secs(30);
            loop {
                {
                    let mut seen = held(&self.seen.0);
                    if let Some(at) = seen.iter().position(|m| m["text"] == mark.as_str()) {
                        let mut all: Vec<Value> = seen.drain(..=at).collect();
                        all.pop();
                        return all;
                    }
                    assert!(Instant::now() < until, "the mark did not come");
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }
    }

    impl Drop for Phone {
        fn drop(&mut self) {
            self.core.calls.stop();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::stand_in::Phone;
    use super::*;

    const PC: &str = "f9c02884";

    fn session(id: &str, updated: i64, chat: Option<&str>) -> Value {
        json!({"id": id, "session": id, "kind": "chat", "state": "idle", "title": format!("Session {id}"),
            "folder": "/home/sara/shop", "updated": updated, "chat": chat, "upto": chat.map(|_| "5"),
            "open": "window", "follow": true, "write": true})
    }

    fn first(rows: &[Value]) -> Value {
        json!({"type": "phone_list", "part": "first", "rows": rows, "at": 1})
    }

    fn change(rows: &[Value], gone: &[&str]) -> Value {
        json!({"type": "phone_list", "part": "change", "rows": rows, "gone": gone, "at": 1})
    }

    fn chat(id: &str, updated: i64) -> Chat {
        Chat {
            id: id.into(),
            title: format!("Chat {id}"),
            updated,
            last: Some("5".into()),
            first: Some("Drei.".into()),
            held: None,
        }
    }

    async fn asked(p: &Phone, m: Value) -> Value {
        page(&p.core, &m).await;
        p.page(|l| l["type"] == m["type"] && l["n"] == m["n"]).await
    }

    fn names(m: &Value) -> Vec<&str> {
        m["rows"].as_array().unwrap().iter().map(|r| r["row"].as_str().unwrap()).collect()
    }

    fn row<'a>(m: &'a Value, name: &str) -> &'a Value {
        m["rows"].as_array().unwrap().iter().find(|r| r["row"] == name).unwrap_or_else(|| panic!("no {name} in {m}"))
    }

    // ---- the rules of safety ----

    /// No way is named that does not answer now: what the person does with a row would be lost, or go astray.
    #[tokio::test]
    async fn a_way_is_named_only_while_it_answers() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        let c = &p.core;
        assert_eq!(c.list.goes("s:1"), None);
        computer(c, PC, &first(&[session("1", 9, Some("7")), session("2", 8, None)])).await;
        arena(c, true, vec![chat("7", 9), chat("8", 5)], vec![]).await;
        let goes = |row: &str| c.list.goes(row);
        let to = |s: &str| Some(Goes::Computer { session: s.into() });
        let through = |s: &str| Some(Goes::Arena { chat: s.into() });
        assert_eq!((goes("s:1"), goes("s:2"), goes("c:8")), (to("1"), to("2"), through("8")));
        computer_gone(c, PC).await;
        assert_eq!((goes("s:1"), goes("s:2"), goes("c:8")), (through("7"), Some(Goes::Kept), through("8")));
        arena_gone(c).await;
        assert_eq!((goes("s:1"), goes("s:2"), goes("c:8")), (Some(Goes::Kept), Some(Goes::Kept), Some(Goes::Kept)));
        computer(c, PC, &change(&[], &[])).await;
        assert_eq!((goes("s:1"), goes("c:8")), (to("1"), Some(Goes::Kept)));
        for none in ["", "s:", "c:", "x", "j:nobody"] {
            assert_eq!(goes(none), None, "{none:?}");
        }
        // A session of the chat that nobody knows here, with the computer away: no such row.
        computer_gone(c, PC).await;
        assert_eq!((goes("s:99"), goes("c:99")), (None, None));
    }

    /// Another computer that goes takes nothing of the one that is shown.
    #[tokio::test]
    async fn another_computers_going_does_not_take_the_shown_one_away() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        computer(&p.core, PC, &first(&[session("1", 9, None)])).await;
        computer_gone(&p.core, "another").await;
        assert_eq!(p.core.list.goes("s:1"), Some(Goes::Computer { session: "1".into() }));
    }

    #[tokio::test]
    async fn a_chat_on_both_sides_is_one_row_with_one_name() {
        let dir = tempfile::tempdir().unwrap();
        {
            let p = Phone::start(dir.path(), 1000);
            computer(&p.core, PC, &first(&[session("1", 9, Some("7"))])).await;
            arena(&p.core, true, vec![chat("7", 12)], vec![]).await;
            let list = asked(&p, json!({"type": "phone_list", "n": 1})).await;
            assert_eq!((names(&list), &row(&list, "s:1")["way"]), (vec!["s:1"], &json!("computer")));
            assert_eq!(p.core.list.row_of("7"), "s:1");
            computer_gone(&p.core, PC).await;
            let told = p.page(|m| m["part"] == "change").await;
            assert_eq!((names(&told), &row(&told, "s:1")["way"]), (vec!["s:1"], &json!("arena")));
            assert!(told["gone"].as_array().is_none_or(Vec::is_empty), "{told}");
        }
        // After a start, before the computer or Arena has said a word.
        let p = Phone::start(dir.path(), 2000);
        let list = asked(&p, json!({"type": "phone_list", "n": 2})).await;
        assert_eq!((names(&list), &row(&list, "s:1")["way"]), (vec!["s:1"], &json!("kept")));
        assert_eq!((p.core.list.row_of("7"), p.core.list.goes("s:1")), ("s:1".into(), Some(Goes::Kept)));
        assert_eq!((&list["old"], &list["at"]), (&json!(true), &json!(1000)));
        arena(&p.core, true, vec![chat("7", 12)], vec![]).await;
        assert_eq!(p.core.list.goes("s:1"), Some(Goes::Arena { chat: "7".into() }));
    }

    /// The chat of Arena's that gets a session: the row says its old name, what the person wrote is under the new one, and
    /// both names lead to it.
    #[tokio::test]
    async fn a_chat_that_gets_a_session_takes_what_was_written_along() {
        let dir = tempfile::tempdir().unwrap();
        let p = Phone::start(dir.path(), 1000);
        arena(&p.core, true, vec![chat("7", 9)], vec![]).await;
        assert_eq!(names(&asked(&p, json!({"type": "phone_list", "n": 1})).await), ["c:7"]);
        page(&p.core, &json!({"type": "page_draft", "row": "c:7", "text": "halb"})).await;
        computer(&p.core, PC, &first(&[session("1", 9, Some("7"))])).await;
        let told = p.page(|m| m["part"] == "change").await;
        assert_eq!((names(&told), &told["gone"]), (vec!["s:1"], &json!(["c:7"])));
        assert_eq!(row(&told, "s:1")["was"], "c:7");
        assert_eq!(p.core.keep.draft("s:1").await.unwrap().as_deref(), Some("halb"));
        // A line that was on its way under the old name.
        page(&p.core, &json!({"type": "page_draft", "row": "c:7", "text": "halb und halb"})).await;
        assert_eq!(p.core.keep.draft("s:1").await.unwrap().as_deref(), Some("halb und halb"));
        assert_eq!(p.core.list.goes("c:7"), Some(Goes::Computer { session: "1".into() }));
    }
}
