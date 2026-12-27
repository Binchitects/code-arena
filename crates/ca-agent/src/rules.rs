//! A project's rules, `.code-arena/rules/**/*.md`, and the person's own (`rules/` in the config folder, beside their
//! `ARENA.md`). A file whose front matter has `paths:` is read by the model only once a file that matches is read or
//! changed (`ca_tools::rules`); one without is always read, as the instruction files are.
//!
//! They are held to what the project's instruction files are: text the model reads, never run. A link that leads out of
//! the project is not followed. All together they take the share of the window the instruction files have.

use std::path::{Path, PathBuf};

use ca_tools::rules::{Rule, Rules, below};

use crate::instructions::{self, Instruction, MOST_CHARS};
use crate::library::front_matter;

/// The most rule files read of one folder, how deep it is looked into, and the most bytes of one file.
const MOST_FILES: usize = 200;
const DEEPEST: usize = 8;
const MOST_BYTES: u64 = 200_000;

/// What the rules by path may take in a window with no limit on its instructions, in characters.
const WIDE_CHARS: usize = 36_000;

/// The rules found, and what is wrong with any.
#[derive(Debug, Clone, Default)]
pub struct Found {
    /// Those every request holds.
    pub always: Vec<Instruction>,
    pub by_path: Rules,
    pub problems: Vec<(PathBuf, String)>,
}

/// The folder of the project's rules, and of the person's.
fn folders(root: &Path, config_dir: &Path) -> [(PathBuf, bool); 2] {
    [(config_dir.join("rules"), false), (root.join(".code-arena").join("rules"), true)]
}

/// The Markdown files under one folder of rules.
struct Walk<'a> {
    /// Where its folders must be (none: anywhere), and those that are not.
    within: Option<&'a Path>,
    outside: Vec<PathBuf>,
    /// The folders looked into, as they really are: a link back to one of them ends there.
    seen: Vec<PathBuf>,
    files: Vec<PathBuf>,
}

/// The files under `dir`, in the order of their names. A folder that leads out of `within` is not looked into.
fn md_under(dir: &Path, depth: usize, w: &mut Walk<'_>) {
    let Ok(real) = std::fs::canonicalize(dir) else { return };
    if w.within.is_some_and(|root| !real.starts_with(root)) {
        w.outside.push(dir.to_path_buf());
        return;
    }
    if w.seen.contains(&real) {
        return;
    }
    w.seen.push(real);
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if w.files.len() >= MOST_FILES {
            return;
        }
        if p.is_dir() {
            if depth < DEEPEST {
                md_under(&p, depth + 1, w);
            }
        } else if p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("md")) {
            w.files.push(p);
        }
    }
}

/// The patterns of a `paths:` value: parted at its commas, but not at those within `{a,b}`.
fn globs_of(value: &str) -> Vec<String> {
    let (mut out, mut one, mut deep) = (Vec::new(), String::new(), 0usize);
    for c in value.chars() {
        match c {
            '{' => deep += 1,
            '}' => deep = deep.saturating_sub(1),
            ',' if deep == 0 => {
                out.push(std::mem::take(&mut one));
                continue;
            }
            _ => {}
        }
        one.push(c);
    }
    out.push(one);
    out.iter().map(|g| g.trim().trim_matches(['"', '\'']).trim().to_string()).filter(|g| !g.is_empty()).collect()
}

/// The rules of the project at `root` and the person's own, fitted to `window` (tokens).
pub fn load(root: &Path, config_dir: &Path, window: u64) -> Found {
    let mut found = Found::default();
    let real_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut read: Vec<PathBuf> = Vec::new();
    for (dir, projects) in folders(root, config_dir) {
        let within = projects.then_some(real_root.as_path());
        let mut walk = Walk { within, outside: vec![], seen: vec![], files: vec![] };
        md_under(&dir, 0, &mut walk);
        let outside = |p: PathBuf| (p, "a link out of the project: it is not followed".to_string());
        found.problems.extend(walk.outside.into_iter().map(outside));
        for file in walk.files {
            let Ok(real) = std::fs::canonicalize(&file) else { continue };
            if projects && !real.starts_with(&real_root) {
                found.problems.push(outside(file));
                continue;
            }
            // Reached twice, by a link beside it.
            if read.contains(&real) {
                continue;
            }
            if std::fs::metadata(&real).map_or(0, |m| m.len()) > MOST_BYTES {
                found.problems.push((file, format!("larger than {MOST_BYTES} bytes: it is not read")));
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&real) else {
                found.problems.push((file, "it cannot be read as text".into()));
                continue;
            };
            read.push(real);
            let (fm, body) = front_matter(&text.replace("\r\n", "\n"));
            let body = instructions::strip_comments(&body).trim().to_string();
            if body.is_empty() {
                found.problems.push((file, "no words after the front matter: it says nothing".into()));
                continue;
            }
            let total = body.chars().count();
            let text: String = body.chars().take(MOST_CHARS).collect();
            let Some(paths) = fm.get("paths") else {
                found.always.push(Instruction { path: file, text, more: total.saturating_sub(MOST_CHARS) });
                continue;
            };
            let shown = match below(root, &file).filter(|_| projects) {
                Some(rel) => rel,
                None => file.to_string_lossy().replace('\\', "/"),
            };
            let (rule, bad) = Rule::new(shown, text, globs_of(paths));
            if rule.is_none() {
                found
                    .problems
                    .push((file.clone(), "`paths:` has no pattern that can be read: it is never said".into()));
            }
            found.problems.extend(bad.into_iter().map(|b| (file.clone(), b)));
            found.by_path.list.extend(rule);
        }
    }
    found.fitted(window)
}

