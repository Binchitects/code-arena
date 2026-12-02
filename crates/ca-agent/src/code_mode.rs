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
use std::sync::{Arc, RwLock};
use std::time::Duration;

use ca_llm::ToolDef;
use ca_pty::contain::Limits;
use ca_tools::{Context, Kind, Output, Tool};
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
    ca_tools::sandbox::find().err().map(|why| no_sandbox(&why))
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
const OWN: &str = "Code Arena's own";

/// The tools a program may not call: those that run code themselves, wait on or stop commands, hand work on to a
/// sub-agent, or load tools into the requests.
const NOT_FROM_CODE: &[&str] =
    &[RUN_CODE, "command_output", "stop_command", "task", "run_steps", "goal_check", "load_tools"];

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

/// Whether `load_tools` is offered: only while the listed tools are the model's to call.
pub fn loads(mode: ToolMode, tools: &[Arc<dyn Tool>], deferred: &[Arc<dyn Tool>]) -> bool {
    !deferred.is_empty() && !(mode == ToolMode::Code && tools.iter().any(|t| t.def().name == RUN_CODE))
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
                "Run Python in this chat's own interpreter, as a notebook does: variables, imports and data stay from one call to the next (fresh: true starts anew; safe and full runs each have their own). It is the project's virtual environment when it has one (.venv, venv). What it prints comes back, and the value of a last line that is an expression, an error with its line, and the plots it makes (matplotlib).\n\nA safe run (safe: true; here a call is {default} unless it says) works in this session's scratch folder: it reaches no network, writes only there (its working folder, home and temporary folder; plots are kept there), reads the project read-only and the interpreter's own files but nothing else of the person's (no home folder, keys or settings), calls no tools, and is held to at most {limits}, and its scratch folder to {scratch} MiB. {} Use it to compute and to explore data.\n\nA full run (safe: false) asks the person first. It runs in the working directory and the session's sandbox, its plots kept in .code-arena/plots, and in it `import arena` calls this session's tools as functions: arena.tools.search(\"words\") lists them (arena.local.read_file, arena.<server>.<tool>), help(...) tells one's parameters, and each call (keyword arguments) returns the tool's result, a dict or a list when it is JSON; a refused call raises arena.ToolError. Each call is checked as a direct one is (the mode, the rules); at most {MOST_CALLS} in one run. Ask for a full run only to write the project, reach the network, or make many tool calls whose results you only filter or join. Print only what you need.",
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

    /// The person's default put in: the question, the hooks and the policy see whether it runs safe.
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
}

impl Bounded {
    pub fn new(most: usize) -> Bounded {
        Bounded { text: String::new(), kept: 0, most, more: 0 }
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
        let t = self.text.trim_end().to_string();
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
        "install bubblewrap (Debian, Ubuntu: sudo apt install bubblewrap; Fedora: sudo dnf install bubblewrap; Arch: sudo pacman -S bubblewrap; openSUSE: sudo zypper install bubblewrap), and where it is installed but cannot make a sandbox, allow unprivileged user namespaces"
    };
    format!(
        "A safe run needs a sandbox, and there is none here: {why}. Nothing was run. To run safely, {install}. Or run it in full (safe: false), which asks the person first."
    )
}

/// A safe interpreter's own: its scratch folder, shared memory folder and limits, kept by the session's
/// [`SafeCode`].
pub struct SafeStart<'a> {
    pub scratch: &'a Path,
    /// Its shared memory (`/dev/shm` on Linux): beside the scratch folder, in a folder the run never sees.
    pub shm: Option<&'a Path>,
    pub limits: &'a Limits,
    pub home: Option<&'a Path>,
    pub own: &'a [PathBuf],
    pub runtime_dir: Option<&'a Path>,
}

