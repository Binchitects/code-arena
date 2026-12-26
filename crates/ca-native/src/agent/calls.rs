//! What a call's card says, worked out from the call alone: where it stands, its icon, its main argument, the chip
//! of the file it read or changed, and how its arguments and its result are shown. And what a step's line of calls
//! says (`codeArena.chat.toolCalls`: collapsed, expanded or hidden): its words in the web's ("Ran 3 commands, read 4
//! files, edited cart.rs · 1 failed"), one call's own line ("Ran cargo test · exit 1 · 12.4s"), the one running live,
//! the failures pinned under it, a chip for each file its edits changed, and which steps of calls only join the line
//! before them. The views are in `tools.rs`.

use serde_json::Value;

use crate::model::Tool;

/// Where a call stands, as its card says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// It asks the person first.
    Waiting,
    Running,
    Done,
    Failed,
    /// The person, the mode or a hook said no.
    Denied,
    /// Its turn was stopped, or Code Arena closed, before it ended: it may not have run, or run only in part.
    Interrupted,
}

/// Where a call stands; `running` says whether its turn still runs (a call not ended in a turn that ended did not
/// run).
pub fn state(t: &Tool, running: bool) -> State {
    if !t.done {
        return match (running, t.status.as_str()) {
            (false, _) => State::Interrupted,
            (true, "waiting") => State::Waiting,
            (true, _) => State::Running,
        };
    }
    match t.status.as_str() {
        "denied" => State::Denied,
        "skipped" => State::Interrupted,
        _ if !t.ok => State::Failed,
        _ => State::Done,
    }
}

/// Who let a call run or refused it, as its opened card says it; none where the session does not say (one of an older
/// version, a call that has not ended).
pub fn decided_by(t: &Tool) -> Option<String> {
    (!t.decided.is_empty()).then(|| format!("Decided by: {}", t.decided))
}

/// Whether a waiting call's card opens by itself: when it was asked with more than the question under it says (its
/// subject, and how a command waits), so an edit's text, say, is read before it is allowed. The question is the
/// question card's alone.
pub fn opens_while_waiting(t: &Tool) -> bool {
    let subject = super::ask::plain(&t.subject);
    match t.arguments.as_object() {
        Some(o) => {
            o.iter().any(|(k, v)| v.as_str() != Some(subject) && !matches!(k.as_str(), "no_time_limit" | "background"))
        }
        None => !t.arguments.is_null(),
    }
}

/// A time as VS Code says one: "320 ms", "1.4s", "2m 5s".
pub fn took(ms: u64) -> String {
    match ms {
        0..1000 => format!("{ms} ms"),
        1000..60_000 => format!("{:.1}s", ms as f64 / 1000.0),
        _ => format!("{}m {}s", ms / 60_000, ms / 1000 % 60),
    }
}

/// How many things a call's result holds, in its tool's word ("42 lines", "3 results"); none for a tool whose
/// result is not a list.
pub fn count(t: &Tool) -> Option<String> {
    let (one, many) = match t.name.as_str() {
        "read_file" => ("line", "lines"),
        "grep" => ("result", "results"),
        "glob" => ("file", "files"),
        "list_dir" => ("entry", "entries"),
        _ => return None,
    };
    let n = match t.name.as_str() {
        "read_file" => code_of(&t.text).0.lines().count(),
        "grep" => locations(&t.text).iter().filter(|l| l.line > 0).count(),
        _ => t.text.lines().filter(|l| !l.trim().is_empty()).count(),
    };
    Some(format!("{n}{} {}", if t.cut { "+" } else { "" }, if n == 1 { one } else { many }))
}

/// What a card's head says after its title: where it stands, and for a call that ran, its count and its time.
/// `secs` is how long a running call has run.
pub fn status(t: &Tool, state: State, secs: u64) -> String {
    match state {
        State::Waiting => "Waiting for you".into(),
        State::Running => match &t.progress {
            Some(p) if p.total > 0 => format!("{} of {} done", p.done, p.total),
            _ if secs > 0 => format!("Running · {secs}s"),
            _ => "Running".into(),
        },
        State::Denied => "Not allowed".into(),
        State::Failed => match super::activity::exit_of(&t.text).filter(|_| t.name == "run_shell") {
            Some(code) => format!("Exit code {code}"),
            None => "Failed".into(),
        },
        State::Interrupted => "Interrupted".into(),
        // What the person said, not how long they took.
        State::Done if t.name == super::ask_person::TOOL => super::ask_person::said_of(&t.text),
        State::Done => {
            let parts: Vec<String> = count(t).into_iter().chain((t.ms > 0).then(|| took(t.ms))).collect();
            parts.join(" · ")
        }
    }
}

/// The codicon of a call, by its tool.
pub fn icon_of(name: &str) -> &'static str {
    match name {
        "read_file" => "file",
        "edit_file" | "notebook_edit" => "edit",
        "write_file" => "new-file",
        "grep" => "search",
        "glob" => "search-fuzzy",
        "code_search" => "search",
        "code_symbol" | "code_outline" | "code_nav" => "symbol-class",
        "code_change" => "replace-all",
        "debug_test" => "debug-alt",
        "list_dir" => "folder",
        "run_shell" | "run_steps" => "terminal",
        "command_output" => "output",
        "flaky_test" => "beaker",
        "restore_passing" => "discard",
        "profile" => "dashboard",
        "stop_command" => "debug-stop",
        "screenshot" => "device-camera",
        "git" | "propose_commits" => "git-commit",
        "plan" | "goal_check" => "checklist",
        "task" => "hubot",
        super::ask_person::TOOL => "question",
        "skill" => "book",
        n if n.starts_with("web") || n.starts_with("browser_") => "globe",
        _ => "tools",
    }
}

/// What a call is about, on its head: what its tool says (its first line, the head being one line), else its first
/// short text argument.
pub fn main_argument(t: &Tool) -> String {
    if !t.subject.is_empty() {
        let mut lines = t.subject.lines().map(str::trim_end).filter(|l| !l.trim().is_empty());
        let first = lines.next().unwrap_or_default().to_string();
        return if lines.next().is_some() { first + " …" } else { first };
    }
    t.arguments
        .as_object()
        .and_then(|o| o.values().find_map(|v| v.as_str().filter(|s| !s.contains('\n') && !s.is_empty())))
        .map(|s| if s.chars().count() > 80 { s.chars().take(80).chain(['…']).collect() } else { s.to_string() })
        .unwrap_or_default()
}

/// How the chat shows the calls, as `codeArena.chat.toolCalls` says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// A step's calls as one line, its failures pinned under it; opened, their cards.
    #[default]
    Collapsed,
    /// Each call's card, open to its head.
    Expanded,
    /// None but the call that waits for the person and those that failed; a line under the turn opens the Commands
    /// list.
    Hidden,
}

impl Mode {
    /// The setting's word ("collapsed" for any other).
    pub fn of(v: &Value) -> Mode {
        match v.as_str() {
            Some("expanded") => Mode::Expanded,
            Some("hidden") => Mode::Hidden,
            _ => Mode::Collapsed,
        }
    }
}

/// Whether a tool's calls are never in a step's line, wherever they stand.
fn by_itself(name: &str) -> bool {
    matches!(name, "task" | super::ask_person::TOOL)
}

/// Whether a call is one of its step's line: all but one that waits for the person (drawn by itself, under the
/// question it asks), a sub-agent's (a line of its own that opens it in the Tasks view) and the agent's question to
/// the person (a row of its own that says what they answered).
pub fn in_line(t: &Tool, running: bool) -> bool {
    !by_itself(&t.name) && state(t, running) != State::Waiting
}