impl Found {
    /// The rules, read whole, as they are read in a window of `window` tokens. Together they keep to one share: those
    /// by path have at least a quarter of it.
    pub fn fitted(&self, window: u64) -> Found {
        let mut found = self.clone();
        let share = instructions::budget(window);
        if let Some(all) = share {
            let most = if found.by_path.list.is_empty() { all } else { all - all / 4 };
            instructions::fit_in(&mut found.always, most);
        }
        let taken: usize = found.always.iter().map(|i| i.text.chars().count()).sum();
        found.by_path.most = share.map_or(WIDE_CHARS, |all| all.saturating_sub(taken));
        found.by_path.always =
            found.always.iter().map(|i| (i.path.display().to_string(), i.text.chars().count())).collect();
        found
    }
}

/// The rules for `/context`: what every request holds, and those by path with their patterns and whether the
/// conversation holds them now. Empty when there are none.
pub fn lines(rules: &Rules, history: &[ca_llm::Message]) -> Vec<String> {
    let always = rules.always.iter().map(|(file, n)| format!("{file}: always read ({n} characters)"));
    let by_path = rules.list.iter().map(|r| {
        let now = if is_said(history, &format!("<rule from=\"{}\"", r.shown)) { "read now" } else { "not read yet" };
        format!("{}: for {}, {now}", r.shown, r.globs.join(", "))
    });
    always.chain(by_path).collect()
}

/// Whether the conversation holds the rule that begins with `marker`: a tool's result brought it in, or a message
/// that named a file. A result condensed since, or a message cut, does not count: it may have kept the rule's first
/// line and lost the rest.
pub(crate) fn is_said(history: &[ca_llm::Message], marker: &str) -> bool {
    history.iter().any(|m| match m.role {
        ca_llm::Role::Tool => m.content.contains(marker) && !m.content.starts_with(crate::context::SUMMARISED),
        ca_llm::Role::User => m.content.split_once(marker).is_some_and(|(_, rest)| rest.contains("</rule>")),
        _ => false,
    })
}

