//! Where a command's time goes: it is run under a profiler that is installed (perf; py-spy or Python's own
//! cProfile; Node's `--cpu-prof`; Go's pprof for `go test`), and what that recorded is folded to the functions of
//! this project, each with its file, line and share. The profiler's own file is kept and named. Nothing is installed,
//! and no system setting is changed: one that stops perf is named.
//!
//! Two commands can be timed against each other instead, over several runs each: a difference no larger than the
//! runs' own spread is said to be noise.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use ca_llm::ToolDef;
use serde_json::{Value, json};

use crate::code_index::parse::{self, Lang, declarations, lang_of};
use crate::{Context, Kind, Output, Tool, arg_str, arg_u64};

/// The tool's name.
pub const NAME: &str = "profile";
/// The functions told at most.
const ROWS: usize = 15;
/// How long a profiled command may take when the model runs it.
const MOST: Duration = Duration::from_secs(600);
/// Samples a second: enough to tell a function that takes a hundredth of a run of some seconds.
const RATE: &str = "199";
/// Runs of each command when two are compared, and the most.
pub const RUNS: usize = 5;
pub const MOST_RUNS: usize = 20;

/// A command to run: its words, or a line only a shell can read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Words(Vec<String>),
    Line(String),
}

impl Cmd {
    /// A command line: its words when it is one plain command.
    pub fn of(line: &str) -> Cmd {
        words(line).filter(|w| !w.is_empty()).map_or_else(|| Cmd::Line(line.to_string()), Cmd::Words)
    }

    fn shown(&self) -> String {
        match self {
            Cmd::Words(w) => w.join(" "),
            Cmd::Line(l) => l.clone(),
        }
    }
}

/// A plain command's words, its quotes taken off; none for one with anything a shell would act on.
fn words(line: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut cur: Option<String> = None;
    let mut quote: Option<char> = None;
    for c in line.trim().chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '$' | '`' | '\\') => return None,
            (Some(_), c) => cur.get_or_insert_default().push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                cur.get_or_insert_default();
            }
            (None, c) if c.is_whitespace() && c != '\n' => out.extend(cur.take()),
            // A Windows path has backslashes, which its shells do not read as marks.
            (None, '\\') if cfg!(windows) => cur.get_or_insert_default().push(c),
            (None, '|' | '&' | ';' | '<' | '>' | '(' | ')' | '$' | '`' | '\\' | '*' | '?' | '~' | '#' | '\n') => {
                return None;
            }
            (None, c) => cur.get_or_insert_default().push(c),
        }
    }
    if quote.is_some() {
        return None;
    }
    out.extend(cur);
    // `NAME=value command` sets a variable first.
    (!out.first().is_some_and(|w| w.contains('='))).then_some(out)
}

/// What measures a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum With {
    Perf,
    PySpy,
    CProfile,
    Node,
    Go,
}

impl With {
    fn name(self) -> &'static str {
        match self {
            With::Perf => "perf",
            With::PySpy => "py-spy",
            With::CProfile => "cProfile",
            With::Node => "node --cpu-prof",
            With::Go => "go's pprof",
        }
    }
}

/// A program on `path`, whole (on Windows with its usual endings).
fn find(name: &str, path: &OsStr) -> Option<PathBuf> {
    let ends: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat", ""] } else { &[""] };
    std::env::split_paths(path)
        .filter(|d| d.is_absolute())
        .find_map(|d| ends.iter().map(|e| d.join(format!("{name}{e}"))).find(|p| p.is_file()))
}

/// The program a command starts, by its name: `python` for `/usr/bin/python3.12`.
fn program(word: &str) -> String {
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word).to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    if name == "py" || name.strip_prefix("python").is_some_and(|v| v.chars().all(|c| c.is_ascii_digit() || c == '.')) {
        return "python".into();
    }
    name.to_string()
}

/// How a command is measured with what is installed, or why it cannot be.
fn choose(cmd: &Cmd, path: &OsStr) -> Result<With, String> {
    let perf = || find("perf", path).map(|_| With::Perf);
    let none = |of: &str| {
        Err(format!(
            "No profiler for this command is installed here ({of}), and none is installed for you. Installing one is the person's to do; --compare (compare_with) times two commands without one."
        ))
    };
    let Cmd::Words(w) = cmd else {
        return perf().map_or_else(|| none("perf reads a shell line; give one plain command for the others"), Ok);
    };
    match program(&w[0]).as_str() {
        "python" if find("py-spy", path).is_some() => Ok(With::PySpy),
        // cProfile runs a script or a module, not `-c` or the prompt.
        "python" if w.get(1).is_some_and(|a| a == "-m" || !a.starts_with('-')) => Ok(With::CProfile),
        "node" if w.len() > 1 => Ok(With::Node),
        "go" if w.get(1).is_some_and(|a| a == "test") => Ok(With::Go),
        _ => perf().map_or_else(|| none("perf"), Ok),
    }
}

/// One function in a stack.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Frame {
    pub name: String,
    pub file: Option<String>,
    pub line: usize,
    /// Told to be the system's (the kernel, a system library), whatever its name.
    pub system: bool,
}

/// What a profiler recorded: each stack met (the innermost function first) and how much was spent in it.
#[derive(Debug, Default)]
pub struct Stacks {
    frames: Vec<Frame>,
    ids: HashMap<Frame, usize>,
    stacks: HashMap<Vec<usize>, f64>,
}

impl Stacks {
    fn add(&mut self, stack: impl IntoIterator<Item = Frame>, weight: f64) {
        let ids = stack.into_iter().map(|f| {
            *self.ids.entry(f).or_insert_with_key(|f| {
                self.frames.push(f.clone());
                self.frames.len() - 1
            })
        });
        *self.stacks.entry(ids.collect()).or_default() += weight;
    }

    fn total(&self) -> f64 {
        self.stacks.values().sum()
    }
}