/// A part of a step's calls as drawn: its line (its calls, and those of the steps that join it), a call that waits
/// by itself, or a run of `task` calls (one, or two or more under their line).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Line,
    One(usize),
    /// `task` calls in a row, from `start`.
    Crew {
        start: usize,
        len: usize,
    },
}

/// A step's calls in groups: its line once, where its first call of it is; each call that waits by itself; each
/// run of `task` calls. A step whose calls join another's line (`joins`) has no line of its own.
pub fn groups(tools: &[Tool], running: bool, joins: bool) -> Vec<Group> {
    let mut out = Vec::new();
    let mut line = joins;
    let mut i = 0;
    while i < tools.len() {
        if tools[i].name == "task" {
            let len = tools[i..].iter().take_while(|t| t.name == "task").count();
            out.push(if len == 1 { Group::One(i) } else { Group::Crew { start: i, len } });
            i += len;
            continue;
        }
        if !in_line(&tools[i], running) {
            out.push(Group::One(i));
        } else if !line {
            out.push(Group::Line);
            line = true;
        }
        i += 1;
    }
    out
}

/// What a line shows in a mode, the person's choice (`open`; none: the mode's) first: whether it is drawn, and
/// whether open to its calls' cards. Hidden, a line is drawn only once the person opened it (Show in chat).
pub fn shows(mode: Mode, open: Option<bool>) -> (bool, bool) {
    match mode {
        Mode::Collapsed => (true, open.unwrap_or(false)),
        Mode::Expanded => (true, open.unwrap_or(true)),
        Mode::Hidden => (open == Some(true), open == Some(true)),
    }
}

/// Whether a group drawn by itself (`Group::One`, `Group::Crew`) is drawn: a call that waits always; a sub-agent's
/// line or crew always but hidden, where only one with a call that failed, was not allowed or waits is (as a line's
/// pinned calls; one interrupted is not), unless the step was shown in chat (`open`).
pub fn group_shown(tools: &[Tool], g: Group, running: bool, mode: Mode, open: Option<bool>) -> bool {
    let calls = match g {
        Group::Line => return shows(mode, open).0,
        Group::One(n) => tools.get(n..=n),
        Group::Crew { start, len } => tools.get(start..start + len),
    };
    let Some(calls) = calls else { return false };
    if calls.iter().all(|t| t.name != "task") || shows(mode, open).0 {
        return true;
    }
    calls.iter().any(|t| matches!(state(t, running), State::Failed | State::Denied | State::Waiting))
}

/// Whether a call is one the agent's question card stands for: one that waits for the person, not a sub-agent's,
/// whose question (its tool and subject, in `asks`: those not answered yet in the thread after the call's step) is
/// there. Its card is not drawn; the question says it, with what it was asked with, once. A call that waits with no
/// question of its own keeps its card: one whose like (same tool and subject) was asked and answered before it too.
/// The agent's question to the person is said by its card alone while that waits.
pub fn asked_for(t: &Tool, running: bool, asks: &[(String, String)]) -> bool {
    let person = t.name == super::ask_person::TOOL;
    may_be_asked_for(t, running)
        && asks.iter().any(|(tool, subject)| *tool == t.name && (person || subject == super::ask::plain(&t.subject)))
}

/// Whether a card of the thread may stand for a call: one that waits for a yes, or an `ask_person` that runs.
pub fn may_be_asked_for(t: &Tool, running: bool) -> bool {
    let now = state(t, running);
    (t.name != "task" && now == State::Waiting) || (t.name == super::ask_person::TOOL && now == State::Running)
}

/// Whether a group of a step's calls draws anything in a mode, as its view draws it: a line its head (`shows`) or
/// the calls pinned under it (`pinned_of`, of `line`: the states of its calls and of those of the steps that join
/// it); a group drawn by itself as `group_shown` says, but a call the question card stands for (`asked_for`). The
/// one decision a step's views and `tools::draws` take.
pub fn group_draws(
    tools: &[Tool],
    g: Group,
    line: &[State],
    running: bool,
    mode: Mode,
    open: Option<bool>,
    asks: &[(String, String)],
) -> bool {
    match g {
        Group::Line => {
            let drawn = shows(mode, open).0;
            drawn || !pinned_of(line, drawn).is_empty()
        }
        Group::One(n) if tools.get(n).is_some_and(|t| asked_for(t, running, asks)) => false,
        g => group_shown(tools, g, running, mode, open),
    }
}

/// The calls of a line that are pinned under it while it is closed (or hidden): those that failed or were not
/// allowed, by their place in `calls`. Those interrupted are counted in its words, not pinned (a stopped turn would
/// pin many). (A line's view works it out from its calls' states: `pinned_of`.)
#[cfg(test)]
pub fn pinned(calls: &[&Tool], running: bool) -> Vec<usize> {
    pinned_of(&calls.iter().map(|t| state(t, running)).collect::<Vec<_>>(), false)
}

/// Whether a call that stands so is pinned under its line: it failed or was not allowed.
pub fn pins(s: State) -> bool {
    matches!(s, State::Failed | State::Denied)
}

/// The calls pinned under a line as it is shown (`drawn`: the line itself is drawn): those `pinned` says, but none
/// under a drawn line of one call, which says itself where that call stands ("Ran make · exit 2").
#[cfg(test)]
pub fn pinned_under(calls: &[&Tool], running: bool, drawn: bool) -> Vec<usize> {
    pinned_of(&calls.iter().map(|t| state(t, running)).collect::<Vec<_>>(), drawn)
}

/// `pinned_under`, of the calls' states.
pub fn pinned_of(states: &[State], drawn: bool) -> Vec<usize> {
    if drawn && states.len() == 1 {
        return Vec::new();
    }
    states.iter().enumerate().filter(|(_, s)| pins(**s)).map(|(n, _)| n).collect()
}

/// What a tool's call is said to have done, to be doing and to do: "Ran", "Running", "Run" (none: its name is said).
fn verbs(name: &str) -> Option<[&'static str; 3]> {
    Some(match name {
        "run_shell" | "run_steps" => ["Ran", "Running", "Run"],
        "profile" => ["Profiled", "Profiling", "Profile"],
        "read_file" => ["Read", "Reading", "Read"],
        "edit_file" | "notebook_edit" => ["Edited", "Editing", "Edit"],
        "write_file" => ["Wrote", "Writing", "Write"],
        "grep" | "glob" | "code_search" | "search_sessions" | "session_search" => ["Searched", "Searching", "Search"],
        "list_dir" => ["Listed", "Listing", "List"],
        "screenshot" => ["Took a picture of", "Taking a picture of", "Take a picture of"],
        _ => return None,
    })
}

/// A tool as a card's head and a line name it: never the name the model calls it by. An MCP server's tool says its
/// server after it.
pub fn title(name: &str) -> String {
    let known = match name {
        "run_shell" => "Run",
        "run_steps" => "Run steps",
        "run_code" => "Run Python",
        "profile" => "Profile",
        "read_file" => "Read",
        "edit_file" => "Edit",
        "notebook_edit" => "Edit notebook",
        "write_file" => "Write",
        "grep" | "code_search" => "Search",
        "glob" => "Find files",
        "list_dir" => "List",
        "code_symbol" => "Find symbol",
        "code_outline" => "Outline",
        "code_nav" => "Ask about code",
        "flaky_test" => "Run a test many times",
        "restore_passing" => "Put back the last passing state",
        "code_change" => "Change code",
        "debug_test" => "Debug",
        "search_sessions" | "session_search" => "Search sessions",
        "task" => "Sub-agent",
        super::ask_person::TOOL => "Asked",
        "vm_run" => "Run in VM",
        "screenshot" => "Picture of the screen",
        _ => "",
    };
    if !known.is_empty() {
        return known.into();
    }
    let words = |n: &str| n.replace('_', " ");
    if let Some((server, tool)) = name.strip_prefix("mcp__").and_then(|n| n.split_once("__")) {
        return format!("{} ({server})", super::pickers::capital(&words(tool)));
    }
    super::pickers::capital(&words(name))
}

