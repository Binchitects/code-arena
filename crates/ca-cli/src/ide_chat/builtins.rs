//! The chat's own commands in the IDE, and what follows each turn there as it does in the terminal.
//!
//! A line sent between turns that is one of the chat's commands is answered here, in the thread. Which way each
//! is answered is [`route`]'s:
//!
//! | Command | In the IDE |
//! |---|---|
//! | `/help` | its list, as a notice |
//! | `/tasks`, `/context`, `/projects`, `/loop`, `/goal TEXT` | open their views: `ui_action{open, text?}` (`/loop EVERY ...`, `/goal` alone and `/goal` with a word of its own or a `--` are `ide_goal`'s) |
//! | `/backlog` | the page's board (`ui_action{open: "backlog"}`); a face that sent no `key` (the native window) is told the list in words |
//! | `/resume` | opens the Sessions view; `/resume ID` switches to that session |
//! | `/fork [N]` | `session_fork{before_q?}`, as the Sessions view sends it |
//! | `/compact [WORDS]` | the driver's `compact{instructions?}` |
//! | `/rate up\|down [REASON] [words]`, `/rate clear` | the driver's `rate` of the last answer |
//! | `/rewind N [code\|chat] [keep\|overwrite]` | the driver's `rewind{q, what, changed?}`; `/rewind` alone lists the questions |
//! | `/pr [BASE] …`, `/pr yes\|no` | `ide_pr`'s `pr_start`, `pr_answer` (a command or skill of one's own named `pr` goes before it) |
//! | `/pr watch [N]`, `/pr stop` | `ide_pr_watch`'s `pr_watch_start`, and both areas' stop |
//! | `/plugin [WORDS]` | `ide_catalogue`'s `plugin_line` (a command or skill of one's own named `plugin` goes before it) |
//! | `/screenshot [window] [SECONDS] [full]` | a picture of the person's screen, which goes with their next message; while a turn runs too (a command or skill of one's own of that name goes before it) |
//! | `/clear`, `/new` | `ide_sessions`'s |
//! | `/review [WHAT]` | a turn: the model reviews the changes not committed yet; `security` first: for security faults |
//! | `/resolve [PATH]` | a turn: the files in conflict (`ide_resolve`; one of one's own named `resolve` goes before it) |
//! | `/exit`, `/quit` | a notice: the window is closed to leave |
//! | the rest of `/help`'s list | the terminal's own command, its words collected (`Ui::capture`) and said as one notice; `status` and `tasks` follow, for what it changed (the model, the mode) |
//!
//! A command that needs Farzan Arena says so in the standalone edition (`edition::locked`). `!command` runs the
//! command at once and says its output; the model reads it with the next message (a note). Sent while a turn
//! runs, it waits for the turn's end, as a `/command` does.
//!
//! After each turn: `git.autoCommit` commits what the turn changed (the changes there were before it are left
//! alone), the `statusLine` command's first line goes to the faces (`status_line{text}`, and `status_line` in
//! `state`), a long turn has the next one reminded to keep what it worked out, and what the session's background
//! work said meanwhile (`Notices`) is said as `notice{text, toast: true, problem}` every few seconds.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::ide_ext::{Ctx, Sent, Shared, TurnEnd, say, send};
use crate::session::Resume;
use crate::ui::Ui;

/// One of the chat's own commands, as the `/` menu offers it.
pub struct Builtin {
    pub name: &'static str,
    pub description: &'static str,
    /// Offered in the `/` menu (a hidden one works when typed).
    pub listed: bool,
}

const fn b(name: &'static str, description: &'static str) -> Builtin {
    Builtin { name, description, listed: true }
}

