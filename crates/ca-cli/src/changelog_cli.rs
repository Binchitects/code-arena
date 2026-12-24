//! `code-arena changelog --since TAG`: the commits since a tag that the changelog has no entry for, and an entry for
//! each made of the commit's own words, for the person to edit. No model is asked. The file is changed only with
//! `--write`.

use std::path::Path;

use ca_agent::changelog::{Log, from_subject, is_code, told};
use ca_tools::commits::{git, top};
use serde_json::json;

/// The most commits read.
const MOST: usize = 1000;

/// A commit that changes code, and whether an entry seems to be about it.
struct Seen {
    hash: String,
    subject: String,
    told: bool,
}

pub async fn command(cwd: Option<&Path>, since: &str, write: bool, json: bool) -> anyhow::Result<i32> {
    let cwd = match cwd {
        Some(c) => c.to_path_buf(),
        None => std::env::current_dir()?,
    };
    let (said, code) = match run(&cwd, since, write, json).await {
        Ok(said) => (said, 0),
        Err(why) => (why, 1),
    };
    if code == 0 {
        println!("{said}");
    } else {
        eprintln!("{said}");
    }
    Ok(code)
}

async fn run(dir: &Path, since: &str, write: bool, json: bool) -> Result<String, String> {
    let top = top(dir).await.ok_or("This folder is in no git repository.")?;
    if since.starts_with('-')
        || git(&top, &["rev-parse", "--verify", "-q", &format!("{since}^{{commit}}")], None).await.is_err()
    {
        return Err(format!("git knows no commit called {since}."));
    }
    let tags = git(&top, &["tag", "--list"], None).await.unwrap_or_default();
    let tags: Vec<String> = tags.lines().map(str::to_string).collect();
    let log = Log::find(&top, &tags).ok_or(
        "There is no changelog here with a heading for each version (CHANGELOG.md, CHANGES.md, HISTORY.md or NEWS.md).",
    )?;
    let before =
        git(&top, &["show", "--no-textconv", &format!("{since}:{}", log.path)], None).await.unwrap_or_default();
    let entries = log.since(&before);
    let seen = commits(&top, since, &log, &entries).await?;
    let missing: Vec<&Seen> = seen.iter().filter(|s| !s.told).collect();
    let mut now = log.clone();
    for s in &missing {
        let text = now.with(&from_subject(&s.subject));
        now = Log::of(&log.path, &text, &tags).ok_or("The changelog could not be written to.")?;
    }
    if write && !missing.is_empty() {
        ca_core::durable::write(&top.join(&log.path), now.text().as_bytes())
            .map_err(|e| format!("{} was not written: {e}", log.path))?;
    }
    if json {
        let list: Vec<_> = missing
            .iter()
            .map(|s| {
                let e = from_subject(&s.subject);
                json!({"commit": s.hash, "subject": s.subject, "section": e.section, "entry": e.text})
            })
            .collect();
        let all = json!({"file": log.path, "since": since, "commits": seen.len(), "missing": list, "written": write && !missing.is_empty()});
        return serde_json::to_string_pretty(&all).map_err(|e| e.to_string());
    }
    if seen.is_empty() {
        return Ok(format!("No commit since {since} changes code."));
    }
    if missing.is_empty() {
        return Ok(format!(
            "Each of the {} commits since {since} that change code seems to have an entry in {}.",
            seen.len(),
            log.path
        ));
    }
    let mut out = format!(
        "{} of the {} commits since {since} that change code have no entry in {} that names them or has most of their words:",
        missing.len(),
        seen.len(),
        log.path
    );
    for s in &missing {
        out.push_str(&format!("\n  {} {}", s.hash, s.subject));
    }
    if write {
        out.push_str(&format!(
            "\n\nAn entry for each is in {} now, made of the commits' own words. Edit them.",
            log.path
        ));
    } else {
        out.push_str("\n\nA draft, made of the commits' own words:\n");
        for s in &missing {
            let e = from_subject(&s.subject);
            out.push_str(&format!("\n{}: {}", e.section, log.written(&e)));
        }
        out.push_str("\n\nNothing was changed: --write puts these in the file.");
    }
    Ok(out)
}

