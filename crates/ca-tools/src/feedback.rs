//! What is wrong in a file just written, for the end of the result that wrote it: what the language servers say where
//! one answers for its language, else what a parser finds. Only what the edit brought is listed; what was wrong
//! before is counted. Two seconds at most, whatever answers.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::time::Instant;

use crate::code_index::parse::{Sym, declarations, lang_of};
use crate::code_index::tools as index;
use crate::code_nav::Problem;
use crate::diagnostics::{Answer, Change, Errors};
use crate::{Context, syntax};

/// How long a language server is waited for before a parser is started beside it.
const ALONE: Duration = Duration::from_millis(600);
/// The most errors listed of the file, and of the others.
const LINES: usize = 10;
const ELSEWHERE: usize = 5;
/// The most characters of an error's message.
const MESSAGE: usize = 200;
/// The most characters of the errors in all.
const CHARS: usize = 1200;
/// The other files a server is asked about, at most.
const USERS: usize = 4;
/// How long the code index may take to say who uses what changed.
const INDEX: Duration = Duration::from_millis(200);

pub(crate) async fn feedback(
    ctx: &Context,
    real: &Path,
    shown: &str,
    after: &str,
    before: Option<&str>,
) -> Option<String> {
    let until = Instant::now() + syntax::LIMIT;
    let parse = |limit| syntax::problems_in(ctx, real, shown, after, before, limit);
    let Some(d) = &ctx.diagnostics else { return parse(syntax::LIMIT).await };
    let users = match before {
        Some(b) if b != after => users_of(ctx, real, b, after).await,
        _ => vec![],
    };
    let change = Change { before, users: &users };
    let asked = tokio::time::timeout_at(until, d.checked(real, &change));
    tokio::pin!(asked);
    // A server that is slow to answer has a parser beside it, whose word is taken only if the server gives none.
    let (answer, parsed) = match tokio::time::timeout(ALONE, &mut asked).await {
        Ok(answer) => (answer, None),
        Err(_) => {
            let silent = |a: &Result<Answer, _>| matches!(a, Ok(Answer::Silent));
            beside(asked, parse(until.saturating_duration_since(Instant::now())), silent).await
        }
    };
    match answer {
        Ok(Answer::Silent) => match parsed {
            Some(p) => p,
            None => parse(until.saturating_duration_since(Instant::now())).await,
        },
        Ok(Answer::Lines(l)) => (!l.is_empty()).then(|| syntax::told(shown, &l)),
        Ok(Answer::Checked { file, others }) => told(ctx, shown, &file, &others, before, after),
        // A source that keeps to no limit of its own: the time is up.
        Err(_) => None,
    }
}

/// What `first` comes to, with `second` made beside it: waited for only where `needed` says so of the first.
async fn beside<A, B>(
    first: impl Future<Output = A>,
    second: impl Future<Output = B>,
    needed: impl Fn(&A) -> bool,
) -> (A, Option<B>) {
    tokio::pin!(first, second);
    let mut got = None;
    let a = loop {
        tokio::select! {
            biased;
            a = &mut first => break a,
            b = &mut second, if got.is_none() => got = Some(b),
        }
    };
    if got.is_none() && needed(&a) {
        got = Some(second.await);
    }
    (a, got)
}

/// For each line of `before` (from 1), the line it is on in `after`; none for one that was changed or taken out.
fn moved(before: &str, after: &str) -> Vec<Option<usize>> {
    let mut to = vec![None; before.lines().count() + 1];
    let diff = similar::TextDiff::configure().timeout(Duration::from_millis(100)).diff_lines(before, after);
    for op in diff.ops() {
        if let similar::DiffOp::Equal { old_index, new_index, len } = *op {
            for i in 0..len {
                if let Some(t) = to.get_mut(old_index + i) {
                    *t = Some(new_index + i + 1);
                }
            }
        }
    }
    to
}

/// The errors that were not there before, and how many of those there now were. An error is an old one when its
/// message was there on the same line, wherever that line moved to; or, where its line was itself changed, when the
/// message was on a line that was changed too.
pub(crate) fn fresh<'a>(errors: &'a Errors, before: &str, after: &str) -> (Vec<&'a Problem>, usize) {
    let Some(was) = &errors.was else { return (errors.now.iter().collect(), 0) };
    if was.is_empty() {
        return (errors.now.iter().collect(), 0);
    }
    let to = moved(before, after);
    let came: std::collections::HashSet<usize> = to.iter().flatten().copied().collect();
    let mut left: Vec<(&str, Option<usize>)> =
        was.iter().map(|p| (p.message.as_str(), to.get(p.line - 1).copied().flatten())).collect();
    let mut take = |p: &Problem, at: Option<usize>| {
        let found = left.iter().position(|(m, l)| *m == p.message && *l == at);
        found.map(|i| left.swap_remove(i)).is_some()
    };
    let new: Vec<&Problem> =
        errors.now.iter().filter(|p| !take(p, if came.contains(&p.line) { Some(p.line) } else { None })).collect();
    let old = errors.now.len() - new.len();
    (new, old)
}

