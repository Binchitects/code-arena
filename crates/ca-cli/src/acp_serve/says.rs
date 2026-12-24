//! What a session says to the editor: a turn's words, thinking, calls and plan as `session/update`s, a kept session
//! said again, and the questions before a call, put with the terminal's own choices.
//!
//! The protocol has no message for a notice of Code Arena's own (a hook's words, an outage waited through): it is
//! said among the thinking, which editors show apart from the answer.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use ca_agent::{Answer, Approver, Call, Events, Question};
use ca_tools::Output;
use ca_tools::plan::{BLOCKED, DOING, DONE, Plan, PlanBook};
use ca_workspace::Workspace;
use serde_json::{Value, json};

use super::prompt::cut;
use super::wire::Out;
use crate::ask_change::{self, file_text, secret};
use crate::ide_diffs::listed;

/// The most characters of a call's output, and of one of its arguments, that are said.
const MOST_OUTPUT: usize = 20_000;
const MOST_ARGUMENT: usize = 2_000;

/// The session on the wire: its id is known once it is made.
#[derive(Clone)]
pub struct To {
    pub out: Out,
    pub session: Arc<OnceLock<String>>,
}

impl To {
    pub fn update(&self, update: Value) {
        let Some(id) = self.session.get() else { return };
        self.out.notify("session/update", json!({"sessionId": id, "update": update}));
    }

    fn chunk(&self, kind: &str, text: &str) {
        if !text.is_empty() {
            self.update(json!({"sessionUpdate": kind, "content": {"type": "text", "text": text}}));
        }
    }

    pub fn words(&self, text: &str) {
        self.chunk("agent_message_chunk", text);
    }

    pub fn thinking(&self, text: &str) {
        self.chunk("agent_thought_chunk", text);
    }

    pub fn notice(&self, text: &str) {
        self.thinking(&format!("\n\n(Code Arena: {})\n\n", text.trim()));
    }

    pub fn plan(&self, plan: &Plan) {
        let entries: Vec<Value> = plan
            .steps
            .iter()
            .map(|s| {
                let status = match s.status.as_str() {
                    DOING => "in_progress",
                    DONE => "completed",
                    _ => "pending",
                };
                let blocked = if s.status == BLOCKED { " (blocked)" } else { "" };
                json!({"content": format!("{}{blocked}", s.title), "priority": "medium", "status": status})
            })
            .collect();
        self.update(json!({"sessionUpdate": "plan", "entries": entries}));
    }
}

/// What a call does, in the protocol's words, for the editor's icon: only its looks hang on it.
fn kind_of(name: &str) -> &'static str {
    match name {
        "read_file" | "list_dir" | "read_result" | "code_outline" | "session_read" | "skill" => "read",
        "write_file" | "edit_file" | "notebook_edit" | "restore_passing" | "code_change" => "edit",
        "glob" | "grep" | "code_search" | "code_symbol" | "code_nav" | "search_sessions" | "session_search" => "search",
        "run_shell" | "debug_test" | "run_code" | "run_steps" | "git" | "command_output" | "stop_command"
        | "vm_run" | "flaky_test" | "profile" => "execute",
        "web_fetch" => "fetch",
        "plan" | "backlog" => "think",
        _ => "other",
    }
}

fn title_of(name: &str, subject: &str) -> String {
    let first = subject.lines().next().unwrap_or("").trim();
    let mut line: String = first.chars().take(160).collect();
    if line.len() < subject.trim().len() {
        line.push('…');
    }
    if line.is_empty() { name.to_string() } else { format!("{name} {line}") }
}

/// A call's arguments with each long text cut: a file written whole is in its diff.
fn brief(v: &Value) -> Value {
    match v {
        Value::String(s) => json!(cut(s, MOST_ARGUMENT)),
        Value::Array(a) => a.iter().map(brief).collect(),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), brief(v))).collect()),
        v => v.clone(),
    }
}

fn text_part(text: &str) -> Value {
    json!({"type": "content", "content": {"type": "text", "text": text}})
}

