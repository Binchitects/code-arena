//! What a schedule's prompt may name, and ready schedules to start from.
//!
//! Variables, filled in when a run begins (never stored in the schedule, which keeps its prompt as written):
//! `{date}` today's date (`2026-12-17`, local), `{branch}` the folder's git branch, `{changed_files}` the files git
//! lists as changed (at most 40), `{previous_run_summary}` the end of the newest earlier run's output. A name that is
//! none of these is left as written, and `{{date}}` is written as the words `{date}`. A variable is looked up only
//! when the prompt has it.

use std::path::Path;
use std::process::{Command, Stdio};

/// The variables a prompt may use.
pub const VARIABLES: [&str; 4] = ["date", "branch", "changed_files", "previous_run_summary"];

/// How many changed files `{changed_files}` names.
const FILES: usize = 40;

/// How many characters of the earlier run's output `{previous_run_summary}` keeps (the end of it).
const SUMMARY: usize = 600;

/// Whether the prompt names a variable (so a program that does not know variables would send it as it stands).
pub fn uses_variables(prompt: &str) -> bool {
    pieces(prompt).any(|p| matches!(p, Piece::Var(_)))
}

enum Piece<'a> {
    Text(&'a str),
    Var(&'a str),
    /// `{{name}}`: the words `{name}`.
    Escaped(&'a str),
}

/// The prompt cut into text, variables and escaped variables.
fn pieces(prompt: &str) -> impl Iterator<Item = Piece<'_>> {
    let mut rest = prompt;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let Some(open) = rest.find('{') else { return Some(Piece::Text(std::mem::take(&mut rest))) };
        if open > 0 {
            let (text, tail) = rest.split_at(open);
            rest = tail;
            return Some(Piece::Text(text));
        }
        for name in VARIABLES {
            if let Some(tail) = rest.strip_prefix(&format!("{{{{{name}}}}}")) {
                rest = tail;
                return Some(Piece::Escaped(name));
            }
            if let Some(tail) = rest.strip_prefix(&format!("{{{name}}}")) {
                rest = tail;
                return Some(Piece::Var(name));
            }
        }
        let (text, tail) = rest.split_at(1);
        rest = tail;
        Some(Piece::Text(text))
    })
}

/// Where the values come from.
pub struct Context<'a> {
    pub folder: &'a Path,
    pub now: chrono::DateTime<chrono::Local>,
    /// The end of the newest earlier run's output, when there is one.
    pub previous: Option<String>,
}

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
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn branch(folder: &Path) -> String {
    // Also where nothing is committed yet (`rev-parse` has no branch to name then).
    match git(folder, &["symbolic-ref", "--short", "-q", "HEAD"]).map(|b| b.trim().to_string()) {
        Some(b) if !b.is_empty() => b,
        _ if git(folder, &["rev-parse", "--git-dir"]).is_some() => "(detached)".into(),
        _ => "(not a git folder)".into(),
    }
}

fn changed(folder: &Path) -> String {
    let Some(status) = git(folder, &["status", "--porcelain"]) else { return "(not a git folder)".into() };
    let files: Vec<&str> = status.lines().filter_map(|l| l.get(3..)).map(str::trim).filter(|f| !f.is_empty()).collect();
    match files.len() {
        0 => "(no changes)".into(),
        n if n > FILES => format!("{} and {} more", files[..FILES].join(", "), n - FILES),
        _ => files.join(", "),
    }
}

/// The prompt with its variables filled in.
pub fn expand(prompt: &str, cx: &Context) -> String {
    let mut out = String::with_capacity(prompt.len());
    for p in pieces(prompt) {
        match p {
            Piece::Text(t) => out.push_str(t),
            Piece::Escaped(n) => out.push_str(&format!("{{{n}}}")),
            Piece::Var("date") => out.push_str(&cx.now.format("%Y-%m-%d").to_string()),
            Piece::Var("branch") => out.push_str(&branch(cx.folder)),
            Piece::Var("changed_files") => out.push_str(&changed(cx.folder)),
            Piece::Var(_) => out.push_str(cx.previous.as_deref().unwrap_or("(this is its first run)")),
        }
    }
    out
}

/// The end of a run's output as `{previous_run_summary}` keeps it: trimmed, at most SUMMARY characters.
pub fn summary(log: &str) -> Option<String> {
    let t = log.trim();
    if t.is_empty() {
        return None;
    }
    let n = t.chars().count();
    Some(if n > SUMMARY { format!("...{}", t.chars().skip(n - SUMMARY).collect::<String>()) } else { t.to_string() })
}