/// Every command of the chat's own, in `/help`'s order.
pub const BUILTINS: &[Builtin] = &[
    b("/help", "Show the chat's commands"),
    b("/model", "Show the models, or switch to one"),
    b("/mode", "Show the mode, or switch: ask, auto-edit, plan, yolo"),
    b("/thinking", "Show the model's thinking levels, or set one: default, off, low, medium, high, xhigh, max"),
    b("/team", "Team mode on or off: plan, helpers at once, a checker (many more tokens)"),
    b("/route", "Show or set which model and thinking a kind of request takes: /route summary thinking=off"),
    b("/cost", "Show the tokens spent in this session"),
    b("/context", "Show what fills the model's window"),
    b("/compact", "Summarize the older part of the conversation now; words after it are kept in mind"),
    b("/btw", "Ask a question on the side: answered from the conversation, not kept in it"),
    b("/recap", "A few lines on where this session stands, not kept in the conversation"),
    b("/continue", "Go on with a turn that was cut off because Code Arena closed during it"),
    b("/queued", "The messages queued for when the work is over: send, hold or discard them, or now, drop, up, down N"),
    b("/screenshot", "Take a picture of your screen for your next message: window, a delay in seconds, full, clear"),
    b("/clear", "Start a new session (the last stays saved)"),
    b("/new", "Start a new session (the last stays saved)"),
    b("/resume", "Show the folder's sessions, or switch to one"),
    b("/fork", "Carry on in a copy of this session (of before question N)"),
    b("/output-style", "Set how the agent talks: default, explanatory, learning, or yours"),
    b("/jobs", "Show the commands run in the background; stop N stops one"),
    b("/tools", "Show the tools by group; turn one on or off for this session"),
    b("/index", "Show the code index; off, on or rebuild it"),
    b("/coverage", "Show which changed lines the tests do not run"),
    b("/permissions", "Show the kept rules; allow or deny one for this session"),
    b("/compact-at", "Set when the session compacts, and what it keeps"),
    b("/sandbox", "Show what commands in the sandbox may do"),
    b("/rewind", "Show your questions; /rewind N goes back to before question N"),
    b("/export", "Write this session as Markdown, or as HTML by the name's ending; it may hold secrets"),
    b("/share", "Open this session's chat in Arena, to share it from there; it may hold secrets"),
    b("/search", "Find earlier sessions in this folder that said these words"),
    b("/commands", "Show your own and the project's commands, sub-agents and skills"),
    b("/skills", "Show the skills; import or export one"),
    b("/mcp", "Show the MCP servers: connected or not, and why"),
    b("/plan", "Show the working plan; approve, change or reject a proposed one"),
    b("/backlog", "Show the backlog: what is left to do, kept with the project, as a board where the page has one"),
    b("/checklist", "Show your checklists; turn one on, tick an item"),
    b("/memory", "Show what is remembered; forget N forgets one"),
    b("/remember", "Keep a memory for this project (--person: for every project)"),
    b("/projects", "Show your projects in Arena"),
    b("/project", "Put this session in a project, make one, or show it"),
    b("/assistant", "Work as one of your assistants in Arena"),
    b("/arena-agents", "Show your agents in Arena; run one"),
    b("/arena-tasks", "Show your scheduled tasks in Arena; run one now"),
    b("/goal", "Set a goal: the agent works until it is met"),
    b("/loop", "Run a prompt every 30m (2h, 1d) while the session is open"),
    b("/commit", "Commit the working tree's changes, grouped and written by the model"),
    b("/docs", "Find docs that mention what the changes removed, renamed or changed: check, or check BASE"),
    b("/review", "Review the changes not committed yet"),
    b(
        "/pr",
        "Open a pull request (merge request) for this branch: BASE, draft or ready; watch follows its checks and has what fails fixed; you are asked before anything is sent",
    ),
    b("/best", "Several tries at one task, the best picked by you: made in a terminal"),
    b("/upgrade", "See which dependencies are due, and upgrade them with a check after each: in a terminal"),
    b("/test-strength", "See whether the tests notice the change: in a terminal"),
    b(
        "/resolve",
        "Have the conflicts of the merge or rebase under way resolved: all, or one PATH; you stage and finish",
    ),
    b("/hooks", "Show the hooks that run; trust runs the project's own"),
    b("/trust", "Show whether this folder's own programs may start; yes, parent or no answers"),
    b("/plugin", "Show your plugins; add a catalogue, search it, read what one holds, install or update it"),
    b("/rate", "Rate the last answer up or down, with a reason and words; clear takes it back"),
    b("/sync", "Show where this session stands with its chat in Arena"),
    b("/web", "Show your chats in Arena; /web N continues one here"),
    b("/exit", "Leave: close the window"),
    Builtin { name: "/quit", description: "Leave: close the window", listed: false },
    Builtin { name: "/tasks", description: "Show the tasks: the plan, jobs, loops and goal", listed: false },
];

/// What the `/` menu offers of them in this edition: `[{name, description}]`, names without the `/`.
pub fn listed(edition: ca_settings::Edition) -> Value {
    Value::Array(
        BUILTINS
            .iter()
            .filter(|c| c.listed && crate::edition::locked(edition, c.name).is_none())
            .map(|c| json!({"name": &c.name[1..], "description": c.description}))
            .collect(),
    )
}

/// `/help` in the IDE: the commands, then how a command or a skill of one's own and `!command` are typed.
fn help(edition: ca_settings::Edition) -> String {
    let mut lines: Vec<String> =
        BUILTINS.iter().filter(|c| c.listed).map(|c| format!("{} — {}", c.name, c.description)).collect();
    lines.push("/NAME [words] — a command or a skill of yours or the project's, with your words".into());
    lines.push(
        "!command — run a command yourself, in this folder, never asked about; its output goes with your next message (sudo asks for your password here)".into(),
    );
    crate::edition::help(edition, &lines.join("\n"))
}

