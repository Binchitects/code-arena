//! Tools that read the session's store: a result kept aside (`read_result`), this session's own messages
//! (`session_search`, `session_read`), and the folder's other sessions (`search_sessions`).

use std::sync::{Arc, Mutex};

use ca_llm::ToolDef;
use ca_session::Store;
use ca_tools::{Context, Kind, Output, Tool, untrusted};
use serde_json::{Value, json};

pub fn tools(store: Arc<Mutex<Store>>, session: String, folder: String) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(ReadResult { store: store.clone(), session: session.clone() }),
        Arc::new(SessionSearch { store: store.clone(), session: session.clone(), folder: folder.clone(), all: false }),
        Arc::new(SessionRead { store: store.clone(), session: session.clone() }),
        Arc::new(SessionSearch { store, session, folder, all: true }),
    ]
}

struct ReadResult {
    store: Arc<Mutex<Store>>,
    session: String,
}

#[async_trait::async_trait]
impl Tool for ReadResult {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "read_result".into(),
            description: "Reads a tool result kept aside (r1, r2…: a result too long for the window, or cleared from it): from a line, so many lines, or the lines that hold some text.".into(),
            parameters: json!({"type": "object", "properties": {
                "id": {"type": "string", "description": "The result's name: r1, r2…"},
                "from": {"type": "integer", "description": "The first line to give (or to look from), from 1; -N: the last N."},
                "lines": {"type": "integer", "description": "How many lines (200 when not given)."},
                "find": {"type": "string", "description": "Gives only the lines that hold this text, with their numbers."},
                "regex": {"type": "boolean", "description": "find is a regex."}
            }, "required": ["id"]}),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Read
    }
    fn subject(&self, args: &Value) -> String {
        args.get("id").and_then(Value::as_str).unwrap_or_default().to_string()
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let id = args.get("id").and_then(Value::as_str).unwrap_or_default().to_string();
        let find = match args.get("find").and_then(Value::as_str) {
            None => None,
            Some(f) if args.get("regex").and_then(Value::as_bool).unwrap_or(false) => match regex::Regex::new(f) {
                Ok(r) => Some(Find::Regex(r)),
                Err(e) => return Output::error(format!("{f} is not a regular expression this reads: {e}")),
            },
            Some(f) => Some(Find::Text(f.to_string())),
        };
        let file = match self.store.lock().map(|s| s.result_file(&self.session, &id)) {
            Ok(Ok(f)) => f,
            _ => return Output::error("The session's store could not be read."),
        };
        // A result kept in a file of its own is read a page at a time, never whole.
        if let Some(path) = file {
            let most = ctx.result_chars;
            let read = move || {
                let marked = begins_marked(&path);
                marked_as(marked, from_file(&id, &path, &args, find.as_ref(), room_marked(marked, most)))
            };
            return tokio::task::spawn_blocking(read).await.unwrap_or_else(|_| Output::error("The read stopped."));
        }
        let text = match self.store.lock().map(|s| s.result(&self.session, &id)) {
            Ok(Ok(Some(t))) => t,
            Ok(Ok(None)) => return Output::error(format!("No result {id} is kept in this session.")),
            _ => return Output::error("The session's store could not be read."),
        };
        let marked = untrusted::is_marked(&text);
        let most = room_marked(marked, ctx.result_chars);
        let lines: Vec<&str> = text.lines().collect();
        let (from, n) = asked(&args, lines.len());
        if let Some(find) = &find {
            let (hits, total) = matching(lines.iter().enumerate().skip(from - 1).map(|(i, l)| (i + 1, *l)), find);
            return marked_as(marked, Output::ok(found(&id, &hits, total, find, most)));
        }
        let end = (from - 1 + n).min(lines.len());
        if from > lines.len() {
            return Output::error(format!("{id} has {} lines.", lines.len()));
        }
        let page = shown(lines[from - 1..end].to_vec(), (from, from, end), lines.len(), from_end(&args), most);
        marked_as(marked, Output::ok(page))
    }
}

