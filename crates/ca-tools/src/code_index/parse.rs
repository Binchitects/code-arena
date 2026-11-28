//! The declarations of a file by the patterns of its language: their kinds, names, containers and lines, and how
//! well a name matches what was typed.

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

/// A declaration: its name, its kind (the Outline's words: `function`, `class`, ...), the declaration it is inside,
/// and its lines (from 1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Sym {
    pub name: String,
    pub kind: &'static str,
    pub container: String,
    /// Its name after those of every declaration it is inside, with dots: `Runner.RunToolsAsync`.
    pub qualified: String,
    pub line: usize,
    /// The column its name starts at, in characters, from 1.
    pub col: usize,
    pub end: usize,
    /// Its declaration's line, trimmed, without an opening brace or (for a value) what it is set to.
    pub signature: String,
    /// The first line of the comment over it (a Python docstring under it), without its marks.
    pub doc: String,
}

/// Every kind word, so that one read back from a file is the same word.
pub const KINDS: &[&str] = &[
    "function",
    "method",
    "class",
    "struct",
    "enum",
    "interface",
    "type",
    "module",
    "constant",
    "variable",
    "field",
    "heading",
];

/// A declaration as it is read back from the index's file: its kind a word, made one of [`KINDS`] again
/// (`variable` for one not known).
#[derive(Deserialize)]
struct Kept {
    name: String,
    kind: String,
    container: String,
    qualified: String,
    line: usize,
    col: usize,
    end: usize,
    signature: String,
    doc: String,
}

impl<'de> Deserialize<'de> for Sym {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let k = Kept::deserialize(d)?;
        let kind = KINDS.iter().copied().find(|w| *w == k.kind).unwrap_or("variable");
        let Kept { name, container, qualified, line, col, end, signature, doc, .. } = k;
        Ok(Sym { name, kind, container, qualified, line, col, end, signature, doc })
    }
}

/// How well a name matches what was typed (lower case): the whole name 100, its start 80, its initials 60
/// (`rta` for `RunToolsAsync`, `gfn` for `get_file_name`), inside it 40; none otherwise.
pub fn score(name: &str, q: &str) -> Option<u32> {
    if q.is_empty() {
        return None;
    }
    let lower = name.to_lowercase();
    if lower == q {
        return Some(100);
    }
    if lower.starts_with(q) {
        return Some(80);
    }
    if q.chars().count() > 1 && initials(name).starts_with(q) {
        return Some(60);
    }
    lower.contains(q).then_some(40)
}

/// A name's initials, lower case: its first letter, each capital after a small letter or a digit, and each letter
/// after `_`, `-`, `.` or `$`.
fn initials(name: &str) -> String {
    let mut out = String::new();
    let mut prev: Option<char> = None;
    for c in name.chars() {
        let starts = match prev {
            None => c.is_alphanumeric(),
            Some(p) => {
                (c.is_uppercase() && (p.is_lowercase() || p.is_ascii_digit()))
                    || (c.is_alphanumeric() && matches!(p, '_' | '-' | '.' | '$' | ' '))
            }
        };
        if starts {
            out.extend(c.to_lowercase());
        }
        prev = Some(c);
    }
    out
}

/// Whether a path is a test's: under a tests folder, or named as a test file.
pub fn is_test(path: &str) -> bool {
    let lower = path.to_lowercase();
    let file = lower.rsplit('/').next().unwrap_or("");
    if lower
        .split('/')
        .rev()
        .skip(1)
        .any(|d| matches!(d, "test" | "tests" | "spec" | "specs" | "__tests__" | "testing"))
    {
        return true;
    }
    let stem = file.split('.').next().unwrap_or(file);
    let named = path.rsplit('/').next().unwrap_or(path);
    let named = named.split('.').next().unwrap_or(named);
    file.contains(".test.")
        || file.contains(".spec.")
        || matches!(stem, "test" | "tests")
        || stem.ends_with("_test")
        || stem.ends_with("_tests")
        || stem.starts_with("test_")
        || named.ends_with("Test")
        || named.ends_with("Tests")
}

