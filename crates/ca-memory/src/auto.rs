//! Automatic memory capture: after a turn, one short request asks the model what of it is worth keeping for this
//! project (commands that worked, conventions, corrections, decisions and why) and writes the answer into `.remember/`
//! with the same write the `remember_project` tool makes, so the person finds it where the agent's own notes are. The
//! person is told what was kept, in one line; nothing is kept silently.
//!
//! It runs between turns, never during one (the caller ends it when the next turn begins), at most once a turn, and not
//! for a turn too short to have taught anything, a window too tight for the extra prompt, memory turned off, or an
//! Arena that did not answer (its memory is then not the session's).

use std::path::Path;
use std::time::Duration;

use ca_llm::{Gateway, Message, Request, Thinking};

use crate::{Memory, local, project};

/// A model whose window is this or less is not asked: the prompt is too tight for another request.
pub const MIN_WINDOW: u64 = 16_384;
/// A turn with fewer tool calls than this, and no correction in the person's words, taught nothing.
pub const MIN_CALLS: usize = 3;
/// The most facts one turn keeps, and the most one fact has.
pub const MAX_ENTRIES: usize = 5;
pub const ENTRY_CHARS: usize = 240;
/// The most one topic file, and all of `.remember/`, may hold before capture stops adding.
pub const FILE_CAP: usize = 8_000;
pub const TOTAL_CAP: usize = 60_000;
/// How long the request may take.
const LIMIT: Duration = Duration::from_secs(60);
/// The most of the turn the request carries.
const PERSON_CHARS: usize = 1_500;
const ANSWER_CHARS: usize = 1_000;
const MOST_FILES: usize = 15;

/// The topics a fact is kept under (`.remember/<topic>.md`), with the section each has.
const TOPICS: &[(&str, &str)] = &[
    ("commands", "Commands that worked"),
    ("conventions", "Conventions"),
    ("decisions", "Decisions and why"),
    ("lessons", "Lessons and corrections"),
];

const SYSTEM: &str = "You keep a project's long memory. From one working turn, pick the lasting facts worth keeping for this project: a build, test or run command that worked, a convention, a correction the person made, a decision and its reason. Not what the code already shows, not one-off details, never secrets. At most 5, each one short sentence. Reply with one fact per line as: topic | section | fact. The topic is commands, conventions, decisions or lessons. If nothing is worth keeping, reply NONE.";

/// What the capture is given of a turn.
#[derive(Debug, Clone, Default)]
pub struct Turn {
    /// What the person said in it.
    pub persons: Vec<String>,
    /// The model's last words.
    pub answer: String,
    /// The files its tools wrote, as the person knows them.
    pub wrote: Vec<String>,
    pub tool_calls: usize,
    /// The model's window, in tokens.
    pub window: u64,
}

/// Why a turn is not captured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// Fewer than [`MIN_CALLS`] tool calls and no correction.
    Short,
    /// The window is [`MIN_WINDOW`] or less.
    Window,
    /// Memory is off for the person, or the project's memory is.
    Off,
    /// Arena is the session's memory and did not answer.
    Unreachable,
}

/// A fact worth keeping, as the model gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub topic: String,
    pub section: String,
    pub text: String,
}

/// Whether the person's words correct what the agent did or chose (the turn taught something even when it was short).
pub fn correction(text: &str) -> bool {
    let t = format!(" {} ", text.to_lowercase().replace(['\n', ',', '.', '!', '?', ';', ':'], " "));
    [
        " no ",
        " don't ",
        " dont ",
        " do not ",
        " not that ",
        " wrong ",
        " instead ",
        " actually ",
        " never ",
        " always ",
        " stop ",
        " i said ",
        " that's not ",
        " thats not ",
        " should be ",
        " should use ",
        " prefer ",
        " we use ",
        " we don't ",
    ]
    .iter()
    .any(|c| t.contains(c))
}

impl Memory {
    /// Why this turn is not captured, `None` when it is.
    pub fn capture_skip(&self, turn: &Turn) -> Option<Skip> {
        if self.denied() || !self.project_memory() {
            return Some(Skip::Off);
        }
        if turn.window <= MIN_WINDOW {
            return Some(Skip::Window);
        }
        if self.arena().is_some() && !self.online() {
            return Some(Skip::Unreachable);
        }
        if turn.tool_calls < MIN_CALLS && !turn.persons.iter().any(|p| correction(p)) {
            return Some(Skip::Short);
        }
        None
    }

