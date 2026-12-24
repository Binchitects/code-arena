//! The tests that a change reaches, from the code index: a changed file's tests are the ones that use the names it
//! declares where it changed, then those that import it, then those named after it (`foo.py`, `test_foo.py`), and in
//! Rust the file's own. It goes by names, as the index does: a use the text does not show (reflection, a name put
//! together at run time) is missed, and a name two things share finds the tests of both. It says what to run first,
//! never what need not be run.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use serde_json::{Value, json};

use super::tools::Files;
use super::{Entry, is_test};
use crate::project_check::{self as project, Project, Runner, below, join, parent};

/// The most test files given.
pub const MOST: usize = 10;
/// A name used by more test files than this says little of any of them.
const COMMON: usize = 40;
/// The most projects whose commands are said together.
const MOST_PROJECTS: usize = 2;

/// Said wherever the tests are: what they were found by.
pub const BY_NAME: &str =
    "Found by name in the code index: a test that reaches the change only at run time may be missed.";

/// A file that changed, named from the root, and the lines that did (from 1, both ends in); `None`: all of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed {
    pub path: String,
    pub lines: Option<Vec<(usize, usize)>>,
}

impl Changed {
    pub fn whole(path: impl Into<String>) -> Self {
        Changed { path: path.into(), lines: None }
    }
}

/// Why a test file is given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// It changed itself.
    Itself,
    /// The changed file holds tests of its own (Rust).
    Inside,
    /// It uses this changed name.
    Uses(String),
    /// It imports this changed file.
    Imports(String),
    /// It is named after this changed file.
    Named(String),
}

impl Why {
    pub fn words(&self) -> String {
        match self {
            Why::Itself => "it changed".into(),
            Why::Inside => "tests of its own".into(),
            Why::Uses(n) => format!("uses {n}"),
            Why::Imports(p) => format!("imports {p}"),
            Why::Named(p) => format!("named after {p}"),
        }
    }
}

/// The test files a change reaches, the surest first, and how many more there were than are given.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Affected {
    pub tests: Vec<(String, Why)>,
    pub more: usize,
}

fn stem(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path).split('.').next().unwrap_or("")
}

/// Whether a source file holds Rust tests of its own.
pub fn tests_inside(path: &str, e: &Entry) -> bool {
    let has = |n: &str| e.names.binary_search_by(|x| x.as_str().cmp(n)).is_ok();
    path.ends_with(".rs") && !is_test(path) && has("test") && (has("cfg") || has("tokio"))
}

/// The names a change is known by: what is declared where it changed (the innermost of each, and what holds it),
/// without the words every file has.
fn names<'a>(e: &'a Entry, lines: Option<&[(usize, usize)]>) -> Vec<&'a str> {
    const EVERYWHERE: &[&str] = &[
        "new",
        "main",
        "get",
        "set",
        "run",
        "init",
        "default",
        "from",
        "into",
        "fmt",
        "name",
        "test",
        "tests",
        "self",
        "constructor",
        "render",
        "toString",
        "index",
        "value",
        "data",
        "clone",
        "drop",
        "eq",
        "hash",
        "len",
        "next",
        "Error",
        "String",
        "Default",
        "Context",
        "Config",
        "setup",
        "setUp",
        "teardown",
        "tearDown",
        "Test",
    ];
    let mut out: Vec<&str> = Vec::new();
    let hit = |a: usize, b: usize| lines.is_none_or(|l| l.iter().any(|(x, y)| *x <= b && *y >= a));
    for s in e.symbols.iter().filter(|s| s.kind != "heading" && hit(s.line, s.end.max(s.line))) {
        if s.name.chars().count() > 2 && !EVERYWHERE.contains(&s.name.as_str()) && !out.contains(&s.name.as_str()) {
            out.push(&s.name);
        }
    }
    out
}