/// The best `limit` of the symbols for what was typed: by score, then code before tests, shorter paths, the name,
/// the line.
pub fn rank<'a>(all: impl Iterator<Item = (&'a str, &'a Sym)>, q: &str, limit: usize) -> Vec<(&'a str, &'a Sym)> {
    let q = q.trim().to_lowercase();
    let mut found: Vec<(u32, bool, &str, &Sym)> =
        all.filter_map(|(p, s)| score(&s.name, &q).map(|n| (n, is_test(p), p, s))).collect();
    found.sort_unstable_by(|a, b| {
        b.0.cmp(&a.0)
            .then(a.1.cmp(&b.1))
            .then(a.2.len().cmp(&b.2.len()))
            .then_with(|| a.3.name.cmp(&b.3.name))
            .then_with(|| a.2.cmp(b.2))
            .then(a.3.line.cmp(&b.3.line))
    });
    found.truncate(limit);
    found.into_iter().map(|(_, _, p, s)| (p, s)).collect()
}

/// The languages read, by the patterns their declarations are found by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Rust,
    CSharp,
    Script,
    Python,
    Go,
    C,
    Ruby,
    Markdown,
}

pub fn lang_of(path: &Path) -> Option<Lang> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "rs" => Lang::Rust,
        "cs" | "java" | "kt" | "kts" | "scala" | "swift" | "dart" => Lang::CSharp,
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" | "vue" | "svelte" => Lang::Script,
        "py" | "pyi" => Lang::Python,
        "go" => Lang::Go,
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "m" => Lang::C,
        "rb" | "php" | "lua" | "sh" | "bash" => Lang::Ruby,
        "md" | "markdown" => Lang::Markdown,
        _ => return None,
    })
}

/// A declaration's pattern: the indent is its first group and the name its second; `member` ones count only inside
/// a class (where a call or a keyword would look the same at the top).
struct Pat {
    re: Regex,
    kind: &'static str,
    member: bool,
}

/// Kinds that hold others (their members are named with them as the container).
fn holds(kind: &str) -> bool {
    matches!(kind, "class" | "struct" | "interface" | "enum" | "module" | "impl")
}

/// Words that a call, a statement or a type looks like a declaration with.
const NOT_NAMES: &[&str] = &[
    "if", "for", "foreach", "while", "switch", "catch", "return", "new", "else", "using", "lock", "sizeof", "typeof",
    "nameof", "await", "base", "this", "super", "function", "fixed", "when", "with", "delete", "throw", "do", "in",
];

