//! What the index answers, and the agent's tools that ask it: `code_search` (symbols and files by words),
//! `code_symbol` (where a symbol is declared, what it looks like and which files use it) and `code_outline` (a
//! file's imports and declarations). They say where to look; the code itself is read with `read_file`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use ca_llm::ToolDef;
use serde_json::{Value, json};

use super::parse::{self, Sym};
use super::{CodeIndex, Entry, is_test, rank, score};
use crate::{Context, Kind, Output, Tool, arg_str, arg_u64};

/// The files of an index, as [`CodeIndex::files`] gives them.
pub type Files = HashMap<String, Arc<Entry>>;

/// How many are listed when the call does not say, and the most.
const LIMIT: usize = 20;
const MOST: usize = 200;

/// Every symbol with its file's path, secrets' files left out.
fn all(files: &Files) -> impl Iterator<Item = (&str, &Sym)> {
    files.iter().filter(|(_, e)| !e.secret).flat_map(|(p, e)| e.symbols.iter().map(move |s| (p.as_str(), s)))
}

/// The symbols whose names match what was typed, best first (Go to Symbol in Workspace's order).
pub fn find(files: &Files, q: &str, limit: usize) -> Vec<(String, Sym)> {
    rank(all(files), q, limit).into_iter().map(|(p, s)| (p.to_string(), s.clone())).collect()
}

/// A query's words: each of its words cut into lower-case parts, once each.
pub fn words_of(q: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in q.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()) {
        for p in parse::parts(w) {
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// Whether a sorted list of words has one that starts with `w`.
fn has_prefix(sorted: &[String], w: &str) -> bool {
    let at = sorted.partition_point(|x| x.as_str() < w);
    sorted.get(at).is_some_and(|x| x.starts_with(w))
}

/// What a search found: the symbols (best first) and the files that hold every word (best first).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub symbols: Vec<(String, Sym)>,
    pub files: Vec<String>,
}

/// Symbols and files for a query of words. A symbol counts by its name as Go to Symbol counts it (the words run
/// together), or when every word starts a part of its qualified name or is in its signature or doc line; a file
/// counts when each word starts one of its search words, those with the words in their path first.
pub fn search(files: &Files, q: &str, limit: usize) -> Found {
    let words = words_of(q);
    if words.is_empty() {
        return Found::default();
    }
    let compact: String = words.concat();
    let mut syms: Vec<(u32, bool, &str, &Sym)> = all(files)
        .filter_map(|(p, s)| {
            let n = score(&s.name, &compact).or_else(|| {
                let parts = parse::parts(&s.qualified.replace('.', "_"));
                let text = format!("{} {}", s.signature, s.doc).to_lowercase();
                let named = |w: &String| parts.iter().any(|x| x.starts_with(w.as_str()));
                if words.iter().all(named) {
                    Some(35)
                } else {
                    words.iter().all(|w| named(w) || text.contains(w.as_str())).then_some(30)
                }
            })?;
            Some((n, is_test(p), p, s))
        })
        .collect();
    syms.sort_unstable_by(|a, b| {
        b.0.cmp(&a.0)
            .then(a.1.cmp(&b.1))
            .then(a.2.len().cmp(&b.2.len()))
            .then_with(|| a.2.cmp(b.2))
            .then(a.3.line.cmp(&b.3.line))
    });
    syms.truncate(limit);
    let mut found: Vec<(usize, bool, &str)> = files
        .iter()
        .filter(|(_, e)| !e.secret && words.iter().all(|w| has_prefix(&e.words, w)))
        .map(|(p, _)| {
            let lower = p.to_lowercase();
            (words.iter().filter(|w| lower.contains(w.as_str())).count(), is_test(p), p.as_str())
        })
        .collect();
    found.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.len().cmp(&b.2.len())).then(a.2.cmp(b.2)));
    found.truncate(limit);
    Found {
        symbols: syms.into_iter().map(|(_, _, p, s)| (p.to_string(), s.clone())).collect(),
        files: found.into_iter().map(|(_, _, p)| p.to_string()).collect(),
    }
}

/// The declarations of a name: by its name, or its qualified name (with `.` or `::` between the parts), or the end
/// of one (`Runner.Run`).
pub fn definitions(files: &Files, name: &str) -> Vec<(String, Sym)> {
    let name = name.trim().replace("::", ".");
    let tail = format!(".{name}");
    let mut out: Vec<(String, Sym)> = all(files)
        .filter(|(_, s)| s.name == name || s.qualified == name || s.qualified.ends_with(&tail))
        .map(|(p, s)| (p.to_string(), s.clone()))
        .collect();
    out.sort_by(|a, b| is_test(&a.0).cmp(&is_test(&b.0)).then(a.0.cmp(&b.0)).then(a.1.line.cmp(&b.1.line)));
    out
}

