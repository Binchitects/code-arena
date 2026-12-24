//! A session as a person reads it: Markdown, or one HTML file with no script and no address of another place in it.
//! The person's messages and the answers are whole; a tool call is a line, its result folded under it and cut; where
//! the earlier part was summarized for the model is marked. No folder path of the session is written.

use anyhow::Context as _;
use ca_llm::{Role, ToolCall};
use ca_session::Store;
use ca_tools::untrusted;
use serde_json::Value;

/// The most characters of a tool's result that are shown.
const RESULT_CHARS: usize = 2_000;
/// The most characters of what a call is about, on its line.
const SUBJECT_CHARS: usize = 120;

/// What is said at the top of every export.
const SECRETS: &str =
    "A session may hold secrets (keys, passwords, private paths, what commands printed): look before sharing it.";

/// The two ways it is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Markdown,
    Html,
}

impl Format {
    /// By the file name's ending: HTML for `.html` and `.htm` in any case, else Markdown.
    pub fn of(file: &std::path::Path) -> Format {
        match file.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).as_deref() {
            Some("html" | "htm") => Format::Html,
            _ => Format::Markdown,
        }
    }
}

/// A piece of the session, in order.
#[derive(Debug, PartialEq)]
enum Piece {
    /// The person's words, and how many pictures went with them.
    Asked(String, usize),
    /// A note of Code Arena's own that began a turn (a job's end, a goal's next turn).
    Note(String),
    Answer(String),
    /// A call: the tool, what it is about, its result (none: it has none).
    Call(String, String, Option<String>),
    /// The earlier part is summarized for the model here.
    Summary(String),
}

/// What a call is about, on one line: the argument that says it, else its arguments as they were sent.
fn subject(call: &ToolCall) -> String {
    let line = whole_subject(call).split_whitespace().collect::<Vec<_>>().join(" ");
    cut(&line, SUBJECT_CHARS, "…")
}

/// The same as it was sent, whole.
pub(super) fn whole_subject(call: &ToolCall) -> String {
    let args: Value = serde_json::from_str(&call.arguments).unwrap_or_default();
    let asks = if call.name == ca_agent::ask_person::NAME { ca_agent::ask_person::about(&args) } else { String::new() };
    if !asks.is_empty() {
        return asks;
    }
    let said = ["command", "path", "file_path", "pattern", "query", "url", "description", "name"]
        .iter()
        .find_map(|k| args.get(k).and_then(Value::as_str).filter(|s| !s.trim().is_empty()));
    said.unwrap_or(if call.arguments.trim() == "{}" { "" } else { &call.arguments }).to_string()
}

/// `text` with at most `most` characters, `mark` after them when some were left out.
pub(super) fn cut(text: &str, most: usize, mark: &str) -> String {
    match text.char_indices().nth(most) {
        Some((at, _)) => format!("{}{mark}", &text[..at]),
        None => text.to_string(),
    }
}

