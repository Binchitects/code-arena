//! The thread as the native window holds it, and what it says of a turn's calls.
//!
//! Every field the thread's parts are to show is here already, so a part fills and draws its own and none changes
//! the shape of an item: a request's details (`Question`), an answer's (`Answer`: its signals, one a part), a
//! call's (`Tool`), a queued message's number, the mark of a compaction. What the session does not say yet is
//! empty (`Default`): each is read from a message's JSON with `from_json`, which takes what is there.

// The parts to come read and fill what the window's first parts do not yet.
#![allow(dead_code)]

use std::rc::Rc;

use floem::reactive::{RwSignal, Scope};
use serde_json::Value;

/// Lines of a file: sent with a message, or what a call was about. The file, its first and last line (from 1; 0:
/// the whole file), and their text when it is kept.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Piece {
    pub path: String,
    pub start: usize,
    pub end: usize,
    pub text: String,
}

impl Piece {
    pub fn from_json(v: &Value) -> Piece {
        Piece {
            path: text_of(v, "path"),
            start: v["start"].as_u64().unwrap_or(0) as usize,
            end: v["end"].as_u64().unwrap_or(0) as usize,
            text: text_of(v, "text"),
        }
    }
}

/// A file attached to a message: Arena's id for it, its name and size, what it is ("image", "document"…), whether
/// it was cut to fit, and a small picture of it (a data URL) when it has one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub kind: String,
    pub cut: bool,
    pub thumb: String,
}

impl Attachment {
    pub fn from_json(v: &Value) -> Attachment {
        Attachment {
            id: text_of(v, "id"),
            name: text_of(v, "name"),
            size: v["size"].as_u64().unwrap_or(0),
            kind: text_of(v, "kind"),
            cut: v["cut"] == true,
            thumb: text_of(v, "thumb"),
        }
    }
}

/// A request: its words and what was sent with them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Question {
    /// Its words as the model was given them.
    pub text: String,
    /// What the person typed, apart from what was attached with @ (empty: the same as `text`).
    pub typed: String,
    /// Its number among the session's questions, from 1 (0: not known, a request the session has not numbered).
    pub q: u64,
    /// The part of an answer it replies to (empty: none).
    pub quote: String,
    /// The lines of files sent with it.
    pub files: Vec<Piece>,
    /// Sent while an answer was written, and read at its next step.
    pub taken_in: bool,
    /// Sent while an answer was written, too late for it (or a command, kept whole for its end): the question of a
    /// turn of its own, which the thread showed as queued when it was sent.
    pub late: bool,
    /// Said by the session itself as its next turn (a plan's review, a goal's next turn), not by the person.
    pub carried: bool,
    /// A note of Code Arena's own, not the person's words.
    pub note: bool,
    /// A note's that is no question (a job's end, a goal's next turn): the number of the question whose answer its
    /// turn is part of (0: the answer before the first). A goal's start is a question, numbered as one.
    pub within: u64,
    /// The skill it ran (empty: none).
    pub skill: String,
    pub attachments: Vec<Attachment>,
}

impl Question {
    /// A request of these words and nothing else.
    pub fn of(text: impl Into<String>) -> Question {
        Question { text: text.into(), ..Question::default() }
    }

    /// Whether a turn this request starts begins a question: the person's request, or a note the session numbered
    /// (a goal's start). A message read at a step of an answer, and any other note, go on the answer before.
    pub fn begins_question(&self) -> bool {
        !self.taken_in && (!self.note || self.q > 0)
    }

    /// A request as the session says it (a `user` message, a kept message, a queued one): what is there is taken.
    pub fn from_json(v: &Value) -> Question {
        let list = |k: &str| v[k].as_array().cloned().unwrap_or_default();
        Question {
            text: text_of(v, "text"),
            typed: text_of(v, "typed"),
            q: v["q"].as_u64().unwrap_or(0),
            quote: text_of(v, "quote"),
            files: list("files").iter().map(Piece::from_json).collect(),
            taken_in: v["taken_in"] == true,
            late: v["late"] == true,
            carried: v["carried"] == true,
            note: v["note"] == true,
            within: v["within"].as_u64().unwrap_or(0),
            skill: text_of(v, "skill"),
            attachments: list("attachments").iter().map(Attachment::from_json).collect(),
        }
    }
}