fn diff_part(path: &std::path::Path, old: Option<&str>, new: &str) -> Value {
    json!({"type": "diff", "path": crate::ide_files::person_path(path), "oldText": old, "newText": new})
}

/// The file a call names, where the editor may go to it.
fn place(ws: &Workspace, arguments: &Value) -> Option<PathBuf> {
    ws.resolve(arguments["path"].as_str()?).ok()
}

/// A call as the editor is first told of it.
fn call_update(ws: &Workspace, id: &str, name: &str, subject: &str, arguments: &Value, status: &str) -> Value {
    let mut v = json!({
        "sessionUpdate": "tool_call", "toolCallId": id, "title": title_of(name, subject), "kind": kind_of(name),
        "status": status, "rawInput": brief(arguments),
    });
    if let Some(p) = place(ws, arguments) {
        v["locations"] = json!([{"path": crate::ide_files::person_path(&p)}]);
    }
    v
}

/// The call that is about to ask, as the turn says it just before its question: the question itself has no id.
pub type Waiting = Arc<Mutex<Option<(String, String, String)>>>;

/// A file and its text before and after.
type Texts = (PathBuf, Arc<str>, Arc<str>);

/// A turn as it goes, to the editor.
pub struct Says {
    to: To,
    workspace: Arc<Workspace>,
    waiting: Waiting,
    /// The calls told of and not ended.
    open: HashSet<String>,
    /// The files of the edits that run, as they were before.
    before: HashMap<String, (PathBuf, Option<String>)>,
    /// The files of a change of several, by its call: each with its text before and after, and how many are not shown.
    files: HashMap<String, (Vec<Texts>, usize)>,
    plan: Arc<PlanBook>,
    planned: u64,
}

impl Says {
    pub fn new(to: To, workspace: Arc<Workspace>, waiting: Waiting, plan: Arc<PlanBook>) -> Says {
        let planned = plan.changes();
        let (open, before, files) = Default::default();
        Says { to, workspace, waiting, open, before, files, plan, planned }
    }

    /// The turn stopped: the calls it leaves open are not shown as running for good.
    pub fn stopped(&mut self) {
        self.files.clear();
        for id in std::mem::take(&mut self.open) {
            self.to.update(json!({"sessionUpdate": "tool_call_update", "toolCallId": id, "status": "failed"}));
        }
    }

    fn began(&mut self, call: &Call<'_>, status: &str) {
        if self.open.insert(call.id.to_string()) {
            self.to.update(call_update(&self.workspace, call.id, call.name, call.subject, call.arguments, status));
        } else {
            self.to.update(json!({"sessionUpdate": "tool_call_update", "toolCallId": call.id, "status": status}));
        }
    }

    fn ended(&mut self, call: &Call<'_>, failed: bool, content: Vec<Value>) {
        if !self.open.contains(call.id) {
            self.began(call, "pending");
        }
        self.open.remove(call.id);
        let status = if failed { "failed" } else { "completed" };
        self.to.update(json!({
            "sessionUpdate": "tool_call_update", "toolCallId": call.id, "status": status, "content": content,
        }));
    }
}

impl Events for Says {
    fn text(&mut self, delta: &str) {
        self.to.words(delta);
    }

    fn reasoning(&mut self, delta: &str) {
        self.to.thinking(delta);
    }

    fn notice(&mut self, text: &str) {
        self.to.notice(text);
    }

    fn tool_waiting(&mut self, call: &Call<'_>) {
        if let Ok(mut w) = self.waiting.lock() {
            *w = Some((call.id.to_string(), call.name.to_string(), call.subject.to_string()));
        }
        self.began(call, "pending");
    }

    fn tool_files(&mut self, call: &Call<'_>, files: &[ca_tools::Touched]) {
        // An edit of one file is read as it is when it runs.
        if call.name != ca_tools::code_change::NAME {
            return;
        }
        let (all, more) = listed(files);
        let hidden = all.iter().filter(|f| f.hidden).count();
        let shown = all.iter().filter_map(|f| {
            f.texts.map(|(before, after)| (f.to.unwrap_or(f.path).to_path_buf(), before.clone(), after.clone()))
        });
        self.files.insert(call.id.to_string(), (shown.collect(), hidden + more));
    }

