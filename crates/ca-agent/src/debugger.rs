//! `debug_test`: a question about a failing test or program, answered with a debugger by a helper.
//!
//! The main agent never handles the debugger. It names a command, the lines to stop at, what to look at and the
//! question; a helper agent that has one compact debugger tool ([`Stepper`]) and nothing else steps through the program
//! and reports in [`REPORT`] characters at most. The program is started by a [`Debugger`] of the session's, once the
//! person allowed the command, and it is ended on every way out: the report, an error, a stopped turn, a limit.
//!
//! What the helper evaluates is no command the person was shown, so it is held to plain expressions ([`plain`]): names,
//! members, items, arithmetic and comparisons, with no call but a few that only look, and no assignment.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ca_llm::ToolDef;
use ca_tools::{Context, Kind, Output, Tool};
use serde_json::{Value, json};

use crate::task::{Crew, TaskTool};

pub const NAME: &str = "debug_test";

/// The most characters of the helper's report.
pub const REPORT: usize = 1500;

/// The most characters of one look at the program.
const LOOK: usize = 1500;

/// The most lines to stop at, and expressions shown at each stop.
const MOST: usize = 8;

/// The smallest window, in tokens, it is offered in.
pub const LEAST_WINDOW: u64 = 32_000;

/// What is to be debugged.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ask {
    pub command: String,
    /// Whole paths, and lines from 1.
    pub stop_at: Vec<(PathBuf, usize)>,
    pub show: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Move {
    Continue,
    Next,
    In,
    Out,
    Stack,
    Eval(String),
}

/// Who starts programs under a debugger.
#[async_trait::async_trait]
pub trait Debugger: Send + Sync {
    /// The program started and run to its first stop: it, and what is seen there.
    async fn start(&self, ask: &Ask, ctx: &Context) -> Result<(Arc<dyn Debugging>, String), String>;
}

/// A program under the debugger.
#[async_trait::async_trait]
pub trait Debugging: Send + Sync {
    /// Moves it, or looks, and says what is seen then.
    async fn go(&self, m: Move) -> Result<String, String>;
    /// Ends it with all it started, without holding the caller up.
    fn end(&self);
}

/// Ends the program whatever way the call ends.
struct Ending(Arc<dyn Debugging>);

impl Drop for Ending {
    fn drop(&mut self) {
        self.0.end();
    }
}