/// The chat's interpreter.
pub struct Kernel {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    /// A safe interpreter's: what its sandbox or Python said before the runner took it over (why it did not start).
    stderr: Option<ChildStderr>,
    mark: String,
    python: String,
    /// Its process group, while it can still be stopped whole (Unix: the interpreter leads it).
    group: Option<u32>,
    /// A safe interpreter's Job Object on Windows: its limits, and every process in it ended when it is dropped.
    #[cfg(windows)]
    job: Option<ca_pty::contain::Job>,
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

impl Kernel {
    /// The interpreter as it is started: without the keys commands never get (`HIDDEN_VARS`), as any command, as the
    /// leader of its own process group.
    fn command(ctx: &Context, py: &str, mark: &str) -> tokio::process::Command {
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
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        for v in ca_tools::HIDDEN_VARS {
            cmd.env_remove(v);
        }
        #[cfg(unix)]
        cmd.process_group(0);
        cmd
    }

    /// A safe interpreter as it is started: in the safe sandbox (Linux, macOS), isolated from the person's Python
    /// settings (`-I`), in its scratch folder with only [`safe_env`]'s variables, held to its limits and the leader
    /// of its own process group. `Err` says why it cannot be.
    fn safe_command(ctx: &Context, py: &str, mark: &str, s: &SafeStart) -> Result<tokio::process::Command, String> {
        // The sandbox first: where there is none, the refusal says so, whatever else is missing.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let kind = ca_tools::sandbox::find().map_err(|why| no_sandbox(&why))?;
        let exe = on_path(py)
            .ok_or_else(|| format!("Could not find {py}: install Python 3, or make the project's .venv."))?;
        let venv =
            exe.parent().and_then(Path::parent).filter(|v| v.join("pyvenv.cfg").is_file()).map(Path::to_path_buf);
        let args: Vec<String> = ["-I", "-B", "-X", "utf8", "-u", "-c", RUNNER].map(String::from).to_vec();
        let exe_s = exe.display().to_string();
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let (program, args) = {
            let mut readable = ctx.workspace.allowed();
            // Never the home folder itself (an interpreter right in it, ~/bin/python3), nor what holds or lies in
            // what is hidden: the project's files name these folders.
            let hidden = ca_tools::sandbox::safe_hidden(s.home, s.own, s.runtime_dir);
            readable.extend(interpreter_folders(&exe, s.home, &hidden));
            ca_tools::sandbox::Safe::new(kind, s.scratch, s.shm, &readable, s.home, s.own, s.runtime_dir)
                .wrap(&exe_s, &args)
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
        }
        #[cfg(target_os = "macos")]
        {
            // macOS counts every process of the person's: theirs now, and the run's own allowance.
            let now = ca_pty::contain::processes_now().unwrap_or(0);
            ca_pty::contain::limit(cmd.as_std_mut(), s.limits, Some(now + s.limits.processes));
        }
        #[cfg(unix)]
        cmd.process_group(0);
        Ok(cmd)
    }

    fn spawned(mut child: Child, mark: String, python: String) -> Result<Kernel, String> {
        let stdin = child.stdin.take().ok_or("the interpreter has no stdin")?;
        let stdout = BufReader::new(child.stdout.take().ok_or("the interpreter has no stdout")?);
        let stderr = child.stderr.take();
        let group = child.id();
        Ok(Kernel {
            child,
            stdin,
            stdout,
            stderr,
            mark,
            python,
            group,
            #[cfg(windows)]
            job: None,
        })
    }

    /// Starts the interpreter in the working directory, in the session's sandbox.
    pub fn start(ctx: &Context) -> Result<Kernel, String> {
        let py = python(ctx.workspace.root());
        let mark = new_mark();
        let child = Self::command(ctx, &py, &mark)
            .spawn()
            .map_err(|e| format!("Could not start {py} ({e}): install Python 3, or make the project's .venv."))?;
        Self::spawned(child, mark, py)
    }

