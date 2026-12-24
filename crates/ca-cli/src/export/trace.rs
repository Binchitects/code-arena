//! `code-arena trace`: how a session's time went, as one HTML page. Each turn is a line of time with a bar for every
//! answer of the model's and every tool call, so that what was slow, failed or waited for the person is seen at once.
//! The page has no script and asks no other place for anything. Secrets are hidden as they are for the model, and all
//! text of the session's (a tool's name, a model's, a title too) is escaped: none of it is read as HTML.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use ca_llm::Role;
use ca_session::{Store, Stored};
use ca_tools::untrusted;
use serde_json::Value;

use super::readable::{cut, escaped, whole_subject};

/// The most characters shown of the message a turn began with, of a row's words, and of a result.
const ASKED_CHARS: usize = 400;
const ROW_CHARS: usize = 120;
const RESULT_CHARS: usize = 600;
/// How many of the slowest calls are listed.
const SLOWEST: usize = 10;

/// Text of the session's as the page shows it. The secrets first, while each is whole; then its length; and last the
/// marks of HTML, so that none is cut in two.
fn said(text: &str, most: usize) -> String {
    escaped(&cut(&ca_tools::secrets::hide(untrusted::bare(text).trim()), most, "…"))
}

/// The same on one line.
fn line(text: &str, most: usize) -> String {
    let hidden = ca_tools::secrets::hide(untrusted::bare(text).trim()).into_owned();
    escaped(&cut(&hidden.split_whitespace().collect::<Vec<_>>().join(" "), most, "…"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Well,
    Failed,
    Denied,
    /// It has no result: the session ended during it.
    Open,
}

/// One bar: from when to when, in milliseconds since the epoch.
#[derive(Debug)]
struct Row<'a> {
    /// The tool; none: the model's answer.
    tool: Option<&'a str>,
    /// What it is about, already as the page shows it.
    about: String,
    from: i64,
    to: i64,
    /// How long its question waited for the person before `from`.
    asked: i64,
    /// Its time was not kept: it is told from when the messages were written.
    guessed: bool,
    end: End,
    /// Who let it run or refused it, already as the page shows it; none: not kept (a session of an older version).
    decided: Option<String>,
    result: Option<&'a str>,
}

#[derive(Debug)]
struct Turn<'a> {
    number: i64,
    asked: String,
    from: i64,
    to: i64,
    rows: Vec<Row<'a>>,
    usage: Option<&'a Value>,
    /// How the turn ended, when it did not end well.
    ended: Option<String>,
    /// The part before this turn was summarized for the model within it or before it.
    summarized: bool,
}