/// Room the marker lines take of what a read may give.
const MARKERS_ROOM: usize = untrusted::BEGIN.len() + untrusted::END.len() + 2;

/// What is left for the lines of a read of `most` characters, when it is `marked`.
fn room_marked(marked: bool, most: usize) -> usize {
    if marked { most.saturating_sub(MARKERS_ROOM) } else { most }
}

/// A part of a kept result that holds text of strangers, marked as the whole was: a part from its middle would
/// otherwise come without the markers.
fn marked_as(marked: bool, mut o: Output) -> Output {
    if marked && !o.is_error {
        o.text = untrusted::wrap(&o.text);
    }
    o
}

/// Whether a kept result in a file is marked: the marker stands in its first lines, never far into it.
fn begins_marked(path: &std::path::Path) -> bool {
    use std::io::Read;
    let mut start = Vec::new();
    let read = std::fs::File::open(path).and_then(|f| f.take(16 * 1024).read_to_end(&mut start));
    read.is_ok() && untrusted::is_marked(&String::from_utf8_lossy(&start))
}

/// What `find` looks for: text as it is, or a regular expression.
enum Find {
    Text(String),
    Regex(regex::Regex),
}

impl Find {
    fn is_match(&self, line: &str) -> bool {
        match self {
            Find::Text(t) => line.contains(t.as_str()),
            Find::Regex(r) => r.is_match(line),
        }
    }
    fn words(&self) -> &str {
        match self {
            Find::Text(t) => t,
            Find::Regex(r) => r.as_str(),
        }
    }
}

/// Whether a read asks for the result's end (`from` below 0).
fn from_end(args: &Value) -> bool {
    args.get("from").and_then(Value::as_i64).is_some_and(|f| f < 0)
}

/// Room a read of a result's end leaves for its line on the lines before it.
const END_ROOM: usize = 160;

/// Lines of a result of `total` lines asked from line `from` to `end`, numbered, within `most` characters: `window`,
/// whose first is line `first`, from it, or when the result's end was asked for, the last of them that fit.
fn shown<S: AsRef<str>>(
    mut window: Vec<S>,
    (first, from, end): (usize, usize, usize),
    total: usize,
    at_end: bool,
    most: usize,
) -> String {
    let first =
        if at_end { first + ca_tools::drop_to_fit(&mut window, first, most.saturating_sub(END_ROOM)) } else { first };
    let end = end.min(first + window.len() - 1);
    let more = if first > from {
        Some(format!("… lines {first}-{end} of {total} shown, the last that fit: from {from} reads the ones before."))
    } else {
        (end < total).then(|| format!("… {} more lines: from {}.", total - end, end + 1))
    };
    ca_tools::window_within(&window, first, total, most, more, "from", ca_tools::numbered_line)
}

/// The first line a read gives and how many, of a result of `total` lines: `from` counts from the end when negative
/// (`-50`: the last 50, as many lines as that when none is given).
fn asked(args: &Value, total: usize) -> (usize, usize) {
    let from = args.get("from").and_then(Value::as_i64).unwrap_or(1);
    let lines = args.get("lines").and_then(Value::as_u64).map(|n| n.clamp(1, 2000) as usize);
    if from < 0 {
        let back = from.unsigned_abs().min(2000) as usize;
        return (total.saturating_sub(back) + 1, lines.unwrap_or(back));
    }
    (from.max(1) as usize, lines.unwrap_or(200))
}

/// The lines that hold `find` (with their numbers), the first [`FOUND`] and one past them kept, and how many in all.
fn matching<'a>(lines: impl Iterator<Item = (usize, &'a str)>, find: &Find) -> (Vec<(usize, String)>, usize) {
    let mut hits = Vec::new();
    let mut total = 0;
    for (n, l) in lines {
        if find.is_match(l) {
            total += 1;
            if hits.len() <= FOUND {
                hits.push((n, l.to_string()));
            }
        }
    }
    (hits, total)
}

/// Lines that hold the text looked for, shown at most.
const FOUND: usize = 200;