    /// The capture of a turn that ended, begun in the background and told to `said` when it kept something. Not begun
    /// when [`Memory::capture_skip`] says no. An earlier one still running ends (at most one runs, for the last turn).
    pub fn capture_later(
        self: &std::sync::Arc<Self>,
        gateway: Gateway,
        model: String,
        turn: Turn,
        said: impl FnOnce(String) + Send + 'static,
    ) {
        self.end_capture();
        if self.capture_skip(&turn).is_some() {
            return;
        }
        let memory = self.clone();
        let task = tokio::spawn(async move {
            if let Some(line) = memory.capture(&gateway, &model, &turn).await {
                said(line);
            }
        });
        if let Ok(mut c) = self.capture.lock() {
            *c = Some(task.abort_handle());
        }
    }

    /// Ends the capture that is running: a turn begins, and the model is the turn's.
    pub fn end_capture(&self) {
        if let Some(h) = self.capture.lock().ok().and_then(|mut c| c.take()) {
            h.abort();
        }
    }

    /// Asks the model what of `turn` is worth keeping, and keeps it in `.remember/`. The line to tell the person
    /// ("Remembered: …"), or `None` when nothing was kept (a skip, a refusal, nothing new, a failed request).
    pub async fn capture(&self, gateway: &Gateway, model: &str, turn: &Turn) -> Option<String> {
        if self.capture_skip(turn).is_some() {
            return None;
        }
        let mut ask = request(model, turn);
        if let Some(thinking) = gateway.router.resolve(&mut ask) {
            ask.thinking = thinking;
        }
        let done = tokio::time::timeout(LIMIT, gateway.complete(&ask, &mut ca_llm::Quiet)).await.ok()?.ok()?;
        let saved = save_on(&self.root, &parse(&done.message.content), self.today());
        saying(&saved)
    }
}

/// The request: the turn, cut to a small size, and what to answer.
pub fn request(model: &str, turn: &Turn) -> Request {
    let mut user = String::from("The person said:\n");
    let mut room = PERSON_CHARS;
    // The latest words come first: each is cut, and the whole.
    for p in turn.persons.iter().rev() {
        if room == 0 {
            break;
        }
        let said = cut(p.trim(), room.min(600));
        room = room.saturating_sub(said.chars().count());
        user.push_str(&format!("- {said}\n"));
    }
    user.push_str(&format!("\nThe answer ended:\n{}\n", cut(turn.answer.trim(), ANSWER_CHARS)));
    if !turn.wrote.is_empty() {
        let shown: Vec<&str> = turn.wrote.iter().take(MOST_FILES).map(String::as_str).collect();
        let more = turn.wrote.len().saturating_sub(MOST_FILES);
        let more = if more > 0 { format!(" and {more} more") } else { String::new() };
        user.push_str(&format!("\nFiles changed: {}{more}\n", shown.join(", ")));
    }
    Request {
        model: model.to_string(),
        messages: vec![Message::system(SYSTEM), Message::user(user)],
        tools: Vec::new(),
        thinking: Thinking::Off,
        max_tokens: Some(400),
        tags: Vec::new(),
        tool_choice: None,
        what: Some("memory"),
        zero_thinking_budget: false,
        after_tools: false,
        fallback: Vec::new(),
        routed_from: None,
        ..Default::default()
    }
}

/// `text` cut to `max` characters on a word, with an ellipsis.
fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let head: String = text.chars().take(max.saturating_sub(1)).collect();
    let on_word =
        head.rsplit_once(char::is_whitespace).map(|(h, _)| h.to_string()).filter(|h| h.len() * 2 > head.len());
    format!("{}…", on_word.unwrap_or(head).trim_end())
}

/// The facts in the model's reply: lines of `topic | section | fact`, at most [`MAX_ENTRIES`], each cut to
/// [`ENTRY_CHARS`]; `NONE`, prose and anything that looks like a secret give none.
pub fn parse(reply: &str) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for line in reply.lines() {
        let line = line.trim().trim_start_matches(['-', '*', '•']).trim_start();
        let line = line.trim_start_matches(|c: char| c.is_ascii_digit()).trim_start_matches(['.', ')']).trim();
        let mut parts = line.splitn(3, '|').map(str::trim);
        let (Some(topic), Some(section), Some(text)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let topic: String = topic.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        let (topic, default_section) = match TOPICS.iter().find(|(t, _)| *t == topic) {
            Some((t, s)) => (t.to_string(), *s),
            None => ("lessons".to_string(), "Lessons and corrections"),
        };
        let section = section.trim_start_matches('#').trim();
        let section = if section.is_empty() || section.chars().count() > 60 { default_section } else { section };
        let text = cut(text.trim().trim_start_matches(['-', '*']).trim(), ENTRY_CHARS);
        if text.chars().count() < 8
            || secret(&text)
            || crate::guard::refusal(&text).is_some()
            || crate::guard::refusal(section).is_some()
            || out.iter().any(|e| e.text == text)
        {
            continue;
        }
        out.push(Entry { topic, section: section.to_string(), text });
        if out.len() == MAX_ENTRIES {
            break;
        }
    }
    out
}