fn line(name: &str, p: &Problem, hide: bool) -> String {
    let message = if hide { "(read_file asks for this file)".into() } else { one_line(&p.message) };
    format!("{name}:{}:{} {message}", p.line, p.col)
}

fn one_line(message: &str) -> String {
    message.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MESSAGE).collect()
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn told(
    ctx: &Context,
    shown: &str,
    file: &Errors,
    others: &[Errors],
    before: Option<&str>,
    after: &str,
) -> Option<String> {
    let (mut new, old) = fresh(file, before.unwrap_or_default(), after);
    new.sort();
    // The other files were not changed: their lines are where they were.
    let mut elsewhere: Vec<&Problem> = others.iter().flat_map(|e| unseen(e)).collect();
    elsewhere.sort();
    let mut out = String::new();
    if !new.is_empty() {
        out.push_str(&format!("Problems in {shown}:"));
        let mut given = 0;
        for p in new.iter().take(LINES) {
            let l = line(shown, p, false);
            if given > 0 && out.len() + l.len() > CHARS {
                break;
            }
            out.push('\n');
            out.push_str(&l);
            given += 1;
        }
        if given < new.len() {
            out.push_str(&format!("\n({} not shown)", count(new.len() - given, "more error")));
        }
        if file.was.is_none() && before.is_some() {
            out.push_str("\n(some may be older than this edit: they could not be compared in time)");
        }
    }
    if old > 0 {
        let head = if new.is_empty() { format!("No new errors in {shown}. ") } else { String::new() };
        let sep = if out.is_empty() { "" } else { "\n" };
        out.push_str(&format!("{sep}{head}({} not shown)", count(old, "older error")));
    }
    if !elsewhere.is_empty() {
        let sep = if out.is_empty() { "" } else { "\n" };
        out.push_str(&format!("{sep}New errors in files that use what changed:"));
        for p in elsewhere.iter().take(ELSEWHERE) {
            let name = ctx.workspace.display(&p.file);
            let hide = crate::text::holds_secrets(&name);
            out.push('\n');
            out.push_str(&line(&name, p, hide));
        }
        if elsewhere.len() > ELSEWHERE {
            out.push_str(&format!("\n({} there not shown)", count(elsewhere.len() - ELSEWHERE, "more error")));
        }
    }
    (!out.is_empty()).then_some(out)
}

/// The errors of a file that was not itself changed which it did not have before; none where that is not known.
fn unseen(e: &Errors) -> Vec<&Problem> {
    let Some(was) = &e.was else { return vec![] };
    let mut left: Vec<&Problem> = was.iter().collect();
    let old = |p: &&Problem| {
        left.iter().position(|w| w.message == p.message && w.line == p.line).map(|i| left.swap_remove(i)).is_some()
    };
    let mut old = old;
    e.now.iter().filter(|p| !old(p)).collect()
}

/// The names an edit changed for others: those declared before and not after, or declared another way; a type or a
/// module whose lines changed too (a field of it, say).
pub(crate) fn changed_names(path: &str, before: &str, after: &str) -> Vec<String> {
    let (was, is) = (declarations(path, before), declarations(path, after));
    let runs = |s: &Sym| matches!(s.kind, "function" | "method");
    // A type's own lines: what its methods do is theirs, and each is looked at by its declaration.
    let body = |text: &str, all: &[Sym], s: &Sym| {
        let inner: Vec<&Sym> = all.iter().filter(|m| runs(m) && m.line > s.line && m.end <= s.end).collect();
        let own = |n: usize| (s.line..=s.end).contains(&n) && !inner.iter().any(|m| (m.line..=m.end).contains(&n));
        let lines = text.lines().enumerate().filter(|(i, _)| own(i + 1));
        lines.map(|(_, l)| l.trim()).collect::<Vec<_>>().join("\n")
    };
    let holds = |s: &Sym| matches!(s.kind, "class" | "struct" | "enum" | "interface" | "type");
    let mut out: Vec<String> = Vec::new();
    for s in &was {
        let same = is.iter().any(|n| {
            n.qualified == s.qualified
                && n.kind == s.kind
                && n.signature == s.signature
                && (!holds(s) || body(before, &was, s) == body(after, &is, n))
        });
        if !same && s.kind != "heading" && s.name.chars().count() >= 3 && !out.contains(&s.name) {
            out.push(s.name.clone());
        }
    }
    out
}

