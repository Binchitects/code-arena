//! Docs that name what a change took away: the declarations, command flags and settings keys that were there before a
//! change and are not after it (or are called or declared otherwise), and the lines of Markdown and doc comments
//! that still name them.
//!
//! What is found is a mention, never a fault: a page may speak of what is gone on purpose. Changelogs do, so they
//! are not read. A name that is an ordinary word counts only where it is written as code.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;
use serde::Serialize;

use crate::code_index::parse::{self, Lang, Sym, declarations, is_test, lang_of};

/// How many mentions are listed; the rest are counted.
pub const LISTED: usize = 10;
/// A longer file is not read.
const LARGEST: u64 = 1 << 20;
/// Mentions kept at most: past it the count says "at least".
const MOST: usize = 2000;
/// The names looked for at most: a change that takes away more is a rewrite, whose first names say enough.
const MOST_NAMES: usize = 500;
/// The most lines a declaration is read over to its closing parenthesis.
const SIGNATURE_LINES: usize = 40;

/// A line that stands for lines left out of a file's text, where only parts of it are known: no declaration goes on
/// past it.
pub const LEFT_OUT: &str = "\u{1e}";

/// One file of a change: what it held and what it holds (`None`: it was not there, or is not now).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileChange {
    /// From the project's root, with `/`.
    pub path: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// What became of a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    Removed,
    Renamed(String),
    /// Its declaration, before and after.
    Signature(String, String),
    /// A command's flag that went away.
    Flag,
    /// A settings key that went away.
    Setting,
}

impl What {
    /// As it is said after the name: `removed`, `renamed to x`.
    pub fn words(&self) -> String {
        match self {
            What::Removed => "removed".into(),
            What::Renamed(to) => format!("renamed to {to}"),
            What::Signature(..) => "its signature changed".into(),
            What::Flag => "a flag that went away".into(),
            What::Setting => "a settings key that went away".into(),
        }
    }
}

/// A name a change took away, renamed or gave another signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub name: String,
    /// With the declarations it is inside: `Runner.run`.
    pub qualified: String,
    pub what: What,
    /// The file it was declared in.
    pub file: String,
    /// Other files may use it, as far as its declaration says.
    pub public: bool,
}

/// A line that names something changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Mention {
    /// From the project's root, with `/`.
    pub file: String,
    pub line: usize,
    pub name: String,
    /// What became of the name.
    pub what: String,
    /// The line, trimmed and cut.
    pub text: String,
}