fn turn_of<'a>(
    messages: &[&'a Stored],
    times: &HashMap<i64, i64>,
    details: &HashMap<i64, Value>,
    usages: &'a HashMap<i64, Value>,
) -> Option<Turn<'a>> {
    let first = messages.first()?;
    let written = |m: &Stored| times.get(&m.seq).copied().unwrap_or_default();
    let of = |m: &Stored| details.get(&m.seq).unwrap_or(&Value::Null);
    let from = written(first);
    // Until when the turn is told: the next answer was asked for then.
    let mut at = from;
    let mut rows = Vec::new();
    for (n, m) in messages.iter().enumerate() {
        if m.message.role != Role::Assistant {
            // A clock that was set back leaves no bar that ends before it begins.
            at = at.max(written(m));
            continue;
        }
        let done = written(m).max(at);
        let words = match m.message.content.trim() {
            "" => String::new(),
            words => line(words, ROW_CHARS),
        };
        let model = Row {
            tool: None,
            about: words,
            from: at,
            to: done,
            asked: 0,
            guessed: false,
            end: End::Well,
            decided: None,
            result: None,
        };
        rows.push(model);
        at = done;
        // A model may number its calls anew in each answer: a call's result is among those right after it.
        let results = || messages[n + 1..].iter().take_while(|r| r.message.role == Role::Tool);
        let mut before = done;
        for c in &m.message.tool_calls {
            let result = results().find(|r| r.message.tool_call_id.as_deref() == Some(c.id.as_str()));
            let kept = result.map_or(&Value::Null, |r| of(r));
            let number = |k: &str| kept[k].as_u64().and_then(|n| i64::try_from(n).ok());
            let (from, to, guessed) = match (number("began"), number("ms"), result) {
                (Some(began), Some(ms), _) => (began, began.saturating_add(ms), false),
                (_, _, Some(r)) => (before, written(r).max(before), true),
                (_, _, None) => (before, before, true),
            };
            before = before.max(to);
            let end = match (kept["status"].as_str(), result) {
                (_, None) => End::Open,
                (Some("denied"), _) => End::Denied,
                (Some(_), _) => End::Failed,
                (None, _) => End::Well,
            };
            rows.push(Row {
                tool: Some(&c.name),
                about: line(&whole_subject(c), ROW_CHARS),
                from,
                to,
                asked: number("asked_ms").unwrap_or(0),
                guessed,
                end,
                decided: kept["by_words"].as_str().map(|w| line(w, ASKED_CHARS)),
                result: result.map(|r| r.message.content.as_str()).filter(|r| !r.trim().is_empty()),
            });
        }
        at = at.max(before);
    }
    let usage = messages.iter().find_map(|m| usages.get(&m.seq));
    let whole = usage.and_then(|u| u["ms"].as_i64()).unwrap_or(0);
    let last = rows.iter().map(|r| r.to).max().unwrap_or(at).max(at);
    let asked = of(first)["typed"].as_str().filter(|t| !t.trim().is_empty()).unwrap_or(&first.message.content);
    let ended = of(first)["ended"].as_str().filter(|e| *e != "ok").map(|e| {
        let why = of(first)["error"].as_str().map(|w| format!(": {}", line(w, ASKED_CHARS))).unwrap_or_default();
        match e {
            "running" => "It runs, or was cut off.".to_string(),
            e => format!("{}{why}", line(e, ROW_CHARS)),
        }
    });
    Some(Turn {
        number: first.turn,
        asked: said(asked, ASKED_CHARS),
        from,
        to: last.max(from.saturating_add(whole)),
        rows,
        usage,
        ended,
        summarized: false,
    })
}

/// A length of time in words.
fn took(ms: i64) -> String {
    match ms.max(0) {
        ms @ 0..1_000 => format!("{ms} ms"),
        ms @ 1_000..60_000 => format!("{:.1} s", ms as f64 / 1_000.0),
        ms @ 60_000..3_600_000 => format!("{} min {} s", ms / 60_000, ms / 1_000 % 60),
        ms => format!("{} h {} min", ms / 3_600_000, ms / 60_000 % 60),
    }
}

fn took_of(r: &Row<'_>) -> String {
    let long = took(r.to - r.from);
    if r.guessed { format!("about {long}") } else { long }
}

/// A bar's place in its turn, in percent. Only numbers of the program's own go into a style.
fn place(turn: &Turn<'_>, from: i64, to: i64) -> String {
    let whole = (turn.to - turn.from).max(1) as f64;
    let share = |ms: i64| (ms as f64 * 100.0 / whole).clamp(0.0, 100.0);
    let left = share(from - turn.from).min(99.7);
    format!("left:{left:.2}%;width:{:.2}%", share(to - from).max(0.3).min(100.0 - left))
}

fn row_html(turn: &Turn<'_>, r: &Row<'_>) -> String {
    let (class, state) = match (r.tool, r.end) {
        (None, _) => ("model", ""),
        (_, End::Well) => ("tool", ""),
        (_, End::Failed) => ("bad", "failed"),
        (_, End::Denied) => ("bad", "not allowed"),
        (_, End::Open) => ("bad", "no result"),
    };
    let asked = if r.asked > 0 {
        format!("<i class=\"asked\" style=\"{}\"></i>", place(turn, r.from - r.asked, r.from))
    } else {
        String::new()
    };
    let mut notes = vec![took_of(r)];
    if r.asked > 0 {
        notes.push(format!("after {} waiting for you", took(r.asked)));
    }
    if !state.is_empty() {
        notes.push(format!("<strong>{state}</strong>"));
    }
    let name = r.tool.map_or_else(|| "The model".to_string(), |t| line(t, ROW_CHARS));
    let head = format!(
        "<span class=\"name\"><b>{name}</b> {}</span><span class=\"time\"><i class=\"{class}\" style=\"{}\"></i>{asked}\
         </span><span class=\"took\">{}</span>",
        r.about,
        place(turn, r.from, r.to),
        notes.join(", ")
    );
    let decided = r.decided.as_ref().map(|w| format!("<p class=\"about\">Decided by: {w}</p>"));
    let result = r.result.map(|t| format!("<pre>{}</pre>", said(t, RESULT_CHARS)));
    if decided.is_none() && result.is_none() {
        return format!("<div class=\"row\">{head}</div>\n");
    }
    let opened = decided.unwrap_or_default() + &result.unwrap_or_default();
    format!("<details><summary class=\"row\">{head}</summary>{opened}</details>\n")
}

