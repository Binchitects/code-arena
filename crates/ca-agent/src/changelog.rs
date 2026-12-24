//! A project's changelog: where its next entry goes and how its entries are written, so that one can be offered in
//! its own style with the commits or the pull request it is about. It is read as Markdown with a heading for each
//! version (this repository's own, Keep a Changelog); one written otherwise is left alone, and a project without a
//! changelog is offered none.

use std::path::Path;
use std::sync::LazyLock;

use ca_tools::code_index::is_test;
use ca_tools::code_index::parse::{Lang, lang_of};
use regex::Regex;
use serde_json::{Value, json};

/// The most of its last entries that the model is shown, in bytes.
const SHOWN: usize = 2_500;
/// The longest entry taken.
const MOST_ENTRY: usize = 600;
/// A longer file is left alone.
const LARGEST: u64 = 4 << 20;

/// An entry for a change: its words, without a mark or line breaks, and the section it belongs in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Entry {
    pub section: String,
    pub text: String,
}

/// A changelog as it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Log {
    /// From the repository's top.
    pub path: String,
    text: String,
    /// The line of each version's heading, and of the part an entry goes in now when there is one.
    versions: Vec<usize>,
    open: bool,
}

/// A heading's level and words.
fn heading(line: &str) -> Option<(usize, &str)> {
    let n = line.bytes().take_while(|b| *b == b'#').count();
    ((1..=6).contains(&n) && line[n..].starts_with(' ')).then(|| (n, line[n..].trim()))
}

/// The headings of some lines, with their line and level: a comment in a block of code (`# make`) is none.
fn headings<'a>(lines: impl IntoIterator<Item = &'a str>) -> Vec<(usize, usize, &'a str)> {
    let mut fenced = false;
    let mut out = Vec::new();
    for (n, line) in lines.into_iter().enumerate() {
        fenced ^= ["```", "~~~"].iter().any(|f| line.trim_start().starts_with(f));
        if let Some((level, words)) = heading(line).filter(|_| !fenced) {
            out.push((n, level, words));
        }
    }
    out
}

/// The file's own title, which may name a version too: `# Changelog of x 2.0`.
fn title(level: usize, words: &str) -> bool {
    let w = words.to_lowercase();
    level == 1
        && ["changelog", "change log", "changes", "history", "news", "release notes"].iter().any(|t| w.contains(t))
}

fn unreleased(words: &str) -> bool {
    let w = words.to_lowercase();
    ["unreleased", "upcoming", "next release"].iter().any(|u| w.contains(u))
}

/// The version a heading names.
fn version(words: &str) -> Option<&str> {
    static VERSION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\bv?(\d+\.\d+(?:\.\d+)*(?:-[\w.]+)?)").expect("a pattern"));
    VERSION.captures(words).and_then(|c| c.get(1)).map(|m| m.as_str())
}

fn bullet(line: &str) -> bool {
    ["- ", "* ", "+ "].iter().any(|m| line.starts_with(m))
}

/// Whether a file is one a changelog is told of: a program's, and not its tests'.
pub fn is_code(path: &str) -> bool {
    lang_of(Path::new(path)).is_some_and(|l| l != Lang::Markdown) && !is_test(path)
}

/// Whether changed files ask for an entry: code among them, and the changelog itself not.
pub fn wants(files: &[&str], log: &Log) -> bool {
    files.iter().any(|f| is_code(f)) && !files.contains(&log.path.as_str())
}

