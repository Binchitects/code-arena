//! The lines of `-p --output stream-json`: what other programs read a run by.
//!
//! The format is a promise, written down in `docs/stream-json.md` with what may change in it. Every kind of line and
//! every field of it is named here once, a line is said through [`say`] (a result through [`write`]) and nothing else, and a test holds the page to
//! these names: a kind or a field that is not written down fails it.

use std::io::Write as _;
use std::time::Duration;

use ca_agent::{Call, Events};
use ca_tools::Output;
use serde_json::{Value, json};

/// The number of the format, in the `start` line. It goes up only when a reader of the format before would read
/// something wrongly: a new kind of line or a new field does not change it.
pub const FORMAT: u32 = 1;

/// The most characters of a tool's output that its line holds.
const MOST_OUTPUT: usize = 2000;

macro_rules! kinds {
    ($($kind:ident $name:literal $fields:expr;)*) => {
        /// A kind of line.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Kind { $($kind),* }

        impl Kind {
            #[cfg(test)]
            const ALL: &'static [Kind] = &[$(Kind::$kind),*];

            /// Its `type`.
            fn name(self) -> &'static str {
                match self { $(Kind::$kind => $name),* }
            }

            /// Every field it may have, besides `type`.
            fn fields(self) -> &'static [&'static str] {
                match self { $(Kind::$kind => &$fields),* }
            }
        }
    };
}

kinds! {
    Start "start" ["format", "session", "model", "edition"];
    Text "text" ["text"];
    Thinking "thinking" ["text"];
    Notice "notice" ["text"];
    ToolStart "tool_start" ["id", "name", "subject"];
    ToolEnd "tool_end" ["id", "name", "subject", "is_error", "output", "ms"];
    StepEnd "step_end" [];
    Result "result" ["result", "is_error", "exit_reason", "session", "model", "needs_decision", "unfinished", "usage",
        "duration_ms", "steps", "tool_calls", "cost", "currency", "cost_approx", "benchmark"];
}

/// A line as it is written: `body`'s fields and its kind.
pub fn line(kind: Kind, mut body: Value) -> Value {
    if let Some(o) = body.as_object() {
        // Said while the program is built and tested, not in a person's run.
        let new = o.keys().find(|k| !kind.fields().contains(&k.as_str()));
        debug_assert!(new.is_none(), "{new:?} of {kind:?} is in neither this module nor docs/stream-json.md");
    }
    body["type"] = json!(kind.name());
    body
}

/// Says one line on standard output, at once.
pub fn say(kind: Kind, body: Value) {
    write(&line(kind, body));
}

/// Writes a line that is made already: a result, which a run that is kept going keeps before it is said.
pub fn write(line: &Value) {
    let mut o = std::io::stdout().lock();
    let _ = writeln!(o, "{line}");
    let _ = o.flush();
}

/// A turn's events as lines.
pub struct Lines;

impl Events for Lines {
    fn text(&mut self, d: &str) {
        say(Kind::Text, json!({"text": d}));
    }
    fn reasoning(&mut self, d: &str) {
        say(Kind::Thinking, json!({"text": d}));
    }
    fn notice(&mut self, t: &str) {
        say(Kind::Notice, json!({"text": t}));
    }
    fn tool_start(&mut self, call: &Call<'_>) {
        say(Kind::ToolStart, json!({"id": call.id, "name": call.name, "subject": call.subject}));
    }
    fn tool_end(&mut self, call: &Call<'_>, o: &Output, took: Duration) {
        let shown: String = ca_tools::untrusted::bare(&o.text).chars().take(MOST_OUTPUT).collect();
        say(
            Kind::ToolEnd,
            json!({
                "id": call.id, "name": call.name, "subject": call.subject, "is_error": o.is_error,
                "output": shown, "ms": took.as_millis() as u64,
            }),
        );
    }
    fn step_end(&mut self) {
        say(Kind::StepEnd, json!({}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = include_str!("../../../docs/stream-json.md");

    /// The page's kinds, each with the fields its table names: a heading "### `KIND`", and rows that begin "| `FIELD` |".
    fn written() -> Vec<(String, Vec<String>)> {
        let mut all: Vec<(String, Vec<String>)> = Vec::new();
        let mut within = false;
        for l in PAGE.lines() {
            if let Some(kind) = l.strip_prefix("### `").and_then(|r| r.strip_suffix('`')) {
                all.push((kind.to_string(), Vec::new()));
                within = true;
            } else if l.starts_with('#') {
                within = false;
            } else if within
                && let Some((field, _)) = l.strip_prefix("| `").and_then(|r| r.split_once("` |"))
                && let Some((_, fields)) = all.last_mut()
            {
                fields.push(field.to_string());
            }
        }
        all
    }

    #[test]
    fn every_kind_of_line_and_every_field_is_written_down_and_the_page_names_no_other() {
        let written = written();
        let names: Vec<&str> = Kind::ALL.iter().map(|k| k.name()).collect();
        assert_eq!(written.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), names);
        for (kind, (_, fields)) in Kind::ALL.iter().zip(&written) {
            let (mut said, mut told) = (fields.clone(), kind.fields().to_vec());
            said.sort_unstable();
            told.sort_unstable();
            assert_eq!(said, told, "the fields of {kind:?} in docs/stream-json.md");
        }
        assert!(PAGE.contains(&format!("The format is number {FORMAT}.")), "the page says which format it describes");
    }

    #[test]
    fn a_run_says_its_lines_through_this_module_alone() {
        let code = include_str!("run.rs");
        assert!(!code.contains("\"type\":") && !code.contains("[\"type\"]"), "run.rs writes a line of its own");
        let parent = include_str!("keep_going.rs");
        assert!(!parent.contains("\"type\":") && !parent.contains("[\"type\"]"), "nor does a kept run's parent");
    }

    #[test]
    #[should_panic(expected = "docs/stream-json.md")]
    fn a_field_that_is_not_named_is_told_where_the_program_is_tested() {
        line(Kind::Text, json!({"text": "a", "colour": "red"}));
    }

    #[test]
    fn a_line_has_its_kind_with_its_fields() {
        assert_eq!(line(Kind::StepEnd, json!({})), json!({"type": "step_end"}));
        assert_eq!(line(Kind::Notice, json!({"text": "a\nb"})).to_string().lines().count(), 1);
    }
}
