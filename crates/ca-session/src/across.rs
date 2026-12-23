//! The sessions of every folder, for the view of all sessions, and what each has cost so far.
//!
//! The list is read by an index, a row at a time and only as far as it is asked for, so thousands of sessions cost no
//! more than those shown; nothing of a session's messages is read but how its last turn ended. What a session cost is
//! kept with it, added to as each turn's use is kept: reading it from the turns would read the whole session.

use ca_llm::money::Money;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Result, Store, Summary, row_summary};

/// What a session has cost so far, by the prices the person wrote (`models.prices`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cost {
    /// By the currency's label.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub by: Vec<(String, Money)>,
    /// Some of it is an estimate.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub approx: bool,
    /// Some turns' cost is not known, and not in it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
}

impl Cost {
    fn add(&mut self, usage: &Value) {
        let Some(cost) = Money::of_json(&usage["cost"]) else {
            self.partial = true;
            return;
        };
        let sum = self.of(usage);
        *sum = sum.plus(cost);
        self.approx |= usage["cost_approx"] == true;
    }

    fn less(&mut self, usage: &Value) {
        if let Some(cost) = Money::of_json(&usage["cost"]) {
            let sum = self.of(usage);
            *sum = sum.less(cost);
        }
    }

    fn of(&mut self, usage: &Value) -> &mut Money {
        let currency = usage["currency"].as_str().unwrap_or(ca_llm::money::CURRENCY);
        let at = self.by.iter().position(|(c, _)| c == currency).unwrap_or_else(|| {
            self.by.push((currency.to_string(), Money::ZERO));
            self.by.len() - 1
        });
        &mut self.by[at].1
    }

    /// As people read it: `$1.25`, `about $0.30`, `$0.30+` where some turns' cost is not known. None while none is.
    pub fn words(&self) -> Option<String> {
        if self.by.is_empty() {
            return None;
        }
        let sums: Vec<String> = self.by.iter().map(|(c, m)| m.words(c)).collect();
        let (about, more) = (if self.approx { "about " } else { "" }, if self.partial { "+" } else { "" });
        Some(format!("{about}{}{more}", sums.join(" + ")))
    }
}

/// How a session stands by the store alone.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Standing {
    /// What `Store::hold` was last given and not let go of.
    pub held: Option<String>,
    /// How its last turn ended, as kept with its request: `running` while nothing said how.
    pub ended: Option<String>,
    /// None for a session that has kept no turn since costs are added up.
    pub cost: Option<Cost>,
}

/// What a turn used was kept: the session's cost with it, `before` the use kept in the same place that this one
/// replaces. A session that has none yet is added up from its turns, once.
pub(crate) fn used(db: &Connection, id: &str, before: Option<&Value>, usage: &Value) -> Result<()> {
    let kept: Option<Option<String>> =
        db.query_row("SELECT cost FROM sessions WHERE id = ?1", [id], |r| r.get(0)).optional()?;
    let Some(kept) = kept else { return Ok(()) };
    let cost = match kept.and_then(|t| serde_json::from_str::<Cost>(&t).ok()) {
        Some(mut c) => {
            if let Some(b) = before {
                c.less(b);
            }
            c.add(usage);
            c
        }
        None => {
            // As `Store::turn_usages` finds them, by the session's own rows: its question may read the whole store's.
            let mut q = db.prepare(
                "SELECT m.usage, CASE WHEN m.usage IS NULL AND m.role = 'user' THEN m.details END
                   FROM messages m JOIN sessions s ON s.id = m.session
                 WHERE m.session = ?1 AND m.seq >= COALESCE(s.parent_seq, 0)",
            )?;
            let mut c = Cost::default();
            let read = |t: Option<String>| t.and_then(|t| serde_json::from_str::<Value>(&t).ok());
            for row in q.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))? {
                let (usage, details) = row?;
                let usage = read(usage).or_else(|| read(details).and_then(|d| d.get("usage").cloned()));
                if let Some(u) = usage.filter(Value::is_object) {
                    c.add(&u);
                }
            }
            c
        }
    };
    db.execute("UPDATE sessions SET cost = ?2 WHERE id = ?1", params![id, serde_json::to_string(&cost)?])?;
    Ok(())
}

impl Store {
    /// The sessions of every folder (of `folder` alone, when it is given) that have a message, newest first, given to
    /// `each` until it says false.
    pub fn newest(&self, folder: Option<&str>, mut each: impl FnMut(Summary) -> Result<bool>) -> Result<()> {
        let of = if folder.is_some() { "folder = ?1" } else { "?1 IS NULL" };
        let mut q = self.db.prepare_cached(&format!(
            "SELECT id, folder, title, model, mode, created, updated, messages, turns FROM sessions
               WHERE {of} AND messages > 0 ORDER BY updated DESC, rowid DESC"
        ))?;
        for s in q.query_map([folder], row_summary)? {
            if !each(s?)? {
                break;
            }
        }
        Ok(())
    }