fn pats(lang: Lang) -> &'static [Pat] {
    static ALL: OnceLock<HashMap<u8, Vec<Pat>>> = OnceLock::new();
    let all = ALL.get_or_init(|| {
        let p = |re: &str, kind: &'static str, member: bool| Pat {
            re: Regex::new(re).unwrap_or_else(|e| panic!("pattern {re}: {e}")),
            kind,
            member,
        };
        let rust_vis = r"(?:pub(?:\([^)]*\))?\s+)?";
        let cs_mods = r"(?:(?:public|private|protected|internal|static|sealed|abstract|partial|readonly|ref|unsafe|new|file|virtual|override|async|extern|final|synchronized|native|open|data|inner|private\s+protected|default|strictfp|transient|volatile|const|fileprivate|mutating|required|convenience|@\w+(?:\([^)]*\))?)\s+)";
        let script_pre = r"(?:export\s+)?(?:default\s+)?(?:declare\s+)?";
        let mut m = HashMap::new();
        m.insert(
            Lang::Rust as u8,
            vec![
                p(&format!(r"^(\s*){rust_vis}(?:(?:const|async|unsafe|extern\s+(?:\x22[^\x22]*\x22\s+)?)\s*)*fn\s+([A-Za-z_]\w*)"), "function", false),
                p(&format!(r"^(\s*){rust_vis}(?:struct|union)\s+([A-Za-z_]\w*)"), "struct", false),
                p(&format!(r"^(\s*){rust_vis}enum\s+([A-Za-z_]\w*)"), "enum", false),
                p(&format!(r"^(\s*){rust_vis}(?:unsafe\s+)?trait\s+([A-Za-z_]\w*)"), "interface", false),
                p(&format!(r"^(\s*){rust_vis}type\s+([A-Za-z_]\w*)"), "type", false),
                p(&format!(r"^(\s*){rust_vis}mod\s+([A-Za-z_]\w*)"), "module", false),
                p(&format!(r"^(\s*){rust_vis}const\s+([A-Za-z_]\w*)\s*:"), "constant", false),
                p(&format!(r"^(\s*){rust_vis}static\s+(?:mut\s+)?([A-Za-z_]\w*)\s*:"), "variable", false),
                p(r"^(\s*)macro_rules!\s*([A-Za-z_]\w*)", "function", false),
                p(r"^(\s*)(?:unsafe\s+)?impl\b(?:\s*<[^{]*?>)?\s+(?:[^{]*?\bfor\s+)?(?:\w+::)*([A-Za-z_]\w*)", "impl", false),
            ],
        );
        m.insert(
            Lang::CSharp as u8,
            vec![
                p(r"^(\s*)(?:namespace|package)\s+([\w.]+)", "module", false),
                p(&format!(r"^(\s*){cs_mods}*(?:class|record(?:\s+class)?|object)\s+([A-Za-z_]\w*)"), "class", false),
                p(&format!(r"^(\s*){cs_mods}*(?:struct|record\s+struct)\s+([A-Za-z_]\w*)"), "struct", false),
                p(&format!(r"^(\s*){cs_mods}*(?:interface|protocol|@interface)\s+([A-Za-z_]\w*)"), "interface", false),
                p(&format!(r"^(\s*){cs_mods}*enum(?:\s+class)?\s+([A-Za-z_]\w*)"), "enum", false),
                p(&format!(r"^(\s*){cs_mods}*(?:fun|func)\s+(?:<[^>]*>\s*)?(?:[\w.]+\.)?([A-Za-z_]\w*)"), "function", false),
                p(&format!(r"^(\s*){cs_mods}+(?:[\w.]+(?:<[^()]*?>)?(?:\[\])*\??\s+)?([A-Za-z_]\w*)\s*(?:<[^()]*?>)?\s*\("), "method", false),
                p(&format!(r"^(\s*){cs_mods}+[\w.]+(?:<[^()]*?>)?(?:\[\])*\??\s+([A-Za-z_]\w*)\s*(?:\{{|=>|;|=)"), "field", true),
            ],
        );
        m.insert(
            Lang::Script as u8,
            vec![
                p(&format!(r"^(\s*){script_pre}(?:async\s+)?function\s*\*?\s*([A-Za-z_$][\w$]*)"), "function", false),
                p(&format!(r"^(\s*){script_pre}(?:abstract\s+)?class\s+([A-Za-z_$][\w$]*)"), "class", false),
                p(&format!(r"^(\s*){script_pre}interface\s+([A-Za-z_$][\w$]*)"), "interface", false),
                p(&format!(r"^(\s*){script_pre}type\s+([A-Za-z_$][\w$]*)\s*(?:<.*>)?\s*="), "type", false),
                p(&format!(r"^(\s*){script_pre}(?:const\s+)?enum\s+([A-Za-z_$][\w$]*)"), "enum", false),
                p(&format!(r"^(\s*){script_pre}(?:namespace|module)\s+([A-Za-z_$][\w$.]*)"), "module", false),
                p(
                    &format!(r"^(\s*){script_pre}(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*(?::[^=]+)?=\s*(?:async\s+)?(?:function\b|\([^)]*\)\s*(?::[^=]+)?=>|[A-Za-z_$][\w$]*\s*=>)"),
                    "function",
                    false,
                ),
                p(&format!(r"^(\s*){script_pre}const\s+([A-Z][A-Z0-9_]+)\s*[:=]"), "constant", false),
                p(
                    r"^(\s+)(?:(?:public|private|protected|static|readonly|async|override|abstract|get|set)\s+)*\*?([A-Za-z_$#][\w$]*)\s*(?:<[^>]*>)?\s*\([^;]*\)\s*(?::\s*[^={;]+)?\s*\{",
                    "method",
                    true,
                ),
            ],
        );
        m.insert(
            Lang::Python as u8,
            vec![
                p(r"^(\s*)(?:async\s+)?def\s+([A-Za-z_]\w*)", "function", false),
                p(r"^(\s*)class\s+([A-Za-z_]\w*)", "class", false),
                p(r"^()([A-Z][A-Z0-9_]+)\s*(?::[^=]*)?=[^=]", "constant", false),
            ],
        );
        m.insert(
            Lang::Go as u8,
            vec![
                p(r"^()func\s+(?:\([^)]*\)\s*)?([A-Za-z_]\w*)", "function", false),
                p(r"^(\s*)type\s+([A-Za-z_]\w*)\s+struct\b", "struct", false),
                p(r"^(\s*)type\s+([A-Za-z_]\w*)\s+interface\b", "interface", false),
                p(r"^(\s*)type\s+([A-Za-z_]\w*)\s", "type", false),
            ],
        );
        m.insert(
            Lang::C as u8,
            vec![
                p(r"^(\s*)(?:typedef\s+)?(?:class|struct|union)\s+([A-Za-z_]\w*)\s*(?:final\s*)?(?:[:{]|$)", "struct", false),
                p(r"^(\s*)(?:typedef\s+)?enum(?:\s+class)?\s+([A-Za-z_]\w*)", "enum", false),
                p(r"^(\s*)namespace\s+([A-Za-z_]\w*)", "module", false),
                p(r"^()(?:[A-Za-z_][\w:<>,]*[\s*&]+)+\**&?(?:[A-Za-z_]\w*::)*([A-Za-z_~]\w*)\s*\([^;]*$", "function", false),
                p(r"^()#define\s+([A-Za-z_]\w*)", "constant", false),
            ],
        );
        m.insert(
            Lang::Ruby as u8,
            vec![
                p(r"^(\s*)(?:(?:public|private|protected|static|abstract|final|local)\s+)*(?:def|function)\s+(?:self\.)?([A-Za-z_][\w.:]*[?!]?)", "function", false),
                p(r"^(\s*)(?:(?:abstract|final)\s+)?(?:class|trait)\s+([A-Za-z_][\w:]*)", "class", false),
                p(r"^(\s*)(?:module|interface)\s+([A-Za-z_][\w:]*)", "module", false),
                p(r"^()([A-Za-z_][\w-]*)\s*\(\)\s*\{", "function", false),
            ],
        );
        m
    });
    all.get(&(lang as u8)).map_or(&[], Vec::as_slice)
}