/// A call's verb and main argument: "Ran cargo test" (`form`: 0 done, 1 doing, 2 to do).
fn said(t: &Tool, form: usize) -> String {
    let arg = main_argument(t);
    let (verb, between) = match verbs(&t.name) {
        Some(v) => (v[form].to_string(), " "),
        None if form == 1 => (format!("Running {}", title(&t.name).to_lowercase()), ": "),
        None => (title(&t.name), ": "),
    };
    if arg.is_empty() { verb } else { format!("{verb}{between}{arg}") }
}

/// A call that runs, as its line says it: "Running cargo test · 12s" (`secs`: how long it has run), "Running
/// run_steps · 2 of 5 done".
pub fn live(t: &Tool, secs: u64) -> String {
    let how = match &t.progress {
        Some(p) if p.total > 0 => format!(" · {} of {} done", p.done, p.total),
        _ if secs > 0 => format!(" · {secs}s"),
        _ => String::new(),
    };
    said(t, 1) + &how
}

/// One call as its line says it, in two parts: what it did, its verb and main argument ("Ran cargo test", "Read
/// src/a.rs", "Run make"), and where it stands ("exit 1 · 12.4s", "42 lines · 1.4s", "Not allowed"; empty: nothing
/// to say), which a line draws whole however narrow it is (what it did is cut first). `secs`: how long a running call
/// has run.
pub fn line_parts(t: &Tool, state: State, secs: u64) -> (String, String) {
    let took = (t.ms > 0).then(|| took(t.ms));
    let (said, how): (String, Vec<String>) = match state {
        State::Running | State::Waiting => return (live(t, secs), String::new()),
        State::Done => (said(t, 0), vec![status(t, State::Done, 0)]),
        State::Failed => {
            let exit = if t.name == "run_shell" { super::activity::exit_of(&t.text) } else { None };
            let why = exit.map_or_else(|| "Failed".to_string(), |c| format!("exit {c}"));
            (said(t, 0), [Some(why), took].into_iter().flatten().collect())
        }
        State::Denied => (said(t, 2), vec!["Not allowed".into()]),
        State::Interrupted => (said(t, 2), vec!["Interrupted".into()]),
    };
    (said, how.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" \u{b7} "))
}

/// A line's words, as both faces say them: its calls counted by what they did, in the order first done ("Ran 3
/// commands, read 4 files, edited cart.rs"), or one call's own ("Ran cargo test"); after them how many failed, were
/// not allowed or were interrupted ("1 failed"), or where one call stands ("exit 1 · 12.4s"); and the call that runs
/// now, live ("Running cargo test · 12s"). (A line's view keeps its parts apart, worked out from its calls' facts:
/// `said_of`, `live_of`.)
#[cfg(test)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub text: String,
    pub tail: String,
    pub live: Option<String>,
}

/// What kind of call a line counts a tool's as: 0 a read, 1 a search, 2 a command, 3 an edit, 4 another.
fn kind(name: &str) -> usize {
    match name {
        "read_file" => 0,
        "grep" | "glob" | "list_dir" | "code_search" | "search_sessions" | "session_search" => 1,
        "run_shell" | "run_steps" | "profile" => 2,
        "edit_file" | "write_file" | "notebook_edit" => 3,
        _ => 4,
    }
}

/// What a line needs of one of its calls to say it, small (no result, no arguments): what it is, where it stands and,
/// for an edit, its file's name. A line keeps these, not its calls, so it is worked out again as one of them changes
/// without copying the others' results.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fact {
    pub name: String,
    pub state: State,
    /// An edit's file's name (empty: none).
    pub edited: String,
}

impl Fact {
    pub fn of(t: &Tool, running: bool) -> Fact {
        let edited = if kind(&t.name) == 3 {
            let path = t.arguments["path"].as_str().unwrap_or(&t.subject);
            path.rsplit('/').next().unwrap_or(path).to_string()
        } else {
            String::new()
        };
        Fact { name: t.name.clone(), state: state(t, running), edited }
    }
}

/// The words of a line of `calls`; `secs` is how long the first that runs has run.
#[cfg(test)]
pub fn summary(calls: &[&Tool], running: bool, secs: u64) -> Summary {
    let facts: Vec<Fact> = calls.iter().map(|t| Fact::of(t, running)).collect();
    let (text, tail) = said_of(&facts, calls.first().copied());
    let first = facts.iter().position(|f| f.state == State::Running).map(|n| calls[n]);
    Summary { text, tail, live: live_of(&facts, first, secs) }
}

/// The call that runs, as its line says it live ("Running cargo test · 12s · 2 running"), of the line's `facts` and
/// the first of them that runs (`first`); none while none runs.
pub fn live_of(facts: &[Fact], first: Option<&Tool>, secs: u64) -> Option<String> {
    let runs = facts.iter().filter(|f| f.state == State::Running).count();
    let more = if runs > 1 { format!(" \u{b7} {runs} running") } else { String::new() };
    first.filter(|_| runs > 0).map(|t| live(t, secs) + &more)
}

/// A line's words and where it stands (`Summary::text`, `Summary::tail`), of its calls' `facts`; `one` is the call of
/// a line of one (its own line says it whole), else unread.
pub fn said_of(facts: &[Fact], one: Option<&Tool>) -> (String, String) {
    if let ([f], Some(t)) = (facts, one) {
        if f.state == State::Running {
            return (String::new(), String::new());
        }
        return line_parts(t, f.state, 0);
    }
    // Each kind of call once, in the order first done: its count, or for edits the files' names.
    let mut order: Vec<usize> = Vec::new();
    let mut counts = [0usize; 5];
    let mut edited: Vec<&str> = Vec::new();
    for f in facts {
        let k = kind(&f.name);
        if !order.contains(&k) {
            order.push(k);
        }
        counts[k] += 1;
        if k == 3 && !edited.contains(&f.edited.as_str()) {
            edited.push(&f.edited);
        }
    }
    let many = |n: usize, one: &str, more: &str| format!("{n} {}", if n == 1 { one } else { more });
    let parts: Vec<String> = order
        .iter()
        .map(|&k| match k {
            0 => format!("read {}", many(counts[0], "file", "files")),
            1 => format!("searched {}", many(counts[1], "time", "times")),
            2 => format!("ran {}", many(counts[2], "command", "commands")),
            3 if edited.len() > 2 => format!("edited {} files", edited.len()),
            3 => format!("edited {}", edited.join(", ")),
            _ => many(counts[4], "other call", "other calls"),
        })
        .collect();
    let joined = parts.join(", ");
    let mut chars = joined.chars();
    let text = chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default();
    let n = |s: State| facts.iter().filter(|f| f.state == s).count();
    let counted =
        [(n(State::Failed), "failed"), (n(State::Denied), "not allowed"), (n(State::Interrupted), "interrupted")];
    let tail =
        counted.iter().filter(|(c, _)| *c > 0).map(|(c, w)| format!("{c} {w}")).collect::<Vec<_>>().join(" \u{b7} ");
    (text, tail)
}

