//! A review of the changes run beside a session: the diff read, then the reviewer's passes over it.
//!
//! The passes are `ca_agent::reviewer`, its words and how its answer is read `ca_agent::review`; here is what git says
//! changed. Both faces of it share this: the IDE's review view (`ide_review`) and the terminal's `/review`
//! (`chat::review`).

use std::path::{Path, PathBuf};

use ca_agent::review::{self as engine, Changes, Focus, Review};
use ca_agent::reviewer::passes_over;
pub(crate) use ca_agent::reviewer::{Hear, Heard};
use ca_agent::task::Crew;

use crate::ide_git::git;

/// Reviews the changes in `dir` not committed yet, or the branch over `base`, for what `focus` says: at most
/// [`engine::LIMIT`] long. `run`
/// names it among the reviews of this process. Dropped, it stops; `stopped` says that the person asked it to between
/// its passes.
pub(crate) async fn review(
    dir: PathBuf,
    base: Option<String>,
    focus: Focus,
    crew: &Crew,
    run: u64,
    hear: &Hear,
    stopped: impl Fn() -> bool,
) -> Result<Review, String> {
    let scope = engine::scope_words(base.as_deref());
    let diff = tokio::task::spawn_blocking(move || diff_of(&dir, base.as_deref()))
        .await
        .unwrap_or_else(|e| Err(format!("The changes could not be read: {e}")))?;
    let of = Changes { focus, ..Changes::own(&scope, &diff) };
    match tokio::time::timeout(engine::LIMIT, passes_over(crew, run, hear, of, stopped)).await {
        Ok(r) => r,
        Err(_) => Err(format!("The review took longer than {} minutes and was stopped.", engine::LIMIT.as_secs() / 60)),
    }
}

/// Git's output as text, or none when it failed.
fn said(dir: &Path, args: &[&str]) -> Option<String> {
    git(dir, args, None).ok().map(|o| String::from_utf8_lossy(&o).trim().to_string())
}

fn has_ref(dir: &Path, name: &str) -> bool {
    git(dir, &["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")], None).is_ok()
}

/// The branch checked out (none: not on a branch, or not a repository).
pub(crate) fn current_branch(dir: &Path) -> Option<String> {
    said(dir, &["branch", "--show-current"]).filter(|b| !b.is_empty())
}

/// The branch a branch review is over by default: the remote's default branch (as a local branch when there is
/// one), else main, master, trunk or develop, whichever is there.
pub(crate) fn default_base(dir: &Path) -> Option<String> {
    if let Some(r) =
        said(dir, &["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"]).filter(|r| !r.is_empty())
    {
        let local = r.strip_prefix("origin/").unwrap_or(&r);
        return Some(if has_ref(dir, &format!("refs/heads/{local}")) { local.to_string() } else { r.clone() });
    }
    ["main", "master", "trunk", "develop"]
        .into_iter()
        .find(|b| has_ref(dir, &format!("refs/heads/{b}")))
        .map(str::to_string)
}

/// The most of a file git does not track yet that the diff shows.
const MOST_NEW: usize = 20_000;
/// The most files git does not track yet that the diff shows.
const MOST_NEW_FILES: usize = 100;

/// The start of a file, no more of it read than a diff shows.
fn head_of(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut text = Vec::new();
    std::fs::File::open(path).ok()?.take(MOST_NEW as u64).read_to_end(&mut text).ok()?;
    Some(text)
}

/// A file git does not track yet, as a diff that adds it (none: it is not text).
pub(crate) fn added(path: &str, text: &[u8]) -> Option<String> {
    if text.contains(&0) {
        return None;
    }
    let text = String::from_utf8_lossy(&text[..text.len().min(MOST_NEW)]);
    let lines: Vec<&str> = text.lines().collect();
    let mut d =
        format!("diff --git a/{path} b/{path}\nnew file\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{} @@\n", lines.len());
    for l in &lines {
        d.push('+');
        d.push_str(l);
        d.push('\n');
    }
    if text.len() == MOST_NEW {
        d.push_str("\\ (the rest of the file is not shown)\n");
    }
    Some(d)
}

/// The diff to review, its paths relative to the folder: the working tree against HEAD with the files git does not
/// track yet, or what the branch adds since it left `base`.
pub(crate) fn diff_of(dir: &Path, base: Option<&str>) -> Result<String, String> {
    if git(dir, &["rev-parse", "--show-toplevel"], None).is_err() {
        return Err("This folder is not in a git repository, so there are no changes to review.".into());
    }
    // No text conversion: a diff driver's `textconv` is a command the repository's settings name.
    let opts = ["--relative", "--no-ext-diff", "--no-textconv", "--no-color", "-M"];
    match base {
        Some(b) => {
            if !has_ref(dir, b) {
                return Err(format!("There is no branch {b} to review this branch over."));
            }
            let range = format!("{b}...HEAD");
            let mut args = vec!["diff"];
            args.extend(opts);
            args.push(&range);
            let d = git(dir, &args, None).map(|o| String::from_utf8_lossy(&o).into_owned())?;
            if d.trim().is_empty() {
                return Err(format!("This branch adds nothing over {b}."));
            }
            Ok(d)
        }
        None => {
            let mut args = vec!["diff"];
            args.extend(opts);
            // Before the first commit, what is staged is all there is to compare with.
            args.push(if has_ref(dir, "HEAD") { "HEAD" } else { "--cached" });
            let mut d = git(dir, &args, None).map(|o| String::from_utf8_lossy(&o).into_owned())?;
            let new = said(dir, &["ls-files", "--others", "--exclude-standard"]).unwrap_or_default();
            for path in new.lines().map(str::trim).filter(|p| !p.is_empty()).take(MOST_NEW_FILES) {
                if let Some(a) = head_of(&dir.join(path)).and_then(|t| added(path, &t)) {
                    d.push_str(&a);
                }
            }
            if d.trim().is_empty() {
                return Err("There are no changes to review: nothing differs from the last commit.".into());
            }
            Ok(d)
        }
    }
}
