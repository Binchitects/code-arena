//! A question's string read, and the sheet's words made of it: every one of its characters that says what would be done
//! is in a row, nothing is cut, and what this app cannot read or show whole is said to be so and cannot be allowed here.
//!
//! The words are made from the very string whose hash is signed, once, when it comes. Nothing of the message around it,
//! of the list or of the page is in them. One thing is not the string's: over the sheet stands the computer by the name
//! this phone is paired with, as the string's own is only what somebody there wrote into it.

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::wire::names::Way;
use crate::wire::{limits, shape};
use crate::words::line as words;

/// The most rows a sheet has (`show_sheet.rows`), and the longest label.
const ROWS: usize = 200;
const LABEL: usize = 512;
/// The longest title of a sheet.
const TITLE: usize = 512;

/// What a computer asked on one line, as it asked it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Question {
    /// The computer, by its id, and the number of the line it was asked on: it is answered on that one alone.
    pub of: String,
    pub line: u64,
    pub session: String,
    pub id: String,
    /// The string whole, as it came: it is what is signed.
    pub body: String,
    pub words: Words,
}

/// The sheet's words, and what the page is told of the question.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Words {
    pub title: String,
    pub rows: Vec<Value>,
    pub warning: Option<String>,
    /// Why it cannot be allowed on this phone, whatever else is well: it is not here whole, cannot be read, or is the
    /// computer's alone to allow.
    pub never: Option<&'static str>,
    pub tool: String,
    pub subject: Option<String>,
    pub asks: Option<String>,
    pub cut: bool,
    /// It waits at the computer, where alone it can be allowed.
    pub computer_only: bool,
}

/// The string's fields. What it must have it has, or it is not read.
#[derive(Deserialize)]
struct Body {
    v: u64,
    id: String,
    session: String,
    computer: String,
    folder: String,
    chat: Option<String>,
    from: From,
    task: Option<String>,
    tool: String,
    subject: Option<String>,
    title: Option<String>,
    arguments: Value,
    change: Option<Value>,
    risk: Option<Value>,
    #[serde(default)]
    timeless: Option<bool>,
    #[serde(default)]
    background: Option<bool>,
    #[allow(dead_code)]
    asked: i64,
    #[serde(default)]
    computer_only: Option<bool>,
    #[serde(default)]
    cut: Option<bool>,
    /// What a later computer says beside it: shown as it came.
    #[serde(flatten)]
    more: Map<String, Value>,
}

/// The warning the window shows, and how likely a command does what it warns of. All four are there, and no fifth.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Risk {
    destructive: f64,
    outside: f64,
    network: f64,
    words: String,
}

/// What an edit would change, a line each as the window has it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    lines: Vec<String>,
}

#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
enum From {
    Turn,
    Job,
    Run,
}

impl Question {
    /// Of a `phone_ask` that was read by its list, asked by the computer `of`, which is paired as `name`. None: it names
    /// no session or no question.
    pub fn of(m: &Value, of: &str, name: &str, line: u64) -> Option<Question> {
        let text = |k: &str| m[k].as_str().map(str::to_string);
        let (session, id, body) = (text("session")?, text("id")?, text("body")?);
        let words = Words::of(&body, name, &session, &id, m["cut"] == true);
        Some(Question { of: of.to_string(), line, session, id, body, words })
    }

    /// Whether it is about the same call: what was asked, and under which name.
    pub fn is(&self, session: &str, id: &str) -> bool {
        self.session == session && self.id == id
    }
}