/// The files that use a name (its last part), code before tests.
pub fn users(files: &Files, name: &str) -> Vec<String> {
    let last = name.rsplit(['.', ':']).next().unwrap_or(name);
    let mut out: Vec<&str> = files
        .iter()
        .filter(|(_, e)| !e.secret && e.names.binary_search_by(|n| n.as_str().cmp(last)).is_ok())
        .map(|(p, _)| p.as_str())
        .collect();
    out.sort_by(|a, b| is_test(a).cmp(&is_test(b)).then(a.cmp(b)));
    out.into_iter().map(str::to_string).collect()
}

/// What the index knows of a file, when that is what the file holds now (its size and change time are as they were
/// read) and it is no secret's: only the entry is looked at, nothing is read or waited for.
pub fn fresh(ix: &CodeIndex, file: &std::path::Path) -> Option<(String, Arc<Entry>)> {
    let rel = ca_workspace::name_below(ix.root(), file)?;
    let e = ix.entry(&rel)?;
    let meta = std::fs::metadata(file).ok()?;
    (!e.secret && !e.unread && e.size == meta.len() && e.modified == super::stamp(&meta)).then_some((rel, e))
}

/// The function or method a line is in: the innermost one; none for the line that declares it.
pub fn enclosing(e: &Entry, line: usize) -> Option<&Sym> {
    let of = |s: &&Sym| matches!(s.kind, "function" | "method") && s.line <= line && line <= s.end;
    e.symbols.iter().filter(of).max_by_key(|s| s.line).filter(|s| s.line < line)
}

/// A symbol as one line: where, what, its signature, its doc line.
pub fn line_of(path: &str, s: &Sym) -> String {
    let lines = if s.end > s.line { format!("{}-{}", s.line, s.end) } else { s.line.to_string() };
    let mut out = format!("{path}:{lines}  {} {}", s.kind, s.qualified);
    if !s.signature.is_empty() && s.signature != s.qualified {
        out.push_str(&format!("  `{}`", s.signature));
    }
    if !s.doc.is_empty() {
        out.push_str(&format!("  ({})", s.doc));
    }
    out
}

/// A file's outline: its imports, then its declarations, each indented under the one it is inside.
pub fn outline(path: &str, e: &Entry) -> String {
    let mut out = format!("{path}: {} declarations", e.symbols.len());
    if !e.imports.is_empty() {
        out.push_str(&format!("\nImports: {}", e.imports.join(", ")));
    }
    let mut open: Vec<usize> = Vec::new();
    for s in &e.symbols {
        while open.last().is_some_and(|end| s.line > *end) {
            open.pop();
        }
        let lines = if s.end > s.line { format!("{}-{}", s.line, s.end) } else { s.line.to_string() };
        let mut row = format!("\n{}{lines} {} {}", "  ".repeat(open.len()), s.kind, s.name);
        if !s.signature.is_empty() && s.kind != "heading" {
            row.push_str(&format!("  `{}`", s.signature));
        }
        if !s.doc.is_empty() {
            row.push_str(&format!("  ({})", s.doc));
        }
        out.push_str(&row);
        open.push(s.end);
    }
    out
}

/// A search's answer as `code_search` and `code-arena search` give it: the symbols, then the files.
pub fn search_text(files: &Files, q: &str, limit: usize) -> String {
    let found = search(files, q, limit);
    if found.symbols.is_empty() && found.files.is_empty() {
        return format!("Nothing in the code index matches {q:?}.");
    }
    let mut out = String::new();
    if !found.symbols.is_empty() {
        out.push_str("Symbols:");
        for (p, s) in &found.symbols {
            out.push_str(&format!("\n{}", line_of(p, s)));
        }
    }
    if !found.files.is_empty() {
        out.push_str(if out.is_empty() { "Files with these words:" } else { "\n\nFiles with these words:" });
        for p in &found.files {
            out.push_str(&format!("\n{p}"));
        }
    }
    out
}