fn tokens(usage: Option<&Value>) -> String {
    let Some(u) = usage else { return String::new() };
    let n = |k: &str| u[k].as_u64();
    let mut out = String::new();
    if let (Some(read), Some(wrote)) = (n("prompt"), n("completion")) {
        out = format!(", {read} tokens read");
        if let Some(cached) = n("cached").filter(|c| *c > 0) {
            out.push_str(&format!(" ({cached} from the cache)"));
        }
        out.push_str(&format!(", {wrote} written"));
    }
    if let Some(model) = u["model"].as_str().filter(|m| !m.is_empty()) {
        out.push_str(&format!(", {}", line(model, ROW_CHARS)));
    }
    out
}

fn clock(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default()
}

fn turn_html(t: &Turn<'_>) -> String {
    let mut out = String::new();
    if t.summarized {
        out.push_str("<p class=\"about\">The model reads what is above as a summary from here on.</p>\n");
    }
    out.push_str(&format!(
        "<section>\n<h2>Turn {}</h2>\n<p class=\"about\">{}, {}{}</p>\n<pre class=\"you\">{}</pre>\n",
        t.number,
        clock(t.from),
        took(t.to - t.from),
        tokens(t.usage),
        t.asked
    ));
    if let Some(e) = &t.ended {
        out.push_str(&format!("<p><strong>Its end:</strong> {e}</p>\n"));
    }
    for r in &t.rows {
        out.push_str(&row_html(t, r));
    }
    out + "</section>\n"
}

