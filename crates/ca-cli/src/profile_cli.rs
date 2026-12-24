//! `code-arena profile -- COMMAND` and `code-arena profile --compare A B`: where a command's time goes, or which of
//! two is faster (`ca_tools::profile` does both). It runs as the person's own command, outside any sandbox.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ca_tools::Context;
use ca_tools::profile::{Cmd, Profiler};

/// The person stops it when they have waited long enough.
const NO_LIMIT: Duration = Duration::from_secs(7 * 24 * 60 * 60);

pub async fn command(
    data: &Path,
    cwd: Option<&Path>,
    compare: &[String],
    runs: usize,
    words: &[String],
) -> anyhow::Result<i32> {
    let cwd = match cwd {
        Some(c) => c.to_path_buf(),
        None => std::env::current_dir()?,
    };
    let ws = ca_workspace::Workspace::open(&cwd, &[]).map_err(|e| anyhow::anyhow!("{}: {e}", cwd.display()))?;
    let ctx = Context::new(Arc::new(ws), None, NO_LIMIT);
    let p = Profiler::new(data);
    let out = match (compare, words) {
        ([a, b], []) => p.compare(a, b, runs, NO_LIMIT, &ctx).await,
        ([], []) => {
            eprintln!("Give the command after --: code-arena profile -- COMMAND. Or two to compare: --compare A B.");
            return Ok(2);
        }
        ([], words) => p.profile(&Cmd::Words(words.to_vec()), NO_LIMIT, &ctx).await,
        _ => {
            eprintln!("--compare takes two commands, each in quotes, and nothing after --.");
            return Ok(2);
        }
    };
    if out.is_error {
        eprintln!("{}", out.text);
        return Ok(1);
    }
    println!("{}", out.text);
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_command_or_two_to_compare_are_asked_for() {
        let d = tempfile::tempdir().expect("temp");
        let s = |w: &[&str]| w.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        let run = async |compare: &[&str], words: &[&str]| {
            command(d.path(), Some(d.path()), &s(compare), 2, &s(words)).await.expect("ran")
        };
        assert_eq!(run(&[], &[]).await, 2);
        assert_eq!(run(&["a", "b"], &["c"]).await, 2);
        assert_eq!(run(&["exit 0", "exit 0"], &[]).await, 0);
        assert_eq!(run(&["exit 0", "exit 3"], &[]).await, 1);
    }
}
