//! Problem matchers: what a task's output says about the project's files, read line by line into the Problems
//! view's items, as VS Code's tasks.json `problemMatcher` reads it.
//!
//! - A matcher is one of VS Code's own (`$msCompile`, `$tsc`, `$tsc-watch`, `$gcc`, `$eslint-compact`, `$go`) or
//!   rust-analyzer's `$rustc` (cargo's tasks have it), or one written in tasks.json (and `base` to start from one of
//!   the own). Its `pattern` is one line's, or a list of several, each read on the line after the one before (rustc's
//!   message, then its `--> file:line:col`), the problem said once the last has matched. A pattern that repeats
//!   (`loop`), or a name not known, is said in the book's errors and the task runs without it.
//! - Output is read by whole lines: the terminal's escapes are taken out, and a line written over with a carriage
//!   return counts as what was written last.
//! - A background matcher's `beginsPattern` starts a new round (what it found before is let go); its `endsPattern`
//!   ends it, and the task is ready (those that depend on it may run).
//!
//! The items are `problems{source: "task:<label>", items}`'s, as `ca-native`'s problems view reads them.

use std::path::{Component, Path, PathBuf};

use regex::Regex;
use serde_json::{Value, json};

/// How a matched file is found.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Locate {
    /// As written.
    Absolute,
    /// Under the base.
    Relative,
    /// As written when absolute, else under the base.
    #[default]
    AutoDetect,
}

/// Which groups of a pattern's match say what (0 is the whole match; none: not said).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pattern {
    pub regexp: String,
    /// `kind: "file"`: the problem is the whole file's, with no place in it.
    pub whole_file: bool,
    pub file: Option<usize>,
    /// "line", "line,col" or "line,col,endLine,endCol" in one group.
    pub location: Option<usize>,
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub end_line: Option<usize>,
    pub end_column: Option<usize>,
    pub severity: Option<usize>,
    pub code: Option<usize>,
    pub message: Option<usize>,
}

/// The lines that start and end a background task's round.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Background {
    pub active_begin: bool,
    pub begins: String,
    pub ends: String,
}

/// One problem matcher, as written (its expressions are made when a run starts).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Matcher {
    /// The name it was given by (`$tsc`), or "" for one written out.
    pub name: String,
    pub owner: String,
    /// The severity of a problem whose line says none ("error" when this is none too).
    pub severity: Option<String>,
    pub locate: Locate,
    /// The folder a relative file is under, its variables not yet put in (`${workspaceFolder}`, `${cwd}`).
    pub base: String,
    /// The first line's pattern.
    pub pattern: Pattern,
    /// The patterns of the lines after it (none: one line says the whole problem), each read on the line after the
    /// one before; what each names is taken from the first line that says it (the message: each said is added).
    pub then: Vec<Pattern>,
    pub background: Option<Background>,
}

/// The matchers of VS Code and its extensions that are not read yet: a line that repeats (`loop`), or JSON.
const NOT_READ: &[&str] = &["$eslint-stylish", "$jshint-stylish", "$rustc-json", "$mixCompileError"];

const TSC_BEGINS: &str = r"^\s*(?:message TS6032:|\[?\D*.{1,2}[:.].{1,2}[:.].{1,2}\D*(├\D*\d{1,2}\D+┤)?(?:\]| -)) (Starting compilation in watch mode|File change detected\. Starting incremental compilation)\.\.\.";
const TSC_ENDS: &str = r"^\s*(?:message TS6042:|\[?\D*.{1,2}[:.].{1,2}[:.].{1,2}\D*(├\D*\d{1,2}\D+┤)?(?:\]| -)) (?:Compilation complete\.|Found \d+ errors?\.) Watching for file changes\.";

fn p(regexp: &str) -> Pattern {
    Pattern { regexp: regexp.to_string(), ..Pattern::default() }
}