fn pieces(store: &Store, session: &str, turns: i64) -> anyhow::Result<Vec<Piece>> {
    let page = store.page(session, turns + 1, None)?;
    let details = store.details(session, 0)?;
    let mut summaries = store.compactions(session)?.into_iter().peekable();
    let mut out = Vec::new();
    for (at, m) in page.messages.iter().enumerate() {
        while let Some((_, text)) = summaries.next_if(|(through, _)| m.seq > *through) {
            out.push(Piece::Summary(text));
        }
        let text = m.message.content.trim_end();
        match m.message.role {
            Role::User if crate::session::is_note(text) => out.push(Piece::Note(untrusted::bare(text).into_owned())),
            Role::User => {
                // The words as they were typed, where a command or a skill stood for more.
                let typed = details.get(&m.seq).and_then(|d| d["typed"].as_str()).filter(|t| !t.trim().is_empty());
                out.push(Piece::Asked(typed.unwrap_or(text).to_string(), m.message.images.len()));
            }
            Role::Assistant => {
                if !text.trim().is_empty() {
                    out.push(Piece::Answer(text.to_string()));
                }
                for c in &m.message.tool_calls {
                    // Its result is among those right after the answer: a model may number its calls anew each time,
                    // so the same id elsewhere is another call's.
                    let result = page.messages[at + 1..]
                        .iter()
                        .take_while(|r| r.message.role == Role::Tool)
                        .find(|r| r.message.tool_call_id.as_deref() == Some(c.id.as_str()))
                        .map(|r| r.message.content.as_str())
                        .filter(|r| !r.trim().is_empty())
                        .map(|r| cut(untrusted::bare(r).trim_end(), RESULT_CHARS, "\n… (cut)"));
                    out.push(Piece::Call(c.name.clone(), subject(c), result));
                }
            }
            Role::System | Role::Tool => {}
        }
    }
    out.extend(summaries.map(|(_, text)| Piece::Summary(text)));
    Ok(out)
}

/// The session in `format`.
pub fn session(store: &Store, id: &str, format: Format) -> anyhow::Result<String> {
    let s = store.summary(id).with_context(|| format!("no session {id}"))?;
    let pieces = pieces(store, id, s.turns)?;
    let title = match s.title.split_whitespace().collect::<Vec<_>>().join(" ") {
        t if t.is_empty() => format!("Session {id}"),
        t => t,
    };
    let when = chrono::DateTime::from_timestamp_millis(s.created)
        .map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default();
    let about = format!("Session {id}, {when}, model {}. Exported from Code Arena.", s.model);
    Ok(match format {
        Format::Markdown => markdown(&title, &about, &pieces),
        Format::Html => html(&title, &about, &pieces),
    })
}

/// The longest run of backticks in `text`.
fn backticks(text: &str) -> usize {
    text.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}

/// `text` in a fence longer than any run of backticks in it.
fn fenced(text: &str) -> String {
    let fence = "`".repeat(backticks(text).max(2) + 1);
    format!("{fence}text\n{text}\n{fence}")
}

/// `text` as code within a line: its own backticks do not end it.
fn code(text: &str) -> String {
    match backticks(text) {
        0 => format!("`{text}`"),
        n => {
            let marks = "`".repeat(n + 1);
            format!("{marks} {text} {marks}")
        }
    }
}

/// The fence `open` after `line`: one it opens, none where it closes it.
fn fence_after(open: Option<String>, line: &str) -> Option<String> {
    let marks: String = line.trim_start().chars().take_while(|c| *c == '`').collect();
    match open {
        // Backticks after the opening ones make it code within the line.
        None => (marks.len() >= 3 && !line.trim_start()[marks.len()..].contains('`')).then_some(marks),
        Some(open) if marks.len() >= open.len() && line.trim() == marks => None,
        open => open,
    }
}

/// The words as they were written, a fence left open closed (an answer that was stopped): what follows in the file
/// is not its code.
fn closed(text: &str) -> String {
    match text.lines().fold(None, fence_after) {
        Some(fence) => format!("{text}\n{fence}"),
        None => text.to_string(),
    }
}

fn pictures(n: usize) -> Option<String> {
    (n > 0).then(|| format!("({n} picture{} not included)", if n == 1 { "" } else { "s" }))
}