/// A line of an edit's diff: what became of it (' ' as it was, '+' added, '-' removed), its number in the old text
/// and in the new one (0: it is not in that one), and its text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiffLine {
    pub op: char,
    pub old: usize,
    pub new: usize,
    pub text: String,
}

/// What an edit changed in a file: how many lines it added and removed, whether it made the file, the changed
/// lines with those around them, and how many changed lines more are not listed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EditDiff {
    pub path: String,
    /// Where the file was, when the change moved it.
    pub from: Option<String>,
    /// Lines of it changed and are not said: it may hold secrets, or is too big.
    pub named: bool,
    pub added: usize,
    pub removed: usize,
    pub created: bool,
    pub lines: Vec<DiffLine>,
    pub more: usize,
}

impl EditDiff {
    /// As the session says it: `{path, added, removed, created, lines: [[op, old, new, text]], more}`, and of a file of a
    /// change of several `from` and `named`.
    pub fn from_json(v: &Value) -> Option<EditDiff> {
        v.is_object().then(|| EditDiff {
            path: text_of(v, "path"),
            from: v["from"].as_str().map(String::from),
            named: v["named"] == true,
            added: v["added"].as_u64().unwrap_or(0) as usize,
            removed: v["removed"].as_u64().unwrap_or(0) as usize,
            created: v["created"] == true,
            lines: v["lines"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|l| DiffLine {
                    op: l[0].as_str().and_then(|o| o.chars().next()).unwrap_or(' '),
                    old: l[1].as_u64().unwrap_or(0) as usize,
                    new: l[2].as_u64().unwrap_or(0) as usize,
                    text: l[3].as_str().unwrap_or("").to_string(),
                })
                .collect(),
            more: v["more"].as_u64().unwrap_or(0) as usize,
        })
    }
}

/// What a change of several files (`code_change`) did in each, and how many files more it changed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Several {
    pub files: Vec<Rc<EditDiff>>,
    pub more: usize,
}

impl Several {
    /// As the session says it: `diffs` and `more_files`.
    fn from_json(v: &Value) -> Option<Several> {
        let files: Vec<_> = v["diffs"].as_array()?.iter().filter_map(EditDiff::from_json).map(Rc::new).collect();
        (!files.is_empty()).then(|| Several { files, more: v["more_files"].as_u64().unwrap_or(0) as usize })
    }

    /// The files whose lines are not counted.
    pub fn uncounted(&self) -> usize {
        self.more + self.files.iter().filter(|f| f.named).count()
    }
}

/// How far a call has got, where it says: so many done of so many, and its words.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
    pub message: String,
}

/// A call of a tool in an answer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tool {
    pub name: String,
    pub subject: String,
    pub done: bool,
    pub ok: bool,
    pub text: String,
    /// The call's id, as the session gave it (empty: a call the session did not number).
    pub id: String,
    /// What it was asked with (null: not said).
    pub arguments: Value,
    /// Where it stands, in the session's word ("waiting", "running", "denied", "failed", "skipped"; empty: not
    /// said, read `done` and `ok`).
    pub status: String,
    /// How long it took, in milliseconds (0: not said).
    pub ms: u64,
    /// Who let it run or refused it, in the session's words (empty: not said).
    pub decided: String,
    /// Its result was cut to fit.
    pub cut: bool,
    /// What it changed in a file, when it is an edit.
    pub diff: Option<Rc<EditDiff>>,
    /// What it changed in each of its files, when it is a change of several (`diff` is none then).
    pub several: Option<Rc<Several>>,
    pub progress: Option<Progress>,
    /// When it began to run in this window (none: not running, or read back from the session).
    pub began: Option<std::time::Instant>,
    /// The files it made, as `.code-arena/media/NAME` (the session finds them in its whole result, else they are
    /// read from the result shown).
    pub media: Vec<String>,
}