/// `perf script -F comm,ip,sym,dso`: a line for each sample, its frames under it, the innermost first.
pub fn read_perf(lines: impl Iterator<Item = String>) -> Stacks {
    let mut out = Stacks::default();
    let mut stack: Vec<Frame> = Vec::new();
    for line in lines {
        let t = line.trim();
        if line.starts_with([' ', '\t']) && !t.is_empty() {
            let Some((ip, rest)) = t.split_once(' ') else { continue };
            if !ip.chars().all(|c| c.is_ascii_hexdigit()) {
                continue;
            }
            let (name, dso) = match rest.rfind(" (") {
                Some(at) => (&rest[..at], rest[at + 2..].trim_end_matches(')')),
                None => (rest, ""),
            };
            let system = dso.starts_with('[')
                || ["/lib/", "/lib64/", "/usr/lib/", "/usr/lib64/"].iter().any(|d| dso.starts_with(d));
            stack.push(Frame { name: demangled(name.trim()), file: None, line: 0, system });
        } else if !stack.is_empty() {
            out.add(std::mem::take(&mut stack), 1.0);
        }
    }
    if !stack.is_empty() {
        out.add(stack, 1.0);
    }
    out
}

/// A symbol without the hash Rust puts after it and what is said past its name.
fn demangled(name: &str) -> String {
    let name = name.split("+0x").next().unwrap_or(name);
    match name.rsplit_once("::h") {
        Some((front, h)) if h.len() == 16 && h.chars().all(|c| c.is_ascii_hexdigit()) => front.to_string(),
        _ => name.to_string(),
    }
}

/// py-spy's `raw` output: `outer (file.py:12);inner (file.py:3) 42`.
pub fn read_py_spy(lines: impl Iterator<Item = String>) -> Stacks {
    let mut out = Stacks::default();
    for line in lines {
        let Some((stack, n)) = line.trim_end().rsplit_once(' ') else { continue };
        let Ok(n) = n.parse::<f64>() else { continue };
        let frame = |f: &str| {
            let (name, place) = f.trim_end_matches(')').rsplit_once(" (")?;
            let (file, line) = place.rsplit_once(':').unwrap_or((place, "0"));
            Some(Frame { name: name.into(), file: Some(file.into()), line: line.parse().unwrap_or(0), system: false })
        };
        out.add(stack.rsplit(';').filter_map(frame), n);
    }
    out
}

/// A function in a cProfile file: its file, line and name.
type Py = (String, usize, String);
/// One that called a function: it, and the function's seconds under it, its own and with what it called.
type Caller = (Py, f64, f64);

/// What [`PSTATS`] prints of a cProfile file: a JSON array for each function, `[file, line, name, seconds of its own,
/// [[file, line, name, seconds of its own under this caller, seconds with what it called under it], …]]`. It holds no
/// stacks, but who called whom and for how long, so the time of a function is shared out among those above it by that:
/// exact for its callers, an estimate further up.
pub fn read_cprofile(lines: impl Iterator<Item = String>) -> Stacks {
    /// Below this part of a function's time, those further up are not looked for.
    const LEAST: f64 = 0.01;
    type Line = (String, usize, String, f64, Vec<(String, usize, String, f64, f64)>);
    let mut all: HashMap<Py, (f64, Vec<Caller>)> = HashMap::new();
    let mut order = Vec::new();
    for line in lines {
        let Ok((file, line, name, own, callers)) = serde_json::from_str::<Line>(&line) else { continue };
        let callers = callers.into_iter().map(|(f, l, n, own, all)| ((f, l, n), own, all)).collect();
        order.push((file.clone(), line, name.clone()));
        all.insert((file, line, name), (own, callers));
    }
    let frame = |(file, line, name): &Py| Frame {
        name: name.clone(),
        file: Some(file.clone()),
        line: *line,
        system: file == "~",
    };
    let mut out = Stacks::default();
    for f in &order {
        let Some((own, _)) = all.get(f).filter(|(own, _)| *own > 0.0) else { continue };
        let mut open: Vec<(Vec<&Py>, f64)> = vec![(vec![f], 1.0)];
        while let Some((stack, part)) = open.pop() {
            let Some((_, callers)) = stack.last().and_then(|at| all.get(*at)) else { continue };
            // By a function's own time under each caller, then by all it took there.
            let time = |c: &Caller| if stack.len() == 1 { c.1 } else { c.2 };
            // One that calls itself, straight or by others, is not gone through again.
            let above: Vec<&Caller> = callers.iter().filter(|c| !stack.contains(&&c.0) && time(c) > 0.0).collect();
            let sum: f64 = above.iter().map(|c| time(c)).sum();
            if above.is_empty() || part < LEAST || stack.len() > 50 {
                out.add(stack.into_iter().map(frame), own * part);
                continue;
            }
            for c in above {
                open.push(([&stack[..], &[&c.0]].concat(), part * time(c) / sum));
            }
        }
    }
    out
}

/// Reads a cProfile file, which only Python can.
const PSTATS: &str = "import json,pstats,sys\nfor (f,l,n),v in pstats.Stats(sys.argv[1]).stats.items(): print(json.dumps([f,l,n,v[2],[[*c,t[2],t[3]] for c,t in v[4].items()]]))";

/// Node's `.cpuprofile`.
pub fn read_cpuprofile(text: &str) -> Stacks {
    let mut out = Stacks::default();
    let Ok(v) = serde_json::from_str::<Value>(text) else { return out };
    let nodes = v["nodes"].as_array().map(Vec::as_slice).unwrap_or_default();
    let (mut frames, mut parent): (HashMap<u64, Frame>, HashMap<u64, u64>) = Default::default();
    for n in nodes {
        let id = n["id"].as_u64().unwrap_or(0);
        for c in n["children"].as_array().into_iter().flatten().filter_map(Value::as_u64) {
            parent.insert(c, id);
        }
        let f = &n["callFrame"];
        let name = match f["functionName"].as_str().unwrap_or_default() {
            "" => "(anonymous)",
            n => n,
        };
        let url = f["url"].as_str().unwrap_or_default();
        // Lines are counted from 0 there.
        let line = f["lineNumber"].as_i64().map_or(0, |l| usize::try_from(l + 1).unwrap_or(0));
        let system = url.is_empty() || url.starts_with("node:");
        frames.insert(id, Frame { name: name.into(), file: Some(path_of(url)), line, system });
    }
    let times = v["timeDeltas"].as_array();
    for (i, id) in v["samples"].as_array().into_iter().flatten().filter_map(Value::as_u64).enumerate() {
        // Time node waited in is not the program's.
        if frames.get(&id).is_some_and(|f| f.name == "(idle)") {
            continue;
        }
        let weight = times.and_then(|t| t.get(i)).and_then(Value::as_f64).unwrap_or(1.0).max(0.0);
        let mut stack = Vec::new();
        let mut at = Some(id);
        // A loop in a damaged file ends too.
        while let Some(f) = at.and_then(|a| frames.get(&a)).filter(|_| stack.len() < 1000) {
            stack.push(f.clone());
            at = at.and_then(|a| parent.get(&a).copied());
        }
        out.add(stack, weight);
    }
    out
}

