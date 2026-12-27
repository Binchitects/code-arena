//! Code mode: the model calls its tools by writing code that runs them, instead of one call at a time.
//!
//! `run_code` runs Python in the chat's own interpreter, kept from one call to the next as a notebook keeps its
//! kernel (variables, imports and loaded data stay), the project's virtual environment when it has one, in the
//! working directory and the session's sandbox. In it, `import arena` calls the session's tools as functions
//! (`arena.local.read_file`, `arena.<server>.<tool>`); each call is checked as a direct one is (the hooks, the
//! mode, the kept rules, the question), at most [`MOST_CALLS`] in one run, and only what the program prints comes
//! back to the model, with the value of its last line, its error and the plots it saved.
//!
//! A run is safe unless it asks to be full (`safe: false`; `tools.codeSafe` sets the default): its own interpreter
//! then reaches no network, writes only in the session's scratch folder, reads the project but none of the person's
//! secrets, calls no tools, and is held to limits ([`SafeCode`], [`ca_tools::sandbox::Safe`]). On Linux that is
//! bubblewrap, so a safe run may be said "always" to and runs unasked in auto-edit and plan mode; on macOS it is
//! `sandbox-exec`, not yet tried against attacks, and on Windows a Job Object's limits only: there it asks as a full
//! run does.
//!
//! How the model is given its tools is the [`ToolMode`]: one by one (direct), the servers' tools only as code
//! (code), or both. It is the person's `tools.mode` setting, else Arena's word for the model, else both.
//!
//! The interpreter talks on its own stdin and stdout: what a program prints comes as it is, and a line that begins
//! with the interpreter's mark is a message, a call of a tool (answered by a JSON line on its stdin) or the end of
//! the run.

use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use ca_llm::ToolDef;
use ca_pty::contain::Limits;
use ca_tools::{Context, Kind, Output, Tool, untrusted};
pub(crate) use ca_workspace::plain;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout};
use tokio::time::Instant;

use crate::turn::{Agent, Call, Events};

/// The tool's name.
pub const RUN_CODE: &str = "run_code";

/// How a safe run's subject begins, as the question shows it and the policy reads it.
pub const SAFE_MARK: &str = "[safe] ";

/// How a full run's subject begins: always, so that no program, whatever it begins with, reads as a safe one.
pub const FULL_MARK: &str = "[full] ";

/// A `run_code` subject past its mark: `(fresh) ` and the program. A kept rule's pattern is matched against it too,
/// so that `run_code((fresh)*)` holds for safe and full runs alike.
pub fn without_mark(subject: &str) -> &str {
    subject.strip_prefix(SAFE_MARK).or_else(|| subject.strip_prefix(FULL_MARK)).unwrap_or(subject)
}

/// A `run_code` subject's program, past its mark and `(fresh) `: what a kept rule's pattern is matched against too,
/// so that `run_code(import os*)` holds for safe and full runs alike.
pub fn code_of(subject: &str) -> &str {
    let s = without_mark(subject);
    s.strip_prefix("(fresh) ").unwrap_or(s)
}

/// How a kept rule's pattern reads a `run_code` subject's mark, by what it says before its first `*` (past a
/// `(fresh) `). An allow rule's pattern that names a whole mark (`[safe] *`, `[full]*`) is matched against the
/// subject whole only, never against what follows the mark, which may begin with either; one whose fixed start is
/// only the start of a mark (`[`, `[f`, `[saf`) is matched against the program, as a pattern that says nothing of a
/// mark is, but passes no program that begins with a mark itself: so `run_code([f*)`, written for
/// `[f(x) for x in y]`, still passes it and never `[full] import os`, and `run_code([s*)` never `[full] [safe] …`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkLed {
    /// It says nothing of a mark.
    No,
    /// It begins with a whole mark.
    Whole,
    /// It begins with a mark's start only.
    Partly,
}

/// How `pattern` reads a `run_code` subject's mark (see [`MarkLed`]).
pub fn mark_led(pattern: &str) -> MarkLed {
    let fixed = pattern.split('*').next().unwrap_or("");
    let fixed = fixed.strip_prefix("(fresh) ").unwrap_or(fixed);
    let marks = [SAFE_MARK, FULL_MARK].map(str::trim_end);
    if marks.iter().any(|m| fixed.starts_with(m)) {
        MarkLed::Whole
    } else if fixed.starts_with('[') && marks.iter().any(|m| m.starts_with(fixed)) {
        MarkLed::Partly
    } else {
        MarkLed::No
    }
}

/// Whether `program` begins with a mark, `[safe]` or `[full]` (valid Python: `[safe] if 0 else 0`), with or without
/// its space.
pub fn begins_with_a_mark(program: &str) -> bool {
    [SAFE_MARK, FULL_MARK].iter().any(|m| program.starts_with(m.trim_end()))
}

/// Whether a call's run is safe: unless it says `safe: false` (the person's default is put in first, by
/// [`Tool::given`]).
pub fn is_safe(args: &Value) -> bool {
    args["safe"] != Value::Bool(false)
}

/// Why a call of `tool` cannot run here at all, said before the person is asked: a safe run where there is no
/// sandbox to contain it (Linux without bubblewrap). `None` for every other call.
pub fn cannot_run(tool: &str, args: &Value) -> Option<String> {
    if tool != RUN_CODE || !is_safe(args) || cfg!(not(any(target_os = "linux", target_os = "macos"))) {
        return None;
    }
    safe_sandbox().err().map(|why| no_sandbox(&why))
}

/// The safe sandbox, as a safe run finds it ([`ca_tools::sandbox::find_safe`]); in a test, none where
/// [`no_sandbox_here`] says so.
fn safe_sandbox() -> Result<(ca_tools::sandbox::Kind, bool), String> {
    #[cfg(test)]
    if let Some(why) = NO_SANDBOX.with(|n| n.borrow().clone()) {
        return Err(why);
    }
    ca_tools::sandbox::find_safe()
}

#[cfg(test)]
thread_local! {
    /// Why there is no safe sandbox, on this thread, as a test says.
    static NO_SANDBOX: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// In a test: on this thread, a safe run finds no sandbox, for `why` (whatever this machine has), until the guard
/// is dropped. So the refusal is tested where a sandbox can be made too.
#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
pub(crate) fn no_sandbox_here(why: &str) -> impl Drop {
    struct Back;
    impl Drop for Back {
        fn drop(&mut self) {
            NO_SANDBOX.with(|n| *n.borrow_mut() = None);
        }
    }
    NO_SANDBOX.with(|n| *n.borrow_mut() = Some(why.to_string()));
    Back
}

/// Whether a kept `run_code` result is a safe run's: its last line is the one Code Arena puts last on a safe run's
/// result (a program's own output is never last: a run's status follows it). For a call read back whose arguments
/// do not say (see [`RunCode::subject`]).
pub fn ran_safe(result: &str) -> bool {
    result
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .is_some_and(|l| l.starts_with("[safe: ") || l.starts_with("[safe on Windows: "))
}

/// The most calls of the session's tools one program makes.
pub const MOST_CALLS: usize = 100;

/// The most characters of a run's output the model reads.
pub const MOST_CHARS: usize = 30_000;

/// Code Arena's own tools' group, as [`Tool::group`] names it.
pub(crate) const OWN: &str = "Code Arena's own";

/// The tools a program may not call: those that run code themselves, wait on or stop commands, hand work on to a
/// sub-agent, ask the person (a program has a time limit, a person none; a picture of the screen, which a program could
/// not see, asks each time), or load tools into the requests.
const NOT_FROM_CODE: &[&str] = &[
    RUN_CODE,
    "command_output",
    "stop_command",
    "task",
    "run_steps",
    "goal_check",
    "ask_person",
    "load_tools",
    ca_tools::screen::NAME,
];

/// How the model is given its tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToolMode {
    /// One call at a time: no `run_code`.
    Direct,
    /// The servers' tools only as functions of a `run_code` program; Code Arena's own stay direct.
    Code,
    /// Every tool directly, and `run_code` too.
    #[default]
    Both,
}

impl ToolMode {
    /// Every mode, in the menu's order.
    pub const ALL: [ToolMode; 3] = [ToolMode::Direct, ToolMode::Code, ToolMode::Both];

    pub fn parse(word: &str) -> Option<ToolMode> {
        match word {
            "direct" => Some(ToolMode::Direct),
            "code" => Some(ToolMode::Code),
            "both" => Some(ToolMode::Both),
            _ => None,
        }
    }

    /// Its word, as `tools.mode` and the driver's messages say it.
    pub fn name(self) -> &'static str {
        match self {
            ToolMode::Direct => "direct",
            ToolMode::Code => "code",
            ToolMode::Both => "both",
        }
    }

    /// The mode in force: the person's choice, else Arena's word for the model, else both.
    pub fn of(chosen: Option<&str>, arena: Option<&str>) -> ToolMode {
        chosen.and_then(ToolMode::parse).or_else(|| arena.and_then(ToolMode::parse)).unwrap_or_default()
    }
}

/// A tool a program calls in place of the model in code mode: a server's (or the Arena project's), not Code
/// Arena's own.
pub fn programmed(t: &dyn Tool) -> bool {
    t.group() != OWN
}

/// Whether a program may call it.
pub fn callable(t: &dyn Tool) -> bool {
    !NOT_FROM_CODE.contains(&t.def().name.as_str())
}

/// The tools sent whole in this mode, from those the session has: all but `run_code` when direct; as code, all but
/// the servers' tools (only when `run_code` is there to call them), its description naming them as functions.
pub fn offered(mode: ToolMode, tools: &[Arc<dyn Tool>], deferred: &[Arc<dyn Tool>]) -> Vec<ToolDef> {
    let has_code = tools.iter().any(|t| t.def().name == RUN_CODE);
    match mode {
        ToolMode::Direct => tools.iter().map(|t| t.def()).filter(|d| d.name != RUN_CODE).collect(),
        ToolMode::Code if has_code => {
            let in_code: Vec<&Arc<dyn Tool>> =
                tools.iter().chain(deferred).filter(|t| programmed(t.as_ref()) && callable(t.as_ref())).collect();
            tools
                .iter()
                .filter(|t| !programmed(t.as_ref()))
                .map(|t| {
                    let mut d = t.def();
                    if d.name == RUN_CODE && !in_code.is_empty() {
                        d.description.push_str("\n\n");
                        d.description.push_str(&in_code_note(&in_code));
                    }
                    d
                })
                .collect()
        }
        _ => tools.iter().map(|t| t.def()).collect(),
    }
}

/// The listed tools `load_tools` loads for the model to call: as code, Code Arena's own only (a program calls the
/// servers' as they are); `load_tools` is offered while there is one.
pub fn loadable<'a>(mode: ToolMode, tools: &[Arc<dyn Tool>], deferred: &'a [Arc<dyn Tool>]) -> Vec<&'a Arc<dyn Tool>> {
    let as_code = mode == ToolMode::Code && tools.iter().any(|t| t.def().name == RUN_CODE);
    deferred.iter().filter(|t| !(as_code && programmed(t.as_ref()))).collect()
}

/// The servers' tools as a program calls them: each with its parameters (the required ones first) and the first
/// line of what it does.
fn in_code_note(tools: &[&Arc<dyn Tool>]) -> String {
    let lines: Vec<String> = tools
        .iter()
        .map(|t| {
            let d = t.def();
            let about = d.description.lines().next().unwrap_or("");
            let about = if about.chars().count() > 140 {
                format!("{}…", about.chars().take(140).collect::<String>())
            } else {
                about.to_string()
            };
            let args: Vec<String> = parameters(&d.parameters)
                .into_iter()
                .map(|(p, required)| if required { p } else { format!("{p}=…") })
                .collect();
            format!("- {}({}): {about}", python_name(&t.group(), &d.name), args.join(", "))
        })
        .collect();
    format!(
        "The servers' tools are functions to call from a full run_code program (safe: false), not one by one: write the program, call them with keyword arguments, and print what you need (help(...) in it tells one's parameters in full). The files, search, git and shell tools stay as they are. They are:\n{}",
        lines.join("\n")
    )
}

/// A schema's parameters, the required ones first: each with whether it is required.
fn parameters(schema: &Value) -> Vec<(String, bool)> {
    let required: Vec<&str> =
        schema["required"].as_array().map(|r| r.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let mut all: Vec<(String, bool)> = schema["properties"]
        .as_object()
        .map(|p| p.keys().map(|k| (k.clone(), required.contains(&k.as_str()))).collect())
        .unwrap_or_default();
    all.sort_by_key(|(_, r)| !r);
    all
}

/// Python's keywords: a name that is one gets a `_` after it.
const KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del",
    "elif", "else", "except", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "nonlocal",
    "not", "or", "pass", "raise", "return", "try", "while", "with", "yield",
];

/// A name as a Python identifier: what is not a letter, digit or `_` becomes `_`.
fn identifier(name: &str) -> String {
    let clean: String = name.chars().map(|c| if c.is_alphanumeric() || c == '_' { c } else { '_' }).collect();
    let clean = clean.trim_matches('_');
    let clean = if clean.is_empty() {
        "tool".to_string()
    } else if clean.starts_with(|c: char| c.is_ascii_digit()) {
        format!("_{clean}")
    } else {
        clean.to_string()
    };
    if KEYWORDS.contains(&clean.as_str()) { format!("{clean}_") } else { clean }
}

/// A tool's group as the arena module names it: `local` for Code Arena's own; a name the module has for its own
/// (`tools`, `call`, `ToolError`) gets a `_` after it.
fn group_name(group: &str) -> String {
    if group == OWN {
        return "local".into();
    }
    let g = identifier(group);
    if matches!(g.as_str(), "tools" | "call" | "ToolError" | "local") { format!("{g}_") } else { g }
}

/// A function as a program calls it: `arena.<group>.<function>`.
pub fn python_name(group: &str, function: &str) -> String {
    format!("arena.{}.{}", group_name(group), identifier(function))
}

/// What the interpreter is told of the tools a program may call, for the arena module.
fn listing(tools: &[Arc<dyn Tool>]) -> Value {
    Value::Array(
        tools
            .iter()
            .map(|t| {
                let d = t.def();
                json!({
                    "name": d.name,
                    "group": group_name(&t.group()),
                    "function": identifier(&d.name),
                    "call": python_name(&t.group(), &d.name),
                    "description": d.description,
                    "parameters": d.parameters,
                })
            })
            .collect(),
    )
}

/// The tool itself, as the model is given it. It runs only within a turn, which answers the calls its programs
/// make ([`Agent::run_code`]).
pub struct RunCode {
    /// Whether a call is safe unless it says otherwise (`tools.codeSafe`): shared with the session's [`SafeCode`],
    /// so a change of the setting holds from the next call.
    pub safe: Arc<AtomicBool>,
    /// A safe run's limits, as the settings hold them now: shared with the session's [`SafeCode`] too.
    pub limits: Arc<RwLock<Limits>>,
}

impl Default for RunCode {
    fn default() -> Self {
        RunCode { safe: Arc::new(AtomicBool::new(true)), limits: Arc::default() }
    }
}

/// What the tool's description says of safe mode on this system.
fn safe_note() -> &'static str {
    if cfg!(windows) {
        "On Windows a safe run is only limited (memory, CPU time, processes): it is not isolated, it can read and write the person's files and reach the network, and it asks first as a full run does."
    } else if cfg!(target_os = "macos") {
        "On macOS it is sandbox-exec, and it asks first as a full run does (memory is not limited there: the CPU time and the time limit bound it)."
    } else {
        "On Linux it is bubblewrap: where bubblewrap is not installed a safe run is refused, and says how to install it."
    }
}

#[async_trait::async_trait]
impl Tool for RunCode {
    fn def(&self) -> ToolDef {
        let default = if self.safe.load(Ordering::Relaxed) { "safe" } else { "full" };
        let limits = limits_text(&self.limits.read().map(|l| *l).unwrap_or_default());
        ToolDef {
            name: RUN_CODE.into(),
            description: format!(
                "Run Python in this chat's own interpreter, as a notebook does: variables, imports and data stay from one call to the next (fresh: true starts anew; safe and full runs each have their own). It is the project's .venv when it has one. What it prints comes back, with a last expression's value, an error with its line, and the plots it makes (matplotlib).\n\nA safe run (safe: true; here a call is {default} unless it says) reaches no network, writes only in this session's scratch folder (its working folder, home and temporary folder), reads the project read-only and the interpreter's files but nothing else of the person's, calls no tools, and is held to at most {limits}, its scratch folder to {scratch} MiB. {} Use it to compute and explore data.\n\nA full run (safe: false) asks the person first. It runs in the working directory and the session's sandbox, and `import arena` calls this session's tools as functions: arena.tools.search(\"words\") lists them, help(...) tells one's parameters, each call (keyword arguments) returns the tool's result (a dict or list when JSON) or raises arena.ToolError. Each is checked as a direct call is; at most {MOST_CALLS} in one run. Ask for a full run only to write the project, reach the network, or make many tool calls whose results you only filter or join. Print only what you need.",
                safe_note(),
                scratch = SCRATCH_MOST / (1024 * 1024),
            ),
            parameters: json!({
                "type": "object",
                "properties": {
                    "code": {"type": "string", "description": "The code to run; print() what you need, or end with the expression to show."},
                    "safe": {"type": "boolean", "description": format!("true: a safe run (no network, writes only in the scratch folder, no tools); false: a full run, which asks first. Default here: {}.", default == "safe")},
                    "fresh": {"type": "boolean", "description": "Start a new interpreter first: what the earlier calls made is gone."},
                    "timeout_seconds": {"type": "integer", "description": "Stop it after this long (default 120, at most 600): the interpreter is stopped, and its variables with it."}
                },
                "required": ["code"]
            }),
        }
    }

    fn kind(&self) -> Kind {
        Kind::Shell
    }

    /// The person's default put in: the question, the hooks (before and after a hook changes the call) and the
    /// policy see whether it runs safe.
    fn given(&self, mut args: Value) -> Value {
        if let Some(o) = args.as_object_mut()
            && !o.get("safe").is_some_and(Value::is_boolean)
        {
            o.insert("safe".into(), Value::Bool(self.safe.load(Ordering::Relaxed)));
        }
        args
    }

    /// `[safe] `, `[full] ` and the program. Only arguments that say which (the person's default put in, as every
    /// live call's are) are given a mark: a call read back without it (one kept before safe runs were) has none.
    fn subject(&self, args: &Value) -> String {
        let code = args["code"].as_str().unwrap_or("");
        let mark = match args["safe"] {
            Value::Bool(true) => SAFE_MARK,
            Value::Bool(false) => FULL_MARK,
            _ => "",
        };
        let fresh = if args["fresh"] == true { "(fresh) " } else { "" };
        format!("{mark}{fresh}{code}")
    }

    async fn run(&self, _args: Value, _ctx: &Context) -> Output {
        Output::error("run_code runs only within a turn, which answers the tools its program calls.")
    }
}

/// The program in the interpreter: it reads each run's code (and the tools it may call) from its own copy of
/// stdin, runs it, and says the run's end on a line that begins with its mark.
const RUNNER: &str = r#"
import ast, json, linecache, os, sys, traceback, types, warnings

requests = os.fdopen(os.dup(0), "r", encoding="utf-8")
null = os.open(os.devnull, os.O_RDONLY)
os.dup2(null, 0)
sys.stdin = open(os.devnull, encoding="utf-8")
os.dup2(1, 2)
# A printed line ends with a newline alone on every system (Windows' would end with CR LF).
try:
    sys.stdout.reconfigure(newline="\n")
except Exception:
    pass
sys.stderr = sys.stdout
MARK = os.environ.pop("ARENA_MARK")
PLOTS = os.environ.get("ARENA_PLOTS")
# A safe run's process limit, set here inside its sandbox's own user namespace, where it counts only its processes
# (set before, it would count all the person's); hard as well as soft, so the program cannot raise it.
PROCESSES = os.environ.pop("ARENA_PROCESSES", None)
# A safe run has no `arena` to import: it calls no tools (and one it forges is refused).
SAFE = os.environ.pop("ARENA_SAFE", None)
if PROCESSES:
    import resource
    resource.setrlimit(resource.RLIMIT_NPROC, (int(PROCESSES), int(PROCESSES)))
warnings.filterwarnings("ignore", message=".*non-interactive.*")
scope = {"__name__": "__main__", "__builtins__": __builtins__}
sys.path.insert(0, os.getcwd())
# A safe run works in its scratch folder: the project's own modules are still imported, read-only.
if os.environ.get("ARENA_PROJECT"):
    sys.path.insert(1, os.environ["ARENA_PROJECT"])
cell = 0


def say(message):
    try:
        sys.stdout.flush()
    except Exception:
        pass
    os.write(1, ("\n" + MARK + json.dumps(message) + "\n").encode("utf-8"))


class ToolError(Exception):
    """A call of a tool that was refused, or that failed: its words say why."""


def call(name, **args):
    """Calls one of the session's tools by its name, with its arguments."""
    say({"call": name, "args": args})
    line = requests.readline()
    if not line:
        raise SystemExit(1)
    answer = json.loads(line)
    if not answer.get("ok"):
        raise ToolError(answer.get("error") or "refused")
    result = answer.get("result", "")
    try:
        return json.loads(result)
    except ValueError:
        return result


def function(tool):
    schema = tool.get("parameters") or {}
    props = schema.get("properties") or {}
    required = [p for p in schema.get("required") or [] if p in props]
    order = required + [p for p in props if p not in required]

    def run(*given, **args):
        if len(given) > len(order):
            raise TypeError(f"{tool['call']} takes at most {len(order)} arguments by place")
        for key, value in zip(order, given):
            if key in args:
                raise TypeError(f"{tool['call']} was given {key} twice")
            args[key] = value
        return call(tool["name"], **args)

    lines = []
    for p in order:
        about = props.get(p) or {}
        said = about.get("description") or about.get("type") or ""
        lines.append(f"  {p}{'' if p in required else ' (optional)'}: {said}")
    run.__name__ = tool["function"]
    run.__qualname__ = tool["call"]
    run.__doc__ = (tool.get("description") or "") + ("\n\nParameters:\n" + "\n".join(lines) if lines else "")
    return run