/// One of VS Code's own matchers, by its name.
pub fn named(name: &str) -> Option<Matcher> {
    let m = |owner: &str, locate: Locate, base: &str, pattern: Pattern| Matcher {
        name: name.to_string(),
        owner: owner.to_string(),
        severity: None,
        locate,
        base: base.to_string(),
        pattern,
        then: Vec::new(),
        background: None,
    };
    let ws = "${workspaceFolder}";
    let tsc = Pattern {
        file: Some(1),
        location: Some(2),
        severity: Some(3),
        code: Some(4),
        message: Some(5),
        ..p(r"^([^\s].*)[\(:](\d+[,:]\d+)(?:\):\s+|\s+-\s+)(error|warning|info)\s+TS(\d+)\s*:\s*(.*)$")
    };
    Some(match name {
        "$msCompile" => m(
            "msCompile",
            Locate::Absolute,
            ws,
            Pattern {
                file: Some(1),
                location: Some(2),
                severity: Some(3),
                code: Some(4),
                message: Some(5),
                ..p(
                    r"^(?:\s*\d+>)?(\S.*)\((\d+|\d+,\d+|\d+,\d+,\d+,\d+)\)\s*:\s+((?:fatal +)?error|warning|info)\s+(\w+\d+)\s*:\s*(.*)$",
                )
            },
        ),
        "$tsc" => m("typescript", Locate::Relative, "${cwd}", tsc),
        "$tsc-watch" => Matcher {
            background: Some(Background { active_begin: true, begins: TSC_BEGINS.into(), ends: TSC_ENDS.into() }),
            ..m("typescript", Locate::Relative, "${cwd}", tsc)
        },
        "$gcc" => m(
            "cpp",
            Locate::AutoDetect,
            ws,
            Pattern {
                file: Some(1),
                line: Some(2),
                column: Some(3),
                severity: Some(4),
                message: Some(5),
                ..p(r"^(.*?):(\d+):(\d*):?\s+(?:fatal\s+)?(warning|error):\s+(.*)$")
            },
        ),
        "$eslint-compact" => m(
            "eslint",
            Locate::AutoDetect,
            ws,
            Pattern {
                file: Some(1),
                line: Some(2),
                column: Some(3),
                severity: Some(4),
                message: Some(5),
                code: Some(6),
                ..p(r"^(.+):\sline\s(\d+),\scol\s(\d+),\s(Error|Warning|Info)\s-\s(.+)\s\((.+)\)$")
            },
        ),
        "$go" => m(
            "go",
            Locate::Relative,
            ws,
            Pattern {
                file: Some(2),
                line: Some(4),
                column: Some(6),
                message: Some(7),
                ..p(r"^([^:]*: )?((.:)?[^:]*):(\d+)(:(\d+))?: (.*)$")
            },
        ),
        // rust-analyzer's: rustc's (and cargo's) message, then the line under it that says where.
        "$rustc" => Matcher {
            then: vec![Pattern {
                file: Some(1),
                line: Some(2),
                column: Some(3),
                ..p(r"^[\s\->=]*(.*?):(\d*):(\d*)\s*$")
            }],
            ..m(
                "rustc",
                Locate::AutoDetect,
                ws,
                Pattern {
                    severity: Some(1),
                    code: Some(2),
                    message: Some(3),
                    ..p(r"^(warning|warn|error)(?:\[(.*?)\])?: (.*)$")
                },
            )
        },
        _ => return None,
    })
}

/// A task's `problemMatcher` (a name, a matcher written out, or a list of either): the matchers read, and what
/// could not be.
pub fn read(v: Option<&Value>) -> (Vec<Matcher>, Vec<String>) {
    let (mut out, mut errors) = (Vec::new(), Vec::new());
    let all: Vec<&Value> = match v {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(a)) => a.iter().collect(),
        Some(one) => vec![one],
    };
    for m in all {
        match one(m) {
            Ok(Some(m)) => out.push(m),
            Ok(None) => {}
            Err(e) => errors.push(e),
        }
    }
    (out, errors)
}

fn by_name(name: &str) -> Result<Matcher, String> {
    named(name).ok_or_else(|| {
        if NOT_READ.contains(&name) {
            format!("the problem matcher '{name}' is not read yet.")
        } else {
            format!("the problem matcher '{name}' is not known.")
        }
    })
}

