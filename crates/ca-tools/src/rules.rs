//! Rules by path: a project's `.code-arena/rules/**/*.md` whose front matter names globs, each read by the model once
//! a file that matches is read or changed. Reading the folder is `ca_agent::rules`; this matches and words them.
//!
//! A rule goes after the result of the call that brought it in, so the start of the requests never changes. Whether it
//! is said already is asked of the conversation itself ([`marker`]): one a compaction took out is said again at the
//! next match, and a session taken up again does not repeat those it still holds.

use std::path::{Path, PathBuf};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};

/// What the rules may take where a rule is left with less than this is one line that names its file.
const LEAST: usize = 300;

/// One rule by path.
#[derive(Debug, Clone)]
pub struct Rule {
    /// Its file as the model can open it: from the root with `/`, or whole for the person's own.
    pub shown: String,
    pub text: String,
    /// Its patterns, as written.
    pub globs: Vec<String>,
    set: GlobSet,
}

/// The patterns that can be read, and those that cannot with why.
fn compiled(globs: &[String]) -> (GlobSet, usize, Vec<String>) {
    let (mut b, mut good, mut bad) = (GlobSetBuilder::new(), 0, Vec::new());
    for written in globs {
        let g = written.replace('\\', "/");
        let g = g.trim_start_matches("./").trim_start_matches('/');
        // A folder is all that is in it, and a pattern with no folder is a name anywhere, as in the glob tool.
        let mut g = if g.ends_with('/') { format!("{g}**") } else { g.to_string() };
        if !g.contains('/') {
            g = format!("**/{g}");
        }
        match GlobBuilder::new(&g).literal_separator(true).build() {
            Ok(g) => {
                b.add(g);
                good += 1;
            }
            Err(e) => bad.push(format!("{written} is not a glob: {}", e.kind())),
        }
    }
    (b.build().unwrap_or_else(|_| GlobSet::empty()), good, bad)
}

impl Rule {
    /// The rule, with what is wrong in its patterns; none where no pattern of it can be read.
    pub fn new(shown: String, text: String, globs: Vec<String>) -> (Option<Rule>, Vec<String>) {
        let (set, good, bad) = compiled(&globs);
        ((good > 0).then_some(Rule { shown, text, globs, set }), bad)
    }

    /// Whether it is for the file `rel`, its path below the root with `/`.
    pub fn matches(&self, rel: &str) -> bool {
        self.set.is_match(rel)
    }

    /// How it begins where it is said: what the conversation is searched for.
    fn marker(&self) -> String {
        format!("<rule from=\"{}\"", self.shown)
    }

    fn block(&self, text: &str) -> String {
        format!("\n\n{} for=\"{}\">\n{text}\n</rule>", self.marker(), self.globs.join(", "))
    }
}

/// The session's rules by path, and what they may take of the conversation together.
#[derive(Debug, Clone, Default)]
pub struct Rules {
    pub list: Vec<Rule>,
    /// In characters.
    pub most: usize,
    /// The rules every request holds, for `/context`: the file and its characters.
    pub always: Vec<(String, usize)>,
}

