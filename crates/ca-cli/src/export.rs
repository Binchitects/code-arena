//! `code-arena export`: one session as Markdown or HTML to read (`readable`), or, with `--trajectory`, as JSON lines
//! for a benchmark's records or `eval/viewer.html`.
//! The first line is the session; every line after is one message (a step): the person's words, the model's
//! answer and its calls, or a tool's result. A result the model was shown cut (its start and end, with a handle that
//! reads it whole) carries the whole output beside it, untruncated: in a file of `--spill DIR` named in its line, or,
//! with no DIR, in the line itself while it is small. Nothing is sent anywhere; no folder path is written.

pub mod readable;
pub mod trace;

use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
use ca_llm::Role;
use ca_session::Store;
use serde_json::{Value, json};

/// The schema of the lines: a reader checks it.
pub const SCHEMA: u32 = 1;
/// The most a whole output may be and still go into its own line, when there is no spill folder.
const INLINE_BYTES: usize = 256 * 1024;

const USAGE: &str = "--markdown | --html [--session ID] [--out FILE] [--force], or --trajectory [--session ID] [--out FILE] [--spill DIR]";

#[derive(Debug, Default, PartialEq)]
pub struct Args {
    pub trajectory: bool,
    /// `--markdown` or `--html`.
    pub readable: Option<readable::Format>,
    /// A file that is there already may be written over.
    pub force: bool,
    pub session: Option<String>,
    pub out: Option<PathBuf>,
    pub spill: Option<PathBuf>,
}

pub fn parse_args(args: &[String]) -> anyhow::Result<Args> {
    let mut a = Args::default();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--trajectory" => a.trajectory = true,
            "--markdown" | "--html" if a.readable.is_some() => bail!("choose one of --markdown and --html"),
            "--markdown" => a.readable = Some(readable::Format::Markdown),
            "--html" => a.readable = Some(readable::Format::Html),
            "--force" => a.force = true,
            "--session" => a.session = Some(it.next().context("--session takes a session's id")?.clone()),
            "--out" => a.out = Some(it.next().context("--out takes a file")?.into()),
            "--spill" => a.spill = Some(it.next().context("--spill takes a folder")?.into()),
            other => bail!("export takes {USAGE}, not \"{other}\""),
        }
    }
    if a.trajectory == a.readable.is_some() {
        bail!("export needs one of --markdown, --html (to read) and --trajectory (JSON lines): {USAGE}");
    }
    if a.spill.is_some() && !a.trajectory {
        bail!("--spill goes with --trajectory");
    }
    Ok(a)
}

fn spill_name(session: &str, handle: &str) -> String {
    let safe = |s: &str| s.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).collect::<String>();
    format!("{}-{}.txt", safe(session), safe(handle))
}

/// A tool result's whole output beside its line, when the line holds a cut view of it.
fn whole_output(store: &Store, session: &str, content: &str, spill: Option<&Path>) -> anyhow::Result<Option<Value>> {
    let Some((handle, said_len)) = ca_agent::context::kept_handle(content) else { return Ok(None) };
    // A view says how long the result it cut was: a handle that keeps another length is only quoted, not named.
    let kept_len = store.result_len(session, handle)?;
    let full = if said_len.is_none_or(|l| kept_len == Some(l)) { store.result(session, handle)? } else { None };
    let Some(full) = full else {
        return Ok(Some(json!({"id": handle, "kept": false})));
    };
    let mut o = json!({"id": handle, "kept": true, "bytes": full.len()});
    match spill {
        Some(dir) => {
            let name = spill_name(session, handle);
            std::fs::create_dir_all(dir).with_context(|| format!("the spill folder {}", dir.display()))?;
            std::fs::write(dir.join(&name), &full).with_context(|| format!("the file {name}"))?;
            o["file"] = json!(name);
        }
        None if full.len() <= INLINE_BYTES => o["text"] = json!(full),
        None => o["omitted"] = json!("too big to put in a line: give --spill DIR"),
    }
    Ok(Some(o))
}

/// The lines of a session's trajectory, the first about the session.
pub fn trajectory(store: &Store, session: &str, spill: Option<&Path>) -> anyhow::Result<Vec<Value>> {
    let s = store.summary(session).with_context(|| format!("no session {session}"))?;
    let page = store.page(session, s.turns + 1, None)?;
    let usages = store.usages(session, 0)?;
    let mut lines = vec![json!({
        "type": "session", "schema": SCHEMA, "session": s.id, "model": s.model, "mode": s.mode,
        "created": s.created, "turns": s.turns, "messages": s.messages,
    })];
    for st in page.messages {
        let m = &st.message;
        let role = match m.role {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Tool => "tool",
        };
        let mut v = json!({"type": "step", "seq": st.seq, "turn": st.turn, "role": role, "content": m.content});
        if let Some(r) = m.reasoning.as_ref().filter(|r| !r.is_empty()) {
            v["reasoning"] = json!(r);
        }
        if !m.tool_calls.is_empty() {
            v["tool_calls"] = json!(
                m.tool_calls
                    .iter()
                    .map(|c| json!({"id": c.id, "name": c.name, "arguments": c.arguments}))
                    .collect::<Vec<_>>()
            );
        }
        if let Some(id) = &m.tool_call_id {
            v["tool_call_id"] = json!(id);
        }
        if !m.images.is_empty() {
            v["images"] = json!(m.images.len());
        }
        if let Some(u) = usages.get(&st.seq) {
            v["usage"] = u.clone();
        }
        if m.role == Role::Tool
            && let Some(full) = whole_output(store, session, &m.content, spill)?
        {
            v["output_full"] = full;
        }
        lines.push(v);
    }
    Ok(lines)
}