fn markdown(title: &str, about: &str, pieces: &[Piece]) -> String {
    let folded = |head: &str, body: String| format!("<details><summary>{head}</summary>\n\n{body}\n\n</details>\n\n");
    let mut out = format!("# {}\n\n{about}\n\n> {SECRETS}\n\n", escaped(title));
    let mut answering = false;
    for p in pieces {
        match p {
            Piece::Asked(text, images) => {
                out.push_str(&format!("## You\n\n{}\n\n", closed(text)));
                if let Some(said) = pictures(*images) {
                    out.push_str(&format!("{said}\n\n"));
                }
            }
            Piece::Note(text) => out.push_str(&folded("A note of Code Arena's", fenced(text))),
            Piece::Summary(text) => out.push_str(&format!(
                "---\n\nThe model reads the part above as a summary from here on.\n\n{}",
                folded("The summary", fenced(text))
            )),
            Piece::Answer(_) | Piece::Call(..) => {
                if !answering {
                    out.push_str("## Code Arena\n\n");
                }
                match p {
                    Piece::Call(name, subject, result) => {
                        let about = if subject.is_empty() { String::new() } else { format!(" {}", code(subject)) };
                        out.push_str(&format!("- **{name}**{about}\n\n"));
                        if let Some(r) = result {
                            out.push_str(&folded("Its result", fenced(r)));
                        }
                    }
                    Piece::Answer(text) => out.push_str(&format!("{}\n\n", closed(text))),
                    _ => {}
                }
            }
        }
        answering = matches!(p, Piece::Answer(_) | Piece::Call(..));
    }
    out
}

/// Text as HTML shows it, in a page or in an attribute.
pub(super) fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// An answer: its fenced code as code, all the rest as it was written. Nothing in it is read as HTML.
fn answer_html(text: &str) -> String {
    let (mut out, mut part, mut fence) = (String::new(), Vec::new(), None::<String>);
    let flush = |part: &mut Vec<&str>, code: bool, out: &mut String| {
        let body = part.join("\n");
        part.clear();
        let body = if code { body.as_str() } else { body.trim_matches('\n') };
        if !body.is_empty() {
            let class = if code { "code" } else { "text" };
            out.push_str(&format!("<pre class=\"{class}\">{}</pre>\n", escaped(body)));
        }
    };
    for line in text.lines() {
        let code = fence.is_some();
        fence = fence_after(fence, line);
        if fence.is_some() == code {
            part.push(line);
        } else {
            flush(&mut part, code, &mut out);
        }
    }
    flush(&mut part, fence.is_some(), &mut out);
    out
}

/// The page's look: the system's own fonts and colours, light or dark as the reader has it.
const STYLE: &str = ":root{color-scheme:light dark}\
body{font:15px/1.5 system-ui,sans-serif;max-width:52rem;margin:2rem auto;padding:0 1rem}\
h1{font-size:1.4rem}h2{font-size:1rem;margin:1.6rem 0 .4rem}\
pre{white-space:pre-wrap;overflow-wrap:anywhere;margin:.4rem 0}\
pre.text{font:inherit}pre.code,details pre{font:13px/1.45 ui-monospace,monospace;padding:.6rem;border:1px solid #8886;border-radius:4px}\
.you{border-left:3px solid #48f;padding-left:.8rem}.call{margin:.3rem 0}.about,.warn,summary{opacity:.8}\
.warn{border:1px solid #c80;border-radius:4px;padding:.4rem .7rem}code{font-family:ui-monospace,monospace}";