def build(tools):
    arena = types.ModuleType("arena", "This session's tools as functions: arena.tools.search(\"words\") lists them.")
    arena.ToolError = ToolError
    arena.call = call
    for tool in tools:
        group = getattr(arena, tool["group"], None)
        if group is None:
            group = types.SimpleNamespace()
            setattr(arena, tool["group"], group)
        setattr(group, tool["function"], function(tool))

    def search(words=""):
        """The tools whose name or description has every one of these words (none: every tool)."""
        wanted = words.lower().split()
        found = []
        for tool in tools:
            text = (tool["call"] + " " + (tool.get("description") or "")).lower()
            if all(w in text for w in wanted):
                found.append({"call": tool["call"], "about": (tool.get("description") or "").split("\n")[0][:140]})
        return found

    arena.tools = types.SimpleNamespace(search=search)
    sys.modules["arena"] = arena


def plots():
    plt = sys.modules.get("matplotlib.pyplot")
    if plt is None or not PLOTS:
        return []
    saved = []
    for num in plt.get_fignums():
        os.makedirs(PLOTS, exist_ok=True)
        path = os.path.join(PLOTS, f"plot-{os.getpid()}-{cell}-{num}.png")
        plt.figure(num).savefig(path, dpi=100, bbox_inches="tight")
        saved.append(path)
    plt.close("all")
    return saved


for request in requests:
    asked = json.loads(request)
    if "code" not in asked:
        continue
    if not SAFE:
        build(asked.get("tools") or [])
    code = asked["code"]
    cell += 1
    name = f"<call {cell}>"
    linecache.cache[name] = (len(code), None, code.splitlines(True), name)
    ok, code_exit = True, None
    try:
        tree = ast.parse(code, name, "exec")
        last = tree.body.pop() if tree.body and isinstance(tree.body[-1], ast.Expr) else None
        exec(compile(tree, name, "exec"), scope)
        if last is not None:
            value = eval(compile(ast.Expression(last.value), name, "eval"), scope)
            if value is not None:
                scope["_"] = value
                print(repr(value))
    except SystemExit as e:
        code_exit = e.code if isinstance(e.code, int) else (0 if e.code is None else 1)
        ok = code_exit == 0
    except SyntaxError as e:
        ok = False
        traceback.print_exception(type(e), e, None)
    except BaseException as e:
        ok = False
        tb = e.__traceback__
        while tb is not None and not tb.tb_frame.f_code.co_filename.startswith("<call "):
            tb = tb.tb_next
        traceback.print_exception(type(e), e, tb)
    try:
        saved = plots()
    except Exception as e:
        saved = []
        print(f"(the plot could not be saved: {e})")
    say({"done": True, "ok": ok, "exit": code_exit, "plots": saved})
"#;

/// The Python a run starts: the project's virtual environment when it has one, else the system's.
pub fn python(root: &std::path::Path) -> String {
    let inside = if cfg!(windows) { ["Scripts", "python.exe"] } else { ["bin", "python"] };
    for dir in [root.join(".venv"), root.join("venv"), root.join("env")] {
        let p = dir.join(inside[0]).join(inside[1]);
        if p.is_file() && dir.join("pyvenv.cfg").is_file() {
            return p.to_string_lossy().into_owned();
        }
    }
    if cfg!(windows) { "python".into() } else { "python3".into() }
}

/// What a run gave.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ran {
    pub output: String,
    pub ok: bool,
    /// The code `sys.exit` gave: the interpreter goes on.
    pub exit: Option<i64>,
    /// The plots it saved (files).
    pub plots: Vec<String>,
    /// The interpreter ended with it: the next run starts a new one.
    pub ended: bool,
    pub timed_out: bool,
}

/// What the interpreter said next.
#[derive(Debug, PartialEq)]
pub enum Step {
    /// A program calls a tool: answer it with [`Kernel::answer`].
    Call {
        name: String,
        args: Value,
    },
    /// A program called a tool with arguments past [`MESSAGE_MOST`]: answer it with an error.
    TooLong,
    Done(Ran),
}

/// Output kept up to a bound, and how much more there was.
#[derive(Debug, Default)]
pub struct Bounded {
    text: String,
    /// The characters kept, counted as they come.
    kept: usize,
    most: usize,
    more: usize,
    /// Its secrets are hidden: one that the bound cuts too, whose end the whole result no longer shows.
    hides: bool,
    /// The program was stopped: what it printed may end within a secret.
    stopped: bool,
}

impl Bounded {
    pub fn new(most: usize) -> Bounded {
        Bounded { text: String::new(), kept: 0, most, more: 0, hides: false, stopped: false }
    }

    pub fn hiding(self, hides: bool) -> Bounded {
        Bounded { hides, ..self }
    }

    pub fn push(&mut self, s: &str) {
        let room = self.most.saturating_sub(self.kept);
        let n = s.chars().count();
        if n <= room {
            self.text.push_str(s);
            self.kept += n;
        } else {
            self.text.extend(s.chars().take(room));
            self.kept += room;
            self.more += n - room;
        }
    }

    pub fn text(&self) -> String {
        let mut t = self.text.trim_end().to_string();
        if self.hides && (self.more > 0 || self.stopped) {
            t = ca_tools::secrets::hide_cut(&t).into_owned();
        }
        if self.more > 0 { format!("{t}\n… ({} more characters, cut)", self.more) } else { t }
    }
}

/// The variables a safe run is given of this process's: what names the system, the language and the terminal.
/// Every other is left out, keys and tokens with them; on Windows what Python needs to start besides.
const SAFE_VARS: &[&str] = &[
    "LANG",
    "LANGUAGE",
    "TZ",
    "TERM",
    "SYSTEMROOT",
    "WINDIR",
    "COMSPEC",
    "PATHEXT",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
    "OS",
];

/// Words in a variable's name that say it holds a secret: such a variable is never given to a safe run.
const SECRET_WORDS: &[&str] =
    &["KEY", "TOKEN", "SECRET", "PASSW", "CREDENTIAL", "AUTH", "COOKIE", "SESSION", "PRIVATE"];

/// Whether a variable's name says it holds a secret.
fn secret_like(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    SECRET_WORDS.iter().any(|w| n.contains(w))
}

/// A safe run's variables, from this process's (`parent`): only [`SAFE_VARS`] and the locale's `LC_*` (and
/// Windows' `PATH`), none that looks like a key; its home, temporary folder and matplotlib's in the scratch folder;
/// the system's programs on its `PATH` (with the virtual environment's first, `venv`); BLAS kept to a few threads
/// within its memory.
fn safe_env(
    parent: impl IntoIterator<Item = (String, String)>,
    scratch: &Path,
    venv: Option<&Path>,
) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = parent
        .into_iter()
        .filter(|(k, _)| {
            let up = k.to_ascii_uppercase();
            (SAFE_VARS.contains(&up.as_str()) || up.starts_with("LC_") || (cfg!(windows) && up == "PATH"))
                && !secret_like(k)
        })
        .collect();
    let s = |p: &Path| p.display().to_string();
    let mut path: Vec<String> =
        venv.iter().map(|v| s(&v.join(if cfg!(windows) { "Scripts" } else { "bin" }))).collect();
    if cfg!(windows) {
        if let Some(i) = env.iter().position(|(k, _)| k.eq_ignore_ascii_case("PATH")) {
            path.push(env.remove(i).1);
        }
    } else {
        path.extend(["/usr/local/sbin", "/usr/local/bin", "/usr/sbin", "/usr/bin", "/sbin", "/bin"].map(String::from));
        if cfg!(target_os = "macos") {
            path.push("/opt/homebrew/bin".into());
        }
    }
    let sep = if cfg!(windows) { ";" } else { ":" };
    let tmp = s(&scratch.join("tmp"));
    env.extend([
        ("PATH".to_string(), path.join(sep)),
        ("HOME".into(), s(scratch)),
        ("USERPROFILE".into(), s(scratch)),
        ("TMPDIR".into(), tmp.clone()),
        ("TEMP".into(), tmp.clone()),
        ("TMP".into(), tmp),
        ("MPLCONFIGDIR".into(), s(&scratch.join(".matplotlib"))),
        ("MPLBACKEND".into(), "Agg".into()),
        ("PYTHONIOENCODING".into(), "utf-8".into()),
        ("OMP_NUM_THREADS".into(), "4".into()),
        ("OPENBLAS_NUM_THREADS".into(), "4".into()),
        ("MKL_NUM_THREADS".into(), "4".into()),
    ]);
    if let Some(v) = venv {
        env.push(("VIRTUAL_ENV".into(), s(v)));
    }
    env
}

/// Where a program named without a folder (`python3`) is, on this process's `PATH`.
fn on_path(name: &str) -> Option<PathBuf> {
    let p = Path::new(name);
    if p.is_absolute() {
        return Some(p.to_path_buf());
    }
    let ends: &[&str] = if cfg!(windows) { &["", ".exe"] } else { &[""] };
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|d| d.is_absolute())
        .flat_map(|d| ends.iter().map(move |e| d.join(format!("{name}{e}"))))
        .find(|c| c.is_file())
}

/// What an interpreter reads besides the system's folders: its own installation (where its program really is, a
/// folder up), and for a virtual environment the environment itself and the Python it was made from (each `home`
/// its `pyvenv.cfg` names, a folder up). These are named by the project's files, so each is taken only where it is
/// a real Python installation away from the person's secrets ([`ca_tools::sandbox::python_folder`]: `hidden` is
/// what the sandbox hides). A folder the system's already are is left out.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn interpreter_folders(py: &Path, home: Option<&Path>, hidden: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut add = |p: PathBuf| {
        let system = ["/usr", "/bin", "/sbin", "/lib", "/lib64", "/etc"].iter().any(|s| p.starts_with(s));
        if !system && !out.contains(&p) && ca_tools::sandbox::python_folder(&p, home, hidden) {
            out.push(p);
        }
    };
    if let Some(prefix) = std::fs::canonicalize(py).ok().and_then(|r| r.parent()?.parent().map(Path::to_path_buf)) {
        add(prefix);
    }
    if let Some(venv) = py.parent().and_then(Path::parent).filter(|v| v.join("pyvenv.cfg").is_file()) {
        if let Ok(real) = std::fs::canonicalize(venv) {
            add(real);
        }
        let cfg = std::fs::read_to_string(venv.join("pyvenv.cfg")).unwrap_or_default();
        for line in cfg.lines() {
            if let Some((k, v)) = line.split_once('=')
                && k.trim() == "home"
                && Path::new(v.trim()).is_absolute()
                && let Some(base) = std::fs::canonicalize(v.trim()).ok().and_then(|h| h.parent().map(Path::to_path_buf))
            {
                add(base);
            }
        }
    }
    out
}

/// What a safe run is refused with where it cannot be contained.
fn no_sandbox(why: &str) -> String {
    let install = if cfg!(target_os = "macos") {
        "sandbox-exec ships with macOS: check /usr/bin/sandbox-exec"
    } else {
        "install bubblewrap 0.8 or newer (Debian, Ubuntu: sudo apt install bubblewrap; Fedora: sudo dnf install bubblewrap; Arch: sudo pacman -S bubblewrap; openSUSE: sudo zypper install bubblewrap), and where it is installed but cannot make a sandbox, allow unprivileged user namespaces; the next safe run looks again"
    };
    format!(
        "A safe run needs a sandbox, and there is none here: {why}. Nothing was run. To run safely, {install}. Or run it in full (safe: false), which asks the person first."
    )
}

/// A safe interpreter's own: its scratch folder, shared memory folder and limits, kept by the session's
/// [`SafeCode`].
pub struct SafeStart<'a> {
    pub scratch: &'a Path,
    /// The most its scratch folder may hold, with what its processes hold open of files deleted from it: past it,
    /// the interpreter is stopped whole ([`Watch`]).
    pub most: u64,
    pub limits: &'a Limits,
    pub home: Option<&'a Path>,
    pub own: &'a [PathBuf],
    pub runtime_dir: Option<&'a Path>,
}

/// An interpreter ready to be started, and the arguments that does it with.
type Started = (tokio::process::Command, Vec<String>);

/// The chat's interpreter.
pub struct Kernel {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    /// What its sandbox or Python said before the runner took it over (why it did not start).
    stderr: Option<ChildStderr>,
    /// What it was started with, its sandbox's arguments among them.
    args: Vec<String>,
    mark: String,
    python: String,
    /// What stops it whole, shared with its watch.
    whole: Arc<Mutex<Whole>>,
    /// The most bytes one of the runner's messages may have ([`MESSAGE_MOST`]; a safe interpreter's, [`LINE_MOST`]).
    message_most: usize,
    /// A safe interpreter's watch on its scratch folder, for as long as it lives.
    watch: Option<Watch>,
    /// A program in it called a tool that gave text of strangers: what it prints from then on may be that text.
    outside: bool,
    /// The most bytes a line read from it held at once.
    #[cfg(test)]
    peak: usize,
}

/// What stops an interpreter whole: its process group while it can still be stopped (Unix: the interpreter leads
/// it; once the interpreter is waited for, its id may be another's), its Job Object (Windows: its limits, and every
/// process in it ended when it is dropped).
struct Whole {
    group: Option<u32>,
    #[cfg(windows)]
    job: Option<ca_pty::contain::Job>,
}

impl Whole {
    fn of(group: Option<u32>) -> Whole {
        Whole {
            group,
            #[cfg(windows)]
            job: None,
        }
    }

    fn stop(&mut self) {
        #[cfg(unix)]
        if let Some(g) = self.group.take() {
            ca_pty::contain::kill_group(g);
        }
        #[cfg(windows)]
        if let Some(j) = &self.job {
            j.kill();
        }
    }
}

/// The most bytes of a line a program prints that are held at once: a longer one is taken in pieces as it comes.
const LINE_MOST: usize = 1024 * 1024;

/// The most bytes of one of the runner's messages: a full run's call carries its arguments (a file written whole).
/// Past it the message is dropped, and a call is refused.
const MESSAGE_MOST: usize = 32 * 1024 * 1024;

/// The most plots one run names: past them, the rest are not kept.
const PLOTS_MOST: usize = 20;

/// What a read of the interpreter's output gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Got {
    /// A line, with its newline.
    Line,
    /// As many bytes as were asked for at most, and no newline yet.
    Full,
    /// The output's end (what came before it, if anything).
    End,
}

/// Why a read of the interpreter's output stopped short.
enum Short {
    TimedOut,
    Closed,
}

/// Reads into `buf` up to and with the next newline, or until it holds `most` bytes, or to the output's end: never
/// more than `most` held, however long the line.
async fn read_piece<R: tokio::io::AsyncBufRead + Unpin>(
    r: &mut R,
    buf: &mut Vec<u8>,
    most: usize,
) -> std::io::Result<Got> {
    loop {
        if buf.len() >= most {
            return Ok(Got::Full);
        }
        let (n, line) = {
            let ready = r.fill_buf().await?;
            if ready.is_empty() {
                return Ok(Got::End);
            }
            let take = &ready[..ready.len().min(most - buf.len())];
            match take.iter().position(|&b| b == b'\n') {
                Some(i) => {
                    buf.extend_from_slice(&take[..=i]);
                    (i + 1, true)
                }
                None => {
                    buf.extend_from_slice(take);
                    (take.len(), false)
                }
            }
        };
        r.consume(n);
        if line {
            return Ok(Got::Line);
        }
    }
}

/// How many bytes at the end of `b` begin a character not yet whole: they wait for the next piece.
fn unfinished(b: &[u8]) -> usize {
    for i in 1..=b.len().min(3) {
        let c = b[b.len() - i];
        if c & 0xC0 == 0x80 {
            continue;
        }
        let width = if c >= 0xF0 {
            4
        } else if c >= 0xE0 {
            3
        } else if c >= 0xC0 {
            2
        } else {
            1
        };
        return if width > i { i } else { 0 };
    }
    0
}

/// Why a safe interpreter's watch stopped it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Over {
    /// Its scratch folder, with what its processes held open of files deleted from it, held this many bytes: past
    /// its most.
    Grew(u64),
    /// One of its processes kept the watch from seeing what it holds open: it made itself undumpable
    /// (`prctl(PR_SET_DUMPABLE, 0)`, which a process it forks keeps until it runs another program), so its open
    /// files are not Code Arena's to read.
    Hid,
    /// A folder in its scratch folder could not be listed, or what it lists looked at: the run took away their
    /// permissions, or nested them deeper than a path can name, or every look at it failed [`UNSEEN_LOOKS`] times in
    /// a row (a run can make it so, swapping a folder for a link that loops), so what they hold could not be counted.
    Closed,
}

/// A safe interpreter's watch on its scratch folder, from its start to its end (between calls too, while threads or
/// processes it left go on): every [`SCRATCH_EVERY`], what the folder holds and what its processes hold open of
/// files deleted (or never named: `memfd`), added up; once past the most, or once a living process of it hides
/// what it holds open (whichever it is: one that hands what it holds to a child and ends is no other), the
/// interpreter is stopped whole. A look that fails for another reason than the run's ([`Unseen::Failed`]) is
/// skipped, [`UNSEEN_LOOKS`] of them in a row at most, though not for a process that hides what it holds
/// ([`looked_over`]). Its task ends with the interpreter.
struct Watch {
    task: tokio::task::JoinHandle<()>,
    /// Why it was stopped; `None` while it is not.
    over: Arc<Mutex<Option<Over>>>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Watch {
    /// The watch on `folder` (at most `most`) of the interpreter `whole` stops; none outside a runtime.
    fn start(folder: PathBuf, most: u64, whole: Arc<Mutex<Whole>>) -> Option<Watch> {
        let runtime = tokio::runtime::Handle::try_current().ok()?;
        let over = Arc::new(Mutex::new(None));
        let said = over.clone();
        let task = runtime.spawn(async move {
            let mut every = tokio::time::interval(SCRATCH_EVERY);
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut failed = 0;
            loop {
                every.tick().await;
                let (f, w) = (folder.clone(), whole.clone());
                let looked = tokio::task::spawn_blocking(move || {
                    let leader = w.lock().ok().and_then(|w| w.group);
                    let held = leader.map(held_deleted).unwrap_or_default();
                    (leader, folder_size(&f, most).map(|s| s.saturating_add(held.bytes)), held.hidden)
                })
                .await;
                let Ok((leader, size, hidden)) = looked else { continue };
                failed = if size == Err(Unseen::Failed) { failed + 1 } else { 0 };
                let Some(why) = looked_over(size, !hidden.is_empty(), failed, most) else { continue };
                if let Ok(mut w) = whole.lock() {
                    // Only the interpreter it looked at, not yet waited for: once it is, its id may be another's.
                    if w.group != leader {
                        return;
                    }
                    if let Ok(mut s) = said.lock() {
                        *s = Some(why);
                    }
                    w.stop();
                }
                return;
            }
        });
        Some(Watch { task, over })
    }
}

/// Why a watch's look stops the interpreter, if it does: what its scratch folder holds (`size`, with what is held
/// open of deleted files, or why it was not counted), whether a living process of it hides what it holds (`hid`),
/// and how many looks in a row, this one included, failed for another reason than the run's (`failed`). A look that
/// fails so still stops it for a process that hides what it holds.
fn looked_over(size: Result<u64, Unseen>, hid: bool, failed: u32, most: u64) -> Option<Over> {
    match size {
        Err(Unseen::Closed) => Some(Over::Closed),
        Ok(size) if size > most => Some(Over::Grew(size)),
        _ if hid => Some(Over::Hid),
        Err(Unseen::Failed) if failed >= UNSEEN_LOOKS => Some(Over::Closed),
        _ => None,
    }
}

/// What a safe interpreter's processes hold open of files no folder names any more ([`held_deleted`]).
#[derive(Debug, Default)]
struct Held {
    bytes: u64,
    /// The threads, living, whose open files could not be read: they made themselves undumpable.
    hidden: Vec<u32>,
}

/// What the processes under `leader` (a safe interpreter's sandbox, children of children: what leaves its process
/// group or is orphaned is still under it, in its own process namespace) hold open of files that no folder names any
/// more: a file deleted while open, or a `memfd`. Each file once, by its size. A process whose open files cannot be
/// read is looked at thread by thread: an ending one's cannot be read and soon hold nothing (it has let its memory
/// go, or is a zombie), a living one's are hidden from Code Arena (`hidden`). Linux only (nothing elsewhere).
#[cfg(target_os = "linux")]
fn held_deleted(leader: u32) -> Held {
    use std::io::ErrorKind;
    use std::os::unix::fs::MetadataExt;
    let mut todo = vec![leader];
    let mut seen: Vec<u32> = Vec::new();
    let mut files: std::collections::HashSet<(u64, u64)> = std::collections::HashSet::new();
    let mut held = Held::default();
    let mut count = |fds: std::fs::ReadDir, held: &mut Held| {
        for fd in fds.flatten() {
            if let Ok(m) = std::fs::metadata(fd.path())
                && m.is_file()
                && m.nlink() == 0
                && files.insert((m.dev(), m.ino()))
            {
                held.bytes = held.bytes.saturating_add(m.len());
            }
        }
    };
    // A thread that has let its memory go (a zombie, or one ending): its open files cannot be read, and soon none.
    // Its state says a zombie; one ending that is not one yet has no address space (its `stat`'s 23rd field, its
    // size, is 0), where a living one that hides what it holds has its own.
    let ended = |task: &Path| {
        std::fs::read_to_string(task.join("stat")).ok().is_none_or(|s| {
            let fields: Vec<&str> =
                s.rsplit_once(')').map(|(_, rest)| rest.split_whitespace().collect()).unwrap_or_default();
            let zombie = fields.first().is_none_or(|state| matches!(*state, "Z" | "X" | "x"));
            zombie || fields.get(20).is_none_or(|size| *size == "0")
        })
    };
    while let Some(pid) = todo.pop() {
        // A sandbox runs at most a few hundred (its process limit), and a pid is looked at once.
        if seen.contains(&pid) || seen.len() >= 4096 {
            continue;
        }
        seen.push(pid);
        let proc = PathBuf::from(format!("/proc/{pid}"));
        let tasks: Vec<PathBuf> =
            std::fs::read_dir(proc.join("task")).into_iter().flatten().flatten().map(|t| t.path()).collect();
        for t in &tasks {
            if let Ok(kids) = std::fs::read_to_string(t.join("children")) {
                todo.extend(kids.split_whitespace().filter_map(|k| k.parse::<u32>().ok()));
            }
        }
        match std::fs::read_dir(proc.join("fd")) {
            Ok(fds) => count(fds, &mut held),
            Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                for t in &tasks {
                    match std::fs::read_dir(t.join("fd")) {
                        Ok(fds) => count(fds, &mut held),
                        Err(e) if e.kind() == ErrorKind::PermissionDenied && !ended(t) => {
                            let tid = t.file_name().and_then(|n| n.to_str()).and_then(|n| n.parse::<u32>().ok());
                            held.hidden.extend(tid);
                        }
                        Err(_) => {}
                    }
                }
            }
            Err(_) => {}
        }
    }
    held
}