/// What each tool took, the longest first, and the slowest calls.
fn sums(turns: &[Turn<'_>]) -> String {
    let mut tools: BTreeMap<&str, (usize, i64, i64, usize)> = BTreeMap::new();
    let mut calls = Vec::new();
    for t in turns {
        for r in &t.rows {
            let Some(name) = r.tool else { continue };
            let long = r.to - r.from;
            let sum = tools.entry(name).or_default();
            sum.0 += 1;
            sum.1 += long;
            sum.2 = sum.2.max(long);
            sum.3 += usize::from(r.end != End::Well);
            calls.push((long, t.number, r));
        }
    }
    if calls.is_empty() {
        return "<p>No tool was called.</p>\n".to_string();
    }
    let mut tools: Vec<_> = tools.into_iter().collect();
    tools.sort_by_key(|(_, s)| std::cmp::Reverse(s.1));
    let mut out = String::from(
        "<h2>By tool</h2>\n<table><tr><th>Tool</th><th>Calls</th><th>Time, added up</th><th>Longest</th>\
         <th>Not ended well</th></tr>\n",
    );
    for (name, (n, all, most, bad)) in tools {
        let name = line(name, ROW_CHARS);
        out.push_str(&format!(
            "<tr><td>{name}</td><td>{n}</td><td>{}</td><td>{}</td><td>{bad}</td></tr>\n",
            took(all),
            took(most)
        ));
    }
    calls.sort_by_key(|(long, ..)| std::cmp::Reverse(*long));
    out.push_str("</table>\n<h2>The slowest calls</h2>\n<table><tr><th>Time</th><th>Turn</th><th>Call</th></tr>\n");
    for (_, turn, r) in calls.into_iter().take(SLOWEST) {
        out.push_str(&format!(
            "<tr><td>{}</td><td>{turn}</td><td><b>{}</b> {}</td></tr>\n",
            took_of(r),
            line(r.tool.unwrap_or_default(), ROW_CHARS),
            r.about
        ));
    }
    out + "</table>\n"
}

const STYLE: &str = ":root{color-scheme:light dark}\
body{font:14px/1.45 system-ui,sans-serif;max-width:76rem;margin:1.5rem auto;padding:0 1rem}\
h1{font-size:1.4rem}h2{font-size:1.05rem;margin:1.6rem 0 .3rem}.about{opacity:.8;margin:.2rem 0}\
pre{white-space:pre-wrap;overflow-wrap:anywhere;margin:.4rem 0;font:12px/1.45 ui-monospace,monospace}\
.you{border-left:3px solid #48f;padding-left:.7rem;font:inherit}\
.row{display:grid;grid-template-columns:minmax(0,5fr) minmax(0,6fr) minmax(0,3fr);gap:.6rem;align-items:center;padding:.15rem 0}\
summary.row{cursor:pointer}.name{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}\
.time{position:relative;height:.9rem;background:#8882;border-radius:2px;overflow:hidden}\
.time i{position:absolute;top:0;bottom:0;border-radius:2px}.model{background:#58c}.tool{background:#3a7}.bad{background:#c43}\
.asked{background:repeating-linear-gradient(45deg,#c90 0 4px,#c906 4px 8px)}.took{font-size:12px}\
.key i{display:inline-block;width:1.4rem;height:.7rem;margin:0 .3rem 0 .9rem;border-radius:2px}\
table{border-collapse:collapse}td,th{text-align:left;padding:.15rem .9rem .15rem 0;vertical-align:top;overflow-wrap:anywhere}\
@media(max-width:44rem){.row{grid-template-columns:1fr}}";

/// The page of session `id`.
pub fn page(store: &Store, id: &str) -> anyhow::Result<String> {
    let s = store.summary(id).with_context(|| format!("no session {id}"))?;
    let messages = store.page(id, s.turns + 1, None)?.messages;
    let (times, details, mut usages) = (store.times(id, 0)?, store.details(id, 0)?, store.usages(id, 0)?);
    // A turn the model said nothing in keeps what it used beside its request.
    for (seq, d) in &details {
        if d["usage"].is_object() {
            usages.entry(*seq).or_insert_with(|| d["usage"].clone());
        }
    }
    let mut by_turn: BTreeMap<i64, Vec<&Stored>> = BTreeMap::new();
    for m in &messages {
        by_turn.entry(m.turn).or_default().push(m);
    }
    let through: Vec<i64> = store.compactions(id)?.into_iter().map(|(t, _)| t).collect();
    let mut last = -1;
    let mut turns = Vec::new();
    for of in by_turn.values() {
        let Some(mut t) = turn_of(of, &times, &details, &usages) else { continue };
        let first = of.first().map_or(0, |m| m.seq);
        t.summarized = through.iter().any(|t| *t < first && *t > last);
        last = first - 1;
        turns.push(t);
    }
    let title = match line(&s.title, ROW_CHARS) {
        t if t.is_empty() => format!("Session {}", line(id, ROW_CHARS)),
        t => t,
    };
    let working: i64 = turns.iter().map(|t| t.to - t.from).sum();
    let guessed = turns.iter().flat_map(|t| &t.rows).any(|r| r.guessed);
    let mut out = format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'\">\n\
         <meta name=\"viewport\" content=\"width=device-width\">\n<title>{title}</title>\n<style>{STYLE}</style>\n</head>\n\
         <body>\n<h1>{title}</h1>\n<p class=\"about\">Session {}, {}, model {}. {} turn{}, {} of work.</p>\n\
         <p class=\"about\">Secrets of known kinds are hidden, not every one: look before sharing it.</p>\n\
         <p class=\"about key\">Each line is a turn's time from its start to its end.<i class=\"model\"></i>the model\
         <i class=\"tool\"></i>a tool<i class=\"bad\"></i>a call that did not end well<i class=\"asked\"></i>waiting for \
         you. The model's bar is all the time between two steps. Calls may run at once. A sub-agent's work is within the \
         bar of the call that began it.</p>\n",
        line(id, ROW_CHARS),
        clock(s.created),
        line(&s.model, ROW_CHARS),
        turns.len(),
        if turns.len() == 1 { "" } else { "s" },
        took(working)
    );
    if guessed {
        out.push_str(
            "<p class=\"about\">\"About\": the call's own time was not kept (a session of an older version, or a turn \
             that was cut off), and is told from when the messages were written. Whether such a call failed may not be \
             known.</p>\n",
        );
    }
    out.push_str(&sums(&turns));
    for t in &turns {
        out.push_str(&turn_html(t));
    }
    Ok(out + "</body>\n</html>\n")
}