/// Whether one of a file's imports leads to `path`: by its last part, with the folder before it where the import
/// says one.
fn imports(e: &Entry, path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or(path);
    let base = stem(file);
    let folder = parent(path).rsplit('/').next().unwrap_or("");
    let (last, before) = match base {
        // The file stands for its folder.
        "__init__" | "index" | "mod" | "lib" => (folder, None),
        b => (b, (!folder.is_empty()).then_some(folder)),
    };
    if last.is_empty() {
        return false;
    }
    e.imports.iter().any(|i| {
        let parts: Vec<&str> =
            i.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-')).filter(|p| !p.is_empty()).collect();
        // A Go import names the package's folder.
        if path.ends_with(".go") {
            return parts.last() == Some(&folder);
        }
        parts.iter().enumerate().any(|(n, p)| {
            *p == last
                && (n == 0
                    || before.is_none_or(|b| parts[n - 1] == b)
                    || matches!(parts[n - 1], "crate" | "super" | "src")
                    || i.starts_with('.'))
        })
    })
}

/// Whether a test file is named after `path`: `test_foo.py`, `foo_test.go`, `foo.test.ts`, `FooTest.java`.
fn named_after(test: &str, path: &str) -> bool {
    let plain = |s: &str| -> String {
        let s = s.to_lowercase().replace(['-', '_'], "");
        let s = s.strip_prefix("test").unwrap_or(&s);
        let s = ["tests", "test", "spec"].iter().find_map(|e| s.strip_suffix(e)).unwrap_or(s);
        s.to_string()
    };
    let of = stem(path);
    let of = if matches!(of, "__init__" | "index" | "mod" | "lib" | "main") { stem(parent(path)) } else { of };
    let of = plain(of);
    !of.is_empty() && plain(stem(test)) == of
}

/// The test files `changed` reaches, at most [`MOST`].
pub fn affected(files: &Files, changed: &[Changed]) -> Affected {
    // By test file: how sure (less is surer), then how many of the changed names it uses.
    let mut found: BTreeMap<&str, (u8, usize, Why)> = BTreeMap::new();
    let mut give = |test: &'_ str, sure: u8, why: Why| {
        let Some((test, _)) = files.get_key_value(test) else { return };
        let e = found.entry(test.as_str()).or_insert((sure, 0, why.clone()));
        if sure < e.0 {
            (e.0, e.2) = (sure, why);
        }
        e.1 += 1;
    };
    let tests: Vec<(&String, &Entry)> =
        files.iter().filter(|(p, e)| !e.secret && !e.unread && is_test(p)).map(|(p, e)| (p, e.as_ref())).collect();
    for c in changed {
        let entry = files.get(&c.path);
        if is_test(&c.path) {
            give(&c.path, 0, Why::Itself);
        }
        if let Some(e) = entry.filter(|e| !e.secret && !e.unread) {
            if tests_inside(&c.path, e) {
                give(&c.path, 1, Why::Inside);
            }
            for n in names(e, c.lines.as_deref()) {
                let users: Vec<&&String> = tests
                    .iter()
                    .filter(|(p, t)| **p != c.path && t.names.binary_search_by(|x| x.as_str().cmp(n)).is_ok())
                    .map(|(p, _)| p)
                    .collect();
                if users.len() <= COMMON {
                    for p in users {
                        give(p, 2, Why::Uses(n.to_string()));
                    }
                }
            }
        }
        for (p, t) in tests.iter().filter(|(p, _)| **p != c.path) {
            if imports(t, &c.path) {
                give(p, 3, Why::Imports(c.path.clone()));
            }
            if named_after(p, &c.path) {
                give(p, 4, Why::Named(c.path.clone()));
            }
        }
    }
    let mut all: Vec<(&str, (u8, usize, Why))> = found.into_iter().collect();
    all.sort_by(|a, b| a.1.0.cmp(&b.1.0).then(b.1.1.cmp(&a.1.1)).then(a.0.cmp(b.0)));
    let more = all.len().saturating_sub(MOST);
    Affected { tests: all.into_iter().take(MOST).map(|(p, (_, _, w))| (p.to_string(), w)).collect(), more }
}

/// What to run for a change: the few tests it reaches, then all of them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checks {
    /// Nothing changed, so that there is nothing to say of it.
    pub unchanged: bool,
    pub affected: Affected,
    /// The narrow command, where the runner takes one and it is not the whole one.
    pub first: Option<String>,
    /// The command for everything: `verify.command` when it is set, else that of each project changed.
    pub then: Option<String>,
}