    fn tool_start(&mut self, call: &Call<'_>) {
        // A `code_change` may write more files than the one it names: it said them all ([`Events::tool_files`]).
        if kind_of(call.name) == "edit"
            && call.name != ca_tools::code_change::NAME
            && let Some(p) = place(&self.workspace, call.arguments)
            && !secret(&p)
            && let Some(text) = file_text(&p)
        {
            self.before.insert(call.id.to_string(), (p, text));
        }
        self.began(call, "in_progress");
    }

    fn tool_end(&mut self, call: &Call<'_>, output: &Output, _took: std::time::Duration) {
        let before = self.before.remove(call.id);
        let diff = before.filter(|(p, _)| !output.is_error && output.wrote.contains(p)).and_then(|(p, old)| {
            let new = file_text(&p)??;
            Some(diff_part(&p, old.as_deref(), &new))
        });
        let mut content =
            vec![diff.unwrap_or_else(|| text_part(&cut(&ca_tools::untrusted::bare(&output.text), MOST_OUTPUT)))];
        // The files of a change of several come after its words, which say more: the lines left with the old name.
        if let Some((files, more)) = self.files.remove(call.id).filter(|_| !output.is_error) {
            let wrote = files.iter().filter(|(p, ..)| output.wrote.contains(p));
            content.extend(wrote.map(|(p, before, after)| diff_part(p, Some(before), after)));
            content.extend(not_shown(more));
        }
        self.ended(call, output.is_error, content);
        let planned = self.plan.changes();
        if planned != self.planned {
            self.planned = planned;
            self.to.plan(&self.plan.get());
        }
    }

    fn tool_not_run(&mut self, call: &Call<'_>, why: &str, _denied: bool) {
        self.before.remove(call.id);
        self.files.remove(call.id);
        self.ended(call, true, vec![text_part(&cut(why, MOST_OUTPUT))]);
    }
}

/// The questions before a call, put to the editor (`session/request_permission`).
pub struct Asks {
    pub to: To,
    pub waiting: Waiting,
    pub workspace: OnceLock<Arc<Workspace>>,
    /// Held while one waits: sub-agents that work together ask one after another, as in the terminal.
    one: tokio::sync::Mutex<()>,
    /// Numbers the questions of calls the turn did not say (a sub-agent's).
    unsaid: std::sync::atomic::AtomicU64,
}

impl Asks {
    pub fn new(to: To) -> Asks {
        Asks {
            to,
            waiting: Waiting::default(),
            workspace: OnceLock::new(),
            one: Default::default(),
            unsaid: Default::default(),
        }
    }

    /// The call a question is about, when the turn has just said it.
    fn said(&self, q: &Question<'_>) -> Option<String> {
        let mut w = self.waiting.lock().ok()?;
        w.take_if(|(_, name, subject)| name == q.tool && subject == q.subject).map(|(id, _, _)| id)
    }
}

const YES: &str = "yes";
const NO: &str = "no";
const ALWAYS: &str = "always";

/// The terminal's choices, and no others: yes, no, and always only where the call may be allowed for the session.
fn choices(always: Option<&str>) -> Vec<Value> {
    let mut v = vec![
        json!({"optionId": YES, "name": "Yes", "kind": "allow_once"}),
        json!({"optionId": NO, "name": "No", "kind": "reject_once"}),
    ];
    if let Some(always) = always {
        v.push(json!({"optionId": ALWAYS, "name": always, "kind": "allow_always"}));
    }
    v
}

/// The client's answer. Whatever is not one of the choices it was given is a no.
fn answer_of(v: &Value, always: bool) -> Answer {
    match (v["outcome"]["outcome"].as_str(), v["outcome"]["optionId"].as_str()) {
        (Some("selected"), Some(YES)) => Answer::Yes,
        (Some("selected"), Some(ALWAYS)) if always => Answer::Always,
        _ => Answer::No,
    }
}