/// How a line sent is answered.
#[derive(Debug, PartialEq)]
pub enum Route {
    /// Not the chat's own here: another area's, a command or skill of the library's, or words.
    Leave,
    Help,
    /// The terminal's command, its words said as a notice.
    Text,
    /// A view opened in the faces, with the text it starts with.
    Open(&'static str, String),
    /// A message of the driver's own, answered once this is.
    Post(Value),
    Resume(String),
    /// Words said back: the line was not as the command takes it.
    Say(&'static str),
    /// A turn with the review asked for.
    Review(String),
    /// A turn with the conflicts under way to resolve (of this path; empty: all).
    Resolve(String),
    /// A picture of the screen for the next message (`crate::screen`).
    Screenshot(String),
    /// The queue's own (`super::queue`).
    Queued(String),
    Exit,
}

/// The way a line beginning with `/` is answered (see the module's table).
pub fn route(line: &str) -> Route {
    let line = line.trim();
    let (name, rest) = line.split_once(char::is_whitespace).map(|(a, b)| (a, b.trim())).unwrap_or((line, ""));
    match name {
        "/help" => Route::Help,
        "/clear" | "/new" => Route::Leave,
        "/tasks" => Route::Open("tasks", String::new()),
        "/backlog" => Route::Open("backlog", String::new()),
        "/context" => Route::Open("context", String::new()),
        "/projects" => Route::Open("projects", String::new()),
        "/loop" if rest.is_empty() => Route::Open("loops", String::new()),
        "/loop" => Route::Leave,
        "/goal" => {
            let first = rest.split_whitespace().next().unwrap_or("");
            if rest.is_empty() || matches!(first, "pause" | "resume" | "cancel" | "drop") || rest.contains("--") {
                Route::Leave
            } else {
                Route::Open("goal", rest.to_string())
            }
        }
        "/resume" if rest.is_empty() => Route::Open("sessions", String::new()),
        "/resume" => Route::Resume(rest.to_string()),
        "/fork" if rest.is_empty() => Route::Post(json!({"type": "session_fork"})),
        "/fork" => match rest.trim_start_matches('#').parse::<u64>() {
            Ok(q) => Route::Post(json!({"type": "session_fork", "before_q": q})),
            Err(_) => Route::Text,
        },
        "/compact" if rest.is_empty() => Route::Post(json!({"type": "compact"})),
        "/compact" => Route::Post(json!({"type": "compact", "instructions": rest})),
        "/rewind" if rest.is_empty() => Route::Text,
        "/rewind" => {
            let mut words = rest.split_whitespace();
            let q = words.next().map(|w| w.trim_start_matches('#')).and_then(|w| w.parse::<u64>().ok());
            match (q, super::rewind::words(words)) {
                (Some(q), Some((what, None))) => Route::Post(json!({"type": "rewind", "q": q, "what": what})),
                (Some(q), Some((what, Some(changed)))) => {
                    Route::Post(json!({"type": "rewind", "q": q, "what": what, "changed": changed}))
                }
                (Some(_), None) => Route::Say(super::rewind::USAGE),
                _ => Route::Text,
            }
        }
        "/review" => Route::Review(rest.to_string()),
        "/resolve" => Route::Resolve(rest.to_string()),
        "/pr" => Route::Post(crate::ide_pr::typed(rest)),
        "/best" | "/upgrade" | "/test-strength" => Route::Say(crate::aside::elsewhere(name).unwrap_or_default()),
        // As the window's own answer: every face is told, and what runs stops when it is taken back.
        "/trust" if rest == "yes" => Route::Post(json!({"type": "trust_set", "typed": true, "trusted": true})),
        "/trust" if rest == "parent" => {
            Route::Post(json!({"type": "trust_set", "typed": true, "trusted": true, "parent": true}))
        }
        "/trust" if rest == "no" => Route::Post(json!({"type": "trust_set", "typed": true, "trusted": false})),
        // Off the driver's loop: a catalogue may take a while to fetch.
        "/plugin" => Route::Post(json!({"type": "plugin_line", "line": rest})),
        "/rate" => match super::rating::words(rest) {
            Ok(m) => Route::Post(m),
            Err(how) => Route::Say(how),
        },
        "/screenshot" => Route::Screenshot(rest.to_string()),
        "/queued" => Route::Queued(rest.to_string()),
        "/exit" | "/quit" => Route::Exit,
        _ if BUILTINS.iter().any(|c| c.name == name) => Route::Text,
        _ => Route::Leave,
    }
}

/// What the model is asked by `/review`.
fn review_prompt(what: &str) -> String {
    let (first, rest) = what.split_once(char::is_whitespace).unwrap_or((what, ""));
    if first == "security" {
        return security_prompt(rest.trim());
    }
    let mut ask = "Review the changes in this working tree that are not committed yet (git status, git diff and git \
                   diff --staged). Look for bugs, risky changes and what is missing (tests, docs); say what you find \
                   by file and line, the worst first. Change nothing."
        .to_string();
    if !what.is_empty() {
        ask.push_str(&format!("\n\nLook especially at: {what}"));
    }
    ask
}

/// What it is asked by `/review security`.
fn security_prompt(what: &str) -> String {
    let mut ask = "Review the changes in this working tree that are not committed yet (git status, git diff and git \
                   diff --staged) for security faults alone: those that the changes bring in or lay open. Follow the \
                   data from where it comes in to where it is used, and leave out what you cannot say how to use. Say \
                   each by file and line, the worst first: what is wrong, how it could be used and by whom, how sure \
                   you are (high, medium or low), and the fix. Change nothing. End by saying that this is a review of \
                   the changes, not a scan, and can miss a fault."
        .to_string();
    if !what.is_empty() {
        ask.push_str(&format!("\n\nLook especially at: {what}"));
    }
    ask
}

/// The tokens this session spent in the IDE, for `/cost` and the status line.
#[derive(Default)]
struct Spent(Mutex<(String, ca_llm::Usage)>);

impl Spent {
    fn of(&self, session: &str) -> ca_llm::Usage {
        let g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if g.0 == session { g.1 } else { ca_llm::Usage::default() }
    }

    fn add(&self, session: &str, used: ca_llm::Usage) {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if g.0 != session {
            *g = (session.to_string(), ca_llm::Usage::default());
        }
        g.1.add(used);
    }
}

/// The working tree's changes before the turn began (`git.autoCommit` leaves them alone).
#[derive(Default)]
struct Dirty(Mutex<Option<Vec<String>>>);

/// The status line's last line, for a face that comes later.
#[derive(Default)]
struct Line(Mutex<Option<String>>);

/// Which watch of the notices is the live one: one that sees another number ends.
#[derive(Default)]
struct Watch(std::sync::atomic::AtomicU64);

/// A line sent between turns: answered here when it is one of the chat's own commands or a `!command`.
pub async fn command(ctx: &mut Ctx<'_>, sent: &mut Sent) {
    let line = sent.model.trim().to_string();
    if let Some(cmd) = line.strip_prefix('!') {
        sent.done = true;
        // Said before it runs: a link to a host that drops while it runs gives no words back to run it again.
        sent.took = true;
        crate::ide_ext::took(&ctx.sh.out, &sent.msg);
        shell(ctx, cmd.trim()).await;
        return;
    }
    if !line.starts_with('/') {
        return;
    }
    let route = route(&line);
    let theirs = line.split_whitespace().next() == Some("/pr")
        && matches!(&route, Route::Post(m) if !crate::ide_pr::takes(ctx.sh, m, &line, &ctx.p.sources));
    let theirs = theirs
        || line.split_whitespace().next() == Some("/plugin") && !crate::catalogue::command::is_ours(&ctx.p.sources);
    let theirs = theirs
        || crate::aside::ELSEWHERE.iter().any(|(n, _)| *n == line.split_whitespace().next().unwrap_or(""))
            && crate::aside::is_ours(&line, &ctx.p.sources).is_none();
    let theirs = theirs || matches!(route, Route::Resolve(_)) && !crate::conflicts::is_ours(&line, &ctx.p.sources);
    let coverage = line.split_whitespace().next() == Some("/coverage");
    let theirs = theirs || coverage && !crate::coverage_cli::is_ours(&line, &ctx.p.sources);
    let theirs = theirs || line.split_whitespace().next() == Some("/docs") && !crate::docs_cli::is_ours(&ctx.p.sources);
    let theirs = theirs
        || matches!(route, Route::Queued(_)) && ca_agent::library::load(&ctx.p.sources).slash("/queued").is_some();
    let theirs =
        theirs || line.split_whitespace().next() == Some("/trust") && !crate::ide_trust::is_ours(&ctx.p.sources);
    let theirs =
        theirs || matches!(route, Route::Screenshot(_)) && crate::screen::is_ours(&line, &ctx.p.sources).is_none();
    let theirs = theirs || matches!(route, Route::Open("backlog", _)) && !crate::ide_backlog::is_ours(&ctx.p.sources);
    if route == Route::Leave || theirs {
        return;
    }
    sent.done = true;
    let out = ctx.sh.out.clone();
    let name = line.split_whitespace().next().unwrap_or(&line);
    if let Some(why) = crate::edition::locked(ctx.sh.edition, name) {
        say(&out, &why);
        return;
    }
    match route {
        Route::Leave => {}
        Route::Help => say(&out, &help(ctx.sh.edition)),
        Route::Say(words) => say(&out, words),
        // The native window has no board, and gives no key: the list in words.
        Route::Open("backlog", _) if sent.msg["key"].is_null() => say(&out, &crate::session::backlog_text(ctx.p)),
        Route::Open(view, text) => {
            let mut v = ui_action(view, &text);
            // The face that sent it opens the view; the others know theirs by the key.
            if sent.msg["key"].is_string() || sent.msg["key"].is_number() {
                v["key"] = sent.msg["key"].clone();
            }
            send(&out, v);
        }
        // First of what the loop answers next, before a turn the session would carry on with.
        Route::Post(m) => {
            if !ctx.drv.later.keep(m, false) {
                say(&out, "Too much waits to be answered already: try again in a moment.");
            }
        }
        Route::Resume(id) => {
            if let Err(e) = crate::ide_sessions::switch_session(ctx, Resume::Id(id)).await {
                say(&out, &e);
            }
        }
        Route::Review(what) => {
            sent.model = review_prompt(&what);
            sent.done = false;
        }
        Route::Resolve(path) => {
            if let Some(message) = crate::ide_resolve::begin(ctx, &path).await {
                sent.model = message;
                sent.done = false;
            }
        }
        Route::Screenshot(rest) => crate::screen::in_driver(ctx.sh, &sent.msg, &rest),
        Route::Queued(rest) => super::queue::typed(ctx.sh, &rest),
        Route::Exit => {
            say(&out, "To leave, close the window (File > Exit). This session is kept: /resume brings it back.")
        }
        Route::Text if coverage => {
            let data = ctx.app.paths.data.clone();
            crate::coverage_cli::apart(data, ctx.p.agent.ctx.clone(), &line, move |s| say(&out, s));
        }
        Route::Text => terminal(ctx, &line).await,
    }
}

/// `ui_action{open, text?}`: a view the faces open.
fn ui_action(view: &str, text: &str) -> Value {
    let mut v = json!({"type": "ui_action", "open": view});
    if !text.is_empty() {
        v["text"] = json!(text);
    }
    v
}

/// The terminal's own command, what it says collected and said in the thread as one notice.
async fn terminal(ctx: &mut Ctx<'_>, line: &str) {
    let cap = Ui::capture();
    let was = std::mem::replace(&mut ctx.p.ui, cap.ui);
    let mut usage = ctx.sh.kept.of::<Spent>().of(&ctx.p.session);
    let done = crate::chat::command(line, ctx.p, ctx.app, cap.ui, &mut usage).await;
    ctx.p.ui = was;
    let mut said = cap.lines();
    if let Err(e) = done {
        said.push(sentence(&e.to_string()));
    }
    let text = said.join("\n");
    if !text.trim().is_empty() {
        say(&ctx.sh.out, &text);
    }
    send(&ctx.sh.out, crate::ide::status(ctx.p, ctx.sh));
    send(&ctx.sh.out, crate::ide::tasks(ctx.sh));
}

/// An error's words as a sentence: a capital first and a full stop last.
fn sentence(e: &str) -> String {
    let mut c = e.trim().chars();
    let mut s: String = c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default();
    if !s.is_empty() && !s.ends_with(['.', '!', '?', ')']) {
        s.push('.');
    }
    s
}

/// What a `!command`'s output shows in the thread at most (the model reads all of it).
const SHOWN: usize = 4000;

/// `!command`: the person's own, never asked about; run now in the working folder, its output said, and read by
/// the model with the next message as theirs. One that runs as root runs as such (outside the sandbox, sudo's
/// password asked of them in the window), apart from the driver so that the window's answer can reach it; its
/// output comes when it ends (`_own_line`).
async fn shell(ctx: &mut Ctx<'_>, cmd: &str) {
    if cmd.is_empty() {
        say(&ctx.sh.out, "Type a command after the !, as in !git status.");
        return;
    }
    let run = own_line(&ctx.p.agent.ctx, cmd, crate::ide_root::asker(ctx.sh));
    if run.as_root {
        let (sh, cmd, session) = (ctx.sh.clone(), cmd.to_string(), ctx.sh.session.clone());
        tokio::spawn(async move {
            let o = ca_tools::RunShell::run_line(&cmd, &run).await;
            // With the session it was run in: another may be open by the time it ends.
            sh.post(json!({"type": "_own_line", "command": cmd, "output": o.text, "session": session}));
        });
        return;
    }
    let o = ca_tools::RunShell::run_line(cmd, &run).await;
    said_own_line(ctx, cmd, &o.text);
}

/// What a `!command` runs with: the session's context, as root (by the person's own word) when the line runs
/// something as root, with who asks for sudo's password.
pub(crate) fn own_line(base: &ca_tools::Context, cmd: &str, asker: Option<ca_tools::root::Asker>) -> ca_tools::Context {
    let mut c = base.clone();
    c.as_root = ca_agent::policy::elevates(cmd);
    c.root_password = asker;
    c
}

/// A `!command` run as root ended: said, and read by the model with the next message, when the session it was run
/// in is still the one open; else only shown, as that session's.
pub(crate) fn own_line_ended(ctx: &mut Ctx<'_>, m: &Value) {
    let (cmd, output) = (m["command"].as_str().unwrap_or(""), m["output"].as_str().unwrap_or(""));
    if ran_in(m, &ctx.sh.session) {
        said_own_line(ctx, cmd, output);
    } else {
        say(&ctx.sh.out, &format!("$ {cmd} (run in another session, which keeps nothing of it)\n{}", shown(output)));
    }
}

/// Whether a `!command` that ended (`_own_line`) was run in this session.
fn ran_in(m: &Value, session: &str) -> bool {
    m["session"].as_str() == Some(session)
}

fn said_own_line(ctx: &mut Ctx<'_>, cmd: &str, output: &str) {
    // The model's first, then the thread: a message sent once the output shows goes with it.
    ctx.p.agent.note(format!("I ran `{cmd}` myself:\n{output}"));
    say(&ctx.sh.out, &format!("$ {cmd}\n{}", shown(output)));
}

/// A command's output as the thread shows it: its last part when it is long.
fn shown(text: &str) -> String {
    let text = text.trim_end();
    if text.len() <= SHOWN {
        return text.to_string();
    }
    let mut from = text.len() - SHOWN;
    while !text.is_char_boundary(from) {
        from += 1;
    }
    format!("…{}", &text[from..])
}

/// A `!command` sent while a turn runs waits for the turn's end, as a `/command` does.
pub fn shape(sent: &mut Sent) {
    if sent.meanwhile && sent.model.trim_start().starts_with('!') {
        sent.later = true;
    }
}

/// Before a turn: the working tree's changes as they are, when `git.autoCommit` will commit the turn's own.
pub async fn before_turn(ctx: &mut Ctx<'_>) {
    let dirty = if ctx.app.settings.bool(&ca_settings::schema::AUTO_COMMIT) {
        Some(crate::commit::dirty(ctx.p).await)
    } else {
        None
    };
    *ctx.sh.kept.of::<Dirty>().0.lock().unwrap_or_else(|e| e.into_inner()) = dirty;
}

/// After a turn: its tokens counted, the reminder after a long one, its changes committed (unless they were before
/// its goal's check), the status line.
pub async fn after_turn(ctx: &mut Ctx<'_>, end: &TurnEnd) {
    let spent = ctx.sh.kept.of::<Spent>();
    if let Some(o) = &end.outcome {
        spent.add(&ctx.p.session, o.usage);
        ctx.p.nudge = o.steps >= 8;
    }
    commit_turn(ctx, end.outcome.as_ref()).await;
    status_line(ctx, spent.of(&ctx.p.session));
}

/// The turn's changes committed, when `git.autoCommit` says so (only proposed with `git.autoCommit.review`: the check
/// then sees them uncommitted); once a turn. The driver calls it before a goal's check, so the check sees the tree as
/// in the terminal, where the commit comes first.
pub async fn commit_turn(ctx: &mut Ctx<'_>, outcome: Option<&ca_agent::TurnOutcome>) {
    let dirty = ctx.sh.kept.of::<Dirty>().0.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let (Some(dirty), Some(o)) = (dirty, outcome)
        && !o.wrote.is_empty()
        // The fix of a watched check is committed by the watch, which asks about the push and not about the commit.
        && !crate::ide_pr_watch::fixing(ctx.sh)
        // The person stages and commits what was in conflict.
        && !crate::ide_resolve::working(ctx.sh)
    {
        let review = ctx.app.settings.bool(&ca_settings::schema::AUTO_COMMIT_REVIEW);
        let cap = Ui::capture();
        let said = crate::commit::after_turn(ctx.p, &o.wrote, &dirty, review, o.failing_check.as_deref(), cap.ui).await;
        let mut lines = cap.lines();
        lines.extend(said);
        if !lines.is_empty() {
            say(&ctx.sh.out, &lines.join("\n"));
        }
    }
}

/// The `statusLine` command run off the driver's loop, its first line sent as `status_line{text}`.
fn status_line(ctx: &mut Ctx<'_>, usage: ca_llm::Usage) {
    let Some(cmd) = crate::statusline::command(ctx.app) else { return };
    let input = crate::statusline::input(ctx.p, ctx.app, &usage);
    let cwd = ctx.p.agent.ctx.workspace.cwd().to_path_buf();
    let (out, kept) = (ctx.sh.out.clone(), ctx.sh.kept.of::<Line>());
    let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
    rt.spawn(async move {
        let text = crate::statusline::run(&cmd, &input, &cwd).await.map(|l| plain(&l)).unwrap_or_default();
        *kept.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(text.clone());
        send(&out, json!({"type": "status_line", "text": text}));
    });
}

/// A line without its terminal escapes (colours and the like).
pub fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        // CSI: ESC [ parameters, then one final byte from @ to ~; any other escape is ESC, its intermediate bytes
        // (space to /) and one final character.
        if chars.peek() == Some(&'[') {
            chars.next();
            for f in chars.by_ref() {
                if ('@'..='~').contains(&f) {
                    break;
                }
            }
        } else {
            while chars.next_if(|f| (' '..='/').contains(f)).is_some() {}
            chars.next();
        }
    }
    out.trim().to_string()
}