/// What checks `changed`, as run from the folder `from` (named from the root). `own`: `verify.command`.
pub fn checks(root: &Path, from: &str, files: &Files, changed: &[Changed], own: Option<&str>) -> Checks {
    let affected = affected(files, changed);
    let mut projects: Vec<(Project, Vec<String>)> = Vec::new();
    let mut add = |file: &str, test: bool| {
        let Some(p) = project::nearest(root, file) else { return };
        let same =
            |q: &Project| q.dir == p.dir && q.runner == p.runner && (q.own == p.own || p.runner != Runner::Cargo);
        match projects.iter_mut().find(|(q, _)| same(q)) {
            Some((_, t)) if test => t.push(file.to_string()),
            Some(_) => {}
            None => projects.push((p, if test { vec![file.to_string()] } else { vec![] })),
        }
    };
    for c in changed {
        add(&c.path, false);
    }
    for (t, _) in &affected.tests {
        add(t, true);
    }
    let first: Vec<String> = projects
        .iter()
        .filter_map(|(p, tests)| Some(project::in_folder(&p.dir, from, &p.narrow(root, tests)?)))
        .take(MOST_PROJECTS)
        .collect();
    let then = own.map(str::to_string).or_else(|| {
        let mut whole: Vec<String> = Vec::new();
        for (p, _) in &projects {
            let c = project::in_folder(&p.dir, from, &p.whole);
            if !whole.contains(&c) {
                whole.push(c);
            }
        }
        whole.truncate(MOST_PROJECTS);
        (!whole.is_empty()).then(|| chained(&whole))
    });
    let first = (!first.is_empty()).then(|| chained(&first)).filter(|f| Some(f) != then.as_ref());
    Checks { unchanged: changed.is_empty(), affected, first, then }
}

/// Commands run one after another; each that goes to its own folder does so apart from the next.
fn chained(all: &[String]) -> String {
    if all.len() == 1 {
        return all[0].clone();
    }
    all.iter().map(|c| if c.starts_with("cd ") { format!("({c})") } else { c.clone() }).collect::<Vec<_>>().join(" && ")
}

impl Checks {
    /// In one line: "Run `X` first, then `Y`"; none when there is nothing to run.
    pub fn line(&self) -> Option<String> {
        match (&self.first, &self.then) {
            (Some(x), Some(y)) => Some(format!("Run `{x}` first, then `{y}`")),
            (Some(x), None) | (None, Some(x)) => Some(format!("Run `{x}`")),
            (None, None) => None,
        }
    }

    /// For a person: the tests with why each is there, then what to run.
    pub fn text(&self) -> String {
        let mut out = String::new();
        if self.unchanged {
            out.push_str("Nothing changed.");
            if let Some(l) = self.line() {
                out.push_str(&format!(" {l}."));
            }
            return out;
        }
        if self.affected.tests.is_empty() {
            out.push_str("No test was found that uses what changed.\n");
        } else {
            out.push_str("Tests the change reaches:\n");
            for (t, why) in &self.affected.tests {
                out.push_str(&format!("  {t}  ({})\n", why.words()));
            }
            if self.affected.more > 0 {
                out.push_str(&format!("  … and {} more\n", self.affected.more));
            }
        }
        match self.line() {
            Some(l) => out.push_str(&format!("{l}.\n")),
            None => out.push_str("Nothing here says how this project is tested: set verify.command.\n"),
        }
        out.push_str(BY_NAME);
        out
    }

    pub fn json(&self) -> Value {
        json!({
            "tests": self.affected.tests.iter()
                .map(|(t, w)| json!({"file": t, "why": w.words()}))
                .collect::<Vec<_>>(),
            "more": self.affected.more,
            "first": self.first,
            "then": self.then,
        })
    }
}

/// A test, as the index and its file's text give it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestCase {
    /// Its file from the root, `::`, and its name: what `code-arena tests --run` takes.
    pub id: String,
    pub file: String,
    pub line: usize,
    pub name: String,
}

/// Every test in the index's test files, read from their text; nothing is run.
pub fn list(root: &Path, files: &Files) -> Vec<TestCase> {
    let mut paths: Vec<(&String, &Entry)> = files
        .iter()
        .filter(|(p, e)| !e.secret && !e.unread && (is_test(p) || tests_inside(p, e)))
        .map(|(p, e)| (p, e.as_ref()))
        .collect();
    paths.sort_by(|a, b| a.0.cmp(b.0));
    let mut out = Vec::new();
    for (p, e) in paths {
        let Ok(text) = std::fs::read_to_string(root.join(p)) else { continue };
        let mut seen = HashSet::new();
        for (line, name) in cases(p, e, &text) {
            if seen.insert(name.clone()) {
                out.push(TestCase { id: format!("{p}::{name}"), file: p.clone(), line, name });
            }
        }
    }
    out
}