/// The index a call reads, synced if it is a few seconds old; or why there is none.
pub(crate) async fn index(ctx: &Context) -> Result<Arc<CodeIndex>, Output> {
    let ix = ctx.index.clone().unwrap_or_else(|| super::shared(ctx.workspace.root(), None));
    if ix.is_off() {
        return Err(Output::error(
            "The code index is off for this session (/index on turns it on): use grep and glob.",
        ));
    }
    let ix2 = ix.clone();
    let _ = tokio::task::spawn_blocking(move || ix2.sync_if_older(Duration::from_secs(2))).await;
    Ok(ix)
}

fn limit(args: &Value) -> usize {
    arg_u64(args, "limit").map_or(LIMIT, |l| (l as usize).clamp(1, MOST))
}

/// Searches the code index by words.
pub struct CodeSearch;

#[async_trait::async_trait]
impl Tool for CodeSearch {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "code_search".into(),
            description: "Searches the project's code index by words: the symbols (functions, classes, types, headings) whose names or signatures have them, and the files that use them. Faster than grep for finding where something is; paths are relative to the project's root.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "Words or a name: `run tools`, `RunToolsAsync`, `rta` (its initials)."},
                    "limit": {"type": "integer", "description": "How many symbols and files at most (20 when not given)."}
                },
                "required": ["query"]
            }),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Read
    }
    fn subject(&self, args: &Value) -> String {
        args.get("query").and_then(Value::as_str).unwrap_or_default().to_string()
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let q = match arg_str(&args, "query") {
            Ok(q) => q.to_string(),
            Err(o) => return o,
        };
        let ix = match index(ctx).await {
            Ok(ix) => ix,
            Err(o) => return o,
        };
        Output::ok(ix.with(|files| search_text(files, &q, limit(&args))))
    }
}

/// Where a symbol is declared, and who uses it.
pub struct CodeSymbol;

#[async_trait::async_trait]
impl Tool for CodeSymbol {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "code_symbol".into(),
            description: "Finds a symbol by its name in the project's code index: where it is declared (file and lines), its kind, signature and doc line, and the files that use its name. Read its lines with read_file.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "name": {"type": "string", "description": "Its name, or its qualified name: `RunToolsAsync`, `Runner.RunToolsAsync`, `car::Car::go`."}
                },
                "required": ["name"]
            }),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Read
    }
    fn subject(&self, args: &Value) -> String {
        args.get("name").and_then(Value::as_str).unwrap_or_default().to_string()
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let name = match arg_str(&args, "name") {
            Ok(n) => n.trim().to_string(),
            Err(o) => return o,
        };
        let ix = match index(ctx).await {
            Ok(ix) => ix,
            Err(o) => return o,
        };
        let (defs, near, used) = ix.with(|files| {
            let defs = definitions(files, &name);
            let near = if defs.is_empty() { find(files, &name, 10) } else { Vec::new() };
            (defs, near, users(files, &name))
        });
        if defs.is_empty() {
            if near.is_empty() {
                return Output::ok(format!("No symbol named {name:?} is in the code index."));
            }
            let rows: Vec<String> = near.iter().map(|(p, s)| line_of(p, s)).collect();
            return Output::ok(format!("No symbol named {name:?}; the nearest:\n{}", rows.join("\n")));
        }
        let mut out: Vec<String> = defs.iter().take(LIMIT).map(|(p, s)| line_of(p, s)).collect();
        if defs.len() > LIMIT {
            out.push(format!("… and {} more", defs.len() - LIMIT));
        }
        let shown: Vec<&str> = used.iter().take(LIMIT).map(String::as_str).collect();
        out.push(match used.len() {
            0 => "No file uses its name.".into(),
            n if n > LIMIT => format!("Used in {n} files, among them: {}", shown.join(", ")),
            n => format!("Used in {n} files: {}", shown.join(", ")),
        });
        // A server that runs tells its users apart from those of another of the name, which the index does not.
        if ctx.navigator.as_ref().is_some_and(|n| n.serves(&ix.root().join(&defs[0].0))) {
            out.push(format!("({} gives its exact references.)", crate::code_nav::NAME));
        }
        Output::ok(out.join("\n"))
    }
}

/// A file's imports and declarations.
pub struct CodeOutline;