/// A `file://` address as a path.
fn path_of(url: &str) -> String {
    let Some(p) = url.strip_prefix("file://") else { return url.to_string() };
    // `/C:/x` on Windows.
    let p = if p.as_bytes().get(2) == Some(&b':') { &p[1..] } else { p };
    let mut out = Vec::new();
    let mut bytes = p.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hex: Vec<u8> = bytes.by_ref().take(2).collect();
            let n = std::str::from_utf8(&hex).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
            out.push(n.unwrap_or(b'%'));
        } else {
            out.push(b);
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `go tool pprof -top -filefunctions`: each function's own share, its name and its file.
pub fn read_pprof(text: &str) -> Stacks {
    let mut out = Stacks::default();
    let rows = text.lines().skip_while(|l| !l.trim_start().starts_with("flat")).skip(1);
    let mut told = 0.0;
    for l in rows {
        let mut w = l.split_whitespace();
        let share = w.nth(1).and_then(|s| s.strip_suffix('%')).and_then(|s| s.parse::<f64>().ok());
        let Some(share) = share else { continue };
        let rest: Vec<&str> = w.skip(3).filter(|w| *w != "(inline)").collect();
        let Some((file, name)) = rest.split_last() else { continue };
        told += share;
        let (name, file) =
            if name.is_empty() { (file.to_string(), None) } else { (name.join(" "), Some(file.to_string())) };
        out.add([Frame { name, system: file.is_none(), file, line: 0 }], share);
    }
    // What was too small to be listed.
    if told > 0.0 && told < 100.0 {
        out.add([Frame { name: "(the rest)".into(), system: true, ..Frame::default() }], 100.0 - told);
    }
    out
}

/// A function of the project and its share of the time.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub name: String,
    /// From the project's root, with `/`.
    pub file: String,
    pub line: usize,
    /// Of all the time measured, from 0 to 100.
    pub share: f64,
}

/// A file of the project's own, from its root: not one under a folder others' code is put in.
fn ours(root: &Path, file: &str) -> Option<String> {
    // Python's names for what is no file: `<frozen importlib._bootstrap>`, `<string>`.
    if file.starts_with('<') {
        return None;
    }
    let p = Path::new(file);
    let whole = if p.is_absolute() { p.to_path_buf() } else { root.join(p) };
    let real = std::fs::canonicalize(&whole).unwrap_or(whole);
    let rel = ca_workspace::name_below(root, &real)?;
    let theirs = ["node_modules", "site-packages", ".venv", "venv", "vendor", "target", "third_party", ".tox"];
    (!rel.split('/').any(|d| theirs.contains(&d))).then_some(rel)
}

/// The last name in a symbol: `walk` of `app::search::walk::{{closure}}` and of `<T as app::Go>::walk`.
fn last_name(symbol: &str) -> String {
    let mut plain = String::new();
    let mut depth = 0i32;
    for c in symbol.chars() {
        match c {
            '<' => depth += 1,
            '>' => depth -= 1,
            _ if depth <= 0 => plain.push(c),
            _ => {}
        }
    }
    let plain = plain.split('(').next().unwrap_or_default().to_string();
    let last = plain.split("::").filter(|p| !p.is_empty() && !p.starts_with('{')).last().unwrap_or_default();
    last.rsplit('.').next().unwrap_or(last).trim().to_string()
}

