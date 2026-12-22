//! A schedule's draft: a pull request opened after one of its runs, for a branch that is pushed already. Nobody is
//! there to ask, so nothing is ever pushed here; the chat's `/pr`, which asks, is `crate::pull_request`.

use std::path::Path;
use std::process::{Command, Stdio};

use super::run::{Stop, find, limited};
use super::{Forge, WAIT, last_line, quiet};

/// What git says to a question about the folder, when it says something.
fn git(folder: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|t| !t.is_empty())
}

/// The folder's branch, and the repository's default branch when it can be told (`origin/HEAD`, else main or master).
fn branches(folder: &Path) -> Result<(String, Vec<String>), String> {
    let branch =
        git(folder, &["rev-parse", "--abbrev-ref", "HEAD"]).ok_or("the folder is not a git folder with a commit")?;
    if branch == "HEAD" {
        return Err("the folder's head is detached: a pull request needs a branch".into());
    }
    let mut defaults = vec!["main".to_string(), "master".to_string()];
    if let Some(d) = git(folder, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]) {
        defaults.push(d.rsplit('/').next().unwrap_or(&d).to_string());
    }
    Ok((branch, defaults))
}

/// What runs on the host of the folder's remote (`origin`, else the only one), when that is known.
fn forge_here(folder: &Path, forges: &serde_json::Value) -> Option<Forge> {
    let remotes = git(folder, &["remote"])?;
    let names: Vec<&str> = remotes.lines().collect();
    let name = names.iter().find(|n| **n == "origin").or(if names.len() == 1 { names.first() } else { None })?;
    let address = super::address(&git(folder, &["remote", "get-url", name])?)?;
    super::known(&address.host, forges).ok().map(|(forge, _)| forge)
}