/// The declarations of a file, in its order, each with the one it is inside and its last line (the line before the
/// next one at its depth or out of it).
pub fn declarations(path: &str, text: &str) -> Vec<Sym> {
    let Some(lang) = lang_of(Path::new(path)) else { return Vec::new() };
    let all: Vec<&str> = text.lines().collect();
    let mut out: Vec<Sym> = Vec::new();
    // The declarations open around the line: (depth, index in `out`, or none for an impl, its name, its kind).
    let mut open: Vec<(usize, Option<usize>, String, &'static str)> = Vec::new();
    let mut fenced = false;
    for (n, line) in all.iter().copied().enumerate() {
        let found = if lang == Lang::Markdown {
            if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
                fenced = !fenced;
            }
            heading(line).filter(|_| !fenced).map(|(depth, words, kind)| {
                let col = line.find(&words).map_or(1, |at| line[..at].chars().count() + 1);
                (depth, words, kind, col)
            })
        } else {
            // Inside a class: the nearest declaration open around the line's indent holds others.
            let d = width(&line[..line.len() - line.trim_start().len()]);
            let inside = open.iter().rev().find(|o| o.0 < d).is_some_and(|o| holds(o.3));
            pats(lang).iter().filter(|p| !p.member || inside).find_map(|p| {
                let c = p.re.captures(line)?;
                let name = c.get(2)?;
                let depth = c.get(1).map_or(0, |i| width(i.as_str()));
                let col = line[..name.start()].chars().count() + 1;
                (!NOT_NAMES.contains(&name.as_str())).then(|| (depth, name.as_str().to_string(), p.kind, col))
            })
        };
        let Some((depth, name, kind, col)) = found else { continue };
        while open.last().is_some_and(|o| o.0 >= depth) {
            if let Some((_, Some(i), ..)) = open.pop() {
                out[i].end = n.max(out[i].line);
            }
        }
        let parent = open.last();
        let container = parent.map_or(String::new(), |o| o.2.clone());
        let kind = match kind {
            "function" if parent.is_some_and(|o| holds(o.3) && o.3 != "module") => "method",
            k => k,
        };
        let at = (kind != "impl").then(|| {
            let mut qualified: Vec<&str> = open.iter().map(|o| o.2.as_str()).collect();
            qualified.push(&name);
            let qualified = qualified.join(".");
            let (signature, doc) = if lang == Lang::Markdown {
                (line.trim().to_string(), String::new())
            } else {
                (signature(line, kind), doc_of(&all, n, lang))
            };
            out.push(Sym {
                name: name.clone(),
                kind,
                container,
                qualified,
                line: n + 1,
                col,
                end: n + 1,
                signature,
                doc,
            });
            out.len() - 1
        });
        open.push((depth, at, name, kind));
    }
    for (_, at, ..) in open {
        if let Some(i) = at {
            out[i].end = all.len().max(out[i].line);
        }
    }
    out
}