/// The rules in `doctor`'s report: each named, with what is broken in it and whether any file matches it.
pub fn check(root: &Path, config_dir: &Path, r: &mut crate::validate::Report) -> Vec<Instruction> {
    use crate::validate::{Finding, Level};
    let found = load(root, config_dir, u64::MAX);
    r.rules = found.always.iter().map(|i| format!("{} (always read)", i.path.display())).collect();
    r.rules.extend(found.by_path.list.iter().map(|k| format!("{} (for {})", k.shown, k.globs.join(", "))));
    for (path, what) in found.problems {
        r.findings.push(Finding { level: Level::Error, path, what });
    }
    for rule in found.by_path.unmatched(root) {
        r.findings.push(Finding {
            level: Level::Warning,
            path: PathBuf::from(&rule.shown),
            what: format!("no file here matches its `paths:` ({}): it is never said", rule.globs.join(", ")),
        });
    }
    found.always
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    }

    #[test]
    fn a_rule_without_paths_is_always_read_and_one_with_them_waits_for_a_file() {
        let d = tempfile::tempdir().expect("temp");
        let (root, config) = (d.path().join("repo"), d.path().join("config"));
        write(&root, ".code-arena/rules/all.md", "Say what you ran.\n<!-- a note to us -->\n");
        write(
            &root,
            ".code-arena/rules/web/api.md",
            "---\r\npaths:\r\n  - \"src/**/*.{ts,tsx}\"\r\n  - docs/\r\n---\r\nCheck the token.\r\n",
        );
        write(&root, ".code-arena/rules/inline.md", "---\npaths: [\"a/*.rs\", b/*.rs]\n---\nTwo.\n");
        write(&root, ".code-arena/rules/notes.txt", "not a rule");
        write(&config, "rules/mine.md", "Be brief.");
        let f = load(&root, &config, 200_000);
        assert!(f.problems.is_empty(), "{:?}", f.problems);
        assert_eq!(f.always.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(), ["Be brief.", "Say what you ran."]);
        let by: Vec<(&str, Vec<&str>)> =
            f.by_path.list.iter().map(|r| (r.shown.as_str(), r.globs.iter().map(String::as_str).collect())).collect();
        assert_eq!(
            by,
            [
                (".code-arena/rules/inline.md", vec!["a/*.rs", "b/*.rs"]),
                (".code-arena/rules/web/api.md", vec!["src/**/*.{ts,tsx}", "docs/"])
            ]
        );
        assert_eq!(f.by_path.list[1].text, "Check the token.");
    }

    #[test]
    fn all_of_them_keep_to_the_share_of_a_small_window() {
        let d = tempfile::tempdir().expect("temp");
        let (root, config) = (d.path().join("repo"), d.path().join("config"));
        write(&root, ".code-arena/rules/long.md", &"A line of it.\n".repeat(1_000));
        write(&root, ".code-arena/rules/api.md", "---\npaths: src/**\n---\nCheck the token.");
        let f = load(&root, &config, 16_384);
        let all = instructions::budget(16_384).expect("a share");
        let taken = f.always[0].text.chars().count();
        assert!(f.always[0].more > 0 && taken + f.by_path.most <= all && f.by_path.most >= all / 4, "{taken} of {all}");
    }

    #[test]
    fn what_is_broken_and_what_matches_nothing_is_reported() {
        let d = tempfile::tempdir().expect("temp");
        let root = d.path().join("repo");
        write(&root, "src/a.rs", "");
        write(&root, ".code-arena/rules/good.md", "---\npaths: src/*.rs\n---\nGood.");
        write(&root, ".code-arena/rules/gone.md", "---\npaths: lib/**\n---\nGone.");
        write(&root, ".code-arena/rules/bad.md", "---\npaths: \"src/[\"\n---\nBad.");
        write(&root, ".code-arena/rules/empty.md", "---\npaths: src/**\n---\n");
        let mut r = crate::validate::Report::default();
        check(&root, &d.path().join("config"), &mut r);
        let text = r.text().replace('\\', "/");
        assert!(text.contains("rules: ") && text.contains(".code-arena/rules/good.md (for src/*.rs)"), "{text}");
        assert!(text.contains("gone.md: no file here matches"), "{text}");
        assert!(text.contains("bad.md: src/[ is not a glob") && text.contains("empty.md: no words"), "{text}");
        assert!(!text.contains("good.md: "), "{text}");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_project_is_not_followed_and_one_within_it_is() {
        let d = tempfile::tempdir().expect("temp");
        let (root, config) = (d.path().join("repo"), d.path().join("config"));
        write(d.path(), "outside/secret.md", "OUTSIDE");
        write(&root, "shared/team.md", "Within.");
        std::fs::create_dir_all(root.join(".code-arena/rules")).expect("mkdir");
        let link = |to: PathBuf, name: &str| {
            std::os::unix::fs::symlink(to, root.join(".code-arena/rules").join(name)).expect("link");
        };
        link(d.path().join("outside/secret.md"), "file.md");
        link(d.path().join("outside"), "folder");
        link(root.join("shared"), "team");
        // A folder that holds itself ends.
        link(root.join(".code-arena/rules"), "again");
        let f = load(&root, &config, 200_000);
        assert_eq!(f.always.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(), ["Within."]);
        // The folder itself is named, not what is in it: it is not looked into.
        let mut out: Vec<_> = f.problems.iter().filter(|(_, w)| w.contains("out of the project")).collect();
        out.sort();
        let names: Vec<_> = out.iter().filter_map(|(p, _)| p.file_name()).collect();
        assert_eq!(names, ["file.md", "folder"], "{:?}", f.problems);
        // Nor is it when the rules' own folder is such a link.
        std::fs::remove_dir_all(root.join(".code-arena/rules")).expect("remove");
        std::os::unix::fs::symlink(d.path().join("outside"), root.join(".code-arena/rules")).expect("link");
        let f = load(&root, &config, 200_000);
        assert!(f.always.is_empty() && f.problems[0].0.ends_with("rules"), "{:?}", f.problems);
    }

    #[test]
    fn a_rule_in_a_condensed_result_counts_as_not_said() {
        let marker = "<rule from=\"api.md\"";
        let rule: String = (0..40).map(|n| format!("Line {n} of the rule.\n")).collect();
        let whole = format!("one\n\n{marker} for=\"src/**\">\n{rule}</rule>");
        assert!(is_said(&[ca_llm::Message::tool("c1", whole.clone())], marker));
        let condensed = crate::context::condensed(&whole, None, false);
        assert!(condensed.contains(marker) && !condensed.contains("Line 20"), "its start is kept: {condensed}");
        assert!(!is_said(&[ca_llm::Message::tool("c1", condensed)], marker));
    }
}