/// The commits since `since` that change code, the oldest first.
async fn commits(top: &Path, since: &str, log: &Log, entries: &[String]) -> Result<Vec<Seen>, String> {
    let range = format!("{since}..HEAD");
    let most = format!("-{MOST}");
    let args = [
        "log",
        "--reverse",
        "--no-merges",
        "--no-renames",
        &most,
        "--name-only",
        "--format=%x1e%h%x1f%s",
        &range,
        "--",
    ];
    let text = git(top, &args, None).await?;
    let mut drafts: Vec<String> =
        entries.iter().map(|e| e.trim_start_matches(['-', '*', '+']).trim_start().to_string()).collect();
    let mut out = Vec::new();
    for one in text.split('\u{1e}').filter(|c| !c.trim().is_empty()) {
        let (head, files) = one.split_once('\n').unwrap_or((one, ""));
        let Some((hash, subject)) = head.split_once('\u{1f}') else { continue };
        let files: Vec<&str> = files.lines().filter(|l| !l.is_empty()).collect();
        if !files.iter().any(|f| is_code(f)) {
            continue;
        }
        let told = files.contains(&log.path.as_str())
            || told(subject, hash, entries)
            // Its own draft, as an earlier --write put it there: too few words to know it by otherwise. Two commits of
            // one subject have two.
            || drafts.iter().position(|e| *e == from_subject(subject).text).map(|at| drafts.swap_remove(at)).is_some();
        out.push(Seen { hash: hash.to_string(), subject: subject.to_string(), told });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Repo(tempfile::TempDir);

    impl Repo {
        fn new() -> Repo {
            let r = Repo(tempfile::tempdir().expect("temp"));
            r.git(&["init", "-q"]);
            r.git(&["config", "user.email", "t@example.com"]);
            r.git(&["config", "user.name", "T"]);
            // The file is compared as it was written, on Windows too.
            r.git(&["config", "core.autocrlf", "false"]);
            r
        }
        fn git(&self, args: &[&str]) {
            let o = std::process::Command::new("git").args(args).current_dir(self.0.path()).output().expect("git");
            assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
        }
        fn commit(&self, file: &str, text: &str, subject: &str) {
            std::fs::write(self.0.path().join(file), text).expect("write");
            self.git(&["add", "."]);
            self.git(&["commit", "-qm", subject]);
        }
        fn log(&self) -> String {
            std::fs::read_to_string(self.0.path().join("CHANGELOG.md")).expect("read")
        }
    }

    #[tokio::test]
    async fn commits_with_no_entry_are_listed_and_the_file_is_changed_only_when_asked() {
        let r = Repo::new();
        let start = "# Changelog\n\n## [1.0.0] - 2026-01-01\n\n### Added\n\n- The start.\n\n### Fixed\n\n- A thing.\n";
        r.commit("CHANGELOG.md", start, "chore: start");
        r.git(&["tag", "v1.0.0"]);
        r.commit("a.rs", "fn a() {}\n", "feat(web): add a search over sessions");
        r.commit("b.rs", "fn b() {}\n", "fix: stop at the end of a file");
        r.commit("notes.md", "Words.\n", "docs: words");
        let dir = r.0.path();
        let said = run(dir, "v1.0.0", false, false).await.expect("ran");
        assert!(said.starts_with("2 of the 2 commits since v1.0.0"), "{said}");
        assert!(
            said.contains("Added: - Add a search over sessions.") && said.contains("Nothing was changed"),
            "{said}"
        );
        assert_eq!(r.log(), start);
        let v: serde_json::Value =
            serde_json::from_str(&run(dir, "v1.0.0", false, true).await.expect("ran")).expect("json");
        assert_eq!((&v["missing"][1]["section"], &v["written"]), (&json!("Fixed"), &json!(false)));
        run(dir, "v1.0.0", true, false).await.expect("ran");
        assert!(
            r.log().starts_with("# Changelog\n\n## [Unreleased]\n\n### Added\n\n- Add a search over sessions.\n\n### Fixed\n\n- Stop at the end of a file.\n\n## [1.0.0]"),
            "{}",
            r.log()
        );
        let said = run(dir, "v1.0.0", true, false).await.expect("ran");
        assert!(said.starts_with("Each of the 2 commits"), "{said}");
    }

    #[tokio::test]
    async fn entries_of_few_words_are_written_once() {
        let r = Repo::new();
        r.commit("CHANGELOG.md", "# Changelog\n\n## [1.0.0] - 2026-01-01\n\n- The start.\n", "chore: start");
        r.git(&["tag", "v1.0.0"]);
        for (n, subject) in ["fix: x is one", "wip", "wip"].into_iter().enumerate() {
            r.commit("a.rs", &format!("fn a{n}() {{}}\n"), subject);
        }
        // A reader that has the file open goes on reading the old text whole.
        #[cfg(unix)]
        let mut open = std::fs::File::open(r.0.path().join("CHANGELOG.md")).expect("open");
        run(r.0.path(), "v1.0.0", true, false).await.expect("ran");
        #[cfg(unix)]
        {
            let mut old = String::new();
            std::io::Read::read_to_string(&mut open, &mut old).expect("read");
            assert!(old.ends_with("- The start.\n") && !old.contains("X is one"), "written over in place: {old}");
        }
        let once = r.log();
        assert_eq!((once.matches("- X is one.").count(), once.matches("- Wip.").count()), (1, 2), "{once}");
        let said = run(r.0.path(), "v1.0.0", true, false).await.expect("ran");
        assert!(said.starts_with("Each of the 3 commits"), "{said}");
        assert_eq!(r.log(), once);
        // The changelog in a commit of its own, for one that changes it has its entry.
        r.commit("notes.md", "Words.\n", "docs: the changelog");
        r.commit("a.rs", "fn b() {}\n", "wip");
        assert!(run(r.0.path(), "v1.0.0", false, false).await.expect("ran").starts_with("1 of the 4 commits"));
    }

    #[tokio::test]
    async fn no_changelog_and_no_such_tag_are_said() {
        let r = Repo::new();
        r.commit("a.rs", "fn a() {}\n", "feat: a");
        assert!(run(r.0.path(), "HEAD", false, false).await.expect_err("none").contains("no changelog here"));
        assert!(run(r.0.path(), "v9", false, false).await.expect_err("none").contains("no commit called v9"));
        assert!(run(r.0.path(), "--all", false, false).await.is_err());
        r.commit("CHANGELOG.md", "## 1.0\n\n- a\n", "docs: changelog");
        assert_eq!(run(r.0.path(), "HEAD", false, false).await.expect("ran"), "No commit since HEAD changes code.");
    }
}