impl Words {
    fn of(body: &str, name: &str, session: &str, id: &str, cut: bool) -> Words {
        let read = serde_json::from_str::<Body>(body).ok();
        let Some(b) = read.filter(|b| b.v == 1 && b.session == session && b.id == id) else {
            // Shown as it came, for the person to see and to deny.
            return Words {
                title: words::ASKS_WHAT.into(),
                rows: with_hidden(vec![row(Some(words::AS_IT_CAME), body, true)]).0,
                warning: None,
                never: Some(words::NOT_READ),
                tool: "?".into(),
                subject: None,
                asks: None,
                cut,
                computer_only: false,
            }
            .fits();
        };
        // Around one that is the computer's to allow stands `cut` too, for an app that does not know the word: it is whole
        // all the same, unless the string itself says it is not.
        let computer_only = b.computer_only == Some(true);
        let cut = (cut && !computer_only) || b.cut == Some(true);
        let mut rows = Vec::new();
        // Over the sheet stands only what is read as it is written. Whatever of it has a sign nobody sees is a row,
        // where such signs are written out and warned of: the computer's name, the question's words, the tool's name.
        let computer = words::named(if hides(name) { "" } else { name });
        if words::named(&b.computer) != computer {
            rows.push(row(Some("Computer"), &b.computer, false));
        }
        let short = b.title.as_deref().filter(|t| !t.trim().is_empty() && !t.contains('\n') && !hides(t));
        let title = short.map(|t| words::asks_title(&computer, t)).filter(|t| t.len() <= TITLE);
        if title.is_none()
            && let Some(t) = &b.title
        {
            rows.push(row(None, t, false));
        }
        rows.push(row(Some("Folder"), &b.folder, false));
        if let Some(chat) = &b.chat {
            rows.push(row(Some("Chat"), chat, false));
        }
        match (&b.task, b.from) {
            (Some(task), From::Run) => rows.push(row(Some("Schedule"), task, false)),
            (Some(task), _) => rows.push(row(Some("Background work"), task, false)),
            (None, From::Turn) => {}
            (None, From::Job) => rows.push(row(None, words::BY_A_JOB, false)),
            (None, From::Run) => rows.push(row(None, words::BY_A_RUN, false)),
        }
        rows.push(row(Some("Tool"), &b.tool, false));
        let (timeless, background) = (b.timeless == Some(true), b.background == Some(true));
        if timeless {
            rows.push(row(None, words::TIMELESS, false));
        }
        if background {
            rows.push(row(None, words::BACKGROUND, false));
        }
        // How a command waits stands before it in its subject: that is said already, where the string says it too.
        let subject = b.subject.as_deref().map(|s| {
            let s = if timeless { s.strip_prefix("[no time limit] ").unwrap_or(s) } else { s };
            if background { s.strip_prefix("[in the background] ").unwrap_or(s) } else { s }
        });
        let is_argument = |s: &str| b.arguments.as_object().is_some_and(|a| a.values().any(|v| v == s));
        if let Some(s) = subject.filter(|s| !s.is_empty() && !is_argument(s)) {
            rows.push(row(Some("About"), s, true));
        }
        // In another shape than the one there is, each is there as it came, and is not allowed here.
        let mut strange = false;
        if let Some(v) = &b.change {
            let lines = Change::deserialize(v).ok().map(|c| c.lines.join("\n"));
            strange |= lines.is_none();
            rows.push(row(Some("Change"), &lines.unwrap_or_else(|| written(v)), true));
        }
        rows.extend(arguments(&b.arguments, ROWS.saturating_sub(2 * rows.len() + 8) / 2));
        if !b.more.is_empty() {
            rows.push(row(Some(words::ALSO), &written(&json!(b.more)), true));
        }
        let (rows, hidden) = with_hidden(rows);
        let risk = b.risk.as_ref().map(|v| {
            let chance = |f: f64| (0.0..=1.0).contains(&f);
            let read =
                Risk::deserialize(v).ok().filter(|r| [r.destructive, r.outside, r.network].map(chance) == [true; 3]);
            let read = read.map(|r| r.words).filter(|w| !w.trim().is_empty());
            strange |= read.is_none();
            read.unwrap_or_else(|| written(v))
        });
        let hidden = hidden.then(|| words::HIDDEN.to_string());
        let warning: Vec<String> = [risk, hidden].into_iter().flatten().collect();
        Words {
            title: title.unwrap_or_else(|| {
                words::asks_tool(&computer, if hides(&b.tool) { words::THIS_TOOL } else { &b.tool })
            }),
            rows,
            warning: (!warning.is_empty()).then(|| warning.join("\n")),
            never: match (computer_only, cut) {
                (true, _) => Some(words::COMPUTER_ONLY),
                (_, true) => Some(words::CUT),
                _ => strange.then_some(words::NOT_READ),
            },
            subject: subject.map(str::to_string),
            asks: b.title,
            tool: b.tool,
            cut,
            computer_only,
        }
        .fits()
    }

