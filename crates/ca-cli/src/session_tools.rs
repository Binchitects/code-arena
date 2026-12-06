//! Tools that read the session's store: a result kept aside (`read_result`), this session's own messages
//! (`session_search`, `session_read`), and the folder's other sessions (`search_sessions`).

use std::sync::{Arc, Mutex};

use ca_llm::ToolDef;
use ca_session::Store;
use ca_tools::{Context, Kind, Output, Tool};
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
                "from": {"type": "integer", "description": "The first line to give (or to look from), from 1."},
                "lines": {"type": "integer", "description": "How many lines (200 when not given)."},
                "find": {"type": "string", "description": "Gives only the lines that hold this text, with their numbers."}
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
        let id = args.get("id").and_then(Value::as_str).unwrap_or_default();
        let text = match self.store.lock().map(|s| s.result(&self.session, id)) {
            Ok(Ok(Some(t))) => t,
            Ok(Ok(None)) => return Output::error(format!("No result {id} is kept in this session.")),
            _ => return Output::error("The session's store could not be read."),
        };
        let lines: Vec<&str> = text.lines().collect();
        let from = args.get("from").and_then(Value::as_u64).unwrap_or(1).max(1) as usize;
        if let Some(find) = args.get("find").and_then(Value::as_str) {
            return Output::ok(found(id, &lines, find, from, ctx.result_chars));
        }
        let n = args.get("lines").and_then(Value::as_u64).unwrap_or(200).clamp(1, 2000) as usize;
        let end = (from - 1 + n).min(lines.len());
        if from > lines.len() {
            return Output::error(format!("{id} has {} lines.", lines.len()));
        }
        let more = (end < lines.len()).then(|| format!("… {} more lines: from {}.", lines.len() - end, end + 1));
        Output::ok(ca_tools::lines_within(&lines, (from, end), ctx.result_chars, more, "from", ca_tools::numbered_line))
    }
}

/// The lines of a kept result from line `from` that hold `find`, numbered as a read gives them (200 at most), within
/// `most` characters with the line that says how many more hold it and where to look on from.
fn found(id: &str, lines: &[&str], find: &str, from: usize, most: usize) -> String {
    let hits: Vec<usize> = (from - 1..lines.len()).filter(|&i| lines[i].contains(find)).collect();
    if hits.is_empty() {
        return format!("No line of {id} holds {find:?}.");
    }
    let more = |shown: usize| match hits.get(shown) {
        Some(&next) => format!("… {} more lines hold it: find with from {} looks on.", hits.len() - shown, next + 1),
        None => String::new(),
    };
    let mut out = String::new();
    let mut used = 0;
    for (k, &i) in hits.iter().take(200).enumerate() {
        let l = ca_tools::numbered_line(lines[i], i + 1);
        let n = l.chars().count();
        if k > 0 && used + n + more(k + 1).chars().count() > most {
            return out + &more(k);
        }
        used += n;
        out.push_str(&l);
    }
    let shown = hits.len().min(200);
    if shown < hits.len() { out + &more(shown) } else { out.trim_end_matches('\n').to_string() }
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
}