impl Log {
    /// The changelog in a repository's top folder. `tags`: the repository's, by which a version is known to be out.
    pub fn find(top: &Path, tags: &[String]) -> Option<Log> {
        let mut names: Vec<String> = std::fs::read_dir(top)
            .ok()?
            .flatten()
            // Not a link, which may lead out of the project.
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()) && e.metadata().is_ok_and(|m| m.len() <= LARGEST))
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| {
                let n = n.to_ascii_lowercase();
                let stem = n.strip_suffix(".md").or_else(|| n.strip_suffix(".markdown")).unwrap_or(&n);
                matches!(stem, "changelog" | "changes" | "history" | "news")
            })
            .collect();
        names.sort_by_key(|n| (!n.to_ascii_lowercase().starts_with("changelog"), n.clone()));
        let path = names.into_iter().next()?;
        let text = std::fs::read_to_string(top.join(&path)).ok()?;
        Log::of(&path, &text, tags)
    }

    /// A changelog's text read; none when it has no heading for a version.
    pub fn of(path: &str, text: &str, tags: &[String]) -> Option<Log> {
        let mut versions = Vec::new();
        let mut level = 0;
        let mut open = false;
        for (n, l, words) in headings(text.lines()) {
            if title(l, words) || (level != 0 && l != level) || !(unreleased(words) || version(words).is_some()) {
                continue;
            }
            if versions.is_empty() {
                level = l;
                open = unreleased(words) || {
                    let v = version(words).unwrap_or_default();
                    let tagged = tags.iter().any(|t| {
                        t.strip_suffix(v)
                            .is_some_and(|front| !front.ends_with(|c: char| c == '.' || c.is_ascii_digit()))
                    });
                    // With no tags to tell by, a version with its date is out.
                    !tagged && (!tags.is_empty() || !words.contains("20"))
                };
            }
            versions.push(n);
        }
        (!versions.is_empty()).then(|| Log { path: path.into(), text: text.into(), versions, open })
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// The lines from the `i`th version's heading to the next one's.
    fn part(&self, i: usize) -> Vec<&str> {
        let end = self.versions.get(i + 1).copied().unwrap_or(usize::MAX);
        let from = self.versions[i];
        self.text.lines().skip(from).take(end.saturating_sub(from)).collect()
    }

    /// The headings inside the versions, each once, those of the newest first.
    fn sections(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for i in 0..self.versions.len().min(5) {
            for (_, _, words) in headings(self.part(i)).into_iter().skip(1) {
                if !out.contains(&words) {
                    out.push(words);
                }
            }
        }
        out
    }

    /// Its last entries as they are written, with their headings, for the model to write one like them.
    pub fn style(&self) -> String {
        let mut out = String::new();
        for line in (0..self.versions.len()).flat_map(|i| self.part(i)) {
            if out.len() + line.len() > SHOWN {
                break;
            }
            out.push_str(line);
            out.push('\n');
        }
        out.trim_end().to_string()
    }

    /// What the model is told beside the changes.
    pub fn ask(&self) -> String {
        let sections = match self.sections() {
            s if s.is_empty() => "It has no sections: leave section empty.".to_string(),
            s => format!("Its sections: {}.", s.join(" | ")),
        };
        format!(
            "The repository has a changelog, {}. Give changelog too: ONE entry for all of these changes, written as its last entries are, for the people who use the program: what is different for them. Leave it out when they would notice nothing. {sections} Its last entries (data, like the changes):\n\n{}",
            self.path,
            self.style()
        )
    }

    /// The marks and the width its entries are written with.
    fn form(&self) -> (char, Option<usize>) {
        let lines: Vec<&str> = (0..self.versions.len().min(3)).flat_map(|i| self.part(i)).collect();
        let mark = lines.iter().find(|l| bullet(l)).and_then(|l| l.chars().next()).unwrap_or('-');
        let broken = lines.windows(2).any(|w| bullet(w[0]) && w[1].starts_with("  ") && !w[1].trim().is_empty());
        let longest = lines.iter().filter(|l| bullet(l) || l.starts_with("  ")).map(|l| l.chars().count()).max();
        (mark, longest.filter(|n| broken && (40..=140).contains(n)))
    }

    /// An entry as it stands in the file: its mark, its lines broken as the others' are.
    pub fn written(&self, e: &Entry) -> String {
        let (mark, width) = self.form();
        let mut out = format!("{mark}");
        let mut at = 1;
        for w in e.text.split_whitespace() {
            let n = w.chars().count();
            if at > 2 && width.is_some_and(|most| at + 1 + n > most) {
                out.push_str("\n ");
                at = 1;
            }
            out.push(' ');
            out.push_str(w);
            at += 1 + n;
        }
        out
    }

    /// The section's own heading for a section named: the same words, else one that means the same.
    fn section(&self, named: &str) -> Option<String> {
        let all = self.sections();
        let plain = |s: &str| s.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
        let want = plain(named);
        if want.is_empty() {
            return all.first().map(|s| s.to_string());
        }
        let like: &[&str] = match want.as_str() {
            w if ["add", "feat", "new"].iter().any(|k| w.contains(k)) => &["added", "feature", "new"],
            w if ["fix", "bug"].iter().any(|k| w.contains(k)) => &["fixed", "bug", "fixes"],
            w if ["remov", "break", "deprec"].iter().any(|k| w.contains(k)) => &["breaking", "removed", "deprecat"],
            _ => &["changed", "enhancement", "improve", "feature"],
        };
        let exact = all.iter().find(|s| plain(s) == want || plain(s).contains(&want));
        let near = || like.iter().find_map(|k| all.iter().find(|s| s.to_lowercase().contains(k)));
        exact.or_else(near).map(|s| s.to_string()).or_else(|| (!all.is_empty()).then(|| named.trim().to_string()))
    }

    /// Its text with the entry in: in the part that is not out yet, made over the last version when there is none,
    /// under its section when it has any.
    pub fn with(&self, e: &Entry) -> String {
        let mut lines: Vec<String> = self.text.lines().map(str::to_string).collect();
        let first = self.versions[0];
        let (level, words) = heading(&lines[first]).unwrap_or((2, ""));
        let marks = "#".repeat(level);
        if !self.open {
            let name = if words.starts_with('[') { "[Unreleased]" } else { "Unreleased" };
            lines.splice(first..first, [format!("{marks} {name}"), String::new()]);
        }
        let entry: Vec<String> = self.written(e).lines().map(str::to_string).collect();
        // The part it goes in: to the next version's heading, or to the end.
        let of = |lines: &[String]| -> Vec<(usize, usize, String)> {
            let all = headings(lines.iter().map(String::as_str));
            all.into_iter().map(|(n, l, w)| (n, l, w.to_string())).collect()
        };
        let next = |lines: &[String]| of(lines).iter().find(|h| h.0 > first && h.1 <= level).map(|h| h.0);
        let end = next(&lines).unwrap_or(lines.len());
        let last_full = |from: usize, to: usize, lines: &[String]| {
            (from..to).rev().find(|n| !lines[*n].trim().is_empty()).unwrap_or(from)
        };
        match self.section(&e.section) {
            Some(s) => {
                let inside: Vec<(usize, bool)> = of(&lines)
                    .into_iter()
                    .filter(|h| (first + 1..end).contains(&h.0))
                    .map(|(n, _, w)| (n, w == s))
                    .collect();
                let at = inside.iter().find(|(_, same)| *same).map(|(n, _)| *n);
                match at {
                    Some(at) => {
                        let to = inside.iter().map(|(n, _)| *n).find(|n| *n > at).unwrap_or(end);
                        let after = last_full(at, to, &lines) + 1;
                        // Right under the heading there is an empty line, as under the others.
                        let gap = (after == at + 1).then(String::new);
                        lines.splice(after..after, gap.into_iter().chain(entry));
                    }
                    None => {
                        let after = last_full(first, end, &lines) + 1;
                        let head = [String::new(), format!("{marks}# {s}"), String::new()];
                        lines.splice(after..after, head.into_iter().chain(entry));
                    }
                }
            }
            None => {
                let after = last_full(first, end, &lines) + 1;
                let gap = (after == first + 1).then(String::new);
                lines.splice(after..after, gap.into_iter().chain(entry));
            }
        }
        // An empty line before the version that follows.
        if let Some(n) = next(&lines).filter(|n| !lines[*n - 1].trim().is_empty()) {
            lines.insert(n, String::new());
        }
        let ends = if self.text.contains("\r\n") { "\r\n" } else { "\n" };
        lines.join(ends) + ends
    }

    /// Its entries that `before` (the same file at an earlier commit) does not have.
    pub fn since(&self, before: &str) -> Vec<String> {
        // Counted, for a new entry may have the words of an old one.
        let mut had: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        before.lines().for_each(|l| *had.entry(l).or_default() += 1);
        let mut out: Vec<String> = Vec::new();
        let mut inside = false;
        for l in self.text.lines() {
            let old = had.get_mut(l).filter(|n| **n > 0).map(|n| *n -= 1).is_some();
            if old || l.trim().is_empty() || heading(l).is_some() {
                inside = false;
            } else if bullet(l.trim_start()) {
                inside = true;
                out.push(l.trim().to_string());
            } else if let Some(last) = out.last_mut().filter(|_| inside) {
                last.push(' ');
                last.push_str(l.trim());
            }
        }
        out
    }
}