/// Whether an expression only looks: no assignment, and no call but of what measures or prints a value.
pub fn plain(e: &str) -> bool {
    const LOOKS: &[&str] = &["len", "type", "repr", "str", "sizeof", "abs", "min", "max", "sum", "sorted", "list"];
    if e.trim().is_empty() || e.len() > 200 || e.contains(['\n', '\r']) {
        return false;
    }
    let c: Vec<char> = e.chars().collect();
    let word_before = |i: usize| -> String {
        let end = c[..i].iter().rposition(|x| !x.is_whitespace()).map_or(0, |n| n + 1);
        let from = c[..end].iter().rposition(|x| !(x.is_alphanumeric() || *x == '_')).map_or(0, |n| n + 1);
        // `a.len(` and `$shell(` are others' calls.
        let whole = from > 0 && matches!(c[from - 1], '.' | '$' | ':' | '>');
        if whole { "?".into() } else { c[from..end].iter().collect() }
    };
    for (i, x) in c.iter().enumerate() {
        let (before, after) = (i.checked_sub(1).map(|n| c[n]), c.get(i + 1).copied());
        match x {
            '=' if after == Some('=') || matches!(before, Some('=' | '!' | '<' | '>')) => {
                // `<<=` and `>>=` assign.
                if i > 1 && matches!((c[i - 2], c[i - 1]), ('<', '<') | ('>', '>')) {
                    return false;
                }
            }
            '=' => return false,
            '+' | '-' if after == Some(*x) => return false,
            ';' | '`' | '{' | '}' | '\\' => return false,
            '!' if after != Some('=') => return false,
            '(' => {
                let w = word_before(i);
                // A closing bracket before it calls what it closes.
                let called = c[..i]
                    .iter()
                    .rev()
                    .find(|x| !x.is_whitespace())
                    .is_some_and(|x| matches!(x, ')' | ']' | '"' | '\''));
                let operator = matches!(w.as_str(), "" | "and" | "or" | "not" | "in" | "is" | "if" | "else");
                if called || !(operator || LOOKS.contains(&w.as_str())) {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}

fn cut(text: &str, most: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= most {
        return text.to_string();
    }
    let mut out: String = text.chars().take(most - 1).collect();
    out.push('…');
    out
}

/// The main agent's tool.
pub struct DebugTest {
    pub debugger: Arc<dyn Debugger>,
    pub crew: Arc<Mutex<Option<Crew>>>,
}

impl DebugTest {
    fn ask(args: &Value, ctx: &Context) -> Result<Ask, String> {
        let command = args["test_command"].as_str().unwrap_or("").trim().to_string();
        if command.is_empty() {
            return Err("test_command is missing: the one program to debug, with its arguments".into());
        }
        let texts = |k: &str| -> Vec<String> {
            args[k].as_array().into_iter().flatten().filter_map(Value::as_str).map(|s| s.trim().to_string()).collect()
        };
        let mut stop_at = Vec::new();
        for s in texts("stop_at") {
            let at = s.rsplit_once(':').and_then(|(f, l)| Some((f, l.parse::<usize>().ok().filter(|l| *l > 0)?)));
            let Some((file, line)) = at else {
                return Err(format!("stop_at holds \"file:line\", not {}", cut(&s, 80)));
            };
            let real = ctx.workspace.resolve(file).map_err(|e| e.to_string())?;
            let lines = std::fs::read_to_string(&real).map_err(|_| format!("{file} is no text file"))?.lines().count();
            if line > lines {
                return Err(format!("{file} has {lines} lines: there is no line {line}"));
            }
            stop_at.push((real, line));
        }
        if stop_at.is_empty() || stop_at.len() > MOST {
            return Err(format!("stop_at names 1 to {MOST} lines to stop at: [\"src/a.py:12\"]"));
        }
        let show = texts("show");
        if show.len() > MOST {
            return Err(format!("show holds {MOST} expressions at most"));
        }
        if let Some(e) = show.iter().find(|e| !plain(e)) {
            return Err(format!("show holds expressions that only look (no calls, no assignments): {}", cut(e, 80)));
        }
        Ok(Ask { command, stop_at, show })
    }
}

#[async_trait::async_trait]
impl Tool for DebugTest {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: NAME.into(),
            description: "Runs one test or program under a debugger and has a helper answer a question about it from the values at the lines given. For when reading and prints did not explain a failure: it is slow and costs many tokens.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "test_command": {"type": "string", "description": "`python -m pytest tests/a.py::t` or a built program with its arguments; no shell."},
                    "stop_at": {"type": "array", "items": {"type": "string"}, "description": "file:line"},
                    "show": {"type": "array", "items": {"type": "string"}, "description": "Expressions."},
                    "question": {"type": "string"}
                },
                "required": ["test_command", "stop_at", "question"]
            }),
        }
    }

    fn kind(&self) -> Kind {
        Kind::Shell
    }

    fn subject(&self, args: &Value) -> String {
        args["test_command"].as_str().unwrap_or_default().trim().to_string()
    }

    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let ask = match Self::ask(&args, ctx) {
            Ok(a) => a,
            Err(why) => return Output::error(why),
        };
        let question = args["question"].as_str().unwrap_or("").trim().to_string();
        if question.is_empty() {
            return Output::error("question is missing: what the helper is to find out");
        }
        let Some(mut crew) = self.crew.lock().ok().and_then(|c| c.clone()) else {
            return Output::error("No helper can be started in this run.");
        };
        if crew.window.size < LEAST_WINDOW {
            return Output::error("The model's window is under 32,000 tokens: too small for the debugger's helper.");
        }
        let (program, seen) = match self.debugger.start(&ask, ctx).await {
            Ok(p) => p,
            Err(why) => return Output::error(format!("The debugger did not start: {}", cut(&why, LOOK))),
        };
        let ending = Ending(program.clone());
        crew.tools = vec![Arc::new(Stepper { program })];
        crew.deferred = vec![];
        crew.sources = vec![];
        crew.team = None;
        crew.system = SYSTEM.into();
        let stops: Vec<String> = ask.stop_at.iter().map(|(f, l)| format!("{}:{l}", ctx.workspace.display(f))).collect();
        let prompt = format!(
            "The question: {question}\n\nThe program under the debugger: {}\nIt stops at: {}\n\nWhere it is now:\n{seen}",
            ask.command,
            stops.join(", ")
        );
        let task = TaskTool::new(Arc::new(Mutex::new(Some(crew))));
        let o =
            task.run(json!({"description": format!("debug {}", cut(&ask.command, 60)), "prompt": prompt}), ctx).await;
        drop(ending);
        Output { text: cut(&o.text, REPORT), is_error: o.is_error, wrote: vec![], whole: None }
    }
}