/// Writes a new file; one that is there already only when `force` says so.
fn write_new(file: &Path, text: &str, force: bool) -> anyhow::Result<()> {
    use std::io::Write;
    let mut open = std::fs::OpenOptions::new();
    open.write(true);
    if force {
        open.create(true).truncate(true)
    } else {
        open.create_new(true)
    };
    match open.open(file) {
        Ok(mut f) => f.write_all(text.as_bytes()).with_context(|| format!("the file {}", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            bail!("{} is there already: it is left as it is", file.display())
        }
        Err(e) => Err(e).with_context(|| format!("the file {}", file.display())),
    }
}

/// `/export [FILE]` in the chat: the session in Markdown, or in HTML by the name's ending, in the working folder
/// unless the name says another. What is said of it.
pub fn in_chat(store: &Store, session: &str, cwd: &Path, name: &str) -> anyhow::Result<String> {
    let name = name.trim().trim_matches('"');
    let short: String = session.chars().filter(char::is_ascii_alphanumeric).take(8).collect();
    let name = if name.is_empty() { format!("session-{short}.md") } else { name.to_string() };
    let file = cwd.join(&name);
    let text = readable::session(store, session, readable::Format::of(&file))?;
    write_new(&file, &text, false)
        .map_err(|e| anyhow::anyhow!("{e:#}. /export NAME.md or NAME.html names another."))?;
    Ok(format!("Exported to {}. It may hold secrets: look before sharing it.", name.replace('\\', "/")))
}

/// The last session of `cwd` (none: of the folder this runs in).
fn latest(store: &Store, cwd: Option<&Path>) -> anyhow::Result<Option<String>> {
    let dir = match cwd {
        Some(c) => c.to_path_buf(),
        None => std::env::current_dir()?,
    };
    let folder = std::fs::canonicalize(&dir).unwrap_or(dir).display().to_string();
    Ok(store.latest(&folder)?.map(|s| s.id))
}

/// `code-arena export` with [`USAGE`]'s arguments.
pub fn command(app: &crate::app::App, cwd: Option<&Path>, args: &[String]) -> anyhow::Result<i32> {
    let a = parse_args(args)?;
    let store = crate::session::open_store(app)?;
    let id = match a.session {
        Some(id) => id,
        None => latest(&store, cwd)?.context("this folder has no session to export: give --session ID")?,
    };
    if let Some(format) = a.readable {
        let text = readable::session(&store, &id, format)?;
        match &a.out {
            Some(f) => {
                write_new(f, &text, a.force).map_err(|e| anyhow::anyhow!("{e:#} (--force writes over a file)"))?;
                app.ui.say("Exported. It may hold secrets: look before sharing it.");
            }
            None => print!("{text}"),
        }
        return Ok(0);
    }
    let lines = trajectory(&store, &id, a.spill.as_deref())?;
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    match &a.out {
        Some(f) => std::fs::write(f, text).with_context(|| format!("the file {}", f.display()))?,
        None => print!("{text}"),
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ca_llm::{Message, ToolCall};

    fn big() -> String {
        (1..=400).map(|i| format!("line {i} of a long output")).collect::<Vec<_>>().join("\n")
    }

    /// A session as a run keeps it: a question, a call, a result cut to its view with the whole kept aside, an answer.
    fn session() -> (Store, String, String) {
        let s = Store::in_memory().expect("store");
        let id = s.create("/w", "qwen", "yolo").expect("create");
        let whole = big();
        let h = s.keep_result(&id, &whole).expect("kept");
        let view = ca_agent::context::aside_view(&whole, &h, 4000, false);
        s.append(&id, &Message::user("list it"), true).expect("user");
        let mut call = Message::assistant("");
        call.tool_calls =
            vec![ToolCall { id: "c1".into(), name: "run_shell".into(), arguments: "{\"command\":\"ls\"}".into() }];
        let at = s.append(&id, &call, false).expect("call");
        s.append(&id, &Message::tool("c1", view), false).expect("result");
        s.append(&id, &Message::tool("c2", "short"), false).expect("short");
        s.append(&id, &Message::assistant("done"), false).expect("answer");
        s.set_usage(&id, at - 1, &json!({"prompt": 10, "completion": 2})).expect("usage");
        (s, id, whole)
    }

    #[test]
    fn a_trajectory_is_the_session_then_a_line_a_message_with_its_calls_and_usage() {
        let (s, id, _) = session();
        let t = trajectory(&s, &id, None).expect("trajectory");
        assert_eq!(t[0]["type"], "session");
        assert_eq!((t[0]["schema"].as_u64(), t[0]["model"].as_str()), (Some(1), Some("qwen")));
        assert!(!t[0].to_string().contains("/w"), "no folder path: {}", t[0]);
        let roles: Vec<&str> = t[1..].iter().filter_map(|l| l["role"].as_str()).collect();
        assert_eq!(roles, ["user", "assistant", "tool", "tool", "assistant"]);
        assert_eq!(t[2]["tool_calls"][0]["name"], "run_shell");
        assert_eq!(t[3]["tool_call_id"], "c1");
        assert_eq!(t[5]["usage"]["prompt"], 10);
        assert!(t[4].get("output_full").is_none(), "a short result is its own whole output");
    }

    #[test]
    fn a_cut_result_carries_its_whole_output_inline_when_small_and_in_a_file_when_spilled() {
        let (s, id, whole) = session();
        let t = trajectory(&s, &id, None).expect("trajectory");
        assert!(t[3]["content"].as_str().is_some_and(|c| c.len() < whole.len()), "the line holds what the model saw");
        assert_eq!(t[3]["output_full"]["text"], whole.as_str());
        assert_eq!(t[3]["output_full"]["bytes"].as_u64(), Some(whole.len() as u64));
        let dir = tempfile::tempdir().expect("temp");
        let t = trajectory(&s, &id, Some(&dir.path().join("spill"))).expect("spilled");
        let name = t[3]["output_full"]["file"].as_str().expect("a file");
        assert!(t[3]["output_full"].get("text").is_none());
        assert_eq!(std::fs::read_to_string(dir.path().join("spill").join(name)).expect("file"), whole);
    }

    #[test]
    fn a_handle_the_store_does_not_keep_is_said_and_a_missing_session_is_refused() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        let view = ca_agent::context::aside_view(&big(), "r9", 4000, false);
        s.append(&id, &Message::user("q"), true).expect("user");
        s.append(&id, &Message::tool("c", view), false).expect("tool");
        let t = trajectory(&s, &id, None).expect("trajectory");
        assert_eq!(t[2]["output_full"], json!({"id": "r9", "kept": false}));
        assert!(trajectory(&s, "nothing", None).is_err());
    }

    #[test]
    fn a_view_of_another_result_that_quotes_a_handle_is_not_given_that_handles_output() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        let h = s.keep_result(&id, "a short one").expect("kept");
        // A view of a long text that names the handle of a short one: the lengths do not agree.
        let view = ca_agent::context::aside_view(&big(), &h, 4000, false);
        s.append(&id, &Message::user("q"), true).expect("user");
        s.append(&id, &Message::tool("c", view), false).expect("tool");
        let t = trajectory(&s, &id, None).expect("trajectory");
        assert_eq!(t[2]["output_full"], json!({"id": h, "kept": false}));
    }

    #[test]
    fn arguments_are_checked() {
        let own = |v: &[&str]| v.iter().map(ToString::to_string).collect::<Vec<_>>();
        let a =
            parse_args(&own(&["--trajectory", "--session", "s1", "--out", "t.jsonl", "--spill", "d"])).expect("args");
        assert_eq!((a.session.as_deref(), a.out, a.spill), (Some("s1"), Some("t.jsonl".into()), Some("d".into())));
        assert!(parse_args(&own(&[])).is_err());
        assert!(parse_args(&own(&["--trajectory", "--all"])).is_err());
        assert!(parse_args(&own(&["--trajectory", "--out"])).is_err());
        let a = parse_args(&own(&["--html", "--force", "--out", "s.html"])).expect("args");
        assert_eq!((a.readable, a.force), (Some(readable::Format::Html), true));
        assert!(parse_args(&own(&["--html", "--markdown"])).is_err());
        assert!(parse_args(&own(&["--html", "--trajectory"])).is_err());
        assert!(parse_args(&own(&["--markdown", "--spill", "d"])).is_err());
    }

    #[test]
    fn a_file_that_is_there_is_not_written_over_unless_asked() {
        let (s, id, _) = session();
        let d = tempfile::tempdir().expect("temp");
        let said = in_chat(&s, &id, d.path(), "out.html").expect("written");
        assert!(said.starts_with("Exported to out.html."), "{said}");
        let first = std::fs::read_to_string(d.path().join("out.html")).expect("read");
        assert!(first.starts_with("<!DOCTYPE html>"));
        let refused = in_chat(&s, &id, d.path(), "out.html").expect_err("there already").to_string();
        assert!(refused.contains("is there already"), "{refused}");
        write_new(&d.path().join("out.html"), "new", true).expect("forced");
        assert_eq!(std::fs::read_to_string(d.path().join("out.html")).expect("read"), "new");
        // With no name: Markdown, named by the session.
        in_chat(&s, &id, d.path(), "").expect("written");
        let named = std::fs::read_dir(d.path()).expect("dir").flatten().any(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.starts_with("session-") && n.ends_with(".md")
        });
        assert!(named);
    }
}