/// The files a line's edits changed, a chip each ("cart.rs +4 −1"), in the order first edited.
#[cfg(test)]
pub fn chips(calls: &[&Tool]) -> Vec<super::diffs::Total> {
    super::diffs::totals(calls.iter().copied())
}

/// A chip's words: the file's name and its lines added and removed.
pub fn chip_words(t: &super::diffs::Total) -> String {
    let (plus, minus) = super::diffs::counts(t.added, t.removed);
    format!("{} {plus} {minus}", t.path.rsplit('/').next().unwrap_or(&t.path))
}

/// "3 tool calls", for the line under a turn whose calls are hidden.
pub fn hidden_line(n: usize) -> String {
    if n == 1 { "1 tool call".into() } else { format!("{n} tool calls") }
}

/// What an item of the thread is, to the line its calls are in: a step (an answer), whether it says something of
/// its own (words or thinking), whether it made calls, whether it has a line of its own (a call that is not a
/// sub-agent's: `lines`), and whether it is passed over (the agent's question, a notice of its own: the session does
/// not keep them in the thread it gives back, so a line goes on past them).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shape {
    pub step: bool,
    pub says: bool,
    pub calls: bool,
    pub line: bool,
    pub passed: bool,
}

/// Whether a step's calls make a line of its own: one of them is not a sub-agent's or a question to the person (those
/// are lines of their own, never in the step's). By the calls' names, not where they stand, so a step reads the same live and read back.
pub fn lines(tools: &[Tool]) -> bool {
    tools.iter().any(|t| !by_itself(&t.name))
}

/// For each item, the item whose line its calls join (none: it leads a line of its own, or makes none): a step that
/// says nothing and made calls, right after a step that has a line (its own, or one it joins; nothing between them
/// but what is passed over: no request or compaction), joins that line, and so a run of such steps is one line. A
/// step whose calls are all sub-agents' has no line to join.
pub fn leads(shapes: &[Shape]) -> Vec<Option<usize>> {
    let mut out: Vec<Option<usize>> = Vec::with_capacity(shapes.len());
    let mut before: Option<usize> = None;
    for (n, s) in shapes.iter().enumerate() {
        out.push(match before {
            Some(b) if s.step && !s.says && s.calls && shapes[b].step && (shapes[b].line || out[b].is_some()) => {
                Some(out[b].unwrap_or(b))
            }
            _ => None,
        });
        if !s.passed {
            before = Some(n);
        }
    }
    out
}

/// The first and last line numbers a read's result shows (`  12\tline`), from its first line and its last.
fn shown_span(text: &str) -> Option<(usize, usize)> {
    let number = |l: &str| l.split_once('\t').and_then(|(n, _)| n.trim_start().parse::<usize>().ok());
    let first = text.lines().next().and_then(number)?;
    let last = text.lines().rev().find_map(number).unwrap_or(first);
    Some((first, last))
}

/// The file a call read or changed and its lines, for the chip under it: `src/a.ts:12-14` (the path, then the
/// first line and the last), for `read_file`, `edit_file` and `write_file` only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chip {
    pub path: String,
    /// From 1 (0: the whole file).
    pub first: usize,
    pub last: usize,
}

impl Chip {
    pub fn of(t: &Tool) -> Option<Chip> {
        if !matches!(t.name.as_str(), "read_file" | "edit_file" | "write_file" | "notebook_edit") {
            return None;
        }
        let path = t.arguments["path"].as_str().map(str::to_string).unwrap_or_else(|| t.subject.clone());
        if path.is_empty() {
            return None;
        }
        let n = |k: &str| t.arguments[k].as_u64().map(|n| n as usize);
        let (first, last) = match t.name.as_str() {
            "read_file" if t.arguments["outline"] == true => (0, 0),
            // Its offset and limit count cells.
            "read_file" if crate::notebook::is_notebook(&path) => (0, 0),
            // The end of a file, or the lines about one: once read, the lines its result shows (failed, none).
            "read_file" if n("tail").is_some() || n("around").is_some() => match shown_span(&t.text) {
                Some(span) if t.ok => span,
                _ if (t.done && !t.ok) || n("tail").is_some() => (0, 0),
                _ => {
                    let size = n("limit").unwrap_or(40).clamp(1, 2000);
                    let first = n("around").unwrap_or(1).saturating_sub(size / 2).max(1);
                    (first, first + size - 1)
                }
            },
            "read_file" => match (n("offset"), n("limit")) {
                (None, None) => (0, 0),
                (o, l) => {
                    let first = o.unwrap_or(1).max(1);
                    (first, l.map(|l| first + l.max(1) - 1).unwrap_or(first))
                }
            },
            // An edit's lines: those of its changes, as its diff numbers them.
            _ => t
                .diff
                .as_ref()
                .map(|d| {
                    let at: Vec<usize> = d.lines.iter().filter(|l| l.op != ' ').map(|l| l.new.max(l.old)).collect();
                    (at.iter().copied().min().unwrap_or(0), at.iter().copied().max().unwrap_or(0))
                })
                .unwrap_or((0, 0)),
        };
        Some(Chip { path, first, last })
    }

    pub fn text(&self) -> String {
        match (self.first, self.last) {
            (0, _) => self.path.clone(),
            (f, l) if l > f => format!("{}:{f}-{l}", self.path),
            (f, _) => format!("{}:{f}", self.path),
        }
    }
}

/// A call's arguments as "Asked with" shows them: the short ones listed (name, value), the long texts as code
/// (name, text), and the rest as JSON.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Asked {
    pub short: Vec<(String, String)>,
    pub code: Vec<(String, String)>,
    pub rest: Option<String>,
}

pub fn asked(arguments: &Value) -> Asked {
    let mut out = Asked::default();
    let Some(o) = arguments.as_object() else {
        if !arguments.is_null() {
            out.rest = serde_json::to_string_pretty(arguments).ok();
        }
        return out;
    };
    let mut rest = serde_json::Map::new();
    for (k, v) in o {
        match v {
            Value::String(s) if s.contains('\n') || s.chars().count() > 120 => out.code.push((k.clone(), s.clone())),
            Value::String(s) => out.short.push((k.clone(), s.clone())),
            Value::Number(_) | Value::Bool(_) | Value::Null => out.short.push((k.clone(), v.to_string())),
            _ => {
                rest.insert(k.clone(), v.clone());
            }
        }
    }
    if !rest.is_empty() {
        out.rest = serde_json::to_string_pretty(&Value::Object(rest)).ok();
    }
    out
}

/// A place in a result that opens: a file, at a line (0: the file).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub path: String,
    pub line: usize,
    pub text: String,
}

/// The places a search's result names, a line each: `path:line: text` (grep's) or a path alone (glob's); a line
/// that is neither is left out.
pub fn locations(text: &str) -> Vec<Location> {
    text.lines()
        .filter_map(|l| {
            let mut parts = l.splitn(3, ':');
            let (path, second) = (parts.next()?, parts.next());
            match second.map(|s| s.trim().parse::<usize>()) {
                Some(Ok(line)) if !path.is_empty() => {
                    Some(Location { path: path.to_string(), line, text: parts.next().unwrap_or("").trim().to_string() })
                }
                None if !path.trim().is_empty() && !path.contains(' ') => {
                    Some(Location { path: path.trim().to_string(), line: 0, text: String::new() })
                }
                _ => None,
            }
        })
        .collect()
}