/// Where the project declares the symbols a profiler names without a file. A symbol with a path (`app::search::walk`)
/// is the declaration whose file, folder or container the path names; one several could be is none of them.
fn placed(root: &Path, symbols: &[&str]) -> HashMap<String, (String, usize)> {
    let mut by_name: HashMap<String, Vec<&str>> = HashMap::new();
    for s in symbols {
        let first = s.trim_start_matches('<').split("::").next().unwrap_or_default();
        if !matches!(first, "std" | "core" | "alloc" | "hashbrown") {
            by_name.entry(last_name(s)).or_default().push(s);
        }
    }
    by_name.remove("");
    let mut found: HashMap<&str, Vec<(String, usize)>> = HashMap::new();
    for e in crate::code_index::walker(root).flatten() {
        let (p, small) = (e.path(), e.metadata().is_ok_and(|m| m.is_file() && m.len() <= crate::code_index::LARGEST));
        if !small || lang_of(p).is_none_or(|l| l == Lang::Markdown) {
            continue;
        }
        let Some(rel) = p.strip_prefix(root).ok().map(|r| r.to_string_lossy().replace('\\', "/")) else { continue };
        if parse::secret_name(&rel) || ours(root, &rel).is_none() {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(p) else { continue };
        if !by_name.keys().any(|n| text.contains(n.as_str())) {
            continue;
        }
        for d in declarations(&rel, &text).into_iter().filter(|d| matches!(d.kind, "function" | "method")) {
            for s in by_name.get(&d.name).into_iter().flatten() {
                let path: Vec<&str> = s.split(['<', '>', ' ', ':', '&']).filter(|p| !p.is_empty()).collect();
                let of_it = |w: &str| {
                    let w = w.replace('-', "_");
                    path.iter().any(|p| *p == w)
                };
                let named = path.len() < 2
                    || (!d.container.is_empty() && of_it(&d.container))
                    || rel.split('/').any(|part| of_it(part.split('.').next().unwrap_or(part)));
                if named {
                    found.entry(s).or_default().push((rel.clone(), d.line));
                }
            }
        }
    }
    let one = |(s, mut at): (&str, Vec<(String, usize)>)| {
        // Of several, the one whose file's own name the symbol has.
        if at.len() > 1 {
            let stem = |f: &str| f.rsplit('/').next().and_then(|f| f.split('.').next()).unwrap_or_default().to_string();
            at.retain(|(f, _)| s.split("::").any(|p| p == stem(f)));
        }
        (at.len() == 1).then(|| (s.to_string(), at.remove(0)))
    };
    found.into_iter().filter_map(one).collect()
}

/// What was recorded, by the project's functions, the largest share first: a stack counts for the innermost function
/// of the project in it, with what that called outside the project. The second is the share of the stacks with none.
pub fn fold(root: &Path, s: &Stacks) -> (Vec<Row>, f64) {
    let unplaced: Vec<&str> =
        s.frames.iter().filter(|f| f.file.is_none() && !f.system).map(|f| f.name.as_str()).collect();
    let places = if unplaced.is_empty() { HashMap::new() } else { placed(root, &unplaced) };
    let known: Vec<Option<(String, usize)>> = s
        .frames
        .iter()
        .map(|f| match (&f.file, f.system) {
            (_, true) => None,
            (Some(file), _) => {
                let rel = ours(root, file)?;
                let line = if f.line > 0 { f.line } else { declared_at(root, &rel, &f.name) };
                Some((rel, line))
            }
            (None, _) => places.get(&f.name).cloned(),
        })
        .collect();
    let total = s.total();
    if total <= 0.0 {
        return (vec![], 0.0);
    }
    let mut rows: HashMap<(String, String), (usize, f64)> = HashMap::new();
    let mut outside = 0.0;
    for (stack, weight) in &s.stacks {
        match stack.iter().find_map(|i| known[*i].as_ref().map(|k| (*i, k))) {
            Some((i, (file, line))) => {
                let row = rows.entry((file.clone(), s.frames[i].name.clone())).or_insert((*line, 0.0));
                row.0 = row.0.min(*line);
                row.1 += weight;
            }
            None => outside += weight,
        }
    }
    let mut rows: Vec<Row> =
        rows.into_iter().map(|((file, name), (line, w))| Row { name, file, line, share: w / total * 100.0 }).collect();
    rows.sort_by(|a, b| b.share.total_cmp(&a.share).then_with(|| (&a.file, a.line).cmp(&(&b.file, b.line))));
    (rows, outside / total * 100.0)
}

/// The line a file declares a function at, 1 when it is not found.
fn declared_at(root: &Path, rel: &str, name: &str) -> usize {
    let text = std::fs::read_to_string(root.join(rel)).unwrap_or_default();
    let name = last_name(name);
    declarations(rel, &text).into_iter().find(|d| d.name == name).map_or(1, |d| d.line)
}

/// The profile in words.
fn said(with: With, rows: &[Row], outside: f64, raw: &Path) -> String {
    let mut out = format!("Where the time went, by {}:", with.name());
    if rows.is_empty() {
        out = format!("{} recorded nothing in this project's own functions.", with.name());
        if with == With::Perf {
            out.push_str(" A program built without symbols, or without frame pointers, gives perf no names to tell.");
        }
    }
    for r in rows.iter().take(ROWS) {
        out.push_str(&format!("\n{:>6.1}%  {}:{}  {}", r.share, r.file, r.line, r.name));
    }
    if rows.len() > ROWS {
        let rest: f64 = rows.iter().skip(ROWS).map(|r| r.share).sum();
        out.push_str(&format!("\n{rest:>6.1}%  in {} more functions of the project", rows.len() - ROWS));
    }
    if outside >= 0.05 {
        let what = if matches!(with, With::CProfile | With::Go) {
            "in functions outside the project"
        } else {
            "with no function of the project running"
        };
        out.push_str(&format!("\n{outside:>6.1}%  {what}"));
    }
    out.push_str(&format!("\nThe whole recording: {}", raw.display()));
    out
}

/// Why perf may not measure here: the setting that stops it, as the system has it now.
fn stopped_by(text: &str, paranoid: Option<&str>) -> Option<String> {
    let lower = text.to_lowercase();
    let hit = ["perf_event_paranoid", "no permission", "permission denied", "operation not permitted", "not permitted"];
    if !(lower.contains("perf") && hit.iter().any(|h| lower.contains(h))) {
        return None;
    }
    let now = paranoid
        .map_or(String::new(), |p| format!(" (it is {} now; perf needs 2 or less for your own programs)", p.trim()));
    Some(format!(
        "perf may not measure here: the system's setting kernel.perf_event_paranoid{now} or a sandbox stops it. Nothing was changed. Whether to change it is the person's to decide; --compare (compare_with) times two commands without perf."
    ))
}

/// The profiler of a command's time.
pub struct Profiler {
    /// Where recordings are kept.
    pub raw: PathBuf,
    /// Where programs are looked for.
    pub path: OsString,
}

/// What a profiler's own reader says of a recording; `None` where it failed and said nothing of it.
fn read_with(with: With, made: (String, Vec<String>), cwd: &Path) -> Result<Option<Stacks>, String> {
    let (program, args) = made;
    let mut c = std::process::Command::new(program);
    c.args(args).current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    for v in crate::HIDDEN_VARS {
        c.env_remove(v);
    }
    crate::ordinary(&mut c);
    let mut child = c.spawn().map_err(|e| e.to_string())?;
    let out = child.stdout.take().ok_or("its reader said nothing")?;
    // Read as it comes: a long recording's text is far larger than what is kept of it.
    let lines = std::io::BufReader::new(out).split(b'\n').map_while(Result::ok);
    let lines = lines.map(|l| String::from_utf8_lossy(&l).into_owned());
    let stacks = match with {
        With::Perf => read_perf(lines),
        With::CProfile => read_cprofile(lines),
        _ => read_pprof(&lines.collect::<Vec<_>>().join("\n")),
    };
    let ended = child.wait().map_err(|e| e.to_string())?;
    Ok((ended.success() || !stacks.stacks.is_empty()).then_some(stacks))
}

impl Profiler {
    /// Recordings in the data folder's `profiles`.
    pub fn new(data: &Path) -> Self {
        Self { raw: data.join("profiles"), path: std::env::var_os("PATH").unwrap_or_default() }
    }

    /// The command run and measured, for at most `limit`.
    pub async fn profile(&self, cmd: &Cmd, limit: Duration, ctx: &Context) -> Output {
        let with = match choose(cmd, &self.path) {
            Ok(w) => w,
            Err(why) => return Output::error(why),
        };
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
        let dir = self.raw.join(format!("{at}-{}", std::process::id()));
        if let Err(e) = std::fs::create_dir_all(&dir) {
            return Output::error(format!("{} could not be made: {e}", dir.display()));
        }
        // In the sandbox the recording's folder may be written too, and no other.
        let mut ctx = ctx.clone();
        if let Some(s) = &ctx.sandbox {
            let mut s = s.as_ref().clone();
            s.writable.push(dir.clone());
            ctx.sandbox = Some(std::sync::Arc::new(s));
        }
        let (program, args, raw) = self.command(with, cmd, &dir, &ctx);
        let ran = self.started(&program, &args, &cmd.shown(), limit, &ctx).await;
        let stacks = self.read(with, &program, &raw, &ctx).await;
        let output = format!("What the command said:\n{}", ran.text);
        let (raw, stacks) = match stacks {
            Ok(s) => s,
            Err(why) => {
                let _ = std::fs::remove_dir(&dir);
                let paranoid = std::fs::read_to_string("/proc/sys/kernel/perf_event_paranoid").ok();
                let why = (with == With::Perf)
                    .then(|| stopped_by(&ran.text, paranoid.as_deref()))
                    .flatten()
                    .unwrap_or_else(|| format!("{} recorded nothing: {why}", with.name()));
                return Output::error(format!("{why}\n{output}"));
            }
        };
        let root = ctx.workspace.root().to_path_buf();
        let folded = tokio::task::spawn_blocking(move || fold(&root, &stacks)).await;
        let Ok((rows, outside)) = folded else { return Output::error("the recording could not be read") };
        let text = format!("{}\n{output}", said(with, &rows, outside, &raw));
        // A command that failed was measured all the same: its own words say how it ended.
        Output { text, is_error: false, wrote: vec![], whole: None }
    }

    /// The program, its arguments and the file it records in.
    fn command(&self, with: With, cmd: &Cmd, dir: &Path, ctx: &Context) -> (String, Vec<String>, PathBuf) {
        let whole = |name: &str| find(name, &self.path).map_or(name.to_string(), |p| p.to_string_lossy().into_owned());
        let words = match cmd {
            Cmd::Words(w) => w.clone(),
            Cmd::Line(l) => {
                let (shell, mut flags) = crate::shell_for(ctx.shell.as_deref());
                flags.push(l.clone());
                [vec![shell], flags].concat()
            }
        };
        let own = |file: &str| {
            let p = dir.join(file);
            (p.to_string_lossy().into_owned(), p)
        };
        let s = |a: &[&str]| a.iter().map(|a| a.to_string()).collect::<Vec<String>>();
        let first = if words[0].contains(['/', '\\']) { words[0].clone() } else { whole(&words[0]) };
        match with {
            With::Perf => {
                let (f, raw) = own("perf.data");
                (whole("perf"), [s(&["record", "-q", "-g", "-F", RATE, "-o", &f, "--"]), words].concat(), raw)
            }
            With::PySpy => {
                let (f, raw) = own("py-spy.txt");
                let a = s(&["record", "-f", "raw", "--function", "--full-filenames", "-r", RATE, "-o", &f, "--"]);
                (whole("py-spy"), [a, words].concat(), raw)
            }
            With::CProfile => {
                let (f, raw) = own("cprofile.prof");
                (first, [s(&["-m", "cProfile", "-o", &f]), words[1..].to_vec()].concat(), raw)
            }
            With::Node => {
                let (f, raw) = own("node.cpuprofile");
                let _ = f;
                let d = dir.to_string_lossy().into_owned();
                let a =
                    vec!["--cpu-prof".into(), format!("--cpu-prof-dir={d}"), "--cpu-prof-name=node.cpuprofile".into()];
                (first, [a, words[1..].to_vec()].concat(), raw)
            }
            With::Go => {
                let (f, raw) = own("cpu.pprof");
                let bin = dir.join("tests.bin").to_string_lossy().into_owned();
                (first, [s(&["test", "-cpuprofile", &f, "-o", &bin]), words[2..].to_vec()].concat(), raw)
            }
        }
    }

    /// A program run as the agent's commands are.
    async fn started(&self, program: &str, args: &[String], shown: &str, limit: Duration, ctx: &Context) -> Output {
        let watch = crate::hosts::Watch::of(ctx);
        let made = || ctx.command(program, args);
        watch.said(crate::shell::as_commands_run(made, program, shown, limit, ctx).await)
    }

    /// What was recorded, read with the profiler's own reader where its file needs one.
    async fn read(&self, with: With, program: &str, raw: &Path, ctx: &Context) -> Result<(PathBuf, Stacks), String> {
        if !raw.is_file() {
            return Err("no recording was made".into());
        }
        let file = raw.to_string_lossy().into_owned();
        let s = |a: &[&str]| a.iter().map(|a| a.to_string()).collect::<Vec<String>>();
        let reader = match with {
            With::Perf => Some(s(&["script", "-i", &file, "-F", "comm,ip,sym,dso"])),
            With::CProfile => Some(s(&["-c", PSTATS, &file])),
            With::Go => {
                Some(s(&["tool", "pprof", "-top", "-filefunctions", "-nodecount=500", "-nodefraction=0", &file]))
            }
            With::PySpy | With::Node => None,
        };
        let (ctx, program) = (ctx.clone(), program.to_string());
        let read = tokio::task::spawn_blocking(move || -> Result<Stacks, String> {
            let Some(reader) = reader else {
                let text = std::fs::read_to_string(&file).map_err(|e| e.to_string())?;
                let lines = text.lines().map(str::to_string);
                return Ok(if with == With::Node { read_cpuprofile(&text) } else { read_py_spy(lines) });
            };
            // Reading changes nothing: where nothing came (its sandbox could not be made for a socket that went just
            // then) it is read once more.
            let read = || read_with(with, ctx.command(&program, &reader), ctx.workspace.cwd());
            let first = read()?;
            let again = if first.is_none() { read()? } else { first };
            again.ok_or_else(|| "its recording could not be read".into())
        });
        let stacks = read.await.map_err(|e| e.to_string())??;
        if stacks.total() <= 0.0 {
            return Err(format!("the command ended before anything was measured ({})", raw.display()));
        }
        Ok((raw.to_path_buf(), stacks))
    }

    /// Two commands timed against each other, `runs` times each and in turn, so that what the machine does meanwhile
    /// falls on both.
    pub async fn compare(&self, a: &str, b: &str, runs: usize, limit: Duration, ctx: &Context) -> Output {
        if !(2..=MOST_RUNS).contains(&runs) {
            return Output::error(format!("{runs} runs of each: it takes 2 to {MOST_RUNS}. Nothing was run."));
        }
        let (mut of_a, mut of_b) = (Vec::new(), Vec::new());
        let (shell, flags) = crate::shell_for(ctx.shell.as_deref());
        for i in 0..runs {
            for (which, line, times) in [("A", a, &mut of_a), ("B", b, &mut of_b)] {
                let args = [flags.clone(), vec![line.to_string()]].concat();
                let began = Instant::now();
                let ran = self.started(&shell, &args, line, limit, ctx).await;
                if ran.is_error {
                    return Output::error(format!(
                        "{which} failed in run {}, so nothing is compared.\n{}",
                        i + 1,
                        ran.text
                    ));
                }
                times.push(began.elapsed().as_secs_f64());
            }
        }
        Output::ok(compared(&of_a, &of_b))
    }
}

fn median(times: &[f64]) -> f64 {
    let mut t = times.to_vec();
    t.sort_by(f64::total_cmp);
    let mid = t.len() / 2;
    match t.len() {
        0 => 0.0,
        n if n % 2 == 1 => t[mid],
        _ => (t[mid - 1] + t[mid]) / 2.0,
    }
}

/// Two commands' times in words: the medians, how far the runs of each lie apart, and whether the difference is more
/// than that.
pub fn compared(a: &[f64], b: &[f64]) -> String {
    let ends = |t: &[f64]| {
        (t.iter().copied().fold(f64::INFINITY, f64::min), t.iter().copied().fold(f64::NEG_INFINITY, f64::max))
    };
    let line = |which: &str, t: &[f64]| {
        let (low, high) = ends(t);
        format!("{which}: {:.3} s in the middle, {low:.3} to {high:.3} over {} runs", median(t), t.len())
    };
    let ((la, ha), (lb, hb)) = (ends(a), ends(b));
    let (ma, mb) = (median(a), median(b));
    let spread = (ha - la).max(hb - lb);
    let by = (ma - mb).abs();
    let share = if ma > 0.0 { by / ma * 100.0 } else { 0.0 };
    let verdict = if by <= spread {
        format!(
            "The difference ({by:.3} s, {share:.1}%) is within the spread of the runs ({spread:.3} s): it is noise, not a gain."
        )
    } else {
        let word = if mb < ma { "faster" } else { "slower" };
        format!("B is {word} than A by {by:.3} s ({share:.1}%), more than the spread of the runs ({spread:.3} s).")
    };
    format!("{}\n{}\n{verdict}", line("A", a), line("B", b))
}

#[async_trait::async_trait]
impl Tool for Profiler {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: NAME.into(),
            description: "Runs a command under an installed profiler: this project's functions by share of the time, with file and line. With compare_with: times both, and says if the difference is noise.".into(),
            parameters: json!({"type": "object", "properties": {
                "command": {"type": "string"},
                "compare_with": {"type": "string", "description": "A second command."},
                "runs": {"type": "integer", "description": "Of each: 2 to 20 (default 5)."}
            }, "required": ["command"]}),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Shell
    }
    /// The commands it runs, so that the rules about commands are about them.
    fn subject(&self, args: &Value) -> String {
        let of = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        match of("compare_with") {
            b if b.is_empty() => of("command"),
            // An escape at the end of the first must not take the mark between them for its own.
            b if of("command").ends_with(['\\', '^', '`']) => format!("{} ; {b}", of("command")),
            b => format!("{}; {b}", of("command")),
        }
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let command = match arg_str(&args, "command") {
            Ok(c) => c.to_string(),
            Err(o) => return o,
        };
        if ctx.as_root {
            return Output::error("profile runs nothing as root: measure it without sudo, or use run_shell.");
        }
        match args.get("compare_with").and_then(Value::as_str).filter(|b| !b.is_empty()) {
            Some(b) => {
                let runs = arg_u64(&args, "runs").map_or(RUNS, |n| n as usize);
                self.compare(&command, b, runs, ctx.shell_timeout, ctx).await
            }
            None => self.profile(&Cmd::of(&command), MOST, ctx).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::context;

    fn lines(s: &str) -> impl Iterator<Item = String> + '_ {
        s.lines().map(str::to_string)
    }

    fn put(root: &Path, path: &str, text: &str) {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    }

    fn rows(root: &Path, s: &Stacks) -> (Vec<(String, String, usize, u32)>, u32) {
        let (r, out) = fold(root, s);
        (r.into_iter().map(|r| (r.name, r.file, r.line, r.share.round() as u32)).collect(), out.round() as u32)
    }

    #[test]
    fn a_plain_command_is_its_words_and_a_shells_line_is_not() {
        assert_eq!(
            Cmd::of("python a.py 'b c' \"\""),
            Cmd::Words(vec!["python".into(), "a.py".into(), "b c".into(), String::new()])
        );
        for line in ["a | b", "A=1 b", "a > x", "a $HOME", "a 'b", "a\nb", "a && b"] {
            assert_eq!(Cmd::of(line), Cmd::Line(line.into()));
        }
        assert_eq!((program("/usr/bin/python3.12"), program("node.exe")), ("python".to_string(), "node".to_string()));
        assert_eq!(program("pythonista"), "pythonista");
    }

    #[test]
    fn perfs_stacks_count_for_the_innermost_function_of_the_project() {
        let (d, ctx) = context();
        put(d.path(), "src/search.rs", "fn other() {}\n\npub fn walk() {\n}\n");
        put(d.path(), "src/main.rs", "fn main() {\n}\n");
        let text = "app 12\n\t  55aa memcpy (/usr/lib/libc.so.6)\n\t  55ab app::search::walk::{{closure}}::h0123456789abcdef (/x/app)\n\t  55ac app::main::main (/x/app)\n\napp 12\n\t  55ad app::main::main (/x/app)\n\napp 12\n\t  55ae std::io::walk (/x/app)\n\napp 12\n\t  55af walk ([kernel.kallsyms])\n";
        let s = read_perf(lines(text));
        assert_eq!(s.total(), 4.0);
        let (r, outside) = rows(ctx.workspace.root(), &s);
        assert_eq!(
            r,
            [
                ("app::main::main".to_string(), "src/main.rs".to_string(), 1, 25),
                ("app::search::walk::{{closure}}".into(), "src/search.rs".into(), 3, 25)
            ]
        );
        assert_eq!(outside, 50);
        assert_eq!(last_name("<app::Car as app::Go<u8>>::go"), "go");
    }

    #[test]
    fn py_spys_and_cprofiles_functions_have_their_files_and_lines() {
        let (d, ctx) = context();
        put(d.path(), "app/work.py", "def outer():\n    pass\n");
        let root = ctx.workspace.root();
        let file = root.join("app/work.py");
        let f = file.display();
        let text =
            format!("outer ({f}:1);inner ({f}:9) 3\nouter ({f}:1);loads (/usr/lib/python3/json/x.py:4) 1\nbroken\n");
        let (r, outside) = rows(root, &read_py_spy(lines(&text)));
        assert_eq!(
            r,
            [("inner".to_string(), "app/work.py".to_string(), 9, 75), ("outer".into(), "app/work.py".into(), 1, 25)]
        );
        assert_eq!(outside, 0);
        // As Python 3 keeps it, the times made round: `outer` runs 0.1 s, `inner` 0.2 s, and `json.dumps`, which both
        // call and which goes on to the encoder and into C, 0.7 s in all: 0.1 s for `outer` and 0.6 s for `inner`.
        let (work, json_py) = (file.to_string_lossy().into_owned(), "/usr/lib/python3/json/encoder.py");
        let all = [
            json!([work, 1, "outer", 0.1, [["~", 0, "<built-in method exec>", 0.1, 1.0]]]),
            json!([work, 9, "inner", 0.2, [[work, 1, "outer", 0.2, 0.8]]]),
            json!([json_py, 1, "dumps", 0.07, [[work, 1, "outer", 0.01, 0.1], [work, 9, "inner", 0.06, 0.6]]]),
            json!([json_py, 200, "encode", 0.0, [[json_py, 1, "dumps", 0.0, 0.63]]]),
            json!(["~", 0, "<built-in method c_encode>", 0.63, [[json_py, 200, "encode", 0.63, 0.63]]]),
            json!(["~", 0, "<built-in method exec>", 0.0, []]),
        ];
        let text = all.map(|v| v.to_string()).join("\n") + "\nno json";
        let (r, outside) = rows(root, &read_cprofile(lines(&text)));
        assert_eq!(
            r,
            [("inner".to_string(), "app/work.py".to_string(), 9, 80), ("outer".into(), "app/work.py".into(), 1, 20)],
            "with what each called of the library, and what that called"
        );
        assert_eq!(outside, 0);
        // One that calls itself ends, and its time is not lost.
        let own = json!([work, 1, "outer", 0.4, [[work, 1, "outer", 0.4, 0.4]]]).to_string();
        assert_eq!(rows(root, &read_cprofile(lines(&own))).0[0].3, 100);
    }

    #[test]
    fn nodes_samples_are_followed_to_the_projects_functions() {
        let (d, ctx) = context();
        put(d.path(), "a b.js", "function work() {}\n");
        let root = ctx.workspace.root();
        let path = root.join("a b.js").to_string_lossy().replace('\\', "/").replace(' ', "%20");
        let url = if path.starts_with('/') { format!("file://{path}") } else { format!("file:///{path}") };
        let node = |id: u64, name: &str, url: &str, children: &[u64]| json!({"id": id, "callFrame": {"functionName": name, "url": url, "lineNumber": 0}, "children": children});
        let v = json!({
            "nodes": [node(1, "(root)", "", &[2, 4]), node(2, "work", &url, &[3]), node(3, "read", "node:fs", &[]), node(4, "(idle)", "", &[])],
            "samples": [3, 2, 1, 4], "timeDeltas": [500, 250, 250, 9000]
        });
        let (r, outside) = rows(root, &read_cpuprofile(&v.to_string()));
        // Windows' own long form of a path is not what its address says, which is then compared as text.
        assert_eq!((r, outside), (vec![("work".to_string(), "a b.js".to_string(), 1, 75)], 25));
        assert_eq!(read_cpuprofile("{").total(), 0.0);
        assert_eq!(path_of("file:///C:/a%20b.js"), "C:/a b.js");
    }

    #[test]
    fn gos_top_list_is_read_with_the_declarations_lines() {
        let (d, ctx) = context();
        put(d.path(), "x.go", "package x\n\nfunc work() {\n}\n");
        let root = ctx.workspace.root();
        let f = root.join("x.go").display().to_string();
        // A path with a space would not be one word there.
        if f.contains(' ') {
            return;
        }
        let text = format!(
            "File: x.test\nType: cpu\nDuration: 1.2s\n      flat  flat%   sum%        cum   cum%\n     0.50s 60.00% 60.00%      0.90s 81.82%  example.com/x.work {f}\n     0.20s 30.00% 90.00%      0.20s 30.00%  runtime.madvise /usr/local/go/src/runtime/sys.s (inline)\n"
        );
        let (r, outside) = rows(root, &read_pprof(&text));
        assert_eq!((r, outside), (vec![("example.com/x.work".to_string(), "x.go".to_string(), 3, 60)], 40));
    }

    /// A reader whose sandbox could not be made for a socket that went just then is started once more; one that cannot
    /// read what was recorded is not started without end.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_recording_is_read_though_its_readers_sandbox_could_not_be_made_at_first() {
        use crate::sandbox::fake::{sandbox_that_fails_once, starts};
        let (_d, mut ctx) = context();
        let raw = ctx.workspace.root().join("cpu.pprof");
        // Its reader is told `tool pprof -top … FILE`: here a shell that runs the file `tool`.
        std::fs::write(&raw, "").expect("written");
        let p = Profiler { raw: ctx.workspace.root().into(), path: OsString::new() };
        for (says, right) in [("echo '10ms 60% 60% 10ms 60% f a.go'", true), ("exit 1", false)] {
            let d = tempfile::tempdir().expect("temp");
            ctx.sandbox = Some(std::sync::Arc::new(sandbox_that_fails_once(d.path())));
            put(ctx.workspace.root(), "tool", &format!("echo 'flat flat% sum% cum cum%'\n{says}\n"));
            let read = p.read(With::Go, "sh", &raw, &ctx).await;
            assert_eq!(read.is_ok(), right, "{:?}", read.err());
            assert_eq!(starts(d.path()), 2);
        }
    }

    #[test]
    fn others_code_in_the_folder_is_not_the_projects() {
        let (_d, ctx) = context();
        let root = ctx.workspace.root();
        assert_eq!(ours(root, "src/a.js").as_deref(), Some("src/a.js"));
        assert_eq!(ours(root, "node_modules/x/a.js"), None);
        assert_eq!(ours(root, "/somewhere/else.js"), None);
        assert_eq!(ours(root, "<frozen importlib._bootstrap>"), None);
    }

    #[test]
    fn fifteen_functions_are_told_and_the_rest_summed() {
        let row = |n: usize| Row { name: format!("f{n}"), file: "a.rs".into(), line: n, share: 5.0 };
        let all: Vec<Row> = (1..=18).map(row).collect();
        let s = said(With::Perf, &all, 10.0, Path::new("/raw/perf.data"));
        assert_eq!(s.lines().count(), 1 + 15 + 3, "{s}");
        assert!(s.contains("15.0%  in 3 more functions") && s.ends_with("The whole recording: /raw/perf.data"), "{s}");
        assert!(said(With::Perf, &[], 100.0, Path::new("x")).contains("without symbols"));
    }

    #[test]
    fn what_stops_perf_is_named_and_not_changed() {
        let said = "Error:\nNo permission to enable cycles event.\nAccess to performance monitoring is limited: perf_event_paranoid";
        let s = stopped_by(said, Some("4\n")).expect("stopped");
        assert!(s.contains("kernel.perf_event_paranoid (it is 4 now;") && s.contains("Nothing was changed"), "{s}");
        assert_eq!(stopped_by("exit code 1\nfile not found", Some("4")), None);
    }

    #[test]
    fn a_gain_within_the_spread_is_noise_and_one_past_it_is_told() {
        let s = compared(&[1.0, 1.2, 1.1], &[1.05, 1.0, 1.1]);
        assert!(s.contains("it is noise") && s.contains("A: 1.100 s in the middle, 1.000 to 1.200 over 3 runs"), "{s}");
        let s = compared(&[1.0, 1.02, 1.01], &[0.5, 0.52, 0.51]);
        assert!(s.contains("B is faster than A by 0.500 s (49.5%)"), "{s}");
        assert!(compared(&[0.5, 0.5], &[1.0, 1.0]).contains("B is slower"));
        assert_eq!(median(&[3.0, 1.0, 2.0, 4.0]), 2.5);
    }

    #[test]
    fn the_tool_is_small_and_its_subject_is_what_it_runs() {
        let p = Profiler { raw: PathBuf::new(), path: OsString::new() };
        let bytes = serde_json::to_string(&p.def()).expect("json").len();
        assert!(bytes < 500, "{bytes} bytes");
        assert_eq!(p.kind(), Kind::Shell);
        assert_eq!(p.subject(&json!({"command": "a", "compare_with": "rm -rf b"})), "a; rm -rf b");
        assert_eq!(p.subject(&json!({"command": "a"})), "a");
        assert_eq!(p.subject(&json!({"command": "a \\", "compare_with": "b"})), "a \\ ; b");
    }

    #[tokio::test]
    async fn without_a_profiler_it_says_so_and_runs_nothing() {
        let (d, ctx) = context();
        let raw = tempfile::tempdir().expect("temp");
        let p = Profiler { raw: raw.path().join("profiles"), path: OsString::new() };
        let o = p.run(json!({"command": "touch made.txt"}), &ctx).await;
        assert!(o.is_error && o.text.contains("none is installed for you"), "{}", o.text);
        assert!(!d.path().join("made.txt").exists() && !raw.path().join("profiles").exists());
    }

    #[tokio::test]
    async fn nothing_is_profiled_as_root() {
        let (d, mut ctx) = context();
        ctx.as_root = true;
        let p = Profiler { raw: PathBuf::new(), path: OsString::new() };
        let o = p.run(json!({"command": "echo a > made.txt", "compare_with": "exit 0"}), &ctx).await;
        assert!(o.is_error && o.text.contains("as root") && !d.path().join("made.txt").exists(), "{}", o.text);
    }

    #[cfg(unix)]
    fn stand_in(dir: &Path, name: &str, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{script}")).expect("write");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("mode");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_is_run_under_the_profiler_there_and_the_recording_is_kept() {
        let (d, ctx) = context();
        put(d.path(), "src/work.rs", "fn work() {\n}\n");
        let bin = tempfile::tempdir().expect("temp");
        // Records by writing its file and running what follows `--`; reads by printing a stack.
        stand_in(
            bin.path(),
            "perf",
            "if [ \"$1\" = script ]; then printf 'app\\n\\t 55aa work (/x/app)\\n\\n'; exit 0; fi\nwhile [ \"$1\" != -- ]; do if [ \"$1\" = -o ]; then echo data > \"$2\"; fi; shift; done\nshift\nexec \"$@\"\n",
        );
        let raw = tempfile::tempdir().expect("temp");
        let p = Profiler { raw: raw.path().to_path_buf(), path: bin.path().into() };
        let o = p.run(json!({"command": "echo hello there"}), &ctx).await;
        assert!(!o.is_error && o.text.contains("100.0%  src/work.rs:1  work"), "{}", o.text);
        assert!(o.text.contains("hello there"), "{}", o.text);
        let kept = o.text.lines().find_map(|l| l.strip_prefix("The whole recording: ")).expect("named");
        assert!(Path::new(kept).is_file() && Path::new(kept).starts_with(raw.path()));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_perf_that_is_not_permitted_names_the_setting() {
        let (_d, ctx) = context();
        let bin = tempfile::tempdir().expect("temp");
        stand_in(bin.path(), "perf", "echo 'perf: No permission: perf_event_paranoid' >&2\nexit 255\n");
        let raw = tempfile::tempdir().expect("temp");
        let p = Profiler { raw: raw.path().to_path_buf(), path: bin.path().into() };
        let o = p.run(json!({"command": "echo hello"}), &ctx).await;
        assert!(o.is_error && o.text.contains("kernel.perf_event_paranoid"), "{}", o.text);
        assert_eq!(std::fs::read_dir(raw.path()).expect("dir").count(), 0, "nothing is left behind");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn two_commands_are_timed_in_turn_and_one_that_fails_stops_it() {
        let (d, ctx) = context();
        let p = Profiler { raw: PathBuf::new(), path: OsString::new() };
        let o = p
            .run(json!({"command": "echo a >> order", "compare_with": "echo b >> order; sleep 0.3", "runs": 2}), &ctx)
            .await;
        assert!(!o.is_error && o.text.contains("over 2 runs"), "{}", o.text);
        for runs in [1, 21] {
            let args = json!({"command": "echo a >> order", "compare_with": "echo b >> order", "runs": runs});
            let o = p.run(args, &ctx).await;
            assert!(o.is_error && o.text.contains("it takes 2 to 20"), "{}", o.text);
        }
        assert_eq!(std::fs::read_to_string(d.path().join("order")).expect("order"), "a\nb\na\nb\n");
        let o = p.run(json!({"command": "true", "compare_with": "exit 3"}), &ctx).await;
        assert!(o.is_error && o.text.starts_with("B failed in run 1"), "{}", o.text);
    }
}