/// What an edit would change, as its question shows it ([`crate::ask_change`]). A file that cannot be compared has no
/// diff: its new text is among the call's arguments. Of a change of several files, one diff for each whose lines change.
fn proposed(ws: &Workspace, q: &Question<'_>) -> Vec<Value> {
    let ws = q.workspace.unwrap_or(ws);
    let changes = ask_change::changes(q, Some(ws)).unwrap_or_default();
    if changes.iter().any(|c| c.file.is_some()) {
        let more = listed(q.files).1 + changes.iter().filter(|c| c.apart.is_some()).count();
        let one = |c: &ask_change::Change<'_>| Some(diff_part(c.file?.0, Some(c.old.as_deref()?), c.new));
        return changes.iter().filter_map(one).chain(not_shown(more)).collect();
    }
    let Some(path) = place(ws, q.arguments) else { return vec![] };
    let compared = changes.iter().filter(|c| c.apart != Some(ask_change::Apart::Unread));
    compared.map(|c| diff_part(&path, c.old.as_deref(), c.new)).collect()
}

/// How many files of a change have no diff beside it, in words.
fn not_shown(more: usize) -> Option<Value> {
    let files = if more == 1 { "file whose lines are" } else { "files whose lines are" };
    (more > 0).then(|| text_part(&format!("{more} more {files} not shown.")))
}

#[async_trait::async_trait]
impl Approver for Asks {
    async fn ask(&self, q: &Question<'_>) -> Option<Answer> {
        // Taken before the wait for another question to end, which could leave it to a later call.
        let said = self.said(q);
        let _one = self.one.lock().await;
        let (session, ws) = (self.to.session.get()?, self.workspace.get()?);
        // A sub-agent's call was not told of: it is now, so that the editor has what the question is about.
        let own = said.is_none();
        let id = said.unwrap_or_else(|| {
            let n = self.unsaid.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            let id = format!("ask-{n}");
            self.to.update(call_update(ws, &id, q.tool, q.subject, q.arguments, "pending"));
            id
        });
        let _waits = ca_session::live::asks_in(session);
        // The whole of what is asked about: nothing the person says yes to is cut.
        let mut words = format!("{}\n\n{}", q.title, q.subject);
        if let Some(r) = q.risk {
            words.push_str(&format!("\n\n{}", r.line()));
        }
        let mut content = vec![text_part(&words)];
        content.extend(proposed(ws, q));
        let mut call = json!({
            "toolCallId": id, "title": title_of(q.tool, q.subject), "kind": kind_of(q.tool), "status": "pending",
            "content": content, "rawInput": q.arguments,
        });
        if let Some(p) = place(q.workspace.unwrap_or(ws), q.arguments) {
            call["locations"] = json!([{"path": crate::ide_files::person_path(&p)}]);
        }
        let asked = json!({"sessionId": session, "toolCall": call, "options": choices(q.always)});
        // Its line is closed however the wait ends: answered, taken back by a change of the mode, or stopped.
        let mut line = own.then(|| Line { to: &self.to, id: id.clone(), allowed: false });
        let answer = answer_of(&self.to.out.ask("session/request_permission", asked).await, q.always.is_some());
        if let Some(l) = &mut line {
            l.allowed = answer != Answer::No;
        }
        Some(answer)
    }
}

/// The line of a question about a call the turn does not tell of.
struct Line<'a> {
    to: &'a To,
    id: String,
    allowed: bool,
}

impl Drop for Line<'_> {
    fn drop(&mut self) {
        let status = if self.allowed { "completed" } else { "failed" };
        self.to.update(json!({"sessionUpdate": "tool_call_update", "toolCallId": self.id, "status": status}));
    }
}

