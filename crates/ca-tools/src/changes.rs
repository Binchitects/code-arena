//! Which lines changed: of a file since the agent first wrote it in the session, from the copies kept for `/rewind`,
//! or of the branch, from git (what it has since it left the default branch, with what is not committed yet).

use std::path::Path;
use std::time::Duration;

use crate::checkpoints::Checkpoints;
use crate::code_index::affected::Changed;

/// How long one file's lines may take to compare.
const TIME: Duration = Duration::from_millis(200);

/// The lines of `new` that are not in `old`, from 1, both ends in. `beside`: a line taken out counts for the one that
/// stands in its place, so that what held it is known to have changed.
pub fn lines(old: &str, new: &str, beside: bool) -> Vec<(usize, usize)> {
    let diff = similar::TextDiff::configure().timeout(TIME).diff_lines(old, new);
    let count = new.lines().count().max(1);
    let mut out: Vec<(usize, usize)> = Vec::new();
    for op in diff.ops().iter().filter(|o| o.tag() != similar::DiffTag::Equal) {
        let r = op.new_range();
        let (a, b) = match (r.is_empty(), beside) {
            (true, false) => continue,
            (true, true) => ((r.start + 1).min(count), (r.start + 1).min(count)),
            _ => (r.start + 1, r.end),
        };
        match out.last_mut() {
            Some(l) if a <= l.1 + 1 => l.1 = l.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// The lines of `path` the agent changed in this session; `None`: all of them (it made the file, or what the file held
/// is not known).
pub fn since(kept: &Checkpoints, path: &Path) -> Option<Vec<(usize, usize)>> {
    let before = kept.original(path)??;
    let now = std::fs::read(path).ok()?;
    Some(lines(&String::from_utf8_lossy(&before), &String::from_utf8_lossy(&now), true))
}

/// What the agent changed in this session, of the files below `root` that are still there.
pub fn of_session(kept: &Checkpoints, root: &Path) -> Vec<Changed> {
    let mut out = Vec::new();
    for (path, before) in kept.originals() {
        let (Some(name), Ok(now)) = (ca_workspace::name_below(root, &path), std::fs::read(&path)) else { continue };
        let path = name.replace('\\', "/");
        let Some(before) = before else {
            out.push(Changed::whole(path));
            continue;
        };
        if before != now {
            let l = lines(&String::from_utf8_lossy(&before), &String::from_utf8_lossy(&now), false);
            out.push(Changed { path, lines: Some(l) });
        }
    }
    out
}

/// What the branch checked out in `root` changed below it since it left the default branch, with what is not committed:
/// the files that are there now. `since`: a commit or branch to compare with in the default branch's place.
pub async fn of_branch(root: &Path, since: Option<&str>) -> Result<Vec<Changed>, String> {
    use crate::commits::git;
    if crate::commits::top(root).await.is_none() {
        return Err("This folder is in no git repository, so what changed is not known.".into());
    }
    let base = match since {
        Some(s) if s.starts_with('-') => return Err(format!("{s:?} is no commit.")),
        Some(s) => git(root, &["merge-base", "HEAD", s], None).await?.trim().to_string(),
        None => {
            let mut base = None;
            for b in
                ["refs/remotes/origin/HEAD", "refs/remotes/origin/main", "refs/remotes/origin/master", "main", "master"]
            {
                if let Ok(b) = git(root, &["merge-base", "HEAD", b], None).await {
                    base = Some(b.trim().to_string());
                    break;
                }
            }
            base.unwrap_or_else(|| "HEAD".into())
        }
    };
    let args = [
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "--relative",
        "-U0",
        &base,
        "--",
        ".",
    ];
    // With no commit yet, everything there is new.
    let mut out = if git(root, &["rev-parse", "--verify", "-q", "HEAD"], None).await.is_ok() {
        of_diff(&git(root, &args, None).await?)
    } else {
        Vec::new()
    };
    let new = git(root, &["ls-files", "--others", "--exclude-standard", "-z", "--", "."], None).await?;
    out.extend(new.split('\0').filter(|p| !p.is_empty()).map(Changed::whole));
    Ok(out)
}

/// The files and lines a unified diff with no context adds or changes.
pub fn of_diff(diff: &str) -> Vec<Changed> {
    let mut out: Vec<Changed> = Vec::new();
    let (mut skip, mut heads) = (0usize, false);
    for l in diff.lines() {
        // Within a hunk every line is content, whatever it looks like.
        if skip > 0 && (l.starts_with('+') || l.starts_with('-')) {
            skip -= 1;
            continue;
        }
        if l.starts_with("diff --git ") {
            heads = true;
        } else if heads && let Some(p) = l.strip_prefix("+++ ") {
            heads = false;
            let p = p.trim_end_matches('\t');
            let p = p.strip_prefix('"').and_then(|p| p.strip_suffix('"')).unwrap_or(p);
            if let Some(p) = p.strip_prefix("b/") {
                out.push(Changed { path: p.to_string(), lines: Some(vec![]) });
            } else {
                // The file is gone: its hunks belong to none.
                out.push(Changed { path: String::new(), lines: Some(vec![]) });
            }
        } else if let Some((old, new)) = l.strip_prefix("@@ -").and_then(|r| r.split_once(" +")) {
            let two = |s: &str| {
                let s = s.split(' ').next().unwrap_or("");
                let (a, n) = s.split_once(',').unwrap_or((s, "1"));
                (a.parse::<usize>().unwrap_or(0), n.parse::<usize>().unwrap_or(0))
            };
            let ((_, gone), (at, n)) = (two(old), two(new));
            skip = gone + n;
            if let Some(Changed { lines: Some(lines), .. }) = out.last_mut() {
                lines.push((at.max(1), (at + n.saturating_sub(1)).max(1)));
            }
        }
    }
    out.retain(|c| !c.path.is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_new_lines_are_told_and_what_was_taken_out_beside_them() {
        assert_eq!(lines("a\nb\nc\n", "a\nB\nc\nd\ne\n", false), [(2, 2), (4, 5)]);
        assert_eq!(lines("a\nb\nc\n", "a\nc\n", false), []);
        assert_eq!(lines("a\nb\nc\n", "a\nc\n", true), [(2, 2)]);
        assert_eq!(lines("a\nb\n", "a\n", true), [(1, 1)], "within the file");
        assert_eq!(lines("a\n", "a\n", true), []);
    }

    #[test]
    fn a_diff_with_no_context_is_read_by_its_heads() {
        let d = "diff --git a/x.py b/x.py\nindex 1..2 100644\n--- a/x.py\n+++ b/x.py\n@@ -2 +2,2 @@ def a\n-old\n+++ new\n+more\n@@ -9,2 +10,0 @@\n-a\n-b\ndiff --git a/gone b/gone\n--- a/gone\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\ndiff --git a/b c b/b c\n--- a/b c\t\n+++ b/b c\t\n@@ -0,0 +1,3 @@\n+1\n+2\n+3\n";
        assert_eq!(
            of_diff(d),
            [
                Changed { path: "x.py".into(), lines: Some(vec![(2, 3), (10, 10)]) },
                Changed { path: "b c".into(), lines: Some(vec![(1, 3)]) },
            ]
        );
    }

    #[tokio::test]
    async fn a_branch_is_compared_with_where_it_left_the_default_one() {
        let d = tempfile::tempdir().expect("temp");
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "core.autocrlf=false"])
                .args(args)
                .current_dir(d.path())
                .output()
                .expect("git");
            assert!(ok.status.success(), "{args:?}: {}", String::from_utf8_lossy(&ok.stderr));
        };
        assert!(of_branch(d.path(), None).await.is_err() || crate::commits::top(d.path()).await.is_some());
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(d.path().join("a.py"), "1\n2\n3\n").expect("write");
        git(&["add", "-A"]);
        git(&["commit", "-qm", "one"]);
        git(&["checkout", "-qb", "work"]);
        std::fs::write(d.path().join("a.py"), "1\ntwo\n3\n").expect("write");
        git(&["commit", "-qam", "two"]);
        std::fs::write(d.path().join("a.py"), "1\ntwo\n3\n4\n").expect("write");
        std::fs::write(d.path().join("new.py"), "x\n").expect("write");
        let got = of_branch(d.path(), None).await.expect("read");
        assert_eq!(got, [Changed { path: "a.py".into(), lines: Some(vec![(2, 2), (4, 4)]) }, Changed::whole("new.py")]);
        assert!(of_branch(d.path(), Some("--output=x")).await.is_err());
    }

    #[test]
    fn the_sessions_changes_come_from_its_copies() {
        let d = tempfile::tempdir().expect("temp");
        let root = std::fs::canonicalize(d.path()).expect("real");
        let kept = Checkpoints::default();
        let owner = crate::Owner::Session(Some(1));
        kept.begin(1);
        for (n, before, now) in [("a.py", Some("1\n2\n"), "1\nx\n"), ("b.py", None, "n\n")] {
            let p = root.join(n);
            if let Some(b) = before {
                std::fs::write(&p, b).expect("write");
            }
            kept.before_write(&p, &owner);
            std::fs::write(&p, now).expect("write");
            kept.wrote(&p);
        }
        assert_eq!(
            of_session(&kept, &root),
            [Changed { path: "a.py".into(), lines: Some(vec![(2, 2)]) }, Changed::whole("b.py")]
        );
        assert_eq!(since(&kept, &root.join("a.py")), Some(vec![(2, 2)]));
        assert_eq!(since(&kept, &root.join("b.py")), None);
    }
}