/// The status line's last text in `state`, for a face that comes later.
pub fn state(sh: &Shared, v: &mut Value) {
    if let Some(t) = sh.kept.of::<Line>().0.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        v["status_line"] = json!(t);
    }
}

/// How often what the background work said is looked for.
const EVERY: Duration = Duration::from_secs(2);

/// Says what the session's background work said meanwhile, as toasts; one watch for the session at a time.
pub fn start(sh: &Shared) {
    let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
    let watch = sh.kept.of::<Watch>();
    let mine = watch.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    let (notices, out) = (sh.notices.clone(), sh.out.clone());
    rt.spawn(async move {
        while watch.0.load(std::sync::atomic::Ordering::SeqCst) == mine {
            for (problem, text) in taken(&notices) {
                send(&out, json!({"type": "notice", "text": text, "toast": true, "problem": problem}));
            }
            tokio::time::sleep(EVERY).await;
        }
    });
}

fn taken(notices: &Arc<Mutex<Vec<(bool, String)>>>) -> Vec<(bool, String)> {
    notices.lock().map(|mut n| std::mem::take(&mut *n)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Nobody;
    #[async_trait::async_trait]
    impl ca_tools::root::Password for Nobody {
        async fn ask(&self, _command: &str) -> Option<zeroize::Zeroizing<String>> {
            None
        }
    }

    #[test]
    fn a_root_lines_output_is_the_sessions_it_was_run_in() {
        let ended = json!({"type": "_own_line", "command": "sudo id", "output": "uid=0", "session": "s1"});
        assert!(ran_in(&ended, "s1"));
        assert!(!ran_in(&ended, "s2"), "a new or resumed session is not noted it");
        assert!(!ran_in(&json!({"type": "_own_line", "command": "sudo id"}), "s1"));
    }

    #[test]
    fn a_line_the_person_types_runs_as_root_when_it_does_with_who_asks_for_sudos_password() {
        let d = tempfile::tempdir().expect("temp");
        let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("ws");
        let base = ca_tools::Context::new(Arc::new(ws), None, Duration::from_secs(5));
        let asker = ca_tools::root::Asker(Arc::new(Nobody));
        let c = own_line(&base, "sudo apt update", Some(asker.clone()));
        assert!(c.as_root && c.root_password.is_some());
        let c = own_line(&base, "cd web && doas make install", None);
        assert!(c.as_root && c.root_password.is_none());
        let c = own_line(&base, "git status", Some(asker));
        assert!(!c.as_root, "the rest runs as before");
        assert_eq!(c.workspace.cwd(), base.workspace.cwd(), "in the working folder");
    }

    #[test]
    fn every_command_of_the_terminals_help_is_answered_here_or_by_its_own_area() {
        for c in BUILTINS {
            let r = route(c.name);
            // ide_sessions's, and ide_goal's where the goal stands.
            let owned = matches!(c.name, "/clear" | "/new" | "/goal");
            assert_eq!(r == Route::Leave, owned, "{} routes to {r:?}", c.name);
        }
        assert_eq!(route("/fix-tests now"), Route::Leave, "a command of the library's");
        assert_eq!(route("/loop 5m check"), Route::Leave, "ide_goal's");
        assert_eq!(route("/goal"), Route::Leave, "where the goal stands, from ide_goal");
        assert_eq!(route("/goal pause"), Route::Leave);
        assert_eq!(route("/goal make it pass --check cargo test"), Route::Leave);
    }

    #[test]
    fn the_views_open_and_the_drivers_own_messages_are_sent() {
        assert_eq!(route("/goal make the tests pass"), Route::Open("goal", "make the tests pass".into()));
        assert_eq!(route("/loop"), Route::Open("loops", String::new()));
        assert_eq!(route("/backlog"), Route::Open("backlog", String::new()));
        assert_eq!(route("/context"), Route::Open("context", String::new()));
        assert_eq!(route("/resume"), Route::Open("sessions", String::new()));
        assert_eq!(route("/resume abc"), Route::Resume("abc".into()));
        assert_eq!(route("/fork #3"), Route::Post(json!({"type": "session_fork", "before_q": 3})));
        assert_eq!(route("/fork"), Route::Post(json!({"type": "session_fork"})));
        assert_eq!(route("/fork x"), Route::Text, "the terminal's words say what is wrong");
        assert_eq!(route("/rewind 2 code"), Route::Post(json!({"type": "rewind", "q": 2, "what": "code"})));
        assert_eq!(route("/rewind 2"), Route::Post(json!({"type": "rewind", "q": 2, "what": "both"})));
        assert_eq!(
            route("/rewind 2 overwrite"),
            Route::Post(json!({"type": "rewind", "q": 2, "what": "both", "changed": "overwrite"}))
        );
        assert_eq!(
            route("/rewind 2 code keep"),
            Route::Post(json!({"type": "rewind", "q": 2, "what": "code", "changed": "keep"}))
        );
        assert_eq!(route("/rewind"), Route::Text);
        assert!(matches!(route("/rewind 2 files"), Route::Say(_)), "neither the code nor the chat");
        assert_eq!(route("/rate down wrong"), Route::Post(json!({"type": "rate", "up": false, "reason": "wrong"})));
        assert_eq!(route("/rate"), Route::Say(super::super::rating::USAGE));
        assert_eq!(route("/rewind all"), Route::Text, "the terminal lists the questions");
        assert_eq!(route("/compact"), Route::Post(json!({"type": "compact"})));
        let wish = json!({"type": "compact", "instructions": "the port numbers"});
        assert_eq!(route("/compact  the port numbers "), Route::Post(wish));
        assert_eq!(route("/model qwen"), Route::Text);
        assert_eq!(route("/route followup thinking=off"), Route::Text);
        assert_eq!(route("/pr dev"), Route::Post(json!({"type": "pr_start", "words": "dev"})));
        assert_eq!(route("/pr watch"), Route::Post(json!({"type": "pr_watch_start", "tries": 3})));
        assert_eq!(route("/pr yes"), Route::Post(json!({"type": "pr_answer", "yes": true})));
        assert_eq!(route("/trust"), Route::Text);
        assert_eq!(route("/trust no"), Route::Post(json!({"type": "trust_set", "typed": true, "trusted": false})));
        assert_eq!(route("/review the parser"), Route::Review("the parser".into()));
        for name in ["/best 3 fix it", "/upgrade", "/test-strength --base main"] {
            assert!(matches!(route(name), Route::Say(s) if s.contains("code-arena chat")), "{name}");
        }
        assert_eq!(route("/resolve src/a b.rs"), Route::Resolve("src/a b.rs".into()));
        assert!(!review_prompt("the parser").contains("security") && !review_prompt("securityx").contains("how sure"));
        let safe = review_prompt("security the sign-in");
        assert!(safe.contains("how sure you are") && safe.ends_with("Look especially at: the sign-in"), "{safe}");
        assert!(review_prompt("the parser").ends_with("Look especially at: the parser"));
        assert_eq!(ui_action("goal", "x"), json!({"type": "ui_action", "open": "goal", "text": "x"}));
        assert_eq!(ui_action("tasks", ""), json!({"type": "ui_action", "open": "tasks"}));
    }

    #[test]
    fn the_menu_lists_the_commands_this_edition_has_and_help_names_them() {
        let all = listed(ca_settings::Edition::Managed);
        let names: Vec<&str> = all.as_array().expect("list").iter().filter_map(|c| c["name"].as_str()).collect();
        assert!(names.contains(&"compact") && names.contains(&"web") && !names.contains(&"tasks"), "{names:?}");
        let standalone = listed(ca_settings::Edition::Standalone);
        assert!(!standalone.to_string().contains("\"web\""), "locked without Arena");
        let h = help(ca_settings::Edition::Standalone);
        assert!(h.contains("/compact — ") && !h.contains("/web — ") && h.contains("!command — "), "{h}");
    }

    #[test]
    fn a_shell_command_sent_meanwhile_waits_and_its_output_is_cut_from_the_front() {
        let mut s = Sent::new(&Value::Null, "!ls".into(), true);
        shape(&mut s);
        assert!(s.later);
        let mut s = Sent::new(&Value::Null, "look at !this".into(), true);
        shape(&mut s);
        assert!(!s.later);
        let long = "é".repeat(SHOWN);
        let cut = shown(&long);
        assert!(cut.starts_with('…') && cut.len() <= SHOWN + 4);
        assert_eq!(shown("a\n\n"), "a");
    }

    #[test]
    fn a_status_line_loses_its_escapes_and_an_error_reads_as_a_sentence() {
        assert_eq!(plain("\u{1b}[1;32mmain\u{1b}[0m · qwen "), "main · qwen");
        assert_eq!(plain("a\u{1b}(Bb"), "ab");
        assert_eq!(
            sentence("there is no question 4: /rewind lists them"),
            "There is no question 4: /rewind lists them."
        );
        assert_eq!(sentence("Done."), "Done.");
    }

    #[test]
    fn what_is_spent_is_the_sessions_own() {
        let s = Spent::default();
        s.add("a", ca_llm::Usage { prompt: 10, cached: 2, completion: 3, reasoning: 0 });
        s.add("a", ca_llm::Usage { prompt: 5, ..Default::default() });
        assert_eq!(s.of("a").prompt, 15);
        assert_eq!(s.of("b").prompt, 0);
        s.add("b", ca_llm::Usage { prompt: 1, ..Default::default() });
        assert_eq!((s.of("a").prompt, s.of("b").prompt), (0, 1), "another session counts from nothing");
    }
}