    /// Starts a safe interpreter in its scratch folder (see [`Kernel::safe_command`]).
    pub fn start_safe(ctx: &Context, s: &SafeStart) -> Result<Kernel, String> {
        let py = python(ctx.workspace.root());
        let mark = new_mark();
        // The folders it is given are folders, not links an earlier run put in their place: those bound into its
        // sandbox are made where no run reaches, and those in the scratch folder are made anew.
        for dir in [Some(s.scratch), s.shm].into_iter().flatten() {
            if !std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) {
                return Err(format!("{} is not a folder: nothing was run.", dir.display()));
            }
        }
        for dir in [s.scratch.join("tmp"), s.scratch.join("plots")] {
            if std::fs::symlink_metadata(&dir).is_ok_and(|m| !m.is_dir()) {
                std::fs::remove_file(&dir).map_err(|e| format!("Could not remove {} ({e}).", dir.display()))?;
            }
            std::fs::create_dir_all(&dir).map_err(|e| format!("Could not make {} ({e}).", dir.display()))?;
        }
        #[cfg(windows)]
        let job = ca_pty::contain::Job::new(s.limits).map_err(|e| format!("Could not make a Job Object ({e})."))?;
        let child = Self::safe_command(ctx, &py, &mark, s)?
            .spawn()
            .map_err(|e| format!("Could not start {py} ({e}): install Python 3, or make the project's .venv."))?;
        #[allow(unused_mut)]
        let mut k = Self::spawned(child, mark, py)?;
        // In its job before it is given a program: until then the runner only reads, and starts nothing.
        #[cfg(windows)]
        {
            if let Some(pid) = k.child.id() {
                job.assign(pid).map_err(|e| format!("Could not hold the interpreter to its limits ({e})."))?;
            }
            k.job = Some(job);
        }
        Ok(k)
    }

    /// The Python it runs.
    pub fn python(&self) -> &str {
        &self.python
    }

    /// Stops it and everything it started: its process group (while it is still known: an interpreter not yet
    /// waited for keeps its id from being anyone else's), its job on Windows, the interpreter itself.
    fn stop(&mut self) {
        #[cfg(unix)]
        if let Some(g) = self.group.take() {
            ca_pty::contain::kill_group(g);
        }
        #[cfg(windows)]
        if let Some(j) = &self.job {
            j.kill();
        }
        let _ = self.child.start_kill();
    }

    /// Whether it still runs; its exit code when it has ended. Its process group is not stopped then: once the
    /// interpreter is waited for, its id may be another's (a safe run's sandbox ends what it left running anyway).
    pub fn ended(&mut self) -> Option<Option<i32>> {
        match self.child.try_wait() {
            Ok(Some(s)) => {
                self.group = None;
                self.stop();
                Some(s.code())
            }
            Ok(None) => None,
            Err(_) => Some(None),
        }
    }

    /// What a safe interpreter's sandbox or Python said before it ended (why it did not start), cut short.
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
    /// interpreter is stopped then).
    pub async fn next(&mut self, until: Instant, out: &mut Bounded) -> Step {
        // The line before a message is the runner's own (it begins each on a new line): an empty one is not the
        // program's.
        let mut blank = false;
        loop {
            // Bytes, not text: a command the program runs may print what is not UTF-8.
            let mut bytes = Vec::new();
            let read = tokio::time::timeout_at(until, self.stdout.read_until(b'\n', &mut bytes)).await;
            let line = String::from_utf8_lossy(&bytes).into_owned();
            match read {
                Err(_) => {
                    self.stop();
                    return Step::Done(Ran { output: out.text(), ended: true, timed_out: true, ..Ran::default() });
                }
                Ok(Err(_)) | Ok(Ok(0)) => {
                    if blank {
                        out.push("\n");
                    }
                    // Its output closed: the interpreter ended, or closed it; what it started goes with it.
                    self.stop();
                    let said = self.said().await;
                    if !said.is_empty() {
                        out.push(&format!("\n{said}"));
                    }
                    return Step::Done(Ran { output: out.text(), ended: true, ..Ran::default() });
                }
                Ok(Ok(_)) => {}
            }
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
                        plots: v["plots"]
                            .as_array()
                            .map(|p| p.iter().filter_map(Value::as_str).map(str::to_string).collect())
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
    /// The most its scratch folder and shared memory may hold ([`SCRATCH_MOST`]).
    pub most: u64,
    kernel: Option<Kernel>,
    /// The session's own folder, which no run sees: the scratch folder (`work`) and the shared memory (`shm`) in it.
    folder: Option<tempfile::TempDir>,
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
            kernel: None,
            folder: None,
        }
    }
}