    /// How a session stands, by the store: `turns` as its summary says.
    pub fn standing(&self, id: &str, turns: i64) -> Result<Standing> {
        let (held, cost): (Option<String>, Option<String>) = self
            .db
            .prepare_cached("SELECT held, cost FROM sessions WHERE id = ?1")?
            .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
            .unwrap_or_default();
        let details: Option<String> = self
            .db
            .prepare_cached(
                "SELECT details FROM messages WHERE session = ?1 AND seq =
                   (SELECT MIN(seq) FROM messages WHERE session = ?1 AND turn = ?2)",
            )?
            .query_row(params![id, turns], |r| r.get(0))
            .optional()?
            .flatten();
        let ended = details
            .and_then(|d| serde_json::from_str::<Value>(&d).ok())
            .and_then(|d| d["ended"].as_str().map(str::to_string));
        Ok(Standing { held, ended, cost: cost.and_then(|c| serde_json::from_str(&c).ok()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ca_llm::Message;
    use serde_json::json;

    fn asked(s: &Store, folder: &str, words: &str) -> String {
        let id = s.create(folder, "m", "ask").expect("create");
        s.append(&id, &Message::user(words), true).expect("append");
        id
    }

    fn turn(s: &Store, id: &str, usage: Value) -> i64 {
        let q = s.append(id, &Message::user("q"), true).expect("u");
        s.append(id, &Message::assistant("a"), false).expect("a");
        assert!(s.set_usage(id, q, &usage).expect("kept"));
        q
    }

    fn words(s: &Store, id: &str) -> Option<String> {
        s.standing(id, 1).expect("standing").cost.and_then(|c| c.words())
    }

    #[test]
    fn every_folders_sessions_are_read_newest_first_and_only_as_far_as_asked() {
        let s = Store::in_memory().expect("store");
        let ids = [asked(&s, "/a", "one"), asked(&s, "/b", "two"), asked(&s, "/a", "three")];
        s.create("/c", "m", "ask").expect("nothing said in it");
        for (n, id) in ids.iter().enumerate() {
            s.db.execute("UPDATE sessions SET updated = ?2 WHERE id = ?1", params![id, n as i64]).expect("time");
        }
        let read = |folder: Option<&str>, most: usize| {
            let mut out = Vec::new();
            s.newest(folder, |x| {
                out.push(x.title);
                Ok(out.len() < most)
            })
            .expect("read");
            out
        };
        assert_eq!(read(None, 9), ["three", "two", "one"]);
        assert_eq!(read(None, 2), ["three", "two"]);
        assert_eq!(read(Some("/a"), 9), ["three", "one"]);
        let plan: Vec<String> = s
            .db
            .prepare("EXPLAIN QUERY PLAN SELECT id FROM sessions WHERE messages > 0 ORDER BY updated DESC, rowid DESC")
            .and_then(|mut q| q.query_map([], |r| r.get(3))?.collect())
            .expect("plan");
        assert!(!plan.iter().any(|p| p.contains("TEMP B-TREE")), "by its index, not sorted: {plan:?}");
    }

    #[test]
    fn how_the_last_turn_ended_is_its_own_requests() {
        let s = Store::in_memory().expect("store");
        let id = asked(&s, "/a", "one");
        assert_eq!(s.standing(&id, 1).expect("s"), Standing::default());
        let mut f = serde_json::Map::new();
        f.insert("ended".into(), json!("running"));
        s.merge_details(&id, 0, &f).expect("marked");
        assert_eq!(s.standing(&id, 1).expect("s").ended.as_deref(), Some("running"));
        s.append(&id, &Message::user("two"), true).expect("u");
        assert_eq!(s.standing(&id, 2).expect("s").ended, None);
        s.hold(&id, Some("me")).expect("held");
        assert_eq!(s.standing(&id, 2).expect("s").held.as_deref(), Some("me"));
        assert_eq!(s.standing("none", 0).expect("s"), Standing::default());
    }

    #[test]
    fn a_sessions_cost_is_the_sum_of_its_turns_and_a_use_kept_again_is_counted_once() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/a", "m", "ask").expect("create");
        let q = turn(&s, &id, json!({"cost": 0.1, "currency": "$"}));
        assert_eq!(words(&s, &id).as_deref(), Some("$0.10"));
        s.set_usage(&id, q, &json!({"cost": 0.3, "currency": "$", "cost_approx": true})).expect("again");
        assert_eq!(words(&s, &id).as_deref(), Some("about $0.30"));
        turn(&s, &id, json!({"cost": 1, "currency": "$"}));
        turn(&s, &id, json!({"prompt": 5}));
        assert_eq!(words(&s, &id).as_deref(), Some("about $1.30+"), "a turn whose cost is not known");
        // A turn the model said nothing in keeps its use beside its request.
        let q = s.append(&id, &Message::user("stopped"), true).expect("u");
        let mut f = serde_json::Map::new();
        f.insert("usage".into(), json!({"cost": 2, "currency": "$"}));
        s.merge_details(&id, q, &f).expect("kept");
        assert_eq!(words(&s, &id).as_deref(), Some("about $3.30+"));
        // Another field changed there adds nothing.
        let mut f = serde_json::Map::new();
        f.insert("ended".into(), json!("stopped"));
        s.merge_details(&id, q, &f).expect("kept");
        assert_eq!(words(&s, &id).as_deref(), Some("about $3.30+"));
    }

    #[test]
    fn a_session_from_before_costs_were_added_up_is_added_up_once_and_a_fork_counts_its_own_turns() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/a", "m", "ask").expect("create");
        turn(&s, &id, json!({"cost": 1, "currency": "$"}));
        s.db.execute("UPDATE sessions SET cost = NULL", []).expect("as before");
        assert_eq!(words(&s, &id), None);
        turn(&s, &id, json!({"cost": 2, "currency": "$"}));
        assert_eq!(words(&s, &id).as_deref(), Some("$3.00"));
        let fork = s.fork(&id, None).expect("fork");
        assert_eq!(words(&s, &fork), None);
        turn(&s, &fork, json!({"cost": 5, "currency": "EUR"}));
        assert_eq!(words(&s, &fork).as_deref(), Some("5.00 EUR"));
    }
}
