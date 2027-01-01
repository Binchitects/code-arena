//! Commits the model groups: `/commit` (all of the working tree's changes), and with `git.autoCommit` the turn's own
//! changes after each turn (the files it wrote, minus those that held the person's own changes when it began). The
//! groups are shown first (`git.autoCommit.review`, on): `/commit yes` makes them, `/commit no` drops them.
//!
//! Where the project keeps a changelog and the changes are of code, one entry for it is shown with them, and goes in
//! with the last commit. `/commit no changelog` leaves it out, and none is offered in the session after a no
//! (`/commit changelog` asks for one again).

use std::collections::HashSet;
use std::path::Path;
use std::sync::{LazyLock, Mutex};

use ca_agent::changelog::{self, Entry, Log};
use ca_tools::commits::{self, Hunk};

use crate::session::Prepared;

/// Commits proposed, waiting for the person's word.
pub struct Pending {
    pub top: std::path::PathBuf,
    pub hunks: Vec<Hunk>,
    pub groups: Vec<ca_agent::commits::Group>,
    /// An entry for the changelog, and the changelog as it was when it was written.
    pub entry: Option<(Log, Entry)>,
    /// Files left out (a secret, build output), with why.
    pub left: Vec<String>,
}

/// The sessions whose person said no to an entry.
static NO_ENTRY: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

/// Whether an entry may still be offered in a session.
pub(crate) fn entry_wanted(session: &str) -> bool {
    !NO_ENTRY.lock().unwrap_or_else(|e| e.into_inner()).contains(session)
}

/// Keeps that the person wants none in this session, or wants one again.
pub(crate) fn want_entry(session: &str, wanted: bool) {
    let mut all = NO_ENTRY.lock().unwrap_or_else(|e| e.into_inner());
    if wanted {
        all.remove(session);
    } else {
        all.insert(session.to_string());
    }
}

/// The repository's changelog, when an entry for these changed files is missing in it: none where it has changes of
/// its own that are not committed, which are the person's, or where git does not keep it (one that is ignored).
async fn changelog_for(top: &Path, files: &[&str]) -> Option<Log> {
    let tags = commits::git(top, &["tag", "--list"], None).await.unwrap_or_default();
    let log = Log::find(top, &tags.lines().map(str::to_string).collect::<Vec<_>>())?;
    let kept = commits::git(top, &["ls-files", "--", &format!(":(literal){}", log.path)], None).await.ok()?;
    let clean = !kept.trim().is_empty() && !commits::changed(top).await.ok()?.contains(&log.path);
    (clean && changelog::wants(files, &log)).then_some(log)
}

/// Puts an entry in the changelog; an error when the file is not what the entry was written for.
pub(crate) fn write_entry(top: &Path, log: &Log, entry: &Entry) -> Result<(), String> {
    let file = top.join(&log.path);
    if std::fs::read_to_string(&file).ok().as_deref() != Some(log.text()) {
        return Err(format!("{} has changed since, so the entry was not added.", log.path));
    }
    ca_core::durable::write(&file, log.with(entry).as_bytes()).map_err(|e| format!("{} was not written: {e}", log.path))
}

/// The working tree's changes now, relative to the repository's top (for a turn's own changes: what was there first).
pub async fn dirty(p: &Prepared) -> Vec<String> {
    let Some(top) = commits::top(p.agent.ctx.workspace.root()).await else { return vec![] };
    commits::changed(&top).await.unwrap_or_default()
}