#[async_trait::async_trait]
impl Tool for CodeOutline {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "code_outline".into(),
            description: "Gives a file's outline from the project's code index: what it imports and its declarations (kind, name, lines, signature, doc line), nested as in the file. Cheaper than reading the whole file to see its shape.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "The file, relative to the working directory."}
                },
                "required": ["path"]
            }),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Read
    }
    fn subject(&self, args: &Value) -> String {
        args.get("path").and_then(Value::as_str).unwrap_or_default().to_string()
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let path = match arg_str(&args, "path") {
            Ok(p) => p.to_string(),
            Err(o) => return o,
        };
        let full = match ctx.workspace.resolve(&path) {
            Ok(f) => f,
            Err(e) => return Output::error(e.to_string()),
        };
        let ix = match index(ctx).await {
            Ok(ix) => ix,
            Err(o) => return o,
        };
        let rel = full.strip_prefix(ix.root()).map_or(path.clone(), |r| r.to_string_lossy().replace('\\', "/"));
        match ix.entry(&rel) {
            Some(e) if e.secret => {
                Output::error(format!("{rel} is kept out of the code index: it looks like a secret's."))
            }
            Some(e) if !e.unread => Output::ok(outline(&rel, &e)),
            _ => Output::error(format!(
                "{rel} is not in the code index: it is missing, ignored by git, over 1 MB, not text, or in a language it does not read."
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> Files {
        let mut f = Files::new();
        let add = |f: &mut Files, p: &str, text: &str| {
            f.insert(p.to_string(), Arc::new(Entry::of(p, text, text.len() as u64, 1)));
        };
        add(
            &mut f,
            "src/runner.rs",
            "use std::fmt;\n/// Runs the tools.\npub struct Runner {\n}\nimpl Runner {\n    pub fn run_tools(&self) {}\n}\n",
        );
        add(&mut f, "src/main.rs", "fn main() {\n    Runner::new().run_tools();\n}\n");
        add(&mut f, "tests/runner.rs", "fn run_tools() {}\n");
        f
    }

    #[test]
    fn searched_by_words_names_and_initials() {
        let f = files();
        let got = search(&f, "run tools", 10);
        let syms: Vec<(&str, &str)> = got.symbols.iter().map(|(p, s)| (p.as_str(), s.qualified.as_str())).collect();
        assert_eq!(
            syms,
            [("src/runner.rs", "Runner.run_tools"), ("tests/runner.rs", "run_tools"), ("src/runner.rs", "Runner")]
        );
        // Those with the words in their path first.
        assert_eq!(got.files, ["src/runner.rs", "tests/runner.rs", "src/main.rs"]);
        assert_eq!(search(&f, "rt", 10).symbols.len(), 2, "by initials");
        assert_eq!(search(&f, "  ", 10), Found::default());
        assert_eq!(words_of("RunTools, async"), ["run", "tools", "async"]);
    }

    #[test]
    fn a_symbol_by_its_name_or_qualified_name_and_who_uses_it() {
        let f = files();
        let defs: Vec<String> = definitions(&f, "Runner::run_tools").into_iter().map(|(p, _)| p).collect();
        assert_eq!(defs, ["src/runner.rs"]);
        assert_eq!(definitions(&f, "run_tools").len(), 2);
        assert_eq!(users(&f, "Runner"), ["src/main.rs", "src/runner.rs"]);
        let (p, s) = &definitions(&f, "Runner")[0];
        assert_eq!(line_of(p, s), "src/runner.rs:3-4  struct Runner  `pub struct Runner`  (Runs the tools.)");
    }

    #[test]
    fn an_outline_nests_and_lists_imports() {
        let f = files();
        let o = outline("src/runner.rs", &f["src/runner.rs"]);
        assert_eq!(
            o,
            "src/runner.rs: 2 declarations\nImports: std::fmt\n3-4 struct Runner  `pub struct Runner`  (Runs the tools.)\n6-7 method run_tools  `pub fn run_tools(&self)`"
        );
    }

    #[tokio::test]
    async fn the_tools_answer_from_the_index_and_say_when_it_is_off() {
        let (dir, mut ctx) = crate::testing::context();
        std::fs::write(dir.path().join("car.py"), "class Car:\n    def go(self):\n        pass\n").expect("w");
        let ix = Arc::new(CodeIndex::new(ctx.workspace.root(), None));
        ctx.index = Some(ix.clone());
        let o = CodeSymbol.run(json!({"name": "Car.go"}), &ctx).await;
        assert!(o.text.starts_with("car.py:2-3  method Car.go"), "{}", o.text);
        let o = CodeOutline.run(json!({"path": "car.py"}), &ctx).await;
        assert!(o.text.contains("\n  2-3 method go"), "{}", o.text);
        let o = CodeSearch.run(json!({"query": "car"}), &ctx).await;
        assert!(o.text.starts_with("Symbols:\ncar.py:1-3  class Car"), "{}", o.text);
        ix.set_off(true);
        assert!(CodeSearch.run(json!({"query": "car"}), &ctx).await.is_error);
    }
}