impl SafeCode {
    /// The `run_code` tool, its default and limits this one's.
    pub fn tool(&self) -> RunCode {
        RunCode { safe: self.default.clone(), limits: self.limits.clone() }
    }

    /// The limits a new interpreter starts with.
    pub fn limits(&self) -> Limits {
        self.limits.read().map(|l| *l).unwrap_or_default()
    }

    /// The session's own folder, made at the first safe run (the person's alone), where it really is.
    fn folder(&mut self) -> Result<PathBuf, String> {
        if self.folder.is_none() {
            let made = |e: std::io::Error| format!("Could not make a scratch folder for safe runs ({e}).");
            let mut b = tempfile::Builder::new();
            b.prefix("code-arena-safe-");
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
            for sub in ["work", "shm"] {
                std::fs::create_dir(d.path().join(sub)).map_err(made)?;
            }
            self.folder = Some(d);
        }
        let d = self.folder.as_ref().map(|d| d.path().to_path_buf()).unwrap_or_default();
        Ok(std::fs::canonicalize(&d).unwrap_or(d))
    }

    /// The scratch folder, made at the first safe run: the only one a safe run writes, and sees of the session's
    /// own folder.
    pub fn scratch(&mut self) -> Result<PathBuf, String> {
        Ok(self.folder()?.join("work"))
    }

    /// The shared memory folder, beside the scratch folder.
    pub fn shm(&mut self) -> Result<PathBuf, String> {
        Ok(self.folder()?.join("shm"))
    }
}

/// The most a safe run's scratch folder and shared memory may hold together: a run that grows them past it (or past
/// what they held when it began, when that is more) is stopped.
pub const SCRATCH_MOST: u64 = 1024 * 1024 * 1024;

/// How often the scratch folder's size is looked at while a safe run runs.
const SCRATCH_EVERY: Duration = Duration::from_millis(500);

/// What a folder holds, its links not followed: each file's size and a block for every entry (so that many empty
/// files count too); once past `most`, what was counted so far.
fn folder_size(dir: &Path, most: u64) -> u64 {
    let mut total = 0u64;
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(m) = std::fs::symlink_metadata(e.path()) else { continue };
            total = total.saturating_add(4096);
            if m.is_dir() {
                todo.push(e.path());
            } else {
                total = total.saturating_add(m.len());
            }
            if total > most {
                return total;
            }
        }
    }
    total
}

/// `kernel.next`, with the session's own folder (`folder`) looked at every [`SCRATCH_EVERY`] while it waits: once
/// it holds more than `most`, the interpreter is stopped whole, and its size is given.
async fn next_within(
    kernel: &mut Kernel,
    until: Instant,
    out: &mut Bounded,
    folder: Option<(&Path, u64)>,
) -> (Step, Option<u64>) {
    let Some((folder, most)) = folder else { return (kernel.next(until, out).await, None) };
    let over = {
        let next = kernel.next(until, out);
        tokio::pin!(next);
        let mut every = tokio::time::interval(SCRATCH_EVERY);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                step = &mut next => return (step, None),
                _ = every.tick() => {
                    let f = folder.to_path_buf();
                    let size = tokio::task::spawn_blocking(move || folder_size(&f, most)).await.unwrap_or(0);
                    if size > most {
                        break size;
                    }
                }
            }
        }
    };
    kernel.stop();
    (Step::Done(Ran { output: out.text(), ended: true, ..Ran::default() }), Some(over))
}

