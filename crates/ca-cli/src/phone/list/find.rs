//! The search (`phone_find`) in the titles, the text and the folders of all sessions: those whose title holds every
//! word first, then the messages, the best match first, then those whose folder does. A hit in a message says its turn,
//! where the phone opens the thread.
//!
//! Titles and folders are read through, some ten thousand in a moment; the text is found by its index. A word that is in
//! most messages takes long all the same, so whoever asks can end it ([`Stop`]): what was found until then is told, with
//! why there is no more.

use std::collections::HashSet;

use ca_phone::wire::limits::PAGE;
use ca_phone::wire::names::Way;
use ca_phone::wire::shape;
use ca_session::{SessionError, Stop, Store, Summary};
use serde_json::{Value, json};

use crate::overview::{self, Filter};

/// The hits of one answer.
const HITS: usize = 50;
/// The most sessions found by their title, and by their folder.
const NAMED: usize = 1000;
/// The deepest place in the hits that is asked for.
const DEEPEST: usize = 100_000;

pub const LATE: &str = "The search did not end in time: a word that is rarer, or more of them, finds sooner.";
pub const OTHER: &str = "Another search was begun.";

/// Where an answer goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Titles(usize),
    Text(usize),
    Folders(usize),
}

impl Place {
    fn of(after: &str) -> Option<Place> {
        let digits = after.get(1..).filter(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))?;
        let n = digits.parse().ok().filter(|n| *n <= DEEPEST)?;
        match after.as_bytes()[0] {
            b't' => Some(Place::Titles(n)),
            b'm' => Some(Place::Text(n)),
            b'f' => Some(Place::Folders(n)),
            _ => None,
        }
    }

    fn text(self) -> String {
        match self {
            Place::Titles(n) => format!("t{n}"),
            Place::Text(n) => format!("m{n}"),
            Place::Folders(n) => format!("f{n}"),
        }
    }
}

/// The answer to `phone_find{words, after?}`; none for an `after` that no answer of ours gave.
pub fn find(store: &Store, words: &str, after: Option<&str>, stop: &Stop) -> Option<Value> {
    let place = match after {
        None => Place::Titles(0),
        Some(a) => Place::of(a)?,
    };
    let mut out = Hits::default();
    let (next, error) = match gather(store, words, place, stop, &mut out) {
        Ok(next) => (next.filter(|p| !matches!(p, Place::Text(n) if *n > DEEPEST)), None),
        Err(SessionError::Stopped) => (None, Some(LATE.to_string())),
        Err(e) => {
            crate::log::line(&format!("A phone's search could not be done: {e}"));
            (None, Some("The sessions could not be searched just now.".into()))
        }
    };
    Some(json!({"type": "phone_find", "words": words, "hits": out.all, "after": next.map(Place::text), "error": error}))
}

/// Fills `out` from `place` on; where the next answer goes on, when there is more.
fn gather(
    store: &Store,
    words: &str,
    place: Place,
    stop: &Stop,
    out: &mut Hits,
) -> Result<Option<Place>, SessionError> {
    let looked = Filter::words_of(words);
    if looked.is_empty() {
        return Ok(None);
    }
    let mut place = place;
    let mut folders = None;
    if let Place::Titles(from) = place {
        let (titles, by_folder) = named(store, &looked, stop)?;
        folders = Some(by_folder);
        for (n, s) in titles.iter().enumerate().skip(from) {
            if !out.takes(hit(s, &s.title, None, s.updated)) {
                return Ok(Some(Place::Titles(n)));
            }
        }
        place = Place::Text(0);
    }
    if let Place::Text(from) = place {
        let mut seen = HashSet::new();
        let mut at = from;
        loop {
            let (hits, more) = store.find(words, at, HITS, stop)?;
            for h in hits {
                // A turn is opened whole: one hit of it is enough in an answer.
                if !seen.insert((h.session.clone(), h.turn)) {
                    continue;
                }
                let Ok(s) = store.summary(&h.session) else { continue };
                if !out.takes(hit(&s, &h.text, Some(h.turn), h.at)) {
                    return Ok(Some(Place::Text(h.place)));
                }
            }
            if !more {
                break;
            }
            at += HITS;
        }
        place = Place::Folders(0);
    }
    if let Place::Folders(from) = place {
        let folders = match folders {
            Some(f) => f,
            None => named(store, &looked, stop)?.1,
        };
        for (n, s) in folders.iter().enumerate().skip(from) {
            if !out.takes(hit(s, &overview::shown(&s.folder), None, s.updated)) {
                return Ok(Some(Place::Folders(n)));
            }
        }
    }
    Ok(None)
}

/// The sessions whose title holds every word, and those whose title and folder do together, newest first.
fn named(store: &Store, looked: &[String], stop: &Stop) -> Result<(Vec<Summary>, Vec<Summary>), SessionError> {
    let (mut titles, mut folders) = (Vec::new(), Vec::new());
    store.newest(None, |s| {
        if stop.asked() {
            return Err(SessionError::Stopped);
        }
        let title = s.title.to_lowercase();
        if looked.iter().all(|w| title.contains(w)) {
            titles.push(s);
            return Ok(titles.len() < NAMED);
        }
        let folder = s.folder.to_lowercase();
        if folders.len() < NAMED && looked.iter().all(|w| title.contains(w) || folder.contains(w)) {
            folders.push(s);
        }
        Ok(true)
    })?;
    Ok((titles, folders))
}

/// A hit as the protocol has it: `text` in one line.
fn hit(s: &Summary, text: &str, turn: Option<i64>, at: i64) -> Value {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let hit = json!({"session": s.id, "title": s.title, "folder": overview::shown(&s.folder), "turn": turn,
        "text": text, "at": at});
    let all = json!({"type": "phone_find", "words": "", "hits": [hit]});
    let mut told = shape::tell(Way::ComputerToPhone, &all).unwrap_or_default();
    told["hits"].as_array_mut().and_then(Vec::pop).unwrap_or_default()
}

#[derive(Default)]
struct Hits {
    all: Vec<Value>,
    bytes: usize,
}

impl Hits {
    /// Whether there was room for it.
    fn takes(&mut self, hit: Value) -> bool {
        let bytes = hit.to_string().len() + 1;
        let room = self.all.is_empty() || self.all.len() < HITS && self.bytes + bytes < PAGE / 2;
        if room {
            self.bytes += bytes;
            self.all.push(hit);
        }
        room
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ca_llm::Message;

    #[test]
    fn where_an_answer_goes_on_is_read_back_and_nothing_else_is() {
        for p in [Place::Titles(0), Place::Text(120), Place::Folders(DEEPEST)] {
            assert_eq!(Place::of(&p.text()), Some(p));
        }
        for t in ["", "t", "x1", "t+1", "t1 ", "é1", "m100001", "m99999999999999999999999"] {
            assert_eq!(Place::of(t), None, "{t:?}");
        }
    }

    #[test]
    fn a_search_that_is_ended_tells_what_it_found_and_why_there_is_no_more() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        s.append(&id, &Message::user("the parser"), true).expect("append");
        let stop = s.stop();
        stop.now();
        let a = find(&s, "parser", None, &stop).expect("answered");
        assert_eq!((&a["hits"], &a["error"], &a["after"]), (&json!([]), &json!(LATE), &Value::Null));
        let a = find(&s, "parser", None, &s.stop()).expect("answered");
        assert_eq!((a["hits"].as_array().map(Vec::len), &a["error"]), (Some(2), &Value::Null), "{a}");
    }
}
