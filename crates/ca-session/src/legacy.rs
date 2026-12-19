//! Sessions written by the older .NET (C#) Code Arena, read back so that the Rust program can keep them.
//!
//! That program (Arena Code, then Code Arena 5.x to 8.x, released with the Arena of the same number) kept each
//! session as one JSON Lines file, `<data folder>/sessions/<id>.jsonl`, `<id>` being `yyyyMMdd-HHmmss-xxxxxx`. A line
//! is one event with a `type`:
//!
//! - `session` (the first line): `id`, `cwd`, `model`, `created`, `version`.
//! - `message`: `message` (the model's own shape: `role`, `content` as text or as parts, `tool_calls`,
//!   `tool_call_id`, `reasoning_content`), and from 5.6 on `at`, `n` (its number), `model`, `usage`, `ms`, `kind`
//!   (`note`, `meanwhile`), `from` (`web`) and `id` (Arena's, for a web message), `status`, and shown-only `agents`
//!   and `context`.
//! - `compact`: the model's history after a compaction, a summary message first (`from` says where in the whole
//!   conversation what it reads word for word starts; the early files have none).
//! - `rewrite{keep}`: the conversation is cut back to its first `keep` messages (a rewind, or the web's followed).
//! - `sync{conversation}`, `sent{sent: [[n, id]]}`, `rated{key, rating}`: what Arena has of it.
//! - `usage`, `model`, `project`, `plan`, `goal`, `tools`, `todos`, `summary`, `results`, `branch`, `shown`,
//!   `assistant`, `*_sent`: the session's other state.
//!
//! The reading follows the last .NET reader (`SessionData.Apply`, 8.1), which read every earlier file too, and is
//! as forgiving as it was: a line that is not JSON (one cut short when the program stopped) is counted and passed, a
//! message that cannot be made into a message is counted and left, a field of another type is taken as absent. The
//! whole conversation is what is kept (not only what the model read after its last compaction).
//!
//! Reading never writes: the old files are only opened for reading.

use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use ca_llm::{Message, Role, ToolCall};
use serde_json::{Value, json};

/// What opens a compaction's summary message (the .NET program's own words, the same in every release).
const SUMMARY_MARK: &str = "[The conversation so far, summarized";
/// What opens a long turn's earlier steps in brief, and what comes before those steps.
const TURN_HEAD: &str = "[The conversation so far, summarized to fit the model's window: the person's message, and your earlier steps of this turn]";
const STEPS_MARK: &str = "Your steps so far:";

/// One message of an old conversation, as the Rust store keeps it.
#[derive(Debug, Clone, PartialEq)]
pub struct LegacyMessage {
    pub message: Message,
    /// When it was written (milliseconds since 1970).
    pub at: i64,
    /// Whether it begins a turn: the person's own words (not a note of the program's, not one sent meanwhile).
    pub begins_turn: bool,
    /// The model that wrote an answer.
    pub model: Option<String>,
    /// An answer's request: tokens used (`prompt`, `cached`, `completion`) and how long it took.
    pub usage: Option<Usage>,
    /// Arena's id for it, when the old program had sent it (empty: Arena had it, its id was never known).
    pub arena: Option<String>,
    /// The person's rating of it, as Arena kept it.
    pub rating: Option<Value>,
    /// The program's own word to the model (the connection dropped), or one the person sent while it worked.
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Usage {
    pub prompt: i64,
    pub cached: i64,
    pub completion: i64,
    pub ms: Option<i64>,
}

/// An old session, read.
#[derive(Debug, Clone, PartialEq)]
pub struct LegacySession {
    /// The file's name without its extension (the session's id there).
    pub id: String,
    /// The program's version that began it (`7.8.3`), when the header says.
    pub version: Option<String>,
    /// Whether the file has the session's header line (a file that has neither it nor a message is no session).
    pub header: bool,
    /// The folder it was in, as the old program kept it.
    pub cwd: Option<String>,
    /// The model it ended with.
    pub model: String,
    pub created: i64,
    pub updated: i64,
    pub messages: Vec<LegacyMessage>,
    /// Each compaction: the last message it covers (a place in `messages`) and its summary. In order.
    pub compactions: Vec<(i64, String)>,
    /// The chat in Arena it was kept with, when it was.
    pub chat: Option<String>,
    /// Messages that could not be made into messages and were left.
    pub skipped: usize,
    /// Lines that were not JSON (or not an object): a line cut short by a stop, or damage.
    pub bad_lines: usize,
    /// Lines longer than [`MOST_LINE`], passed unread (counted apart from `bad_lines`, which are damaged lines).
    pub too_long: usize,
}

/// A line's header, found without reading the file: what the list and the count need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub version: Option<String>,
    pub cwd: Option<String>,
}

