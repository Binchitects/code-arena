//! The sessions of every folder in the window (the Sessions view's All Folders): `overview` lists them.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver.
//!
//! - `sessions_all{words?, state?, limit?}` -> `sessions_all{words, state, items, more, all}`: newest first, each
//!   `{id, title, folder, model, state, updated, age, messages, turns, resume, current, since?, open?: {pid, face},
//!   cost?: {words, by, approx, partial}}`, `state` one of `working`, `waiting`, `idle`, `interrupted`. `all` is false
//!   for a page and an editor, which are shown their folder's sessions only. Answered while a turn runs too, by a
//!   connection of its own: no turn waits for it.
//! - `session_window{id}` -> `session_window{id, error?}`: a window of its own opened on a session, the one worked in
//!   here left as it is. `error` says why not: a program has it open, its folder went, or this driver's window is on
//!   another computer (it then names the command). A page and an editor are refused.

use serde_json::{Value, json};

use crate::ide_ext::{Area, Rule, Shared, kind, send};
use crate::overview::{self, Filter, Running, State};

/// This area in the driver.
pub struct Here;

/// The sessions one reply holds when none is said.
const SHOWN: usize = 200;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[("sessions_all", Rule::Turn), ("session_window", Rule::Turn)];

    fn shared(sh: &Shared, m: &Value) -> bool {
        let answer = match kind(m) {
            "sessions_all" => listed,
            "session_window" => window,
            _ => return false,
        };
        let (sh, m) = (sh.clone(), m.clone());
        tokio::task::spawn_blocking(move || {
            let reply = answer(&sh.paths.data, &sh.folder, &sh.session, overview::sees_all(), &m);
            send(&sh.out, reply);
        });
        true
    }
}

fn listed(data: &std::path::Path, folder: &str, current: &str, all: bool, m: &Value) -> Value {
    let words = m["words"].as_str().unwrap_or("");
    let f = Filter {
        folder: (!all).then(|| folder.to_string()),
        words: Filter::words_of(words),
        state: m["state"].as_str().and_then(State::of),
        limit: m["limit"].as_u64().map_or(SHOWN, |n| n as usize).clamp(1, overview::MOST),
    };
    let found =
        overview::store(data).and_then(|s| Ok(overview::list(&s, &Running::read(data), &f)?)).unwrap_or_else(|e| {
            crate::log::line(&format!("The sessions could not be listed: {e:#}"));
            overview::List::default()
        });
    let now = chrono::Utc::now().timestamp_millis();
    let items: Vec<Value> = found
        .rows
        .iter()
        .map(|r| {
            let mut v = overview::json_of(r, now);
            v["current"] = json!(r.session.id == current);
            v
        })
        .collect();
    json!({"type": "sessions_all", "words": words, "state": f.state.map(State::name), "items": items,
        "more": found.more, "all": all})
}

fn window(data: &std::path::Path, _folder: &str, current: &str, all: bool, m: &Value) -> Value {
    let id = m["id"].as_str().unwrap_or("");
    let opened = || -> Result<(), String> {
        if !all {
            return Err("Only the window opens another session in a window of its own.".into());
        }
        if id == current {
            return Err("It is the session open here.".into());
        }
        let store = overview::store(data).map_err(|e| e.to_string())?;
        let summary = store.summary(id).map_err(|_| "That session is not there any more.".to_string())?;
        let mut row = Running::read(data).row(&store, summary).map_err(|e| e.to_string())?;
        // One a phone's driver has at rest is let go of there for the window that opens it (`phone/lend/line.rs`).
        if row.state == State::Idle && row.open.as_ref().and_then(|o| o.face.as_deref()) == Some(overview::face::PHONE)
        {
            row.open = None;
        }
        overview::may_open(&row)?;
        if crate::remote_face::serving() {
            let how = overview::resume_command(&row.session);
            return Err(format!("This window is on another computer. In a terminal on the host: {how}"));
        }
        overview::open_window(&row)
    };
    match opened() {
        Ok(()) => json!({"type": "session_window", "id": id}),
        Err(e) => json!({"type": "session_window", "id": id, "error": e}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ca_llm::Message;

    #[test]
    fn a_page_and_an_editor_are_shown_their_folders_sessions_and_open_no_window() {
        let d = tempfile::tempdir().expect("temp");
        let s = overview::store(d.path()).expect("store");
        let ids: Vec<String> = ["/a", "/b"]
            .iter()
            .map(|f| {
                let id = s.create(f, "m", "ask").expect("create");
                s.append(&id, &Message::user(format!("work in {f}")), true).expect("append");
                id
            })
            .collect();
        let titles = |all: bool| {
            let r = listed(d.path(), "/a", &ids[0], all, &json!({"words": "work"}));
            assert_eq!(
                (r["all"].clone(), r["more"].clone(), r["words"].clone()),
                (json!(all), json!(false), json!("work"))
            );
            r["items"]
                .as_array()
                .expect("items")
                .iter()
                .map(|i| (i["title"].clone(), i["current"].clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(titles(false), [(json!("work in /a"), json!(true))]);
        assert_eq!(titles(true).len(), 2);
        let open = |all: bool, id: &str| {
            let r = window(d.path(), "/a", &ids[0], all, &json!({"id": id}));
            r["error"].as_str().expect("refused").to_string()
        };
        assert!(open(false, &ids[1]).starts_with("Only the window"));
        assert!(open(true, &ids[0]).contains("open here"));
        assert!(open(true, "none").contains("not there any more"));
        assert!(open(true, &ids[1]).contains("not there any more: /b"), "its folder is none");
    }
}