/// `file`'s path below `root` with `/` on every system (none: it is not below it).
pub fn below(root: &Path, file: &Path) -> Option<String> {
    let rel = file.strip_prefix(root).ok()?;
    let parts: Vec<_> = rel.components().map(|c| c.as_os_str().to_string_lossy()).collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

impl Rules {
    /// What goes after the result of a call that read or changed `files`: each rule for one of them that is not `said`
    /// already (asked of its marker), cut to the room left. Empty when there is none.
    pub fn words_for(&self, root: &Path, files: &[PathBuf], said: impl Fn(&str) -> bool) -> String {
        let rels: Vec<String> = files.iter().filter_map(|f| below(root, f)).collect();
        if rels.is_empty() || !self.list.iter().any(|r| rels.iter().any(|f| r.matches(f))) {
            return String::new();
        }
        let is_said: Vec<bool> = self.list.iter().map(|r| said(&r.marker())).collect();
        let size = |r: &Rule| r.text.chars().count();
        let used: usize = self.list.iter().zip(&is_said).filter(|(_, s)| **s).map(|(r, _)| size(r)).sum();
        let mut left = self.most.saturating_sub(used);
        let mut out = String::new();
        for (r, _) in self.list.iter().zip(&is_said).filter(|(r, s)| !**s && rels.iter().any(|f| r.matches(f))) {
            let n = size(r);
            if n <= left {
                out.push_str(&r.block(&r.text));
                left -= n;
            } else if left >= LEAST {
                let kept: String = r.text.chars().take(left).collect();
                out.push_str(&r.block(&format!("{kept}\n(cut: {} more characters, read_file {})", n - left, r.shown)));
                left = 0;
            } else {
                out.push_str(&r.block(&format!("(No room for it here: read_file {})", r.shown)));
            }
        }
        out
    }

    /// The rules no file under `root` matches, of the files git would see (the first 100,000).
    pub fn unmatched(&self, root: &Path) -> Vec<&Rule> {
        let mut left: Vec<&Rule> = self.list.iter().collect();
        let files = crate::code_index::walker(root)
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_some_and(|t| !t.is_dir()))
            .take(100_000);
        for e in files {
            if left.is_empty() {
                break;
            }
            if let Some(rel) = below(root, e.path()) {
                left.retain(|r| !r.matches(&rel));
            }
        }
        left
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(name: &str, text: &str, globs: &[&str]) -> Rule {
        Rule::new(name.into(), text.into(), globs.iter().map(ToString::to_string).collect()).0.expect("a rule")
    }

    fn rules(list: Vec<Rule>, most: usize) -> Rules {
        Rules { list, most, always: vec![] }
    }

    #[test]
    fn globs_match_the_path_below_the_root_with_slashes() {
        let r = rule("a.md", "", &["src/api/**/*.{ts,tsx}", "docs/", "*.sql"]);
        for yes in ["src/api/a.ts", "src/api/deep/b.tsx", "docs/x/y.md", "db/one.sql", "one.sql"] {
            assert!(r.matches(yes), "{yes}");
        }
        for no in ["src/a.ts", "other/src/api/a.ts", "src/api/a.rs", "mydocs/a.md"] {
            assert!(!r.matches(no), "{no}");
        }
        assert!(rule("b.md", "", &["src\\win\\*.rs", "./lib/*.rs"]).matches("src/win/a.rs"), "written with \\");
        let root = Path::new("repo");
        assert_eq!(below(root, &root.join("src").join("a.rs")).as_deref(), Some("src/a.rs"));
        assert_eq!(below(root, Path::new("elsewhere")), None);
    }

    #[test]
    fn a_pattern_that_cannot_be_read_is_said_and_the_others_hold() {
        let (r, bad) = Rule::new("a.md".into(), String::new(), vec!["src/[".into(), "*.rs".into()]);
        assert!(r.is_some_and(|r| r.matches("a.rs")));
        assert!(bad.len() == 1 && bad[0].starts_with("src/[ is not a glob"), "{bad:?}");
        assert!(Rule::new("a.md".into(), String::new(), vec!["{a".into()]).0.is_none());
    }

    #[test]
    fn a_rule_is_said_once_and_only_for_a_file_it_is_for() {
        let r = rules(vec![rule("r/api.md", "Check the token.", &["src/**"])], 1_000);
        let root = Path::new("w");
        let file = [root.join("src").join("a.rs")];
        let said = r.words_for(root, &file, |_| false);
        assert_eq!(said, "\n\n<rule from=\"r/api.md\" for=\"src/**\">\nCheck the token.\n</rule>");
        assert_eq!(r.words_for(root, &file, |m| said.contains(m)), "", "the conversation holds it");
        assert_eq!(r.words_for(root, &[root.join("b.rs")], |_| false), "");
    }

    #[test]
    fn the_rules_together_keep_to_their_share() {
        let long = "x".repeat(700);
        let all = ["a.md", "b.md", "c.md"].map(|n| rule(n, &long, &["**"])).to_vec();
        let r = rules(all, 1_100);
        let said = r.words_for(Path::new("w"), &[Path::new("w").join("f")], |_| false);
        assert!(said.contains("(cut: 300 more characters, read_file b.md)"), "{said}");
        assert!(said.contains("(No room for it here: read_file c.md)"), "{said}");
        assert_eq!(said.matches('x').count(), 1_100);
        // One said before counts too.
        let said = r.words_for(Path::new("w"), &[Path::new("w").join("f")], |m| m.contains("a.md"));
        assert_eq!(said.matches('x').count(), 400);
    }

    #[test]
    fn a_rule_for_no_file_of_the_project_is_found() {
        let d = tempfile::tempdir().expect("temp");
        std::fs::create_dir(d.path().join("src")).expect("mkdir");
        std::fs::write(d.path().join("src/a.rs"), "").expect("write");
        let r = rules(vec![rule("a.md", "", &["src/*.rs"]), rule("b.md", "", &["lib/**"])], 0);
        assert_eq!(r.unmatched(d.path()).iter().map(|r| r.shown.as_str()).collect::<Vec<_>>(), ["b.md"]);
    }
}