/// The largest line read whole: 32 MiB. A line is held in memory once, and again as a parsed value (several times its
/// size), so the bound is what one line may cost; the usual line is a few KB, and a compaction's line, which holds a
/// whole history with its pictures as base64, is some MB. A longer line is not parsed: it is counted in `too_long`
/// and passed without being held (its rest is read in 1 MiB pieces and dropped), and the chat's other lines come over.
pub const MOST_LINE: usize = 32 * 1024 * 1024;
// A line costs its size again as a parsed value, several times over: not a bound to be raised without thought.
const _: () = assert!(MOST_LINE <= 64 * 1024 * 1024);

/// The first line's `session` entry, for the list.
pub fn header(path: &Path) -> Option<Header> {
    let file = std::fs::File::open(path).ok()?;
    let mut line = Vec::new();
    // The header is the first line, a few hundred bytes: never read more than that to learn it.
    BufReader::new(file.take(64 * 1024)).read_until(b'\n', &mut line).ok()?;
    let v = parse(&line)?;
    (v.get("type").and_then(Value::as_str) == Some("session"))
        .then(|| Header { version: text(v.get("version")), cwd: text(v.get("cwd")) })
}

fn parse(bytes: &[u8]) -> Option<Value> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    // The old reader drops the zeros a power-off can leave before a line, so that line is not lost.
    let start = bytes.iter().position(|b| *b != 0).unwrap_or(bytes.len());
    let text = String::from_utf8_lossy(&bytes[start..]);
    let v: Value = serde_json::from_str(text.trim()).ok()?;
    v.is_object().then_some(v)
}