/// A text that looks like it holds a key or a password.
fn secret(text: &str) -> bool {
    let t = text.to_lowercase();
    ["password", "passwd", "secret", "api key", "api_key", "apikey", "token", "private key", "bearer "]
        .iter()
        .any(|w| t.contains(w) && (t.contains('=') || t.contains(':')))
        || t.contains("sk-")
        || t.contains("-----begin")
}

/// Keeps the entries in `.remember/<topic>.md`, as the `remember_project` write does: those not there already (by the
/// words that count) and within the sizes a file and the folder may reach. The entries kept, with the file of each.
pub fn save(root: &Path, entries: &[Entry]) -> Vec<(Entry, String)> {
    save_on(root, entries, chrono::Local::now().date_naive())
}

/// [`save`] on a given day (what `updated` of a typed file says).
pub fn save_on(root: &Path, entries: &[Entry], today: chrono::NaiveDate) -> Vec<(Entry, String)> {
    let folder = root.join(project::FOLDER);
    // Everything there: its size, and its lines to tell what is there already.
    let mut total = 0;
    let mut known: Vec<String> = Vec::new();
    for f in project::markdown_files(&folder) {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        total += text.len();
        for l in text.lines() {
            let l = l.trim().trim_start_matches(['-', '*']).trim();
            if l.len() >= 8 && !l.starts_with('#') {
                known.push(l.to_string());
            }
        }
    }
    let mut kept = Vec::new();
    for e in entries {
        let name = format!("{}.md", e.topic);
        let bullet = format!("- {}", e.text);
        if total + bullet.len() > TOTAL_CAP {
            break;
        }
        if known.iter().any(|k| same(&e.text, k)) {
            continue;
        }
        let stamp = project::Stamp { today, add: false };
        let Ok(p) = project::prepare_on(root, Some(&name), &e.section, &bullet, false, Some(stamp)) else { continue };
        if p.after.len() > FILE_CAP {
            continue;
        }
        if let Some(d) = p.file.parent()
            && std::fs::create_dir_all(d).is_err()
        {
            continue;
        }
        let before = std::fs::metadata(&p.file).map(|m| m.len() as usize).unwrap_or(0);
        if ca_core::durable::write(&p.file, p.after.as_bytes()).is_err() {
            continue;
        }
        total = (total + p.after.len()).saturating_sub(before);
        known.push(e.text.clone());
        kept.push((e.clone(), name));
    }
    // The index in MEMORY.md, when it has one, follows the files.
    if !kept.is_empty() {
        let main = folder.join(project::MAIN);
        let now = std::fs::read_to_string(&main).ok();
        if let Some(index) = crate::typed::refreshed(&folder, now.as_deref(), false) {
            let _ = ca_core::durable::write(&main, index.as_bytes());
        }
    }
    kept
}

/// Whether two lines say the same: the same words, or one holds the other's, or nearly all of the words that count.
fn same(a: &str, b: &str) -> bool {
    let (na, nb) = (norm(a), norm(b));
    if na == nb || nb.contains(&na) || na.contains(&nb) && nb.len() * 2 > na.len() {
        return true;
    }
    let (wa, wb) = (local::words(a), local::words(b));
    let shared = wa.intersection(&wb).count();
    let all = wa.union(&wb).count();
    all > 0 && wa.len() >= 3 && shared * 10 >= all * 8
}

/// A fact's words in lower case, one space between: to find the same fact written again.
fn norm(text: &str) -> String {
    text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// The line that tells the person what was kept.
pub fn saying(saved: &[(Entry, String)]) -> Option<String> {
    if saved.is_empty() {
        return None;
    }
    let texts: Vec<&str> = saved.iter().map(|(e, _)| e.text.trim_end_matches('.')).collect();
    let mut files: Vec<&str> = Vec::new();
    for (_, f) in saved {
        if !files.contains(&f.as_str()) {
            files.push(f);
        }
    }
    Some(format!(
        "Remembered: {} (in {})",
        cut(&texts.join("; "), 300),
        files.iter().map(|f| format!("{}/{f}", project::FOLDER)).collect::<Vec<_>>().join(", ")
    ))
}