/// A file's lines as `read_file` gives them, without their numbers, and the first line's number (the words after
/// the lines, such as "… 40 more lines", are left out).
pub fn code_of(text: &str) -> (String, usize) {
    let mut first = 0;
    let mut out = String::new();
    for l in text.lines() {
        let Some((n, rest)) = l.split_once('\t') else { continue };
        let Ok(n) = n.trim().parse::<usize>() else { continue };
        if first == 0 {
            first = n;
        }
        out.push_str(rest);
        out.push('\n');
    }
    (out, first)
}

/// A result's rows, when it is a list of records (a JSON array of objects): their columns, in the order first
/// seen, and each row's values as text.
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

pub fn table(text: &str) -> Option<Table> {
    let t = text.trim_start();
    if !t.starts_with('[') {
        return None;
    }
    let rows: Vec<serde_json::Map<String, Value>> = serde_json::from_str::<Vec<Value>>(t)
        .ok()?
        .into_iter()
        .map(|v| v.as_object().cloned())
        .collect::<Option<_>>()?;
    if rows.is_empty() {
        return None;
    }
    let mut columns: Vec<String> = Vec::new();
    for r in &rows {
        for k in r.keys() {
            if !columns.contains(k) {
                columns.push(k.clone());
            }
        }
    }
    let cell = |v: Option<&Value>| match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
    };
    let rows = rows.iter().map(|r| columns.iter().map(|c| cell(r.get(c))).collect()).collect();
    Some(Table { columns, rows })
}

/// Rows sorted by a column, numbers as numbers, the rest as text; `down` for the largest first.
pub fn sorted(rows: &[Vec<String>], column: usize, down: bool) -> Vec<Vec<String>> {
    let mut out = rows.to_vec();
    out.sort_by(|a, b| {
        let (x, y) = (a.get(column).map(String::as_str).unwrap_or(""), b.get(column).map(String::as_str).unwrap_or(""));
        let o = match (x.parse::<f64>(), y.parse::<f64>()) {
            (Ok(x), Ok(y)) => x.total_cmp(&y),
            _ => x.to_lowercase().cmp(&y.to_lowercase()),
        };
        if down { o.reverse() } else { o }
    });
    out
}

/// How a result is drawn.
#[derive(Clone, Debug, PartialEq)]
pub enum Shown {
    /// A file's lines, highlighted by its path's language, from the given line.
    File {
        text: String,
        lang: String,
        first: usize,
    },
    Locations(Vec<Location>),
    Table(Table),
    /// What a command wrote.
    Console(String),
    Raw(String),
}

pub fn shown(t: &Tool) -> Shown {
    let ext = |p: &str| p.rsplit_once('.').map(|(_, e)| e.to_string()).unwrap_or_default();
    match t.name.as_str() {
        "read_file" if t.ok => {
            let (text, first) = code_of(&t.text);
            if first > 0 {
                let path = t.arguments["path"].as_str().unwrap_or(&t.subject);
                return Shown::File { text, lang: ext(path), first };
            }
        }
        "grep" | "glob" if t.ok => {
            let all = locations(&t.text);
            if !all.is_empty() {
                return Shown::Locations(all);
            }
        }
        "run_shell" | "command_output" | "run_steps" => return Shown::Console(t.text.clone()),
        _ => {}
    }
    match table(&t.text) {
        Some(rows) => Shown::Table(rows),
        None => Shown::Raw(t.text.clone()),
    }
}