/// How a template runs.
pub enum Timing {
    Cron(&'static str),
}

/// A ready schedule: what `code-arena schedule add NAME --template T` starts from. The person's own options replace
/// its timing and mode; their prompt words are added after its prompt.
pub struct Template {
    pub name: &'static str,
    pub about: &'static str,
    pub prompt: &'static str,
    pub timing: Timing,
    pub mode: &'static str,
    /// Only runs when the folder has changes.
    pub only_if_changes: bool,
}

/// The ready schedules. All read only (plan mode): none of them changes a file.
pub const TEMPLATES: [Template; 5] = [
    Template {
        name: "daily-review",
        about: "Each weekday morning: a review of the commits made since yesterday.",
        prompt: "Today is {date}; the branch is {branch}. Review the commits made since yesterday: say what changed, \
                 what looks risky, and what looks unfinished (a TODO added, a test removed, an error ignored). Keep it \
                 to a short list with file names. What the last review said: {previous_run_summary}",
        timing: Timing::Cron("0 9 * * 1-5"),
        mode: "plan",
        only_if_changes: false,
    },
    Template {
        name: "dependency-audit",
        about: "Each Monday: which dependencies are old or have known problems.",
        prompt: "Look at this project's dependency files and lockfiles (as of {date}). List the dependencies that are \
                 well behind their latest release or known to have security problems, using the project's own tools \
                 where they can be read without changing anything. Say which matter most and why. What the last audit \
                 said: {previous_run_summary}",
        timing: Timing::Cron("0 8 * * 1"),
        mode: "plan",
        only_if_changes: false,
    },
    Template {
        name: "flake-hunter",
        about: "Each night: tests that look likely to fail now and then.",
        prompt: "Read the tests and look for what makes a test fail now and then: sleeps and timeouts, files shared \
                 between tests, order that matters, the clock, the network, random values, ports left open. List each \
                 with its file and line and a way to fix it. Leave out what the last run already listed: \
                 {previous_run_summary}",
        timing: Timing::Cron("0 2 * * *"),
        mode: "plan",
        only_if_changes: true,
    },
    Template {
        name: "changelog-draft",
        about: "Each Friday: a draft of the changelog from the week's commits.",
        prompt: "Draft changelog entries for the commits of the past week (today is {date}, the branch is {branch}). \
                 Group them as added, changed and fixed, in plain words a user would understand, one line each. Print \
                 the draft; do not change any file. The last draft ended: {previous_run_summary}",
        timing: Timing::Cron("0 17 * * 5"),
        mode: "plan",
        only_if_changes: false,
    },
    Template {
        name: "stale-branches",
        about: "Each Monday: branches nobody has touched for a month.",
        prompt: "List the local and remote branches with no commit in the last 30 days (today is {date}): the branch, \
                 its last commit date and author, and whether it is already merged into the main branch. Do not delete \
                 anything; say which look safe to delete.",
        timing: Timing::Cron("0 9 * * 1"),
        mode: "plan",
        only_if_changes: false,
    },
];

pub fn find(name: &str) -> Option<&'static Template> {
    TEMPLATES.iter().find(|t| t.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cx(folder: &Path) -> Context<'_> {
        use chrono::TimeZone as _;
        Context {
            folder,
            now: chrono::Local.with_ymd_and_hms(2026, 12, 17, 9, 0, 0).single().expect("t"),
            previous: None,
        }
    }

    #[test]
    fn variables_are_filled_in_and_the_rest_is_left_alone() {
        let dir = tempfile::tempdir().expect("dir");
        let c = Context { previous: Some("all fine".into()), ..cx(dir.path()) };
        assert_eq!(expand("on {date}: {previous_run_summary}", &c), "on 2026-12-17: all fine");
        assert_eq!(expand("{unknown} {} { date } {{date}} {date", &c), "{unknown} {} { date } {date} {date");
        assert_eq!(expand("json: {\"a\": 1}", &c), "json: {\"a\": 1}");
        assert_eq!(expand("{branch}", &cx(dir.path())), "(not a git folder)");
        assert_eq!(expand("{previous_run_summary}", &cx(dir.path())), "(this is its first run)");
        assert!(uses_variables("a {date}") && !uses_variables("a {{date}} {x}") && !uses_variables("plain"));
    }

    #[test]
    fn the_changed_files_and_the_branch_come_from_git() {
        let dir = tempfile::tempdir().expect("dir");
        let g = |args: &[&str]| Command::new("git").arg("-C").arg(dir.path()).args(args).output().expect("git");
        if !g(&["init", "-q", "-b", "trunk"]).status.success() {
            return;
        }
        assert_eq!(expand("{branch} / {changed_files}", &cx(dir.path())), "trunk / (no changes)");
        std::fs::write(dir.path().join("a.txt"), "x").expect("a");
        std::fs::write(dir.path().join("b.txt"), "x").expect("b");
        assert_eq!(expand("{changed_files}", &cx(dir.path())), "a.txt, b.txt");
        for i in 0..45 {
            std::fs::write(dir.path().join(format!("f{i:02}")), "x").expect("f");
        }
        let said = expand("{changed_files}", &cx(dir.path()));
        assert!(said.ends_with("and 7 more"), "{said}");
    }

    #[test]
    fn a_summary_is_the_end_of_the_output() {
        assert_eq!(summary("  \n "), None);
        assert_eq!(summary("short\n").as_deref(), Some("short"));
        let long = format!("{}END", "x".repeat(2000));
        let s = summary(&long).expect("summary");
        assert!(s.starts_with("...") && s.ends_with("END") && s.chars().count() == SUMMARY + 3);
    }

    #[test]
    fn the_ready_schedules_are_five_read_only_ones_with_cron_times_that_come() {
        assert_eq!(TEMPLATES.len(), 5);
        for t in &TEMPLATES {
            assert_eq!(t.mode, "plan", "{}", t.name);
            let Timing::Cron(c) = t.timing;
            let cron = super::super::cron::Cron::parse(c).expect(t.name);
            assert!(cron.next_after(1_800_000_000, &super::super::cron::Local).is_some());
            assert!(find(t.name).is_some());
            assert!(!t.about.is_empty() && t.prompt.len() > 80);
            for p in pieces(t.prompt) {
                if let Piece::Var(v) = p {
                    assert!(VARIABLES.contains(&v));
                }
            }
        }
        assert!(find("nope").is_none());
    }
}