/// The model's commits for `files` (all changes when none are named), with an entry for the changelog when `shown`: they
/// are shown to the person before they are made.
pub async fn propose(p: &Prepared, files: Option<Vec<String>>, what: &str, shown: bool) -> Result<Pending, String> {
    let top = commits::top(p.agent.ctx.workspace.root()).await.ok_or("This folder is in no git repository.")?;
    if let Some(op) = commits::in_progress(&top).await {
        return Err(format!("git is in the middle of {op}: Code Arena commits nothing until it is done."));
    }
    if p.agent.ctx.jobs.as_ref().is_some_and(|j| j.list().iter().any(|i| i.running)) {
        return Err("Commands of the session still run (/jobs): Code Arena commits once they end.".into());
    }
    // No secret and no build output goes in a commit made for the person, whoever proposed it.
    let (hunks, left) = ca_agent::commits::keep_fit(commits::hunks(&top, files.as_deref()).await?);
    if hunks.is_empty() {
        return Err(if left.is_empty() {
            "Nothing to commit.".into()
        } else {
            format!("Nothing to commit: {} is left out.", left.join(", "))
        });
    }
    let subjects = commits::subjects(&top, 20).await;
    let log = if shown && entry_wanted(&p.session) {
        let mut names: Vec<&str> = hunks.iter().map(|h| h.file.as_str()).collect();
        names.dedup();
        changelog_for(&top, &names).await
    } else {
        None
    };
    // The person's own words: no message is, or holds, any of them.
    let prompts = p
        .agent
        .history
        .iter()
        .enumerate()
        .filter(|(i, m)| m.role == ca_llm::Role::User && !p.agent.notes.get(*i).copied().unwrap_or(false))
        .map(|(_, m)| m.content.clone())
        .rev()
        .take(8)
        .collect();
    let rules = ca_agent::commits::Rules { prompts, trailer: p.commit_trailer };
    let (groups, entry) = ca_agent::commits::propose(
        &p.agent.gateway,
        &p.agent.model,
        &hunks,
        &subjects,
        what,
        log.as_ref(),
        &p.sources,
        &rules,
    )
    .await;
    Ok(Pending { top, hunks, groups, entry: log.zip(entry), left })
}

pub fn show(pending: &Pending, ui: crate::ui::Ui) -> String {
    let mut out = Vec::new();
    for (i, g) in pending.groups.iter().enumerate() {
        let files: Vec<&str> = {
            let mut f: Vec<&str> =
                pending.hunks.iter().filter(|h| g.hunks.contains(&h.id)).map(|h| h.file.as_str()).collect();
            f.dedup();
            f
        };
        out.push(format!("{}. {}", i + 1, ui.bold(g.message.lines().next().unwrap_or(""))));
        for l in g.message.lines().skip(1).filter(|l| !l.trim().is_empty()) {
            out.push(ui.dim(&format!("   {l}")));
        }
        out.push(ui.dim(&format!("   {} ({} hunks)", files.join(", "), g.hunks.len())));
    }
    if !pending.left.is_empty() {
        out.push(ui.dim(&format!("Left out: {}.", pending.left.join(", "))));
    }
    if let Some((log, entry)) = &pending.entry {
        let of = if entry.section.is_empty() { String::new() } else { format!(", under {}", entry.section) };
        out.push(format!("In {}{of}, with the last commit:", ui.bold(&log.path)));
        out.push(log.written(entry).lines().map(|l| format!("   {l}")).collect::<Vec<_>>().join("\n"));
    }
    out.join("\n")
}

/// How the shown ones are answered.
fn how(pending: &Pending) -> &'static str {
    if pending.entry.is_some() {
        "/commit yes makes them; /commit no drops them; /commit no changelog leaves the entry out."
    } else {
        "/commit yes makes them; /commit no drops them."
    }
}