pub fn command(
    app: &crate::app::App,
    cwd: Option<&Path>,
    session: Option<String>,
    out: Option<PathBuf>,
    force: bool,
) -> anyhow::Result<i32> {
    let store = crate::session::open_store(app)?;
    let id = match session {
        Some(id) => id,
        None => super::latest(&store, cwd)?
            .context("this folder has no session: give its ID (code-arena sessions lists them)")?,
    };
    let text = page(&store, &id)?;
    let short: String = id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    let file = out.unwrap_or_else(|| cwd.unwrap_or(Path::new("")).join(format!("trace-{short}.html")));
    super::write_new(&file, &text, force).map_err(|e| anyhow::anyhow!("{e:#} (--force writes over a file)"))?;
    app.ui.say(&format!(
        "Written to {}: open it in a browser. It may hold secrets: look before sharing it.",
        file.display()
    ));
    Ok(0)
}

#[cfg(test)]
mod tests {
    use ca_llm::{Message, ToolCall};
    use serde_json::json;

    use super::*;

    const EVIL: &str = "\"'><script>alert(1)</script><img src=x onerror=y>";

    fn call(id: &str, name: &str, command: &str) -> ToolCall {
        ToolCall { id: id.into(), name: name.into(), arguments: json!({"command": command}).to_string() }
    }

    fn put(s: &Store, id: &str, seq: i64, fields: Value) {
        s.merge_details(id, seq, fields.as_object().expect("fields")).expect("kept");
    }

    /// A turn of one answer with these calls, each with its result; the first call's place in the session.
    fn store(calls: Vec<ToolCall>, result: &str) -> (Store, String, i64) {
        let s = Store::in_memory().expect("store");
        let id = s.create("/home/someone/private-folder", "m", "ask").expect("create");
        s.append(&id, &Message::user("make it"), true).expect("asked");
        let mut m = Message::assistant("Looking.");
        m.tool_calls = calls.clone();
        let at = s.append(&id, &m, false).expect("calls");
        for c in &calls {
            s.append(&id, &Message::tool(&c.id, result), false).expect("result");
        }
        s.append(&id, &Message::assistant("done"), false).expect("answer");
        (s, id, at + 1)
    }

    #[test]
    fn a_call_is_drawn_with_its_time_its_wait_and_how_it_ended() {
        let (s, id, at) = store(vec![call("a", "run_shell", "cargo test"), call("b", "run_shell", "rm x")], "output");
        let began = s.times(&id, 0).expect("times")[&at];
        put(&s, &id, at, json!({"began": began + 3_000, "ms": 61_000, "asked_ms": 2_000, "status": "failed"}));
        put(&s, &id, at + 1, json!({"began": began + 64_000, "ms": 0, "status": "denied"}));
        let t = page(&s, &id).expect("page");
        assert!(t.contains("1 min 1 s, after 2.0 s waiting for you, <strong>failed</strong>"), "{t}");
        assert!(t.contains("0 ms, <strong>not allowed</strong>"), "{t}");
        assert!(t.contains("<i class=\"asked\" style=\"left:"), "{t}");
        assert!(t.contains("<td>run_shell</td><td>2</td><td>1 min 1 s</td><td>1 min 1 s</td><td>2</td>"), "{t}");
        assert!(!t.contains("about 1 min") && !t.contains("\"About\""), "{t}");
        assert!(!t.contains("private-folder"), "no folder path");
    }

    #[test]
    fn an_opened_call_says_who_decided_it_and_one_of_an_older_session_does_not() {
        let (s, id, at) = store(vec![call("a", "run_shell", "npm test"), call("b", "run_shell", "ls")], "output");
        let rule = json!({"began": 1, "ms": 5, "by": "allow-rule", "by_words": "your rule run_shell(npm <b>*)"});
        put(&s, &id, at, rule);
        let t = page(&s, &id).expect("page");
        let said = "<p class=\"about\">Decided by: your rule run_shell(npm &lt;b&gt;*)</p>";
        // In what the click opens, not in the row.
        let opened = t.split("</summary>").nth(1).expect("a call to open");
        assert!(opened.starts_with(said), "{t}");
        assert_eq!(t.matches("Decided by").count(), 1, "{t}");
        // Also of a call whose result says nothing.
        let (s, id, at) = store(vec![call("a", "run_shell", "true")], " ");
        put(&s, &id, at, json!({"began": 1, "ms": 5, "by": "mode", "by_words": "yolo mode"}));
        assert!(
            page(&s, &id).expect("page").contains("</summary><p class=\"about\">Decided by: yolo mode</p></details>")
        );
    }