impl Tool {
    /// A call as the session says it (`tool_start`, `tool_end`, a kept call): what is there is taken.
    pub fn from_json(v: &Value, done: bool) -> Tool {
        Tool {
            name: text_of(v, "name"),
            subject: text_of(v, "subject"),
            done,
            ok: v["ok"] != false,
            text: text_of(v, "text"),
            id: text_of(v, "id"),
            arguments: v["arguments"].clone(),
            status: text_of(v, "status"),
            ms: v["ms"].as_u64().unwrap_or(0),
            decided: text_of(&v["by"], "words"),
            cut: v["cut"] == true,
            diff: EditDiff::from_json(&v["diff"]).map(Rc::new),
            several: Several::from_json(v).map(Rc::new),
            progress: None,
            began: None,
            media: match v["media"].as_array() {
                Some(all) => all.iter().filter_map(|m| m.as_str().map(String::from)).collect(),
                None => crate::agent::media::found(v["text"].as_str().unwrap_or("")),
            },
        }
    }

    /// Whether it says what it changed.
    pub fn changed(&self) -> bool {
        self.diff.is_some() || self.several.is_some()
    }

    /// What it changed, a file each.
    pub fn diffs(&self) -> impl Iterator<Item = &EditDiff> {
        self.diff.iter().chain(self.several.iter().flat_map(|s| &s.files)).map(|d| &**d)
    }
}

/// How long the model thought before it answered, and whether its thinking was cut short.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Thought {
    pub ms: u64,
    pub cut_short: bool,
}

/// A currency's label as the session says it, of eight characters at most; empty: a cost from before one was said, which
/// is a dollar's. Held in place, so that what a turn used stays a value that is copied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Currency([Option<char>; 8]);

impl Currency {
    pub fn of(v: &Value) -> Currency {
        let mut label = v.as_str().unwrap_or("").chars();
        Currency(std::array::from_fn(|_| label.next()))
    }

    pub fn label(&self) -> String {
        let label: String = self.0.iter().flatten().collect();
        if label.is_empty() { "$".into() } else { label }
    }
}

/// What a turn used: the tokens read (and how many of them from the cache) and written, how long it took (of which
/// the calls ran `tools_ms` and the person was waited for `wait_ms`; the rest was the model's: none of either when
/// the parts were not measured, as in the terminal), and its cost when it is known.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub prompt: u64,
    pub cached: u64,
    pub completion: u64,
    pub ms: u64,
    pub tools_ms: Option<u64>,
    pub wait_ms: Option<u64>,
    pub cost: Option<f64>,
    /// The cost's currency, and whether some of it is an estimate.
    pub currency: Currency,
    pub cost_approx: bool,
    /// The speed of the model's calls, where they measured it (sessions from before have none): the wait for the
    /// first token (by call), tokens a second, the thinking's time and tokens, and what the speed was measured over.
    pub first_ms: Option<u64>,
    pub tok_s: Option<f64>,
    pub think_ms: Option<u64>,
    pub think_tokens: Option<u64>,
    pub gen_ms: Option<u64>,
    pub gen_tokens: Option<u64>,
    pub retries: Option<u64>,
}

impl Usage {
    /// As the session says it: `{prompt, cached, completion, ms, tools_ms?, wait_ms?, cost?}`; none when it says
    /// none.
    pub fn from_json(v: &Value) -> Option<Usage> {
        v.is_object().then(|| Usage {
            prompt: v["prompt"].as_u64().unwrap_or(0),
            cached: v["cached"].as_u64().unwrap_or(0),
            completion: v["completion"].as_u64().unwrap_or(0),
            ms: v["ms"].as_u64().unwrap_or(0),
            tools_ms: v["tools_ms"].as_u64(),
            wait_ms: v["wait_ms"].as_u64(),
            cost: v["cost"].as_f64(),
            currency: Currency::of(&v["currency"]),
            cost_approx: v["cost_approx"] == true,
            first_ms: v["first_ms"].as_u64(),
            tok_s: v["tok_s"].as_f64(),
            think_ms: v["think_ms"].as_u64(),
            think_tokens: v["think_tokens"].as_u64(),
            gen_ms: v["gen_ms"].as_u64(),
            gen_tokens: v["gen_tokens"].as_u64(),
            retries: v["retries"].as_u64(),
        })
    }
}