    /// The sheet's own message, before it has a number and a state.
    pub fn sheet(&self) -> Value {
        json!({"type": "show_sheet", "sheet": 0, "kind": "ask", "title": self.title, "rows": self.rows,
            "warning": self.warning, "allow": false})
    }

    /// Whatever goes to the shell is cut to its longest without a word: what would be cut is found here, and is not
    /// allowed.
    fn fits(mut self) -> Words {
        let mut m = self.sheet();
        if let Some(m) = m.as_object_mut() {
            m.retain(|_, v| !v.is_null());
        }
        if shape::read(Way::EngineToShell, &m).is_err() && self.never.is_none() {
            self.never = Some(words::NOT_WHOLE);
        }
        self
    }
}

fn row(label: Option<&str>, text: &str, code: bool) -> Value {
    let mut r = json!({"text": text});
    if let Some(label) = label {
        r["label"] = json!(label);
    }
    if code {
        r["code"] = json!(true);
    }
    r
}

fn written(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string())
}

/// What the call was asked with, whole: a row for each, or all in one as JSON where they are too many, or a name is
/// nothing to stand over a row.
fn arguments(v: &Value, most: usize) -> Vec<Value> {
    let named = v.as_object().filter(|a| {
        a.len() <= most && a.keys().all(|k| !k.is_empty() && k.len() <= LABEL && !k.contains('\n') && !hides(k))
    });
    let Some(a) = named else { return vec![row(Some("Arguments"), &written(v), true)] };
    let label = |k: &str| if k == "command" { "Command".to_string() } else { k.to_string() };
    // The command first: it is what is asked about.
    let mut all: Vec<_> = a.iter().collect();
    all.sort_by_key(|(k, _)| *k != "command");
    all.into_iter()
        .map(|(k, v)| match v {
            Value::String(s) => row(Some(&label(k)), s, true),
            v => row(Some(&label(k)), &written(v), true),
        })
        .collect()
}

/// A sign nobody sees, or one that turns the order of what is seen: with it a command reads as another one. The joiners
/// of Persian, of Arabic and of joined pictures are letters' own there, and count only where they stand after anything
/// else.
fn hidden(c: char, before: Option<char>) -> bool {
    match c {
        '\n' | '\t' => false,
        '\u{200c}' | '\u{200d}' => before.is_none_or(|b| b.is_ascii() || hidden(b, None)),
        // The soft hyphen, the Mongolian and Hangul fillers, zero widths and marks of direction, invisible signs of
        // mathematics, the variants' and the tags' plane.
        '\u{ad}'
        | '\u{34f}'
        | '\u{61c}'
        | '\u{115f}'
        | '\u{1160}'
        | '\u{17b4}'
        | '\u{17b5}'
        | '\u{180b}'..='\u{180f}'
        | '\u{200b}'..='\u{200f}'
        | '\u{2028}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}'
        | '\u{2800}'
        | '\u{3164}'
        | '\u{feff}'
        | '\u{ffa0}'
        | '\u{fff0}'..='\u{fffb}'
        | '\u{e0000}'..='\u{e0fff}' => true,
        // A space that is not the space.
        c => c.is_control() || (c.is_whitespace() && c != ' '),
    }
}

fn signs(text: &str) -> impl Iterator<Item = (char, bool)> {
    let mut before = None;
    text.chars().map(move |c| (c, hidden(c, before.replace(c))))
}

fn hides(text: &str) -> bool {
    signs(text).any(|(_, hidden)| hidden)
}