/// A kept result in a file: a page of it, or the lines that hold `find`, read as the file is read.
fn from_file(id: &str, path: &std::path::Path, args: &Value, find: Option<&Find>, most: usize) -> Output {
    let unread = |e: std::io::Error| Output::error(format!("{id} could not be read: {e}"));
    let idx = match ca_tools::bigfile::index(path) {
        Ok(i) => i,
        Err(e) => return unread(e),
    };
    let total = idx.lines;
    let (from, n) = asked(args, total);
    let changed = || Output::error(format!("{id} could not be read: its file is not as it was kept"));
    if let Some(find) = find {
        // From the note nearest the line looked from, each line whole (as a result kept in its row is), up to the
        // size past which a result is kept in a file.
        let mut lines = match ca_tools::bigfile::Lines::from(path, &idx, from, ca_session::SPILL_BYTES) {
            Ok(Some(l)) => l,
            Ok(None) => return changed(),
            Err(e) => return unread(e),
        };
        let (mut hits, mut count) = (Vec::new(), 0);
        loop {
            match lines.next(&mut |_| false) {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => return unread(e),
            }
            let l = lines.text();
            if lines.n >= from && find.is_match(&l) {
                count += 1;
                if hits.len() <= FOUND {
                    hits.push((lines.n, l.into_owned()));
                }
            }
        }
        return Output::ok(found(id, &hits, count, find, most));
    }
    if from > total {
        return Output::error(format!("{id} has {total} lines."));
    }
    let end = (from - 1 + n).min(total);
    let at_end = from_end(args);
    let read = if at_end {
        ca_tools::bigfile::page_end(path, &idx, (from, end), most)
    } else {
        ca_tools::bigfile::page(path, &idx, (from, end), most)
    };
    let page = match read {
        Ok(p) => p,
        Err(e) => return unread(e),
    };
    if page.lines.is_empty() {
        return changed();
    }
    Output::ok(shown(page.lines, (page.first, from, end), total, at_end, most))
}

/// The lines of a kept result that hold `find` (`hits`, numbered as a read gives them, of `total` in all), within
/// `most` characters with the line that says how many more hold it and where to look on from.
fn found(id: &str, hits: &[(usize, String)], total: usize, find: &Find, most: usize) -> String {
    if hits.is_empty() {
        return format!("No line of {id} holds {:?}.", find.words());
    }
    let more = |shown: usize| match hits.get(shown) {
        Some((next, _)) => format!("… {} more lines hold it: find with from {} looks on.", total - shown, next),
        None => String::new(),
    };
    let mut out = String::new();
    let mut used = 0;
    for (k, (n, line)) in hits.iter().take(FOUND).enumerate() {
        let l = ca_tools::numbered_line(line, *n);
        let len = l.chars().count();
        if k > 0 && used + len + more(k + 1).chars().count() > most {
            return out + &more(k);
        }
        used += len;
        out.push_str(&l);
    }
    let shown = hits.len().min(FOUND);
    if shown < total { out + &more(shown) } else { out.trim_end_matches('\n').to_string() }
}

/// `session_search` (this session's messages, whatever a compaction summarized) or `search_sessions` (the
/// folder's other sessions).
struct SessionSearch {
    store: Arc<Mutex<Store>>,
    session: String,
    folder: String,
    all: bool,
}