/// The names that a change took away, renamed or gave another signature, in the files' order. Tests' own names are
/// left out, and so is one that another changed file declares now (it was moved).
pub fn changes(files: &[FileChange]) -> Vec<Change> {
    let code = |p: &str| lang_of(Path::new(p)).is_some_and(|l| l != Lang::Markdown) && !is_test(p);
    let syms = |path: &str, text: &Option<String>| -> Vec<(Sym, String)> {
        let text = text.as_deref().unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        let tests = tests_from(path, &lines);
        declarations(path, text)
            .into_iter()
            .filter(|s| s.kind != "heading" && s.line < tests)
            .map(|s| {
                let whole = signature(&lines, &s);
                (s, whole)
            })
            .collect()
    };
    let mut now: HashSet<(String, &'static str)> = HashSet::new();
    let mut sides = Vec::new();
    for f in files.iter().filter(|f| code(&f.path)) {
        let (before, after) = (syms(&f.path, &f.before), syms(&f.path, &f.after));
        now.extend(after.iter().map(|(s, _)| (s.name.clone(), s.kind)));
        sides.push((f, before, after));
    }
    let mut out: Vec<Change> = Vec::new();
    for (f, before, after) in &sides {
        let had: BTreeSet<&str> = before.iter().map(|(s, _)| s.qualified.as_str()).collect();
        let has: BTreeSet<&str> = after.iter().map(|(s, _)| s.qualified.as_str()).collect();
        // Those new in the file: what one that went may be called now.
        let mut fresh: Vec<&(Sym, String)> =
            after.iter().filter(|(s, _)| !had.contains(s.qualified.as_str())).collect();
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for (s, sig) in before {
            if !seen.insert(&s.qualified) {
                continue;
            }
            let what = if has.contains(s.qualified.as_str()) {
                if !matches!(s.kind, "function" | "method") {
                    continue;
                }
                // Several of one name (overloads, two impls): all of their declarations against all.
                let all = |side: &[(Sym, String)]| -> Vec<String> {
                    let mut v: Vec<String> =
                        side.iter().filter(|(o, _)| o.qualified == s.qualified).map(|(_, sig)| bare(sig)).collect();
                    v.sort();
                    v
                };
                let (was, is) = (all(before), all(after));
                if was == is {
                    continue;
                }
                let gone = was.iter().find(|w| !is.contains(w)).or(was.first()).cloned().unwrap_or_default();
                let new = is.iter().find(|w| !was.contains(w)).or(is.first()).cloned().unwrap_or_default();
                What::Signature(gone, new)
            } else {
                let same = |(o, other): &&(Sym, String)| {
                    o.kind == s.kind && o.container == s.container && other.replacen(&o.name, &s.name, 1) == *sig
                };
                match fresh.iter().position(same) {
                    Some(at) => What::Renamed(fresh.remove(at).0.name.clone()),
                    None if now.contains(&(s.name.clone(), s.kind)) => continue,
                    None => What::Removed,
                }
            };
            out.push(Change {
                name: s.name.clone(),
                qualified: s.qualified.clone(),
                what,
                file: f.path.clone(),
                public: public(&f.path, s, sig),
            });
        }
    }
    let gone = |of: fn(&str) -> BTreeSet<String>, what: What, out: &mut Vec<Change>| {
        let still: BTreeSet<String> = sides.iter().flat_map(|(f, ..)| of(text_of(&f.after))).collect();
        let mut said = BTreeSet::new();
        for (f, ..) in &sides {
            for name in of(text_of(&f.before)) {
                if !still.contains(&name) && said.insert(name.clone()) {
                    out.push(Change {
                        qualified: name.clone(),
                        name,
                        what: what.clone(),
                        file: f.path.clone(),
                        public: true,
                    });
                }
            }
        }
    };
    gone(flags, What::Flag, &mut out);
    gone(settings, What::Setting, &mut out);
    out
}

fn text_of(t: &Option<String>) -> &str {
    t.as_deref().unwrap_or_default()
}

/// The line a Rust file's own tests start at (past its end when it has none): their names are nobody's to document.
fn tests_from(path: &str, lines: &[&str]) -> usize {
    if !path.ends_with(".rs") {
        return usize::MAX;
    }
    let at = lines.windows(2).position(|w| w[0].trim() == "#[cfg(test)]" && w[1].trim_start().starts_with("mod "));
    at.map_or(usize::MAX, |n| n + 1)
}

/// A declaration whole: its lines to the parenthesis that closes its first one, its spaces made one.
fn signature(lines: &[&str], s: &Sym) -> String {
    if !matches!(s.kind, "function" | "method") {
        return s.signature.clone();
    }
    let (mut depth, mut opened) = (0i32, false);
    let mut out = String::new();
    for line in lines.iter().skip(s.line - 1).take(SIGNATURE_LINES).take_while(|l| **l != LEFT_OUT) {
        for c in line.trim().chars() {
            match c {
                '(' => {
                    depth += 1;
                    opened = true;
                }
                ')' => depth -= 1,
                _ => {}
            }
            if depth <= 0 && matches!(c, '{' | ';') {
                return tidy(&out);
            }
            out.push(c);
        }
        if depth <= 0 && (opened || line.trim_end().ends_with(':')) {
            return tidy(&out);
        }
        out.push(' ');
    }
    tidy(&out)
}

/// One space between words, none inside parentheses' ends nor a comma before one: how a formatter breaks a
/// declaration over lines is no change of it.
fn tidy(s: &str) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s.replace("( ", "(").replace(", )", ")").replace(",)", ")").replace(" )", ")");
    s.trim_end_matches([':', ' ']).trim_end_matches("=>").trim_end().to_string()
}

/// A declaration without who may see it.
fn bare(sig: &str) -> String {
    static VIS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:pub(?:\([^)]*\))?|export(?:\s+default)?|public|private|protected|internal)\s+")
            .expect("a pattern")
    });
    VIS.replace(sig, "").into_owned()
}