    #[test]
    fn a_session_whose_calls_times_were_not_kept_is_drawn_and_said_to_be_about() {
        let (s, id, _) = store(vec![call("a", "run_shell", "ls")], "output");
        let t = page(&s, &id).expect("page");
        assert!(t.contains("<span class=\"took\">about ") && t.contains("\"About\""), "{t}");
        // A call with no result, in a turn that was cut off.
        let mut m = Message::assistant("");
        m.tool_calls = vec![call("z", "run_shell", "sleep 9")];
        s.append(&id, &m, false).expect("call");
        assert!(page(&s, &id).expect("page").contains("<strong>no result</strong>"));
        assert!(page(&s, "no-such").is_err());
    }

    #[test]
    fn nothing_of_the_session_is_read_as_html_and_the_page_loads_nothing() {
        let (s, id, at) = store(vec![call("a", EVIL, EVIL)], EVIL);
        put(&s, &id, at, json!({"began": 1, "ms": 5, "status": EVIL, "by": EVIL, "by_words": EVIL}));
        put(&s, &id, at - 2, json!({"typed": EVIL, "ended": EVIL, "error": EVIL}));
        s.set_usage(&id, at - 2, &json!({"model": EVIL, "prompt": 1, "completion": 2, "ms": 9})).expect("usage");
        s.set_model(&id, EVIL, "ask").expect("model");
        let t = page(&s, &id).expect("page");
        for tag in t.split('<').skip(1).map(|rest| rest.split('>').next().unwrap_or(rest)) {
            let name = tag.trim_start_matches('/').split([' ', '\n']).next().unwrap_or_default();
            let ours = [
                "!DOCTYPE", "html", "head", "meta", "title", "style", "body", "h1", "h2", "p", "i", "b", "section",
                "pre", "div", "span", "details", "summary", "strong", "table", "tr", "th", "td",
            ];
            assert!(ours.contains(&name), "<{tag}>");
            assert!(![" src", " href", " on"].iter().any(|a| tag.contains(a)), "<{tag}>");
        }
        assert!(!t.contains("url(") && !t.contains("@import") && t.contains("default-src 'none'"));
        assert!(t.contains("&lt;script&gt;alert(1)"));
    }

    #[test]
    fn a_secret_is_hidden_wherever_it_stands_also_where_the_text_is_cut_within_it() {
        // Not written whole here, so that no search for keys finds this file.
        let key = format!("ghp_{}", "a1B2c3D4e5".repeat(4).chars().take(36).collect::<String>());
        let long = format!("{}{key}", "x ".repeat(RESULT_CHARS / 2 - 8));
        let (s, id, at) = store(vec![call("a", "run_shell", &format!("curl -H {key}"))], &long);
        put(&s, &id, at - 2, json!({"typed": format!("use {key}"), "ended": "failed", "error": format!("bad {key}")}));
        s.append(&id, &Message::assistant(format!("it is {key}")), false).expect("answer");
        let t = page(&s, &id).expect("page");
        assert!(!t.contains("ghp_"), "{t}");
        assert!(t.contains("curl -H"), "{t}");
    }

    #[test]
    fn a_long_session_makes_a_page_of_bounded_size() {
        const CALLS: usize = 2_000;
        let calls = (0..CALLS).map(|n| call(&format!("c{n}"), "run_shell", "cargo test")).collect();
        let (s, id, _) = store(calls, &"a line of output\n".repeat(400));
        let t = page(&s, &id).expect("page");
        assert_eq!(t.matches("<details>").count(), CALLS);
        assert!(t.len() < CALLS * (RESULT_CHARS + 600), "{}", t.len());
    }

    #[test]
    fn a_length_of_time_is_said_in_the_unit_that_fits() {
        assert_eq!((took(-5), took(999), took(1_500)), ("0 ms".into(), "999 ms".into(), "1.5 s".into()));
        assert_eq!((took(125_000), took(3_720_000)), ("2 min 5 s".into(), "1 h 2 min".into()));
    }
}