fn one(v: &Value) -> Result<Option<Matcher>, String> {
    let o = match v {
        Value::String(s) if s.is_empty() => return Ok(None),
        Value::String(s) => return by_name(s).map(Some),
        Value::Object(o) => o,
        _ => return Err("a problem matcher is a name or an object.".into()),
    };
    let mut m = match o.get("base").and_then(Value::as_str) {
        Some(base) => by_name(base)?,
        None => Matcher { locate: Locate::Relative, base: "${workspaceFolder}".into(), ..Matcher::default() },
    };
    let s = |k: &str| o.get(k).and_then(Value::as_str).map(str::to_string);
    if let Some(owner) = s("owner") {
        m.owner = owner;
    }
    if let Some(sev) = s("severity") {
        m.severity = Some(sev);
    }
    match o.get("fileLocation") {
        Some(Value::String(k)) => m.locate = locate_of(k)?,
        Some(Value::Array(a)) => {
            m.locate = locate_of(a.first().and_then(Value::as_str).unwrap_or(""))?;
            if let Some(base) = a.get(1).and_then(Value::as_str) {
                m.base = base.to_string();
            }
        }
        _ => {}
    }
    match o.get("pattern") {
        None if !m.pattern.regexp.is_empty() => {}
        None => return Err("a problem matcher needs its \"pattern\".".into()),
        Some(Value::String(name)) => {
            let own = by_name(name).map_err(|_| format!("the problem pattern '{name}' is not known."))?;
            (m.pattern, m.then) = (own.pattern, own.then);
        }
        Some(Value::Array(a)) if a.len() == 1 => (m.pattern, m.then) = (pattern_of(&a[0])?, Vec::new()),
        Some(Value::Array(a)) => {
            if a.iter().any(|p| p.get("loop").and_then(Value::as_bool) == Some(true)) {
                return Err("a problem pattern that repeats (\"loop\") is not read yet.".into());
            }
            let mut lines = a.iter().map(line_of).collect::<Result<Vec<_>, _>>()?.into_iter();
            m.pattern = lines.next().unwrap_or_default();
            m.then = lines.collect();
            let all = || std::iter::once(&m.pattern).chain(&m.then);
            let placed = m.pattern.whole_file || all().any(|p| p.line.is_some() || p.location.is_some());
            if !placed || !all().any(|p| p.file.is_some()) || !all().any(|p| p.message.is_some()) {
                return Err("a problem pattern of several lines needs its \"file\", \"message\" and \"line\" (or \
                     \"location\") in one of its lines."
                    .into());
            }
        }
        Some(one) => (m.pattern, m.then) = (pattern_of(one)?, Vec::new()),
    }
    let bg = o.get("background").or_else(|| o.get("watching"));
    if let Some(bg) = bg.and_then(Value::as_object) {
        let text = |k: &str| match bg.get(k) {
            Some(Value::String(r)) => r.clone(),
            Some(Value::Object(r)) => r.get("regexp").and_then(Value::as_str).unwrap_or("").to_string(),
            _ => String::new(),
        };
        m.background = Some(Background {
            active_begin: bg.get("activeBegin").and_then(Value::as_bool).unwrap_or(false),
            begins: text("beginsPattern"),
            ends: text("endsPattern"),
        });
    }
    Live::of(&m).map(|_| Some(m))
}

fn locate_of(k: &str) -> Result<Locate, String> {
    Ok(match k {
        "absolute" => Locate::Absolute,
        "relative" => Locate::Relative,
        "autoDetect" | "search" => Locate::AutoDetect,
        other => return Err(format!("the file location '{other}' is not known.")),
    })
}

/// One line's pattern of several, as written: none of its groups taken for granted.
fn line_of(v: &Value) -> Result<Pattern, String> {
    let o = v.as_object().ok_or("a problem pattern is an object.")?;
    let regexp = o.get("regexp").and_then(Value::as_str).ok_or("a problem pattern needs its \"regexp\".")?;
    let n = |k: &str| o.get(k).and_then(Value::as_u64).map(|n| n as usize);
    Ok(Pattern {
        regexp: regexp.to_string(),
        whole_file: o.get("kind").and_then(Value::as_str) == Some("file"),
        file: n("file"),
        location: n("location"),
        line: n("line"),
        column: n("column"),
        end_line: n("endLine"),
        end_column: n("endColumn"),
        severity: n("severity"),
        code: n("code"),
        message: n("message"),
    })
}

/// A pattern of one line, with VS Code's defaults: the file the first group, the message the whole match.
fn pattern_of(v: &Value) -> Result<Pattern, String> {
    let mut pat = line_of(v)?;
    pat.file = pat.file.or(Some(1));
    pat.message = pat.message.or(Some(0));
    if !pat.whole_file && pat.location.is_none() && pat.line.is_none() {
        // A pattern that names neither: the place is taken from the second group, the file being the first.
        pat.location = Some(2);
    }
    Ok(pat)
}

/// A problem found: the Problems view's item.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub path: String,
    pub line: usize,
    pub col: usize,
    pub end_line: Option<usize>,
    pub end_col: Option<usize>,
    pub severity: &'static str,
    pub code: String,
    pub message: String,
}

impl Found {
    pub fn item(&self) -> Value {
        let mut v = json!({
            "path": self.path,
            "line": self.line,
            "col": self.col,
            "severity": self.severity,
            "code": self.code,
            "message": self.message,
        });
        if let (Some(l), Some(c)) = (self.end_line, self.end_col) {
            v["end_line"] = json!(l);
            v["end_col"] = json!(c);
        }
        v
    }
}