/// The most a safe run's plot may weigh to be kept in the project.
const PLOT_MOST: u64 = 20 * 1024 * 1024;

/// A safe run's plot kept in the project's `plots` folder, as a full run's are: only a regular file that really is
/// in the scratch folder (`scratch`, where it really is), a PNG, of at most [`PLOT_MOST`]. Its path from the
/// project's top (`root`), or why not. What the run named is never waited on (a pipe), and what was read is the
/// file still there once it is read: nothing is read through a link a process the run left put in its path.
fn keep_plot(named: &str, scratch: &Path, root: &Path, n: usize) -> Result<String, String> {
    use std::io::Read;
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
    let mut bytes = Vec::new();
    (&mut f).take(PLOT_MOST + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    let png = bytes.len() as u64 <= PLOT_MOST && bytes.starts_with(b"\x89PNG\r\n\x1a\n");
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
    let plots = root.join(".code-arena").join("plots");
    std::fs::create_dir_all(&plots).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis();
    let name = format!("safe-{stamp}-{n}.png");
    std::fs::write(plots.join(&name), &bytes).map_err(|e| e.to_string())?;
    Ok(format!(".code-arena/plots/{name}"))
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

    /// Runs a `run_code` call (allowed already): its program in the chat's interpreter, each tool it calls checked
    /// as a direct call is.
    pub(crate) async fn run_code(&mut self, call_id: &str, args: &Value, events: &mut dyn Events) -> Output {
        let Some(code) = args["code"].as_str().filter(|c| !c.trim().is_empty()) else {
            return Output::error("code is required: the Python to run.");
        };
        let fresh = args["fresh"] == true;
        let safe = is_safe(args);
        let (scratch, shm) = if safe {
            match (self.safe_code.scratch(), self.safe_code.shm()) {
                (Ok(s), Ok(m)) => (Some(s), Some(m)),
                (Err(e), _) | (_, Err(e)) => return Output::error(e),
            }
        } else {
            (None, None)
        };
        let limits = self.safe_code.limits();
        // Taken out while it runs: a turn stopped meanwhile drops it, and the interpreter with it (and all it
        // started). Safe and full runs each have their own.
        let mut kernel = if safe { self.safe_code.kernel.take() } else { self.kernel.take() };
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
        let started = match (kernel, &scratch) {
            (Some(k), _) => Ok(k),
            (None, Some(dir)) => Kernel::start_safe(
                &self.ctx,
                &SafeStart {
                    scratch: dir,
                    shm: shm.as_deref(),
                    limits: &limits,
                    home: self.safe_code.home.as_deref(),
                    own: &self.safe_code.own,
                    runtime_dir: self.safe_code.runtime_dir.as_deref(),
                },
            ),
            (None, None) => Kernel::start(&self.ctx),
        };
        let mut kernel = match started {
            Ok(k) => k,
            Err(e) => return Output::error(e),
        };
        // A safe run calls no tools: none are listed to it, and a call it makes anyway is refused.
        let tools = if safe { vec![] } else { self.code_tools() };
        if let Err(e) = kernel.begin(code, &listing(&tools)).await {
            return Output::error(format!("{} did not take the program ({e}).", kernel.python()));
        }
        let secs = args["timeout_seconds"].as_u64().unwrap_or(120).clamp(1, 600);
        let mut until = Instant::now() + Duration::from_secs(secs);
        let mut out = Bounded::new(MOST_CHARS);
        let mut calls: Vec<String> = Vec::new();
        let mut wrote = Vec::new();
        // A safe run may grow the session's own folder up to its most (or not at all, when it holds more already).
        let folder = scratch.as_ref().and_then(|s| s.parent()).map(Path::to_path_buf);
        let most = match &folder {
            Some(f) => {
                let f = f.clone();
                let now = tokio::task::spawn_blocking(move || folder_size(&f, u64::MAX)).await.unwrap_or(0);
                self.safe_code.most.max(now)
            }
            None => 0,
        };
        let mut over = None;
        let ran = loop {
            let (step, past) = next_within(&mut kernel, until, &mut out, folder.as_deref().map(|f| (f, most))).await;
            over = over.or(past);
            match step {
                Step::Done(r) => break r,
                Step::Call { .. } if safe => {
                    let no = json!({"ok": false, "error": "A safe run calls no tools: run it in full (safe: false) to call them, which asks the person first."});
                    if kernel.answer(&no).await.is_err() {
                        continue;
                    }
                }
                Step::Call { name, args } => {
                    let began = Instant::now();
                    let answer =
                        self.answer_from_code(call_id, &tools, calls.len(), &name, args, events, &mut wrote).await;
                    calls.push(name);
                    // The time the person took to answer is not the program's.
                    until += began.elapsed();
                    if kernel.answer(&answer).await.is_err() {
                        continue;
                    }
                }
            }
        };
        let exit_code = if ran.ended { kernel.ended().flatten() } else { None };
        let root = self.ctx.workspace.root().to_path_buf();
        let shown: Vec<String> = match &scratch {
            // A safe run's plots are kept in the project as a full run's are: only its own (PNGs in its scratch
            // folder), copied by Code Arena, which the run cannot make read anything else.
            Some(s) => ran.plots.iter().enumerate().filter_map(|(n, p)| keep_plot(p, s, &root, n).ok()).collect(),
            None => ran
                .plots
                .iter()
                .filter(|p| Path::new(p).is_file())
                .map(|p| {
                    Path::new(p).strip_prefix(&root).map(|r| r.display().to_string()).unwrap_or_else(|_| p.clone())
                })
                .collect(),
        };
        if !ran.ended {
            if safe {
                self.safe_code.kernel = Some(kernel);
            } else {
                self.kernel = Some(kernel);
            }
        }
        let mut text = result_text(&anew, &ran, &shown, &calls, secs, exit_code);
        if let Some(size) = over {
            text.push_str(&format!(
                "\n[its scratch folder grew past {} MiB ({} MiB): the interpreter was stopped. Delete what it does not need there in the next run]",
                most / (1024 * 1024),
                size / (1024 * 1024)
            ));
        }
        if let Some(dir) = &scratch {
            text.push_str(&safe_line(dir, &limits, ran.ended && !ran.timed_out && over.is_none()));
        }
        Output { text, is_error: !ran.ok, wrote, whole: None }
    }

    /// A tool a program called: checked as a direct call is (the hooks, the mode, the rules, the question), and run
    /// with the context of the `run_code` call. The answer the program reads.
    #[allow(clippy::too_many_arguments)]
    async fn answer_from_code(
        &mut self,
        call_id: &str,
        tools: &[Arc<dyn Tool>],
        made: usize,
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
        let mut args = if args.is_object() { args } else { json!({}) };
        let pre = Self::pre_tool(&self.hooks.clone(), name, &args, events).await;
        if let Some(why) = pre.block {
            return refused(format!("A hook blocked this call: {why}"));
        }
        if let Some(u) = pre.updated_input {
            args = u;
        }
        // The person's fixed arguments and defaults, as a direct call has them.
        args = tool.given(args);
        let subject = tool.subject(&args);
        let said = Call { id: call_id, name, subject: &subject, arguments: &args };
        if let Err(why) = self.allow(tool.kind(), &said, pre.permission.as_deref(), events).await {
            return refused(why);
        }
        let line: String = subject.lines().next().unwrap_or("").chars().take(70).collect();
        events.tool_progress(call_id, (made + 1) as f64, None, &format!("↳ {name} {line}"));
        let ctx = for_code(&self.ctx, call_id);
        let mut o = tool.run(args.clone(), &ctx).await;
        let words = self.post_tool(name, &args, &o, events).await;
        o.text.push_str(&words);
        for w in &o.wrote {
            if !wrote.contains(w) {
                wrote.push(w.clone());
            }
        }
        if o.is_error { refused(o.text) } else { json!({"ok": true, "result": o.text}) }
    }
}

/// What a tool a program calls runs with: the call's context, and no result budget, since the program reads all a
/// read gives (a range whole, as asked) and only what it prints reaches the model, within the run's own bound.
fn for_code(ctx: &Context, call_id: &str) -> Context {
    let mut ctx = ctx.clone();
    ctx.call = Some(call_id.to_string());
    ctx.result_chars = usize::MAX;
    ctx
}

/// A line on the tests' own stderr, past libtest's capture (which keeps a passing test's `eprintln!` from showing).
#[cfg(test)]
pub(crate) fn said(line: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "{line}");
}