fn text(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn whole(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn time(v: Option<&Value>) -> Option<i64> {
    let s = v?.as_str()?;
    chrono::DateTime::parse_from_rfc3339(s.trim()).ok().map(|t| t.timestamp_millis())
}

/// One place in the conversation.
struct Item {
    /// Its number (`n`), which Arena knows it by, else its place.
    key: i64,
    /// None: it could not be made into a message (kept so that the places `compact` and `rewrite` name stay true).
    m: Option<LegacyMessage>,
}

/// An old session's file read whole. `modified` is the file's own time, used where a line has none.
pub fn read(path: &Path) -> std::io::Result<LegacySession> {
    let modified = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let id = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    read_from(BufReader::new(std::fs::File::open(path)?), &id, modified)
}

/// The same, from any reader (the tests'): `id` is the session's, `modified` the time to fall back on.
pub fn read_from(input: impl BufRead, id: &str, modified: i64) -> std::io::Result<LegacySession> {
    read_bounded(input, id, modified, MOST_LINE)
}

/// [`read_from`] with the longest line given (the tests use a small one).
pub fn read_bounded(
    mut input: impl BufRead,
    id: &str,
    modified: i64,
    most_line: usize,
) -> std::io::Result<LegacySession> {
    let mut s = Reader::new(id, modified);
    let mut line = Vec::new();
    loop {
        line.clear();
        // One line at a time, whatever its length: the file is never read whole into memory, and no more than
        // `most_line` of a line is ever held.
        let n = (&mut input).take(most_line as u64 + 1).read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        // Longer than the bound, and not ended: a line of exactly the bound with its newline is a line like any.
        if line.len() > most_line && line.last() != Some(&b'\n') {
            s.too_long += 1;
            // The rest of that line is passed, a piece at a time.
            loop {
                line.clear();
                let n = (&mut input).take(1 << 20).read_until(b'\n', &mut line)?;
                if n == 0 || line.last() == Some(&b'\n') {
                    break;
                }
            }
            continue;
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        match parse(&line) {
            Some(v) => s.apply(&v),
            None => s.bad_lines += 1,
        }
    }
    Ok(s.finish())
}

struct Reader {
    id: String,
    modified: i64,
    version: Option<String>,
    header: bool,
    cwd: Option<String>,
    model: Option<String>,
    created: Option<i64>,
    stream: Vec<Item>,
    /// How many message lines the file has had (the next one's number).
    keys: i64,
    compactions: Vec<(usize, String)>,
    chat: Option<String>,
    /// An answer's tokens are written just before the answer itself.
    pending: Option<Usage>,
    skipped: usize,
    bad_lines: usize,
    too_long: usize,
    /// A session from before ids: Arena has the first so many messages the session added, by count.
    pushed: Option<usize>,
}

impl Reader {
    fn new(id: &str, modified: i64) -> Self {
        Reader {
            id: id.to_string(),
            modified,
            version: None,
            header: false,
            cwd: None,
            model: None,
            created: None,
            stream: Vec::new(),
            keys: 0,
            compactions: Vec::new(),
            chat: None,
            pending: None,
            skipped: 0,
            bad_lines: 0,
            too_long: 0,
            pushed: None,
        }
    }

    fn apply(&mut self, e: &Value) {
        match e.get("type").and_then(Value::as_str) {
            Some("session") => {
                self.header = true;
                self.cwd = text(e.get("cwd")).or(self.cwd.take());
                self.model = text(e.get("model")).or(self.model.take());
                self.version = text(e.get("version")).or(self.version.take());
                self.created = time(e.get("created")).or(self.created);
            }
            Some("message") => self.message(e),
            Some("sync") => {
                self.chat = text(e.get("conversation"));
                if let Some(pushed) = whole(e.get("pushed")) {
                    self.pushed = Some(pushed.max(0) as usize);
                }
            }
            Some("rated") => {
                if let Some(key) = whole(e.get("key"))
                    && let Some(at) = self.stream.iter().rposition(|i| i.key == key)
                    && let Some(m) = &mut self.stream[at].m
                {
                    m.rating = e.get("rating").filter(|r| r.is_object()).cloned();
                }
            }
            Some("sent") => {
                for pair in e.get("sent").and_then(Value::as_array).into_iter().flatten() {
                    let Some([key, id]) = pair.as_array().map(Vec::as_slice) else { continue };
                    let (Some(key), Some(id)) = (whole(Some(key)), id.as_str()) else { continue };
                    if let Some(at) = self.stream.iter().rposition(|i| i.key == key)
                        && let Some(m) = &mut self.stream[at].m
                        && m.arena.is_none()
                    {
                        m.arena = Some(id.to_string());
                    }
                }
            }
            Some("rewrite") => {
                let keep = whole(e.get("keep")).map_or(self.stream.len(), |k| k.max(0) as usize).min(self.stream.len());
                self.stream.truncate(keep);
                self.compactions.retain(|(through, _)| *through < keep);
            }
            Some("compact") => self.compact(e),
            Some("model") => self.model = text(e.get("model")).or(self.model.take()),
            Some("usage") => {
                self.pending = Some(Usage {
                    prompt: whole(e.get("prompt")).unwrap_or(0),
                    cached: whole(e.get("cached")).unwrap_or(0),
                    completion: whole(e.get("completion")).unwrap_or(0),
                    ms: None,
                });
            }
            _ => {}
        }
    }

    fn message(&mut self, e: &Value) {
        let Some(body) = e.get("message").filter(|m| m.is_object()) else {
            // A message line with no message in it: the old reader passed it too (it is not counted as a place).
            self.skipped += 1;
            return;
        };
        let key = whole(e.get("n")).unwrap_or(self.keys);
        self.keys = self.keys.max(key.saturating_add(1));
        let web = e.get("from").and_then(Value::as_str) == Some("web");
        let model = text(e.get("model")).or_else(|| self.model.clone());
        let converted = convert(body);
        let usage = e.get("usage").filter(|u| u.is_object()).map(|u| Usage {
            prompt: whole(u.get("prompt")).unwrap_or(0),
            cached: whole(u.get("cached")).unwrap_or(0),
            completion: whole(u.get("completion")).unwrap_or(0),
            ms: None,
        });
        let is_answer = converted.as_ref().is_some_and(|m| m.role == Role::Assistant);
        let usage = usage.or(if is_answer { self.pending } else { None });
        self.pending = None;
        let Some(message) = converted else {
            self.skipped += 1;
            self.stream.push(Item { key, m: None });
            return;
        };
        let kind = text(e.get("kind"));
        let at = time(e.get("at"))
            .or_else(|| self.stream.iter().rev().find_map(|i| i.m.as_ref().map(|m| m.at)))
            .or(self.created)
            .unwrap_or(self.modified);
        let begins_turn = message.role == Role::User && !matches!(kind.as_deref(), Some("note" | "meanwhile"));
        let ms = whole(e.get("ms"));
        self.stream.push(Item {
            key,
            m: Some(LegacyMessage {
                message,
                at,
                begins_turn,
                model: if is_answer { model } else { None },
                usage: usage.map(|u| Usage { ms, ..u }),
                // A message from the web without an id is from a session before ids: Arena has it.
                arena: text(e.get("id")).or(web.then(String::new)),
                rating: None,
                kind,
            }),
        });
    }

    /// A compaction line: where in the conversation what the model reads word for word starts, and the summary that
    /// stands for what came before it.
    fn compact(&mut self, e: &Value) {
        let Some(all) = e.get("messages").and_then(Value::as_array) else { return };
        let count = self.stream.len();
        // The early files give no `from`: what the model read was the summary (and its acknowledgment) and then the
        // last messages of the conversation word for word.
        let lead = leading_summary(all);
        let from = match whole(e.get("from")) {
            Some(f) => f.max(0) as usize,
            None => count.saturating_sub(all.len() - lead),
        }
        .min(count);
        if from == 0 {
            // The model reads the whole conversation again (gone back to before a compaction): no summary stands.
            self.compactions.clear();
            return;
        }
        // How many of the model's messages are the summary: all but those the conversation holds from `from` on.
        let prefix = all.len().saturating_sub(count - from);
        let first: Vec<&Value> = all.iter().take(prefix).collect();
        if let Some(summary) = summary_text(&first) {
            self.compactions.retain(|(through, _)| *through != from - 1);
            self.compactions.push((from - 1, summary));
        }
    }

    fn finish(self) -> LegacySession {
        // The places the old conversation had, and the places the kept messages have now.
        let mut places = Vec::with_capacity(self.stream.len() + 1);
        let mut kept = 0usize;
        for item in &self.stream {
            places.push(kept);
            kept += usize::from(item.m.is_some());
        }
        places.push(kept);
        let mut compactions: Vec<(i64, String)> = Vec::new();
        for (through, summary) in &self.compactions {
            let covered = places.get(*through + 1).copied().unwrap_or(kept);
            if covered > 0 {
                let through = covered as i64 - 1;
                match compactions.last_mut() {
                    Some(last) if last.0 == through => last.1 = summary.clone(),
                    _ => compactions.push((through, summary.clone())),
                }
            }
        }
        // A message a rating or a tool's result comes with is kept as it was: the order is the file's.
        let mut messages: Vec<LegacyMessage> = self.stream.into_iter().filter_map(|i| i.m).collect();
        // "Arena has the first so many of the session's own": a session from before ids.
        if let Some(pushed) = self.pushed {
            for m in messages.iter_mut().filter(|m| m.arena.is_none()).take(pushed) {
                m.arena = Some(String::new());
            }
        }
        let created = self.created.or_else(|| messages.first().map(|m| m.at)).unwrap_or(self.modified);
        let updated = messages.iter().map(|m| m.at).max().unwrap_or(self.modified).max(created);
        LegacySession {
            id: self.id,
            version: self.version,
            header: self.header,
            cwd: self.cwd,
            model: self.model.unwrap_or_default(),
            created,
            updated,
            messages,
            compactions,
            chat: self.chat,
            skipped: self.skipped,
            bad_lines: self.bad_lines,
            too_long: self.too_long,
        }
    }
}

/// How many of a compaction's first messages are its summary (the summary and the model's "Understood").
fn leading_summary(all: &[Value]) -> usize {
    let is_summary = |m: &Value| {
        m.get("role").and_then(Value::as_str) == Some("user")
            && m.get("content").and_then(Value::as_str).is_some_and(|c| c.starts_with(SUMMARY_MARK))
    };
    match all.iter().rposition(is_summary) {
        Some(at) if at < 3 => {
            let ack = all.get(at + 1).is_some_and(|m| m.get("role").and_then(Value::as_str) == Some("assistant"));
            at + 1 + usize::from(ack)
        }
        _ => 0,
    }
}

/// What a compaction's first messages say of what they stand for: the summary, or a long turn's earlier steps in
/// brief. None when they are no compaction's.
fn summary_text(prefix: &[&Value]) -> Option<String> {
    let said = prefix
        .iter()
        .rev()
        .filter(|m| m.get("role").and_then(Value::as_str) == Some("user"))
        .filter_map(|m| m.get("content").and_then(Value::as_str))
        .find(|c| c.starts_with(SUMMARY_MARK))?;
    if said.starts_with(TURN_HEAD) {
        let mark = format!("\n\n{STEPS_MARK}\n\n");
        let at = said.rfind(&mark)?;
        return Some(said[at + mark.len()..].to_string());
    }
    Some(match said.find("\n\n") {
        Some(start) => said[start + 2..].to_string(),
        None => said.to_string(),
    })
}

/// A message as the old program kept it (the chat-completions shape most model providers share, with `reasoning_content`) made into the Rust one.
/// None when no role can be found.
pub fn convert(v: &Value) -> Option<Message> {
    let role = match v.get("role")?.as_str()?.trim().to_ascii_lowercase().as_str() {
        "system" | "developer" => Role::System,
        "user" => Role::User,
        "assistant" => Role::Assistant,
        "tool" | "function" => Role::Tool,
        _ => return None,
    };
    let mut images = Vec::new();
    let content = match v.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => {
            let mut words = Vec::new();
            for p in parts {
                match p {
                    Value::String(s) => words.push(s.clone()),
                    Value::Object(_) => {
                        if let Some(t) = p.get("text").and_then(Value::as_str) {
                            words.push(t.to_string());
                        }
                        let url = match p.get("image_url") {
                            Some(Value::String(u)) => Some(u.as_str()),
                            Some(o) => o.get("url").and_then(Value::as_str),
                            None => None,
                        };
                        if let Some(u) = url.filter(|u| !u.is_empty()) {
                            images.push(u.to_string());
                        }
                    }
                    _ => {}
                }
            }
            words.join("\n")
        }
        _ => String::new(),
    };
    for url in v.get("images").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
        images.push(url.to_string());
    }
    let reasoning = ["reasoning_content", "reasoning"]
        .iter()
        .find_map(|k| v.get(*k).and_then(Value::as_str).filter(|r| !r.is_empty()))
        .map(str::to_string);
    let tool_calls = v
        .get("tool_calls")
        .and_then(Value::as_array)
        .map(|calls| {
            calls
                .iter()
                .enumerate()
                .filter(|(_, c)| c.is_object())
                .map(|(i, c)| {
                    let f = c.get("function").filter(|f| f.is_object()).unwrap_or(c);
                    ToolCall {
                        id: text(c.get("id")).unwrap_or_else(|| format!("call_{i}")),
                        // A call with no name still keeps its place: its result names it.
                        name: f
                            .get("name")
                            .and_then(Value::as_str)
                            .filter(|n| !n.is_empty())
                            .unwrap_or("tool")
                            .to_string(),
                        arguments: match f.get("arguments") {
                            Some(Value::String(s)) => s.clone(),
                            Some(Value::Null) | None => "{}".into(),
                            Some(a) => a.to_string(),
                        },
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    Some(Message { role, content, tool_calls, tool_call_id: text(v.get("tool_call_id")), reasoning, images })
}

/// What a turn used, kept on its last answer as the Rust store keeps it.
pub fn turn_usage(usages: &[(&Usage, Option<&str>)]) -> Value {
    let (mut prompt, mut cached, mut completion, mut ms) = (0, 0, 0, 0);
    let mut timed = false;
    for (u, _) in usages {
        prompt += u.prompt;
        cached += u.cached;
        completion += u.completion;
        if let Some(m) = u.ms {
            ms += m;
            timed = true;
        }
    }
    let mut v = json!({"prompt": prompt, "cached": cached, "completion": completion});
    if timed {
        v["ms"] = json!(ms);
    }
    if let Some(model) = usages.iter().rev().find_map(|(_, m)| *m) {
        v["model"] = json!(model);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> LegacySession {
        read_from(text.as_bytes(), "20261107-215122-abcdef", 1_000).expect("read")
    }

    #[test]
    fn a_line_longer_than_the_bound_is_counted_apart_and_passed_without_losing_the_lines_around_it() {
        let header = r#"{"type":"session","id":"x","cwd":"/w","model":"m","version":"7.8.3"}"#;
        let first = r#"{"type":"message","message":{"role":"user","content":"before"}}"#;
        let last = r#"{"type":"message","message":{"role":"assistant","content":"after"}}"#;
        let long = format!(r#"{{"type":"message","message":{{"role":"user","content":"{}"}}}}"#, "x".repeat(5_000));
        let text = format!("{header}\n{first}\n{long}\n{last}\n");
        let s = read_bounded(text.as_bytes(), "x", 1, 1_000).expect("read");
        assert_eq!((s.too_long, s.bad_lines), (1, 0), "counted apart from damaged lines");
        assert_eq!(s.messages.len(), 2);
        assert_eq!(s.messages[1].message.content, "after");
        // A last line with no newline, too long, is passed too.
        let s = read_bounded(format!("{header}\n{first}\n{long}").as_bytes(), "x", 1, 1_000).expect("read");
        assert_eq!((s.too_long, s.messages.len()), (1, 1));
    }

    #[test]
    fn a_line_of_exactly_the_bound_is_read_and_the_bound_is_a_safe_size() {
        let line = r#"{"type":"message","message":{"role":"user","content":"ok"}}"#;
        let s = read_bounded(format!("{line}\n{line}\n").as_bytes(), "x", 1, line.len()).expect("read");
        assert_eq!((s.too_long, s.messages.len()), (0, 2));
    }

    #[test]
    fn zeros_a_power_off_left_before_a_line_do_not_lose_that_line() {
        let header = r#"{"type":"session","id":"20261107-215122-abcdef","cwd":"/w","model":"m","created":"2026-11-07T21:51:22.0000000+00:00","version":"7.8.3"}"#;
        let message = r#"{"type":"message","message":{"role":"user","content":"hello"}}"#;
        let text = format!("\0\0\0{header}\n\0\0{message}\n");
        let s = lines(&text);
        assert_eq!(s.bad_lines, 0, "no line is counted as bad");
        assert_eq!(s.messages.len(), 1, "the message after the zeros is kept");
    }

    #[test]
    fn the_first_form_has_messages_a_model_and_tokens_and_no_times() {
        // Arena Code before its sync: no times, no numbers, tokens written before the answer.
        let s = lines(
            r#"{"type":"session","id":"x","cwd":"/work/app","model":"qwen","created":"2026-10-05T10:00:00.1234567+03:30","version":"5.6.1"}
{"type":"message","message":{"role":"user","content":"hello there"}}
{"type":"usage","prompt":10,"cached":4,"completion":3}
{"type":"message","message":{"role":"assistant","content":"hi","reasoning_content":"thinking"}}
{"type":"todos","todos":[{"content":"a","status":"pending"}]}
"#,
        );
        assert_eq!(
            (s.cwd.as_deref(), s.version.as_deref(), s.model.as_str()),
            (Some("/work/app"), Some("5.6.1"), "qwen")
        );
        assert_eq!(s.messages.len(), 2);
        assert_eq!(s.messages[1].message.reasoning.as_deref(), Some("thinking"));
        assert_eq!(s.messages[1].usage, Some(Usage { prompt: 10, cached: 4, completion: 3, ms: None }));
        assert_eq!(s.messages[1].model.as_deref(), Some("qwen"));
        assert!(s.messages[0].begins_turn && !s.messages[1].begins_turn);
        // The header's time stands for lines with none of their own.
        assert_eq!(s.messages[0].at, s.created);
        assert_eq!(s.created, 1_791_181_800_123);
    }

    #[test]
    fn a_calls_results_and_a_pictures_parts_come_across() {
        let s = lines(
            r#"{"type":"message","at":"2026-11-07T21:51:22+00:00","n":0,"message":{"role":"user","content":[{"type":"text","text":"look"},{"type":"image_url","image_url":{"url":"data:image/png;base64,AAAA"}}]}}
{"type":"message","at":"2026-11-07T21:51:23+00:00","n":1,"model":"m1","usage":{"prompt":5,"cached":0,"completion":2},"ms":900,"message":{"role":"assistant","content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"read_file","arguments":"{\"path\":\"a\"}"}},{"function":{"name":"ls","arguments":{"d":"."}}}]}}
{"type":"message","at":"2026-11-07T21:51:24+00:00","n":2,"message":{"role":"tool","tool_call_id":"c1","content":"file text"}}
"#,
        );
        let m = &s.messages;
        assert_eq!((m[0].message.content.as_str(), m[0].message.images.len()), ("look", 1));
        assert_eq!(m[1].message.tool_calls.len(), 2);
        assert_eq!(m[1].message.tool_calls[0].arguments, "{\"path\":\"a\"}");
        assert_eq!(m[1].message.tool_calls[1].id, "call_1");
        assert_eq!(m[1].message.tool_calls[1].arguments, "{\"d\":\".\"}");
        assert_eq!(m[1].usage.map(|u| (u.prompt, u.ms)), Some((5, Some(900))));
        assert_eq!(m[2].message.tool_call_id.as_deref(), Some("c1"));
        assert!(!m[2].begins_turn);
    }

    #[test]
    fn a_sync_link_sent_ids_web_messages_and_ratings_are_read() {
        let s = lines(
            r#"{"type":"message","at":"2026-11-07T21:51:22+00:00","n":0,"message":{"role":"user","content":"q"}}
{"type":"message","at":"2026-11-07T21:51:23+00:00","n":1,"message":{"role":"assistant","content":"a"}}
{"type":"message","at":"2026-11-07T21:51:24+00:00","from":"web","id":"w9","n":2,"message":{"role":"user","content":"web"}}
{"type":"message","at":"2026-11-07T21:51:24+00:00","from":"web","n":3,"message":{"role":"user","content":"older web"}}
{"type":"sync","conversation":"chat-1"}
{"type":"sent","sent":[[0,"a0"],[1,"a1"],["bad"],[7,"a7"]],"summary":null}
{"type":"rated","key":1,"rating":{"up":true}}
{"type":"message","at":"2026-11-07T21:51:30+00:00","n":4,"message":{"role":"assistant","content":"unsent"}}
"#,
        );
        assert_eq!(s.chat.as_deref(), Some("chat-1"));
        let arena: Vec<Option<&str>> = s.messages.iter().map(|m| m.arena.as_deref()).collect();
        assert_eq!(arena, [Some("a0"), Some("a1"), Some("w9"), Some(""), None]);
        assert_eq!(s.messages[1].rating, Some(json!({"up": true})));
    }

    #[test]
    fn a_rewrite_cuts_the_conversation_back_and_what_follows_is_added() {
        let s = lines(
            r#"{"type":"message","n":0,"message":{"role":"user","content":"one"}}
{"type":"message","n":1,"message":{"role":"assistant","content":"two"}}
{"type":"message","n":2,"message":{"role":"user","content":"three"}}
{"type":"rewrite","keep":1,"rewind":true}
{"type":"message","n":3,"message":{"role":"assistant","content":"four"}}
"#,
        );
        let said: Vec<&str> = s.messages.iter().map(|m| m.message.content.as_str()).collect();
        assert_eq!(said, ["one", "four"]);
    }

    #[test]
    fn a_compaction_with_its_from_becomes_a_summary_through_the_message_before_it() {
        let summary = "[The conversation so far, summarized to fit the model's window]\\n\\n## Goal\\nfix it";
        let text = format!(
            r#"{{"type":"message","n":0,"message":{{"role":"user","content":"one"}}}}
{{"type":"message","n":1,"message":{{"role":"assistant","content":"two"}}}}
{{"type":"message","n":2,"message":{{"role":"user","content":"three"}}}}
{{"type":"compact","from":2,"charsPerToken":3.5,"web":null,"messages":[{{"role":"user","content":"{summary}"}},{{"role":"assistant","content":"Understood: I have the summary and carry on from there."}},{{"role":"user","content":"three"}}]}}
{{"type":"message","n":3,"message":{{"role":"assistant","content":"four"}}}}
"#
        );
        let s = lines(&text);
        assert_eq!(s.messages.len(), 4, "every message stays, compacted or not");
        assert_eq!(s.compactions, [(1, "## Goal\nfix it".to_string())]);
    }

    #[test]
    fn an_early_compaction_has_no_from_and_the_summary_still_covers_what_came_before() {
        let summary = "[The conversation so far, summarized to fit the model's window]\\n\\nolder things";
        let text = format!(
            r#"{{"type":"message","message":{{"role":"user","content":"a"}}}}
{{"type":"message","message":{{"role":"assistant","content":"b"}}}}
{{"type":"message","message":{{"role":"user","content":"c"}}}}
{{"type":"message","message":{{"role":"assistant","content":"d"}}}}
{{"type":"compact","messages":[{{"role":"user","content":"{summary}"}},{{"role":"assistant","content":"Understood: I have the summary and carry on from there."}},{{"role":"user","content":"c"}},{{"role":"assistant","content":"d"}}]}}
{{"type":"message","message":{{"role":"user","content":"e"}}}}
"#
        );
        let s = lines(&text);
        assert_eq!(s.messages.len(), 5);
        assert_eq!(s.compactions, [(1, "older things".to_string())]);
    }

    #[test]
    fn a_compaction_before_a_rewrite_that_cuts_into_what_it_covers_is_gone() {
        let summary = "[The conversation so far, summarized to fit the model's window]\\n\\nx";
        let text = format!(
            r#"{{"type":"message","n":0,"message":{{"role":"user","content":"a"}}}}
{{"type":"message","n":1,"message":{{"role":"assistant","content":"b"}}}}
{{"type":"message","n":2,"message":{{"role":"user","content":"c"}}}}
{{"type":"compact","from":2,"messages":[{{"role":"user","content":"{summary}"}},{{"role":"assistant","content":"Understood"}},{{"role":"user","content":"c"}}]}}
{{"type":"rewrite","keep":1,"rewind":true}}
"#
        );
        let s = lines(&text);
        assert_eq!(s.messages.len(), 1);
        assert!(s.compactions.is_empty());
    }

    #[test]
    fn a_bad_line_a_bad_message_and_odd_fields_never_drop_the_chat() {
        let s = lines(
            "\u{feff}{\"type\":\"session\",\"cwd\":7,\"model\":null,\"created\":\"not a time\"}\n\
             this is not json\n\
             \n\
             [1,2]\n\
             {\"type\":\"message\",\"message\":\"text\"}\n\
             {\"type\":\"message\",\"message\":{\"role\":\"wizard\",\"content\":\"x\"}}\n\
             {\"type\":\"message\",\"at\":12,\"n\":\"x\",\"message\":{\"role\":\"USER\",\"content\":null}}\n\
             {\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"content\":[\"a\",{\"text\":\"b\"},3],\"tool_calls\":[5,{\"id\":4,\"function\":{\"arguments\":null}}]}}\n\
             {\"type\":\"unknown\",\"x\":1}\n\
             {\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"cut sho",
        );
        assert_eq!(s.cwd.as_deref(), Some("7"));
        assert_eq!(s.messages.len(), 2);
        assert_eq!(s.messages[0].message.role, Role::User);
        assert_eq!(s.messages[1].message.content, "a\nb");
        assert_eq!(s.messages[1].message.tool_calls.len(), 1);
        assert_eq!(s.messages[1].message.tool_calls[0].id, "4");
        assert_eq!(s.messages[1].message.tool_calls[0].name, "tool");
        assert_eq!((s.skipped, s.bad_lines), (2, 3));
        assert_eq!(s.created, 1_000, "no time anywhere: the file's own");
    }

    #[test]
    fn an_empty_file_and_one_with_only_a_header_have_no_messages() {
        assert!(lines("").messages.is_empty());
        assert!(lines("{\"type\":\"session\",\"id\":\"x\",\"cwd\":\"/w\"}\n").messages.is_empty());
    }

    #[test]
    fn a_turns_usage_is_the_sum_of_its_requests_on_the_last_model() {
        let a = Usage { prompt: 10, cached: 2, completion: 3, ms: Some(100) };
        let b = Usage { prompt: 20, cached: 4, completion: 5, ms: None };
        let v = turn_usage(&[(&a, Some("m")), (&b, Some("n"))]);
        assert_eq!(v, json!({"prompt": 30, "cached": 6, "completion": 8, "ms": 100, "model": "n"}));
    }
}
