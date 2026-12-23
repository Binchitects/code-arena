//! `code-arena docs --changed` and `/docs check`: the lines of the docs that name what a change took away
//! (`ca_tools::docs_check` finds them).

use std::path::Path;

use ca_tools::docs_check::{FileChange, Mention, changes, from_copies, mentions, said, since};
use ca_tools::{Context, commits};
use serde_json::json;

/// Exit code of `code-arena docs --changed` where something was found.
const FOUND: i32 = 1;
/// Exit code where the changes could not be read: not the one of a finding.
const FAILED: i32 = 2;

const NONE: &str = "No line of the docs mentions something this change removed, renamed or changed.";

/// `code-arena docs --changed [--base REF] [--json]`: 1 when something is found, 2 when it could not be looked for.
pub async fn command(cwd: Option<&Path>, changed: bool, base: Option<&str>, json: bool) -> anyhow::Result<i32> {
    if !changed {
        eprintln!(
            "code-arena docs --changed looks for docs that mention what the changes took away (--base REF: since REF)."
        );
        return Ok(FAILED);
    }
    let cwd = match cwd {
        Some(c) => c.to_path_buf(),
        None => std::env::current_dir()?,
    };
    match in_repository(&cwd, base.unwrap_or("HEAD")).await {
        Ok((_, found)) => {
            if json {
                let list = json!({"total": found.len(), "mentions": found});
                println!("{}", serde_json::to_string_pretty(&list)?);
            } else {
                println!("{}", if found.is_empty() { NONE.to_string() } else { said(&found) });
            }
            Ok(if found.is_empty() { 0 } else { FOUND })
        }
        Err(why) => {
            eprintln!("{why}");
            Ok(FAILED)
        }
    }
}

/// How many files with declarations changed since a commit, and the mentions of what they lost.
async fn in_repository(dir: &Path, base: &str) -> Result<(usize, Vec<Mention>), String> {
    let top = commits::top(dir).await.ok_or("This folder is in no git repository.")?;
    let files = since(&top, base).await?;
    looked(top, files).await
}

async fn looked(root: std::path::PathBuf, files: Vec<FileChange>) -> Result<(usize, Vec<Mention>), String> {
    let n = files.len();
    let found = tokio::task::spawn_blocking(move || mentions(&root, &changes(&files))).await;
    found.map(|f| (n, f)).map_err(|e| format!("The docs could not be looked through: {e}"))
}

/// Whether `/docs` is the chat's own: not when a command or a skill of the person's or the project's has that name.
pub fn is_ours(sources: &[ca_agent::library::Source]) -> bool {
    let lib = ca_agent::library::load(sources);
    !lib.commands.iter().any(|c| c.name == "docs") && !lib.skills.iter().any(|s| s.name == "docs")
}

/// `/docs check [BASE]`: what is not committed (or since BASE), else what the agent wrote in this session.
pub async fn slash(rest: &str, ctx: &Context) -> String {
    let words: Vec<&str> = rest.split_whitespace().collect();
    let base = match words.as_slice() {
        ["check"] => None,
        ["check", base] => Some(*base),
        _ => {
            return "/docs check looks for docs that mention what the changes removed, renamed or gave another signature. /docs check BASE looks at all since a branch, a tag or a commit.".into();
        }
    };
    let root = ctx.workspace.root().to_path_buf();
    let git = in_repository(&root, base.unwrap_or("HEAD")).await;
    let read = match (git, base) {
        (Ok((n, found)), _) if n > 0 => Ok((n, found)),
        (Err(why), Some(_)) => Err(why),
        // Nothing uncommitted, or no repository: what the session's own copies tell.
        (_, None) => looked(root.clone(), from_copies(&root, ctx.checkpoints.originals())).await,
        (Ok(none), Some(_)) => Ok(none),
    };
    match read {
        Ok((0, _)) => "No file with declarations has changed, so there is nothing to look for.".into(),
        Ok((_, found)) if found.is_empty() => NONE.into(),
        Ok((_, found)) => said(&found),
        Err(why) => why,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn sh(dir: &Path, args: &[&str]) {
        let o = std::process::Command::new("git").args(args).current_dir(dir).output().expect("git");
        assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
    }

    fn ctx(dir: &Path) -> Context {
        let ws = ca_workspace::Workspace::open(dir, &[]).expect("workspace");
        Context::new(Arc::new(ws), None, std::time::Duration::from_secs(30))
    }

    #[tokio::test]
    async fn the_exit_code_says_whether_something_was_found() {
        let d = tempfile::tempdir().expect("temp");
        let r = d.path();
        assert_eq!(command(Some(r), true, None, false).await.expect("ran"), FAILED, "no repository");
        assert_eq!(command(Some(r), false, None, false).await.expect("ran"), FAILED);
        sh(r, &["init", "-q", "-b", "main"]);
        sh(r, &["config", "user.email", "t@example.com"]);
        sh(r, &["config", "user.name", "T"]);
        std::fs::write(r.join("a.rs"), "pub fn draw_page() {}\n").expect("w");
        std::fs::write(r.join("a.md"), "Call draw_page.\n").expect("w");
        sh(r, &["add", "."]);
        sh(r, &["commit", "-qm", "start"]);
        assert_eq!(command(Some(r), true, None, false).await.expect("ran"), 0);
        std::fs::write(r.join("a.rs"), "pub fn paint_page() {}\n").expect("w");
        assert_eq!(command(Some(r), true, None, true).await.expect("ran"), FOUND);
        let said = slash("check", &ctx(r)).await;
        assert!(said.contains("a.md:1 mentions draw_page (renamed to paint_page)"), "{said}");
        // Committed on a branch: found over its base.
        sh(r, &["switch", "-qc", "side"]);
        sh(r, &["commit", "-qam", "rename"]);
        assert_eq!(command(Some(r), true, None, false).await.expect("ran"), 0);
        assert_eq!(command(Some(r), true, Some("main"), false).await.expect("ran"), FOUND);
        assert_eq!(command(Some(r), true, Some("nowhere"), false).await.expect("ran"), FAILED);
        assert!(slash("check main", &ctx(r)).await.contains("a.md:1"));
        assert!(slash("", &ctx(r)).await.starts_with("/docs check looks"));
        assert!(slash("check", &ctx(r)).await.starts_with("No file with declarations"));
    }

    #[tokio::test]
    async fn outside_a_repository_the_sessions_own_copies_tell() {
        let d = tempfile::tempdir().expect("temp");
        let c = ctx(d.path());
        let file = c.workspace.root().join("a.rs");
        std::fs::write(&file, "pub fn draw_page() {}\n").expect("w");
        std::fs::write(d.path().join("a.md"), "Call draw_page.\n").expect("w");
        c.checkpoints.begin(1);
        c.checkpoints.before_write(&file, &c.owner);
        std::fs::write(&file, "\n").expect("w");
        let said = slash("check", &c).await;
        assert!(said.contains("a.md:1 mentions draw_page (removed)"), "{said}");
    }
}