/// The person's rating of an answer as the session keeps it: up or down, the reason of a down one, their words and
/// whether the admins may read the chat.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rated {
    pub up: bool,
    pub reason: Option<String>,
    pub comment: String,
    pub share: bool,
}

impl Rated {
    /// As the session says it: `{up, reason?, comment?, share?}`; a face before it said only `up` (a bool). None:
    /// not rated.
    pub fn from_json(v: &Value) -> Option<Rated> {
        if let Some(up) = v.as_bool() {
            return Some(Rated { up, ..Rated::default() });
        }
        Some(Rated {
            up: v["up"].as_bool()?,
            reason: v["reason"].as_str().map(str::to_string),
            comment: v["comment"].as_str().unwrap_or("").to_string(),
            share: v["share"] == true,
        })
    }
}

/// A step of an answer: the model's words for it, then the calls it made. A turn's answer is its steps, each an item
/// of the thread, so the thread draws, weighs and lets go of a long turn a step at a time; what is the turn's own
/// (its footer, its rating, the files it changed) goes under its last step. Each of its parts a signal, so a part
/// that changes (a word streamed, a call ended) draws that part again and nothing else.
#[derive(Clone, Copy)]
pub struct Answer {
    /// Its words (streamed) and its calls.
    pub text: RwSignal<String>,
    pub tools: RwSignal<Vec<Tool>>,
    /// Whether its calls' line is open, as the person chose (none: as `codeArena.chat.toolCalls` says), and the
    /// calls whose cards are open (by their place in `tools`): kept here, not in the views, so a step let go and
    /// drawn again, or its calls grouped again, shows them as they were left.
    pub open: RwSignal<Option<bool>>,
    pub cards: RwSignal<std::collections::BTreeSet<usize>>,
    /// A step of calls only (no words, no thinking) right after another step's calls: its calls are drawn in that
    /// step's line, and it draws nothing of its own. The steps whose calls join this one's line, in order (`joined`),
    /// are kept on the step that leads them.
    pub follows: RwSignal<bool>,
    pub joined: RwSignal<Vec<Answer>>,
    /// The question it answers, by its number (0: not known).
    pub q: RwSignal<u64>,
    /// The model's thinking, as it comes.
    pub reasoning: RwSignal<String>,
    /// How long it thought (none: it thinks still, or did not).
    pub thought: RwSignal<Option<Thought>>,
    /// What its turn used (none until the turn ends).
    pub usage: RwSignal<Option<Usage>>,
    /// The model that wrote it (empty: not said).
    pub model: RwSignal<String>,
    /// The person's rating of it: up (true), down (false), none.
    pub rating: RwSignal<Option<bool>>,
    /// What the person said with it (the reason, their words, the share), as the session keeps it: the box opens
    /// with them.
    pub rated: RwSignal<Option<Rated>>,
    /// What Code Arena said while it was written (a step skipped, the context compacted), shown with it.
    pub notices: RwSignal<Vec<String>>,
    /// Its words are all said (the session said `step_end`, or it was read back): words that come after it are the
    /// next step's, its calls still come to it.
    pub ended: RwSignal<bool>,
}

/// A step is the same step as another by its signals (its words' signal is its own).
impl PartialEq for Answer {
    fn eq(&self, other: &Answer) -> bool {
        self.text == other.text
    }
}

#[derive(Clone)]
pub struct Item {
    pub id: u64,
    pub kind: Kind,
}