/// The safe-run tests need Python and a sandbox. Without them they say why they did not run, but only where
/// bubblewrap is not installed (or on Windows, whose safe runs are not isolated): bubblewrap installed but unable to
/// make a sandbox fails them. `SAFE_TESTS_REQUIRED` set fails them where anything is missing (scripts/in-builder.sh
/// sets it, and Linux CI where bubblewrap can make a sandbox); set to `0`, it lets them skip where there is no sandbox
/// at all (Linux CI where bubblewrap cannot make one).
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
        (ca_tools::sandbox::find().err(), !must && (unusable_skips || !installed))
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
        assert!(!loads(ToolMode::Code, &t, &listed));
        assert!(loads(ToolMode::Both, &t, &listed));
        assert!(!loads(ToolMode::Both, &t, &[]));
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
        let cmd = Kernel::command(&ctx, "python3", "mark");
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
        // Windows' Python ends a printed line with CR LF.
        assert_eq!((r.output.replace("\r\n", "\n").as_str(), r.ok), ("hi\n42", true));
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
    /// scratch folder and the shared memory side by side in it, and goes with the session.
    #[cfg(unix)]
    #[test]
    fn the_sessions_safe_folder_is_the_persons_alone_and_goes_with_it() {
        use std::os::unix::fs::PermissionsExt;
        let data = tempfile::tempdir().expect("data");
        let place = std::fs::canonicalize(data.path()).expect("data").join("safe");
        let mut safe = SafeCode { place: Some(place.clone()), ..SafeCode::default() };
        let (scratch, shm) = (safe.scratch().expect("scratch"), safe.shm().expect("shm"));
        let folder = scratch.parent().expect("its folder").to_path_buf();
        assert_eq!((folder.parent(), shm.parent()), (Some(place.as_path()), Some(folder.as_path())));
        assert!(scratch.is_dir() && shm.is_dir());
        let mode = std::fs::metadata(&folder).expect("folder").permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "{mode:o}");
        drop(safe);
        assert!(!folder.exists() && place.is_dir());
    }

    /// A safe run is refused before it is asked where there is no sandbox to contain it; nothing else is.
    #[test]
    fn only_a_safe_run_with_no_sandbox_cannot_run() {
        assert_eq!(cannot_run("read_file", &json!({"safe": true})), None);
        assert_eq!(cannot_run(RUN_CODE, &json!({"code": "x", "safe": false})), None);
        let refused = cannot_run(RUN_CODE, &json!({"code": "x", "safe": true}));
        let none = cfg!(any(target_os = "linux", target_os = "macos")) && ca_tools::sandbox::find().is_err();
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
        dir: tempfile::TempDir,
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
        Home { dir, own, safe, ctx }
    }

    impl Home {
        fn root(&self) -> PathBuf {
            std::fs::canonicalize(self.dir.path()).expect("home")
        }

        fn start(&mut self) -> Kernel {
            self.try_start().expect("a safe interpreter")
        }

        fn try_start(&mut self) -> Result<Kernel, String> {
            let scratch = self.safe.scratch().expect("scratch");
            let shm = self.safe.shm().expect("shm");
            Kernel::start_safe(
                &self.ctx,
                &SafeStart {
                    scratch: &scratch,
                    shm: Some(&shm),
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
            Step::Call { name, .. } => panic!("a call of {name}"),
        }
    }

    /// The sandbox works (the project reads, the scratch folder writes), and in it no secret can be read nor
    /// anything but the scratch folder written; its variables hold no key, and there is no `arena`.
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
        let Err(why) = ca_tools::sandbox::find() else {
            said("SKIPPED without_a_sandbox_a_safe_run_is_refused: this machine has a sandbox");
            return;
        };
        said(&format!("RAN without_a_sandbox_a_safe_run_is_refused ({why})"));
        let mut h = home();
        let scratch = h.safe.scratch().expect("scratch");
        let limits = h.safe.limits();
        let s = SafeStart { scratch: &scratch, shm: None, limits: &limits, home: None, own: &[], runtime_dir: None };
        let Err(e) = Kernel::start_safe(&h.ctx, &s) else { panic!("a safe run started without a sandbox") };
        assert!(e.contains("Nothing was run") && e.contains("apt install bubblewrap") && e.contains(&why), "{e}");
        assert!(std::fs::read_dir(scratch.join("tmp")).expect("tmp").next().is_none(), "nothing ran in it");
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
    #[cfg(unix)]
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
    /// folder, its plots' folder, a shared memory folder in the scratch folder, and the session's own shared memory
    /// folder, which it cannot reach): a fresh interpreter neither reads nor writes the secret folder.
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
        assert!(r.output.contains("/dev/shm x READ 1"), "its own shared memory is still its own: {}", r.output);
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
        let kept: Vec<Result<String, String>> =
            r.plots.iter().enumerate().map(|(n, p)| keep_plot(p, &scratch, &root, n)).collect();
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
            let _ = tx.send(keep_plot(&s.join("plot.png").display().to_string(), &s, &r, 0));
        });
        let piped = rx.recv_timeout(Duration::from_secs(10)).expect("refused without waiting on the pipe");
        assert!(piped.is_err(), "{piped:?}");
        let link = keep_plot(&scratch.join("link.png").display().to_string(), &scratch, &root, 1);
        assert!(link.is_err(), "{link:?}");
        let own = keep_plot(&scratch.join("own.png").display().to_string(), &scratch, &root, 2).expect("kept");
        assert_eq!(std::fs::read(root.join(own)).expect("kept"), b"\x89PNG\r\n\x1a\nown");
    }

    /// A safe run that grows its scratch folder past its most is stopped, and says so.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_safe_run_that_fills_its_scratch_folder_is_stopped() {
        if !can_run_safe("a_safe_run_that_fills_its_scratch_folder_is_stopped") {
            return;
        }
        let mut h = home();
        let folder = h.safe.scratch().expect("scratch").parent().expect("its folder").to_path_buf();
        let mut k = h.start();
        let fill = "import time\nf = open('big', 'wb')\nfor _ in range(60):\n    f.write(b'x' * 1024 * 1024)\n    f.flush()\n    time.sleep(0.05)\nprint('wrote all')";
        k.begin(fill, &json!([])).await.expect("the kernel");
        let mut out = Bounded::new(20_000);
        let most = 8 * 1024 * 1024;
        let until = Instant::now() + Duration::from_secs(60);
        let (step, over) = next_within(&mut k, until, &mut out, Some((&folder, most))).await;
        let Step::Done(r) = step else { panic!("a call") };
        assert!(over.is_some_and(|o| o > most) && r.ended && !r.output.contains("wrote all"), "{over:?} {r:?}");
        assert!(folder_size(&folder, u64::MAX) < 60 * 1024 * 1024);
    }
}