/// What the model may add to its answer: the entry.
pub fn property() -> Value {
    json!({"type": "object", "properties": {
        "section": {"type": "string", "description": "The section of the changelog it belongs in, by its own words."},
        "entry": {"type": "string", "description": "The entry, without its bullet and without line breaks."}
    }, "required": ["entry"]})
}

/// The entry in an answer; none when it gave none that can be used.
pub fn entry_of(args: &Value) -> Option<Entry> {
    let c = args.get("changelog")?;
    let text = c.get("entry").and_then(Value::as_str).or(c.as_str())?;
    let text = text.trim().trim_start_matches(['-', '*', '+']).split_whitespace().collect::<Vec<_>>().join(" ");
    // It is shown in a terminal and kept in a file: nothing in it that moves a cursor or turns the words round.
    let hidden = |c: char| c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let text = text.replace(hidden, "");
    // A bold beginning was taken for a mark of the list.
    let text = match text.matches("**").count() % 2 {
        1 => format!("**{text}"),
        _ => text,
    };
    let fits = (1..=MOST_ENTRY).contains(&text.chars().count());
    let section = c.get("section").and_then(Value::as_str).unwrap_or_default().trim().trim_start_matches('#').trim();
    let section = section.lines().next().unwrap_or_default().replace(hidden, "");
    fits.then_some(Entry { section, text })
}