/// The groups made, in order; a PreCommit hook (or git's own hook) that refuses stops the series there.
pub async fn make(p: &Prepared, pending: &Pending) -> String {
    let mut said = Vec::new();
    for (i, g) in pending.groups.iter().enumerate() {
        let hunks: Vec<&Hunk> = pending.hunks.iter().filter(|h| g.hunks.contains(&h.id)).collect();
        if p.agent.hooks.has("PreCommit") {
            let files: Vec<&str> = hunks.iter().map(|h| h.file.as_str()).collect();
            let h = p.agent.hooks.run("PreCommit", "", serde_json::json!({"message": g.message, "files": files})).await;
            if let Some(why) = h.block {
                said.push(format!(
                    "A PreCommit hook stopped commit {} ({}): {why}",
                    i + 1,
                    g.message.lines().next().unwrap_or("")
                ));
                break;
            }
        }
        // The entry goes in with the last one, when all before it were made.
        let entry = pending.entry.as_ref().filter(|_| i + 1 == pending.groups.len());
        match commit_with(
            &pending.top,
            hunks,
            &g.message,
            entry,
            p.commit_trailer.then_some(p.session.as_str()),
            &mut said,
        )
        .await
        {
            Ok(sha) => said.push(format!("{sha} {}", g.message.lines().next().unwrap_or(""))),
            Err(e) => {
                said.push(format!("Commit {} was not made: {e}", i + 1));
                break;
            }
        }
    }
    said.join("\n")
}

/// One commit made, the changelog's entry in it where one is given. The changelog is as it was when the commit is not
/// made, and left alone (`said` tells) when it changed since the entry was written.
async fn commit_with(
    top: &Path,
    mut hunks: Vec<&Hunk>,
    message: &str,
    entry: Option<&(Log, Entry)>,
    trailer: Option<&str>,
    said: &mut Vec<String>,
) -> Result<String, String> {
    let Some((log, entry)) = entry else { return commits::commit(top, &hunks, message, trailer).await };
    let whole = Hunk {
        id: "changelog".into(),
        file: log.path.clone(),
        header: String::new(),
        body: String::new(),
        whole_file: true,
    };
    let added = write_entry(top, log, entry);
    match &added {
        Ok(()) => hunks.push(&whole),
        Err(e) => said.push(e.clone()),
    }
    let made = commits::commit(top, &hunks, message, trailer).await;
    if made.is_err() && added.is_ok() {
        let _ = ca_core::durable::write(&top.join(&log.path), log.text().as_bytes());
        // Nor staged, for a commit the person makes by hand next.
        let _ = commits::git(top, &["reset", "-q", "--", &log.path], None).await;
    }
    made
}

/// `/commit`, `/commit yes`, `/commit no`.
pub async fn command(rest: &str, p: &mut Prepared, ui: crate::ui::Ui) -> String {
    match rest {
        "yes" => match p.pending_commits.take() {
            Some(pending) => make(p, &pending).await,
            None => "No commits wait: /commit proposes them.".into(),
        },
        "no" => match p.pending_commits.take() {
            Some(dropped) => {
                if dropped.entry.is_some() {
                    want_entry(&p.session, false);
                }
                "Dropped: nothing was committed.".into()
            }
            None => "No commits wait.".into(),
        },
        "no changelog" => {
            want_entry(&p.session, false);
            let said =
                "No entry for the changelog, and none is offered in this session (/commit changelog asks again).";
            match &mut p.pending_commits {
                Some(pending) => {
                    pending.entry = None;
                    format!("{said}\n{}\n{}", show(pending, ui), ui.dim(how(pending)))
                }
                None => said.into(),
            }
        }
        _ => {
            if rest == "changelog" {
                want_entry(&p.session, true);
            }
            match propose(p, None, "Group all of the working tree's changes into commits.", true).await {
                Ok(pending) => {
                    let shown = format!("{}\n{}", show(&pending, ui), ui.dim(how(&pending)));
                    p.pending_commits = Some(pending);
                    shown
                }
                Err(e) => e,
            }
        }
    }
}

/// Why nothing is committed after a turn while a check of its work is known to fail (`None`: nothing holds it back).
fn held_for_failing(failing: Option<&str>) -> Option<String> {
    failing.map(|check| {
        format!("Not committed: `{check}` failed and has not passed since. /commit makes the commits once it does, or when you ask.")
    })
}

