//! What a reviewer is told beside the changes: facts read from the changes, the folder and the code index, without
//! running anything, and the project's own rules for reviews (`REVIEW.md`).
//!
//! The facts are at most [`MOST`] characters: the tests the changes take away or skip, the public names they change
//! with the docs that mention those, the files that use such a name and were not touched, and the changed lines no
//! test ran, where a coverage run left word of it. What is not known is not said.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, UNIX_EPOCH};

use ca_tools::Context;
use ca_tools::code_index::{CodeIndex, is_test, tools};
use ca_tools::docs_check::{self, Change, FileChange};
use regex::Regex;
use serde::Deserialize;

/// The most the facts are, in characters.
pub const MOST: usize = 600;
/// The most of `REVIEW.md` that is given, in characters.
pub const MOST_RULES: usize = 4_000;
/// The project's own rules for reviews, in its root.
pub const RULES: &str = "REVIEW.md";
/// How long the docs are looked through at most: a review does not wait for more.
const LOOK: Duration = Duration::from_secs(3);

/// What the facts are read from.
#[derive(Clone, Copy)]
pub struct Look<'a> {
    /// The project's root.
    pub root: &'a Path,
    /// The folder the diff's paths are relative to, from the root (empty: the root).
    pub below: &'a str,
    pub diff: &'a str,
    pub index: Option<&'a CodeIndex>,
    /// Where a coverage run keeps what it found for this folder.
    pub coverage: Option<&'a Path>,
    /// The folder holds the changes. Not for a request that is not checked out, whose docs and tests are its own.
    pub here: bool,
}

/// The coverage file of a folder: of the same name as its index, in the data folder's `coverage`.
pub fn coverage_file(index: &CodeIndex) -> Option<PathBuf> {
    let file = index.file()?;
    Some(file.parent()?.parent()?.join("coverage").join(file.file_name()?))
}

/// The facts and the rules for a review of changes in a session's folder, whose paths are relative to `dir`.
pub async fn of_folder(ctx: &Context, dir: &Path, diff: &str) -> (String, String) {
    let (root, dir, diff) = (ctx.workspace.root().to_path_buf(), dir.to_path_buf(), diff.to_string());
    let index = ctx.index.clone().filter(|i| !i.is_off());
    let read = tokio::task::spawn_blocking(move || {
        let below = ca_workspace::name_below(&root, &dir).unwrap_or_default();
        let coverage = index.as_deref().and_then(coverage_file);
        let look = Look {
            root: &root,
            below: &below,
            diff: &diff,
            index: index.as_deref(),
            coverage: coverage.as_deref(),
            here: true,
        };
        (facts(&look), rules(&root))
    });
    read.await.unwrap_or_default()
}

/// The project's own rules, cut to [`MOST_RULES`]; empty where it has none.
pub fn rules(root: &Path) -> String {
    let file = root.join(RULES);
    // A link may lead out of the project.
    if !file.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return String::new();
    }
    std::fs::read(file).map(|b| cut_rules(&String::from_utf8_lossy(&b))).unwrap_or_default()
}

/// `REVIEW.md`'s text as it is given: cut on a line's end, and said to be.
pub fn cut_rules(text: &str) -> String {
    let text = text.trim();
    let Some((at, _)) = text.char_indices().nth(MOST_RULES) else { return text.to_string() };
    const MORE: &str = "\n(REVIEW.md goes on: only its start is given.)";
    let room = text.char_indices().nth(MOST_RULES - MORE.len()).map_or(at, |(i, _)| i);
    let end = text[..room].rfind('\n').unwrap_or(room);
    format!("{}{MORE}", text[..end].trim_end())
}

/// One file of a diff.
#[derive(Default)]
struct Changed {
    path: String,
    /// Its lines with their signs, a hunk's head as `@`.
    lines: Vec<(char, String)>,
    /// The lines it adds, by their number in the new file.
    added: Vec<usize>,
}