/// The most of a signature or a doc line that is kept, in characters.
const LONGEST: usize = 200;

/// At most [`LONGEST`] characters of a line, with an ellipsis when cut.
fn cut(s: &str) -> String {
    match s.char_indices().nth(LONGEST) {
        Some((at, _)) => format!("{}…", &s[..at]),
        None => s.to_string(),
    }
}

/// A declaration's line as its signature: trimmed, without the brace or arrow that opens its body, and for a value
/// without what it is set to (so a key set in code is not kept).
fn signature(line: &str, kind: &str) -> String {
    let mut s = line.trim();
    if matches!(kind, "constant" | "variable" | "field")
        && let Some(at) = s.find('=').filter(|at| !s[at + 1..].starts_with(['>', '=']))
    {
        s = s[..at].trim_end();
    }
    // A body on the same line (`fn f() {}`, `int Count { get; set; }`) is not of it.
    if let Some(at) = s.find(" {").filter(|_| s.ends_with('}')) {
        s = &s[..at];
    }
    let s = s.trim_end_matches(['{', ':', ';']).trim_end();
    cut(s.strip_suffix("=>").map_or(s, str::trim_end))
}

/// The first line of the comment right over line `n` (attributes and decorators passed over), or of a Python
/// docstring under it.
fn doc_of(all: &[&str], n: usize, lang: Lang) -> String {
    let hash = matches!(lang, Lang::Python | Lang::Ruby);
    let mut first = String::new();
    let mut comment = false;
    for line in all[..n].iter().rev().map(|l| l.trim()) {
        let attribute =
            line.starts_with("#[") || line.starts_with('@') || (line.starts_with('[') && line.ends_with(']'));
        if attribute && !comment {
            continue;
        }
        let marked = ["///", "//!", "//", "/**", "/*", "*/", "*", "--"]
            .iter()
            .find_map(|m| line.strip_prefix(m))
            .or_else(|| if hash { line.strip_prefix('#') } else { None });
        let Some(text) = marked else { break };
        comment = true;
        let text = strip_tags(text.trim().trim_end_matches("*/").trim());
        if !text.is_empty() {
            first = text;
        }
    }
    if first.is_empty()
        && lang == Lang::Python
        && let Some(next) = all.get(n + 1).map(|l| l.trim())
    {
        for q in ["\"\"\"", "'''"] {
            if let Some(t) = next.strip_prefix(q) {
                first = t.trim_end_matches(q).trim().to_string();
            }
        }
    }
    cut(&first)
}

/// Words without the XML tags of a C# comment (`<summary>`, `<see cref="X"/>`).
fn strip_tags(text: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in text.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            _ if !tag => out.push(c),
            _ => {}
        }
    }
    out.trim().to_string()
}