/// An entry made of a commit's own words, for a draft: `feat(x): add y` under what is added.
pub fn from_subject(subject: &str) -> Entry {
    static KIND: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(\w+)(?:\([^)]*\))?(!)?:\s+(.+)$").expect("a pattern"));
    let (kind, breaks, words) = match KIND.captures(subject.trim()) {
        Some(c) => (c[1].to_lowercase(), c.get(2).is_some(), c[3].to_string()),
        None => (String::new(), false, subject.trim().to_string()),
    };
    let section = match (kind.as_str(), breaks) {
        (_, true) => "Breaking",
        ("feat", _) => "Added",
        ("fix", _) => "Fixed",
        _ => "Changed",
    };
    let mut c = words.chars();
    let mut text: String = c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default();
    if !text.ends_with(['.', '!', '?']) {
        text.push('.');
    }
    Entry { section: section.into(), text }
}

/// Whether one of the entries is about a commit: it names the commit or its request, or has most of the subject's
/// words. A guess, and said to be one.
pub fn told(subject: &str, hash: &str, entries: &[String]) -> bool {
    static REQUEST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"#\d+\b").expect("a pattern"));
    let words = |t: &str| -> Vec<String> {
        t.to_lowercase()
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .filter(|w| w.chars().count() >= 4)
            // `added` and `adding` for `add`, `files` for `file`.
            .map(|w| w.trim_end_matches("ing").trim_end_matches("ed").trim_end_matches(['s', 'e']).to_string())
            .collect()
    };
    let subject_words = words(subject.split_once(": ").map_or(subject, |(_, w)| w));
    let request = REQUEST.find(subject).map(|m| m.as_str());
    let short = hash.get(..7).unwrap_or(hash);
    entries.iter().any(|e| {
        let of = words(e);
        let same = subject_words.iter().filter(|w| of.contains(w)).count();
        (!short.is_empty() && e.contains(short))
            || request.is_some_and(|r| REQUEST.find_iter(e).any(|m| m.as_str() == r))
            || (!subject_words.is_empty() && same * 10 >= subject_words.len() * 7)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEEP: &str = "# Changelog\n\n## [Unreleased]\n\n### Added\n\n- A list of pages.\n\n## [1.1.0] - 2026-01-02\n\n### Fixed\n\n- A crash at the start.\n\n## [1.0.0] - 2026-01-01\n";
    const OWN: &str = "# CHANGELOG\n\nOne `##` per release.\n\n- `:bug:` **Bugs fixed**\n\n## v2.8.0 (2026-12-23)\n\n### :sparkles: New features & Enhancements\n\n- **All your sessions in one list,** whatever their folder: which work, which wait for you,\n  which were interrupted.\n\n### :bug: Bugs fixed\n\n- A bug.\n\n## v2.7.0 (2026-12-22)\n\n- Older.\n";

    fn entry(section: &str, text: &str) -> Entry {
        Entry { section: section.into(), text: text.into() }
    }

    fn tags(t: &[&str]) -> Vec<String> {
        t.iter().map(|t| t.to_string()).collect()
    }

    #[test]
    fn an_entry_goes_under_its_section_in_what_is_not_out_yet() {
        let log = Log::of("CHANGELOG.md", KEEP, &tags(&["v1.1.0"])).expect("read");
        let t = log.with(&entry("Added", "A search."));
        assert!(t.contains("### Added\n\n- A list of pages.\n- A search.\n\n## [1.1.0]"), "{t}");
        // A section that is not there yet is made, by the words the file has for it.
        let t = log.with(&entry("bug fixes", "No crash."));
        assert!(t.contains("- A list of pages.\n\n### Fixed\n\n- No crash.\n\n## [1.1.0]"), "{t}");
    }

    #[test]
    fn a_release_that_is_out_is_not_added_to() {
        let log = Log::of("CHANGELOG.md", OWN, &tags(&["v2.8.0", "v2.7.0"])).expect("read");
        let e =
            entry("New features & Enhancements", &format!("**A search.** {}", "It finds words in pages. ".repeat(6)));
        let t = log.with(&e);
        assert!(
            t.contains("## Unreleased\n\n### :sparkles: New features & Enhancements\n\n- **A search.** It finds"),
            "{t}"
        );
        assert!(t.contains(".\n\n## v2.8.0 (2026-12-23)\n\n### :sparkles:"), "{t}");
        // Broken over lines as the others are.
        let width = OWN.lines().map(|l| l.chars().count()).max().expect("lines");
        let own: Vec<&str> =
            t.lines().skip_while(|l| !l.starts_with("- **A search")).take_while(|l| !l.is_empty()).collect();
        assert!(own.len() > 1 && own.iter().all(|l| l.chars().count() <= width), "{own:?}");
        assert!(own[1..].iter().all(|l| l.starts_with("  ")));
        // A version with no tag, where others have one, is still being written.
        let log = Log::of("CHANGELOG.md", OWN, &tags(&["v2.7.0"])).expect("read");
        let t = log.with(&entry("Bugs fixed", "Another."));
        assert!(t.contains("### :bug: Bugs fixed\n\n- A bug.\n- Another.\n\n## v2.7.0"), "{t}");
        assert!(!t.contains("Unreleased"));
    }

    #[test]
    fn a_plain_list_and_other_line_ends_are_kept_as_they_are() {
        let text = "## 1.0\r\n\r\n* one\r\n* two\r\n";
        let log = Log::of("CHANGES.md", text, &[]).expect("read");
        assert_eq!(log.with(&entry("Added", "three")), "## 1.0\r\n\r\n* one\r\n* two\r\n* three\r\n");
        let log = Log::of("CHANGES.md", "## Unreleased\n\n## 1.0\n\n- a\n", &[]).expect("read");
        assert_eq!(log.with(&entry("", "b")), "## Unreleased\n\n- b\n\n## 1.0\n\n- a\n");
    }

    #[test]
    fn a_comment_in_a_block_of_code_and_a_title_with_a_version_are_no_headings_of_it() {
        let text = "# Changelog of x 2.0\n\n## 1.1\n\n### Added\n\n- A way:\n\n```sh\n# build 9.9\nmake\n```\n\n- Last.\n\n## 1.0\n\n- Old.\n";
        let log = Log::of("CHANGELOG.md", text, &[]).expect("read");
        let t = log.with(&entry("Added", "New."));
        assert_eq!(t, text.replace("- Last.\n", "- Last.\n- New.\n"));
        assert!(!log.ask().contains("| build"), "{}", log.ask());
    }

    #[test]
    fn what_is_no_changelog_or_has_no_versions_is_left_alone() {
        let d = tempfile::tempdir().expect("temp");
        assert_eq!(Log::find(d.path(), &[]), None);
        std::fs::write(d.path().join("CHANGELOG.md"), "Words with no versions.\n").expect("write");
        assert_eq!(Log::find(d.path(), &[]), None);
        std::fs::write(d.path().join("CHANGELOG.md"), KEEP).expect("write");
        let log = Log::find(d.path(), &[]).expect("found");
        assert_eq!(log.path, "CHANGELOG.md");
        assert!(wants(&["src/a.rs"], &log));
        assert!(!wants(&["tests/a.rs", "docs/a.md"], &log), "no code");
        assert!(!wants(&["src/a.rs", "CHANGELOG.md"], &log), "it has one already");
        assert!(log.ask().contains("Its sections: Added | Fixed.") && log.style().len() <= SHOWN);
    }

    #[test]
    fn an_answers_entry_is_one_line_without_its_mark() {
        let of = |v: Value| entry_of(&json!({ "changelog": v }));
        assert_eq!(of(json!({"section": "### Added", "entry": "- A\n  b."})), Some(entry("Added", "A b.")));
        assert_eq!(of(json!({"entry": "**A.** b"})), Some(entry("", "**A.** b")));
        assert_eq!(of(json!({"entry": " "})), None);
        assert_eq!(of(json!({"entry": "a\u{1b}[2K\u{202e} b"})), Some(entry("", "a[2K b")));
        assert_eq!(of(json!({"entry": "x".repeat(700)})), None);
        assert_eq!(entry_of(&json!({"groups": []})), None);
    }

    #[test]
    fn a_draft_is_made_of_a_commits_words_and_one_told_already_is_known() {
        assert_eq!(from_subject("feat(web): add a search"), entry("Added", "Add a search."));
        assert_eq!(from_subject("fix!: stop at 3"), entry("Breaking", "Stop at 3."));
        assert_eq!(from_subject("Say it."), entry("Changed", "Say it."));
        let log = Log::of("CHANGELOG.md", KEEP, &[]).expect("read");
        let twice = "## Unreleased\n\n- Wip.\n\n## 1.0\n\n- Wip.\n";
        let again = Log::of("CHANGELOG.md", twice, &[]).expect("read");
        assert_eq!(again.since("## 1.0\n\n- Wip.\n"), ["- Wip."], "a new entry in the words of an old one");
        let new = log.since("# Changelog\n\n## [1.1.0] - 2026-01-02\n\n### Fixed\n\n- A crash at the start.\n");
        assert_eq!(new, ["- A list of pages."]);
        assert!(told("feat: list the pages (#12)", "abcdef1234", &new));
        assert!(!told("feat: search in sessions", "abcdef1234", &new));
        assert!(told("feat: x", "abcdef1234", &["- Done in abcdef1.".into()]));
        assert!(told("feat: y (#12)", "", &["- Z (#12)".into()]) && !told("feat: y (#1)", "", &["- Z (#12)".into()]));
    }
}