const SYSTEM: &str = "You find out why a program does what it does, with a debugger. You have one tool, debugger: it moves the stopped program on or shows a value, and says where the program is then. You cannot read files or change anything. Take few steps, and stop once the values answer the question. End with a report of at most 1,200 characters: the answer, the values that show it with their file and line, and what is still not known.";

/// The helper's only tool.
struct Stepper {
    program: Arc<dyn Debugging>,
}

#[async_trait::async_trait]
impl Tool for Stepper {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "debugger".into(),
            description:
                "Moves the program: continue (to the next stop), next (line), step_in, step_out; or looks: stack, eval."
                    .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["continue", "next", "step_in", "step_out", "stack", "eval"]},
                    "expression": {"type": "string", "description": "For eval: one that only looks (no calls but len, type, repr, str; no assignment)."}
                },
                "required": ["action"]
            }),
        }
    }

    /// The command it moves was allowed; what it adds only looks.
    fn kind(&self) -> Kind {
        Kind::Read
    }

    fn subject(&self, args: &Value) -> String {
        let of = |k: &str| args[k].as_str().unwrap_or_default();
        format!("{} {}", of("action"), of("expression")).trim().to_string()
    }

    async fn run(&self, args: Value, _ctx: &Context) -> Output {
        let m = match args["action"].as_str().unwrap_or("") {
            "continue" => Move::Continue,
            "next" => Move::Next,
            "step_in" => Move::In,
            "step_out" => Move::Out,
            "stack" => Move::Stack,
            "eval" => {
                let e = args["expression"].as_str().unwrap_or("").trim();
                if !plain(e) {
                    return Output::error(
                        "Only an expression that looks: no assignment, and no call but len, type, repr or str.",
                    );
                }
                Move::Eval(e.to_string())
            }
            _ => return Output::error("action is continue, next, step_in, step_out, stack or eval"),
        };
        match self.program.go(m).await {
            Ok(text) => Output::ok(cut(&text, LOOK)),
            Err(why) => Output::error(cut(&why, LOOK)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_expressions_that_look_are_evaluated() {
        for e in [
            "x",
            "self.items[0].name",
            "len(rows) == 3",
            "a != b",
            "(a + b) * 2",
            "p->next->v",
            "x if (y) else z",
            "$rax",
            "not (a)",
        ] {
            assert!(plain(e), "{e}");
        }
        for e in [
            "",
            "x = 1",
            "x := 2",
            "x += 1",
            "i++",
            "--i",
            "os.system('id')",
            "f(1)",
            "a.len(1)",
            "$_shell(\"id\")",
            "x; y",
            "!id",
            "a[0](1)",
            "(f)(1)",
            "x <<= 1",
            "a\nb",
            "`id`",
            "!len(a) != 1",
            "x::len(1)",
        ] {
            assert!(!plain(e), "{e}");
        }
    }

    #[test]
    fn the_definitions_are_small() {
        struct None;
        #[async_trait::async_trait]
        impl Debugger for None {
            async fn start(&self, _: &Ask, _: &Context) -> Result<(Arc<dyn Debugging>, String), String> {
                Err("none".into())
            }
        }
        let t = DebugTest { debugger: Arc::new(None), crew: Arc::default() };
        let bytes = serde_json::to_string(&t.def()).expect("json").len();
        assert!(bytes < 700, "{bytes} B");
    }

    #[test]
    fn what_is_asked_is_checked_before_anything_runs() {
        let d = tempfile::tempdir().expect("temp");
        std::fs::write(d.path().join("a.py"), "x = 1\ny = 2\n").expect("write");
        let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("workspace");
        let ctx = Context::new(Arc::new(ws), None, std::time::Duration::from_secs(5));
        let ask = |v: Value| DebugTest::ask(&v, &ctx);
        let ok = ask(json!({"test_command": "python a.py", "stop_at": ["a.py:2"], "show": ["x"]})).expect("asked");
        assert_eq!((ok.stop_at.len(), ok.stop_at[0].1, ok.show.len()), (1, 2, 1));
        for (v, why) in [
            (json!({"stop_at": ["a.py:2"]}), "test_command is missing"),
            (json!({"test_command": "x", "stop_at": ["a.py"]}), "file:line"),
            (json!({"test_command": "x", "stop_at": ["a.py:9"]}), "no line 9"),
            (json!({"test_command": "x", "stop_at": []}), "1 to 8 lines"),
            (json!({"test_command": "x", "stop_at": ["a.py:1"], "show": ["f()"]}), "only look"),
        ] {
            assert!(ask(v).expect_err(why).contains(why), "{why}");
        }
    }
}