/// What a file brings in: the paths of its `use`, `using`, `import`, `from`, `require` and `#include` lines.
pub fn imports(path: &str, text: &str) -> Vec<String> {
    static RES: OnceLock<Vec<(u8, Regex)>> = OnceLock::new();
    let res = RES.get_or_init(|| {
        let r = |l: Lang, re: &str| (l as u8, Regex::new(re).unwrap_or_else(|e| panic!("pattern {re}: {e}")));
        vec![
            r(Lang::Rust, r"^\s*(?:pub(?:\([^)]*\))?\s+)?use\s+([^;]+);"),
            r(Lang::CSharp, r"^\s*(?:global\s+)?(?:using|import)\s+(?:static\s+)?([\w.*]+)\s*;?\s*$"),
            r(Lang::Script, r#"^\s*(?:import|export)\b[^'"]*?['"]([^'"]+)['"]"#),
            r(Lang::Script, r#"require\(\s*['"]([^'"]+)['"]\s*\)"#),
            r(Lang::Python, r"^\s*from\s+([\w.]+)\s+import\b"),
            r(Lang::Python, r"^\s*import\s+([\w.]+(?:\s*,\s*[\w.]+)*)"),
            r(Lang::Go, r#"^\s*(?:import\s+)?(?:\w+\s+)?"([\w./-]+)"\s*$"#),
            r(Lang::C, r#"^\s*#\s*(?:include|import)\s*[<"]([^>"]+)[>"]"#),
            r(Lang::Ruby, r#"^\s*(?:require|require_relative)\s*\(?\s*['"]([^'"]+)['"]"#),
        ]
    });
    let Some(lang) = lang_of(Path::new(path)) else { return Vec::new() };
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        for (_, re) in res.iter().filter(|(l, _)| *l == lang as u8) {
            let Some(c) = re.captures(line).and_then(|c| c.get(1)) else { continue };
            for one in c.as_str().split(',').map(str::trim).filter(|s| !s.is_empty()) {
                if !out.iter().any(|o| o == one) {
                    out.push(one.to_string());
                }
            }
        }
    }
    out
}

/// The most names, and the most words, kept for a file.
const MOST_NAMES: usize = 5000;

/// The names a file uses (each identifier of three characters or more that does not start with a digit, once,
/// sorted), and its search words: every identifier cut into its lower-case parts of two characters or more
/// (`RunToolsAsync`: run, tools, async), its comments' and text's words with them.
pub fn names_and_words(text: &str) -> (Vec<String>, Vec<String>) {
    let mut names = std::collections::BTreeSet::new();
    let mut words = std::collections::BTreeSet::new();
    let mut start: Option<usize> = None;
    for (at, c) in text.char_indices().chain(std::iter::once((text.len(), ' '))) {
        let inside = c.is_alphanumeric() || c == '_';
        match (start, inside) {
            (None, true) => start = Some(at),
            (Some(s), false) => {
                let w = &text[s..at];
                if w.chars().count() >= 3 && !w.starts_with(|c: char| c.is_ascii_digit()) && names.len() < MOST_NAMES {
                    names.insert(w.to_string());
                }
                for part in parts(w) {
                    if part.chars().count() >= 2 && words.len() < MOST_NAMES {
                        words.insert(part);
                    }
                }
                start = None;
            }
            _ => {}
        }
    }
    (names.into_iter().collect(), words.into_iter().collect())
}

/// A name's lower-case parts: cut at `_` and `-`, at a capital after a small letter or a digit, and before the last
/// capital of a run that a small letter follows (`HTTPServer`: http, server).
pub fn parts(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c == '_' || c == '-' {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            continue;
        }
        let prev = i.checked_sub(1).map(|p| chars[p]);
        let next = chars.get(i + 1).copied();
        let cuts = c.is_uppercase()
            && prev.is_some_and(|p| {
                p.is_lowercase() || p.is_ascii_digit() || (p.is_uppercase() && next.is_some_and(char::is_lowercase))
            });
        if cuts && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        cur.extend(c.to_lowercase());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Whether a file is a secret's by its name: an environment file, a key, a key store, a credentials file.
pub fn secret_name(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    let ext = file.rsplit_once('.').map_or("", |(_, e)| e);
    file == ".env"
        || file.starts_with(".env.")
        || file.starts_with("id_rsa")
        || file.starts_with("id_ed25519")
        || file.starts_with("id_ecdsa")
        || matches!(file.as_str(), ".netrc" | ".npmrc" | ".pypirc" | ".pgpass" | ".git-credentials")
        || matches!(ext, "pem" | "key" | "p12" | "pfx" | "keystore" | "jks" | "kdbx" | "gpg")
        || file.contains("secret")
        || file.contains("credential")
}

/// Whether a file's text holds what looks like a key: a private key's block, or a token of a kind known by how it
/// starts.
pub fn secret_text(text: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(concat!(
            r"-----BEGIN [A-Z ]*PRIVATE KEY-----",
            r"|\b(?:sk-[A-Za-z0-9_-]{20,}|AKIA[0-9A-Z]{16}|gh[pousr]_[A-Za-z0-9]{30,}|xox[abprs]-[A-Za-z0-9-]{10,}",
            r"|AIza[0-9A-Za-z_-]{35}|glpat-[A-Za-z0-9_-]{20,})"
        ))
        .unwrap_or_else(|e| panic!("secret pattern: {e}"))
    });
    re.is_match(text)
}

/// A Markdown heading: its level as its depth, its words, as `heading`.
fn heading(line: &str) -> Option<(usize, String, &'static str)> {
    let hashes = line.bytes().take_while(|b| *b == b'#').count();
    if !(1..=6).contains(&hashes) || !line[hashes..].starts_with([' ', '\t']) {
        return None;
    }
    let words = line[hashes..].trim().trim_end_matches('#').trim();
    (!words.is_empty()).then(|| (hashes, words.to_string(), "heading"))
}

/// An indent's width, a tab as four.
fn width(indent: &str) -> usize {
    indent.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(syms: &[Sym]) -> Vec<(String, &'static str, String)> {
        syms.iter().map(|s| (s.name.clone(), s.kind, s.container.clone())).collect()
    }

    fn sym(name: &str) -> Sym {
        Sym {
            name: name.into(),
            kind: "function",
            container: String::new(),
            qualified: name.into(),
            line: 1,
            col: 1,
            end: 1,
            signature: String::new(),
            doc: String::new(),
        }
    }

    #[test]
    fn signatures_docs_and_qualified_names() {
        let rs = "impl Car {\n    /// Starts it.\n    /// More words.\n    #[inline]\n    pub fn go(&self) -> bool {\n        true\n    }\n}\npub const KEY: &str = \"x\";\n";
        let syms = declarations("src/car.rs", rs);
        assert_eq!(syms[0].qualified, "Car.go");
        assert_eq!(syms[0].signature, "pub fn go(&self) -> bool");
        assert_eq!(syms[0].doc, "Starts it.");
        // A value's signature stops before what it is set to.
        assert_eq!((syms[1].signature.as_str(), syms[1].doc.as_str()), ("pub const KEY: &str", ""));
        let cs = "namespace A.B\n{\n    /// <summary>Runs them.</summary>\n    public class Runner\n    {\n    }\n}\n";
        let syms = declarations("Runner.cs", cs);
        assert_eq!((syms[1].qualified.as_str(), syms[1].doc.as_str()), ("A.B.Runner", "Runs them."));
        let py = "def buy(self):\n    \"\"\"Buys one.\"\"\"\n";
        assert_eq!(declarations("shop.py", py)[0].doc, "Buys one.");
    }

    #[test]
    fn imports_names_words_and_secrets() {
        assert_eq!(
            imports("a.rs", "use std::path::Path;\npub use crate::x::{A, B};\n"),
            ["std::path::Path", "crate::x::{A", "B}"]
        );
        assert_eq!(imports("a.ts", "import { x } from './x';\nconst y = require(\"y\");\n"), ["./x", "y"]);
        assert_eq!(imports("a.py", "from os import path\nimport sys, re\n"), ["os", "sys", "re"]);
        assert_eq!(imports("A.cs", "using System.Linq;\n"), ["System.Linq"]);
        let (names, words) = names_and_words("fn RunToolsAsync(x: u8) { HTTPServer::new() } // go now");
        assert_eq!(names, ["HTTPServer", "RunToolsAsync", "new", "now"]);
        assert_eq!(words, ["async", "fn", "go", "http", "new", "now", "run", "server", "tools", "u8"]);
        assert_eq!(parts("get_file_name"), ["get", "file", "name"]);
        assert!(secret_name(".env") && secret_name("config/.env.local") && secret_name("keys/server.pem"));
        assert!(secret_name("app/secrets.py") && secret_name("aws_credentials.ts") && !secret_name("src/main.rs"));
        assert!(secret_text("let k = \"sk-abcdefghijklmnopqrstuvwxyz\";"));
        assert!(secret_text("-----BEGIN RSA PRIVATE KEY-----") && !secret_text("fn main() {}"));
    }

    #[test]
    fn names_score_whole_then_start_then_initials_then_inside() {
        assert_eq!(score("RunToolsAsync", "runtoolsasync"), Some(100));
        assert_eq!(score("RunToolsAsync", "runt"), Some(80));
        assert_eq!(score("RunToolsAsync", "rta"), Some(60));
        assert_eq!(score("get_file_name", "gfn"), Some(60));
        assert_eq!(score("RunToolsAsync", "tools"), Some(40));
        assert_eq!(score("RunToolsAsync", "rnsy"), None);
        assert_eq!(score("RunToolsAsync", "zz"), None);
        assert_eq!(score("x", ""), None);
        assert_eq!(initials("HTTPServer2Go"), "hg");
    }

    #[test]
    fn ranked_by_score_then_code_before_tests_then_shorter_paths() {
        let (a, b, c, d) = (sym("Parse"), sym("ParseAll"), sym("Parse"), sym("Parse"));
        let all = [("src/deep/er/x.rs", &a), ("src/y.rs", &b), ("tests/z.rs", &c), ("src/a.rs", &d)];
        let got: Vec<&str> = rank(all.iter().copied(), "Parse", 10).into_iter().map(|(p, _)| p).collect();
        assert_eq!(got, ["src/a.rs", "src/deep/er/x.rs", "tests/z.rs", "src/y.rs"]);
        assert_eq!(rank(all.iter().copied(), "parse", 2).len(), 2);
        assert!(is_test("src/foo.test.ts") && is_test("tests/a.rs") && is_test("src/FooTests.cs"));
        assert!(is_test("pkg/a_test.go") && !is_test("src/contest.rs") && !is_test("src/latest.rs"));
    }

    #[test]
    fn rust_declarations_with_their_containers_and_ends() {
        let text = "pub struct Car {\n    wheels: u8,\n}\n\nimpl<T> Drive for Car {\n    pub fn go(&self) {}\n    async fn stop() {}\n}\n\nconst MAX: usize = 3;\nfn main() {\n    if x(y) {}\n}\n";
        let syms = declarations("src/car.rs", text);
        assert_eq!(
            names(&syms),
            [
                ("Car".into(), "struct", "".into()),
                ("go".into(), "method", "Car".into()),
                ("stop".into(), "method", "Car".into()),
                ("MAX".into(), "constant", "".into()),
                ("main".into(), "function", "".into()),
            ]
        );
        assert_eq!((syms[0].line, syms[0].end), (1, 4));
        assert_eq!((syms[4].line, syms[4].end), (11, 13));
        // The caret goes to the name, as VS Code puts it.
        assert_eq!((syms[0].col, syms[1].col, syms[4].col), (12, 12, 4));
    }

    #[test]
    fn csharp_and_script_and_python_declarations() {
        let cs = "namespace Arena.Tools\n{\n    public sealed class Runner\n    {\n        public int Count { get; set; }\n        public Runner(int n) { }\n        public async Task<bool> RunToolsAsync(string s)\n        {\n            if (s == null) return false;\n            foreach (var x in y) { }\n        }\n    }\n}\n";
        let got = names(&declarations("Runner.cs", cs));
        assert_eq!(
            got,
            [
                ("Arena.Tools".into(), "module", "".into()),
                ("Runner".into(), "class", "Arena.Tools".into()),
                ("Count".into(), "field", "Runner".into()),
                ("Runner".into(), "method", "Runner".into()),
                ("RunToolsAsync".into(), "method", "Runner".into()),
            ]
        );
        let ts = "export class Store {\n  async load(id: string): Promise<void> {\n    if (id) {\n    }\n  }\n  save() {\n  }\n}\nexport const useStore = () => 1;\ninterface Props {}\nfor (const a of b) {}\n";
        let got = names(&declarations("web/store.ts", ts));
        assert_eq!(
            got,
            [
                ("Store".into(), "class", "".into()),
                ("load".into(), "method", "Store".into()),
                ("save".into(), "method", "Store".into()),
                ("useStore".into(), "function", "".into()),
                ("Props".into(), "interface", "".into()),
            ]
        );
        let py = "class Shop:\n    def buy(self):\n        pass\n\nasync def main():\n    pass\nLIMIT = 3\n";
        let got = names(&declarations("shop.py", py));
        assert_eq!(
            got,
            [
                ("Shop".into(), "class", "".into()),
                ("buy".into(), "method", "Shop".into()),
                ("main".into(), "function", "".into()),
                ("LIMIT".into(), "constant", "".into()),
            ]
        );
    }

    #[test]
    fn markdown_headings_under_their_parents_not_in_code() {
        let md = "# Guide\n\n## Install\n\n```sh\n# not a heading\n```\n## Use #\n";
        let got = names(&declarations("docs/guide.md", md));
        assert_eq!(
            got,
            [
                ("Guide".into(), "heading", "".into()),
                ("Install".into(), "heading", "Guide".into()),
                ("Use".into(), "heading", "Guide".into()),
            ]
        );
        assert!(declarations("notes.txt", "fn x() {}").is_empty());
    }
}