/// After a turn, with `git.autoCommit` on: its own changes proposed (shown first when `git.autoCommit.review` is on).
pub async fn after_turn(
    p: &mut Prepared,
    wrote: &[std::path::PathBuf],
    dirty_before: &[String],
    review: bool,
    failing: Option<&str>,
    ui: crate::ui::Ui,
) -> Option<String> {
    // A check for the turn's work is known to fail: nothing is committed (when-to-commit: tests pass first).
    if let Some(said) = held_for_failing(failing) {
        return Some(said);
    }
    let top = commits::top(p.agent.ctx.workspace.root()).await?;
    let now = commits::changed(&top).await.ok()?;
    let own: Vec<String> =
        commits::names(&top, wrote).into_iter().filter(|r| now.contains(r) && !dirty_before.contains(r)).collect();
    if own.is_empty() {
        return None;
    }
    match propose(p, Some(own), "Group the changes the last turn made into commits.", review).await {
        Ok(pending) if review => {
            let shown = format!("{}\n{}", show(&pending, ui), ui.dim(how(&pending)));
            p.pending_commits = Some(pending);
            Some(format!("The turn's changes, as commits:\n{shown}"))
        }
        Ok(pending) => Some(make(p, &pending).await),
        Err(e) => Some(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "# Changelog\n\n## [Unreleased]\n\n### Added\n\n- A list.\n";

    fn git(dir: &Path, args: &[&str]) -> String {
        let o = std::process::Command::new("git").args(args).current_dir(dir).output().expect("git");
        assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    fn repo() -> tempfile::TempDir {
        let d = tempfile::tempdir().expect("temp");
        let r = d.path();
        git(r, &["init", "-q"]);
        for (k, v) in [("user.email", "t@example.com"), ("user.name", "T"), ("core.autocrlf", "false")] {
            git(r, &["config", k, v]);
        }
        std::fs::write(r.join("CHANGELOG.md"), LOG).expect("write");
        std::fs::write(r.join("a.rs"), "fn a() {}\n").expect("write");
        git(r, &["add", "."]);
        git(r, &["commit", "-qm", "start"]);
        d
    }

    fn entry() -> Entry {
        Entry { section: "Added".into(), text: "A search.".into() }
    }

    #[test]
    fn nothing_is_committed_while_a_check_of_the_turns_work_fails_and_the_way_is_free_once_it_passes() {
        let said = held_for_failing(Some("cargo test")).expect("held");
        assert!(said.contains("Not committed") && said.contains("`cargo test`") && said.contains("/commit"), "{said}");
        assert_eq!(held_for_failing(None), None);
    }

    #[tokio::test]
    async fn an_entry_is_offered_for_code_only_and_not_where_the_changelog_is_changed_already() {
        let d = repo();
        assert!(changelog_for(d.path(), &["a.rs"]).await.is_some());
        assert!(changelog_for(d.path(), &["docs/a.md"]).await.is_none());
        assert!(changelog_for(d.path(), &["tests/a.rs"]).await.is_none());
        assert!(changelog_for(d.path(), &["a.rs", "CHANGELOG.md"]).await.is_none());
        std::fs::write(d.path().join("CHANGELOG.md"), format!("{LOG}- Mine.\n")).expect("write");
        assert!(changelog_for(d.path(), &["a.rs"]).await.is_none());
        // One git ignores could not be committed.
        git(d.path(), &["rm", "-q", "--cached", "CHANGELOG.md"]);
        std::fs::write(d.path().join(".gitignore"), "CHANGELOG.md\n").expect("write");
        git(d.path(), &["add", ".gitignore"]);
        git(d.path(), &["commit", "-qm", "ignored"]);
        assert!(changelog_for(d.path(), &["a.rs"]).await.is_none());
    }

    #[tokio::test]
    async fn the_entry_goes_in_with_the_commit_and_is_taken_back_when_it_is_not_made() {
        let d = repo();
        let top = commits::top(d.path()).await.expect("top");
        std::fs::write(top.join("a.rs"), "fn b() {}\n").expect("write");
        let hunks = commits::hunks(&top, None).await.expect("hunks");
        let log = changelog_for(&top, &["a.rs"]).await.expect("changelog");
        let given = (log, entry());
        let mut said = Vec::new();
        // Whoever has the file open goes on reading the old text whole: another file takes its place, both times.
        #[cfg(unix)]
        let id = || {
            use std::os::unix::fs::MetadataExt as _;
            std::fs::metadata(top.join("CHANGELOG.md")).expect("there").ino()
        };
        #[cfg(unix)]
        let held = std::fs::File::open(top.join("CHANGELOG.md")).expect("open");
        #[cfg(unix)]
        let first = id();
        #[cfg(unix)]
        {
            write_entry(&top, &given.0, &given.1).expect("written");
            let mut old = String::new();
            std::io::Read::read_to_string(&mut &held, &mut old).expect("read");
            assert_eq!(old, LOG, "written over in place");
            std::fs::write(top.join("CHANGELOG.md"), LOG).expect("write");
        }
        #[cfg(unix)]
        let (second, again) = (id(), std::fs::File::open(top.join("CHANGELOG.md")).expect("open"));
        // A setting git does not know the value of: it makes no commit with it.
        git(&top, &["config", "commit.cleanup", "no-such-way"]);
        let made = commit_with(&top, hunks.iter().collect(), "feat: a search", Some(&given), None, &mut said).await;
        assert!(made.is_err(), "{made:?}");
        assert_eq!(std::fs::read_to_string(top.join("CHANGELOG.md")).expect("read"), LOG);
        // Both are open still, so neither's number went to another file.
        #[cfg(unix)]
        {
            assert!(![first, second].contains(&id()), "taken back in place");
            drop((held, again));
        }
        assert_eq!(git(&top, &["status", "--porcelain", "--", "CHANGELOG.md"]), "");
        git(&top, &["config", "--unset", "commit.cleanup"]);
        commit_with(&top, hunks.iter().collect(), "feat: a search", Some(&given), None, &mut said).await.expect("made");
        assert_eq!(said, Vec::<String>::new());
        assert_eq!(git(&top, &["show", "HEAD:CHANGELOG.md"]), format!("{LOG}- A search."));
        assert_eq!(git(&top, &["status", "--porcelain"]), "");
        // Changed since: left alone, and the commit is made all the same.
        std::fs::write(top.join("a.rs"), "fn c() {}\n").expect("write");
        let hunks = commits::hunks(&top, None).await.expect("hunks");
        commit_with(&top, hunks.iter().collect(), "feat: c", Some(&given), None, &mut said).await.expect("made");
        assert!(said[0].contains("has changed since"), "{said:?}");
        assert_eq!(git(&top, &["show", "--name-only", "--format=", "HEAD"]), "a.rs");
    }

    #[test]
    fn it_is_shown_with_the_commits_and_a_no_is_kept_for_the_session() {
        let log = Log::of("CHANGELOG.md", LOG, &[]).expect("changelog");
        let group = ca_agent::commits::Group { message: "feat: a search".into(), hunks: vec![] };
        let mut p =
            Pending { top: "/w".into(), hunks: vec![], groups: vec![group], entry: Some((log, entry())), left: vec![] };
        let shown = show(&p, crate::ui::Ui::capture().ui);
        assert!(shown.contains("CHANGELOG.md") && shown.contains("- A search."), "{shown}");
        assert!(how(&p).contains("/commit no changelog"));
        p.entry = None;
        assert!(!how(&p).contains("changelog"));
        assert!(entry_wanted("s-1"));
        want_entry("s-1", false);
        assert!(!entry_wanted("s-1") && entry_wanted("s-2"));
        want_entry("s-1", true);
        assert!(entry_wanted("s-1"));
    }
}