fn public(path: &str, s: &Sym, sig: &str) -> bool {
    match lang_of(Path::new(path)) {
        Some(Lang::Rust) => sig.starts_with("pub ") || s.signature.starts_with("macro_rules"),
        Some(Lang::Script) => sig.starts_with("export") || (s.kind == "method" && !s.name.starts_with(['_', '#'])),
        Some(Lang::CSharp) => {
            !sig.split_whitespace().take(4).any(|w| matches!(w, "private" | "internal" | "protected" | "fileprivate"))
        }
        Some(Lang::Python) => !s.name.starts_with('_'),
        Some(Lang::Go) => s.name.starts_with(char::is_uppercase),
        _ => true,
    }
}

/// The long flags a program's text declares: `"--name"` in quotes, and those a derived command line makes of its
/// fields (`#[arg(long)] base: …`, `#[arg(long = "base")]`).
fn flags(text: &str) -> BTreeSet<String> {
    static QUOTED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"["'`](?:-\w,? ?)?(--[a-z][a-z0-9]*(?:-[a-z0-9]+)*)\b"#).expect("a pattern"));
    static DERIVED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?s)#\[(?:arg|clap)\(([^\]]*?)\)\]\s*(?:(?:///[^\n]*|#\[[^\]]*\])\s*)*(?:pub(?:\([^)]*\))?\s+)?([a-z_][a-z0-9_]*)\s*:"#,
        )
        .expect("a pattern")
    });
    static LONG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\blong\b(?:\s*=\s*"([^"]+)")?"#).expect("a pattern"));
    let mut out: BTreeSet<String> = QUOTED.captures_iter(text).map(|c| c[1].to_string()).collect();
    if text.contains("#[arg(") || text.contains("#[clap(") {
        for c in DERIVED.captures_iter(text) {
            if let Some(long) = LONG.captures(&c[1]) {
                let name = long.get(1).map_or_else(|| c[2].replace('_', "-"), |m| m.as_str().to_string());
                out.insert(format!("--{name}"));
            }
        }
    }
    out
}