fn html(title: &str, about: &str, pieces: &[Piece]) -> String {
    let folded =
        |head: &str, body: &str| format!("<details><summary>{head}</summary><pre>{}</pre></details>\n", escaped(body));
    let title = escaped(title);
    let mut out = format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'\">\n\
         <meta name=\"viewport\" content=\"width=device-width\">\n<title>{title}</title>\n<style>{STYLE}</style>\n</head>\n\
         <body>\n<h1>{title}</h1>\n<p class=\"about\">{}</p>\n<p class=\"warn\">{}</p>\n",
        escaped(about),
        escaped(SECRETS)
    );
    let mut answering = false;
    for p in pieces {
        let answers = matches!(p, Piece::Answer(_) | Piece::Call(..));
        if answers && !answering {
            out.push_str("<h2>Code Arena</h2>\n");
        }
        answering = answers;
        match p {
            Piece::Asked(text, images) => {
                let images = pictures(*images).map(|t| format!("<p>{t}</p>")).unwrap_or_default();
                out.push_str(&format!(
                    "<h2>You</h2>\n<div class=\"you\"><pre class=\"text\">{}</pre>{images}</div>\n",
                    escaped(text)
                ));
            }
            Piece::Note(text) => out.push_str(&folded("A note of Code Arena's", text)),
            Piece::Summary(text) => {
                out.push_str(
                    "<hr>\n<p class=\"about\">The model reads the part above as a summary from here on.</p>\n",
                );
                out.push_str(&folded("The summary", text));
            }
            Piece::Answer(text) => out.push_str(&answer_html(text)),
            Piece::Call(name, subject, result) => {
                let line = format!("<b>{}</b> <code>{}</code>", escaped(name), escaped(subject));
                match result {
                    Some(r) => out.push_str(&folded(&line, r)),
                    None => out.push_str(&format!("<p class=\"call\">{line}</p>\n")),
                }
            }
        }
    }
    out.push_str("</body>\n</html>\n");
    out
}

#[cfg(test)]
mod tests {
    use ca_llm::Message;

    use super::*;

    const EVIL: &str = "<script>alert(1)</script><img src=\"http://a.example/x\" onerror='x'>";

    fn store() -> (Store, String) {
        let s = Store::in_memory().expect("store");
        let id = s.create("/home/someone/secret-folder", "m", "ask").expect("create");
        s.append(&id, &Message::user("the first question"), true).expect("user");
        s.append(&id, &Message::assistant("the first answer"), false).expect("answer");
        s.compact(&id, 1, "## Goal\nall of it").expect("compact");
        s.append(&id, &Message::user(format!("what of {EVIL}")), true).expect("user");
        let mut call = Message::assistant("Looking.");
        call.tool_calls = vec![ToolCall {
            id: "c1".into(),
            name: "run_shell".into(),
            arguments: "{\"command\":\"ls\\n -la\"}".into(),
        }];
        s.append(&id, &call, false).expect("call");
        s.append(&id, &Message::tool("c1", format!("{EVIL}\n```\n{}", "x".repeat(5_000))), false).expect("result");
        s.append(&id, &Message::assistant(format!("Done:\n\n```rust\nlet a = 1 < 2;\n```\nand {EVIL}")), false)
            .expect("answer");
        (s, id)
    }

    #[test]
    fn markdown_has_the_words_whole_a_line_a_call_and_the_summary_where_it_stands() {
        let (s, id) = store();
        let t = session(&s, &id, Format::Markdown).expect("markdown");
        let at = |part: &str| t.find(part).unwrap_or_else(|| panic!("{part} in {t}"));
        assert!(
            at("the first question") < at("the first answer") && at("the first answer") < at("reads the part above")
        );
        assert!(at("all of it") < at("what of <script>"), "the summary before what follows it");
        assert!(t.contains("- **run_shell** `ls -la`\n"), "{t}");
        assert!(t.contains("… (cut)") && t.len() < 5_000, "a long result is cut");
        assert!(t.contains("````text\n<script>"), "a result that holds a fence is in a longer one");
        assert!(t.contains("look before sharing"));
        assert!(!t.contains("secret-folder"), "no folder path");
        assert_eq!(t.matches("## Code Arena").count(), 2, "one heading an answer: {t}");
    }