impl Item {
    /// Whether it begins a turn: a request that is not one read at a step of the running turn (taken in). A note of
    /// Code Arena's that is a turn's request (a goal's next turn, a loop's report) begins one too. A turn's steps, its
    /// footer's Copy and the files it changed are counted between two of these. (The rating is kept by the person's
    /// question, so it counts from the person's own requests: `rating.rs`.)
    pub fn begins_turn(&self) -> bool {
        matches!(&self.kind, Kind::User(q) if !q.taken_in)
    }
}

/// The items of the turn that item `n` is in: from after the request that began it (or from the first item) up to
/// the next request that begins one (or the end). A request that begins a turn is in none: its range is empty.
pub fn turn_of(items: &[Item], n: usize) -> std::ops::Range<usize> {
    if items.get(n).is_none_or(Item::begins_turn) {
        return n..n;
    }
    let start = items[..n].iter().rposition(Item::begins_turn).map_or(0, |s| s + 1);
    let end = items[n..].iter().position(Item::begins_turn).map_or(items.len(), |e| n + e);
    start..end
}

#[derive(Clone)]
pub enum Kind {
    User(Question),
    /// A message sent while an answer is written, waiting to be read: its number as the session gave it (echoed
    /// as it is to change or cancel it; null: the session did not number it), the message, and whether it waits
    /// whole for the answer's end (a command), not read by the turn at its next step.
    Queued {
        id: Value,
        question: Question,
        later: bool,
    },
    Assistant(Answer),
    Notice(String),
    Error(String),
    /// The question before a call, and the person's answer once given.
    Ask {
        id: u64,
        asked: crate::agent::ask::Asked,
        answer: RwSignal<Option<String>>,
    },
    /// The agent's questions to the person, while they wait (`ask_person`; gone from the thread once over).
    Questions {
        id: u64,
        asked: crate::agent::ask_person::Asked,
    },
    /// Where the chat was compacted: after which question, the summary the model goes on with, and whether the
    /// summary is shown.
    Compaction {
        after_q: u64,
        summary: String,
        open: RwSignal<bool>,
    },
}

impl Kind {
    /// Whether it is one the person is asked: a call's yes, or the agent's questions.
    pub fn asks(&self) -> bool {
        matches!(self, Kind::Ask { .. } | Kind::Questions { .. })
    }

    /// An answer, its signals made in `scope`: the window's own, which lasts, not the one current when a message is
    /// taken in (that one may go while the answer is still drawn).
    pub fn assistant(scope: Scope) -> Kind {
        Kind::Assistant(Answer {
            text: scope.create_rw_signal(String::new()),
            tools: scope.create_rw_signal(Vec::new()),
            open: scope.create_rw_signal(None),
            cards: scope.create_rw_signal(std::collections::BTreeSet::new()),
            follows: scope.create_rw_signal(false),
            joined: scope.create_rw_signal(Vec::new()),
            q: scope.create_rw_signal(0),
            reasoning: scope.create_rw_signal(String::new()),
            thought: scope.create_rw_signal(None),
            usage: scope.create_rw_signal(None),
            model: scope.create_rw_signal(String::new()),
            rating: scope.create_rw_signal(None),
            rated: scope.create_rw_signal(None),
            notices: scope.create_rw_signal(Vec::new()),
            ended: scope.create_rw_signal(false),
        })
    }

    /// The mark of a compaction, its signal made in `scope` (the window's own).
    pub fn compaction(scope: Scope, after_q: u64, summary: impl Into<String>) -> Kind {
        Kind::Compaction { after_q, summary: summary.into(), open: scope.create_rw_signal(false) }
    }
}

/// A text of a message's JSON (none: an empty one).
fn text_of(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or("").to_string()
}

