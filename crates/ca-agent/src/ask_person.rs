//! The `ask_person` tool: a decision that is the person's, put to them as one to four questions with two to four
//! options each. They pick, or answer in their own words, or skip. The session's approver asks
//! (`Approver::question`); where nobody can be asked, and while a goal is worked on, the model is told at once to
//! choose and to say what it assumed: long work never waits on a question.

use std::sync::{Arc, OnceLock};

use ca_llm::ToolDef;
use ca_tools::{Context, Kind, Output, Tool};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::goal::GoalBook;
use crate::hooks::Hooks;
use crate::policy::Approver;

/// The tool's name.
pub const NAME: &str = "ask_person";

/// The most questions of one call, and the fewest and the most options of a question.
pub const MOST_QUESTIONS: usize = 4;
pub const FEWEST_OPTIONS: usize = 2;
pub const MOST_OPTIONS: usize = 4;
/// The most characters of each text: a header past it is cut (it is a mark), and so is a description; a question or a
/// label past it is refused, as what is cut could be what the person decides on.
const HEADER: usize = 16;
const QUESTION: usize = 600;
const LABEL: usize = 100;
const DESCRIPTION: usize = 300;
/// The most characters of an answer in the person's own words.
const WORDS: usize = 4_000;

/// One option of a question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// One question for the person, as the faces show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    pub header: String,
    pub question: String,
    pub options: Vec<Choice>,
    /// Several options may be picked.
    #[serde(default)]
    pub multi: bool,
}

/// What the person said to one question: the labels picked, and their own words. Neither: that one was left open.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Said {
    #[serde(default)]
    pub picked: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// What became of the questions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// One entry a question, in order.
    Answered(Vec<Said>),
    Skipped,
    /// Nobody can be asked.
    Nobody,
    /// Taken back: a goal is to be worked on once the turn is over, and nobody is waited for.
    Goal,
}

/// The questions as an approver is given them.
#[derive(Debug, Clone, Copy)]
pub struct Asking<'a> {
    pub questions: &'a [Ask],
    /// Why they were taken back while they waited (a goal was started), set before their asking is dropped: an approver
    /// closes its card with it. Unset when the asking is dropped another way (the turn stopped).
    pub withdrawn: &'a OnceLock<String>,
}

/// What the model is told when the person skipped the questions.
pub const SKIPPED: &str = "The person skipped it: choose what fits best and say what you assumed.";
/// How a result with answers begins.
pub(crate) const ANSWERED: &str = "The person answered.\n";
const NOBODY: &str = "Nobody can be asked here: choose what fits best and say what you assumed.";
const GOAL: &str =
    "A goal is being worked on, and nobody is waited for: choose what fits best, go on, and say what you assumed.";
/// What the faces are told of a question a goal took back.
pub const WITHDRAWN: &str = "a goal is being worked on now: the agent chooses by itself";
/// What an answer's line says of a question left open among others answered.
const OPEN: &str = "(no answer: choose what fits best and say what you assumed)";

/// A text on one line, its control characters gone (a terminal shows these texts) and its spaces single.
fn line(v: &Value) -> String {
    let s = match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    };
    let s: String = s.chars().map(|c| if hidden(c) { ' ' } else { c }).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A character no terminal or card should be given in a text: a control character, one that turns the direction of
/// what comes after it (a label would read as another), or a space of no width (two labels would look the same). The
/// joiners and the marks that some languages are written with are not among them.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{2028}' | '\u{2029}' | '\u{200b}' | '\u{feff}')
}

/// The first `most` characters, a longer text ending in "…".
fn cut(s: String, most: usize) -> String {
    if s.chars().count() <= most {
        return s;
    }
    let kept: String = s.chars().take(most - 1).collect();
    format!("{}…", kept.trim_end())
}

/// Whether an option only says that another answer may be given: that is always so.
fn is_other(label: &str) -> bool {
    let l = label.trim_end_matches(['.', '…', ':']).trim().to_lowercase();
    matches!(l.as_str(), "other" | "something else" | "none of these" | "none of the above")
}