/// Opens a draft pull request (a merge request, with `glab`) for the folder's current branch through the hosting CLI the
/// person installed, looked for on `path`: the one of the remote's host when that is known (`forges` is the setting),
/// else `gh`, else `glab`. Code Arena holds no token for it and pushes nothing: the branch must be pushed already (the
/// CLI says so when it is not), and the default branch is refused. Only the title and a line of the summary are sent,
/// never the prompt or the answer. When no CLI is installed it says "not available".
pub fn draft_pr_with(
    folder: &Path,
    schedule: &str,
    title: &str,
    summary: &str,
    path: &std::ffi::OsStr,
    forges: &serde_json::Value,
) -> Result<String, String> {
    let here = forge_here(folder, forges);
    let one = |f: Forge| find(f.program(), path).map(|p| (p, f));
    let found = match here {
        Some(f) => one(f).ok_or_else(|| {
            format!(
                "not available: the branch's remote is on {}, and its hosting CLI {} is not installed here",
                f.name(),
                f.program()
            )
        })?,
        None => one(Forge::GitHub).or_else(|| one(Forge::GitLab)).ok_or(
            "not available: no hosting CLI (gh or glab) is installed here, and Code Arena opens a pull request only through one of them",
        )?,
    };
    let (branch, defaults) = branches(folder)?;
    if defaults.contains(&branch) {
        return Err(format!(
            "the folder is on {branch}, its default branch: a pull request needs a branch of its own, and nothing is pushed"
        ));
    }
    let title: String = if title.trim().is_empty() {
        let line: String = summary.lines().next().unwrap_or("").chars().take(70).collect();
        if line.trim().is_empty() {
            format!("{schedule}: changes from a scheduled run")
        } else {
            format!("{schedule}: {}", line.trim())
        }
    } else {
        title.trim().chars().take(120).collect()
    };
    let body: String = format!(
        "Opened as a draft by the schedule {schedule} of Code Arena after one of its runs.\n\n{}",
        summary.lines().next().unwrap_or("").chars().take(300).collect::<String>()
    );
    let (program, forge) = found;
    let mut cmd = Command::new(&program);
    match forge {
        Forge::GitHub => {
            cmd.args(["pr", "create", "--draft", "--title"]).arg(&title).arg("--body").arg(&body);
        }
        Forge::GitLab => {
            cmd.args(["mr", "create", "--draft", "--yes", "--title"]).arg(&title).arg("--description").arg(&body);
        }
    }
    cmd.current_dir(folder);
    quiet(&mut cmd);
    let tool = forge.program();
    let ran = limited(cmd, None, WAIT, &Stop::default(), false).map_err(|e| format!("{tool}: {e}"))?;
    if ran.ok {
        let said = last_line(&ran.out);
        Ok(format!(
            "opened a draft pull request with {tool}{}",
            if said.is_empty() { String::new() } else { format!(": {said}") }
        ))
    } else {
        let said = Some(last_line(&ran.err)).filter(|s| !s.is_empty()).unwrap_or_else(|| last_line(&ran.out));
        Err(format!(
            "{tool} could not open it ({said}); nothing is pushed by Code Arena, so the branch {branch} must be pushed first"
        ))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::path::PathBuf;

    use super::super::fake::git;

    use super::*;

    fn draft_pr_with(
        folder: &Path,
        schedule: &str,
        title: &str,
        summary: &str,
        path: &std::ffi::OsStr,
    ) -> Result<String, String> {
        super::draft_pr_with(folder, schedule, title, summary, path, &serde_json::json!({}))
    }

    /// A git folder with one commit, on `branch` (made again on the second call).
    fn git_branch(folder: &Path, branch: &str) -> bool {
        if folder.join(".git").exists() {
            return git(folder, &["checkout", "-q", "-B", branch]);
        }
        git(folder, &["init", "-q"])
            && std::fs::write(folder.join("f"), "x").is_ok()
            && git(folder, &["add", "f"])
            && git(folder, &["commit", "-q", "-m", "one"])
            && git(folder, &["checkout", "-q", "-B", branch])
    }

    fn fake_cli(dir: &Path, name: &str, exit: i32, said: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let record = dir.join(format!("{name}.args"));
        let script = dir.join(name);
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}'\necho '{said}'\nexit {exit}\n",
                record.display()
            ),
        )
        .expect("script");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("mode");
        record
    }

    #[test]
    fn a_draft_pull_request_is_opened_only_through_an_installed_cli_for_a_branch_of_its_own() {
        let (repo, bin, empty) =
            (tempfile::tempdir().expect("r"), tempfile::tempdir().expect("b"), tempfile::tempdir().expect("e"));
        if !git_branch(repo.path(), "main") {
            return;
        }
        let path = |d: &Path| std::env::join_paths([d]).expect("path");
        // No CLI: said plainly, nothing run.
        let why = draft_pr_with(repo.path(), "nightly", "", "s", &path(empty.path())).expect_err("none");
        assert!(why.starts_with("not available") && why.contains("gh or glab"), "{why}");
        // A CLI, on the default branch: refused before it is asked.
        let record = fake_cli(bin.path(), "gh", 0, "https://example.test/pr/7");
        let why = draft_pr_with(repo.path(), "nightly", "", "s", &path(bin.path())).expect_err("default");
        assert!(why.contains("default branch") && !record.exists(), "{why}");
        // Not a git folder, then a branch of its own.
        let plain = tempfile::tempdir().expect("p");
        assert!(draft_pr_with(plain.path(), "n", "", "s", &path(bin.path())).expect_err("git").contains("git folder"));
        assert!(git_branch(repo.path(), "feature"));
        let said = draft_pr_with(
            repo.path(),
            "nightly",
            "",
            "Two files need a fix\nand the secret details",
            &path(bin.path()),
        )
        .expect("opened");
        assert!(said.contains("gh") && said.contains("https://example.test/pr/7"), "{said}");
        let args = std::fs::read_to_string(&record).expect("args");
        let args: Vec<&str> = args.lines().collect();
        assert_eq!(&args[..3], ["pr", "create", "--draft"], "{args:?}");
        assert!(args.contains(&"nightly: Two files need a fix"), "the title is the summary line: {args:?}");
        let body = args[args.iter().position(|a| a.starts_with("Opened as a draft")).expect("body")..].join("\n");
        assert!(body.contains("Two files need a fix") && !body.contains("secret details"), "one line only: {body}");
        // A title the person gave is the title. A CLI that fails says what it said and that nothing was pushed.
        draft_pr_with(repo.path(), "nightly", "Fix the docs", "s", &path(bin.path())).expect("titled");
        assert!(std::fs::read_to_string(&record).expect("args").contains("Fix the docs"));
        let bad = tempfile::tempdir().expect("bad");
        fake_cli(bad.path(), "gh", 1, "must first push the current branch");
        let why = draft_pr_with(repo.path(), "nightly", "", "s", &path(bad.path())).expect_err("failed");
        assert!(why.contains("must first push") && why.contains("nothing is pushed"), "{why}");
        // Without gh, glab opens a merge request.
        let lab = tempfile::tempdir().expect("lab");
        let rec = fake_cli(lab.path(), "glab", 0, "https://example.test/mr/2");
        assert!(draft_pr_with(repo.path(), "nightly", "", "s", &path(lab.path())).expect("mr").contains("glab"));
        assert!(std::fs::read_to_string(rec).expect("args").starts_with("mr\ncreate\n--draft\n--yes"));
    }

    #[test]
    fn the_remotes_host_chooses_the_program_when_both_are_installed() {
        let (repo, bin) = (tempfile::tempdir().expect("r"), tempfile::tempdir().expect("b"));
        assert!(git_branch(repo.path(), "feature"));
        let path = std::env::join_paths([bin.path()]).expect("path");
        let gh = fake_cli(bin.path(), "gh", 0, "https://example.test/pr/1");
        assert!(git(repo.path(), &["remote", "add", "origin", "git@gitlab.com:o/r.git"]));
        let why = draft_pr_with(repo.path(), "n", "", "s", &path).expect_err("glab is not there");
        assert!(why.starts_with("not available") && why.contains("glab") && !gh.exists(), "{why}");
        let glab = fake_cli(bin.path(), "glab", 0, "https://example.test/mr/1");
        assert!(draft_pr_with(repo.path(), "n", "", "s", &path).expect("mr").contains("glab"));
        assert!(glab.exists() && !gh.exists());
        // A host of one's own, named in the setting.
        assert!(git(repo.path(), &["remote", "set-url", "origin", "https://git.example.com/o/r"]));
        let own = serde_json::json!({"git.example.com": "gitlab"});
        assert!(super::draft_pr_with(repo.path(), "n", "", "s", &path, &own).expect("mr").contains("glab"));
        assert!(!gh.exists());
    }
}