/// The dotted keys a program's text holds in quotes: `"tools.webFetch"`. A file's or a site's name is none.
fn settings(text: &str) -> BTreeSet<String> {
    static KEY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"["'`]([a-z][A-Za-z0-9]*(?:\.[A-Za-z][A-Za-z0-9_]*)+)["'`]"#).expect("a pattern")
    });
    const ENDINGS: &[&str] = &[
        "com", "org", "net", "dev", "io", "json", "jsonl", "toml", "yaml", "yml", "txt", "html", "css", "scss", "svg",
        "png", "jpg", "gif", "ico", "xml", "lock", "log", "exe", "dll", "zip", "gz", "tar", "bin", "pem", "key", "db",
        "ini", "cfg", "conf", "csv", "pdf", "tmp", "bak", "wasm", "local", "test", "example", "invalid", "git",
    ];
    KEY.captures_iter(text)
        .map(|c| c[1].to_string())
        .filter(|k| {
            let last = k.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
            !ENDINGS.contains(&last.as_str()) && lang_of(Path::new(k)).is_none()
        })
        .collect()
}

/// Names of so many things that a mention of one says nothing.
const COMMON: &[&str] = &[
    "args", "build", "call", "check", "clear", "client", "clone", "close", "config", "context", "copy", "count",
    "data", "default", "delete", "error", "event", "file", "find", "first", "format", "from", "handle", "index",
    "init", "input", "insert", "into", "item", "items", "iter", "kind", "last", "length", "line", "lines", "list",
    "load", "main", "message", "name", "names", "next", "node", "open", "options", "output", "parse", "path", "point",
    "print", "push", "read", "remove", "render", "request", "reset", "response", "result", "root", "save", "send",
    "server", "setup", "size", "sort", "split", "start", "state", "status", "stop", "test", "tests", "text", "title",
    "token", "tostring", "type", "update", "user", "value", "values", "view", "words", "write",
];

/// Whether a name can be told in a text at all: not a short one or one of the common ones.
fn telling(c: &Change) -> bool {
    matches!(c.what, What::Flag | What::Setting)
        || (c.name.chars().count() >= 4 && !COMMON.contains(&c.name.to_ascii_lowercase().as_str()))
}

/// Whether a name is written like a plain word (`total`, `Car`): it counts only as code.
fn plain(name: &str) -> bool {
    name.chars().all(char::is_alphabetic) && !name.chars().skip(1).any(char::is_uppercase)
}

fn part(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether a line names it, as a whole word: a flag or a key to its own end, a plain word only as code (in
/// backticks, called, or after a dot or `::`; one whose signature alone changed not by backticks).
fn names(line: &str, c: &Change) -> bool {
    let name = c.name.as_str();
    let joined = matches!(c.what, What::Flag | What::Setting);
    line.match_indices(name).any(|(at, _)| {
        let (before, after) = (&line[..at], &line[at + name.len()..]);
        let (prev, next) = (before.chars().next_back(), after.chars().next());
        if prev.is_some_and(part) || next.is_some_and(part) {
            return false;
        }
        if joined {
            // `--base` is not in `--base-url`, nor `tools.web` in `tools.web.key`.
            let more = |c: char| after.starts_with(c) && after[1..].starts_with(part);
            return !(more('-') || more('.') || prev == Some('-') || prev == Some('.'));
        }
        if !plain(name) {
            return true;
        }
        // A word in backticks is as often a setting's or a field's: where the function is still there and only its
        // signature is another, that says too little.
        let ticks =
            !matches!(c.what, What::Signature(..)) && before.matches('`').count() % 2 == 1 && after.contains('`');
        // After something's dot, which a file's own (`~/.total`) is not; and not a module (`total::x`).
        let dotted = before.strip_suffix('.').is_some_and(|b| b.ends_with(|c| part(c) || c == ')'));
        ticks || after.starts_with('(') || ((dotted || before.ends_with("::")) && !after.starts_with("::"))
    })
}

/// A changelog, by its name or its folder's: it speaks of what is gone on purpose.
pub fn is_changelog(path: &str) -> bool {
    let lower = path.to_lowercase();
    let mut parts = lower.rsplit('/');
    let file = parts.next().unwrap_or_default();
    let stem = file.split('.').next().unwrap_or(file);
    let named = |s: &str| {
        matches!(
            s,
            "changelog"
                | "changelogs"
                | "changes"
                | "history"
                | "news"
                | "releases"
                | "release-notes"
                | "release_notes"
        )
    };
    named(stem) || stem.starts_with("changelog") || parts.any(named)
}

/// The lines of a file that are documentation, with their numbers: a Markdown page whole, and of a program its doc
/// comments.
fn doc_lines(path: &str, text: &str) -> Vec<(usize, String)> {
    let Some(lang) = lang_of(Path::new(path)) else { return vec![] };
    let mut out = Vec::new();
    let mut inside: Option<&str> = None;
    for (n, line) in text.lines().enumerate() {
        let t = line.trim_start();
        let doc = match lang {
            Lang::Markdown => true,
            Lang::Rust => t.starts_with("///") || t.starts_with("//!"),
            Lang::Go => t.starts_with("//"),
            Lang::Ruby => t.starts_with('#') || starts_block(t, &mut inside, "/**", "*/"),
            Lang::Python => {
                let mut held = inside.is_some();
                for q in ["\"\"\"", "'''"] {
                    let marks = t.matches(q).count();
                    if marks == 0 || inside.is_some_and(|i| i != q) {
                        continue;
                    }
                    held = held || t.trim_start_matches(['r', 'u', 'b', 'R']).starts_with(q);
                    if marks % 2 == 1 {
                        inside = if inside.is_some() { None } else { Some(q) };
                    }
                }
                held
            }
            Lang::CSharp | Lang::Script | Lang::C => t.starts_with("///") || starts_block(t, &mut inside, "/**", "*/"),
        };
        if doc {
            out.push((n + 1, line.to_string()));
        }
    }
    out
}

/// Whether a line is in a block comment that `open` starts, which is followed over the lines.
fn starts_block(line: &str, inside: &mut Option<&str>, open: &'static str, close: &'static str) -> bool {
    if inside.is_none() && !line.starts_with(open) {
        return false;
    }
    *inside = if line.contains(close) { None } else { Some(open) };
    true
}

fn shown(line: &str) -> String {
    let t = line.trim();
    match t.char_indices().nth(160) {
        Some((at, _)) => format!("{}…", &t[..at]),
        None => t.to_string(),
    }
}

/// The lines under `root` that name what changed: Markdown and doc comments, as git sees the folder, changelogs and
/// files that may hold secrets left out. By the file, then the line. A name some other file still declares is not
/// gone, so nothing is said of it.
pub fn mentions(root: &Path, changes: &[Change]) -> Vec<Mention> {
    mentions_within(root, changes, Duration::MAX)
}

/// [`mentions`], the files looked at for at most `time`: past it what was found so far is given.
pub fn mentions_within(root: &Path, changes: &[Change], time: Duration) -> Vec<Mention> {
    let began = Instant::now();
    let mut left: Vec<&Change> = Vec::new();
    for c in changes.iter().filter(|c| telling(c)) {
        if left.len() < MOST_NAMES && !left.iter().any(|o| o.name == c.name) {
            left.push(c);
        }
    }
    if left.is_empty() {
        return vec![];
    }
    let mut found: BTreeMap<(String, usize, usize), Mention> = BTreeMap::new();
    let mut still: HashSet<usize> = HashSet::new();
    for e in crate::code_index::walker(root).flatten() {
        if began.elapsed() > time {
            break;
        }
        let path = e.path();
        if !e.file_type().is_some_and(|t| t.is_file())
            || e.metadata().map_or(true, |m| m.len() > LARGEST)
            || lang_of(path).is_none()
        {
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else { continue };
        let rel = rel.to_string_lossy().replace('\\', "/");
        if is_changelog(&rel) || parse::secret_name(&rel) || crate::text::holds_secrets(&rel) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path) else { continue };
        let here: Vec<usize> = (0..left.len()).filter(|i| text.contains(left[*i].name.as_str())).collect();
        let program = lang_of(path) != Some(Lang::Markdown);
        if program && !is_test(&rel) {
            still_there(&rel, &text, &left, &mut still);
        }
        if here.is_empty() || found.len() >= MOST {
            continue;
        }
        for (n, line) in doc_lines(&rel, &text) {
            for &i in &here {
                let c = left[i];
                if names(&line, c) {
                    let m = Mention {
                        file: rel.clone(),
                        line: n,
                        name: c.name.clone(),
                        what: c.what.words(),
                        text: shown(&line),
                    };
                    found.insert((rel.clone(), n, i), m);
                }
            }
        }
    }
    found.into_iter().filter(|((_, _, i), _)| !still.contains(i)).map(|(_, m)| m).collect()
}

/// Marks what a program's file still declares of the names that went.
fn still_there(rel: &str, text: &str, left: &[&Change], still: &mut HashSet<usize>) {
    let of = |want: fn(&What) -> bool| -> Vec<usize> {
        (0..left.len()).filter(|i| want(&left[*i].what) && text.contains(left[*i].name.as_str())).collect()
    };
    let gone = of(|w| matches!(w, What::Removed | What::Renamed(_)));
    if !gone.is_empty() {
        let declared: HashSet<String> = declarations(rel, text).into_iter().map(|s| s.name).collect();
        still.extend(gone.into_iter().filter(|i| declared.contains(&left[*i].name)));
    }
    // A flag a derived command line makes is not in its text as it is typed.
    if left.iter().any(|c| c.what == What::Flag)
        && (text.contains("--") || text.contains("#[arg(") || text.contains("#[clap("))
    {
        let there = flags(text);
        still.extend((0..left.len()).filter(|i| left[*i].what == What::Flag && there.contains(&left[*i].name)));
    }
    let keys = of(|w| *w == What::Setting);
    if !keys.is_empty() {
        let there = settings(text);
        still.extend(keys.into_iter().filter(|i| there.contains(&left[*i].name)));
    }
}

/// What was found, in words: at most [`LISTED`] lines, with the total. Empty: nothing.
pub fn said(found: &[Mention]) -> String {
    if found.is_empty() {
        return String::new();
    }
    // One line may name two things.
    let lines = found.iter().map(|m| (&m.file, m.line)).collect::<HashSet<_>>().len();
    let count = match lines {
        1 => "1 line of the docs mentions".to_string(),
        n if found.len() >= MOST => format!("At least {n} lines of the docs mention"),
        n => format!("{n} lines of the docs mention"),
    };
    let mut out = format!("{count} something this change removed, renamed or changed:");
    for m in found.iter().take(LISTED) {
        out.push_str(&format!("\n  {}:{} mentions {} ({}): {}", m.file, m.line, m.name, m.what, m.text));
    }
    if found.len() > LISTED {
        out.push_str(&format!("\n  … and {} more.", found.len() - LISTED));
    }
    out
}

/// The files changed since `base` in the repository at `top` (a commit, a branch or a tag; `HEAD` for what is not
/// committed), those new to git among them, only those with declarations to compare.
pub async fn since(top: &Path, base: &str) -> Result<Vec<FileChange>, String> {
    use crate::commits::git;
    if base.starts_with('-') {
        return Err(format!("{base} is not the name of a commit"));
    }
    // From where the two parted: what the base gained since is not this change's doing.
    let from = match git(top, &["merge-base", base, "HEAD"], None).await {
        Ok(c) => c.trim().to_string(),
        Err(_) => git(top, &["rev-parse", "--verify", "-q", &format!("{base}^{{commit}}")], None)
            .await
            .map_err(|_| format!("git knows no commit called {base}"))?
            .trim()
            .to_string(),
    };
    let list = git(top, &["diff", "--name-only", "--no-renames", "-z", &from, "--"], None).await?;
    let new = git(top, &["ls-files", "--others", "--exclude-standard", "-z"], None).await?;
    let mut out = Vec::new();
    for path in list.split('\0').chain(new.split('\0')).filter(|p| !p.is_empty()) {
        let program = lang_of(Path::new(path)).is_some_and(|l| l != Lang::Markdown);
        if !program || is_test(path) || parse::secret_name(path) {
            continue;
        }
        let before = git(top, &["show", "--no-textconv", &format!("{from}:{path}")], None).await.ok();
        out.push(FileChange { path: path.to_string(), before, after: read(&top.join(path)) });
    }
    Ok(out)
}

/// The files as copies kept from before tell them, against what they hold now: what a session's writes changed.
pub fn from_copies(root: &Path, copies: Vec<(PathBuf, Option<Vec<u8>>)>) -> Vec<FileChange> {
    copies
        .into_iter()
        .filter_map(|(file, was)| {
            let path = ca_workspace::name_below(root, &file)?;
            let before = was.map(|b| String::from_utf8_lossy(&b).into_owned());
            Some(FileChange { path, before, after: read(&file) })
        })
        .collect()
}

fn read(file: &Path) -> Option<String> {
    let meta = std::fs::metadata(file).ok()?;
    if !meta.is_file() || meta.len() > LARGEST {
        return None;
    }
    std::fs::read(file).ok().map(|b| String::from_utf8_lossy(&b).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changed(path: &str, before: &str, after: &str) -> FileChange {
        FileChange { path: path.into(), before: Some(before.into()), after: Some(after.into()) }
    }

    fn put(root: &Path, path: &str, text: &str) {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    }

    fn whats(c: &[Change]) -> Vec<(String, String)> {
        c.iter().map(|c| (c.name.clone(), c.what.words())).collect()
    }

    #[test]
    fn a_name_removed_renamed_or_given_another_signature_is_told_and_one_moved_is_not() {
        let before = "pub fn load_pages(a: u32) -> u32 {\n    1\n}\npub fn draw_page(x: u8) {}\npub fn old_way() {}\npub fn moved_fn() {}\nfn same_one() {}\n";
        let after = "pub fn load_pages(\n    a: u32,\n    b: u32,\n) -> u32 {\n    1\n}\npub fn paint_page(x: u8) {}\nfn same_one() {}\n";
        let c = changes(&[
            changed("src/a.rs", before, after),
            FileChange { path: "src/b.rs".into(), before: None, after: Some("pub fn moved_fn() { 3; }\n".into()) },
        ]);
        assert_eq!(
            whats(&c),
            [
                ("load_pages".to_string(), "its signature changed".to_string()),
                ("draw_page".into(), "renamed to paint_page".into()),
                ("old_way".into(), "removed".into()),
            ]
        );
        assert_eq!(
            c[0].what,
            What::Signature("fn load_pages(a: u32) -> u32".into(), "fn load_pages(a: u32, b: u32) -> u32".into())
        );
        assert!(c.iter().all(|c| c.public));
    }

    #[test]
    fn a_declaration_broken_over_lines_and_a_test_that_went_are_no_change() {
        let one = "pub fn long_one(a: u32, b: u32) -> u32 {\n}\n#[cfg(test)]\nmod tests {\n    fn it_works() {}\n}\n";
        let two = "pub(crate) fn long_one(\n    a: u32,\n    b: u32,\n) -> u32 {\n}\n";
        assert_eq!(changes(&[changed("src/a.rs", one, two)]), []);
        assert_eq!(changes(&[changed("tests/a.rs", "fn it_does_x() {}\n", "")]), []);
    }

    #[test]
    fn other_languages_names_are_told_too() {
        let c = changes(&[
            changed("a.py", "def load_all(x):\n    pass\n", "def load_all(x, y):\n    pass\n"),
            changed("b.ts", "export function drawAll(a: string) {\n}\n", "export function paintAll(a: string) {\n}\n"),
            changed("c.go", "func LoadAll(x int) error {\n}\n", ""),
        ]);
        assert_eq!(
            whats(&c),
            [
                ("load_all".to_string(), "its signature changed".to_string()),
                ("drawAll".into(), "renamed to paintAll".into()),
                ("LoadAll".into(), "removed".into())
            ]
        );
    }

    #[test]
    fn a_flag_and_a_settings_key_that_went_are_told() {
        let before = "struct Cli {\n    #[arg(long)]\n    dry_run: bool,\n    #[arg(long = \"to\", value_name = \"X\")]\n    /// Where.\n    target: String,\n}\nconst A: &str = \"--old-flag\";\nlet k = get(\"tools.oldKey\");\nlet f = \"main.rs\";\n";
        let after = "struct Cli {\n    #[arg(long = \"to\")]\n    target: String,\n}\n";
        let c = changes(&[changed("src/cli.rs", before, after)]);
        let flags: Vec<&str> = c.iter().filter(|c| c.what == What::Flag).map(|c| c.name.as_str()).collect();
        assert_eq!(flags, ["--dry-run", "--old-flag"]);
        let keys: Vec<&str> = c.iter().filter(|c| c.what == What::Setting).map(|c| c.name.as_str()).collect();
        assert_eq!(keys, ["tools.oldKey"]);
    }

    #[test]
    fn mentions_are_in_pages_and_doc_comments_and_never_in_a_changelog_or_code() {
        let d = tempfile::tempdir().expect("temp");
        let r = d.path();
        put(r, "docs/use.md", "# Use\n\nCall `draw_page` first.\nPass --dry-run to look.\nPass --dry-run-all.\n");
        put(r, "CHANGELOG.md", "- draw_page is new\n");
        put(r, "changelog/v1.md", "- draw_page is new\n");
        put(
            r,
            "src/b.rs",
            "/// As draw_page does.\nfn other() {\n    // draw_page in a plain comment\n    draw_page();\n}\n",
        );
        put(r, "src/c.py", "def go():\n    \"\"\"Starts.\n\n    See draw_page.\n    \"\"\"\n    draw_page()\n");
        put(r, ".gitignore", "out/\n");
        put(r, "out/x.md", "draw_page\n");
        let c = [
            Change {
                name: "draw_page".into(),
                qualified: "draw_page".into(),
                what: What::Renamed("paint_page".into()),
                file: "src/a.rs".into(),
                public: true,
            },
            Change {
                name: "--dry-run".into(),
                qualified: "--dry-run".into(),
                what: What::Flag,
                file: "src/a.rs".into(),
                public: true,
            },
        ];
        let m = mentions(r, &c);
        let at: Vec<(String, usize)> = m.iter().map(|m| (m.file.clone(), m.line)).collect();
        assert_eq!(
            at,
            [("docs/use.md".to_string(), 3), ("docs/use.md".into(), 4), ("src/b.rs".into(), 1), ("src/c.py".into(), 4)]
        );
        let s = said(&m);
        assert!(s.starts_with("4 lines of the docs mention something this change removed"), "{s}");
        assert!(s.contains("docs/use.md:3 mentions draw_page (renamed to paint_page): Call `draw_page` first."), "{s}");
        assert!(!s.contains("wrong"), "{s}");
        assert_eq!(said(&[]), "");
    }

    #[test]
    fn a_common_or_short_name_is_not_looked_for_and_a_plain_word_only_as_code() {
        let d = tempfile::tempdir().expect("temp");
        put(
            d.path(),
            "a.md",
            "The total is shown.\nCall `total`.\nUse total() too.\nopen the run\n`open` `run`\nIn ~/.total.json or x::total::y.\nAs page.total does.\n",
        );
        let c = |name: &str| Change {
            name: name.into(),
            qualified: name.into(),
            what: What::Removed,
            file: "a.rs".into(),
            public: true,
        };
        let m = mentions(d.path(), &[c("total"), c("open"), c("run")]);
        assert_eq!(m.iter().map(|m| m.line).collect::<Vec<_>>(), [2, 3, 7]);
        let what = What::Signature("fn total()".into(), "fn total(a: u8)".into());
        let m = mentions(d.path(), &[Change { what, ..c("total") }]);
        assert_eq!(m.iter().map(|m| m.line).collect::<Vec<_>>(), [3, 7], "called, not only in backticks");
    }

    #[test]
    fn a_name_another_file_still_declares_is_not_gone() {
        let d = tempfile::tempdir().expect("temp");
        put(d.path(), "a.md", "`load_pages` and --base\n");
        put(d.path(), "b.rs", "fn load_pages() {}\nstruct A {\n    #[arg(long)]\n    base: bool,\n}\n");
        let gone = |name: &str, what: What| Change {
            name: name.into(),
            qualified: name.into(),
            what,
            file: "a.rs".into(),
            public: true,
        };
        let c = [gone("load_pages", What::Removed), gone("--base", What::Flag)];
        assert_eq!(mentions(d.path(), &c), []);
        std::fs::remove_file(d.path().join("b.rs")).expect("gone");
        assert_eq!(mentions(d.path(), &c).len(), 2);
    }

    #[test]
    fn at_most_ten_are_listed_with_the_total() {
        let d = tempfile::tempdir().expect("temp");
        put(d.path(), "a.md", &"see old_way\n".repeat(25));
        let c = changes(&[changed("a.rs", "pub fn old_way() {}\n", "")]);
        let m = mentions(d.path(), &c);
        let s = said(&m);
        assert_eq!((m.len(), s.lines().count()), (25, 12), "{s}");
        assert!(s.starts_with("25 lines") && s.ends_with("… and 15 more."), "{s}");
        // A line that names two of them is one line.
        put(d.path(), "a.md", "see old_way and old_road\n");
        let c = changes(&[changed("a.rs", "pub fn old_way() {}\npub fn old_road() {}\n", "")]);
        let m = mentions(d.path(), &c);
        assert!(m.len() == 2 && said(&m).starts_with("1 line of the docs mentions"), "{}", said(&m));
    }

    #[tokio::test]
    async fn the_changes_since_a_commit_and_from_a_sessions_copies_are_the_same() {
        let d = tempfile::tempdir().expect("temp");
        let r = d.path();
        let sh = |args: &[&str]| {
            let o = std::process::Command::new("git").args(args).current_dir(r).output().expect("git");
            assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
        };
        sh(&["init", "-q"]);
        sh(&["config", "user.email", "t@example.com"]);
        sh(&["config", "user.name", "T"]);
        put(r, "a.rs", "pub fn old_way() {}\n");
        sh(&["add", "."]);
        sh(&["commit", "-qm", "start"]);
        put(r, "a.rs", "pub fn new_one(x: u8) {}\n");
        put(r, "b.rs", "pub fn extra_one() {}\n");
        let git = since(r, "HEAD").await.expect("since");
        assert_eq!(whats(&changes(&git)), [("old_way".to_string(), "removed".to_string())]);
        assert_eq!(git.len(), 2, "the new file too");
        assert!(since(r, "no-such").await.is_err() && since(r, "--output=x").await.is_err());
        let copies = from_copies(r, vec![(r.join("a.rs"), Some(b"pub fn old_way() {}\n".to_vec()))]);
        assert_eq!(changes(&copies), changes(&git));
    }
}