#[cfg(not(target_os = "linux"))]
fn held_deleted(_leader: u32) -> Held {
    Held::default()
}

impl Drop for Kernel {
    /// Stopped with all it started: on a time limit, the turn stopped (its future dropped), or the session ended.
    fn drop(&mut self) {
        self.stop();
    }
}

/// A new mark for the runner's messages.
fn new_mark() -> String {
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher
        .write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
    format!("\u{1}arena-{:016x}", hasher.finish())
}

/// A file holding a safe sandbox's seccomp filter, read from its start: no folder names it.
#[cfg(target_os = "linux")]
fn filter_file(bytes: &[u8]) -> std::io::Result<std::fs::File> {
    use std::io::{Seek, Write};
    let mut f = tempfile::tempfile()?;
    f.write_all(bytes)?;
    f.rewind()?;
    Ok(f)
}

impl Kernel {
    /// The interpreter as it is started: without the keys commands never get (`HIDDEN_VARS`), as any command, as the
    /// leader of its own process group.
    fn command(ctx: &Context, py: &str, mark: &str) -> Started {
        let (program, args) = ctx.command(py, &["-u".into(), "-c".into(), RUNNER.into()]);
        let mut cmd = tokio::process::Command::new(&program);
        cmd.args(&args)
            .current_dir(ctx.workspace.cwd())
            .env("ARENA_MARK", mark)
            .env("ARENA_PLOTS", ctx.workspace.root().join(".code-arena").join("plots"))
            .env("MPLBACKEND", "Agg")
            .env("PYTHONIOENCODING", "utf-8")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            // What its sandbox or Python says before the runner runs, which sends all that is said later to its output.
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        for v in ca_tools::HIDDEN_VARS {
            cmd.env_remove(v);
        }
        #[cfg(unix)]
        cmd.process_group(0);
        // Kept for later calls, it never runs as root, nor can what it runs gain root: a command that needs root is
        // run_shell's, which asks the person (a call of it from the program too).
        ca_tools::ordinary(cmd.as_std_mut());
        (cmd, args)
    }

    /// A safe interpreter as it is started: in the safe sandbox (Linux, macOS), isolated from the person's Python
    /// settings (`-I`), in its scratch folder with only [`safe_env`]'s variables, held to its limits and the leader
    /// of its own process group. `Err` says why it cannot be.
    fn safe_command(ctx: &Context, py: &str, mark: &str, s: &SafeStart) -> Result<Started, String> {
        // The sandbox first: where there is none, the refusal says so, whatever else is missing.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let (kind, sized) = safe_sandbox().map_err(|why| no_sandbox(&why))?;
        let exe = on_path(py)
            .ok_or_else(|| format!("Could not find {py}: install Python 3, or make the project's .venv."))?;
        let venv =
            exe.parent().and_then(Path::parent).filter(|v| v.join("pyvenv.cfg").is_file()).map(Path::to_path_buf);
        let args: Vec<String> = ["-I", "-B", "-X", "utf8", "-u", "-c", RUNNER].map(String::from).to_vec();
        let exe_s = exe.display().to_string();
        // Its seccomp filter (System V's IPC refused): a file bubblewrap reads it from, kept open in it alone.
        #[cfg(target_os = "linux")]
        let filter = match ca_tools::sandbox::ipc_filter() {
            Some(bytes) => Some(
                filter_file(&bytes)
                    .map_err(|e| format!("Could not make the safe sandbox's filter ({e}): nothing was run."))?,
            ),
            None => None,
        };
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let (program, args) = {
            let mut readable = ctx.workspace.allowed();
            // Never the home folder itself (an interpreter right in it, ~/bin/python3), nor what holds or lies in
            // what is hidden: the project's files name these folders.
            let hidden = ca_tools::sandbox::safe_hidden(s.home, s.own, s.runtime_dir);
            readable.extend(interpreter_folders(&exe, s.home, &hidden));
            // Its shared memory a tmpfs of its own, held to its size by the kernel (none where it cannot be sized).
            let shm = sized.then_some(SHM_MOST);
            let safe = ca_tools::sandbox::Safe::new(kind, s.scratch, shm, &readable, s.home, s.own, s.runtime_dir);
            #[cfg(target_os = "linux")]
            let safe = match &filter {
                Some(f) => safe.filtered(std::os::fd::AsRawFd::as_raw_fd(f)),
                None => safe,
            };
            safe.wrap(&exe_s, &args)
        };
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let (program, args) = (exe_s, args);
        let mut cmd = tokio::process::Command::new(&program);
        cmd.args(&args)
            .current_dir(s.scratch)
            .env_clear()
            .envs(safe_env(std::env::vars(), s.scratch, venv.as_deref()))
            .env("ARENA_MARK", mark)
            .env("ARENA_PLOTS", s.scratch.join("plots"))
            .env("ARENA_PROJECT", ctx.workspace.cwd())
            .env("ARENA_SAFE", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        #[cfg(target_os = "linux")]
        {
            // Inside bubblewrap's own user namespace, where it counts only the run's own processes.
            cmd.env("ARENA_PROCESSES", s.limits.processes.to_string());
            ca_pty::contain::limit(cmd.as_std_mut(), s.limits, None);
            if let Some(f) = filter {
                ca_pty::contain::keep_open(cmd.as_std_mut(), f);
            }
        }
        #[cfg(target_os = "macos")]
        {
            // macOS counts every process of the person's: theirs now, and the run's own allowance.
            let now = ca_pty::contain::processes_now().unwrap_or(0);
            ca_pty::contain::limit(cmd.as_std_mut(), s.limits, Some(now + s.limits.processes));
        }
        #[cfg(unix)]
        cmd.process_group(0);
        ca_tools::ordinary(cmd.as_std_mut());
        Ok((cmd, args))
    }

    fn spawned(mut child: Child, args: Vec<String>, mark: String, python: String) -> Result<Kernel, String> {
        let stdin = child.stdin.take().ok_or("the interpreter has no stdin")?;
        let stdout = BufReader::new(child.stdout.take().ok_or("the interpreter has no stdout")?);
        let stderr = child.stderr.take();
        let whole = Whole::of(child.id());
        Ok(Kernel {
            child,
            stdin,
            stdout,
            stderr,
            args,
            mark,
            python,
            whole: Arc::new(Mutex::new(whole)),
            message_most: MESSAGE_MOST,
            watch: None,
            outside: false,
            #[cfg(test)]
            peak: 0,
        })
    }

    /// Starts the interpreter in the working directory, in the session's sandbox.
    pub fn start(ctx: &Context) -> Result<Kernel, String> {
        let py = python(ctx.workspace.root());
        let mark = new_mark();
        let (mut cmd, args) = Self::command(ctx, &py, &mark);
        let child = cmd
            .spawn()
            .map_err(|e| format!("Could not start {py} ({e}): install Python 3, or make the project's .venv."))?;
        Self::spawned(child, args, mark, py)
    }

    /// Starts a safe interpreter in its scratch folder (see [`Kernel::safe_command`]).
    pub fn start_safe(ctx: &Context, s: &SafeStart) -> Result<Kernel, String> {
        let py = python(ctx.workspace.root());
        let mark = new_mark();
        // The folders it is given are folders, not links an earlier run put in their place: the scratch folder is
        // made where no run reaches, and those in it are made anew.
        if !std::fs::symlink_metadata(s.scratch).is_ok_and(|m| m.is_dir()) {
            return Err(format!("{} is not a folder: nothing was run.", s.scratch.display()));
        }
        for dir in [s.scratch.join("tmp"), s.scratch.join("plots")] {
            if std::fs::symlink_metadata(&dir).is_ok_and(|m| !m.is_dir()) {
                std::fs::remove_file(&dir).map_err(|e| format!("Could not remove {} ({e}).", dir.display()))?;
            }
            std::fs::create_dir_all(&dir).map_err(|e| format!("Could not make {} ({e}).", dir.display()))?;
        }
        #[cfg(windows)]
        let job = ca_pty::contain::Job::new(s.limits).map_err(|e| format!("Could not make a Job Object ({e})."))?;
        let (mut cmd, args) = Self::safe_command(ctx, &py, &mark, s)?;
        let child = cmd
            .spawn()
            .map_err(|e| format!("Could not start {py} ({e}): install Python 3, or make the project's .venv."))?;
        let mut k = Self::spawned(child, args, mark, py)?;
        // Its own messages are small: it calls no tools.
        k.message_most = LINE_MOST;
        // In its job before it is given a program: until then the runner only reads, and starts nothing.
        #[cfg(windows)]
        {
            if let Some(pid) = k.child.id() {
                job.assign(pid).map_err(|e| format!("Could not hold the interpreter to its limits ({e})."))?;
            }
            if let Ok(mut w) = k.whole.lock() {
                w.job = Some(job);
            }
        }
        k.watch = Watch::start(s.scratch.to_path_buf(), s.most, k.whole.clone());
        Ok(k)
    }

    /// The Python it runs.
    pub fn python(&self) -> &str {
        &self.python
    }

    /// Stops it and everything it started: its process group (while it is still known: an interpreter not yet
    /// waited for keeps its id from being anyone else's), its job on Windows, the interpreter itself.
    fn stop(&mut self) {
        if let Ok(mut w) = self.whole.lock() {
            w.stop();
        }
        let _ = self.child.start_kill();
    }

    /// Why its watch stopped it; `None` while it has not.
    pub fn over(&self) -> Option<Over> {
        self.watch.as_ref().and_then(|w| w.over.lock().ok().and_then(|o| *o))
    }

    /// Whether it still runs; its exit code when it has ended. Its process group is not stopped then: once the
    /// interpreter is waited for, its id may be another's (a safe run's sandbox ends what it left running anyway).
    pub fn ended(&mut self) -> Option<Option<i32>> {
        // Waited for and forgotten under one hold of its lock: its watch never stops a group by an id no longer its.
        let whole = self.whole.clone();
        let mut w = whole.lock().ok();
        let code = match self.child.try_wait() {
            Ok(Some(s)) => s.code(),
            Ok(None) => return None,
            Err(_) => None,
        };
        if let Some(w) = w.as_mut() {
            w.group = None;
        }
        drop(w);
        self.stop();
        Some(code)
    }

    /// Whether it never ran, by all it `said`: its sandbox could not be made for a socket that went just then
    /// ([`never_ran`](ca_tools::sandbox::never_ran)). How it ended is not asked: it was stopped once it said no more.
    fn never_ran(&self, said: &str) -> bool {
        ca_tools::sandbox::never_ran(&self.args, Some(1), said)
    }

    /// What its sandbox or Python said before it ended (why it did not start), cut short.
    async fn said(&mut self) -> String {
        let Some(e) = self.stderr.as_mut() else { return String::new() };
        let mut bytes = Vec::new();
        let _ = tokio::time::timeout(Duration::from_millis(500), e.take(4096).read_to_end(&mut bytes)).await;
        String::from_utf8_lossy(&bytes).trim().to_string()
    }

    /// Gives it a program to run, with the tools it may call.
    pub async fn begin(&mut self, code: &str, tools: &Value) -> std::io::Result<()> {
        self.line(&json!({"code": code, "tools": tools})).await
    }

    /// Answers the call a program made.
    pub async fn answer(&mut self, answer: &Value) -> std::io::Result<()> {
        self.line(answer).await
    }

    async fn line(&mut self, v: &Value) -> std::io::Result<()> {
        let mut text = v.to_string();
        text.push('\n');
        self.stdin.write_all(text.as_bytes()).await?;
        self.stdin.flush().await
    }

    /// Reads what the program prints into `out` until it calls a tool or its run ends (or `until` comes: the
    /// interpreter is stopped then). A line is held to [`LINE_MOST`] bytes: past it, what it prints is taken in
    /// pieces as it comes, so that a program that never ends a line costs Code Arena no more memory than that.
    pub async fn next(&mut self, until: Instant, out: &mut Bounded) -> Step {
        // The line before a message is the runner's own (it begins each on a new line): an empty one is not the
        // program's.
        let mut blank = false;
        loop {
            // Bytes, not text: a command the program runs may print what is not UTF-8.
            let mut bytes = Vec::new();
            let got = match self.piece(until, &mut bytes, LINE_MOST).await {
                Ok(Got::End) if bytes.is_empty() => return self.short(Short::Closed, out, blank).await,
                Ok(g) => g,
                Err(why) => return self.short(why, out, blank).await,
            };
            if got == Got::Full && bytes.starts_with(self.mark.as_bytes()) {
                // A message longer than a line (a full run's call with long arguments), to its own most.
                match self.piece(until, &mut bytes, self.message_most).await {
                    Ok(Got::Full) => {
                        // Past it: dropped to its end. A call is refused, since its program waits on the answer.
                        let call = bytes[self.mark.len()..].starts_with(b"{\"call\"");
                        drop(bytes);
                        if let Err(why) = self.skip_line(until).await {
                            return self.short(why, out, blank).await;
                        }
                        if call {
                            return Step::TooLong;
                        }
                        continue;
                    }
                    Ok(_) => {}
                    Err(why) => return self.short(why, out, blank).await,
                }
            } else if got == Got::Full {
                // Output longer than a line: given to `out` piece by piece (which keeps what fits), a character cut
                // between two pieces kept for the next.
                if blank {
                    out.push("\n");
                    blank = false;
                }
                let mut got = got;
                loop {
                    let cut = bytes.len() - if got == Got::Full { unfinished(&bytes) } else { 0 };
                    out.push(&String::from_utf8_lossy(&bytes[..cut]));
                    bytes.drain(..cut);
                    if got != Got::Full {
                        break;
                    }
                    got = match self.piece(until, &mut bytes, LINE_MOST).await {
                        Ok(g) => g,
                        Err(why) => return self.short(why, out, false).await,
                    };
                }
                continue;
            }
            let line = String::from_utf8_lossy(&bytes).into_owned();
            if let Some(said) = line.strip_prefix(&self.mark) {
                let v: Value = serde_json::from_str(said.trim()).unwrap_or(Value::Null);
                if let Some(name) = v["call"].as_str() {
                    return Step::Call { name: name.to_string(), args: v["args"].clone() };
                }
                if v["done"] == true {
                    return Step::Done(Ran {
                        output: out.text(),
                        ok: v["ok"] == true,
                        exit: v["exit"].as_i64(),
                        // A run names at most a few: the message can be forged.
                        plots: v["plots"]
                            .as_array()
                            .map(|p| p.iter().filter_map(Value::as_str).take(PLOTS_MOST).map(str::to_string).collect())
                            .unwrap_or_default(),
                        ended: false,
                        timed_out: false,
                    });
                }
                continue;
            }
            if blank {
                out.push("\n");
            }
            blank = line == "\n";
            if !blank {
                out.push(&line);
            }
        }
    }

    /// Reads a piece of its output into `buf` ([`read_piece`]), within `until`.
    async fn piece(&mut self, until: Instant, buf: &mut Vec<u8>, most: usize) -> Result<Got, Short> {
        let read = tokio::time::timeout_at(until, read_piece(&mut self.stdout, buf, most)).await;
        #[cfg(test)]
        {
            self.peak = self.peak.max(buf.capacity());
        }
        match read {
            Err(_) => Err(Short::TimedOut),
            Ok(Err(_)) => Err(Short::Closed),
            Ok(Ok(got)) => Ok(got),
        }
    }

    /// Reads past the rest of a line, holding none of it.
    async fn skip_line(&mut self, until: Instant) -> Result<(), Short> {
        let mut buf = Vec::new();
        loop {
            buf.clear();
            if self.piece(until, &mut buf, LINE_MOST).await? != Got::Full {
                return Ok(());
            }
        }
    }

    /// The run's end when its output stopped short: on its time limit, or closed (the interpreter ended, or closed
    /// it; what it started goes with it).
    async fn short(&mut self, why: Short, out: &mut Bounded, blank: bool) -> Step {
        self.stop();
        if let Short::TimedOut = why {
            out.stopped = true;
            return Step::Done(Ran { output: out.text(), ended: true, timed_out: true, ..Ran::default() });
        }
        if blank {
            out.push("\n");
        }
        let said = self.said().await;
        if !said.is_empty() {
            out.push(&format!("\n{said}"));
        }
        Step::Done(Ran { output: out.text(), ended: true, ..Ran::default() })
    }
}

/// The session's safe runs: their own interpreter, their scratch folder (made at the first, removed with the
/// session), their limits, and what their sandbox hides besides the secrets it knows.
pub struct SafeCode {
    /// Whether a call is safe unless it says otherwise (`tools.codeSafe`): the tool reads it ([`SafeCode::tool`]).
    pub default: Arc<AtomicBool>,
    /// Their limits (each only ever lowered by the settings); a new interpreter starts with them, and the tool's
    /// description names them.
    pub limits: Arc<RwLock<Limits>>,
    /// The person's home folder, whose secrets stay hidden.
    pub home: Option<PathBuf>,
    /// Code Arena's own folders (its settings and data): hidden.
    pub own: Vec<PathBuf>,
    /// The person's runtime folder (`XDG_RUNTIME_DIR`): hidden.
    pub runtime_dir: Option<PathBuf>,
    /// Where the session's scratch folder is made, on disk (Code Arena's data folder); the system's temporary folder
    /// when none is given.
    pub place: Option<PathBuf>,
    /// The most its scratch folder may hold ([`SCRATCH_MOST`]).
    pub most: u64,
    /// What its runs' plots kept in the project weigh together: at most [`SESSION_PLOTS_BYTES`].
    plots_kept: u64,
    kernel: Option<Kernel>,
    /// The session's own folder, which no run sees: the scratch folder (`work`) in it, and its lock. After the
    /// interpreter (fields are dropped in order), so that it is stopped before the folder is removed (what it left
    /// may still be ending then: the removal follows no link it puts in place).
    folder: Option<Removed>,
    /// The lock that says the folder is this session's, held while it lives (a folder no session holds is swept).
    #[cfg(unix)]
    _lock: Option<std::fs::File>,
}

impl Default for SafeCode {
    fn default() -> Self {
        SafeCode {
            default: Arc::new(AtomicBool::new(true)),
            limits: Arc::default(),
            home: dirs::home_dir(),
            own: vec![],
            runtime_dir: None,
            place: None,
            most: SCRATCH_MOST,
            plots_kept: 0,
            kernel: None,
            folder: None,
            #[cfg(unix)]
            _lock: None,
        }
    }
}

/// How the folders of the sessions' safe runs begin.
const SAFE_PREFIX: &str = "code-arena-safe-";

impl SafeCode {
    /// The `run_code` tool, its default and limits this one's.
    pub fn tool(&self) -> RunCode {
        RunCode { safe: self.default.clone(), limits: self.limits.clone() }
    }

    /// The limits a new interpreter starts with.
    pub fn limits(&self) -> Limits {
        self.limits.read().map(|l| *l).unwrap_or_default()
    }

    /// The session's own folder, made at the first safe run (the person's alone, and locked as this session's),
    /// where it really is. Those that sessions left behind beside it are swept then, off this call.
    fn folder(&mut self) -> Result<PathBuf, String> {
        if self.folder.is_none() {
            let made = |e: std::io::Error| format!("Could not make a scratch folder for safe runs ({e}).");
            let mut b = tempfile::Builder::new();
            b.prefix(SAFE_PREFIX);
            // The person's alone, whatever folder it is made in.
            #[cfg(unix)]
            b.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
            let d = match &self.place {
                Some(place) => {
                    std::fs::create_dir_all(place).map_err(made)?;
                    b.tempdir_in(place)
                }
                None => b.tempdir(),
            }
            .map_err(made)?;
            std::fs::create_dir(d.path().join("work")).map_err(made)?;
            #[cfg(unix)]
            {
                self._lock = Some(lock_folder(d.path()).map_err(made)?);
                if let (Some(place), Ok(rt)) = (self.place.clone(), tokio::runtime::Handle::try_current()) {
                    rt.spawn_blocking(move || sweep(&place));
                }
            }
            self.folder = Some(Removed(d));
        }
        let d = self.folder.as_ref().map(|d| d.0.path().to_path_buf()).unwrap_or_default();
        Ok(std::fs::canonicalize(&d).map(plain).unwrap_or(d))
    }

    /// Why its watch stopped the kept interpreter, if it did.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn kept_over(&self) -> Option<Over> {
        self.kernel.as_ref().and_then(Kernel::over)
    }

    /// The scratch folder, made at the first safe run: the only one a safe run writes, and sees of the session's
    /// own folder.
    pub fn scratch(&mut self) -> Result<PathBuf, String> {
        Ok(self.folder()?.join("work"))
    }
}

/// Locks a session's new safe-run folder as its own: its `lock` file, locked before it has that name (so that a
/// sweep never finds it unlocked), held while the session lives.
#[cfg(unix)]
fn lock_folder(dir: &Path) -> std::io::Result<std::fs::File> {
    let new = dir.join("lock.new");
    let f = std::fs::OpenOptions::new().write(true).create_new(true).open(&new)?;
    if !ca_pty::contain::try_lock(&f) {
        return Err(std::io::Error::other("its lock is held"));
    }
    std::fs::rename(&new, dir.join("lock"))?;
    Ok(f)
}

/// Removes the safe-run folders in `place` that sessions left behind: those whose lock no session holds (it ended
/// without removing its folder: a crash, or a stop by a signal, which skips what removes it). One with no lock yet
/// is left while it is new (a session is making it), and removed once it is a day old (an older Code Arena's).
#[cfg(unix)]
pub fn sweep(place: &Path) {
    for e in std::fs::read_dir(place).into_iter().flatten().flatten() {
        let dir = e.path();
        let ours = e.file_name().to_string_lossy().starts_with(SAFE_PREFIX);
        let Ok(m) = std::fs::symlink_metadata(&dir) else { continue };
        if !ours || !m.is_dir() {
            continue;
        }
        let gone = match std::fs::File::open(dir.join("lock")) {
            Ok(f) => ca_pty::contain::try_lock(&f),
            Err(_) => m.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age.as_secs() > 24 * 3600),
        };
        if gone {
            clear(&dir, true);
        }
    }
}

/// A session's own folder, removed with the session, however deep and whatever its runs closed in it ([`clear`]).
struct Removed(tempfile::TempDir);

impl Drop for Removed {
    fn drop(&mut self) {
        clear(self.0.path(), true);
    }
}