/// VS Code's names for a severity, as the view takes them.
fn severity_of(text: &str) -> Option<&'static str> {
    let t = text.trim().to_ascii_lowercase();
    let t = t.strip_prefix("fatal").map(str::trim).unwrap_or(&t);
    Some(match t {
        "error" | "e" => "error",
        "warning" | "warn" | "w" => "warning",
        "info" | "information" | "note" | "i" => "info",
        "hint" => "hint",
        _ => return None,
    })
}

/// A path made plain: `.` gone, `..` taking its folder away.
fn plain(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// What a problem's lines have said so far, each group's text as matched (trimmed).
#[derive(Default)]
struct Said {
    file: Option<String>,
    location: Option<String>,
    line: Option<String>,
    column: Option<String>,
    end_line: Option<String>,
    end_column: Option<String>,
    severity: Option<String>,
    code: Option<String>,
    message: Option<String>,
}

impl Said {
    /// What a line's match says that was not said yet (the message: added to what was, on a line of its own).
    fn add(&mut self, p: &Pattern, c: &regex::Captures) {
        let group = |i: Option<usize>| i.and_then(|i| c.get(i)).map(|g| g.as_str().trim().to_string());
        let fill = |to: &mut Option<String>, i: Option<usize>| {
            if to.is_none() {
                *to = group(i);
            }
        };
        fill(&mut self.file, p.file);
        fill(&mut self.location, p.location);
        fill(&mut self.line, p.line);
        fill(&mut self.column, p.column);
        fill(&mut self.end_line, p.end_line);
        fill(&mut self.end_column, p.end_column);
        fill(&mut self.severity, p.severity);
        fill(&mut self.code, p.code);
        match (&mut self.message, group(p.message)) {
            (Some(m), Some(more)) => {
                m.push('\n');
                m.push_str(&more);
            }
            (m, more) => *m = m.take().or(more),
        }
    }
}

/// A matcher ready to read lines with.
struct Live {
    m: Matcher,
    re: Regex,
    /// The expressions of the lines after the first.
    then: Vec<Regex>,
    /// A problem of several lines whose first lines have matched: the next line's pattern, and what they said.
    started: Option<(usize, Said)>,
    begins: Option<Regex>,
    ends: Option<Regex>,
    base: PathBuf,
    found: Vec<Found>,
}

/// The most problems one task's run keeps: a build that says more is cut there.
pub const MOST_PROBLEMS: usize = 5000;

impl Live {
    fn of(m: &Matcher) -> Result<Live, String> {
        let re = |r: &str| Regex::new(r).map_err(|e| format!("the expression '{r}' cannot be read: {e}"));
        let bg = |f: fn(&Background) -> &String| {
            m.background.as_ref().map(f).filter(|r| !r.is_empty()).map(|r| re(r)).transpose()
        };
        Ok(Live {
            re: re(&m.pattern.regexp)?,
            then: m.then.iter().map(|p| re(&p.regexp)).collect::<Result<_, _>>()?,
            started: None,
            begins: bg(|b| &b.begins)?,
            ends: bg(|b| &b.ends)?,
            m: m.clone(),
            base: PathBuf::new(),
            found: Vec::new(),
        })
    }

    /// A line read: the problem it ends, if it ends one. A line that is not the next of a problem begun lets that
    /// problem go, and may begin one itself.
    fn matched(&mut self, line: &str, root: &Path) -> Option<Found> {
        if let Some((i, mut said)) = self.started.take()
            && let Some(c) = self.then[i].captures(line)
        {
            said.add(&self.m.then[i], &c);
            if i + 1 < self.then.len() {
                self.started = Some((i + 1, said));
                return None;
            }
            return self.found_of(said, root);
        }
        let c = self.re.captures(line)?;
        let mut said = Said::default();
        said.add(&self.m.pattern, &c);
        if !self.then.is_empty() {
            self.started = Some((0, said));
            return None;
        }
        self.found_of(said, root)
    }

    /// The problem the lines said, when they said its file (and its line, unless it is the whole file's).
    fn found_of(&self, said: Said, root: &Path) -> Option<Found> {
        let num = |g: &Option<String>| g.as_deref().and_then(|g| g.parse::<usize>().ok());
        let file = said.file.as_deref().filter(|f| !f.is_empty())?;
        let (mut line, mut col, mut end_line, mut end_col) =
            (num(&said.line), num(&said.column), num(&said.end_line), num(&said.end_column));
        if let Some(loc) = &said.location {
            let n: Vec<usize> = loc.split([',', ':']).filter_map(|s| s.trim().parse().ok()).collect();
            line = n.first().copied();
            col = n.get(1).copied();
            end_line = n.get(2).copied();
            end_col = n.get(3).copied();
        }
        if !self.m.pattern.whole_file && line.is_none() {
            return None;
        }
        let written = Path::new(file);
        let at = match self.m.locate {
            Locate::Absolute if written.is_absolute() => written.to_path_buf(),
            Locate::AutoDetect if written.is_absolute() => written.to_path_buf(),
            _ => self.base.join(written),
        };
        let at = plain(&at);
        // On Windows the folder is a resolved path (`\\?\C:\…`), and a compiler prints a plain one.
        // Back slashes may be printed on any system.
        let path = ca_workspace::name_below(root, &at)
            .map_or_else(|| at.display().to_string(), |name| name.replace('\\', "/"));
        let severity = said
            .severity
            .as_deref()
            .and_then(severity_of)
            .or_else(|| self.m.severity.as_deref().and_then(severity_of))
            .unwrap_or("error");
        Some(Found {
            path,
            line: line.unwrap_or(1).max(1),
            col: col.unwrap_or(0),
            end_line,
            end_col,
            severity,
            code: said.code.unwrap_or_default(),
            message: said.message.unwrap_or_default(),
        })
    }
}

/// The terminal's text made into lines: escapes out, a carriage return's overwrite kept as what shows.
#[derive(Default)]
pub struct Lines {
    carry: String,
}

/// The longest line kept whole; a longer one is read in pieces.
const MOST_LINE: usize = 64 * 1024;

impl Lines {
    /// The whole lines this text ends, without escapes.
    pub fn feed(&mut self, text: &str) -> Vec<String> {
        self.carry.push_str(text);
        let mut out = Vec::new();
        while let Some(n) = self.carry.find('\n') {
            let rest = self.carry.split_off(n + 1);
            let line = std::mem::replace(&mut self.carry, rest);
            out.push(shown(&line[..n]));
        }
        if self.carry.len() > MOST_LINE {
            out.push(shown(&std::mem::take(&mut self.carry)));
        }
        out
    }

    /// What is left once the output has ended: its last line, when it had no line end.
    pub fn end(&mut self) -> Option<String> {
        let rest = std::mem::take(&mut self.carry);
        (!rest.is_empty()).then(|| shown(&rest))
    }
}

/// A line as the terminal shows it: escapes (colours, the cursor, titles) out, and of what carriage returns wrote
/// over each other, the last.
pub fn shown(raw: &str) -> String {
    let plain = without_escapes(raw);
    plain.split('\r').rev().find(|s| !s.trim().is_empty()).unwrap_or("").to_string()
}

fn without_escapes(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut it = raw.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\x1b' => match it.next() {
                // CSI: parameters, then one final character.
                Some('[') => {
                    for c in it.by_ref() {
                        if ('\x40'..='\x7e').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC (and DCS, APC, PM): to BEL or ESC \.
                Some(']' | 'P' | '_' | '^') => {
                    while let Some(c) = it.next() {
                        if c == '\x07' {
                            break;
                        }
                        if c == '\x1b' {
                            it.next_if_eq(&'\\');
                            break;
                        }
                    }
                }
                Some('(' | ')' | '*' | '+' | '#' | '%') => {
                    it.next();
                }
                _ => {}
            },
            '\u{9b}' => {
                for c in it.by_ref() {
                    if ('\x40'..='\x7e').contains(&c) {
                        break;
                    }
                }
            }
            '\t' | '\r' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// What reading some output changed.
#[derive(Debug, Default, PartialEq)]
pub struct Changed {
    /// The problems found are not what they were.
    pub problems: bool,
    /// A background matcher's round ended: the task is ready.
    pub ready: bool,
}

/// A run's matchers reading its output.
pub struct Watch {
    lines: Lines,
    live: Vec<Live>,
    root: PathBuf,
    /// A line one matcher read is not read by those after it (the project's check, whose output may be any tool's).
    first_wins: bool,
}

impl Watch {
    /// The matchers made for a run in `root`, their bases given by `base` (the variables put in). A matcher whose
    /// expressions do not read is left out (tasks.json's reading said so already).
    pub fn new(matchers: &[Matcher], root: &Path, base: impl Fn(&str) -> PathBuf) -> Watch {
        let live = matchers
            .iter()
            .filter_map(|m| {
                let mut l = Live::of(m).ok()?;
                l.base = plain(&base(&m.base));
                Some(l)
            })
            .collect();
        Watch { lines: Lines::default(), live, root: root.to_path_buf(), first_wins: false }
    }

    /// The same, a line read by one matcher left to it: the matchers are tried in their order, the most general last.
    pub fn first_wins(mut self) -> Watch {
        self.first_wins = true;
        self
    }

    /// Whether one of its matchers ends a round (the task is ready only once one has).
    pub fn has_rounds(&self) -> bool {
        self.live.iter().any(|l| l.ends.is_some())
    }

    /// Some of the output read.
    pub fn feed(&mut self, text: &str) -> Changed {
        let lines = self.lines.feed(text);
        self.read_lines(lines)
    }

    /// The output has ended: its last line read.
    pub fn end(&mut self) -> Changed {
        let last = self.lines.end().into_iter().collect();
        self.read_lines(last)
    }

    fn read_lines(&mut self, lines: Vec<String>) -> Changed {
        let mut changed = Changed::default();
        let total: usize = self.live.iter().map(|l| l.found.len()).sum();
        let mut room = MOST_PROBLEMS.saturating_sub(total);
        for line in &lines {
            for l in &mut self.live {
                if l.begins.as_ref().is_some_and(|b| b.is_match(line)) {
                    room += l.found.len();
                    changed.problems |= !l.found.is_empty();
                    l.found.clear();
                }
                // A problem said twice (MSBuild says each again in its summary) is kept once.
                let found = if room > 0 { l.matched(line, &self.root) } else { None };
                let read = found.is_some();
                if let Some(f) = found
                    && !l.found.contains(&f)
                {
                    l.found.push(f);
                    room -= 1;
                    changed.problems = true;
                }
                if l.ends.as_ref().is_some_and(|e| e.is_match(line)) {
                    changed.ready = true;
                }
                if read && self.first_wins {
                    break;
                }
            }
        }
        changed
    }

    /// Every problem found so far, as the view's items.
    pub fn items(&self) -> Vec<Value> {
        self.live.iter().flat_map(|l| l.found.iter().map(Found::item)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watch(name: &str) -> Watch {
        Watch::new(&[named(name).expect(name)], Path::new("/w"), |b| {
            PathBuf::from(b.replace("${workspaceFolder}", "/w").replace("${cwd}", "/w/app"))
        })
    }

    fn one(name: &str, line: &str) -> Found {
        let mut w = watch(name);
        assert!(w.feed(&format!("{line}\r\n")).problems, "{name} did not read: {line}");
        w.live[0].found[0].clone()
    }

    /// A compiler prints a file of the folder by its whole path, without what a resolved folder's begins with.
    #[cfg(windows)]
    #[test]
    fn a_whole_path_in_a_resolved_folder_is_named_from_it() {
        let mut w = Watch::new(&[named("$msCompile").expect("it")], Path::new(r"\\?\C:\w"), |_| PathBuf::from(r"C:\w"));
        assert!(w.feed("C:\\w\\src\\a.cs(3,5): error CS1002: ; expected\r\n").problems);
        assert_eq!(w.live[0].found[0].path, "src/a.cs");
    }

    #[test]
    fn a_name_printed_with_back_slashes_has_slashes_on_every_system() {
        assert_eq!(one("$msCompile", r"src\a.cs(3,5): error CS1002: ; expected").path, "src/a.cs");
    }

    #[test]
    fn vs_codes_own_matchers_read_their_tools_lines() {
        let f = one("$gcc", "src/main.c:12:5: error: 'x' undeclared (first use in this function)");
        assert_eq!((f.path.as_str(), f.line, f.col, f.severity), ("src/main.c", 12, 5, "error"));
        assert_eq!(f.message, "'x' undeclared (first use in this function)");
        let f = one("$gcc", "/w/lib/a.h:3:: fatal warning: odd");
        assert_eq!((f.path.as_str(), f.line, f.col, f.severity), ("lib/a.h", 3, 0, "warning"));

        let f = one("$tsc", "src/a.ts(4,10): error TS2322: Type 'string' is not assignable to type 'number'.");
        assert_eq!((f.path.as_str(), f.line, f.col, f.code.as_str()), ("app/src/a.ts", 4, 10, "2322"));
        let f = one(
            "$tsc",
            "\x1b[96msrc/a.ts\x1b[0m:\x1b[93m4\x1b[0m:\x1b[93m10\x1b[0m - \x1b[91merror\x1b[0m TS2322: Bad.",
        );
        assert_eq!((f.path.as_str(), f.line, f.col, f.message.as_str()), ("app/src/a.ts", 4, 10, "Bad."));

        let f = one("$msCompile", "  1>C:/w/P.cs(10,5): warning CS0168: The variable 'e' is declared but never used");
        assert_eq!((f.line, f.col, f.severity, f.code.as_str()), (10, 5, "warning", "CS0168"));
        let f = one("$msCompile", "/w/P.cs(1,2,3,4): fatal error CS1: Broken");
        assert_eq!((f.path.as_str(), f.end_line, f.end_col, f.severity), ("P.cs", Some(3), Some(4), "error"));

        let f =
            one("$eslint-compact", "/w/web/a.js: line 7, col 3, Warning - Unexpected console statement. (no-console)");
        assert_eq!((f.path.as_str(), f.line, f.col, f.severity), ("web/a.js", 7, 3, "warning"));
        assert_eq!((f.message.as_str(), f.code.as_str()), ("Unexpected console statement.", "no-console"));

        let f = one("$go", "./main.go:9:2: undefined: fmt.Printn");
        assert_eq!((f.path.as_str(), f.line, f.col, f.message.as_str()), ("main.go", 9, 2, "undefined: fmt.Printn"));
        assert_eq!(f.severity, "error");
    }

    /// `cargo build --color always` of the heck crate with a misspelled method, as a terminal gets it.
    const CARGO_BUILD: &str = "\x1b[1m\x1b[92m   Compiling\x1b[0m heck v0.5.0 (/w)\r\n\
\x1b[1m\x1b[91merror[E0599]\x1b[0m\x1b[1m: no method named `to_strin` found for struct `AsKebabCase<T>` in the current scope\x1b[0m\r\n\
  \x1b[1m\x1b[94m--> \x1b[0msrc/kebab.rs:26:27\r\n\
   \x1b[1m\x1b[94m|\x1b[0m\r\n\
\x1b[1m\x1b[94m26\x1b[0m \x1b[1m\x1b[94m|\x1b[0m         AsKebabCase(self).to_strin()\r\n\
\x1b[1m\x1b[96mhelp\x1b[0m: there is a method `to_string` with a similar name\r\n\
\r\n\
\x1b[1m\x1b[33mwarning\x1b[0m\x1b[1m: unused import: `string::ToString`\x1b[0m\r\n\
 \x1b[1m\x1b[94m--> \x1b[0msrc/kebab.rs:3:30\r\n\
  \x1b[1m\x1b[94m|\x1b[0m\r\n\
  \x1b[1m\x1b[94m= \x1b[0m\x1b[1mnote\x1b[0m: `#[warn(unused_imports)]` (part of `#[warn(unused)]`) on by default\r\n\
\r\n\
\x1b[1mFor more information about this error, try `rustc --explain E0599`.\x1b[0m\r\n\
\x1b[1m\x1b[33mwarning\x1b[0m: `heck` (lib) generated 1 warning\r\n\
\x1b[1m\x1b[91merror\x1b[0m: could not compile `heck` (lib) due to 1 previous error; 1 warning emitted\r\n";

    #[test]
    fn rustc_s_message_and_the_line_under_it_that_says_where_are_one_problem() {
        // Each own matcher's expressions read (one that did not would be left out of a run without a word).
        for name in ["$msCompile", "$tsc", "$tsc-watch", "$gcc", "$eslint-compact", "$go", "$rustc"] {
            assert!(Live::of(&named(name).expect(name)).is_ok(), "{name}");
        }
        let mut w = watch("$rustc");
        // Fed in pieces, as a terminal's output comes: a line cut anywhere is read whole.
        let (a, b) = CARGO_BUILD.split_at(200);
        let changed = w.feed(a).problems | w.feed(b).problems;
        assert!(changed);
        let error = "no method named `to_strin` found for struct `AsKebabCase<T>` in the current scope";
        assert_eq!(
            w.items(),
            vec![
                json!({"path": "src/kebab.rs", "line": 26, "col": 27, "severity": "error", "code": "E0599",
                       "message": error}),
                json!({"path": "src/kebab.rs", "line": 3, "col": 30, "severity": "warning", "code": "",
                       "message": "unused import: `string::ToString`"}),
            ],
            "cargo's own summary lines say no place, so they are no problem"
        );
        // A message whose next line does not say where is let go, and that line may begin the next problem.
        let mut w = watch("$rustc");
        w.feed("error: one\nwarning: two\n --> src/lib.rs:1:2\n");
        let said: Vec<_> = w.items().iter().map(|i| i["message"].clone()).collect();
        assert_eq!(said, [json!("two")]);
    }

    #[test]
    fn a_pattern_of_several_lines_written_out_is_read_line_after_line() {
        let v = json!({"owner": "x", "pattern": [
            {"regexp": "^In (.*):$", "file": 1},
            {"regexp": "^  (\\d+): (\\w+) (.*)$", "line": 1, "severity": 2, "message": 3},
        ]});
        let (ms, errors) = read(Some(&v));
        assert!(errors.is_empty(), "{errors:?}");
        let mut w = Watch::new(&ms, Path::new("/w"), |b| PathBuf::from(b.replace("${workspaceFolder}", "/w")));
        w.feed("In a.py:\n  4: warning bad name\nIn b.py:\nunrelated\n  9: error lost\n");
        assert_eq!(
            w.items(),
            vec![
                json!({"path": "a.py", "line": 4, "col": 0, "severity": "warning", "code": "", "message": "bad name"})
            ]
        );
        let looped = json!({"pattern": [{"regexp": "^(.*)$", "file": 1}, {"regexp": "(\\d+) (.*)", "line": 1,
            "message": 2, "loop": true}]});
        assert!(read(Some(&looped)).1[0].contains("\"loop\""));
    }

    #[test]
    fn lines_lose_their_escapes_and_keep_what_a_carriage_return_wrote_last() {
        let mut l = Lines::default();
        assert_eq!(l.feed("\x1b]0;title\x07one\x1b[1;31m red\x1b[0m\r\ntw"), vec!["one red"]);
        assert_eq!(l.feed("o\r\n10%\r50%\r100% done\nthree"), vec!["two", "100% done"]);
        assert_eq!(l.end().as_deref(), Some("three"));
        assert_eq!(l.end(), None);
        assert_eq!(shown("ok\r\x1b[K"), "ok");
    }

    #[test]
    fn a_matcher_written_out_or_based_on_one_is_read_and_what_is_not_is_said() {
        let v: Value = serde_json::from_str(
            r#"["$gcc", {"owner": "x", "fileLocation": ["relative", "${workspaceFolder}/sub"], "severity": "warning",
                 "pattern": {"regexp": "^(.*)\\|(\\d+)\\|(.*)$", "file": 1, "line": 2, "message": 3}},
               {"base": "$tsc", "fileLocation": "absolute"},
               "$eslint-stylish", "$nope", {"pattern": [{"regexp": "a"}, {"regexp": "b"}]},
               {"pattern": {"regexp": "(?<=x)y"}}]"#,
        )
        .expect("json");
        let (ms, errors) = read(Some(&v));
        assert_eq!(ms.len(), 3, "{errors:?}");
        assert_eq!(ms[2].locate, Locate::Absolute);
        assert_eq!(ms[2].pattern, named("$tsc").expect("$tsc").pattern);
        assert_eq!(errors.len(), 4, "{errors:?}");
        assert!(errors[0].contains("is not read yet") && errors[1].contains("'$nope' is not known"), "{errors:?}");
        assert!(errors[2].contains("several lines") && errors[3].contains("cannot be read"), "{errors:?}");

        let mut w = Watch::new(&ms[1..2], Path::new("/w"), |b| PathBuf::from(b.replace("${workspaceFolder}", "/w")));
        w.feed("../top.txt|3|look here\n");
        assert_eq!(
            w.items(),
            vec![
                json!({"path": "top.txt", "line": 3, "col": 0, "severity": "warning", "code": "", "message": "look here"})
            ]
        );
        assert_eq!(read(Some(&json!("$tsc-watch"))).0[0].background.as_ref().map(|b| b.active_begin), Some(true));
    }

    #[test]
    fn a_background_round_starts_afresh_and_its_end_makes_the_task_ready() {
        let mut w = watch("$tsc-watch");
        assert!(w.has_rounds());
        let c = w.feed("[10:00:00 AM] Starting compilation in watch mode...\n\na.ts(1,1): error TS1: One.\n");
        assert_eq!(c, Changed { problems: true, ready: false });
        assert!(w.feed("10:00:02 - Found 1 error. Watching for file changes.\n").ready);
        assert_eq!(w.items().len(), 1);
        let c = w.feed("[10:01:00 AM] File change detected. Starting incremental compilation...\n");
        assert_eq!(c, Changed { problems: true, ready: false });
        assert!(w.items().is_empty());
        assert!(!watch("$gcc").has_rounds());
    }

    #[test]
    fn a_run_keeps_at_most_so_many_problems() {
        let mut w = watch("$gcc");
        let many: String = (0..MOST_PROBLEMS + 10).map(|i| format!("a.c:{}:1: error: e\n", i + 1)).collect();
        w.feed(&many);
        assert_eq!(w.items().len(), MOST_PROBLEMS);
        let mut w = watch("$msCompile");
        let line = "P.cs(1,2): error CS1: Broken\n";
        w.feed(line);
        assert!(!w.feed(line).problems, "said again in the summary");
        assert_eq!(w.items().len(), 1);
    }
}