/// Whether a Python class of the file is one of unittest's by what it is made from, whatever its own name: a
/// `TestCase` of any kind, or a class of this file that is.
fn is_case(lines: &[&str], class: &str) -> bool {
    let name = class.rsplit('.').next().unwrap_or(class);
    let mut at = name.to_string();
    // A few steps up, so that a class that says it is made from itself ends too.
    for _ in 0..8 {
        let head = |l: &&&str| {
            let rest = l.trim_start().strip_prefix("class ").and_then(|l| l.trim_start().strip_prefix(at.as_str()));
            rest.is_some_and(|r| r.trim_start().starts_with('('))
        };
        let Some(i) = lines.iter().position(|l| head(&l)) else { return false };
        // The bases may stand on lines of their own.
        let text = lines[i..].iter().take(12).copied().collect::<Vec<_>>().join(" ");
        let Some(bases) = text.split_once('(').and_then(|(_, r)| r.split_once(')')).map(|(b, _)| b) else {
            return false;
        };
        let bases: Vec<&str> = bases.split(',').map(|b| b.trim().rsplit('.').next().unwrap_or("")).collect();
        if bases.iter().any(|b| b.ends_with("TestCase")) {
            return true;
        }
        let here = |b: &&&str| !b.is_empty() && lines.iter().any(|l| l.trim_start().starts_with(&format!("class {b}")));
        match bases.iter().find(here) {
            Some(b) => at = b.to_string(),
            None => return false,
        }
    }
    false
}

/// The tests of one file: where each is, and its name (`::` between a class or a module and what is in it).
fn cases(path: &str, e: &Entry, text: &str) -> Vec<(usize, String)> {
    let ext = path.rsplit('.').next().unwrap_or("");
    let lines: Vec<&str> = text.lines().collect();
    if matches!(ext, "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts") {
        return js_cases(&lines);
    }
    if matches!(ext, "java" | "kt" | "scala") {
        return junit_cases(e, &lines);
    }
    // A mark on one of the lines right above it: `#[test]`, `[Fact]`, `@Test`.
    let marked = |line: usize, is: &dyn Fn(&str) -> bool| {
        (0..line.saturating_sub(1))
            .rev()
            .take(12)
            .map(|i| lines[i].trim())
            .take_while(|l| l.starts_with(['#', '[', '@', '/']) || l.ends_with(")]") || l.is_empty())
            .any(is)
    };
    e.symbols
        .iter()
        .filter(|s| matches!(s.kind, "function" | "method"))
        .filter(|s| match ext {
            "rs" => marked(s.line, &|l| {
                l.starts_with("#[") && {
                    let name = l[2..].split(['(', ']', ' ']).next().unwrap_or("");
                    name == "test"
                        || name.ends_with("::test")
                        || matches!(name, "rstest" | "test_case" | "wasm_bindgen_test")
                }
            }),
            "py" => {
                s.name.starts_with("test")
                    && (s.container.is_empty() || s.container.contains("Test") || is_case(&lines, &s.container))
            }
            "go" => {
                s.name.starts_with("Test")
                    && s.name != "TestMain"
                    && !s.name[4..].starts_with(|c: char| c.is_lowercase())
            }
            "cs" => marked(s.line, &|l| {
                ["[Fact", "[Theory", "[Test", "[TestMethod", "[TestCase"].iter().any(|m| l.starts_with(m))
            }),
            _ => false,
        })
        .map(|s| (s.line, s.qualified.replace('.', "::")))
        .collect()
}