#[async_trait::async_trait]
impl Tool for SessionSearch {
    fn def(&self) -> ToolDef {
        if self.all {
            ToolDef {
                name: "search_sessions".into(),
                description:
                    "Finds what was said in this folder's earlier sessions: the messages that hold every word given."
                        .into(),
                parameters: json!({"type": "object", "properties": {"words": {"type": "string"}}, "required": ["words"]}),
            }
        } else {
            ToolDef {
                name: "session_search".into(),
                description: "Finds messages of this session that hold every word given, also those a compaction summarized: their numbers (#N) and a line of each. session_read reads them word for word.".into(),
                parameters: json!({"type": "object", "properties": {"words": {"type": "string"}}, "required": ["words"]}),
            }
        }
    }
    fn kind(&self) -> Kind {
        Kind::Read
    }
    fn subject(&self, args: &Value) -> String {
        args.get("words").and_then(Value::as_str).unwrap_or_default().to_string()
    }
    async fn run(&self, args: Value, _ctx: &Context) -> Output {
        let words = args.get("words").and_then(Value::as_str).unwrap_or_default();
        let Ok(store) = self.store.lock() else { return Output::error("The session's store could not be read.") };
        let scope =
            if self.all { ca_session::Scope::Others(&self.session) } else { ca_session::Scope::Own(&self.session) };
        let hits = match store.search_in(&self.folder, words, 20, scope) {
            Ok(h) => h,
            Err(e) => return Output::error(e.to_string()),
        };
        let hits: Vec<String> = hits
            .into_iter()
            .map(
                |(s, seq, text)| {
                    if self.all { format!("{s} #{}: {text}", seq + 1) } else { format!("#{}: {text}", seq + 1) }
                },
            )
            .collect();
        Output::ok(if hits.is_empty() { format!("Nothing says {words:?}.") } else { hits.join("\n") })
    }
}

struct SessionRead {
    store: Arc<Mutex<Store>>,
    session: String,
}