/// The rows, and after each that holds a sign nobody sees the same row once more with those written out; whether there is
/// one.
fn with_hidden(rows: Vec<Value>) -> (Vec<Value>, bool) {
    let mut out = Vec::with_capacity(rows.len());
    let mut any = false;
    for r in rows {
        let text = r["text"].as_str().unwrap_or("");
        let plain = hides(text).then(|| {
            signs(text)
                .map(|(c, hidden)| if hidden { format!("[U+{:04X}]", c as u32) } else { c.to_string() })
                .collect::<String>()
        });
        out.push(r);
        if let Some(plain) = plain {
            any = true;
            // Written out it may be longer than a row: its start is enough, as the row itself is whole.
            out.push(row(Some(words::WRITTEN_OUT), &shape::cut(&plain, limits::BODY), true));
        }
    }
    (out, any)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn examples(file: &str, way: &str) -> Vec<Value> {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ca-cli/tests/fixtures/phone");
        let text = std::fs::read_to_string(folder.join(file)).unwrap();
        let lines = text.lines().map(|l| serde_json::from_str::<Value>(l).unwrap());
        lines.filter(|v| v["way"] == way).map(|v| v["m"].clone()).collect()
    }

    fn body(over: Value) -> String {
        let mut b = json!({"v": 1, "id": "turn:7", "session": "s1", "computer": "SHOP-PC", "folder": "/shop",
            "from": "turn", "tool": "run_shell", "title": "Run a command?", "subject": "ls",
            "arguments": {"command": "ls"}, "asked": 5});
        for (k, v) in over.as_object().unwrap() {
            b[k] = v.clone();
        }
        b.to_string()
    }

    fn words(over: Value) -> Words {
        Words::of(&body(over), "SHOP-PC", "s1", "turn:7", false)
    }

    fn texts(w: &Words) -> Vec<&str> {
        w.rows.iter().map(|r| r["text"].as_str().unwrap()).collect()
    }

    fn labelled<'a>(w: &'a Words, label: &str) -> &'a str {
        w.rows.iter().find(|r| r["label"] == label).unwrap_or_else(|| panic!("{label}: {:?}", w.rows))["text"]
            .as_str()
            .unwrap()
    }

    #[test]
    fn the_examples_questions_make_the_examples_sheet_and_the_pages_rows() {
        let asks = examples("phone_ask.jsonl", "computer>phone");
        let all: Vec<Question> = asks.iter().map(|m| Question::of(m, "pc", "SHOP-PC", 1).unwrap()).collect();
        let sheet = &examples("show_sheet.jsonl", "engine>shell")[0];
        let first = &all[0].words;
        assert_eq!((json!(first.title), json!(first.warning)), (sheet["title"].clone(), sheet["warning"].clone()));
        for row in sheet["rows"].as_array().unwrap() {
            assert!(first.rows.contains(row), "{row} is not among {:?}", first.rows);
        }
        assert_eq!((labelled(first, "timeout"), labelled(first, "Chat")), ("120", "Fix the basket's total"));
        let edit = &all[1].words;
        assert_eq!(labelled(edit, "Change"), "line 1\n-Shop\n+فروشگاه");
        assert_eq!((labelled(edit, "Background work"), labelled(edit, "new")), ("Rewrite the README", "فروشگاه"));
        assert!(texts(edit).contains(&words::BACKGROUND));
        let nevers: Vec<_> = all.iter().map(|q| (q.words.never, q.words.cut)).collect();
        let screen = (Some(words::COMPUTER_ONLY), false);
        assert_eq!(nevers, [(None, false), (None, false), (Some(words::CUT), true), screen]);
        for told in examples("phone_ask.jsonl", "engine>page") {
            let q = all.iter().find(|q| told["id"] == q.id.as_str()).unwrap();
            assert_eq!(told, crate::sheet::to_page(q, &crate::list::row_of_session(&q.session)));
        }
    }

    /// Whatever the command is, all of it is on the sheet: long, of many lines, in Persian, with signs of JSON's own.
    #[test]
    fn every_character_of_the_command_the_arguments_and_the_change_is_on_the_sheet() {
        let long = format!("echo {}\n\trm -rf \"$HOME\" # پاک\\", "x".repeat(200_000));
        for command in ["npm test", "  two  spaces ", long.as_str(), "a\u{202e}b", "می\u{200c}شود"] {
            let w = words(json!({"subject": command, "arguments": {"command": command, "cwd": {"a": ["b", 1]}}}));
            assert_eq!((labelled(&w, "Command"), w.never), (command, None));
            assert_eq!(labelled(&w, "cwd"), written(&json!({"a": ["b", 1]})));
        }
        // A subject that is not the command itself is a row of its own, and so is a prefix no field stands for.
        let w = words(json!({"subject": "[no time limit] ls -a"}));
        assert_eq!((labelled(&w, "About"), labelled(&w, "Command")), ("[no time limit] ls -a", "ls"));
        let w = words(json!({"subject": "[no time limit] ls", "timeless": true}));
        assert!(texts(&w).contains(&words::TIMELESS) && !w.rows.iter().any(|r| r["label"] == "About"));
        // What an edit changes, as the window has it.
        let w =
            words(json!({"tool": "edit_file", "arguments": {"path": "a.rs", "old_string": "one", "new_string": "two"},
            "change": {"lines": ["line 4", "-one", "+two", "", "… 2 more"]}}));
        assert_eq!((labelled(&w, "Change"), w.never), ("line 4\n-one\n+two\n\n… 2 more", None));
        assert_eq!((labelled(&w, "old_string"), labelled(&w, "new_string")), ("one", "two"));
        // A field this app does not know is there as it came.
        let w = words(json!({"elsewhere": "/etc"}));
        assert!(labelled(&w, words::ALSO).contains("/etc"));
        // More arguments than there are rows, and a name that would hide what it is.
        let many: Map<String, Value> = (0..300).map(|n| (format!("a{n}"), json!(n))).collect();
        for all in [json!(many), json!({"a\u{202e}b": 1}), json!(["ls", "-a"]), json!("ls")] {
            let w = words(json!({"arguments": all}));
            assert_eq!((labelled(&w, "Arguments"), w.never), (written(&all).as_str(), None));
        }
    }

    #[test]
    fn a_sign_nobody_sees_is_written_out_and_warned_of() {
        let w = words(json!({"arguments": {"command": "ls \u{202e}fr- mr\u{200b}\u{7}"}}));
        assert_eq!(labelled(&w, words::WRITTEN_OUT), "ls [U+202E]fr- mr[U+200B][U+0007]");
        assert_eq!((w.warning.as_deref(), w.never), (Some(words::HIDDEN), None));
        // Persian is written with a joiner that nobody sees, and that is how it is written.
        for well in ["می\u{200c}شود", "👩\u{200d}💻 ok", "a\n\tb"] {
            assert_eq!(words(json!({"arguments": {"command": well}})).warning, None, "{well}");
        }
        assert!(words(json!({"arguments": {"command": "r\u{200c}m"}})).warning.is_some());
        assert!(words(json!({"folder": "/shop\u{a0}"})).warning.is_some());
        // In the question's own words too: they do not stand over the sheet then, but in a row as every other.
        let w = words(json!({"title": "Edit \u{202e}txt.hs?"}));
        assert_eq!((w.title.as_str(), w.warning.as_deref()), ("SHOP-PC asks: may run_shell run?", Some(words::HIDDEN)));
        assert!(texts(&w).contains(&"Edit [U+202E]txt.hs?"), "{:?}", w.rows);
        // And in the tool's name, which may stand there too.
        let w = words(json!({"tool": "run\u{200b}_shell", "title": null}));
        assert_eq!((w.title.as_str(), w.warning.as_deref()), ("SHOP-PC asks: may this tool run?", Some(words::HIDDEN)));
        assert_eq!(labelled(&w, "Tool"), "run\u{200b}_shell");
        assert!(texts(&w).contains(&"run[U+200B]_shell"), "{:?}", w.rows);
    }

    /// Over the sheet stands the computer this phone is paired with. What the question says of itself is a row, where it
    /// is another name.
    #[test]
    fn the_sheet_names_the_computer_as_it_was_paired() {
        let w = words(json!({}));
        assert_eq!(w.title, "SHOP-PC asks: run a command?");
        assert!(!w.rows.iter().any(|r| r["label"] == "Computer"));
        for (said, hides) in [("YOUR-BANK", false), ("SHOP\u{202e}CP-", true), ("", false)] {
            let w = words(json!({"computer": said}));
            assert_eq!((w.title.as_str(), labelled(&w, "Computer")), ("SHOP-PC asks: run a command?", said));
            assert_eq!((w.warning.is_some(), w.never), (hides, None));
        }
        // A computer that was paired under a name nobody can read is named in no title.
        let w = Words::of(&body(json!({"computer": "SHOP\u{202e}CP-"})), "SHOP\u{202e}CP-", "s1", "turn:7", false);
        assert_eq!(w.title, "The computer asks: run a command?");
        assert!(texts(&w).contains(&"SHOP[U+202E]CP-"), "{:?}", w.rows);
    }

    /// The warning and the change have one shape each. What comes in another is shown as it came, and is not allowed:
    /// this app cannot say what it means.
    #[test]
    fn the_warning_is_the_windows_and_one_in_another_shape_allows_nothing() {
        let well = json!({"destructive": 0.96, "outside": 0, "network": 1, "words": "It deletes."});
        let w = words(json!({"risk": well}));
        assert_eq!((w.warning.as_deref(), w.never), (Some("It deletes."), None));
        for (field, strange) in [
            ("risk", json!({"destructive": 0.96, "outside": 0.934, "network": 0.03})),
            ("risk", json!({"level": "high", "words": "It deletes."})),
            ("risk", json!({"destructive": 0.9, "outside": 0, "network": 0, "words": "It deletes.", "and": "more"})),
            ("risk", json!({"destructive": 7, "outside": 0, "network": 0, "words": "It deletes."})),
            ("risk", json!({"destructive": 0.9, "outside": 0, "network": 0, "words": " "})),
            ("risk", json!("It deletes.")),
            ("change", json!([{"at": "4", "lines": [["-", 4, 0, "one"]], "more": 2}])),
            ("change", json!({"lines": [{"was": "one"}]})),
            ("change", json!({"lines": ["-one"], "moved": "b.rs"})),
            ("change", json!("-one")),
        ] {
            let mut over = json!({});
            over[field] = strange.clone();
            let w = words(over);
            assert_eq!(w.never, Some(words::NOT_READ), "{strange}");
            let shown = if field == "risk" { w.warning.as_deref().unwrap() } else { labelled(&w, "Change") };
            assert_eq!(shown, written(&strange));
        }
    }

    /// Nothing is allowed that is not here whole or not what the message around it says.
    #[test]
    fn what_cannot_be_shown_whole_or_read_is_never_allowed() {
        assert_eq!(words(json!({})).never, None);
        assert_eq!(Words::of(&body(json!({})), "SHOP-PC", "s1", "turn:7", true).never, Some(words::CUT));
        assert_eq!(words(json!({"cut": true})).never, Some(words::CUT));
        // One that waits at the computer is here whole, whatever the mark for older apps around it says.
        for (over, marked, cut) in
            [(json!({}), true, false), (json!({}), false, false), (json!({"cut": true}), true, true)]
        {
            let mut screen = json!({"computer_only": true, "tool": "screenshot", "subject": "the whole screen"});
            screen.as_object_mut().unwrap().extend(over.as_object().unwrap().clone());
            let w = Words::of(&body(screen), "SHOP-PC", "s1", "turn:7", marked);
            assert_eq!((w.never, w.computer_only, w.cut), (Some(words::COMPUTER_ONLY), true, cut));
            assert!(!w.rows.iter().any(|r| r["label"] == words::ALSO), "{:?}", w.rows);
        }
        assert_eq!(words(json!({"computer_only": false})).never, None);
        for (session, id) in [("s2", "turn:7"), ("s1", "turn:8")] {
            assert_eq!(Words::of(&body(json!({})), "SHOP-PC", session, id, false).never, Some(words::NOT_READ));
        }
        for over in [
            json!({"v": 2}),
            json!({"arguments": null, "tool": 7}),
            json!({"from": "somewhere"}),
            json!({"folder": null}),
            json!({"computer": ["a"]}),
            json!({"timeless": "yes"}),
            json!({"computer_only": "no"}),
        ] {
            let w = words(over.clone());
            assert_eq!(w.never, Some(words::NOT_READ), "{over}");
            assert_eq!(w.rows[0]["text"], body(over));
        }
        for text in ["", "ls", "[]", "{\"v\":1"] {
            assert_eq!(Words::of(text, "SHOP-PC", "s1", "turn:7", false).never, Some(words::NOT_READ));
        }
        // A warning too long for its line would be cut on its way to the shell.
        let w = words(json!({"risk": {"destructive": 1, "outside": 0, "network": 0, "words": "x".repeat(5000)}}));
        assert_eq!(w.never, Some(words::NOT_WHOLE));
    }
}