fn files_of(diff: &str, below: &str) -> Vec<Changed> {
    let mut out: Vec<Changed> = Vec::new();
    let mut at: Option<usize> = None;
    let mut before = String::new();
    for l in diff.lines() {
        if l.starts_with("diff --git ") {
            at = None;
            before.clear();
            out.push(Changed::default());
            continue;
        }
        let Some(f) = out.last_mut() else { continue };
        if at.is_none() {
            let named = |mark: &str, side: &str| {
                let p = l.strip_prefix(mark)?.trim_end_matches('\t').trim_matches('"');
                p.strip_prefix(side).map(|p| if below.is_empty() { p.to_string() } else { format!("{below}/{p}") })
            };
            if let Some(p) = named("--- ", "a/") {
                before = p.clone();
                f.path = p;
                continue;
            }
            if let Some(p) = named("+++ ", "b/") {
                f.path = p;
                continue;
            }
        }
        if let Some(h) = l.strip_prefix("@@ ") {
            let start = h.split('+').nth(1).and_then(|s| s.split([',', ' ']).next()).and_then(|n| n.parse().ok());
            at = start;
            f.lines.push(('@', String::new()));
            continue;
        }
        let Some(n) = at.as_mut() else { continue };
        let mut c = l.chars();
        let sign = c.next().unwrap_or(' ');
        match sign {
            '+' => {
                f.added.push(*n);
                *n += 1;
            }
            '-' | '\\' => {}
            _ => *n += 1,
        }
        if sign != '\\' {
            f.lines.push((sign, c.as_str().to_string()));
        }
    }
    out.retain(|f| !f.path.is_empty());
    out
}

/// The parts of the files a diff shows, before it and after it: enough to compare their declarations.
fn sides(files: &[Changed]) -> Vec<FileChange> {
    let side = |f: &Changed, not: char| -> String {
        let of = f.lines.iter().filter(|(s, _)| *s != not);
        // A hunk's head stands for the lines left out.
        of.fold(String::new(), |t, (s, l)| t + if *s == '@' { docs_check::LEFT_OUT } else { l } + "\n")
    };
    files
        .iter()
        .map(|f| FileChange { path: f.path.clone(), before: Some(side(f, '+')), after: Some(side(f, '-')) })
        .collect()
}