    #[test]
    fn text_from_outside_is_written_without_the_lines_that_mark_it() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        let failed = format!("(Code Arena) A check of #7 failed.\n{}", untrusted::wrap("| error: two"));
        s.append(&id, &Message::user(failed), true).expect("note");
        let mut call = Message::assistant("");
        call.tool_calls = vec![ToolCall { id: "c1".into(), name: "web_fetch".into(), arguments: "{}".into() }];
        s.append(&id, &call, false).expect("call");
        let page = untrusted::wrap(&"x".repeat(5_000));
        s.append(&id, &Message::tool("c1", page), false).expect("result");
        for format in [Format::Markdown, Format::Html] {
            let t = session(&s, &id, format).expect("written");
            assert!(t.contains("| error: two") && t.contains("xxx") && !t.contains("outside content"), "{t}");
        }
    }

    #[test]
    fn html_runs_nothing_and_asks_no_other_place_whatever_the_session_says() {
        let (s, id) = store();
        let t = session(&s, &id, Format::Html).expect("html");
        // Every tag of the page is one of ours, with none of the attributes that load or run something.
        for tag in t.split('<').skip(1).map(|rest| rest.split('>').next().unwrap_or(rest)) {
            let loads = ["script", "img", "iframe", "link"].iter().any(|n| tag.starts_with(n));
            assert!(!loads && ![" src=", " href=", " on"].iter().any(|a| tag.contains(a)), "<{tag}>");
        }
        assert!(t.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(!t.replace("http-equiv", "").contains("url("));
        assert!(t.contains("<pre class=\"code\">let a = 1 &lt; 2;</pre>"), "{t}");
        assert!(t.contains("<summary><b>run_shell</b> <code>ls -la</code></summary>"), "{t}");
        assert!(t.contains("default-src 'none'") && t.contains("look before sharing"));
    }

    #[test]
    fn each_call_has_its_own_result_and_each_summary_is_marked_where_it_was_made() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        // A model that numbers its calls from one in each turn.
        for (n, said) in ["first-result", "second-result"].iter().enumerate() {
            s.append(&id, &Message::user(format!("ask {n}")), true).expect("user");
            let mut call = Message::assistant("");
            call.tool_calls = vec![ToolCall { id: "call_1".into(), name: "list_dir".into(), arguments: "{}".into() }];
            s.append(&id, &call, false).expect("call");
            s.append(&id, &Message::tool("call_1", *said), false).expect("result");
            s.append(&id, &Message::assistant(format!("done {n}")), false).expect("answer");
            s.compact(&id, 4 * n as i64 + 3, &format!("summary {n}")).expect("compact");
        }
        let t = session(&s, &id, Format::Markdown).expect("markdown");
        let order = ["ask 0", "first-result", "done 0", "summary 0", "ask 1", "second-result", "done 1", "summary 1"];
        let at: Vec<usize> = order.iter().map(|p| t.find(p).unwrap_or_else(|| panic!("{p} in {t}"))).collect();
        assert!(at.is_sorted(), "{t}");
    }

    #[test]
    fn a_call_that_asked_the_person_is_named_by_its_question() {
        let call = ToolCall {
            id: "c1".into(),
            name: "ask_person".into(),
            arguments:
                r#"{"questions":[{"header":"Store","question":"Which store?","options":["SQLite","Postgres"]}]}"#.into(),
        };
        assert_eq!(subject(&call), "Which store?");
    }

    #[test]
    fn what_follows_an_answer_stopped_within_its_code_is_not_code() {
        let pieces = [Piece::Answer("So:\n```rust\nlet a".into()), Piece::Asked("go on".into(), 0)];
        assert!(markdown("t", "", &pieces).contains("```rust\nlet a\n```\n\n## You\n\ngo on"));
        assert_eq!(closed("```a``` is code\n````\n```\n````"), "```a``` is code\n````\n```\n````");
        assert_eq!(code("echo ``x`"), "``` echo ``x` ```");
    }

    #[test]
    fn a_title_or_a_fence_left_open_is_escaped_too() {
        assert_eq!(answer_html("a\n```\n<b>"), "<pre class=\"text\">a</pre>\n<pre class=\"code\">&lt;b&gt;</pre>\n");
        assert!(html(EVIL, "", &[]).contains("<title>&lt;script&gt;"));
        assert_eq!(Format::of("a/B.HTML".as_ref()), Format::Html);
        assert_eq!(Format::of("notes".as_ref()), Format::Markdown);
    }
}