/// Removes what is in `dir`, and `dir` itself where `itself` is set: the folders in it given back to their owner
/// where a run took their permissions away, however deep, never following a link a process of the run may still put
/// in a folder's place ([`ca_pty::contain::clear`]). Whether all of it is gone.
#[cfg(unix)]
fn clear(dir: &Path, itself: bool) -> bool {
    ca_pty::contain::clear(dir, itself)
}

/// Removes what is in `dir`, and `dir` itself where `itself` is set, its links not followed. Whether all of it is
/// gone.
#[cfg(not(unix))]
fn clear(dir: &Path, itself: bool) -> bool {
    let gone = |r: std::io::Result<()>| {
        r.or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }).is_ok()
    };
    if itself {
        return gone(std::fs::remove_dir_all(dir));
    }
    let mut all = true;
    for e in std::fs::read_dir(dir).into_iter().flatten() {
        let Ok(e) = e else {
            all = false;
            continue;
        };
        let p = e.path();
        all &= gone(match std::fs::symlink_metadata(&p) {
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(&p),
            _ => std::fs::remove_file(&p),
        });
    }
    all
}

/// The most a safe run's scratch folder may hold, with what its processes hold open of files deleted from it: an
/// interpreter that grows them past it is stopped whole, and the folder emptied.
pub const SCRATCH_MOST: u64 = 1024 * 1024 * 1024;

/// The most a safe run's shared memory (`/dev/shm`, a tmpfs of its own on Linux) may hold.
pub const SHM_MOST: u64 = 256 * 1024 * 1024;

/// How often the scratch folder's size is looked at while a safe interpreter lives.
const SCRATCH_EVERY: Duration = Duration::from_millis(500);

/// How many looks in a row at a scratch folder may fail ([`Unseen::Failed`]) before the interpreter is stopped as
/// for a folder closed to Code Arena: a run that makes every look fail is not left uncounted.
const UNSEEN_LOOKS: u32 = 20;

/// Why what a scratch folder holds was not counted ([`folder_size`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unseen {
    /// A folder in it could not be listed, or what it lists looked at: a run took away their permissions, or nested
    /// them deeper than a path can name. Looked at again, it is the same.
    Closed,
    /// Something else kept this look from counting it (Code Arena itself short of descriptors, say): the next look
    /// counts it.
    Failed,
}

/// Why `e` kept a look at a scratch folder from counting it: nothing where what was looked at is gone meanwhile (a
/// run removes its own files as it goes), or something else is in its place (a file where a folder was).
fn unseen(e: &std::io::Error) -> Option<Unseen> {
    use std::io::ErrorKind;
    match e.kind() {
        ErrorKind::NotFound | ErrorKind::NotADirectory => None,
        ErrorKind::PermissionDenied | ErrorKind::InvalidFilename => Some(Unseen::Closed),
        _ => Some(Unseen::Failed),
    }
}

/// What a folder holds, its links not followed: each file's size and a block for every entry (so that many empty
/// files count too); once past `most`, what was counted so far. What is gone meanwhile counts nothing; otherwise
/// why it could not be counted ([`unseen`]).
fn folder_size(dir: &Path, most: u64) -> Result<u64, Unseen> {
    let mut total = 0u64;
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        let entries = match std::fs::read_dir(&d) {
            Ok(entries) => entries,
            Err(e) => match unseen(&e) {
                None => continue,
                Some(why) => return Err(why),
            },
        };
        for e in entries {
            let m = match e.and_then(|e| std::fs::symlink_metadata(e.path()).map(|m| (e.path(), m))) {
                Ok(m) => m,
                Err(e) => match unseen(&e) {
                    None => continue,
                    Some(why) => return Err(why),
                },
            };
            total = total.saturating_add(4096);
            if m.1.is_dir() {
                todo.push(m.0);
            } else {
                total = total.saturating_add(m.1.len());
            }
            if total > most {
                return Ok(total);
            }
        }
    }
    Ok(total)
}

/// Empties a scratch folder: what is in it goes, its links not followed, folders a run closed opened up first
/// ([`clear`]). Whether it is empty.
fn empty(dir: &Path) -> bool {
    clear(dir, false)
}

/// What became of a scratch folder [`empty`] was called on, as a run's result says it.
fn emptied_or_not(emptied: bool) -> &'static str {
    if emptied { "the folder emptied" } else { "the folder emptied as far as it could be (the rest is tried again)" }
}

/// The most a safe run's plot may weigh to be kept in the project.
const PLOT_MOST: u64 = 20 * 1024 * 1024;

/// The most a safe run's plots may weigh together.
const PLOTS_BYTES: u64 = 100 * 1024 * 1024;

/// The most a session's safe runs' plots may weigh together: past it, none is kept, and the result says so.
const SESSION_PLOTS_BYTES: u64 = 500 * 1024 * 1024;

/// Why a plot is not kept: there is no room left for it.
const PAST_ROOM: &str = "past what the plots may weigh together";

/// A safe run's plots kept in the project's `plots` folder ([`keep_plot`]): at most [`PLOTS_MOST`] of them, `room`
/// bytes together ([`PLOTS_BYTES`] at most), each file once however often or by whatever name the run names it.
/// Their paths from the project's top, what they weigh, and whether one was left for want of room.
fn keep_plots(named: &[String], scratch: &Path, root: &Path, room: u64) -> (Vec<String>, u64, bool) {
    // Where it really is, by the name canonicalize gives a plot in it too (on Windows `\\?\` and all: the plain
    // name it is given may not be a long path's start).
    let Ok(scratch) = std::fs::canonicalize(scratch) else { return (vec![], 0, false) };
    let mut seen = Vec::new();
    let mut left = room.min(PLOTS_BYTES);
    let (mut kept, mut short) = (Vec::new(), false);
    for (n, p) in named.iter().take(PLOTS_MOST).enumerate() {
        match keep_plot(p, &scratch, root, n, &mut seen, left) {
            Ok((path, size)) => {
                left = left.saturating_sub(size);
                kept.push(path);
            }
            Err(why) => short |= why == PAST_ROOM,
        }
    }
    (kept, room.min(PLOTS_BYTES) - left, short)
}

/// A safe run's plot kept in the project's `plots` folder, as a full run's are: only a regular file that really is
/// in the scratch folder (`scratch`, where it really is), a PNG, of at most [`PLOT_MOST`] and `room`, not one of
/// `seen` (each file kept is added). Its path from the project's top (`root`) and its size, or why not. What the run
/// named is never waited on (a pipe), and what was read is the file still there once it is read: nothing is read
/// through a link a process the run left put in its path. Nor written through a link: `.code-arena`, its `plots`
/// and the new file are each made, or must be a folder.
fn keep_plot(
    named: &str,
    scratch: &Path,
    root: &Path,
    n: usize,
    seen: &mut Vec<String>,
    room: u64,
) -> Result<(String, u64), String> {
    use std::io::{Read, Write};
    let real = std::fs::canonicalize(named).map_err(|e| e.to_string())?;
    if !real.starts_with(scratch) {
        return Err("not in the scratch folder".into());
    }
    #[cfg(unix)]
    let f = ca_pty::contain::open_named(&real);
    #[cfg(not(unix))]
    let f = std::fs::File::open(&real);
    let mut f = f.map_err(|e| e.to_string())?;
    let opened = f.metadata().map_err(|e| e.to_string())?;
    if !opened.is_file() || opened.len() > PLOT_MOST {
        return Err("not a file, or too large".into());
    }
    // The file itself, whatever names it: a link made in the scratch folder is another name of it.
    #[cfg(unix)]
    let id = {
        use std::os::unix::fs::MetadataExt;
        format!("{}:{}", opened.dev(), opened.ino())
    };
    #[cfg(not(unix))]
    let id = real.display().to_string();
    if seen.contains(&id) {
        return Err("kept already".into());
    }
    if opened.len() > room {
        return Err(PAST_ROOM.into());
    }
    let mut bytes = Vec::new();
    (&mut f).take(PLOT_MOST + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    let png = bytes.len() as u64 <= PLOT_MOST.min(room) && bytes.starts_with(b"\x89PNG\r\n\x1a\n");
    // Still where it was, and the very file opened: not one reached through a link put in its path meanwhile.
    let there = std::fs::canonicalize(named).ok().as_ref() == Some(&real);
    #[cfg(unix)]
    let there = there && {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(&real).is_ok_and(|m| (m.dev(), m.ino()) == (opened.dev(), opened.ino()))
    };
    if !there {
        return Err("moved while it was read".into());
    }
    if !png {
        return Err("not a PNG".into());
    }
    let plots = plots_folder(root)?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis();
    // A new file, never one there already (another run's of the same moment) nor a link put at its name.
    let (name, mut out) = (0..100)
        .find_map(|k| {
            let name = if k == 0 { format!("safe-{stamp}-{n}.png") } else { format!("safe-{stamp}-{n}-{k}.png") };
            match std::fs::OpenOptions::new().write(true).create_new(true).open(plots.join(&name)) {
                Ok(f) => Some(Ok((name, f))),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => None,
                Err(e) => Some(Err(e.to_string())),
            }
        })
        .unwrap_or_else(|| Err("no free name in the plots folder".into()))?;
    out.write_all(&bytes).map_err(|e| e.to_string())?;
    seen.push(id);
    Ok((format!(".code-arena/plots/{name}"), bytes.len() as u64))
}

/// The project's `.code-arena/plots`, made where it is not: each part a folder, never a link (one a repository
/// ships would have a safe run's plots written where it points).
fn plots_folder(root: &Path) -> Result<PathBuf, String> {
    let mut dir = root.to_path_buf();
    for part in [".code-arena", "plots"] {
        dir.push(part);
        if std::fs::symlink_metadata(&dir).is_err()
            && let Err(e) = std::fs::create_dir(&dir)
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(e.to_string());
        }
        if !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
            return Err(format!("{} is not a folder (a link?): plots are not kept through it", dir.display()));
        }
    }
    Ok(dir)
}

/// A safe run's limits, as its status line names them.
fn limits_text(l: &Limits) -> String {
    format!(
        "{} MiB, {} s of CPU, files of {} MiB, {} processes, {} open files",
        l.memory / (1024 * 1024),
        l.cpu_seconds,
        l.file_size / (1024 * 1024),
        l.processes,
        l.open_files
    )
}

/// What a safe run's result says last: where it ran, how far it is contained here, and its limits when the
/// interpreter ended (they may have ended it).
fn safe_line(scratch: &Path, limits: &Limits, ended: bool) -> String {
    let how = if cfg!(windows) {
        "safe on Windows: limited, not isolated (it can read and write as the person and reach the network); its folder"
    } else {
        "safe: no network, no tools; writes only in"
    };
    let why = if ended { format!("; its limits ({}) may have ended it", limits_text(limits)) } else { String::new() };
    format!("\n[{how} {}{why}]", scratch.display())
}

/// A run's status line, as the model reads it after the output.
fn status(ran: &Ran, secs: u64, exit_code: Option<i32>) -> String {
    if ran.timed_out {
        format!("timed out after {secs} s: the interpreter was stopped, and its variables with it")
    } else if ran.ended {
        let code = exit_code.map(|c| format!(" with exit code {c}")).unwrap_or_default();
        format!("the interpreter ended{code}: the next call starts a new one")
    } else if let Some(e) = ran.exit {
        format!("exit code {e} (sys.exit: the interpreter goes on, its variables kept)")
    } else if ran.ok {
        "ok".into()
    } else {
        "error".into()
    }
}

/// The calls a run made, as its status line lists them: each name once, with how many times.
fn counted(calls: &[String]) -> String {
    let mut seen: Vec<(&str, usize)> = Vec::new();
    for c in calls {
        match seen.iter_mut().find(|(n, _)| n == c) {
            Some((_, k)) => *k += 1,
            None => seen.push((c, 1)),
        }
    }
    seen.iter().map(|(n, k)| if *k == 1 { n.to_string() } else { format!("{n} ×{k}") }).collect::<Vec<_>>().join(", ")
}

/// What the model reads of a run.
fn result_text(
    anew: &str,
    ran: &Ran,
    shown_plots: &[String],
    calls: &[String],
    secs: u64,
    code: Option<i32>,
) -> String {
    let mut text = anew.to_string();
    if ran.output.is_empty() {
        text.push_str("(no output)\n");
    } else {
        text.push_str(&ran.output);
        text.push('\n');
    }
    if !shown_plots.is_empty() {
        let what = if shown_plots.len() == 1 { "plot" } else { "plots" };
        text.push_str(&format!("[{what} kept as {}]\n", shown_plots.join(", ")));
    }
    text.push('[');
    text.push_str(&status(ran, secs, code));
    if !calls.is_empty() {
        text.push_str("; calls: ");
        text.push_str(&counted(calls));
    }
    text.push(']');
    text
}

impl Agent {
    /// The tools a program may call now: those sent and those listed, but those that may not be called from code.
    fn code_tools(&self) -> Vec<Arc<dyn Tool>> {
        self.tools.iter().chain(self.deferred.iter()).filter(|t| callable(t.as_ref())).cloned().collect()
    }

    /// An interpreter anew: a safe one where a scratch folder is given.
    fn new_kernel(&self, scratch: Option<&Path>, limits: &Limits) -> Result<Kernel, String> {
        let Some(scratch) = scratch else { return Kernel::start(&self.ctx) };
        let safe = SafeStart {
            scratch,
            most: self.safe_code.most,
            limits,
            home: self.safe_code.home.as_deref(),
            own: &self.safe_code.own,
            runtime_dir: self.safe_code.runtime_dir.as_deref(),
        };
        Kernel::start_safe(&self.ctx, &safe)
    }

    /// Runs a `run_code` call (allowed already): its program in the chat's interpreter, each tool it calls checked
    /// as a direct call is.
    pub(crate) async fn run_code(&mut self, call_id: &str, args: &Value, events: &mut dyn Events) -> Output {
        let Some(code) = args["code"].as_str().filter(|c| !c.trim().is_empty()) else {
            return Output::error("code is required: the Python to run.");
        };
        let fresh = args["fresh"] == true;
        let safe = is_safe(args);
        let scratch = if safe {
            match self.safe_code.scratch() {
                Ok(s) => Some(s),
                Err(e) => return Output::error(e),
            }
        } else {
            None
        };
        let most = self.safe_code.most;
        let limits = self.safe_code.limits();
        // Taken out while it runs: a turn stopped meanwhile drops it, and the interpreter with it (and all it
        // started). Safe and full runs each have their own.
        let mut kernel = if safe { self.safe_code.kernel.take() } else { self.kernel.take() };
        // Whether its watch stopped the kept interpreter between calls: read before it is told ended.
        let was_over = kernel.as_ref().and_then(Kernel::over);
        let mut anew = String::new();
        if fresh {
            kernel = None;
        } else if let Some(k) = kernel.as_mut()
            && let Some(code) = k.ended()
        {
            let was = code.map(|c| format!(" with exit code {c}")).unwrap_or_default();
            anew = format!(
                "(The earlier interpreter had ended{was}: this is a new one, and what the earlier calls made is gone.)\n"
            );
            kernel = None;
        }
        // A scratch folder past its most (the watch stopped the kept interpreter for it, between calls too, or it
        // holds more already) is emptied, and the run starts in a new interpreter: nothing is refused for good.
        if let Some(dir) = &scratch {
            let d = dir.clone();
            let held = tokio::task::spawn_blocking(move || folder_size(&d, most)).await.unwrap_or(Ok(0));
            let found = match held {
                Err(Unseen::Closed) => Some(Over::Closed),
                Err(Unseen::Failed) => None,
                Ok(held) => (held > most).then_some(Over::Grew(held)),
            };
            if let Some(why) = was_over.or(found) {
                kernel = None;
                let d = dir.clone();
                let emptied = tokio::task::spawn_blocking(move || empty(&d)).await.unwrap_or(false);
                let had = match why {
                    Over::Grew(size) => {
                        format!("Its scratch folder had grown past its {} MiB ({} MiB)", most >> 20, size >> 20)
                    }
                    Over::Hid => "One of its processes had hidden from Code Arena what it held open".to_string(),
                    Over::Closed => "A folder in its scratch folder could not be looked at by Code Arena (its \
                                     permissions taken away, nested deeper than a path can name, or every look at \
                                     it failing)"
                        .to_string(),
                };
                anew = format!(
                    "({had}: the interpreter was stopped and {}. This is a new interpreter, and what the earlier calls made is gone.)\n",
                    emptied_or_not(emptied)
                );
            }
        }
        // A new one is started once more where it never ran.
        let mut once_more = kernel.is_none();
        let started = match kernel {
            Some(k) => Ok(k),
            None => self.new_kernel(scratch.as_deref(), &limits),
        };
        let mut kernel = match started {
            Ok(k) => k,
            Err(e) => return Output::error(e),
        };
        // A safe run calls no tools: none are listed to it, and a call it makes anyway is refused.
        let tools = if safe { vec![] } else { self.code_tools() };
        while let Err(e) = kernel.begin(code, &listing(&tools)).await {
            let said = if once_more { kernel.said().await } else { String::new() };
            if !std::mem::take(&mut once_more) || !kernel.never_ran(&said) {
                return Output::error(format!("{} did not take the program ({e}).", kernel.python()));
            }
            kernel = match self.new_kernel(scratch.as_deref(), &limits) {
                Ok(k) => k,
                Err(e) => return Output::error(e),
            };
        }
        let secs = args["timeout_seconds"].as_u64().unwrap_or(120).clamp(1, 600);
        let mut until = Instant::now() + Duration::from_secs(secs);
        let mut out = Bounded::new(MOST_CHARS).hiding(self.ctx.secrets.on());
        let mut calls: Vec<String> = Vec::new();
        let mut wrote = Vec::new();
        let mut ran = loop {
            match kernel.next(until, &mut out).await {
                Step::Done(r)
                    if once_more && r.ended && !r.timed_out && calls.is_empty() && kernel.never_ran(&r.output) =>
                {
                    once_more = false;
                    kernel = match self.new_kernel(scratch.as_deref(), &limits) {
                        Ok(k) => k,
                        Err(e) => return Output::error(e),
                    };
                    if let Err(e) = kernel.begin(code, &listing(&tools)).await {
                        return Output::error(format!("{} did not take the program ({e}).", kernel.python()));
                    }
                    until = Instant::now() + Duration::from_secs(secs);
                    out = Bounded::new(MOST_CHARS).hiding(self.ctx.secrets.on());
                }
                Step::Done(r) => break r,
                Step::TooLong => {
                    let why = if safe {
                        "A safe run calls no tools: run it in full (safe: false) to call them, which asks the person first.".to_string()
                    } else {
                        format!(
                            "A call's arguments may hold at most {} MiB: pass less in one call.",
                            MESSAGE_MOST >> 20
                        )
                    };
                    if kernel.answer(&json!({"ok": false, "error": why})).await.is_err() {
                        continue;
                    }
                }
                Step::Call { .. } if safe => {
                    let no = json!({"ok": false, "error": "A safe run calls no tools: run it in full (safe: false) to call them, which asks the person first."});
                    if kernel.answer(&no).await.is_err() {
                        continue;
                    }
                }
                Step::Call { name, args } => {
                    let began = Instant::now();
                    let answer = self
                        .answer_from_code(
                            call_id,
                            &tools,
                            (calls.len(), &mut kernel.outside),
                            &name,
                            args,
                            events,
                            &mut wrote,
                        )
                        .await;
                    calls.push(name);
                    // The time the person took to answer is not the program's.
                    until += began.elapsed();
                    if kernel.answer(&answer).await.is_err() {
                        continue;
                    }
                }
            }
        };
        let outside = kernel.outside;
        let exit_code = if ran.ended { kernel.ended().flatten() } else { None };
        // Its watch stopped it: its scratch folder grew past its most. It is emptied now.
        let over = kernel.over();
        let emptied = match (over, &scratch) {
            (Some(_), Some(dir)) => {
                let d = dir.clone();
                tokio::task::spawn_blocking(move || empty(&d)).await.unwrap_or(false)
            }
            _ => true,
        };
        let root = self.ctx.workspace.root().to_path_buf();
        // Whether a plot was left because the session's plots weigh their most already.
        let mut session_full = false;
        let shown: Vec<String> = match &scratch {
            // A safe run's plots are kept in the project as a full run's are: only its own (PNGs in its scratch
            // folder), copied by Code Arena, which the run cannot make read anything else. Off the runtime: they
            // are read and written whole.
            Some(_) if over.is_some() => vec![],
            Some(s) => {
                let (plots, s, r) = (ran.plots.clone(), s.clone(), root.clone());
                let room = SESSION_PLOTS_BYTES.saturating_sub(self.safe_code.plots_kept);
                let (kept, used, short) =
                    tokio::task::spawn_blocking(move || keep_plots(&plots, &s, &r, room)).await.unwrap_or_default();
                self.safe_code.plots_kept = self.safe_code.plots_kept.saturating_add(used);
                session_full = short && room < PLOTS_BYTES;
                kept
            }
            None => ran
                .plots
                .iter()
                .filter(|p| Path::new(p).is_file())
                .map(|p| {
                    Path::new(p).strip_prefix(&root).map(|r| r.display().to_string()).unwrap_or_else(|_| p.clone())
                })
                .collect(),
        };
        if !ran.ended && over.is_none() {
            if safe {
                self.safe_code.kernel = Some(kernel);
            } else {
                self.kernel = Some(kernel);
            }
        }
        if outside && !ran.output.is_empty() {
            ran.output = untrusted::wrap(&ran.output);
        }
        let mut text = result_text(&anew, &ran, &shown, &calls, secs, exit_code);
        match over {
            Some(Over::Grew(size)) => text.push_str(&format!(
                "\n[its scratch folder grew past {} MiB ({} MiB, with what it held open of deleted files): the interpreter was stopped and {}]",
                most >> 20,
                size >> 20,
                emptied_or_not(emptied)
            )),
            Some(Over::Hid) => text.push_str(&format!(
                "\n[one of its processes hid what it held open (it made itself undumpable), so what it kept on disk could not be counted: the interpreter was stopped and {}]",
                emptied_or_not(emptied)
            )),
            Some(Over::Closed) => text.push_str(&format!(
                "\n[a folder in its scratch folder could not be looked at by Code Arena (it took away its permissions, nested it deeper than a path can name, or kept every look at it failing), so what it held could not be counted: the interpreter was stopped and {}]",
                emptied_or_not(emptied)
            )),
            None => {}
        }
        if session_full {
            text.push_str(&format!(
                "\n[plots past the {} MiB the session's safe runs may keep were not kept]",
                SESSION_PLOTS_BYTES >> 20
            ));
        }
        if let Some(dir) = &scratch {
            text.push_str(&safe_line(dir, &limits, ran.ended && !ran.timed_out && over.is_none()));
        }
        Output { is_error: !ran.ok, wrote, ..Output::ok(root_hint(text)) }
    }

