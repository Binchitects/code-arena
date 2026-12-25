//! The IDEs that are open, as the process that stays knows them: each one's folder and how its work stands. No title,
//! no command and no words of a chat come up, and only two words go down.

use std::io::Write;
use std::net::TcpStream;

use ca_pets::state::{Now, State};
use serde_json::{Value, json};

/// The most a line from an IDE may take.
pub const MOST: u64 = 4096;

/// What an IDE says.
#[derive(Clone, Debug, PartialEq)]
pub enum Up {
    Now(Now),
    /// It works in another folder now.
    Folder(String),
    /// The person's settings changed.
    Settings,
}

/// A line of an IDE's, or none for one that means nothing here.
pub fn up(line: &str) -> Option<Up> {
    let v: Value = serde_json::from_str(line).ok()?;
    if let Some(folder) = v["folder"].as_str() {
        return Some(Up::Folder(folder.to_string()));
    }
    if v["settings"] == true {
        return Some(Up::Settings);
    }
    let now = &v["now"];
    Some(Up::Now(Now {
        state: State::parse(now["state"].as_str()?)?,
        count: u32::try_from(now["count"].as_u64()?).ok()?,
        since: now["since"].as_u64()?,
    }))
}

/// What an IDE is told; nothing else can be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    /// Its own PET shown: there is no card here.
    Card,
    /// Its window brought to the front.
    Show,
}

impl Do {
    pub fn line(self) -> String {
        json!({"do": if self == Do::Card { "card" } else { "show" }}).to_string()
    }

    /// What a line from the process that stays asks an IDE for.
    pub fn of(line: &str) -> Option<Do> {
        let v: Value = serde_json::from_str(line).ok()?;
        match v["do"].as_str()? {
            "card" => Some(Do::Card),
            "show" => Some(Do::Show),
            _ => None,
        }
    }
}

/// One that joined.
#[derive(Debug)]
pub struct Ide {
    pub id: u64,
    pub out: TcpStream,
    pub folder: String,
    pub now: Option<Now>,
}

impl Ide {
    pub fn tell(&self, what: Do) {
        let _ = (&self.out).write_all(format!("{}\n", what.line()).as_bytes());
    }

    /// Its folder's own name.
    pub fn name(&self) -> String {
        name(&self.folder)
    }

    /// Its row on the card.
    pub fn row(&self) -> Value {
        let now = self.now.unwrap_or(Now { state: State::Idle, count: 0, since: 0 });
        json!({"id": self.id.to_string(), "folder": self.name(), "state": now.state.name(), "count": now.count,
            "since": now.since})
    }
}

/// The last part of a folder's path.
pub fn name(folder: &str) -> String {
    let last = std::path::Path::new(folder).file_name().map(|n| n.to_string_lossy().into_owned());
    ca_pets::names::line(&last.unwrap_or_else(|| folder.to_string()), 60)
}

/// The most urgent of all, its number that of every one in that state.
pub fn all(nows: &[Now]) -> Now {
    let Some(first) = ca_pets::state::first(nows) else { return Now { state: State::Idle, count: 0, since: 0 } };
    let count = nows.iter().filter(|n| n.state == first.state).map(|n| n.count).fold(0, u32::saturating_add);
    Now { count, ..first }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_one_of_three_things_or_nothing() {
        let now = Now { state: State::Asks, count: 2, since: 5 };
        assert_eq!(up(r#"{"now":{"state":"asks","count":2,"since":5}}"#), Some(Up::Now(now)));
        assert_eq!(up(r#"{"folder":"/w"}"#), Some(Up::Folder("/w".into())));
        assert_eq!(up(r#"{"settings":true}"#), Some(Up::Settings));
        for no in ["", "[]", "{}", r#"{"now":{"state":"rm","count":1,"since":1}}"#, r#"{"title":"x"}"#] {
            assert_eq!(up(no), None, "{no}");
        }
    }

    #[test]
    fn an_ide_can_be_asked_for_its_window_and_its_pet_and_nothing_else() {
        for what in [Do::Card, Do::Show] {
            assert_eq!(Do::of(&what.line()), Some(what));
        }
        for no in [
            r#"{"do":"quit"}"#,
            r#"{"do":["show"]}"#,
            r#"{"type":"job_answer","answer":"yes"}"#,
            r#"{"verb":"show"}"#,
            "show",
        ] {
            assert_eq!(Do::of(no), None, "{no}");
        }
    }

    #[test]
    fn the_most_urgent_is_said_with_the_number_of_all_that_are_so() {
        let of = |state, count, since| Now { state, count, since };
        let nows = [of(State::Working, 1, 3), of(State::Asks, 2, 9), of(State::Asks, 1, 7), of(State::Idle, 0, 1)];
        assert_eq!(all(&nows), of(State::Asks, 3, 7));
        assert_eq!(all(&[]).state, State::Idle);
        assert_eq!(name("/home/a/arena"), "arena");
    }
}