/// A kept session said again from its start, as `session/load` asks: what was said, thought and called, with what
/// each call gave. Code Arena's own notes to the model are left out.
pub fn again(to: &To, store: &ca_session::Store, session: &str, ws: &Workspace) -> anyhow::Result<()> {
    let turns = store.summary(session)?.turns;
    let page = store.page(session, turns.max(1), None)?;
    let details = store.details(session, 0).unwrap_or_default();
    let mut open: Vec<String> = Vec::new();
    for m in &page.messages {
        let text = &m.message.content;
        match m.message.role {
            ca_llm::Role::User if !crate::session::is_note(text) => {
                // The words as they were typed, where the files sent with them were kept apart.
                let typed = details.get(&m.seq).and_then(|d| d["typed"].as_str());
                to.chunk("user_message_chunk", typed.unwrap_or(text));
            }
            ca_llm::Role::Assistant => {
                to.thinking(m.message.reasoning.as_deref().unwrap_or(""));
                to.words(text);
                for c in &m.message.tool_calls {
                    let arguments = ca_agent::mend::parse_args(&c.arguments, &mut vec![]).unwrap_or(Value::Null);
                    let subject = ["path", "command", "pattern", "query", "url"]
                        .iter()
                        .find_map(|k| arguments[*k].as_str())
                        .unwrap_or("");
                    to.update(call_update(ws, &c.id, &c.name, subject, &arguments, "in_progress"));
                    open.push(c.id.clone());
                }
            }
            ca_llm::Role::Tool => {
                let Some(id) = &m.message.tool_call_id else { continue };
                open.retain(|o| o != id);
                to.update(json!({
                    "sessionUpdate": "tool_call_update", "toolCallId": id, "status": "completed",
                    "content": [text_part(&cut(&ca_tools::untrusted::bare(text), MOST_OUTPUT))],
                }));
            }
            _ => {}
        }
    }
    // A call with no result kept: the session ended during it.
    for id in open {
        to.update(json!({"sessionUpdate": "tool_call_update", "toolCallId": id, "status": "failed"}));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choices_are_the_terminals_and_any_other_answer_is_a_no() {
        let kinds = |a| choices(a).iter().map(|c| c["kind"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>();
        assert_eq!(kinds(None), ["allow_once", "reject_once"]);
        assert_eq!(kinds(Some("Always for this session: …")), ["allow_once", "reject_once", "allow_always"]);
        let said = |o: &str| json!({"outcome": {"outcome": "selected", "optionId": o}});
        assert_eq!(answer_of(&said("yes"), false), Answer::Yes);
        assert_eq!(answer_of(&said("always"), true), Answer::Always);
        assert_eq!(answer_of(&said("always"), false), Answer::No, "it was not offered");
        for v in [said("no"), said("Yes"), json!({"outcome": {"outcome": "cancelled"}}), Value::Null, json!("yes")] {
            assert_eq!(answer_of(&v, true), Answer::No, "{v}");
        }
    }

    #[test]
    fn a_calls_title_is_its_first_line_and_says_when_it_is_not_all() {
        assert_eq!(title_of("run_shell", "ls"), "run_shell ls");
        assert_eq!(title_of("run_shell", "ls\nrm x"), "run_shell ls…");
        assert_eq!(title_of("plan", ""), "plan");
    }

    #[test]
    fn a_question_about_a_write_shows_what_it_replaces_but_never_reads_a_file_that_may_hold_secrets() {
        let d = tempfile::tempdir().expect("temp");
        for f in ["a.txt", ".env"] {
            std::fs::write(d.path().join(f), "KEY=1").expect("write");
        }
        let ws = Workspace::open(d.path(), &[]).expect("ws");
        let old_of = |tool: &str, args: Value| {
            let q = Question {
                tool,
                subject: args["path"].as_str().unwrap_or(""),
                title: "Allow it?",
                arguments: &args,
                always: None,
                risk: None,
                timeless: false,
                background: false,
                withdrawn: None,
                workspace: None,
                files: &[],
            };
            proposed(&ws, &q).iter().map(|d| d["oldText"].clone()).collect::<Vec<_>>()
        };
        assert_eq!(old_of("write_file", json!({"path": "a.txt", "content": "x"})), [json!("KEY=1")]);
        assert_eq!(old_of("write_file", json!({"path": "a.txt", "content": "x", "append": true})), [Value::Null]);
        assert_eq!(old_of("write_file", json!({"path": ".env", "content": "x"})), [Value::Null]);
        assert_eq!(old_of("write_file", json!({"path": "new.txt", "content": "x"})), [Value::Null]);
        let edits = json!([{"old_string": "a", "new_string": "b"}, {"old_string": "c", "new_string": "d"}]);
        assert_eq!(old_of("edit_file", json!({"path": "a.txt", "edits": edits})), [json!("a"), json!("c")]);
        assert!(old_of("run_shell", json!({"command": "ls"})).is_empty());
        // One by line number, as the turn asks about it: the text of its lines beside them.
        let mut ctx = ca_tools::Context::new(Arc::new(ws.clone()), None, std::time::Duration::from_secs(5));
        ctx.line_edits = true;
        std::fs::write(d.path().join("b.txt"), "line one\nline two\n").expect("write");
        let real = ws.resolve("b.txt").expect("path");
        let tag = ctx.reads.showed(&real, "line one\nline two\n", (1, 2), &[]).expect("a tag");
        let edits = json!([{"at": "2", "first": "line two", "new_string": "2"}, {"at": "2+", "new_string": "3"}]);
        let args = json!({"path": "b.txt", "tag": tag, "edits": edits});
        let args = ca_tools::Tool::placed(&ca_tools::LineEdit, args, &ctx).expect("placed");
        assert_eq!(old_of("edit_file", args), [json!("line two\n"), json!("")]);
    }

    /// What is written, kept to be read back once the writing is over.
    #[derive(Clone, Default)]
    struct Written(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Written {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("lock").extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn a_change_of_several_files_is_shown_by_its_words_and_a_diff_of_each_file() {
        let d = tempfile::tempdir().expect("temp");
        let ws = Arc::new(Workspace::open(d.path(), &[]).expect("ws"));
        let file = ws.root().join("a.rs");
        let files = [("a.rs", "one", "two", None), ("b.rs", "1", "2", Some("c.rs")), (".env", "KEY=1", "KEY=2", None)];
        let files = ask_change::tests::rename(ws.root(), &files);
        // The question says the same files, where they are now.
        let none = json!({});
        let q = Question { files: &files, ..ask_change::tests::about("code_change", &none) };
        let parts = proposed(&ws, &q);
        let of = |p: &Value| (p["oldText"].as_str().map(str::to_string), p["newText"].as_str().map(str::to_string));
        assert_eq!(of(&parts[0]), (Some("one".into()), Some("two".into())));
        assert!(parts[1]["path"].as_str().is_some_and(|p| p.ends_with("b.rs")), "{parts:?}");
        assert_eq!((parts.len(), parts[2]["type"].as_str()), (3, Some("content")), "one file that is not shown");
        assert!(!json!(parts).to_string().contains("KEY"));
        let shown = async |name: &str, fails: bool| {
            std::fs::write(&file, "one").expect("write");
            let written = Written::default();
            let (out, mut over) = Out::new(written.clone());
            let to = To { out: out.clone(), session: Arc::new(OnceLock::from("s".to_string())) };
            let mut says = Says::new(to, ws.clone(), Waiting::default(), Arc::default());
            let args = json!({"path": "a.rs"});
            let call = Call { id: "c1", name, subject: "a.rs", arguments: &args };
            says.tool_files(&call, &files);
            says.tool_start(&call);
            std::fs::write(&file, "two").expect("write");
            let wrote = vec![file.clone(), ws.root().join("c.rs")];
            let o = Output { wrote, is_error: fails, ..Output::ok("a.rs: 1, b.rs: 1") };
            says.tool_end(&call, &o, std::time::Duration::ZERO);
            drop((says, out));
            over.recv().await;
            let text = String::from_utf8(written.0.lock().expect("lock").clone()).expect("utf-8");
            let last: Value = serde_json::from_str(text.lines().last().expect("a line")).expect("JSON");
            let content = last["params"]["update"]["content"].as_array().cloned().unwrap_or_default();
            let kind = |p: &Value| match p["type"].as_str() {
                Some("diff") => p["path"].as_str().unwrap_or("").rsplit(['/', '\\']).next().unwrap_or("").to_string(),
                _ => p["content"]["text"].as_str().unwrap_or("").to_string(),
            };
            content.iter().map(kind).collect::<Vec<_>>()
        };
        let words = "a.rs: 1, b.rs: 1";
        let one = "1 more file whose lines are not shown.";
        assert_eq!(shown("code_change", false).await, [words, "a.rs", "c.rs", one]);
        assert_eq!(shown("code_change", true).await, [words], "a change that failed shows none");
        assert_eq!(shown("edit_file", false).await, ["a.rs"], "one file: its diff says it");
    }

    #[tokio::test]
    async fn a_sub_agents_question_is_about_a_call_the_editor_is_told_of_and_its_line_is_closed() {
        let d = tempfile::tempdir().expect("temp");
        let written = Written::default();
        let (out, mut over) = Out::new(written.clone());
        let asks = Asks::new(To { out: out.clone(), session: Arc::new(OnceLock::from("s".to_string())) });
        let _ = asks.workspace.set(Arc::new(Workspace::open(d.path(), &[]).expect("ws")));
        let args = json!({"command": "ls"});
        let q = Question {
            tool: "run_shell",
            subject: "ls",
            title: "Run this command?",
            arguments: &args,
            always: None,
            risk: None,
            timeless: false,
            background: false,
            withdrawn: None,
            workspace: None,
            files: &[],
        };
        for (n, (option, answer)) in [("yes", Answer::Yes), ("no", Answer::No)].into_iter().enumerate() {
            let said = json!({"outcome": {"outcome": "selected", "optionId": option}});
            let (got, ()) = tokio::join!(asks.ask(&q), async { out.answered(&json!(n), Ok(said)) });
            assert_eq!(got, Some(answer));
        }
        out.end();
        over.recv().await;
        let text = String::from_utf8(written.0.lock().expect("lock").clone()).expect("text");
        let lines: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).expect("JSON")).collect();
        let states: Vec<(&str, &str)> = lines
            .iter()
            .map(|l| if l["id"].is_null() { &l["params"]["update"] } else { &l["params"]["toolCall"] })
            .map(|c| (c["toolCallId"].as_str().unwrap_or(""), c["status"].as_str().unwrap_or("")))
            .collect();
        let (one, two) = ("ask-1", "ask-2");
        assert_eq!(
            states,
            [
                (one, "pending"),
                (one, "pending"),
                (one, "completed"),
                (two, "pending"),
                (two, "pending"),
                (two, "failed")
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_file_that_may_hold_secrets_and_a_pipe_are_not_read_for_a_diff() {
        let d = tempfile::tempdir().expect("temp");
        std::fs::write(d.path().join(".env"), "KEY=1").expect("write");
        std::os::unix::fs::symlink(d.path().join(".env"), d.path().join("plain.txt")).expect("link");
        nix::unistd::mkfifo(&d.path().join("pipe"), nix::sys::stat::Mode::S_IRWXU).expect("mkfifo");
        let ws = Workspace::open(d.path(), &[]).expect("ws");
        let real = place(&ws, &json!({"path": "plain.txt"})).expect("inside");
        assert!(secret(&real), "{}", real.display());
        assert_eq!(file_text(&d.path().join("pipe")), None);
        assert_eq!(file_text(d.path()), None);
    }

    #[test]
    fn a_long_argument_is_cut_wherever_it_is() {
        let v = brief(&json!({"path": "a", "edits": [{"new_string": "x".repeat(5000)}], "n": 3}));
        assert_eq!((v["path"].as_str(), v["n"].as_i64()), (Some("a"), Some(3)));
        assert!(v["edits"][0]["new_string"].as_str().is_some_and(|s| s.len() < 2100 && s.contains("5000")));
    }
}