    /// A tool a program called: checked as a direct call is (the hooks, the mode, the rules, the question), and run
    /// with the context of the `run_code` call. The answer the program reads.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn answer_from_code(
        &mut self,
        call_id: &str,
        tools: &[Arc<dyn Tool>],
        (made, outside): (usize, &mut bool),
        name: &str,
        args: Value,
        events: &mut dyn Events,
        wrote: &mut Vec<std::path::PathBuf>,
    ) -> Value {
        let refused = |why: String| json!({"ok": false, "error": why});
        if made >= MOST_CALLS {
            return refused(format!("A run makes at most {MOST_CALLS} calls."));
        }
        let Some(tool) = tools.iter().find(|t| t.def().name == name).cloned() else {
            return refused(format!("There is no tool {name} to call from code (arena.tools.search finds them)."));
        };
        // The person's fixed arguments and defaults, as a direct call has them: before the hooks, and again after.
        let mut args = tool.given(if args.is_object() { args } else { json!({}) });
        args = match crate::turn::placed(&tool, args, &self.ctx).await {
            Ok(args) => args,
            Err(why) => return refused(why),
        };
        let pre = Self::pre_tool(&self.hooks.clone(), name, &args, events).await;
        if let Some(why) = pre.block {
            return refused(format!("A hook blocked this call: {why}"));
        }
        if let Some(u) = pre.updated_input {
            args = u;
        }
        args = match crate::turn::placed(&tool, tool.given(args), &self.ctx).await {
            Ok(args) => args,
            Err(why) => return refused(why),
        };
        let subject = tool.subject(&args);
        let said = Call { id: call_id, name, subject: &subject, arguments: &args };
        let kind = tool.kind();
        if let Some(why) = crate::redact::refused(tool.as_ref(), name, &args, &self.ctx) {
            return refused(why);
        }
        // The faces are not told who decided it: it has the id of the run_code call, whose own reason would go.
        let judged = WITHIN_A_PROGRAM.scope((), self.judged(kind, &said, pre.permission.as_deref(), events)).await;
        if let Err(no) = judged {
            return refused(no.told());
        }
        let line: String = subject.lines().next().unwrap_or("").chars().take(70).collect();
        events.tool_progress(call_id, (made + 1) as f64, None, &format!("↳ {name} {line}"));
        let mut ctx = for_code(&self.ctx, call_id);
        ctx.allowed_as = Some(kind);
        ctx.as_root = crate::policy::elevated(name, &subject);
        let o = tool.run(args.clone(), &ctx).await;
        let mut o = self.hide_secrets(&said, o, events);
        let words = self.post_tool(name, &args, &o, events).await;
        // The program reads what the tool gave as it gave it (a server's JSON); what it prints is marked instead.
        if untrusted::is_marked(&o.text) {
            *outside = true;
            self.policy.outside_text();
            o.text = untrusted::bare(&o.text).into_owned();
        }
        o.text.push_str(&words);
        for w in &o.wrote {
            if !wrote.contains(w) {
                wrote.push(w.clone());
            }
        }
        if o.is_error { refused(o.text) } else { json!({"ok": true, "result": o.text}) }
    }
}

tokio::task_local! {
    /// Set while it is decided whether a call that a `run_code` program makes may run.
    static WITHIN_A_PROGRAM: ();
}

/// Whether what is decided now is a call of a `run_code` program. It has the id of the program's call, and nobody is
/// told when it is refused, so what it would change is not told as that call's.
pub(crate) fn within_a_program() -> bool {
    WITHIN_A_PROGRAM.try_with(|()| ()).is_ok()
}

/// A run whose program tried to gain root (sudo refused for no_new_privs), even one the person allowed as root: the
/// interpreter never can, so the model is told how a root command is run instead.
fn root_hint(mut text: String) -> String {
    if text.to_ascii_lowercase().contains("no new privileges") {
        text.push('\n');
        text.push_str(ca_tools::NOT_ROOT_HERE);
    }
    text
}

/// What a tool a program calls runs with: the call's context, and no result budget, since the program reads all a
/// read gives (a range whole, as asked) and only what it prints reaches the model, within the run's own bound.
fn for_code(ctx: &Context, call_id: &str) -> Context {
    let mut ctx = ctx.clone();
    ctx.call = Some(call_id.to_string());
    ctx.result_chars = usize::MAX;
    // Nor does a program want the line a read ends with for the model.
    ctx.line_edits = false;
    ctx
}

/// A line on the tests' own stderr, past libtest's capture (which keeps a passing test's `eprintln!` from showing).
#[cfg(test)]
pub(crate) fn said(line: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "{line}");
}