/// A turn's calls in a line, as the page says them: "Read 4 files, ran 2 commands, edited cart.rs".
pub fn summary(tools: &[Tool]) -> String {
    let count = |names: &[&str]| tools.iter().filter(|t| names.contains(&t.name.as_str())).count();
    let plural = |n: usize, one: &str, many: &str| if n == 1 { one.to_string() } else { format!("{n} {many}") };
    let mut parts = Vec::new();
    let read = count(&["read_file"]);
    if read > 0 {
        parts.push(format!("read {}", plural(read, "1 file", "files")));
    }
    let searched = count(&[
        "grep",
        "glob",
        "list_dir",
        "search_sessions",
        "session_search",
        "code_search",
        "code_symbol",
        "code_outline",
        "code_nav",
    ]);
    if searched > 0 {
        parts.push(format!("searched {}", plural(searched, "once", "times")));
    }
    let ran = count(&["run_shell", "profile"]);
    if ran > 0 {
        parts.push(format!("ran {}", plural(ran, "1 command", "commands")));
    }
    let mut edited: Vec<&str> = tools
        .iter()
        .filter(|t| matches!(t.name.as_str(), "edit_file" | "write_file" | "notebook_edit"))
        .map(|t| t.subject.rsplit('/').next().unwrap_or(&t.subject))
        .collect();
    edited.dedup();
    let changes = count(&["code_change"]);
    if changes > 0 {
        parts.push(format!("changed code {}", plural(changes, "once", "times")));
    }
    if !edited.is_empty() {
        parts.push(if edited.len() > 2 {
            format!("edited {} files", edited.len())
        } else {
            format!("edited {}", edited.join(", "))
        });
    }
    let known = [
        "read_file",
        "grep",
        "glob",
        "list_dir",
        "search_sessions",
        "session_search",
        "code_search",
        "code_symbol",
        "code_outline",
        "code_nav",
        "run_shell",
        "profile",
        "edit_file",
        "write_file",
        "notebook_edit",
        "code_change",
    ];
    let other = tools.iter().filter(|t| !known.contains(&t.name.as_str())).count();
    if other > 0 {
        parts.push(format!("{} other call{}", other, if other == 1 { "" } else { "s" }));
    }
    let failed = tools.iter().filter(|t| t.done && !t.ok).count();
    let mut line = parts.join(", ");
    if let Some(first) = line.get(..1) {
        line = first.to_uppercase() + &line[1..];
    }
    if failed > 0 {
        line.push_str(&format!(" ({failed} failed)"));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(name: &str, subject: &str) -> Tool {
        Tool { name: name.into(), subject: subject.into(), done: true, ok: true, ..Tool::default() }
    }

    #[test]
    fn a_turns_calls_in_a_line() {
        assert_eq!(
            summary(&[t("read_file", "a"), t("read_file", "b"), t("run_shell", "ls")]),
            "Read files, ran 1 command".replace("files", "2 files")
        );
        assert_eq!(summary(&[t("edit_file", "src/cart.rs")]), "Edited cart.rs");
        let mut failed = t("run_shell", "x");
        failed.ok = false;
        assert_eq!(summary(&[failed, t("task", "")]), "Ran 1 command, 1 other call (1 failed)");
    }

    #[test]
    fn a_request_and_a_call_are_read_from_what_the_session_says_and_what_it_does_not_say_is_empty() {
        use serde_json::json;
        // As the session says a request today: its words only.
        assert_eq!(Question::from_json(&json!({"type": "user", "text": "hello"})), Question::of("hello"));
        let q = Question::from_json(&json!({
            "text": "@src/a.rs explain", "typed": "explain", "q": 3, "quote": "the part", "taken_in": true,
            "skill": "review", "files": [{"path": "src/a.rs", "start": 2, "end": 4}],
            "attachments": [{"id": "f1", "name": "shot.png", "size": 2048, "kind": "image", "cut": false}],
        }));
        assert_eq!(
            (q.q, q.typed.as_str(), q.quote.as_str(), q.taken_in, q.note),
            (3, "explain", "the part", true, false)
        );
        assert_eq!(q.files, [Piece { path: "src/a.rs".into(), start: 2, end: 4, text: String::new() }]);
        assert_eq!(q.attachments[0].name, "shot.png");
        assert_eq!(q.skill, "review");
        // A request that waited for the answer's end, and one the session said itself.
        let late = Question::from_json(&json!({"type": "user", "text": "/explain it", "q": 2, "late": true}));
        assert!(late.late && !late.carried && !q.late);
        assert!(Question::from_json(&json!({"type": "user", "text": "go on", "q": 3, "carried": true})).carried);
        // A call as it is said today, and with all it is to carry.
        let plain = Tool::from_json(&json!({"type": "tool_start", "name": "run_shell", "subject": "ls"}), false);
        assert_eq!(plain, Tool { name: "run_shell".into(), subject: "ls".into(), ok: true, ..Tool::default() });
        let full = Tool::from_json(
            &json!({
                "id": "call_1", "name": "edit_file", "subject": "a.rs", "ok": true, "text": "done", "ms": 12,
                "cut": true, "status": "running", "arguments": {"path": "a.rs"},
                "diff": {"path": "a.rs", "added": 1, "removed": 1, "created": false, "more": 2,
                         "lines": [["-", 3, 0, "old"], ["+", 0, 3, "new"], [" ", 4, 4, "same"]]},
            }),
            true,
        );
        assert_eq!((full.id.as_str(), full.ms, full.cut, full.done), ("call_1", 12, true, true));
        assert_eq!(full.arguments["path"], "a.rs");
        let diff = full.diff.expect("a diff");
        assert_eq!((diff.added, diff.removed, diff.more, diff.lines.len()), (1, 1, 2, 3));
        assert_eq!(diff.lines[1], DiffLine { op: '+', old: 0, new: 3, text: "new".into() });
        assert_eq!(EditDiff::from_json(&json!(null)), None);
        let row = |path: &str| json!({"path": path, "added": 1, "removed": 1, "lines": [["-", 1, 0, "a"]]});
        let mut moved = row("b.rs");
        moved["from"] = json!("a.rs");
        let env = json!({"path": ".env", "named": true, "lines": [["…", 0, 0, ""]]});
        let v = json!({"name": "code_change", "diffs": [moved, row("c.rs"), env], "more_files": 4});
        let several = Tool::from_json(&v, true);
        assert_eq!(several.diffs().map(|d| d.path.as_str()).collect::<Vec<_>>(), ["b.rs", "c.rs", ".env"]);
        assert_eq!(several.diffs().next().and_then(|d| d.from.as_deref()), Some("a.rs"));
        assert!(several.diff.is_none() && several.changed());
        assert_eq!(several.several.map(|s| (s.more, s.uncounted())), Some((4, 5)));
        assert!(!Tool::from_json(&json!({"diffs": []}), true).changed());
        assert_eq!(Usage::from_json(&json!(null)), None);
        let used = Usage::from_json(&json!({"prompt": 8600, "cached": 6278, "completion": 1200, "ms": 12000}));
        let want = Usage { prompt: 8600, cached: 6278, completion: 1200, ms: 12000, ..Usage::default() };
        assert_eq!(used, Some(want));
        let split = Usage::from_json(&json!({"ms": 10_000, "tools_ms": 6_000, "wait_ms": 5_000})).expect("usage");
        assert_eq!((split.tools_ms, split.wait_ms), (Some(6_000), Some(5_000)));
        assert_eq!((want.tools_ms, want.wait_ms), (None, None), "not measured: none, not 0");
        assert_eq!((want.first_ms, want.tok_s, want.think_ms), (None, None, None), "a session from before");
        let fast = Usage::from_json(&json!({"first_ms": 800, "tok_s": 41.0, "think_ms": 3200, "think_tokens": 1100}))
            .expect("usage");
        assert_eq!(
            (fast.first_ms, fast.tok_s, fast.think_ms, fast.think_tokens),
            (Some(800), Some(41.0), Some(3200), Some(1100))
        );
        assert_eq!(Rated::from_json(&json!(true)), Some(Rated { up: true, ..Rated::default() }));
        let down = json!({"up": false, "reason": "wrong", "comment": "too short", "share": true});
        let whole = Rated { up: false, reason: Some("wrong".into()), comment: "too short".into(), share: true };
        assert_eq!(Rated::from_json(&down), Some(whole));
        assert_eq!((Rated::from_json(&json!(null)), Rated::from_json(&json!({}))), (None, None));
    }
}