/// The tests a diff takes away, and those it skips.
fn tests(files: &[Changed]) -> (Vec<String>, Vec<String>) {
    static NAMED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"^\s*(?:(?:async\s+)?def\s+(test_\w+)|func\s+(Test\w+)\s*\(|(?:it|test)(?:\.\w+)*\s*\(\s*["'`]([^"'`]+)|(?:pub\s+)?(?:async\s+)?fn\s+(\w+)|(?:public\s+)?(?:async\s+)?(?:void|Task)\s+(\w+)\s*\()"#,
        )
        .expect("a pattern")
    });
    static MARKED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^\s*(?:#\[(?:\w+::)*test\b|#\[rstest|@(?:Parameterized)?Test\b|\[(?:Fact|Theory|Test|TestMethod)\b)",
        )
        .expect("a pattern")
    });
    static SKIPPED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"^\s*(?:#\[ignore\b|@(?:pytest\.mark\.(?:skip|xfail)|unittest\.skip|Disabled|Ignore)\b|(?:it|test|describe)\.(?:skip|todo)\s*\(|x(?:it|describe|test)\s*\(|t\.Skip(?:f|Now)?\s*\(|pytest\.skip\s*\(|\[Ignore\b)"#,
        )
        .expect("a pattern")
    });
    // The tests of one side: by their names, those a mark makes tests only right under one.
    let of = |f: &Changed, sign: char| -> Vec<String> {
        let mut marked = false;
        let mut out = Vec::new();
        for (s, l) in &f.lines {
            if *s == '@' {
                marked = false;
            }
            if *s != sign && *s != ' ' {
                continue;
            }
            if MARKED.is_match(l) {
                marked = true;
                continue;
            }
            let Some(c) = NAMED.captures(l) else {
                let t = l.trim_start();
                if !(t.starts_with("#[") || t.starts_with('@') || t.starts_with('[') || t.starts_with("//")) {
                    marked = false;
                }
                continue;
            };
            let by_name = c.get(1).or(c.get(2)).or(c.get(3));
            let name = by_name.or_else(|| c.get(4).or(c.get(5)).filter(|_| marked));
            marked = false;
            if let Some(n) = name.filter(|_| *s == sign) {
                out.push(n.as_str().to_string());
            }
        }
        out
    };
    let now: BTreeSet<String> = files.iter().flat_map(|f| of(f, '+')).collect();
    let mut gone = Vec::new();
    let mut skipped = Vec::new();
    for f in files {
        gone.extend(of(f, '-').into_iter().filter(|t| !now.contains(t)).map(|t| format!("{t} ({})", f.path)));
        let taken: BTreeSet<&str> = f.lines.iter().filter(|(s, _)| *s == '-').map(|(_, l)| l.trim()).collect();
        let new = f.lines.iter().filter(|(s, l)| *s == '+' && SKIPPED.is_match(l) && !taken.contains(l.trim())).count();
        if new > 0 {
            skipped.push(if new == 1 { f.path.clone() } else { format!("{} ({new})", f.path) });
        }
    }
    (gone, skipped)
}

/// What a coverage run leaves: when it ended, and each file's lines no test ran.
#[derive(Deserialize)]
struct Coverage {
    at: u64,
    gaps: BTreeMap<String, Vec<(usize, usize)>>,
}

/// The changed lines no test ran, by file; none where the coverage file is missing, broken or older than one of the
/// changed files.
fn untested(look: &Look<'_>, files: &[Changed]) -> Vec<String> {
    let read = || -> Option<Coverage> {
        serde_json::from_slice(&std::fs::read(look.coverage.filter(|_| look.here)?).ok()?).ok()
    };
    let Some(c) = read() else { return vec![] };
    let changed_at = |f: &Changed| {
        let m = std::fs::metadata(look.root.join(&f.path)).and_then(|m| m.modified()).ok()?;
        m.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
    };
    if files.iter().filter_map(changed_at).any(|m| m > c.at) {
        return vec![];
    }
    let mut out = Vec::new();
    for f in files {
        let Some(gaps) = c.gaps.get(&f.path) else { continue };
        let lines: Vec<usize> =
            f.added.iter().copied().filter(|n| gaps.iter().any(|(a, b)| a <= n && n <= b)).collect();
        let mut runs: Vec<(usize, usize)> = Vec::new();
        for n in lines {
            match runs.last_mut() {
                Some(r) if r.1 + 1 == n => r.1 = n,
                _ => runs.push((n, n)),
            }
        }
        if !runs.is_empty() {
            let of = |(a, b): &(usize, usize)| if a == b { a.to_string() } else { format!("{a}-{b}") };
            out.push(format!("{}:{}", f.path, runs.iter().map(of).collect::<Vec<_>>().join(",")));
        }
    }
    out
}

/// A list in at most `most` characters: what does not fit is counted.
fn list(items: &[String], most: usize) -> String {
    let mut out = String::new();
    for (i, item) in items.iter().enumerate() {
        let item: String = item.chars().filter(|c| !c.is_control()).take(90).collect();
        let more = format!(" and {} more", items.len() - i);
        if !out.is_empty() && out.chars().count() + item.chars().count() + 2 + more.len() > most {
            return out + &more;
        }
        if !out.is_empty() {
            out.push_str(", ");
        }
        out.push_str(&item);
    }
    out
}

/// The facts, a line for each kind, at most [`MOST`] characters; empty: nothing worth saying is known.
pub fn facts(look: &Look<'_>) -> String {
    let files = files_of(look.diff, look.below);
    let (gone, skipped) = tests(&files);
    let changes: Vec<Change> = docs_check::changes(&sides(&files)).into_iter().filter(|c| c.public).collect();
    let mut found: Vec<(&str, Vec<String>)> = vec![("Tests removed", gone), ("Tests skipped", skipped)];
    if !changes.is_empty() {
        let names = changes.iter().map(|c| format!("{} ({})", c.name, c.what.words())).collect();
        found.push(("Public names changed", names));
        let mut docs = docs_check::mentions_within(look.root, &changes, LOOK);
        if !look.here {
            // The request's own version of a page is not here to look at.
            docs.retain(|m| !files.iter().any(|f| f.path == m.file));
        }
        let docs = docs.iter().map(|m| format!("{}:{} ({})", m.file, m.line, m.name)).collect();
        found.push(("Docs that mention them", docs));
        if let Some(ix) = look.index {
            let mut users: BTreeSet<(bool, String)> = BTreeSet::new();
            let names =
                changes.iter().filter(|c| !matches!(c.what, docs_check::What::Flag | docs_check::What::Setting));
            ix.with(|all| {
                for c in names {
                    // A name declared elsewhere too is some other thing's as often as not.
                    let elsewhere =
                        tools::definitions(all, &c.name).iter().any(|(p, _)| !files.iter().any(|f| f.path == *p));
                    if !elsewhere {
                        users.extend(tools::users(all, &c.name).into_iter().map(|p| (is_test(&p), p)));
                    }
                }
            });
            let pages = |p: &str| p.ends_with(".md") || p.ends_with(".markdown");
            let users = users.into_iter().map(|(_, p)| p).filter(|p| !pages(p) && !files.iter().any(|f| f.path == *p));
            found.push(("Files that use them and were not touched", users.collect()));
        }
    }
    found.push(("Changed lines no test ran", untested(look, &files)));
    found.retain(|(_, items)| !items.is_empty());
    let Some(each) = MOST.checked_div(found.len()) else { return String::new() };
    let lines: Vec<String> = found
        .iter()
        .map(|(what, items)| format!("- {what}: {}", list(items, each.saturating_sub(what.len() + 5))))
        .collect();
    lines.join("\n").chars().take(MOST).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(root: &Path, path: &str, text: &str) {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    }

    fn look<'a>(root: &'a Path, diff: &'a str) -> Look<'a> {
        Look { root, below: "", diff, index: None, coverage: None, here: true }
    }

    const RENAMED: &str = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,3 +1,4 @@\n use x;\n-pub fn draw_page(x: u8) {\n+pub fn paint_page(x: u8) {\n+    x;\n }\n";

    #[test]
    fn names_docs_users_and_tests_are_told_within_the_limit() {
        let d = tempfile::tempdir().expect("temp");
        let r = d.path();
        put(r, "src/a.rs", "use x;\npub fn paint_page(x: u8) {\n    x;\n}\n");
        put(r, "src/b.rs", "fn b() {\n    draw_page(1);\n}\n");
        put(r, "docs/use.md", "Call `draw_page`.\n");
        let ix = CodeIndex::new(r, None);
        ix.sync(None);
        let diff = format!(
            "{RENAMED}diff --git a/tests/t.rs b/tests/t.rs\n--- a/tests/t.rs\n+++ b/tests/t.rs\n@@ -1,8 +1,6 @@\n-#[test]\n-fn it_draws() {{\n-}}\n-#[test]\n-fn kept() {{}}\n+#[test]\n+#[ignore]\n+fn kept() {{}}\n fn helper() {{}}\n"
        );
        let f = facts(&Look { index: Some(&ix), ..look(r, &diff) });
        assert_eq!(
            f,
            "- Tests removed: it_draws (tests/t.rs)\n- Tests skipped: tests/t.rs\n- Public names changed: draw_page (renamed to paint_page)\n- Docs that mention them: docs/use.md:1 (draw_page)\n- Files that use them and were not touched: src/b.rs"
        );
        // Many of each: cut, and what is left out counted.
        let mut many =
            String::from("diff --git a/src/m.py b/src/m.py\n--- a/src/m.py\n+++ b/src/m.py\n@@ -1,900 +0,0 @@\n");
        for i in 0..300 {
            many.push_str(&format!("-def a_public_name_{i}():\n-def test_number_{i}():\n"));
        }
        let f = facts(&look(r, &many));
        assert!(f.chars().count() <= MOST && f.contains("more"), "{} {f}", f.len());
        assert_eq!(f.lines().count(), 2, "{f}");
    }

    #[test]
    fn nothing_known_is_nothing_said() {
        let d = tempfile::tempdir().expect("temp");
        let diff = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1,2 @@\n fn a() {}\n+// more\n";
        assert_eq!(facts(&look(d.path(), diff)), "");
        assert_eq!(facts(&look(d.path(), "")), "");
    }

    #[test]
    fn a_declaration_a_hunk_cuts_off_has_not_changed_with_the_next_hunk() {
        let d = tempfile::tempdir().expect("temp");
        let diff = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,3 +1,3 @@\n-// one\n+// two\n \n pub fn draw_page(\n@@ -20,3 +20,3 @@\n     let a = 1;\n-    old(a);\n+    new(a);\n }\n";
        assert_eq!(facts(&look(d.path(), diff)), "");
    }

    #[test]
    fn tests_of_other_languages_are_told_and_a_moved_one_is_not_gone() {
        let of = |path: &str, lines: &str| {
            let d = format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -1,9 +1,9 @@\n{lines}");
            tests(&files_of(&d, ""))
        };
        assert_eq!(of("a_test.go", "-func TestX(t *testing.T) {\n+\tt.Skip(\"later\")\n").0, ["TestX (a_test.go)"]);
        assert_eq!(of("a_test.go", "+\tt.Skip(\"later\")\n").1, ["a_test.go"]);
        assert_eq!(of("a.test.ts", "-it(\"adds\", () => {\n+it.skip(\"takes\", () => {\n").0, ["adds (a.test.ts)"]);
        assert_eq!(of("t.py", "-def test_a():\n+def test_a():\n"), (vec![], vec![]));
        assert_eq!(of("A.java", " @Test\n-void adds() {\n").0, ["adds (A.java)"]);
        assert_eq!(of("a.rs", "-fn helper() {}\n").0, Vec::<String>::new());
        // One that is only skipped now is not gone.
        assert_eq!(of("a.test.ts", "-it(\"adds\", f)\n+it.skip(\"adds\", f)\n"), (vec![], vec!["a.test.ts".into()]));
    }

    #[test]
    fn coverage_is_used_only_when_it_is_newer_than_the_files() {
        let d = tempfile::tempdir().expect("temp");
        let r = d.path();
        put(r, "sub/src/a.rs", "use x;\npub fn paint_page(x: u8) {\n    x;\n}\n");
        let file = r.join("coverage/x.bin");
        let now = std::time::SystemTime::now().duration_since(UNIX_EPOCH).expect("time").as_secs();
        let of = |text: String| {
            put(r, "coverage/x.bin", &text);
            facts(&Look { below: "sub", coverage: Some(&file), ..look(r, RENAMED) })
        };
        let gaps = r#"{"sub/src/a.rs": [[3, 9]], "other.rs": [[1, 2]]}"#;
        let f = of(format!(r#"{{"at": {}, "gaps": {gaps}}}"#, now + 5));
        assert!(f.ends_with("- Changed lines no test ran: sub/src/a.rs:3"), "{f}");
        assert!(!of(format!(r#"{{"at": {}, "gaps": {gaps}}}"#, now - 500)).contains("no test ran"), "stale");
        assert!(!of("{broken".into()).contains("no test ran"));
        let ix = CodeIndex::new(r, Some(ca_tools::code_index::store_file(Path::new("data"), r)));
        let of_index = coverage_file(&ix).expect("a file");
        assert_eq!(of_index.parent(), Some(Path::new("data/coverage")));
        assert_eq!(of_index.file_name(), ix.file().and_then(Path::file_name));
    }

    #[test]
    fn the_projects_rules_are_cut_at_their_limit_and_a_missing_file_is_none() {
        let d = tempfile::tempdir().expect("temp");
        assert_eq!(rules(d.path()), "");
        put(d.path(), RULES, "\nEvery public function has a test.\n");
        assert_eq!(rules(d.path()), "Every public function has a test.");
        put(d.path(), RULES, &"é rule\n".repeat(2000));
        let r = rules(d.path());
        assert!(r.chars().count() <= MOST_RULES && r.ends_with("only its start is given.)"), "{}", r.chars().count());
    }
}