/// The questions of a call, mended where that is safe (one question or an option given bare, a header too long, an
/// "Other", the same option twice), or what to change.
pub fn read(args: &Value) -> Result<Vec<Ask>, String> {
    let given = match &args["questions"] {
        Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null),
        v => v.clone(),
    };
    let given = match given {
        Value::Array(a) => a,
        v @ Value::Object(_) => vec![v],
        _ => return Err("questions must be a list of {header, question, options}.".into()),
    };
    if given.is_empty() {
        return Err("questions is empty: give 1 to 4, or do not ask.".into());
    }
    if given.len() > MOST_QUESTIONS {
        return Err(format!("{} questions are too many: ask the {MOST_QUESTIONS} that matter most.", given.len()));
    }
    given.iter().enumerate().map(|(i, q)| one(q).map_err(|why| format!("Question {}: {why}", i + 1))).collect()
}

fn one(q: &Value) -> Result<Ask, String> {
    let question = line(&q["question"]);
    if question.is_empty() {
        return Err("it has no question text.".into());
    }
    if question.chars().count() > QUESTION {
        return Err(format!("its text is over {QUESTION} characters: say the background in your answer, ask briefly."));
    }
    let mut options: Vec<Choice> = Vec::new();
    for o in q["options"].as_array().into_iter().flatten() {
        let label = line(if o.is_object() { &o["label"] } else { o });
        if label.is_empty() {
            return Err("an option has no label.".into());
        }
        if label.chars().count() > LABEL {
            return Err(format!(
                "an option's label is over {LABEL} characters: keep it to a few words and put the rest in description."
            ));
        }
        let description = Some(cut(line(&o["description"]), DESCRIPTION)).filter(|d| !d.is_empty());
        let new = Choice { label, description };
        match options.iter().find(|c| c.label.to_lowercase() == new.label.to_lowercase()) {
            Some(same) if *same == new => {}
            Some(_) => return Err(format!("two options are labelled {:?}: tell them apart.", new.label)),
            None => options.push(new),
        }
    }
    if options.len() > FEWEST_OPTIONS {
        // Left out from the end while two real ones stay.
        while options.len() > FEWEST_OPTIONS
            && let Some(at) = options.iter().rposition(|c| is_other(&c.label))
        {
            options.remove(at);
        }
    }
    match options.len() {
        0 | 1 => Err(format!(
            "it needs {FEWEST_OPTIONS} to {MOST_OPTIONS} different options (the person may always answer in their own words)."
        )),
        n if n > MOST_OPTIONS => Err(format!("{n} options are too many: give the {MOST_OPTIONS} most likely.")),
        _ => {
            let header = Some(line(&q["header"])).filter(|h| !h.is_empty()).unwrap_or_else(|| "Question".into());
            let multi = q["multi"] == true || q["multi"] == "true";
            Ok(Ask { header: cut(header, HEADER), question, options, multi })
        }
    }
}

/// What a face sent as answers, fitted to what was asked: only labels that were offered, one where one may be picked,
/// words without control characters, an entry for each question. Nothing said at all is a skip.
pub fn fitted(questions: &[Ask], said: &[Said]) -> Reply {
    let all: Vec<Said> = questions
        .iter()
        .enumerate()
        .map(|(i, q)| {
            let Some(s) = said.get(i) else { return Said::default() };
            // In the order they were offered, each once.
            let mut picked: Vec<String> =
                q.options.iter().filter(|o| s.picked.contains(&o.label)).map(|o| o.label.clone()).collect();
            if !q.multi {
                picked.truncate(1);
            }
            Said { picked, text: s.text.as_deref().and_then(words) }
        })
        .collect();
    if all.iter().all(|s| *s == Said::default()) { Reply::Skipped } else { Reply::Answered(all) }
}