/// The files that use what an edit changed, as the code index has them now: a few, code before tests.
async fn users_of(ctx: &Context, real: &Path, before: &str, after: &str) -> Vec<PathBuf> {
    let names = changed_names(&real.to_string_lossy(), before, after);
    if names.is_empty() || names.len() > 8 {
        // A file rewritten: who uses each of its names is not asked.
        return vec![];
    }
    let Ok(Ok(ix)) = tokio::time::timeout(INDEX, index::index(ctx)).await else { return vec![] };
    let (root, lang) = (ix.root().to_path_buf(), lang_of(real));
    let mut out: Vec<PathBuf> = Vec::new();
    for name in names {
        for rel in ix.with(|files| index::users(files, &name)) {
            let Ok(full) = ctx.workspace.resolve(&root.join(rel).to_string_lossy()) else { continue };
            if full != real && lang_of(&full) == lang && !out.contains(&full) {
                out.push(full);
            }
            if out.len() == USERS {
                return out;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::code_nav::Severity;
    use crate::diagnostics::Diagnostics;
    use crate::testing::context;

    fn bad(file: &Path, line: usize, message: &str) -> Problem {
        Problem { file: file.to_path_buf(), line, col: 1, severity: Severity::Error, message: message.into() }
    }

    /// A source that answers as told after a while.
    #[derive(Debug)]
    struct Says(Answer, Duration);

    #[async_trait::async_trait]
    impl Diagnostics for Says {
        async fn after_write(&self, _path: &Path) -> Option<String> {
            None
        }
        async fn checked(&self, _path: &Path, _change: &Change<'_>) -> Answer {
            tokio::time::sleep(self.1).await;
            self.0.clone()
        }
    }

    #[test]
    fn an_older_error_is_known_by_its_message_on_the_line_it_moved_to() {
        let f = Path::new("a.rs");
        let (before, after) = ("one\ntwo\nthree\n", "zero\none\nTWO\nthree\n");
        let errors = Errors {
            was: Some(vec![bad(f, 1, "A"), bad(f, 2, "B"), bad(f, 3, "C")]),
            // A moved with its line; B's line was changed and it is there still; C is gone; D is new; a second A on a
            // line that has not had it is new too.
            now: vec![bad(f, 2, "A"), bad(f, 3, "B"), bad(f, 4, "D"), bad(f, 1, "A")],
        };
        let (new, old) = fresh(&errors, before, after);
        assert_eq!(new.iter().map(|p| (p.line, p.message.as_str())).collect::<Vec<_>>(), [(4, "D"), (1, "A")]);
        assert_eq!(old, 2);
        // The same line alone does not make it the same error.
        let other = Errors { was: Some(vec![bad(f, 1, "A")]), now: vec![bad(f, 1, "B")] };
        assert_eq!(fresh(&other, "x\n", "x\n").0.len(), 1);
        // Said twice now and once before: one of them is new.
        let twice = Errors { was: Some(vec![bad(f, 1, "A")]), now: vec![bad(f, 1, "A"), bad(f, 1, "A")] };
        assert_eq!((fresh(&twice, "x\n", "x\n").0.len(), fresh(&twice, "x\n", "x\n").1), (1, 1));
    }

    #[tokio::test]
    async fn new_errors_are_listed_older_ones_counted_and_other_files_named() {
        let (_d, mut ctx) = context();
        let root = ctx.workspace.root().to_path_buf();
        let (a, b) = (root.join("a.rs"), root.join("b.rs"));
        let file = Errors {
            was: Some(vec![bad(&a, 1, "old one"), bad(&a, 1, "old two")]),
            now: vec![bad(&a, 1, "old one"), bad(&a, 1, "old two"), bad(&a, 2, "no such\n  name")],
        };
        let others = vec![Errors {
            was: Some(vec![bad(&b, 9, "older there")]),
            now: (1..=7).map(|n| bad(&b, n, "gone")).chain([bad(&b, 9, "older there")]).collect(),
        }];
        let say = |file: Errors, others| Arc::new(Says(Answer::Checked { file, others }, Duration::ZERO));
        ctx.diagnostics = Some(say(file.clone(), others.clone()));
        let said = feedback(&ctx, &a, "a.rs", "x\ny\n", Some("x\n")).await.expect("said");
        assert!(
            said.starts_with(
                "Problems in a.rs:\na.rs:2:1 no such name\n(2 older errors not shown)\nNew errors in files that use what changed:\nb.rs:1:1 gone\n"
            ),
            "{said}"
        );
        assert_eq!(said.matches("b.rs:").count(), 5, "{said}");
        assert!(said.ends_with("(2 more errors there not shown)") && !said.contains("older there"), "{said}");
        // Nothing new: only the count. Nothing at all: nothing is said.
        let same = Errors { now: vec![bad(&a, 1, "old")], was: Some(vec![bad(&a, 1, "old")]) };
        ctx.diagnostics = Some(say(same, vec![]));
        let said = feedback(&ctx, &a, "a.rs", "x\n", Some("x\n")).await;
        assert_eq!(said.as_deref(), Some("No new errors in a.rs. (1 older error not shown)"));
        ctx.diagnostics = Some(say(Errors::default(), vec![]));
        assert_eq!(feedback(&ctx, &a, "a.rs", "fn x(", Some("fn x() {}")).await, None, "no errors: no parser is asked");
        // What was there before is not known: it is said so.
        ctx.diagnostics = Some(say(Errors { now: vec![bad(&a, 1, "e")], was: None }, vec![]));
        let said = feedback(&ctx, &a, "a.rs", "x\n", Some("y\n")).await.expect("said");
        assert!(said.contains("some may be older"), "{said}");
    }

    #[tokio::test]
    async fn no_answer_leaves_it_to_the_parser_and_two_seconds_are_the_most() {
        let (_d, mut ctx) = context();
        let real = ctx.workspace.root().join("a.json");
        for late in [Duration::ZERO, Duration::from_millis(900)] {
            ctx.diagnostics = Some(Arc::new(Says(Answer::Silent, late)));
            let t = std::time::Instant::now();
            let said = feedback(&ctx, &real, "a.json", "{", None).await.expect("the parser's");
            assert!(said.starts_with("Problems in a.json:\nline 1"), "{said}");
            assert!(t.elapsed() < Duration::from_secs(4));
            assert_eq!(feedback(&ctx, &real, "a.json", "{", Some("[")).await, None, "it did not parse before");
        }
        ctx.diagnostics = Some(Arc::new(Says(Answer::Silent, Duration::from_secs(60))));
        let t = std::time::Instant::now();
        assert_eq!(feedback(&ctx, &real, "a.json", "{", None).await, None);
        assert!(t.elapsed() >= Duration::from_millis(1900) && t.elapsed() < Duration::from_secs(6));
    }

    #[tokio::test]
    async fn an_answer_that_came_does_not_wait_for_the_parser_beside_it() {
        let after = async |ms: u64, what: &'static str| {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            what
        };
        let t = std::time::Instant::now();
        let silent = |a: &&str| *a == "silent";
        assert_eq!(beside(after(10, "said"), after(30_000, "parsed"), silent).await, ("said", None));
        assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
        assert_eq!(beside(after(10, "silent"), after(60, "parsed"), silent).await, ("silent", Some("parsed")));
        assert_eq!(beside(after(60, "silent"), after(10, "parsed"), silent).await, ("silent", Some("parsed")));
    }

    #[test]
    fn what_changed_for_others_is_a_name_gone_or_declared_another_way() {
        let before = "pub fn walk(a: u8) {}\npub fn stay() {\n    1;\n}\npub struct Car {\n    wheels: u8,\n}\n";
        let after = "pub fn walk(a: u8, b: u8) {}\npub fn stay() {\n    2;\n}\npub struct Car {\n    doors: u8,\n}\n";
        let names = changed_names("a.rs", before, after);
        assert!(names.contains(&"walk".to_string()) && names.contains(&"Car".to_string()), "{names:?}");
        assert!(!names.contains(&"stay".to_string()), "a body is the function's own: {names:?}");
        assert!(changed_names("a.rs", before, before).is_empty());
    }

    #[tokio::test]
    async fn the_files_that_use_a_changed_name_are_found_in_the_index() {
        let (d, mut ctx) = context();
        let put = |n: &str, t: &str| std::fs::write(d.path().join(n), t).expect("write");
        put("a.rs", "pub fn walk() {}\n");
        put("b.rs", "fn b() { walk() }\n");
        put("c.rs", "fn c() {}\n");
        put("d.md", "walk\n");
        let ix = Arc::new(crate::code_index::CodeIndex::new(ctx.workspace.root(), None));
        ix.sync(None);
        ctx.index = Some(ix);
        let real = ctx.workspace.root().join("a.rs");
        let users = users_of(&ctx, &real, "pub fn walk() {}\n", "pub fn walks() {}\n").await;
        assert_eq!(users, [ctx.workspace.root().join("b.rs")]);
    }
}