#[async_trait::async_trait]
impl Tool for SessionRead {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "session_read".into(),
            description:
                "Reads messages of this session word for word, by their numbers (#N from session_search; up to 20)."
                    .into(),
            parameters: json!({"type": "object", "properties": {"numbers": {"type": "array", "items": {"type": "integer"}}}, "required": ["numbers"]}),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Read
    }
    fn subject(&self, args: &Value) -> String {
        args.get("numbers").map(Value::to_string).unwrap_or_default()
    }
    async fn run(&self, args: Value, _ctx: &Context) -> Output {
        let numbers: Vec<i64> = args
            .get("numbers")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_i64)
            .take(20)
            .collect();
        let Ok(store) = self.store.lock() else { return Output::error("The session's store could not be read.") };
        let total = store.summary(&self.session).map(|s| s.turns).unwrap_or(0);
        let page = match store.page(&self.session, total.max(1), None) {
            Ok(p) => p,
            Err(e) => return Output::error(e.to_string()),
        };
        let mut out = Vec::new();
        for n in numbers {
            match page.messages.iter().find(|m| m.seq + 1 == n) {
                Some(m) => {
                    let role = serde_json::to_value(m.message.role)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_string))
                        .unwrap_or_default();
                    out.push(format!("#{n} ({role}):\n{}", m.message.content));
                }
                None => out.push(format!("#{n}: no such message")),
            }
        }
        Output::ok(out.join("\n\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_folders_other_sessions_are_found_best_first_whatever_the_current_one_holds() {
        let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
        let (old, now) = {
            let s = store.lock().expect("lock");
            let old = s.create("/f", "m", "ask").expect("old");
            s.append(
                &old,
                &ca_llm::Message::user("the parser fails on tabs; see the parser notes and the parser tests"),
                true,
            )
            .expect("a");
            s.append(&old, &ca_llm::Message::user("a long message that mentions the parser once among many other words about lunch and tea and cake and more"), true)
                .expect("b");
            let now = s.create("/f", "m", "ask").expect("now");
            for i in 0..60 {
                s.append(&now, &ca_llm::Message::user(format!("parser question {i}")), true).expect("c");
            }
            (old, now)
        };
        let dir = tempfile::tempdir().expect("temp");
        let ws = ca_workspace::Workspace::open(dir.path(), &[]).expect("ws");
        let ctx = Context::new(Arc::new(ws), None, std::time::Duration::from_secs(30));
        let all = tools(store.clone(), now.clone(), "/f".into());
        let by = |n: &str| all.iter().find(|t| t.def().name == n).expect("tool").clone();
        let o = by("search_sessions").run(json!({"words": "parser"}), &ctx).await;
        let lines: Vec<&str> = o.text.lines().collect();
        assert_eq!(lines.len(), 2, "{}", o.text);
        assert!(lines.iter().all(|l| l.starts_with(&old)), "{}", o.text);
        assert!(lines[0].contains("parser fails on tabs"), "the better match is first: {}", o.text);
        // This session's own search stays in it.
        let o = by("session_search").run(json!({"words": "parser"}), &ctx).await;
        assert_eq!(o.text.lines().count(), 20);
        assert!(o.text.lines().all(|l| l.starts_with('#')));
    }

    #[tokio::test]
    async fn a_page_of_a_kept_result_is_its_whole_lines_within_the_budget_and_where_to_read_on() {
        let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
        let id = store.lock().expect("lock").create("/f", "m", "ask").expect("session");
        let text: String = (1..=2000).map(|i| format!("{:<40}\n", format!("out {i}"))).collect();
        let r = store.lock().expect("lock").keep_result(&id, &text).expect("keep");
        let dir = tempfile::tempdir().expect("temp");
        let ws = ca_workspace::Workspace::open(dir.path(), &[]).expect("ws");
        let mut ctx = Context::new(Arc::new(ws), None, std::time::Duration::from_secs(30));
        let read = ReadResult { store, session: id };
        let o = read.run(json!({"id": r, "from": 1, "lines": 2000}), &ctx).await;
        let shown: Vec<usize> =
            o.text.lines().map_while(|l| l.trim_start().split_once('\t').and_then(|(n, _)| n.parse().ok())).collect();
        let last = *shown.last().expect("lines");
        assert_eq!(shown, (1..=last).collect::<Vec<_>>(), "no gap");
        assert!(o.text.chars().count() <= ctx.result_chars, "{}", o.text.chars().count());
        assert!(o.text.ends_with(&format!("… lines 1-{last} of 2000 shown; read on with from {}.", last + 1)));
        // Within the budget, a page is given as it was.
        let o = read.run(json!({"id": "r1", "from": 1999}), &ctx).await;
        assert_eq!(o.text, format!("  1999\t{:<40}\n  2000\t{:<40}\n", "out 1999", "out 2000"));
        ctx.result_chars = 300;
        let o = read.run(json!({"id": "r1", "from": 5, "lines": 10}), &ctx).await;
        assert_eq!(o.text, format!("     5\t{:<40}\n… lines 5-5 of 2000 shown; read on with from 6.", "out 5"));
    }

    #[tokio::test]
    async fn a_kept_results_long_line_and_its_finds_stay_within_the_budget() {
        let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
        let id = store.lock().expect("lock").create("/f", "m", "ask").expect("session");
        // One line of JSON, as a command may print it.
        let json_line = format!("{{\"items\": [{}]}}", "\"item\", ".repeat(20_000));
        let r = store.lock().expect("lock").keep_result(&id, &json_line).expect("keep");
        let dir = tempfile::tempdir().expect("temp");
        let ws = ca_workspace::Workspace::open(dir.path(), &[]).expect("ws");
        let ctx = Context::new(Arc::new(ws), None, std::time::Duration::from_secs(30));
        let read = ReadResult { store: store.clone(), session: id.clone() };
        let o = read.run(json!({"id": r}), &ctx).await;
        assert!(o.text.chars().count() < 2_100, "{}", o.text.chars().count());
        assert!(o.text.starts_with("     1\t{\"items\"") && o.text.ends_with("… (line cut at 2000 characters)\n"));
        let o = read.run(json!({"id": r, "find": "items"}), &ctx).await;
        assert!(o.text.chars().count() < 2_100 && o.text.ends_with("… (line cut at 2000 characters)"), "{}", o.text);
        // Many lines that hold it: as many as fit, then how many more and where to look on from.
        let text: String = (1..=1000).map(|i| format!("hit {i} {}\n", "h".repeat(100))).collect();
        let r = store.lock().expect("lock").keep_result(&id, &text).expect("keep");
        let o = read.run(json!({"id": r, "find": "hit"}), &ctx).await;
        assert!(o.text.chars().count() <= ctx.result_chars, "{}", o.text.chars().count());
        let shown = o.text.lines().filter(|l| l.contains("\thit ")).count();
        assert!(shown > 100, "{shown}");
        assert!(
            o.text.ends_with(&format!(
                "\n… {} more lines hold it: find with from {} looks on.",
                1000 - shown,
                shown + 1
            )),
            "{}",
            &o.text[o.text.len() - 100..]
        );
        let on = read.run(json!({"id": r, "find": "hit", "from": shown + 1}), &ctx).await;
        assert!(on.text.starts_with(&format!("{:>6}\thit {} ", shown + 1, shown + 1)), "{}", &on.text[..40]);
        // Few: all of them, as before.
        let o = read.run(json!({"id": r, "find": "hit 999 "}), &ctx).await;
        assert_eq!(o.text, format!("   999\thit 999 {}", "h".repeat(100)));
    }

    #[tokio::test]
    async fn a_kept_result_is_read_from_its_end_and_found_by_a_regex() {
        let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
        let id = store.lock().expect("lock").create("/f", "m", "ask").expect("session");
        let text: String = (1..=1000).map(|i| format!("hit {i}\n")).collect();
        let r = store.lock().expect("lock").keep_result(&id, &text).expect("keep");
        let dir = tempfile::tempdir().expect("temp");
        let ws = ca_workspace::Workspace::open(dir.path(), &[]).expect("ws");
        let ctx = Context::new(Arc::new(ws), None, std::time::Duration::from_secs(30));
        let read = ReadResult { store, session: id };
        let o = read.run(json!({"id": r, "from": -2}), &ctx).await;
        assert_eq!(o.text, "   999\thit 999\n  1000\thit 1000\n");
        let o = read.run(json!({"id": r, "find": "^hit 99\\d$", "regex": true}), &ctx).await;
        assert_eq!(o.text, (990..=999).map(|i| format!("{i:>6}\thit {i}")).collect::<Vec<_>>().join("\n"));
        let o = read.run(json!({"id": r, "find": "^hit 99\\d$"}), &ctx).await;
        assert_eq!(o.text, "No line of r1 holds \"^hit 99\\\\d$\".");
        let o = read.run(json!({"id": r, "find": "(", "regex": true}), &ctx).await;
        assert!(o.is_error, "{}", o.text);
    }

    #[tokio::test]
    async fn a_part_of_a_kept_result_that_held_text_from_outside_is_marked_as_the_whole_was() {
        let home = tempfile::tempdir().expect("temp");
        let store = Arc::new(Mutex::new(Store::open(&home.path().join("sessions.db")).expect("store")));
        let id = store.lock().expect("lock").create("/f", "m", "ask").expect("session");
        let ws = ca_workspace::Workspace::open(home.path(), &[]).expect("ws");
        let ctx = Context::new(Arc::new(ws), None, std::time::Duration::from_secs(30));
        let read = ReadResult { store: store.clone(), session: id.clone() };
        // Kept in its row, and in a file of its own.
        for lines in [2_000, 100_000] {
            let page: String = (1..=lines).map(|i| format!("{:<90}\n", format!("out {i}"))).collect();
            let text = untrusted::wrap(&page);
            let r = store.lock().expect("lock").keep_result(&id, &text).expect("keep");
            for args in [
                json!({"id": r, "from": 1_000, "lines": 500}),
                json!({"id": r, "find": "out 1"}),
                json!({"id": r, "from": -300}),
            ] {
                let o = read.run(args.clone(), &ctx).await;
                assert!(o.text.starts_with(untrusted::BEGIN) && o.text.ends_with(untrusted::END), "{args}");
                assert_eq!(o.text.matches(untrusted::END).count(), 1, "{args}");
                // It still fits: it is not kept aside a second time.
                assert!(o.text.chars().count() <= ctx.result_chars, "{args}: {}", o.text.chars().count());
            }
        }
        let r = store.lock().expect("lock").keep_result(&id, "a\nb\n").expect("keep");
        assert!(!untrusted::is_marked(&read.run(json!({"id": r}), &ctx).await.text));
    }

    #[tokio::test]
    async fn a_result_past_the_spill_size_is_read_from_its_file_a_page_at_a_time() {
        let home = tempfile::tempdir().expect("temp");
        let store = Arc::new(Mutex::new(Store::open(&home.path().join("sessions.db")).expect("store")));
        let id = store.lock().expect("lock").create("/f", "m", "ask").expect("session");
        let text: String = (1..=100_000).map(|i| format!("{:<90}\n", format!("out {i}"))).collect();
        assert!(text.len() > ca_session::SPILL_BYTES);
        let r = store.lock().expect("lock").keep_result(&id, &text).expect("keep");
        let file = store.lock().expect("lock").result_file(&id, &r).expect("read").expect("a file");
        assert_eq!(std::fs::read_to_string(&file).expect("file"), text);
        let ws = ca_workspace::Workspace::open(home.path(), &[]).expect("ws");
        let ctx = Context::new(Arc::new(ws), None, std::time::Duration::from_secs(30));
        let read = ReadResult { store: store.clone(), session: id.clone() };
        let o = read.run(json!({"id": r, "from": 2, "lines": 2}), &ctx).await;
        assert_eq!(o.text, format!("     2\t{:<90}\n     3\t{:<90}\n… 99997 more lines: from 4.", "out 2", "out 3"));
        let o = read.run(json!({"id": r, "from": -1}), &ctx).await;
        assert_eq!(o.text, format!("100000\t{:<90}\n", "out 100000"));
        let o = read.run(json!({"id": r, "find": "out 5000 "}), &ctx).await;
        assert_eq!(o.text, format!("  5000\t{:<90}", "out 5000"));
        let o = read.run(json!({"id": r, "find": "^out 9999\\d ", "regex": true, "from": 99_995}), &ctx).await;
        assert_eq!(o.text.lines().count(), 5, "{}", o.text);
        // Kept again, it keeps its name and its one file.
        assert_eq!(store.lock().expect("lock").keep_result(&id, &text).expect("keep"), r);
        assert_eq!(std::fs::read_dir(file.parent().expect("folder")).expect("list").count(), 1);
    }

    #[tokio::test]
    async fn a_kept_result_s_end_shows_its_last_lines_and_a_find_sees_all_of_a_long_line() {
        let home = tempfile::tempdir().expect("temp");
        let store = Arc::new(Mutex::new(Store::open(&home.path().join("sessions.db")).expect("store")));
        let id = store.lock().expect("lock").create("/f", "m", "ask").expect("session");
        let small: String = (1..=3000).map(|i| format!("{i:>5} {}\n", "y".repeat(194))).collect();
        let mut big: String = (1..=50_000).map(|i| format!("{i:>5} {}\n", "y".repeat(194))).collect();
        big.push_str(&format!("{} needle\n", "z".repeat(40_000)));
        assert!(big.len() > ca_session::SPILL_BYTES);
        let ws = ca_workspace::Workspace::open(home.path(), &[]).expect("ws");
        let ctx = Context::new(Arc::new(ws), None, std::time::Duration::from_secs(30));
        let read = ReadResult { store: store.clone(), session: id.clone() };
        for (text, total) in [(small, 3000), (big, 50_001)] {
            let r = store.lock().expect("lock").keep_result(&id, &text).expect("keep");
            let o = read.run(json!({"id": r, "from": -500}), &ctx).await;
            let last = o.text.lines().filter_map(|l| l.trim_start().split_once('\t')).next_back().expect("lines").0;
            assert_eq!(last, total.to_string(), "the end is shown: {}", &o.text[o.text.len() - 300..]);
            assert!(o.text.chars().count() <= ctx.result_chars);
        }
        assert!(store.lock().expect("lock").result_file(&id, "r2").expect("read").is_some(), "kept in a file");
        let o = read.run(json!({"id": "r2", "find": "needle"}), &ctx).await;
        assert!(
            o.text.starts_with(" 50001\t") && !o.text.starts_with("No line"),
            "{}",
            &o.text[..100.min(o.text.len())]
        );
    }
}