/// The language a long argument is highlighted in: a command's the shell's, a code mode program's Python's, a
/// file's content by its path.
pub fn lang_of(t: &Tool, key: &str) -> String {
    match key {
        "command" => "sh".into(),
        "code" if t.name == "run_code" => "python".into(),
        _ => t.arguments["path"]
            .as_str()
            .and_then(|p| p.rsplit_once('.'))
            .map(|(_, e)| e.to_string())
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::model::Progress;

    fn call(name: &str, arguments: Value) -> Tool {
        Tool { name: name.into(), arguments, done: true, ok: true, ..Tool::default() }
    }

    #[test]
    fn a_long_argument_is_highlighted_in_its_language() {
        assert_eq!(lang_of(&call("run_shell", json!({"command": "ls"})), "command"), "sh");
        assert_eq!(lang_of(&call("run_code", json!({"code": "print(1)"})), "code"), "python");
        assert_eq!(lang_of(&call("write_file", json!({"path": "a/b.rs", "content": "x"})), "content"), "rs");
    }

    #[test]
    fn a_waiting_card_opens_by_itself_only_on_what_its_question_does_not_say() {
        let waiting = |name: &str, subject: &str, arguments: Value| Tool {
            name: name.into(),
            subject: subject.into(),
            arguments,
            status: "waiting".into(),
            ..Tool::default()
        };
        // A command: the question says it and how it waits.
        let build = json!({"command": "make", "no_time_limit": true});
        assert!(!opens_while_waiting(&waiting("run_shell", "[no time limit] make", build)));
        assert!(!opens_while_waiting(&waiting("run_shell", "ls", json!({"command": "ls"}))));
        assert!(!opens_while_waiting(&waiting("list_jobs", "", Value::Null)));
        // An edit: the question says its file, the card what it writes.
        let edit = json!({"path": "a.rs", "old_string": "a", "new_string": "b"});
        assert!(opens_while_waiting(&waiting("edit_file", "a.rs", edit)));
        assert!(opens_while_waiting(&waiting("run_shell", "ls", json!({"command": "ls", "timeout": 5}))));
    }

    #[test]
    fn a_call_waiting_is_drawn_by_itself_only_until_its_question_is_in_the_thread() {
        let waits = Tool { status: "waiting".into(), done: false, ..ended("run_shell", "[no time limit] rm x") };
        let step = [ended("read_file", "a.rs"), waits.clone()];
        let line = [State::Done];
        let its = [("run_shell".to_string(), "rm x".to_string())];
        let another = [("run_shell".to_string(), "ls".to_string()), ("edit_file".to_string(), "rm x".to_string())];
        for m in [Mode::Collapsed, Mode::Expanded, Mode::Hidden] {
            assert!(group_draws(&step, Group::One(1), &line, true, m, None, &[]), "no question yet ({m:?})");
            assert!(!group_draws(&step, Group::One(1), &line, true, m, None, &its), "the question says it ({m:?})");
            // Another call's question (an earlier one of the step, answered) does not stand for it.
            assert!(group_draws(&step, Group::One(1), &line, true, m, None, &another), "not its question ({m:?})");
        }
        // Not a sub-agent's (its line opens it in the Tasks view), and not once it runs.
        let task = Tool { name: "task".into(), ..waits.clone() };
        assert!(!asked_for(&task, true, &its) && !asked_for(&Tool { status: "running".into(), ..waits }, true, &its));
    }

    #[test]
    fn a_call_says_where_it_stands_and_one_not_ended_in_a_turn_that_ended_was_interrupted() {
        let waiting = Tool { status: "waiting".into(), ok: true, ..Tool::default() };
        assert_eq!(state(&waiting, true), State::Waiting);
        assert_eq!(status(&waiting, State::Waiting, 0), "Waiting for you");
        assert_eq!(state(&waiting, false), State::Interrupted);
        // Read back with the result its turn's end gave it: the same.
        let cut = Tool { done: true, ok: false, status: "skipped".into(), ..Tool::default() };
        assert_eq!(status(&cut, state(&cut, true), 0), "Interrupted");
        let mut running = Tool { ok: true, ..Tool::default() };
        assert_eq!(status(&running, state(&running, true), 3), "Running · 3s");
        running.progress = Some(Progress { done: 2, total: 5, message: String::new() });
        assert_eq!(status(&running, State::Running, 3), "2 of 5 done");
        let denied = Tool { done: true, status: "denied".into(), ..Tool::default() };
        assert_eq!(status(&denied, state(&denied, true), 0), "Not allowed");
        let failed = Tool { done: true, status: "failed".into(), ..Tool::default() };
        assert_eq!(status(&failed, state(&failed, true), 0), "Failed");
        let command = Tool { name: "run_shell".into(), text: "Exit code 2\nboom".into(), ..failed };
        assert_eq!(status(&command, State::Failed, 0), "Exit code 2", "a command says the code it ended with");
        let read = Tool {
            text: "     1\ta\n     2\tb\n… 3 more lines: read on with offset 3.".into(),
            ms: 1400,
            ..call("read_file", json!({}))
        };
        assert_eq!(status(&read, state(&read, false), 0), "2 lines · 1.4s");
        assert_eq!(status(&call("plan", json!({})), State::Done, 0), "");
        assert_eq!((took(320), took(61_000)), ("320 ms".to_string(), "1m 1s".to_string()));
    }

    fn ended(name: &str, subject: &str) -> Tool {
        Tool { subject: subject.into(), ..call(name, json!({})) }
    }

    #[test]
    fn an_opened_call_says_who_decided_it_and_one_of_an_older_session_says_nothing() {
        let end = json!({"id": "c", "name": "run_shell", "subject": "npm test", "ok": true, "text": "ok",
                         "by": {"word": "allow-rule", "words": "your rule run_shell(npm test*)"}});
        let t = Tool::from_json(&end, true);
        assert_eq!(decided_by(&t).as_deref(), Some("Decided by: your rule run_shell(npm test*)"));
        // On the opened card alone: no line of the thread says it.
        assert_eq!(summary(&[&t], false, 0).text, "Ran npm test");
        for old in [json!({"id": "c", "name": "grep", "ok": true}), json!({"id": "c", "by": "mode"})] {
            assert_eq!(decided_by(&Tool::from_json(&old, true)), None);
        }
    }

    #[test]
    fn a_steps_calls_are_one_line_and_one_that_waits_or_a_task_is_drawn_by_itself() {
        let mut tools: Vec<Tool> =
            ["read_file", "read_file", "grep", "read_file", "run_shell"].iter().map(|n| call(n, json!({}))).collect();
        assert_eq!(groups(&tools, false, false), [Group::Line]);
        // A call that runs stays in the line (it says so, live), so the line is not split and made again as calls end.
        tools[4].done = false;
        assert_eq!(groups(&tools, true, false), [Group::Line]);
        // One that waits for the person is drawn by itself, in every mode; a sub-agent's has its own line.
        tools[4].status = "waiting".into();
        tools[2].name = "task".into();
        assert_eq!(groups(&tools, true, false), [Group::Line, Group::One(2), Group::One(4)]);
        tools[3].name = "task".into();
        assert_eq!(groups(&tools, true, false), [Group::Line, Group::Crew { start: 2, len: 2 }, Group::One(4)]);
        // A step whose calls join the line before it has no line of its own, and still draws the call that waits.
        assert_eq!(groups(&tools, true, true), [Group::Crew { start: 2, len: 2 }, Group::One(4)]);
        // Its turn ended: the call that waited was interrupted, and is one of the line.
        assert_eq!(groups(&tools, false, false), [Group::Line, Group::Crew { start: 2, len: 2 }]);
    }

    #[test]
    fn a_line_says_its_calls_in_the_webs_words_with_those_that_failed_and_the_one_running() {
        let mut calls = vec![
            ended("run_shell", "cargo build"),
            ended("read_file", "a.rs"),
            ended("read_file", "b.rs"),
            ended("run_shell", "cargo test"),
            Tool { arguments: json!({"path": "src/cart.rs"}), ..ended("edit_file", "src/cart.rs") },
            ended("grep", "total"),
            ended("plan", "A plan"),
        ];
        let all = |c: &[Tool]| summary(&c.iter().collect::<Vec<_>>(), true, 12);
        let s = all(&calls);
        assert_eq!(s.text, "Ran 2 commands, read 2 files, edited cart.rs, searched 1 time, 1 other call");
        assert_eq!((s.tail.as_str(), s.live), ("", None));
        calls[3] =
            Tool { ok: false, status: "failed".into(), text: "Exit code 101\nfailed".into(), ..calls[3].clone() };
        calls.push(Tool { status: "denied".into(), ok: false, ..ended("run_shell", "rm -rf /") });
        calls.push(Tool { done: true, ok: false, status: "skipped".into(), ..ended("read_file", "c.rs") });
        assert_eq!(all(&calls).tail, "1 failed · 1 not allowed · 1 interrupted");
        // Three files edited or more: counted.
        calls.extend(["x.rs", "y.rs"].map(|p| Tool { arguments: json!({"path": p}), ..ended("write_file", p) }));
        assert!(all(&calls).text.contains("edited 3 files"), "{}", all(&calls).text);
        // A call running: the line says it live, how long it has run, and how many run.
        calls[0].done = false;
        assert_eq!(all(&calls).live.as_deref(), Some("Running cargo build · 12s"));
        calls[1].done = false;
        assert_eq!(all(&calls).live.as_deref(), Some("Running cargo build · 12s · 2 running"));
        // The turn ended: they were interrupted, nothing is live.
        let after = summary(&calls.iter().collect::<Vec<_>>(), false, 0);
        assert_eq!((after.live, after.tail.as_str()), (None, "1 failed · 1 not allowed · 3 interrupted"));
    }

    #[test]
    fn one_call_reads_as_its_own_line() {
        // What it did, then where it stands (drawn whole, what it did cut first), as one in the web's words.
        let one = |t: Tool, running: bool| {
            let s = summary(&[&t], running, 12);
            assert_eq!(line_parts(&t, state(&t, running), 12), (s.text.clone(), s.tail.clone()));
            let whole = if s.tail.is_empty() { s.text.clone() } else { format!("{} · {}", s.text, s.tail) };
            Summary { text: whole, ..s }
        };
        let mut test = Tool { ms: 12_400, ..ended("run_shell", "cargo test") };
        assert_eq!(summary(&[&test], false, 0).tail, "12.4s");
        assert_eq!(one(test.clone(), false).text, "Ran cargo test · 12.4s");
        test.ok = false;
        test.text = "Exit code 1\nthread 'a' panicked".into();
        assert_eq!(one(test.clone(), false).text, "Ran cargo test · exit 1 · 12.4s");
        test.text = "Stopped after 600 s (its limit).".into();
        assert_eq!(one(test.clone(), false).text, "Ran cargo test · Failed · 12.4s");
        let read = Tool { text: "     1\ta\n     2\tb\n".into(), ms: 1400, ..ended("read_file", "src/a.rs") };
        assert_eq!(one(read, false).text, "Read src/a.rs · 2 lines · 1.4s");
        let denied = Tool { status: "denied".into(), ok: false, ..ended("run_shell", "make") };
        assert_eq!(one(denied, false).text, "Run make · Not allowed");
        let running = Tool { done: false, ..ended("run_shell", "cargo test") };
        assert_eq!(
            summary(&[&running], true, 12),
            Summary { live: Some("Running cargo test · 12s".into()), ..Summary::default() }
        );
        assert_eq!(one(running, false).text, "Run cargo test · Interrupted");
        assert_eq!(one(ended("plan", "A plan"), false).text, "Plan: A plan");
        // No name the model calls a tool by reaches the person.
        assert_eq!(["run_shell", "web_search", "propose_commits"].map(title), ["Run", "Web search", "Propose commits"]);
        assert_eq!(title("mcp__graph__change_impact"), "Change impact (graph)");
        assert_eq!((hidden_line(1), hidden_line(3)), ("1 tool call".to_string(), "3 tool calls".to_string()));
    }

    #[test]
    fn failed_and_denied_calls_are_pinned_and_interrupted_ones_are_only_counted() {
        let calls = [
            ended("read_file", "a.rs"),
            Tool { ok: false, status: "failed".into(), ..ended("run_shell", "make") },
            Tool { ok: false, status: "denied".into(), ..ended("run_shell", "rm x") },
            Tool { ok: false, status: "skipped".into(), ..ended("run_shell", "sleep 9") },
            Tool { done: false, ..ended("run_shell", "cargo test") },
        ];
        let all: Vec<&Tool> = calls.iter().collect();
        assert_eq!(pinned(&all, true), [1, 2]);
        // The call still running when the turn stopped was interrupted: counted, not pinned.
        assert_eq!(pinned(&all, false), [1, 2]);
        assert_eq!(pinned_under(&all, false, true), [1, 2], "a line of many, drawn");
        // A line of one failed call says so itself while drawn; hidden, its card is pinned.
        let one = [&calls[1]];
        assert_eq!((pinned_under(&one, false, true), pinned_under(&one, false, false)), (vec![], vec![0]));
    }

    #[test]
    fn a_line_shows_by_the_mode_and_the_persons_choice_and_a_call_that_waits_shows_in_every_mode() {
        assert_eq!(Mode::of(&json!("hidden")), Mode::Hidden);
        assert_eq!(Mode::of(&json!("expanded")), Mode::Expanded);
        assert_eq!((Mode::of(&json!("folded")), Mode::of(&Value::Null)), (Mode::Collapsed, Mode::Collapsed));
        assert_eq!(shows(Mode::Collapsed, None), (true, false));
        assert_eq!(shows(Mode::Collapsed, Some(true)), (true, true));
        assert_eq!(shows(Mode::Expanded, None), (true, true));
        assert_eq!(shows(Mode::Expanded, Some(false)), (true, false));
        assert_eq!(shows(Mode::Hidden, None), (false, false));
        assert_eq!(shows(Mode::Hidden, Some(true)), (true, true), "shown in chat from the Commands list");
        // Hidden or not, a call that waits for the person is a group of its own, never in a line.
        let waiting = Tool { status: "waiting".into(), ..ended("run_shell", "rm -rf build") };
        let step = [ended("read_file", "a.rs"), Tool { done: false, ..waiting }];
        assert_eq!(groups(&step, true, false), [Group::Line, Group::One(1)]);
        assert!(!in_line(&step[1], true));
    }

    #[test]
    fn hidden_a_sub_agents_line_is_drawn_only_when_a_call_of_it_failed_was_not_allowed_or_waits() {
        let task = |status: &str, done: bool, ok: bool| Tool { status: status.into(), done, ok, ..ended("task", "x") };
        let cases = [
            ("done", task("done", true, true), false),
            ("running", task("running", false, true), false),
            ("interrupted", task("skipped", true, false), false),
            ("failed", task("failed", true, false), true),
            ("denied", task("denied", true, false), true),
            ("waiting", task("waiting", false, true), true),
        ];
        for (what, t, shown) in cases {
            let one = [ended("read_file", "a.rs"), t.clone()];
            assert_eq!(group_shown(&one, Group::One(1), true, Mode::Hidden, None), shown, "one {what}");
            let crew = [task("done", true, true), t];
            assert_eq!(group_shown(&crew, Group::Crew { start: 0, len: 2 }, true, Mode::Hidden, None), shown, "{what}");
            // Drawn in the other modes, and once the step was shown in chat.
            for (m, open) in [(Mode::Collapsed, None), (Mode::Expanded, None), (Mode::Hidden, Some(true))] {
                assert!(group_shown(&one, Group::One(1), true, m, open), "one {what} {m:?}");
                assert!(group_shown(&crew, Group::Crew { start: 0, len: 2 }, true, m, open), "{what} {m:?}");
            }
        }
        // A call that waits (not a sub-agent's) is drawn in every mode.
        let waits = [Tool { status: "waiting".into(), done: false, ..ended("run_shell", "rm x") }];
        assert!(group_shown(&waits, Group::One(0), true, Mode::Hidden, None));
    }

    /// Whether a step of one call draws anything, decided as its views decide it (`group_draws` for each group).
    fn step_draws(t: &Tool, mode: Mode, open: Option<bool>) -> bool {
        let tools = std::slice::from_ref(t);
        let line: Vec<State> = tools.iter().filter(|t| in_line(t, true)).map(|t| state(t, true)).collect();
        groups(tools, true, false).into_iter().any(|g| group_draws(tools, g, &line, true, mode, open, &[]))
    }

    #[test]
    fn what_a_step_draws_in_each_mode_by_where_its_call_stands_for_a_sub_agent_and_any_other_call() {
        let with = |name: &str, status: &str, done: bool, ok: bool| Tool {
            status: status.into(),
            done,
            ok,
            ..ended(name, "x")
        };
        // Where it stands, and whether it is drawn hidden: a call that waits, failed or was not allowed always is.
        let states = [
            ("waiting", false, true, true),
            ("failed", true, false, true),
            ("denied", true, false, true),
            ("skipped", true, false, false),
            ("running", false, true, false),
            ("done", true, true, false),
        ];
        for name in ["task", "run_shell"] {
            for (status, done, ok, hidden) in states {
                let t = with(name, status, done, ok);
                assert_eq!(step_draws(&t, Mode::Hidden, None), hidden, "{name} {status} hidden");
                assert!(step_draws(&t, Mode::Hidden, Some(true)), "{name} {status} hidden, shown in chat");
                for m in [Mode::Collapsed, Mode::Expanded] {
                    for open in [None, Some(false), Some(true)] {
                        assert!(step_draws(&t, m, open), "{name} {status} {m:?} {open:?}");
                    }
                }
            }
        }
        // A line closed hidden draws its failed call pinned; drawn, a line of one call says it itself.
        let failed = [with("run_shell", "failed", true, false)];
        assert_eq!(pinned_of(&[State::Failed], false), [0]);
        assert!(group_draws(&failed, Group::Line, &[State::Failed], true, Mode::Hidden, None, &[]));
        assert!(pinned_of(&[State::Failed], true).is_empty());
    }

    #[test]
    fn a_lines_facts_say_it_as_its_calls_do() {
        let calls = [
            ended("run_shell", "make"),
            Tool { arguments: json!({"path": "src/cart.rs"}), ..ended("edit_file", "src/cart.rs") },
            Tool { ok: false, status: "failed".into(), ..ended("run_shell", "make test") },
            Tool { done: false, ..ended("run_shell", "cargo test") },
        ];
        let facts: Vec<Fact> = calls.iter().map(|t| Fact::of(t, true)).collect();
        assert_eq!(facts[1].edited, "cart.rs");
        let s = summary(&calls.iter().collect::<Vec<_>>(), true, 3);
        assert_eq!(said_of(&facts, None), (s.text, s.tail));
        assert_eq!(live_of(&facts, Some(&calls[3]), 3), s.live);
        assert_eq!(s.live.as_deref(), Some("Running cargo test · 3s"));
        assert_eq!(pinned_of(&facts.iter().map(|f| f.state).collect::<Vec<_>>(), true), [2]);
        assert_eq!(live_of(&facts[..3], Some(&calls[0]), 3), None, "none runs");
    }

    #[test]
    fn steps_of_calls_only_join_the_line_before_them() {
        let step = |says: bool, calls: bool| Shape { step: true, says, calls, line: calls, passed: false };
        let other = Shape::default();
        let ask = Shape { passed: true, ..Shape::default() };
        // A request, a step with words and calls, two steps of calls only, a step with words, a compaction, a step
        // of calls only after it, a step of calls only after a step that made none, then a step of calls, the agent's
        // question and a step of calls only.
        let shapes = [
            other,
            step(true, true),
            step(false, true),
            step(false, true),
            step(true, true),
            other,
            step(false, true),
            step(true, false),
            step(false, true),
            step(false, false),
            step(true, true),
            ask,
            step(false, true),
        ];
        assert_eq!(
            leads(&shapes),
            [None, None, Some(1), Some(1), None, None, None, None, None, None, None, None, Some(10)],
            "a run of calls-only steps is one line; a request, a compaction or a step with no calls ends it, the \
             question (not kept in the thread read back) does not"
        );
        // A turn's first step that says nothing has no line before it.
        assert_eq!(leads(&[step(false, true), step(false, true)]), [None, Some(0)]);
        // A step whose calls are all sub-agents' has no line: a step of calls only after it leads its own.
        let crew = |says: bool| Shape { line: false, ..step(says, true) };
        assert_eq!(leads(&[other, crew(true), step(false, true), step(false, true)]), [None, None, None, Some(2)]);
        // One that joins a line passes it on: a step of calls only after it joins the same line.
        assert_eq!(leads(&[other, step(true, true), crew(false), step(false, true)]), [None, None, Some(1), Some(1)]);
    }

    #[test]
    fn a_line_has_a_chip_for_each_file_its_edits_changed() {
        let diff = |path: &str, added, removed| {
            Some(std::rc::Rc::new(crate::model::EditDiff { path: path.into(), added, removed, ..Default::default() }))
        };
        let calls = [
            Tool { diff: diff("src/cart.rs", 3, 1), ..ended("edit_file", "src/cart.rs") },
            ended("read_file", "src/a.rs"),
            Tool { diff: diff("src/cart.rs", 1, 0), ..ended("edit_file", "src/cart.rs") },
            Tool { diff: diff("b.rs", 2, 2), ok: false, ..ended("edit_file", "b.rs") },
        ];
        let words: Vec<String> = chips(&calls.iter().collect::<Vec<_>>()).iter().map(chip_words).collect();
        assert_eq!(words, ["cart.rs +4 \u{2212}1"], "one per file, a failed edit's none");
    }

    #[test]
    fn a_read_or_an_edit_has_a_chip_of_its_file_and_lines() {
        let read = call("read_file", json!({"path": "src/a.ts", "offset": 12, "limit": 3}));
        assert_eq!(Chip::of(&read).map(|c| c.text()), Some("src/a.ts:12-14".into()));
        let whole = call("read_file", json!({"path": "src/a.ts"}));
        assert_eq!(Chip::of(&whole).map(|c| c.text()), Some("src/a.ts".into()));
        let about = call("read_file", json!({"path": "a.log", "around": 1500, "limit": 4}));
        assert_eq!(Chip::of(&about).map(|c| c.text()), Some("a.log:1498-1501".into()));
        let end = call("read_file", json!({"path": "a.log", "tail": 20}));
        assert_eq!(Chip::of(&end).map(|c| c.text()), Some("a.log".into()));
        // Once read, the lines its result shows: the end of the file, or the lines about one moved back from it.
        let shown = "  2991\tx\n  2992\ty\n… lines 2991-2992 of 2992 shown";
        let end = Tool { text: shown.into(), ..call("read_file", json!({"path": "a.log", "tail": 20})) };
        assert_eq!(Chip::of(&end).map(|c| c.text()), Some("a.log:2991-2992".into()));
        let about = Tool { text: shown.into(), ..call("read_file", json!({"path": "a.log", "around": 2992})) };
        assert_eq!(Chip::of(&about).map(|c| c.text()), Some("a.log:2991-2992".into()));
        let wide = call("read_file", json!({"path": "a.log", "around": 5000, "limit": 9000}));
        assert_eq!(Chip::of(&wide).map(|c| c.text()), Some("a.log:4000-5999".into()), "2,000 lines at most");
        let past = Tool { ok: false, text: "a.log has 40 lines: line 90 is past its end".into(), ..wide };
        assert_eq!(Chip::of(&past).map(|c| c.text()), Some("a.log".into()));
        let mut edit = call("edit_file", json!({"path": "b.rs"}));
        let line = |op, old, new| crate::model::DiffLine { op, old, new, text: String::new() };
        edit.diff = Some(std::rc::Rc::new(crate::model::EditDiff {
            lines: vec![line(' ', 6, 6), line('-', 7, 0), line('+', 0, 7), line('+', 0, 8)],
            ..Default::default()
        }));
        assert_eq!(Chip::of(&edit).map(|c| c.text()), Some("b.rs:7-8".into()));
        assert_eq!(Chip::of(&call("grep", json!({"path": "x"}))), None);
    }

    #[test]
    fn arguments_are_listed_short_shown_as_code_long_and_the_rest_as_json() {
        let a = asked(&json!({"path": "a.rs", "replace_all": true, "new_string": "a\nb", "edits": [1]}));
        assert_eq!(a.short, [("path".into(), "a.rs".into()), ("replace_all".into(), "true".into())]);
        assert_eq!(a.code, [("new_string".to_string(), "a\nb".to_string())]);
        assert_eq!(a.rest.as_deref(), Some("{\n  \"edits\": [\n    1\n  ]\n}"));
        assert_eq!(asked(&Value::Null), Asked::default());
    }

    #[test]
    fn a_result_is_shown_by_what_it_holds() {
        let found = call("grep", json!({})).clone();
        let found = Tool { text: "src/a.rs:12: let x = 1;\nsrc/b.rs:3: x".into(), ..found };
        let Shown::Locations(l) = shown(&found) else { panic!("locations") };
        assert_eq!(l[0], Location { path: "src/a.rs".into(), line: 12, text: "let x = 1;".into() });
        assert_eq!(count(&found).as_deref(), Some("2 results"));
        let read = Tool { text: "    12\tfn a() {}\n".into(), ..call("read_file", json!({"path": "x.rs"})) };
        assert_eq!(shown(&read), Shown::File { text: "fn a() {}\n".into(), lang: "rs".into(), first: 12 });
        let rows =
            Tool { text: r#"[{"name": "b", "n": 10}, {"name": "a", "n": 9}]"#.into(), ..call("mcp__x", json!({})) };
        let Shown::Table(t) = shown(&rows) else { panic!("a table") };
        assert_eq!(t.columns, ["name", "n"]);
        assert_eq!(sorted(&t.rows, 1, false)[0], ["a", "9"]);
        assert_eq!(sorted(&t.rows, 0, true)[0], ["b", "10"]);
        assert!(matches!(shown(&call("run_shell", json!({}))), Shown::Console(_)));
        assert_eq!(shown(&Tool { text: "plain".into(), ..call("plan", json!({})) }), Shown::Raw("plain".into()));
        assert_eq!(main_argument(&call("x", json!({"query": "find me"}))), "find me");
        // A command of several lines is told by its first on the one line of the head.
        let mut many = call("run_shell", json!({}));
        many.subject = "mkdir -p out && python3 - <<'PY'\nprint(1)\nPY".into();
        assert_eq!(main_argument(&many), "mkdir -p out && python3 - <<'PY' …");
    }
}