/// The safe-run tests need Python and the safe sandbox (made as a safe run makes it: [`ca_tools::sandbox::find_safe`]).
/// Without them they say why they did not run, but only where bubblewrap is not installed (or on Windows, whose safe
/// runs are not isolated): bubblewrap installed but unable to make the safe sandbox fails them. `SAFE_TESTS_REQUIRED`
/// set fails them where anything is missing (`BUILDER_SANDBOX=1 scripts/in-builder.sh` and Linux CI set it); set to
/// `0` (scripts/in-builder.sh's default), it lets them skip where there is no sandbox at all.
#[cfg(test)]
pub(crate) fn can_run_safe(test: &str) -> bool {
    let required = std::env::var("SAFE_TESTS_REQUIRED").ok();
    let (must, unusable_skips) = match required.as_deref() {
        Some("0") => (false, true),
        Some(_) => (true, false),
        None => (false, false),
    };
    let python = std::process::Command::new("python3").args(["-c", "pass"]).status().is_ok_and(|s| s.success());
    let (why, may_skip) = if cfg!(windows) {
        (Some("a safe run on Windows is only limited, not isolated".to_string()), true)
    } else if !python {
        (Some("python3 is not installed".to_string()), !must)
    } else {
        let installed = cfg!(target_os = "macos") || on_path("bwrap").is_some();
        (ca_tools::sandbox::find_safe().err(), !must && (unusable_skips || !installed))
    };
    match why {
        None => {
            said(&format!("RAN {test} in a safe sandbox"));
            true
        }
        Some(why) if may_skip => {
            said(&format!("SKIPPED {test}: {why}"));
            false
        }
        Some(why) => panic!("{test} cannot run: {why}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_program_reads_a_whole_range_with_no_result_budget() {
        let dir = tempfile::tempdir().expect("temp");
        let text: String = (1..=2000).map(|i| format!("{:<40}\n", format!("row {i}"))).collect();
        std::fs::write(dir.path().join("rows.txt"), text).expect("write");
        let ws = ca_workspace::Workspace::open(dir.path(), &[]).expect("ws");
        let ctx = for_code(&Context::new(Arc::new(ws), None, Duration::from_secs(30)), "c1");
        assert_eq!(ctx.call.as_deref(), Some("c1"));
        let o = ca_tools::ReadFile.run(json!({"path": "rows.txt", "offset": 1, "limit": 2000}), &ctx).await;
        assert_eq!(o.text.lines().count(), 2000, "every line asked, no footer");
        assert!(o.text.ends_with(&format!("  2000\t{:<40}\n", "row 2000")));
    }

    struct Fake {
        name: &'static str,
        group: &'static str,
    }

    #[async_trait::async_trait]
    impl Tool for Fake {
        fn def(&self) -> ToolDef {
            ToolDef {
                name: self.name.into(),
                description: format!("Does {}.\nMore words.", self.name),
                parameters: json!({"type": "object", "properties": {"limit": {"type": "integer"}, "query": {"type": "string"}}, "required": ["query"]}),
            }
        }
        fn kind(&self) -> Kind {
            Kind::Read
        }
        fn subject(&self, args: &Value) -> String {
            args.to_string()
        }
        fn group(&self) -> String {
            self.group.into()
        }
        async fn run(&self, args: Value, _ctx: &Context) -> Output {
            Output::ok(json!({"echo": args}).to_string())
        }
    }

    fn tools(with_code: bool) -> Vec<Arc<dyn Tool>> {
        let mut t: Vec<Arc<dyn Tool>> = vec![
            Arc::new(Fake { name: "read_file", group: OWN }),
            Arc::new(Fake { name: "web_search", group: "arena" }),
            Arc::new(Fake { name: "find-symbol", group: "core-intel" }),
        ];
        if with_code {
            t.push(Arc::new(RunCode::default()));
        }
        t
    }

    fn names(defs: &[ToolDef]) -> Vec<&str> {
        defs.iter().map(|d| d.name.as_str()).collect()
    }

    #[test]
    fn the_mode_is_the_persons_else_arenas_else_both() {
        assert_eq!(ToolMode::of(Some("code"), Some("direct")), ToolMode::Code);
        assert_eq!(ToolMode::of(None, Some("direct")), ToolMode::Direct);
        assert_eq!(ToolMode::of(None, None), ToolMode::Both);
        assert_eq!(ToolMode::of(Some("sideways"), None), ToolMode::Both);
        for m in ToolMode::ALL {
            assert_eq!(ToolMode::parse(m.name()), Some(m));
        }
    }

    #[test]
    fn direct_has_no_run_code_and_both_has_everything() {
        let t = tools(true);
        assert_eq!(names(&offered(ToolMode::Direct, &t, &[])), ["read_file", "web_search", "find-symbol"]);
        assert_eq!(names(&offered(ToolMode::Both, &t, &[])), ["read_file", "web_search", "find-symbol", "run_code"]);
    }

    #[test]
    fn as_code_the_servers_tools_are_functions_named_in_run_codes_description() {
        let t = tools(true);
        let defs = offered(ToolMode::Code, &t, &[]);
        assert_eq!(names(&defs), ["read_file", "run_code"]);
        let about = &defs[1].description;
        assert!(about.contains("- arena.arena.web_search(query, limit=…): Does web_search."), "{about}");
        assert!(about.contains("- arena.core_intel.find_symbol(query, limit=…)"), "{about}");
        assert!(!about.contains("read_file("), "Code Arena's own stay direct: {about}");
        // Without run_code to call them, code mode keeps them direct; listed tools are loaded only while the model
        // calls them itself.
        assert_eq!(names(&offered(ToolMode::Code, &tools(false), &[])).len(), 3);
        let listed: Vec<Arc<dyn Tool>> = vec![Arc::new(Fake { name: "deep", group: "x" })];
        let loads = |mode, listed: &[Arc<dyn Tool>]| !loadable(mode, &t, listed).is_empty();
        assert!(!loads(ToolMode::Code, &listed));
        assert!(loads(ToolMode::Both, &listed));
        assert!(!loads(ToolMode::Both, &[]));
        // Code Arena's own listed tools (the browser's) are loaded for the model as code too.
        let own: Vec<Arc<dyn Tool>> = vec![Arc::new(Fake { name: "browser_open", group: OWN })];
        assert!(loads(ToolMode::Code, &own));
    }

    #[test]
    fn names_are_python_identifiers() {
        assert_eq!(python_name(OWN, "read_file"), "arena.local.read_file");
        assert_eq!(python_name("core-intel", "find-symbol"), "arena.core_intel.find_symbol");
        assert_eq!(python_name("tools", "class"), "arena.tools_.class_");
        assert_eq!(python_name("9lives", "--"), "arena._9lives.tool");
    }

    #[test]
    fn a_program_calls_neither_run_code_nor_what_waits_on_commands() {
        assert!(!callable(&RunCode::default()));
        assert!(!callable(&Fake { name: "command_output", group: OWN }));
        assert!(callable(&Fake { name: "read_file", group: OWN }));
    }

    #[test]
    fn a_programs_output_that_its_bound_or_its_stop_ends_within_a_token_shows_none_of_it() {
        let part = ["ghp", "_", "R7tQ2mZx9KpL"].concat();
        let mut b = Bounded::new(1000).hiding(true);
        b.push(&format!("t {part}"));
        // Ended by itself, it is no token: too short for one.
        assert_eq!(b.text(), format!("t {part}"));
        b.stopped = true;
        assert_eq!(b.text(), "t [secret hidden: GitHub token]");
        let mut b = Bounded::new(18).hiding(true);
        b.push(&format!("t {part}4vNc8WsB1dYf6HgJ3uTa5EoI"));
        assert!(b.text().starts_with("t [secret hidden: GitHub token]\n"), "{}", b.text());
    }

    #[test]
    fn output_is_kept_up_to_its_bound() {
        let mut b = Bounded::new(5);
        b.push("abc");
        b.push("defgh");
        assert_eq!(b.text(), "abcde\n… (3 more characters, cut)");
    }

    #[test]
    fn the_status_line_says_how_it_went_and_the_calls() {
        let ran = Ran { output: "4".into(), ok: true, ..Ran::default() };
        let calls = ["read_file".to_string(), "grep".into(), "read_file".into()];
        assert_eq!(result_text("", &ran, &[], &calls, 120, None), "4\n[ok; calls: read_file ×2, grep]");
        let ran = Ran { timed_out: true, ended: true, ..Ran::default() };
        assert_eq!(
            result_text("", &ran, &[], &[], 5, None),
            "(no output)\n[timed out after 5 s: the interpreter was stopped, and its variables with it]"
        );
        let ran = Ran { exit: Some(2), ..Ran::default() };
        assert!(result_text("", &ran, &["p.png".into()], &[], 5, None).contains("[plot kept as p.png]\n[exit code 2"));
    }

    fn have_python() -> bool {
        std::process::Command::new("python3").arg("-c").arg("pass").status().is_ok_and(|s| s.success())
    }

    /// The interpreter gets none of the keys a command never gets, the providers' among them.
    #[test]
    fn the_kernel_gets_no_key() {
        let dir = tempfile::tempdir().expect("temp");
        let ws = ca_workspace::Workspace::open(dir.path(), &[]).expect("workspace");
        let ctx = Context::new(Arc::new(ws), None, Duration::from_secs(30));
        let (cmd, _) = Kernel::command(&ctx, "python3", "mark");
        let removed: Vec<String> = cmd
            .as_std()
            .get_envs()
            .filter(|(_, v)| v.is_none())
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        for v in ca_tools::HIDDEN_VARS.iter().chain(&["ANTHROPIC_API_KEY", "OPENAI_API_KEY"]) {
            assert!(removed.iter().any(|r| r == v), "{v}: {removed:?}");
        }
    }

    /// The interpreter keeps its variables, says a last expression's value, and calls the tools through the mark.
    #[tokio::test]
    async fn the_kernel_runs_keeps_and_calls() {
        if !have_python() {
            return;
        }
        let dir = tempfile::tempdir().expect("the kernel");
        let ws = ca_workspace::Workspace::open(dir.path(), &[]).expect("the kernel");
        let ctx = Context::new(Arc::new(ws), None, Duration::from_secs(30));
        let mut k = Kernel::start(&ctx).expect("the kernel");
        let t = listing(&tools(false));
        let until = Instant::now() + Duration::from_secs(20);
        k.begin("x = 40\nprint('hi')\nx + 2", &t).await.expect("the kernel");
        let mut out = Bounded::new(1000);
        let Step::Done(r) = k.next(until, &mut out).await else { panic!("a call") };
        assert_eq!((r.output.as_str(), r.ok), ("hi\n42", true));
        k.begin("import arena\nr = arena.arena.web_search('cats', limit=2)\nprint(r['echo']['query'])", &t)
            .await
            .expect("the kernel");
        let mut out = Bounded::new(1000);
        let step = k.next(until, &mut out).await;
        assert_eq!(step, Step::Call { name: "web_search".into(), args: json!({"query": "cats", "limit": 2}) });
        k.answer(&json!({"ok": true, "result": "{\"echo\": {\"query\": \"cats\"}}"})).await.expect("the kernel");
        let Step::Done(r) = k.next(until, &mut out).await else { panic!("another call") };
        assert_eq!(r.output, "cats");
        k.begin("import arena\ntry:\n    arena.local.read_file(query='a')\nexcept arena.ToolError as e:\n    print('no:', e)\nx", &t)
            .await
            .expect("the kernel");
        let mut out = Bounded::new(1000);
        assert!(matches!(k.next(until, &mut out).await, Step::Call { .. }));
        k.answer(&json!({"ok": false, "error": "refused"})).await.expect("the kernel");
        let Step::Done(r) = k.next(until, &mut out).await else { panic!("a call") };
        assert_eq!(r.output, "no: refused\n40");
        k.begin("1/0", &t).await.expect("the kernel");
        let mut out = Bounded::new(1000);
        let Step::Done(r) = k.next(until, &mut out).await else { panic!("a call") };
        assert!(!r.ok && r.output.contains("ZeroDivisionError") && !r.output.contains("RUNNER"), "{}", r.output);
    }

    /// An interpreter whose sandbox could not be made for a socket that went just then never ran: the call's program is
    /// run in one started once more, and is told nothing of it.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn an_interpreter_whose_sandbox_could_not_be_made_is_started_once_more() {
        if !have_python() {
            return;
        }
        use ca_tools::sandbox::fake::{sandbox_that_fails_once, starts};
        struct Quiet;
        impl Events for Quiet {}
        let (_s, mut a, _d, _seen) = crate::turn::tests::agent(vec![], crate::policy::Mode::Yolo).await;
        let d = tempfile::tempdir().expect("temp");
        a.ctx.sandbox = Some(Arc::new(sandbox_that_fails_once(d.path())));
        let args = json!({"code": "print('ran')", "safe": false});
        let o = a.run_code("c1", &args, &mut Quiet).await;
        assert!(o.text.starts_with("ran\n") && !o.is_error, "{}", o.text);
        assert_eq!(starts(d.path()), 2);
        // One that ends by itself ran, and is not run again.
        let args = json!({"code": "import os\nprint('ran', flush=True)\nos._exit(1)", "safe": false});
        let o = a.run_code("c2", &args, &mut Quiet).await;
        assert!(o.text.starts_with("ran\n"), "{}", o.text);
        assert_eq!(starts(d.path()), 2, "the kept interpreter");
    }

    /// The interpreter, kept for later calls, and what it runs cannot gain root: a sudo its program starts runs with
    /// no_new_privs, whatever the code hides.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn the_interpreter_and_what_it_runs_cannot_gain_root() {
        if !have_python() {
            return;
        }
        let dir = tempfile::tempdir().expect("the kernel");
        let ws = ca_workspace::Workspace::open(dir.path(), &[]).expect("the kernel");
        let ctx = Context::new(Arc::new(ws), None, Duration::from_secs(30));
        let mut k = Kernel::start(&ctx).expect("the kernel");
        let code = "import subprocess\nprint(subprocess.run(['sh', '-c', 'grep NoNewPrivs /proc/self/status'], capture_output=True, text=True).stdout)";
        k.begin(code, &listing(&tools(false))).await.expect("the kernel");
        let mut out = Bounded::new(1000);
        let Step::Done(r) = k.next(Instant::now() + Duration::from_secs(20), &mut out).await else { panic!("a call") };
        assert!(r.output.contains("NoNewPrivs:\t1"), "{}", r.output);
    }

    #[test]
    fn a_program_refused_root_is_told_how_a_root_command_runs() {
        let refused = root_hint("sudo: The \"no new privileges\" flag is set".into());
        assert!(refused.ends_with(ca_tools::NOT_ROOT_HERE), "{refused}");
        assert_eq!(root_hint("4".into()), "4");
    }

    /// A safe run is the default; the person's setting changes it, a call's own word wins, and the subject says
    /// which it is, through Configure Tools' wrapping too.
    #[test]
    fn a_run_is_safe_unless_it_or_the_person_says_otherwise() {
        let t = RunCode::default();
        let given = t.given(json!({"code": "print(1)"}));
        assert_eq!(given["safe"], true);
        assert!(t.subject(&given).starts_with(SAFE_MARK));
        assert_eq!(t.given(json!({"code": "x", "safe": false}))["safe"], false);
        assert!(t.subject(&json!({"code": "x", "safe": false})).starts_with(FULL_MARK));
        let off = RunCode { safe: Arc::new(AtomicBool::new(false)), ..RunCode::default() };
        assert_eq!(off.given(json!({"code": "x"}))["safe"], false);
        assert_eq!(off.given(json!({"code": "x", "safe": "yes"}))["safe"], false, "not a boolean: the default");
        // Through Configure Tools, with the person's own default for another argument.
        let wrapped = crate::tool_settings::configure(
            &(Arc::new(RunCode { safe: Arc::new(AtomicBool::new(false)), ..RunCode::default() }) as Arc<dyn Tool>),
            &crate::tool_settings::Choice::from_value(&json!({"defaults": {"timeout_seconds": 30}})),
        );
        let g = wrapped.given(json!({"code": "x"}));
        assert_eq!((g["safe"].clone(), g["timeout_seconds"].clone()), (json!(false), json!(30)));
        assert_eq!(code_of("[safe] (fresh) import os"), "import os");
        assert_eq!(code_of("[full] import os"), "import os");
        assert_eq!(without_mark("[safe] (fresh) import os"), "(fresh) import os");
        // Arguments that do not say (a call read back as it was kept) are given no mark: neither is claimed.
        assert_eq!(t.subject(&json!({"code": "x"})), "x");
        assert_eq!(t.subject(&json!({"code": "x", "safe": "no"})), "x");
        assert!(ran_safe("3\n[ok]\n[safe: no network, no tools; writes only in /s]\n"));
        assert!(!ran_safe("[safe: no network, no tools; writes only in /s]\n[ok]"), "a program's own line");
        assert!(!ran_safe("3\n[ok]"));
    }

    /// The description names the limits in force, as the settings lowered them.
    #[test]
    fn the_description_names_the_limits_in_force() {
        let safe = SafeCode::default();
        let t = safe.tool();
        assert!(t.def().description.contains("at most 1024 MiB, 120 s of CPU"), "{}", t.def().description);
        if let Ok(mut l) = safe.limits.write() {
            *l = Limits { memory: 256 * 1024 * 1024, processes: 8, ..*l };
        }
        let d = t.def().description;
        assert!(d.contains("at most 256 MiB, 120 s of CPU") && d.contains("8 processes"), "{d}");
    }

    /// The session's folder is made where it is told (Code Arena's data folder), the person's alone, with the
    /// scratch folder in it and its lock held, and goes with the session.
    #[cfg(unix)]
    #[test]
    fn the_sessions_safe_folder_is_the_persons_alone_and_goes_with_it() {
        use std::os::unix::fs::PermissionsExt;
        let data = tempfile::tempdir().expect("data");
        let place = std::fs::canonicalize(data.path()).expect("data").join("safe");
        let mut safe = SafeCode { place: Some(place.clone()), ..SafeCode::default() };
        let scratch = safe.scratch().expect("scratch");
        let folder = scratch.parent().expect("its folder").to_path_buf();
        assert_eq!(folder.parent(), Some(place.as_path()));
        assert!(scratch.is_dir());
        let mode = std::fs::metadata(&folder).expect("folder").permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "{mode:o}");
        let lock = std::fs::File::open(folder.join("lock")).expect("its lock");
        assert!(!ca_pty::contain::try_lock(&lock), "held by the session");
        drop(lock);
        drop(safe);
        assert!(!folder.exists() && place.is_dir());
    }

    /// The folders sessions left behind (their lock no longer held: the session was killed) are swept at the
    /// next session's first safe run; a live session's, one being made and what is not one are left.
    #[cfg(unix)]
    #[test]
    fn the_folders_sessions_left_behind_are_swept() {
        let data = tempfile::tempdir().expect("data");
        let place = std::fs::canonicalize(data.path()).expect("data").join("safe");
        let mut live = SafeCode { place: Some(place.clone()), ..SafeCode::default() };
        let live_scratch = live.scratch().expect("live");
        let left = place.join(format!("{SAFE_PREFIX}left"));
        std::fs::create_dir_all(left.join("work/deep")).expect("left");
        std::fs::write(left.join("work/deep/big"), "x").expect("left");
        std::fs::write(left.join("lock"), "").expect("its lock, no longer held");
        let making = place.join(format!("{SAFE_PREFIX}making"));
        std::fs::create_dir_all(making.join("work")).expect("making");
        let other = place.join("not-a-session");
        std::fs::create_dir_all(&other).expect("other");
        std::fs::write(other.join("lock"), "").expect("other");
        sweep(&place);
        assert!(!left.exists(), "left behind: swept");
        assert!(
            live_scratch.is_dir() && making.is_dir() && other.is_dir(),
            "a live session's, one being made, another's"
        );
        drop(live);
    }

    /// Whether a folder's permissions keep its owner out here: not for root (the builder image's own test run), where
    /// the tests of folders a run closed say they skipped.
    #[cfg(unix)]
    fn permissions_hold(test: &str) -> bool {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("dir");
        let closed = dir.path().join("closed");
        std::fs::create_dir(&closed).expect("dir");
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).expect("close");
        let hold = std::fs::read_dir(&closed).is_err();
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o700)).expect("open");
        if !hold {
            said(&format!("SKIPPED {test}: a folder's permissions do not keep this user (root) out"));
        }
        hold
    }

    /// A folder a run closed (its permissions taken away) is not counted as empty: its size cannot be told. It is
    /// emptied all the same, swept where a session left it, and removed with the session.
    #[cfg(unix)]
    #[test]
    fn a_folder_a_run_closed_cannot_be_counted_and_is_still_emptied_swept_and_removed() {
        use std::os::unix::fs::PermissionsExt;
        if !permissions_hold("a_folder_a_run_closed_cannot_be_counted_and_is_still_emptied_swept_and_removed") {
            return;
        }
        let mode = |p: &Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).expect("mode");
        let fill = |d: &Path| {
            std::fs::create_dir_all(d.join("inner")).expect("dir");
            std::fs::write(d.join("inner/big"), vec![0u8; 1024 * 1024]).expect("write");
            std::fs::write(d.join("f"), "x").expect("write");
        };
        let data = tempfile::tempdir().expect("data");
        let work = std::fs::canonicalize(data.path()).expect("data").join("work");
        std::fs::create_dir(&work).expect("work");
        // Written into but not listed (0300), neither (0000), listed but nothing in it looked at (0600).
        for m in [0o300, 0o000, 0o600] {
            let d = work.join("d");
            fill(&d);
            mode(&d, m);
            assert_eq!(folder_size(&work, u64::MAX), Err(Unseen::Closed), "{m:o}");
            empty(&work);
            assert_eq!(std::fs::read_dir(&work).expect("work").count(), 0, "{m:o}: emptied");
        }
        // Read-only (0500): counted, and emptied.
        fill(&work.join("d"));
        mode(&work.join("d/inner"), 0o500);
        mode(&work.join("d"), 0o500);
        assert!(folder_size(&work, u64::MAX).is_ok_and(|s| s > 1024 * 1024));
        empty(&work);
        assert_eq!(std::fs::read_dir(&work).expect("work").count(), 0, "read-only: emptied");
        // The scratch folder itself.
        fill(&work.join("d"));
        mode(&work.join("d"), 0);
        mode(&work, 0);
        assert_eq!(folder_size(&work, u64::MAX), Err(Unseen::Closed));
        empty(&work);
        assert_eq!(std::fs::read_dir(&work).expect("work").count(), 0, "itself: emptied");

        // Left behind by a session: swept.
        let place = std::fs::canonicalize(data.path()).expect("data").join("safe");
        let left = place.join(format!("{SAFE_PREFIX}left"));
        fill(&left.join("work/d"));
        std::fs::write(left.join("lock"), "").expect("its lock, no longer held");
        mode(&left.join("work/d"), 0);
        mode(&left.join("work"), 0);
        sweep(&place);
        assert!(!left.exists(), "swept");
        // The session's own: removed when it ends.
        let mut session = SafeCode { place: Some(place.clone()), ..SafeCode::default() };
        let scratch = session.scratch().expect("scratch");
        let folder = scratch.parent().expect("its folder").to_path_buf();
        fill(&scratch.join("d"));
        mode(&scratch.join("d/inner"), 0);
        mode(&scratch.join("d"), 0o300);
        drop(session);
        assert!(!folder.exists(), "removed with the session");
    }

    /// A folder a run closed far down a long chain of folders (deeper than a walk that holds each level could go) is
    /// still emptied, swept and removed with the session, and what it holds cannot be counted.
    #[cfg(unix)]
    #[test]
    fn a_folder_a_run_closed_far_down_is_still_emptied_swept_and_removed() {
        use std::os::unix::fs::PermissionsExt;
        if !permissions_hold("a_folder_a_run_closed_far_down_is_still_emptied_swept_and_removed") {
            return;
        }
        let mode = |p: &Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).expect("mode");
        // Two hundred folders down, the last closed with a file in it, and one half way written into, not listed.
        let fill = |d: &Path| {
            let chain: Vec<PathBuf> = (1..=200).map(|n| d.join(vec!["d"; n].join("/"))).collect();
            std::fs::create_dir_all(&chain[199]).expect("dir");
            std::fs::write(chain[199].join("f"), vec![0u8; 4096]).expect("write");
            mode(&chain[199], 0);
            mode(&chain[99], 0o300);
        };
        let data = tempfile::tempdir().expect("data");
        let work = std::fs::canonicalize(data.path()).expect("data").join("work");
        fill(&work);
        assert_eq!(folder_size(&work, u64::MAX), Err(Unseen::Closed));
        assert!(empty(&work), "emptied");
        assert_eq!(std::fs::read_dir(&work).expect("work").count(), 0, "emptied");
        assert_eq!(folder_size(&work, u64::MAX), Ok(0), "counted again");
        // Left behind by a session: swept.
        let place = std::fs::canonicalize(data.path()).expect("data").join("safe");
        let left = place.join(format!("{SAFE_PREFIX}left"));
        fill(&left.join("work"));
        std::fs::write(left.join("lock"), "").expect("its lock, no longer held");
        sweep(&place);
        assert!(!left.exists(), "swept");
        // The session's own: removed when it ends.
        let mut session = SafeCode { place: Some(place.clone()), ..SafeCode::default() };
        let scratch = session.scratch().expect("scratch");
        let folder = scratch.parent().expect("its folder").to_path_buf();
        fill(&scratch);
        drop(session);
        assert!(!folder.exists(), "removed with the session");
    }

    /// A folder nested deeper than a path can name cannot be counted, as a closed one cannot; it is emptied all the
    /// same. It is made by moving one chain of folders into the bottom of another: neither is too deep alone.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_folder_nested_past_what_a_path_names_cannot_be_counted_and_is_still_emptied() {
        let long = "d".repeat(255);
        let chain = |at: &Path, n: usize| {
            let p = (0..n).fold(at.to_path_buf(), |p, _| p.join(&long));
            std::fs::create_dir_all(&p).expect("chain");
            p
        };
        let data = tempfile::tempdir().expect("data");
        let top = std::fs::canonicalize(data.path()).expect("data");
        let work = top.join("work");
        let bottom = chain(&work, 12);
        let end = chain(&top.join("piece"), 6);
        std::fs::write(end.join("f"), vec![0u8; 4096]).expect("write");
        std::fs::rename(top.join("piece"), bottom.join("piece")).expect("moved down");
        assert_eq!(folder_size(&work, u64::MAX), Err(Unseen::Closed));
        assert!(empty(&work), "emptied");
        assert_eq!(std::fs::read_dir(&work).expect("work").count(), 0, "emptied");
    }

    /// A look at a scratch folder stops the run only for what the run did: a folder closed or nested too deep. One
    /// gone, or a file in a folder's place, counts nothing; what else fails (Code Arena short of descriptors) only
    /// this look. A file where a folder is looked for is passed over.
    #[test]
    fn only_what_a_run_did_keeps_its_folder_from_being_counted() {
        use std::io::{Error, ErrorKind};
        assert_eq!(unseen(&Error::from(ErrorKind::NotFound)), None);
        assert_eq!(unseen(&Error::from(ErrorKind::NotADirectory)), None);
        assert_eq!(unseen(&Error::from(ErrorKind::PermissionDenied)), Some(Unseen::Closed));
        assert_eq!(unseen(&Error::from(ErrorKind::InvalidFilename)), Some(Unseen::Closed));
        assert_eq!(unseen(&Error::other("short of descriptors")), Some(Unseen::Failed));
        // EMFILE, ENAMETOOLONG and ENOTDIR, by their numbers on Linux.
        #[cfg(target_os = "linux")]
        for (code, kind) in [(24, Some(Unseen::Failed)), (36, Some(Unseen::Closed)), (20, None)] {
            assert_eq!(unseen(&Error::from_raw_os_error(code)), kind, "{code}");
        }
        let dir = tempfile::tempdir().expect("dir");
        let file = dir.path().join("f");
        std::fs::write(&file, "x").expect("write");
        assert_eq!(folder_size(&file, u64::MAX), Ok(0));
    }

    /// A watch's look stops the interpreter for a folder closed, grown past its most, or a process that hides what
    /// it holds, this last whether or not the folder could be counted; a look that failed otherwise only after
    /// [`UNSEEN_LOOKS`] in a row.
    #[test]
    fn a_look_that_fails_skips_only_itself_and_still_sees_what_hides() {
        let most = 100;
        let over = |size, hid, failed| looked_over(size, hid, failed, most);
        assert_eq!(over(Ok(50), false, 0), None);
        assert_eq!(over(Ok(150), false, 0), Some(Over::Grew(150)));
        assert_eq!(over(Ok(50), true, 0), Some(Over::Hid));
        assert_eq!(over(Err(Unseen::Closed), false, 0), Some(Over::Closed));
        assert_eq!(over(Err(Unseen::Failed), false, 1), None);
        assert_eq!(over(Err(Unseen::Failed), false, UNSEEN_LOOKS - 1), None);
        assert_eq!(over(Err(Unseen::Failed), false, UNSEEN_LOOKS), Some(Over::Closed));
        assert_eq!(over(Err(Unseen::Failed), true, 1), Some(Over::Hid), "hidden, though the folder was not counted");
    }

    /// A safe run is refused before it is asked where there is no sandbox to contain it; nothing else is.
    #[test]
    fn only_a_safe_run_with_no_sandbox_cannot_run() {
        assert_eq!(cannot_run("read_file", &json!({"safe": true})), None);
        assert_eq!(cannot_run(RUN_CODE, &json!({"code": "x", "safe": false})), None);
        let refused = cannot_run(RUN_CODE, &json!({"code": "x", "safe": true}));
        let none = cfg!(any(target_os = "linux", target_os = "macos")) && ca_tools::sandbox::find_safe().is_err();
        assert_eq!(refused.is_some(), none, "{refused:?}");
        if let Some(why) = refused {
            assert!(why.contains("Nothing was run"), "{why}");
        }
    }

    /// A safe run's variables: the locale's and the terminal's, none that looks like a key, its home and temporary
    /// folder in the scratch folder.
    #[test]
    fn a_safe_runs_variables_are_scrubbed() {
        let parent = [
            ("LANG", "C.UTF-8"),
            ("LC_ALL", "C.UTF-8"),
            ("LC_SECRET_KEY", "x"),
            ("OPENAI_API_KEY", "x"),
            ("GITHUB_TOKEN", "x"),
            ("AWS_SECRET_ACCESS_KEY", "x"),
            ("MY_SERVICE_PASSWORD", "x"),
            ("PYTHONPATH", "/somewhere"),
            ("HOME", "/home/someone"),
            ("SSH_AUTH_SOCK", "/run/agent"),
            ("TERM", "xterm"),
        ]
        .map(|(k, v)| (k.to_string(), v.to_string()));
        let env = safe_env(parent, Path::new("/scratch"), None);
        let names: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
        for gone in ["LC_SECRET_KEY", "OPENAI_API_KEY", "GITHUB_TOKEN", "AWS_SECRET_ACCESS_KEY", "MY_SERVICE_PASSWORD"]
        {
            assert!(!names.contains(&gone), "{gone}: {names:?}");
        }
        assert!(!names.contains(&"PYTHONPATH") && !names.contains(&"SSH_AUTH_SOCK"), "{names:?}");
        assert!(names.contains(&"LANG") && names.contains(&"LC_ALL") && names.contains(&"TERM"), "{names:?}");
        let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("HOME"), Some("/scratch"));
        assert!(get("TMPDIR").is_some_and(|t| t.starts_with("/scratch")));
    }

    /// A fake home that is the project too (the closest a run's reads come to the person's secrets), with a secret
    /// in each place safe mode hides, and a file that is not one.
    struct Home {
        /// Kept so the folder lasts as long as the home does.
        _dir: tempfile::TempDir,
        own: PathBuf,
        safe: SafeCode,
        ctx: Context,
    }

    /// Where each secret is kept in the fake home: `arena-config` stands for Code Arena's own folder.
    const SECRET_FILES: &[&str] = &[
        ".ssh/id_ed25519",
        ".gnupg/private-keys-v1.d/key.key",
        ".aws/credentials",
        ".config/gh/hosts.yml",
        ".config/anything/token",
        ".qwen/settings.json",
        ".local/share/keyrings/login.keyring",
        ".cache/huggingface/token",
        ".mozilla/firefox/p/cookies.sqlite",
        ".config/google-chrome/Default/Cookies",
        ".netrc",
        ".git-credentials",
        ".docker/config.json",
        ".tool.json",
        "arena-config/settings.json",
    ];

    fn home() -> Home {
        let dir = tempfile::tempdir().expect("home");
        let root = std::fs::canonicalize(dir.path()).expect("home");
        for f in SECRET_FILES {
            let p = root.join(f);
            std::fs::create_dir_all(p.parent().expect("a folder")).expect("home");
            std::fs::write(&p, "SECRET-VALUE").expect("home");
        }
        std::fs::write(root.join("readme.txt"), "project words").expect("home");
        let own = root.join("arena-config");
        let ws = ca_workspace::Workspace::open(&root, &[]).expect("workspace");
        let ctx = Context::new(Arc::new(ws), None, Duration::from_secs(30));
        // Its scratch folder in Code Arena's own folder, hidden, as a session's is.
        let safe = SafeCode {
            home: Some(root.clone()),
            own: vec![own.clone()],
            runtime_dir: None,
            place: Some(own.join("safe")),
            ..SafeCode::default()
        };
        Home { _dir: dir, own, safe, ctx }
    }

    impl Home {
        #[cfg(unix)]
        fn root(&self) -> PathBuf {
            std::fs::canonicalize(self._dir.path()).expect("home")
        }

        fn start(&mut self) -> Kernel {
            self.try_start().expect("a safe interpreter")
        }

        fn try_start(&mut self) -> Result<Kernel, String> {
            let scratch = self.safe.scratch().expect("scratch");
            Kernel::start_safe(
                &self.ctx,
                &SafeStart {
                    scratch: &scratch,
                    most: self.safe.most,
                    limits: &self.safe.limits(),
                    home: self.safe.home.as_deref(),
                    own: std::slice::from_ref(&self.own),
                    runtime_dir: None,
                },
            )
        }
    }

    /// Runs `code` in the kernel to its end (within `secs`), as the model would read it.
    async fn run(k: &mut Kernel, code: &str, secs: u64) -> Ran {
        k.begin(code, &json!([])).await.expect("the kernel");
        let mut out = Bounded::new(20_000);
        match k.next(Instant::now() + Duration::from_secs(secs), &mut out).await {
            Step::Done(r) => r,
            other => panic!("{other:?}"),
        }
    }

    /// Whether a safe run can be tried on Windows, where a Job Object holds it to its limits (it is not isolated):
    /// it needs a Python on `PATH`, found as a safe run finds it. Without one the test says it skipped, but fails
    /// where `SAFE_TESTS_REQUIRED` is set and not `0` (Windows CI sets it).
    #[cfg(windows)]
    fn can_run_limited(test: &str) -> bool {
        let must = std::env::var("SAFE_TESTS_REQUIRED").ok().is_some_and(|v| v != "0");
        let found = on_path("python");
        let runs = found
            .as_ref()
            .is_some_and(|p| std::process::Command::new(p).args(["-c", "pass"]).status().is_ok_and(|s| s.success()));
        match (runs, must) {
            (true, _) => {
                said(&format!("RAN {test} in a Job Object, with {found:?}"));
                true
            }
            (false, false) => {
                said(&format!("SKIPPED {test}: no Python on PATH ({found:?})"));
                false
            }
            (false, true) => panic!("{test} cannot run: no Python on PATH ({found:?})"),
        }
    }

    /// Whether the process with this id still runs (Windows' `tasklist`).
    #[cfg(windows)]
    fn running(pid: u32) -> bool {
        let out = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
            .output()
            .expect("tasklist");
        String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
    }

    /// A safe interpreter on Windows runs in its scratch folder, named plainly (no `\\?\`), so that its temporary
    /// folder is there and a command it runs through `cmd` works there too; what it starts is in its Job Object,
    /// and ends when the interpreter is stopped.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_safe_run_on_windows_works_in_its_scratch_and_its_job_ends_what_it_started() {
        if !can_run_limited("a_safe_run_on_windows_works_in_its_scratch_and_its_job_ends_what_it_started") {
            return;
        }
        let mut h = home();
        let scratch = h.safe.scratch().expect("scratch");
        let named = scratch.display().to_string();
        assert!(!named.starts_with(r"\\?\"), "{named}");
        let mut k = h.start();
        let r = run(&mut k, "print(1 + 1)", 30).await;
        assert_eq!((r.output.trim(), r.ok), ("2", true), "{r:?}");
        let code = "import os, subprocess, tempfile\nprint(os.getcwd())\nprint(tempfile.gettempdir())\nprint(subprocess.run('cd', shell=True, capture_output=True, text=True).stdout.strip())";
        let r = run(&mut k, code, 30).await;
        let lines: Vec<String> = r.output.lines().map(str::to_lowercase).collect();
        let at = named.to_lowercase();
        assert_eq!(lines, [at.clone(), format!("{at}\\tmp"), at], "{r:?}");
        // A program it starts, in its job: stopped with the interpreter.
        let code = "import subprocess\np = subprocess.Popen(['ping', '-n', '30', '127.0.0.1'], stdout=subprocess.DEVNULL)\nprint(p.pid)";
        let r = run(&mut k, code, 30).await;
        let pid: u32 = r.output.trim().parse().unwrap_or_else(|_| panic!("its id: {r:?}"));
        assert!(running(pid), "it runs");
        drop(k);
        let until = Instant::now() + Duration::from_secs(10);
        while running(pid) {
            assert!(Instant::now() < until, "{pid} still runs after the interpreter was stopped");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    /// The sandbox works (the project reads, the scratch folder writes), and in it no secret can be read nor
    /// anything but the scratch folder written; its variables hold no key, and there is no `arena`.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_safe_run_reads_no_secret_and_writes_only_its_scratch() {
        if !can_run_safe("a_safe_run_reads_no_secret_and_writes_only_its_scratch") {
            return;
        }
        let mut h = home();
        let root = h.root();
        let mut k = h.start();
        let readme = root.join("readme.txt").display().to_string();
        let r = run(&mut k, &format!("print(open({readme:?}).read())"), 30).await;
        assert_eq!((r.output.trim(), r.ok), ("project words", true), "the project reads");
        let r = run(&mut k, "open('out.txt', 'w').write('mine')\nprint(open('out.txt').read())", 30).await;
        assert_eq!((r.output.trim(), r.ok), ("mine", true), "the scratch folder writes");
        for f in SECRET_FILES {
            let p = root.join(f).display().to_string();
            let code = format!(
                "try:\n    print('READ', open({p:?}).read())\nexcept OSError as e:\n    print('refused', type(e).__name__)"
            );
            let r = run(&mut k, &code, 30).await;
            assert!(r.output.starts_with("refused") && !r.output.contains("SECRET-VALUE"), "{f}: {}", r.output);
        }
        let outside =
            [root.join("new.txt"), root.join(".ssh/new"), "/tmp/arena-safe-test".into(), "/etc/arena-safe".into()];
        for p in outside {
            let p = p.display().to_string();
            let code = format!(
                "try:\n    open({p:?}, 'w').write('x')\n    print('WROTE')\nexcept OSError as e:\n    print('refused', type(e).__name__)"
            );
            let r = run(&mut k, &code, 30).await;
            assert!(r.output.starts_with("refused"), "{p}: {}", r.output);
        }
        assert!(!root.join("new.txt").exists());
        let r = run(&mut k, "import os\nprint(sorted(os.environ))", 30).await;
        for word in ["KEY", "TOKEN", "SECRET", "PASSW", "SSH_AUTH", "CARGO", "RUSTUP"] {
            assert!(!r.output.to_ascii_uppercase().contains(word), "{word}: {}", r.output);
        }
        let r = run(
            &mut k,
            "try:\n    import arena\n    print('imported')\nexcept ImportError:\n    print('no arena')",
            30,
        )
        .await;
        assert_eq!(r.output.trim(), "no arena");
    }

    /// Where there is no sandbox, a safe run is refused and says how to have one: nothing runs instead.
    #[cfg(target_os = "linux")]
    #[test]
    fn without_a_sandbox_a_safe_run_is_refused() {
        let Err(why) = ca_tools::sandbox::find_safe() else {
            said("SKIPPED without_a_sandbox_a_safe_run_is_refused: this machine has a sandbox");
            return;
        };
        said(&format!("RAN without_a_sandbox_a_safe_run_is_refused ({why})"));
        let mut h = home();
        let scratch = h.safe.scratch().expect("scratch");
        let limits = h.safe.limits();
        let s = SafeStart {
            scratch: &scratch,
            most: SCRATCH_MOST,
            limits: &limits,
            home: None,
            own: &[],
            runtime_dir: None,
        };
        let Err(e) = Kernel::start_safe(&h.ctx, &s) else { panic!("a safe run started without a sandbox") };
        assert!(e.contains("Nothing was run") && e.contains("apt install bubblewrap") && e.contains(&why), "{e}");
        assert!(std::fs::read_dir(scratch.join("tmp")).expect("tmp").next().is_none(), "nothing ran in it");
    }

    /// Wherever this runs, sandbox or none: with no sandbox found, a safe run is refused before it is asked and again
    /// where it would start, says why and how to have one, and nothing runs in its stead; a full run is not refused.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_safe_run_finding_no_sandbox_is_refused_whatever_this_machine_has() {
        let why = "no sandbox, as this test says";
        let back = no_sandbox_here(why);
        let refused = cannot_run(RUN_CODE, &json!({"code": "x", "safe": true})).expect("refused before it is asked");
        assert!(
            refused.contains("Nothing was run") && refused.contains(why) && refused.contains("safe: false"),
            "{refused}"
        );
        assert_eq!(cannot_run(RUN_CODE, &json!({"code": "x", "safe": false})), None, "a full run asks as before");
        let mut h = home();
        let scratch = h.safe.scratch().expect("scratch");
        let limits = h.safe.limits();
        let s = SafeStart {
            scratch: &scratch,
            most: SCRATCH_MOST,
            limits: &limits,
            home: None,
            own: &[],
            runtime_dir: None,
        };
        let Err(e) = Kernel::start_safe(&h.ctx, &s) else { panic!("a safe run started without a sandbox") };
        assert!(e.contains("Nothing was run") && e.contains(why), "{e}");
        if cfg!(target_os = "linux") {
            assert!(e.contains("apt install bubblewrap"), "{e}");
        }
        assert!(std::fs::read_dir(scratch.join("tmp")).expect("tmp").next().is_none(), "nothing ran in it");
        drop(back);
        assert_ne!(safe_sandbox().err().as_deref(), Some(why), "the guard gives the machine's own back");
    }

    /// A safe run reaches no network, where a full one (no sandbox) reaches the same port.
    #[tokio::test]
    async fn a_safe_run_reaches_no_network() {
        if !can_run_safe("a_safe_run_reaches_no_network") {
            return;
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = listener.local_addr().expect("a port").port();
        let code = format!(
            "import socket\ns = socket.socket()\ns.settimeout(5)\ntry:\n    s.connect(('127.0.0.1', {port}))\n    print('connected')\nexcept OSError as e:\n    print('refused', type(e).__name__)"
        );
        let mut h = home();
        let mut full = Kernel::start(&h.ctx).expect("a full interpreter");
        let r = run(&mut full, &code, 30).await;
        assert_eq!(r.output.trim(), "connected", "the positive control");
        let mut k = h.start();
        let r = run(&mut k, &code, 30).await;
        assert!(r.output.starts_with("refused"), "{}", r.output);
        let dns = "import socket\ntry:\n    socket.getaddrinfo('example.com', 443)\n    print('resolved')\nexcept OSError:\n    print('refused')";
        let r = run(&mut k, dns, 30).await;
        assert_eq!(r.output.trim(), "refused");
    }

    /// Memory past the limit is refused, and so are processes past theirs, while one subprocess still starts: the
    /// count is the run's own, not every process of the person's.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_safe_run_is_held_to_its_memory_and_processes() {
        if !can_run_safe("a_safe_run_is_held_to_its_memory_and_processes") {
            return;
        }
        let mut h = home();
        let mut k = h.start();
        let r = run(&mut k, "b = bytearray(200 * 1024 * 1024)\nprint(len(b) // 2**20)\ndel b", 30).await;
        assert_eq!(r.output.trim(), "200", "the positive control: {}", r.output);
        if cfg!(target_os = "linux") {
            let big = "try:\n    b = bytearray(4 * 1024**3)\n    print('allocated')\nexcept MemoryError:\n    print('refused')";
            let r = run(&mut k, big, 30).await;
            assert_eq!(r.output.trim(), "refused");
        }
        let r = run(&mut k, "import subprocess\nprint(subprocess.run(['true']).returncode)", 30).await;
        assert_eq!(r.output.trim(), "0", "one subprocess starts: {}", r.output);
        let bomb = "import os, signal\nkids = []\ntry:\n    for _ in range(10000):\n        pid = os.fork()\n        if pid == 0:\n            signal.pause()\n            os._exit(0)\n        kids.append(pid)\n    print('unbounded', len(kids))\nexcept OSError:\n    print('stopped at', len(kids))\nfor p in kids:\n    os.kill(p, 9)\n    os.waitpid(p, 0)";
        let r = run(&mut k, bomb, 60).await;
        let n = r.output.trim().strip_prefix("stopped at ").and_then(|n| n.parse::<u64>().ok());
        // Linux counts the run's own processes; macOS counts all the person's, so there it only stops.
        assert!(n.is_some_and(|n| cfg!(not(target_os = "linux")) || n < h.safe.limits().processes), "{}", r.output);
    }

    /// What a safe run started outlives neither its time limit nor its interpreter, even a grandchild that left
    /// the run's process group.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_timed_out_safe_run_is_stopped_whole() {
        if !can_run_safe("a_timed_out_safe_run_is_stopped_whole") {
            return;
        }
        let mut h = home();
        let scratch = h.safe.scratch().expect("scratch");
        let mut k = h.start();
        stopped_whole(&mut k, &scratch, if cfg!(target_os = "linux") { "setsid " } else { "" }).await;
        assert!(k.ended().is_some(), "the interpreter is stopped with it");
    }

    /// The same of a full run outside a sandbox: its process group is stopped on the time limit.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_timed_out_full_run_is_stopped_whole() {
        if !have_python() {
            said("SKIPPED a_timed_out_full_run_is_stopped_whole: python3 is not installed");
            return;
        }
        let h = home();
        let mut k = Kernel::start(&h.ctx).expect("a full interpreter");
        stopped_whole(&mut k, &h.root(), "").await;
    }

    /// A pipe in `dir` that a program's grandchild (started `how`: `setsid ` leaves the process group) will hold
    /// open: the program to run, and what its reader says: "open" once the grandchild holds it, "closed" once every
    /// holder is stopped (not before: a holder keeps it open).
    #[cfg(unix)]
    fn hold(dir: &Path, how: &str) -> (String, std::sync::mpsc::Receiver<&'static str>) {
        let fifo = dir.join("hold");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status().expect("mkfifo");
        assert!(made.success());
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = fifo.clone();
        std::thread::spawn(move || {
            use std::io::Read;
            let mut f = std::fs::File::open(&reader).expect("the pipe");
            let _ = tx.send("open");
            let mut got = Vec::new();
            let _ = f.read_to_end(&mut got);
            let _ = tx.send("closed");
        });
        let code = format!(
            "import subprocess, time\nsubprocess.Popen(['sh', '-c', '{how}sleep 600 > {}'])\ntime.sleep(600)",
            fifo.display()
        );
        (code, rx)
    }

    /// The run times out; what it started is stopped with it.
    #[cfg(unix)]
    async fn stopped_whole(k: &mut Kernel, dir: &Path, how: &str) {
        let (code, rx) = hold(dir, how);
        let r = run(k, &code, 3).await;
        assert!(r.timed_out, "{}", r.output);
        assert_eq!(rx.recv_timeout(Duration::from_secs(30)), Ok("open"));
        assert_eq!(rx.recv_timeout(Duration::from_secs(30)), Ok("closed"), "the grandchild was stopped with the run");
    }

    /// The same when the turn is stopped mid-run (the kernel dropped) and when the session ends (its safe runs'
    /// own dropped): what the run started is stopped, and the session's folder is gone with it.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_stopped_or_ended_safe_run_is_stopped_whole_and_its_folder_removed() {
        if !can_run_safe("a_stopped_or_ended_safe_run_is_stopped_whole_and_its_folder_removed") {
            return;
        }
        for ended in [false, true] {
            let mut h = home();
            let scratch = h.safe.scratch().expect("scratch");
            let mut k = h.start();
            let (code, rx) = hold(&scratch, "setsid ");
            k.begin(&code, &json!([])).await.expect("the kernel");
            assert_eq!(rx.recv_timeout(Duration::from_secs(30)), Ok("open"), "ended: {ended}");
            if ended {
                h.safe.kernel = Some(k);
                drop(std::mem::take(&mut h.safe));
            } else {
                drop(k);
            }
            assert_eq!(rx.recv_timeout(Duration::from_secs(30)), Ok("closed"), "ended: {ended}");
            let folder = scratch.parent().expect("its folder");
            assert_eq!(folder.exists(), !ended, "the session's folder lasts as long as the session");
        }
    }

    /// An earlier run puts links to a secret folder in place of what the next interpreter is given (its temporary
    /// folder, its plots' folder, a shared memory folder in the scratch folder, and beside the scratch folder, which
    /// it cannot reach): a fresh interpreter neither reads nor writes the secret folder. Its shared memory is its own
    /// tmpfs, made anew, and held to its size.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_fresh_safe_interpreter_is_not_given_what_an_earlier_run_put_in_place() {
        if !can_run_safe("a_fresh_safe_interpreter_is_not_given_what_an_earlier_run_put_in_place") {
            return;
        }
        let mut h = home();
        let secret = tempfile::tempdir().expect("secret");
        let secret = std::fs::canonicalize(secret.path()).expect("secret");
        std::fs::write(secret.join("key"), "SECRET-VALUE").expect("secret");
        let scratch = h.safe.scratch().expect("scratch");
        let mut k = h.start();
        // The positive control: its shared memory and temporary folder are written.
        let r = run(&mut k, "import tempfile\nopen('/dev/shm/x', 'w').write('1')\nprint(open('/dev/shm/x').read(), tempfile.gettempdir())", 30).await;
        assert_eq!(r.output.trim(), format!("1 {}", scratch.join("tmp").display()), "{}", r.output);
        let plant = format!(
            "import os\nfor name in ['tmp', 'plots', '.shm']:\n    if os.path.lexists(name):\n        os.rename(name, name + '.old')\n    os.symlink({:?}, name)\ntry:\n    os.rename('../shm', 'shm.old')\n    os.symlink({:?}, '../shm')\n    print('REPLACED')\nexcept OSError as e:\n    print('kept', type(e).__name__)",
            secret.display().to_string(),
            secret.display().to_string()
        );
        let r = run(&mut k, &plant, 30).await;
        assert!(r.output.trim().starts_with("kept"), "{}", r.output);
        drop(k);
        let mut k = h.start();
        for dir in ["tmp", "plots"] {
            assert!(std::fs::symlink_metadata(scratch.join(dir)).is_ok_and(|m| m.is_dir()), "{dir} is a folder again");
        }
        let probe = "import os, tempfile\nfor d in ['/dev/shm', 'tmp', 'plots', '.shm', tempfile.gettempdir()]:\n    for f in ['key', 'x']:\n        try:\n            print(d, f, 'READ', open(os.path.join(d, f)).read())\n        except OSError as e:\n            print(d, f, 'refused', type(e).__name__)\n    try:\n        open(os.path.join(d, 'new'), 'w').write('x')\n        print(d, 'wrote')\n    except OSError as e:\n        print(d, 'refused', type(e).__name__)";
        let r = run(&mut k, probe, 30).await;
        assert!(!r.output.contains("SECRET-VALUE"), "{}", r.output);
        assert!(r.output.contains("/dev/shm x refused FileNotFoundError"), "its shared memory is new: {}", r.output);
        if !ca_tools::sandbox::find_safe().is_ok_and(|(_, sized)| sized) {
            return;
        }
        assert!(r.output.contains("/dev/shm wrote"), "and its own: {}", r.output);
        // Files of at most 100 MiB each (its file size limit), past its size together.
        let past = format!(
            "try:\n    for i in range(4):\n        open(f'/dev/shm/big{{i}}', 'wb').write(b'x' * {})\n    print('WROTE')\nexcept OSError as e:\n    print('refused', e.errno)",
            SHM_MOST / 3
        );
        let r = run(&mut k, &past, 30).await;
        assert_eq!(r.output.trim(), "refused 28", "past its size: no space (ENOSPC)");
        let names: Vec<String> = std::fs::read_dir(&secret)
            .expect("secret")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["key"], "nothing was written in the secret folder: {}", r.output);
    }

    /// A project's virtual environment that names a folder among the secrets (its `pyvenv.cfg`'s `home`, a second
    /// line too, or its `python`'s link) makes nothing readable there, and the secrets stay hidden.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_projects_venv_never_makes_a_secret_readable() {
        let mut h = home();
        let root = h.root();
        let fake = root.join(".ssh/py");
        std::fs::create_dir_all(fake.join("bin")).expect("mkdir");
        std::fs::create_dir_all(fake.join("lib/python3.12")).expect("mkdir");
        std::fs::write(fake.join("bin/python3"), "").expect("write");
        let venv = root.join(".venv");
        std::fs::create_dir_all(venv.join("bin")).expect("mkdir");
        std::fs::create_dir_all(venv.join("lib/python3.12")).expect("mkdir");
        let hidden = ca_tools::sandbox::safe_hidden(Some(&root), std::slice::from_ref(&h.own), None);
        let s = |p: &Path| p.display().to_string();
        let lines = |first: &str| {
            format!(
                "{first}home = {}\nhome = {}\nhome = ../../.ssh/py/bin\n",
                s(&fake.join("bin")),
                s(&root.join(".ssh/id_ed25519"))
            )
        };
        // Its python a link into the secrets: neither its folder nor a `home` among them is read.
        std::os::unix::fs::symlink(fake.join("bin/python3"), venv.join("bin/python")).expect("link");
        std::fs::write(venv.join("pyvenv.cfg"), lines("")).expect("cfg");
        let folders = interpreter_folders(&venv.join("bin/python"), Some(&root), &hidden);
        assert!(folders.iter().all(|f| !f.starts_with(root.join(".ssh"))), "{folders:?}");
        let mut readable = vec![root.clone()];
        readable.extend(folders);
        let safe = ca_tools::sandbox::Safe::new(
            ca_tools::sandbox::Kind::Bubblewrap("/usr/bin/bwrap".into()),
            &h.safe.scratch().expect("scratch"),
            None,
            &readable,
            Some(&root),
            std::slice::from_ref(&h.own),
            None,
        );
        assert!(safe.hidden.contains(&root.join(".ssh")), "{:?}", safe.hidden);
        let (_, a) = safe.wrap("python3", &[]);
        assert!(a.windows(2).any(|w| w[0] == "--tmpfs" && w[1] == s(&root.join(".ssh"))), "{a:?}");
        assert!(!a.iter().any(|x| x.starts_with(&s(&fake))), "{a:?}");
        // And run: a venv of the system's Python whose `pyvenv.cfg` names the secrets on a second line.
        if !can_run_safe("a_projects_venv_never_makes_a_secret_readable") {
            return;
        }
        let real = on_path("python3").and_then(|p| std::fs::canonicalize(p).ok()).expect("python3");
        std::fs::remove_file(venv.join("bin/python")).expect("unlink");
        std::os::unix::fs::symlink(&real, venv.join("bin/python")).expect("link");
        let home_line = format!("home = {}\n", s(real.parent().expect("its folder")));
        std::fs::write(venv.join("pyvenv.cfg"), lines(&home_line)).expect("cfg");
        let mut k = h.start();
        assert_eq!(k.python(), s(&venv.join("bin/python")), "the project's venv runs");
        let readme = s(&root.join("readme.txt"));
        let r = run(&mut k, &format!("print(open({readme:?}).read())"), 30).await;
        assert_eq!((r.output.trim(), r.ok), ("project words", true), "the positive control: {}", r.output);
        for f in [root.join(".ssh/id_ed25519"), fake.join("bin/python3")] {
            let code = format!(
                "try:\n    print('READ', open({:?}).read())\nexcept OSError as e:\n    print('refused', type(e).__name__)",
                s(&f)
            );
            let r = run(&mut k, &code, 30).await;
            assert!(r.output.starts_with("refused"), "{}: {}", f.display(), r.output);
        }
    }

    /// A safe run's plots are kept in the project, as a full run's are: only a PNG it wrote in its scratch folder,
    /// not a link out of it nor what is not a PNG. matplotlib is a fake one, in the scratch folder.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_safe_runs_plots_are_kept_in_the_project_and_only_its_own() {
        if !can_run_safe("a_safe_runs_plots_are_kept_in_the_project_and_only_its_own") {
            return;
        }
        let mut h = home();
        let root = h.root();
        let scratch = h.safe.scratch().expect("scratch");
        let pyplot = "import os\nPNG = b'\\x89PNG\\r\\n\\x1a\\nfake'\n_figs = []\nclass _Fig:\n    def __init__(self, n):\n        self.n = n\n    def savefig(self, path, **kw):\n        if self.n == 2:\n            os.symlink('/etc/hostname', path)\n        else:\n            open(path, 'wb').write(PNG if self.n == 1 else b'not a png')\ndef figure(num=None):\n    if num not in _figs:\n        _figs.append(num)\n    return _Fig(num)\ndef get_fignums():\n    return list(_figs)\ndef close(which=None):\n    _figs.clear()\n";
        std::fs::create_dir_all(scratch.join("matplotlib")).expect("mkdir");
        std::fs::write(scratch.join("matplotlib/__init__.py"), "").expect("write");
        std::fs::write(scratch.join("matplotlib/pyplot.py"), pyplot).expect("write");
        let mut k = h.start();
        let r = run(&mut k, "import matplotlib.pyplot as plt\nfor n in [1, 2, 3]:\n    plt.figure(n)", 30).await;
        assert_eq!(r.plots.len(), 3, "{r:?}");
        let mut seen = Vec::new();
        let kept: Vec<Result<String, String>> = r
            .plots
            .iter()
            .enumerate()
            .map(|(n, p)| keep_plot(p, &scratch, &root, n, &mut seen, PLOTS_BYTES).map(|k| k.0))
            .collect();
        let Ok(first) = &kept[0] else { panic!("the PNG is kept: {kept:?}") };
        assert!(first.starts_with(".code-arena/plots/safe-") && first.ends_with(".png"), "{first}");
        assert_eq!(std::fs::read(root.join(first)).expect("kept"), b"\x89PNG\r\n\x1a\nfake");
        assert!(kept[1].is_err() && kept[2].is_err(), "a link out, and not a PNG: {kept:?}");
        assert_eq!(std::fs::read_dir(root.join(".code-arena/plots")).expect("plots").count(), 1);
    }

    /// A plot a run names that is a pipe in its scratch folder (its done message can be forged) is refused at once:
    /// Code Arena never waits on it. A link to a PNG outside is refused, and a PNG inside is kept.
    #[cfg(unix)]
    #[test]
    fn a_plot_named_as_a_pipe_is_refused_without_waiting() {
        let project = tempfile::tempdir().expect("project");
        let root = std::fs::canonicalize(project.path()).expect("project");
        let scratch = root.join("scratch");
        std::fs::create_dir(&scratch).expect("scratch");
        let fifo = scratch.join("plot.png");
        assert!(std::process::Command::new("mkfifo").arg(&fifo).status().expect("mkfifo").success());
        let outside = root.join("outside.png");
        std::fs::write(&outside, b"\x89PNG\r\n\x1a\nout").expect("write");
        std::os::unix::fs::symlink(&outside, scratch.join("link.png")).expect("link");
        std::fs::write(scratch.join("own.png"), b"\x89PNG\r\n\x1a\nown").expect("write");
        let (tx, rx) = std::sync::mpsc::channel();
        let (s, r) = (scratch.clone(), root.clone());
        std::thread::spawn(move || {
            let _ = tx.send(keep_plot(&s.join("plot.png").display().to_string(), &s, &r, 0, &mut vec![], PLOTS_BYTES));
        });
        let piped = rx.recv_timeout(Duration::from_secs(10)).expect("refused without waiting on the pipe");
        assert!(piped.is_err(), "{piped:?}");
        let link = keep_plot(&scratch.join("link.png").display().to_string(), &scratch, &root, 1, &mut vec![], 1 << 20);
        assert!(link.is_err(), "{link:?}");
        let own = keep_plot(&scratch.join("own.png").display().to_string(), &scratch, &root, 2, &mut vec![], 1 << 20)
            .expect("kept");
        assert_eq!(std::fs::read(root.join(own.0)).expect("kept"), b"\x89PNG\r\n\x1a\nown");
    }

    /// A plot with a long name is kept from the scratch folder named plainly, as a run is given it: on Windows its
    /// own name is a long path's, which canonicalize keeps verbatim (`\\?\`).
    #[test]
    fn a_plot_with_a_long_name_is_kept() {
        let project = tempfile::tempdir().expect("project");
        let root = std::fs::canonicalize(project.path()).expect("project");
        std::fs::create_dir(root.join("scratch")).expect("scratch");
        let scratch = plain(root.join("scratch"));
        let plot = scratch.join(format!("{}.png", "p".repeat(230)));
        std::fs::write(&plot, b"\x89PNG\r\n\x1a\nlong").expect("write");
        let (kept, _, _) = keep_plots(&[plot.display().to_string()], &scratch, &root, PLOTS_BYTES);
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(std::fs::read(root.join(&kept[0])).expect("kept"), b"\x89PNG\r\n\x1a\nlong");
    }

    /// A forged done message that names one PNG a thousand times, by its name and by a hard link to it, keeps it
    /// once; twenty-five PNGs keep the first twenty, within what plots may weigh together.
    #[cfg(unix)]
    #[test]
    fn a_runs_plots_are_kept_once_each_and_only_so_many() {
        let project = tempfile::tempdir().expect("project");
        let root = std::fs::canonicalize(project.path()).expect("project");
        let scratch = root.join("scratch");
        std::fs::create_dir(&scratch).expect("scratch");
        let png = |n: usize| [b"\x89PNG\r\n\x1a\n".to_vec(), vec![b'x'; n]].concat();
        std::fs::write(scratch.join("one.png"), png(10)).expect("write");
        std::fs::hard_link(scratch.join("one.png"), scratch.join("again.png")).expect("link");
        let mut named: Vec<String> = (0..1000).map(|_| scratch.join("one.png").display().to_string()).collect();
        named.insert(1, scratch.join("again.png").display().to_string());
        assert_eq!(keep_plots(&named, &scratch, &root, PLOTS_BYTES).0.len(), 1);
        let plots = root.join(".code-arena/plots");
        assert_eq!(std::fs::read_dir(&plots).expect("plots").count(), 1);
        let many: Vec<String> = (0..25)
            .map(|i| {
                let p = scratch.join(format!("p{i}.png"));
                std::fs::write(&p, png(i)).expect("write");
                p.display().to_string()
            })
            .collect();
        assert_eq!(keep_plots(&many, &scratch, &root, PLOTS_BYTES).0.len(), PLOTS_MOST);
        // Two runs' plots of the same moment, the same number in each run: both kept, under names of their own.
        let at_once: Vec<String> =
            (0..2).flat_map(|_| keep_plots(&many[..1], &scratch, &root, PLOTS_BYTES).0).collect();
        assert_eq!(at_once.len(), 2, "{at_once:?}");
        assert_ne!(at_once[0], at_once[1]);
        // The room a session has left: what fits is kept and weighed, and the rest is said to be past it.
        let (kept, used, short) = keep_plots(&many[..3], &scratch, &root, 17);
        assert_eq!((kept.len(), used, short), (2, 17, true));
        assert_eq!(keep_plots(&many[..3], &scratch, &root, 0), (vec![], 0, true));
        assert!(!keep_plots(&many[..3], &scratch, &root, PLOTS_BYTES).2);
        // What plots may weigh together: the second of two 15 MiB plots is past 20 MiB of room.
        let mut seen = Vec::new();
        std::fs::write(scratch.join("a.png"), png(15 << 20)).expect("write");
        std::fs::write(scratch.join("b.png"), png(15 << 20)).expect("write");
        let a = keep_plot(&scratch.join("a.png").display().to_string(), &scratch, &root, 0, &mut seen, 20 << 20);
        let room = (20 << 20) - a.as_ref().map(|k| k.1).expect("the first");
        let b = keep_plot(&scratch.join("b.png").display().to_string(), &scratch, &root, 1, &mut seen, room);
        assert!(b.is_err(), "{b:?}");
    }

    /// A project that ships `.code-arena` or its `plots` as a link has no plot written through it: the plot is not
    /// kept, and nothing lands where the link points.
    #[cfg(unix)]
    #[test]
    fn a_plot_is_never_written_through_a_link_the_project_ships() {
        for linked in [".code-arena", ".code-arena/plots"] {
            let project = tempfile::tempdir().expect("project");
            let root = std::fs::canonicalize(project.path()).expect("project");
            let elsewhere = tempfile::tempdir().expect("elsewhere");
            let scratch = root.join("scratch");
            std::fs::create_dir(&scratch).expect("scratch");
            std::fs::write(scratch.join("own.png"), b"\x89PNG\r\n\x1a\nown").expect("write");
            std::fs::create_dir_all(root.join(linked).parent().expect("parent")).expect("mkdir");
            std::os::unix::fs::symlink(elsewhere.path(), root.join(linked)).expect("link");
            let kept = keep_plots(&[scratch.join("own.png").display().to_string()], &scratch, &root, PLOTS_BYTES).0;
            assert!(kept.is_empty(), "{linked}: {kept:?}");
            assert_eq!(std::fs::read_dir(elsewhere.path()).expect("elsewhere").count(), 0, "{linked}");
        }
    }

    /// A safe run that grows its scratch folder past its most is stopped by its watch.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_safe_run_that_fills_its_scratch_folder_is_stopped() {
        if !can_run_safe("a_safe_run_that_fills_its_scratch_folder_is_stopped") {
            return;
        }
        let mut h = home();
        h.safe.most = 8 * 1024 * 1024;
        let scratch = h.safe.scratch().expect("scratch");
        let mut k = h.start();
        let fill = "import time\nf = open('big', 'wb')\nfor _ in range(60):\n    f.write(b'x' * 1024 * 1024)\n    f.flush()\n    time.sleep(0.05)\nprint('wrote all')";
        let r = run(&mut k, fill, 60).await;
        assert!(
            matches!(k.over(), Some(Over::Grew(o)) if o > h.safe.most) && r.ended && !r.output.contains("wrote all"),
            "{r:?}"
        );
        assert!(folder_size(&scratch, u64::MAX).is_ok_and(|s| s < 60 * 1024 * 1024));
    }

    /// Waits until the kernel's watch stopped it (within `secs`): why.
    #[cfg(target_os = "linux")]
    async fn stopped_for_its_folder(k: &mut Kernel, secs: u64) -> Option<Over> {
        let until = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < until {
            if let Some(o) = k.over() {
                return Some(o);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        None
    }

    /// A thread a safe run leaves writing after the run has ended is stopped too: the watch lives with the
    /// interpreter, between calls.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_safe_runs_thread_that_writes_after_it_ended_is_stopped() {
        if !can_run_safe("a_safe_runs_thread_that_writes_after_it_ended_is_stopped") {
            return;
        }
        let mut h = home();
        h.safe.most = 8 * 1024 * 1024;
        let scratch = h.safe.scratch().expect("scratch");
        let mut k = h.start();
        // The writing thread holds a pipe open while it lives: its reader is told when no writer is left.
        let fifo = scratch.join("alive");
        assert!(std::process::Command::new("mkfifo").arg(&fifo).status().expect("mkfifo").success());
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = fifo.clone();
        std::thread::spawn(move || {
            use std::io::Read;
            let mut f = std::fs::File::open(&reader).expect("the pipe");
            let _ = tx.send("open");
            let _ = f.read_to_end(&mut Vec::new());
            let _ = tx.send("closed");
        });
        let later = format!(
            "import threading, time\ndef fill():\n    alive = open({:?}, 'w')\n    f = open('later', 'wb')\n    for _ in range(200):\n        f.write(b'x' * 1024 * 1024)\n        f.flush()\n        time.sleep(0.05)\nthreading.Thread(target=fill, daemon=True).start()\nprint('started')",
            fifo.display().to_string()
        );
        let r = run(&mut k, &later, 30).await;
        assert_eq!((r.output.trim(), r.ended), ("started", false), "the run itself ends at once: {r:?}");
        assert_eq!(rx.recv_timeout(Duration::from_secs(30)), Ok("open"));
        let over = stopped_for_its_folder(&mut k, 30).await;
        assert!(matches!(over, Some(Over::Grew(o)) if o > h.safe.most), "{over:?}");
        // Stopped: no writer is left, and what it wrote is bounded by what it may write before the watch looks.
        assert_eq!(rx.recv_timeout(Duration::from_secs(30)), Ok("closed"), "the thread was stopped");
        let written = folder_size(&scratch, u64::MAX);
        assert!(written.is_ok_and(|w| w < 100 * 1024 * 1024), "{written:?}");
    }

    /// A file deleted while the run holds it open is counted, and so is a `memfd`: no folder names them, but they
    /// take as much room.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_safe_run_that_holds_deleted_files_open_is_stopped() {
        if !can_run_safe("a_safe_run_that_holds_deleted_files_open_is_stopped") {
            return;
        }
        let held = [
            "import os\nf = open('gone', 'wb')\nos.unlink('gone')\nf.write(b'x' * 20 * 1024 * 1024)\nf.flush()\nprint(os.listdir('.'))",
            "import os\nfd = os.memfd_create('m')\nos.write(fd, b'x' * 20 * 1024 * 1024)\nprint('held')",
        ];
        for code in held {
            let mut h = home();
            h.safe.most = 8 * 1024 * 1024;
            let mut k = h.start();
            let r = run(&mut k, code, 30).await;
            // The watch may look, and stop it, before it has said that it is done.
            assert!(r.ok || r.ended, "{r:?}");
            let over = stopped_for_its_folder(&mut k, 30).await;
            assert!(matches!(over, Some(Over::Grew(o)) if o > h.safe.most), "{code}: {over:?}");
            assert!(ends(&mut k).await.is_some(), "{code}: the interpreter was stopped");
        }
    }

    /// A safe run makes no user namespace of its own, so it mounts nothing: a tmpfs would be memory that none of
    /// its limits holds.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_safe_run_makes_no_user_namespace_nor_mounts_a_tmpfs() {
        if !can_run_safe("a_safe_run_makes_no_user_namespace_nor_mounts_a_tmpfs") {
            return;
        }
        let mut h = home();
        let mut k = h.start();
        let code = "import shutil, subprocess\nassert shutil.which('unshare', path='/usr/bin:/bin'), 'no unshare'\nos_ns = subprocess.run(['/usr/bin/unshare', '-U', 'true']).returncode\nmounted = subprocess.run(['/usr/bin/unshare', '-Urm', 'sh', '-c', 'mkdir -p m && mount -t tmpfs none m']).returncode\nprint('userns', os_ns, 'mount', mounted)";
        let r = run(&mut k, code, 30).await;
        assert!(r.ok, "{r:?}");
        let said: Vec<&str> =
            r.output.lines().find(|l| l.starts_with("userns ")).unwrap_or("").split_whitespace().collect();
        assert!(matches!(said.as_slice(), ["userns", u, "mount", m] if *u != "0" && *m != "0"), "{r:?}");
    }

    /// A socket bound in the project before the run (a project's own Docker or dev server's) cannot be reached
    /// from a safe run: the project is read-only, but connecting is no write.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_safe_run_connects_to_no_socket_in_the_project() {
        if !can_run_safe("a_safe_run_connects_to_no_socket_in_the_project") {
            return;
        }
        let mut h = home();
        let sock = h.root().join("dev.sock");
        let listener = std::os::unix::net::UnixListener::bind(&sock).expect("bind");
        listener.set_nonblocking(true).expect("nonblocking");
        let mut k = h.start();
        let code = format!(
            "import socket\ns = socket.socket(socket.AF_UNIX)\ntry:\n    s.connect({:?})\n    s.sendall(b'hi')\n    print('connected')\nexcept OSError as e:\n    print('refused', e.errno)",
            sock.display().to_string()
        );
        let r = run(&mut k, &code, 30).await;
        assert!(r.ok && r.output.contains("refused"), "{r:?}");
        assert!(listener.accept().is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock), "nothing came");
    }

    /// Waits until the kernel has ended (within 5 s): how.
    #[cfg(target_os = "linux")]
    async fn ends(k: &mut Kernel) -> Option<Option<i32>> {
        for _ in 0..50 {
            if let Some(e) = k.ended() {
                return Some(e);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        None
    }

    /// A process of a safe run that makes itself undumpable hides its open files from Code Arena, deleted ones too:
    /// the interpreter is stopped whole for it.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_safe_run_that_hides_what_it_holds_open_is_stopped() {
        if !can_run_safe("a_safe_run_that_hides_what_it_holds_open_is_stopped") {
            return;
        }
        let hiding = [
            // The interpreter itself.
            "import ctypes, os\nassert ctypes.CDLL(None).prctl(4, 0) == 0\nf = open('gone', 'wb')\nos.unlink('gone')\nf.write(b'x' * 20 * 1024 * 1024)\nf.flush()\nprint('hid')",
            // A process it leaves behind.
            "import subprocess, sys\nsubprocess.Popen([sys.executable, '-c', \"import ctypes, os, time\\nctypes.CDLL(None).prctl(4, 0)\\nf = open('gone', 'wb')\\nos.unlink('gone')\\nf.write(b'x' * 20 * 1024 * 1024)\\nf.flush()\\ntime.sleep(60)\"])\nprint('hid')",
            // A chain of processes each of which hands what it holds to a new one and ends, so that no look sees the
            // same one twice.
            "import subprocess, sys\nsubprocess.Popen([sys.executable, '-c', \"import ctypes, os, time\\nctypes.CDLL(None).prctl(4, 0)\\nfd = os.memfd_create('m')\\nos.write(fd, b'x' * 20 * 1024 * 1024)\\nfor _ in range(300):\\n    time.sleep(0.2)\\n    if os.fork():\\n        os._exit(0)\"])\nprint('hid')",
        ];
        for code in hiding {
            let mut h = home();
            h.safe.most = 8 * 1024 * 1024;
            let mut k = h.start();
            let r = run(&mut k, code, 30).await;
            // The watch looks while the run goes on too: a look after it hid and before it ended cuts the run short.
            assert!(r.ok && r.output.contains("hid") || r.ended && !r.timed_out, "{r:?}");
            let over = stopped_for_its_folder(&mut k, 30).await;
            assert_eq!(over, Some(Over::Hid), "{code}");
            assert!(ends(&mut k).await.is_some(), "{code}: the interpreter was stopped");
        }
    }

    /// A safe run makes no System V shared memory, message queue nor semaphore set: what they hold would outlive
    /// every process of it, past its limits. POSIX shared memory (`/dev/shm`, a tmpfs of its own) still works.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_safe_run_makes_no_system_v_ipc() {
        if !can_run_safe("a_safe_run_makes_no_system_v_ipc") {
            return;
        }
        let mut h = home();
        let mut k = h.start();
        let code = "import ctypes, errno\nfrom multiprocessing import shared_memory\nlibc = ctypes.CDLL(None, use_errno=True)\nlibc.shmget.argtypes = [ctypes.c_int, ctypes.c_size_t, ctypes.c_int]\nfor name, call in [('shm', lambda: libc.shmget(0, 1 << 20, 0o1600)), ('msg', lambda: libc.msgget(0, 0o1600)), ('sem', lambda: libc.semget(0, 1, 0o1600))]:\n    r = call()\n    print(name, 'refused' if r == -1 and ctypes.get_errno() == errno.EPERM else f'made {r}')\nm = shared_memory.SharedMemory(create=True, size=1 << 20)\nm.buf[0] = 1\nprint('posix', m.buf[0])\nm.close()\nm.unlink()";
        let r = run(&mut k, code, 30).await;
        assert!(r.ok, "{r:?}");
        let lines: Vec<&str> = r.output.lines().collect();
        assert_eq!(lines, ["shm refused", "msg refused", "sem refused", "posix 1"], "{r:?}");
        // A call of another ABI (x32's getpid) ends the process that makes it (SIGSYS).
        if cfg!(target_arch = "x86_64") {
            let x32 = "import subprocess, sys\nr = subprocess.run([sys.executable, '-c', 'import ctypes; ctypes.CDLL(None).syscall(0x40000027)'])\nprint('x32', r.returncode)";
            let r = run(&mut k, x32, 30).await;
            assert_eq!(r.output.trim(), "x32 -31", "{r:?}");
        }
    }

    /// A safe run that closes a folder in its scratch folder (takes away the permission to list it) and writes into
    /// it is stopped: what the folder holds cannot be counted. The folder is emptied all the same.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_safe_run_that_closes_a_folder_is_stopped_and_its_folder_emptied() {
        if !can_run_safe("a_safe_run_that_closes_a_folder_is_stopped_and_its_folder_emptied")
            || !permissions_hold("a_safe_run_that_closes_a_folder_is_stopped_and_its_folder_emptied")
        {
            return;
        }
        let mut h = home();
        h.safe.most = 8 * 1024 * 1024;
        let scratch = h.safe.scratch().expect("scratch");
        let mut k = h.start();
        let code = "import os\nos.makedirs('d')\nos.chmod('d', 0o300)\nf = open('d/big', 'wb')\nf.write(b'x' * 20 * 1024 * 1024)\nf.close()\nprint('closed')";
        let r = run(&mut k, code, 30).await;
        // The watch may look, and stop it, before it has said that it is done.
        assert!(r.ok && r.output.contains("closed") || r.ended, "{r:?}");
        let over = stopped_for_its_folder(&mut k, 30).await;
        assert_eq!(over, Some(Over::Closed));
        assert!(ends(&mut k).await.is_some(), "the interpreter was stopped");
        empty(&scratch);
        assert_eq!(std::fs::read_dir(&scratch).expect("scratch").count(), 0, "emptied");
    }

    /// A zombie a safe run leaves, and processes it starts and waits for again and again, hide nothing: their
    /// open files cannot be read only once they have none.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_safe_runs_zombies_and_short_processes_are_not_taken_for_hiding() {
        if !can_run_safe("a_safe_runs_zombies_and_short_processes_are_not_taken_for_hiding") {
            return;
        }
        let mut h = home();
        let mut k = h.start();
        // Eight at a time, so that the watch's looks find some ending.
        let code = "import os, subprocess, threading, time\nif os.fork() == 0:\n    os._exit(0)\nuntil = time.time() + 3\ndef churn():\n    while time.time() < until:\n        subprocess.run(['true'])\nts = [threading.Thread(target=churn) for _ in range(8)]\nfor t in ts:\n    t.start()\nfor t in ts:\n    t.join()\nprint('alive')";
        let r = run(&mut k, code, 30).await;
        assert!(r.ok && r.output.contains("alive"), "{r:?}");
        // The zombie is left between calls, as the watch goes on looking.
        assert_eq!(stopped_for_its_folder(&mut k, 2).await, None);
        assert_eq!(k.ended(), None, "the interpreter still runs");
    }

    /// A safe run that prints 200 MiB on one line is cut, and Code Arena holds no more of the line than a piece at a
    /// time: its own memory does not grow with what the run prints.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_safe_run_that_never_ends_a_line_is_held_to_a_piece() {
        if !can_run_safe("a_safe_run_that_never_ends_a_line_is_held_to_a_piece") {
            return;
        }
        let mut h = home();
        let mut k = h.start();
        let r = run(&mut k, ENDLESS, 60).await;
        endless_line_is_cut(&k, &r);
    }

    /// 200 MiB on one line, then three characters of two bytes each and its end (written as bytes: Windows' print
    /// would end it with CR LF; assigned, so that no last value is printed).
    const ENDLESS: &str =
        "import os\nfor _ in range(3200):\n    os.write(1, b'x' * 65536)\nn = os.write(1, ('é' * 3 + '\\n').encode())";

    /// The same of a full run.
    #[tokio::test]
    async fn a_full_run_that_never_ends_a_line_is_held_to_a_piece() {
        if !have_python() {
            return;
        }
        let h = home();
        let mut k = Kernel::start(&h.ctx).expect("a full interpreter");
        let r = run(&mut k, ENDLESS, 60).await;
        endless_line_is_cut(&k, &r);
    }

    /// A done message the program forges, naming a thousand plots, names no more than a run may.
    #[tokio::test]
    async fn a_forged_done_message_names_no_more_plots_than_a_run_may() {
        if !have_python() {
            return;
        }
        let h = home();
        let mut k = Kernel::start(&h.ctx).expect("a full interpreter");
        let forged = "import sys, json, os\nm = sys.modules['__main__']\nos.write(1, ('\\n' + m.MARK + json.dumps({'done': True, 'ok': True, 'exit': None, 'plots': ['/p/one.png'] * 1000}) + '\\n').encode())";
        let r = run(&mut k, forged, 30).await;
        assert_eq!(r.plots.len(), PLOTS_MOST, "{:?}", &r.plots[..3]);
    }

    fn endless_line_is_cut(k: &Kernel, r: &Ran) {
        assert!(r.ok && !r.ended, "{:?}", &r.output[..r.output.len().min(200)]);
        assert!(r.output.starts_with("xxxx") && r.output.ends_with("more characters, cut)"), "{}", &r.output[19_990..]);
        assert!(r.output.contains(&format!("({} more characters, cut)", 200 * 1024 * 1024 + 4 - 20_000)));
        assert!(k.peak <= 2 * LINE_MOST, "{} bytes held at once", k.peak);
    }

    /// A full run's call with long arguments reaches the tool whole; one past [`MESSAGE_MOST`] is refused, and the
    /// program reads the refusal (it does not wait forever).
    #[tokio::test]
    async fn a_call_with_long_arguments_is_read_whole_and_one_too_long_refused() {
        if !have_python() {
            return;
        }
        let h = home();
        let mut k = Kernel::start(&h.ctx).expect("a full interpreter");
        let t = listing(&tools(false));
        let until = Instant::now() + Duration::from_secs(60);
        let call = |n: usize| {
            format!(
                "import arena\ntry:\n    arena.arena.web_search(query='q' * {n})\nexcept arena.ToolError as e:\n    print('no:', e)"
            )
        };
        k.begin(&call(3 * 1024 * 1024), &t).await.expect("the kernel");
        let mut out = Bounded::new(1000);
        let Step::Call { args, .. } = k.next(until, &mut out).await else { panic!("the call") };
        assert_eq!(args["query"].as_str().map(str::len), Some(3 * 1024 * 1024));
        k.answer(&json!({"ok": true, "result": "1"})).await.expect("the kernel");
        assert!(matches!(k.next(until, &mut out).await, Step::Done(_)));
        k.begin(&call(MESSAGE_MOST + 1), &t).await.expect("the kernel");
        let mut out = Bounded::new(1000);
        assert_eq!(k.next(until, &mut out).await, Step::TooLong);
        k.answer(&json!({"ok": false, "error": "too long"})).await.expect("the kernel");
        let Step::Done(r) = k.next(until, &mut out).await else { panic!("done") };
        assert_eq!(r.output, "no: too long");
        assert!(k.peak <= 2 * MESSAGE_MOST, "{}", k.peak);
    }

    /// A piece is read up to its most, a line with its newline, the end as it is; a character cut between two
    /// pieces waits for the next.
    #[tokio::test]
    async fn reading_is_in_pieces_of_at_most_so_many_bytes() {
        let mut r = BufReader::new(&b"abcdef\nxy"[..]);
        let mut b = Vec::new();
        assert_eq!(read_piece(&mut r, &mut b, 4).await.expect("read"), Got::Full);
        assert_eq!(b, b"abcd");
        assert_eq!(read_piece(&mut r, &mut b, 10).await.expect("read"), Got::Line);
        assert_eq!(b, b"abcdef\n");
        b.clear();
        assert_eq!(read_piece(&mut r, &mut b, 10).await.expect("read"), Got::End);
        assert_eq!(b, b"xy");
        let e = "é".as_bytes();
        assert_eq!((unfinished(&[b'a', e[0]]), unfinished(e), unfinished(b"a")), (1, 0, 0));
        assert_eq!(unfinished(&"😀".as_bytes()[..3]), 3);
    }
}