/// The person's own words, as they are kept: line breaks stay, other control characters go. None when nothing is left.
fn words(s: &str) -> Option<String> {
    let s: String =
        s.replace("\r\n", "\n").chars().map(|c| if hidden(c) && c != '\n' { ' ' } else { c }).take(WORDS).collect();
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// One answer in a line: "SQLite, Postgres; in their own words: keep it small".
pub fn answer_line(s: &Said) -> String {
    let picked = s.picked.join(", ");
    match (&s.text, picked.is_empty()) {
        (None, true) => OPEN.into(),
        (None, false) => picked,
        (Some(t), true) => format!("in their own words: {t}"),
        (Some(t), false) => format!("{picked}; in their own words: {t}"),
    }
}

/// The tool's result: each question with its answer, or what to do without one.
pub fn result(questions: &[Ask], reply: &Reply) -> String {
    match reply {
        Reply::Skipped => SKIPPED.into(),
        Reply::Nobody => NOBODY.into(),
        Reply::Goal => GOAL.into(),
        Reply::Answered(all) => {
            let lines: Vec<String> =
                questions.iter().zip(all).map(|(q, s)| format!("Q: {}\nA: {}", q.question, answer_line(s))).collect();
            format!("{ANSWERED}{}", lines.join("\n"))
        }
    }
}

/// What a call asks, on one line: the first question, and how many more.
pub fn about(args: &Value) -> String {
    let Ok(all) = read(args) else { return String::new() };
    match all.as_slice() {
        [] => String::new(),
        [q] => q.question.clone(),
        [q, rest @ ..] => format!("{} (and {} more)", q.question, rest.len()),
    }
}

/// `ask_person`: made for a session a person sits at, with who asks them.
pub struct AskPerson {
    pub approver: Arc<dyn Approver>,
    /// The session's goals: while one is worked on, nobody is waited for.
    pub goals: Arc<GoalBook>,
    /// The person's hooks: Notification tells them that the agent waits, as before a permission question.
    pub hooks: Arc<Hooks>,
}

#[async_trait::async_trait]
impl Tool for AskPerson {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: NAME.into(),
            description: "Asks the person 1 to 4 questions and waits for the answers. Only for a decision that is theirs and that the work, the code or a sensible default cannot settle; never to ask whether to go on. They pick from 2 to 4 options or answer in their own words, so give no \"Other\"; put the one you advise first.".into(),
            parameters: json!({"type": "object", "properties": {"questions": {"type": "array", "items": {
                "type": "object", "properties": {
                    "header": {"type": "string", "description": "The topic, 16 characters at most."},
                    "question": {"type": "string"},
                    "options": {"type": "array", "items": {"type": "object", "properties": {
                        "label": {"type": "string", "description": "A few words."},
                        "description": {"type": "string", "description": "What it means or costs."}
                    }, "required": ["label"]}},
                    "multi": {"type": "boolean", "description": "Several may be picked."}
                }, "required": ["header", "question", "options"]
            }}}, "required": ["questions"]}),
        }
    }

    fn kind(&self) -> Kind {
        Kind::Read
    }

    fn subject(&self, args: &Value) -> String {
        about(args)
    }

    async fn run(&self, args: Value, _ctx: &Context) -> Output {
        let questions = match read(&args) {
            Ok(q) => q,
            Err(why) => return Output::error(why),
        };
        if self.goals.get().working() {
            return Output::ok(GOAL);
        }
        if self.hooks.has("Notification") {
            let said = json!({"message": format!("Code Arena asks: {}", self.subject(&args))});
            let _ = self.hooks.run("Notification", "", said).await;
        }
        let withdrawn = OnceLock::new();
        let reply = {
            let asked = Asking { questions: &questions, withdrawn: &withdrawn };
            let asking = self.approver.question(&asked);
            tokio::pin!(asking);
            tokio::select! {
                biased;
                r = &mut asking => Some(r),
                () = self.goals.worked_on() => {
                    let _ = withdrawn.set(WITHDRAWN.into());
                    None
                }
            }
        };
        Output::ok(reply.map_or_else(|| GOAL.to_string(), |r| result(&questions, &r)))
    }
}

#[cfg(test)]
#[path = "ask_person/tests.rs"]
mod tests;