/// The methods under `@Test`. They are read from the text: one with no word before its type (`void adds()`), as most
/// are, is no declaration to the index. The class it is in is the index's.
fn junit_cases(e: &Entry, lines: &[&str]) -> Vec<(usize, String)> {
    static METHOD: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"^\s*(?:[\w<>\[\],.?]+\s+)+(\w+)\s*\(").expect("regex"));
    let mark = |l: &str| ["@Test", "@ParameterizedTest", "@RepeatedTest"].iter().any(|m| l.trim().starts_with(m));
    let mut out: Vec<(usize, String)> = Vec::new();
    for i in (0..lines.len()).filter(|i| mark(lines[*i])) {
        let mut below = lines.iter().enumerate().skip(i).take(12);
        let Some((at, name)) = below.find_map(|(n, l)| {
            // `@Test void adds()` on one line.
            let l = l.trim_start().strip_prefix("@Test ").unwrap_or(l);
            METHOD.captures(l).filter(|_| !l.trim_start().starts_with('@')).map(|c| (n + 1, c[1].to_string()))
        }) else {
            continue;
        };
        let inside = |s: &&crate::code_index::Sym| s.kind == "class" && s.line <= at && at <= s.end;
        let class = e.symbols.iter().filter(inside).max_by_key(|s| s.line);
        let name = class.map_or(name.clone(), |c| format!("{}::{name}", c.qualified.replace('.', "::")));
        if out.last().is_none_or(|(l, _)| *l != at) {
            out.push((at, name));
        }
    }
    out
}

/// `test("…")` and `it("…")`, by their own words.
fn js_cases(lines: &[&str]) -> Vec<(usize, String)> {
    static CASE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r#"^\s*(?:it|test)(?:\.(?:only|concurrent|skip))?\s*\(\s*(?:"((?:[^"\\]|\\.)+)"|'((?:[^'\\]|\\.)+)'|`([^`$]+)`)"#,
        )
        .expect("regex")
    });
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if let Some(c) = CASE.captures(l)
            && let Some(name) = c.get(1).or(c.get(2)).or(c.get(3))
        {
            out.push((i + 1, name.as_str().replace("\\'", "'").replace("\\\"", "\"")));
        }
    }
    out
}

/// The test an id (or a bare name) means: the file and the name. A name alone is looked for in the index's tests.
pub fn find(root: &Path, files: &Files, id: &str) -> Result<(String, String), String> {
    let id = id.trim().replace('\\', "/");
    if let Some((f, n)) = id.split_once("::")
        && files.contains_key(f)
        && !n.is_empty()
    {
        return Ok((f.to_string(), n.to_string()));
    }
    let ends = format!("::{id}");
    let mut hits: Vec<TestCase> =
        list(root, files).into_iter().filter(|t| t.name == id || t.name.ends_with(&ends)).collect();
    match hits.len() {
        0 => Err(format!("No test {id:?} is in the code index: name it as FILE::NAME (`code-arena tests --list`).")),
        1 => Ok(hits.pop().map(|t| (t.file, t.name)).unwrap_or_default()),
        n => {
            let some: Vec<String> = hits.into_iter().take(5).map(|t| t.id).collect();
            Err(format!("{n} tests are named {id:?}: say which, as {}.", some.join(", ")))
        }
    }
}

/// The names of a file's tests.
pub fn tests_of(root: &Path, files: &Files, file: &str) -> Vec<String> {
    let Some(e) = files.get(file) else { return vec![] };
    let text = std::fs::read_to_string(root.join(file)).unwrap_or_default();
    cases(file, e, &text).into_iter().map(|(_, name)| name).collect()
}

/// The command that runs one test, from the folder `from`; none where the project's runner takes no single test.
pub fn command_of(root: &Path, from: &str, file: &str, name: &str) -> Option<String> {
    let p = project::nearest(root, file)?;
    Some(project::in_folder(&p.dir, from, &p.one(root, file, name)?))
}

/// The command that runs a whole test file, from the folder `from`.
pub fn file_command_of(root: &Path, from: &str, file: &str) -> Option<String> {
    let p = project::nearest(root, file)?;
    Some(project::in_folder(&p.dir, from, &p.narrow(root, &[file.to_string()])?))
}

/// A path from the root for one printed by a tool that ran in `dir`: joined to it, unless it is one already.
pub fn from_root(files: &Files, dir: &str, path: &str) -> String {
    let path = path.trim_start_matches("./").replace('\\', "/");
    let there = join(dir, below(dir, &path));
    if files.contains_key(&there) || !files.contains_key(&path) { there } else { path }
}

#[cfg(test)]
#[path = "affected_tests.rs"]
mod tests;
