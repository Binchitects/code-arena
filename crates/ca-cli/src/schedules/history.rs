//! What a run left as data: how it ended, how long it took, the tokens it used, how fast the model wrote, what it cost,
//! how many files it changed and one line saying what came of it. Kept in the run's record (`stats`), read for
//! `code-arena schedule history NAME` and the history of the IDE's and the page's schedule form.
//!
//! The tokens, the cost and the speed are read from the run's session in the session store on this machine once the run
//! ended (the same turns `code-arena stats` sums); a field the store does not say is left out, never guessed. When no
//! store can be found (a portable copy moved, a store of a program that did not keep turns) the tokens are those the
//! run's own result line gave, and the speed and the cost are none. Files changed are those git saw differ before
//! and after the run in its folder (a file edited twice counts once; a folder that is not a git folder says none).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

/// A number that may be kept in a record that is compared whole.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Num(pub f64);

impl Eq for Num {}

/// What one run came to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stats {
    /// Milliseconds from its start to its end, as the run's record says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub took_ms: Option<u64>,
    #[serde(default)]
    pub prompt: u64,
    #[serde(default)]
    pub cached: u64,
    #[serde(default)]
    pub completion: u64,
    /// As the provider's usage said it (its own currency); none when it did not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<Num>,
    /// What the model wrote each second of the turns that measured it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tok_s: Option<Num>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<u32>,
    #[serde(default)]
    pub summary: String,
}

/// What a folder looked like to git: its head, and each file git lists as changed or new with its modified time and size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snap {
    head: Option<String>,
    files: BTreeMap<String, (u64, u64)>,
}

/// At most this many files are looked at.
const MOST: usize = 5000;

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

/// The folder as git sees it; none when it is not a git folder (or git is missing).
pub fn snapshot(folder: &Path) -> Option<Snap> {
    let status = git(folder, &["status", "--porcelain", "-z", "--untracked-files=all"])?;
    let head = git(folder, &["rev-parse", "HEAD"]).map(|h| h.trim().to_string());
    let mut files = BTreeMap::new();
    let mut parts = status.split('\0');
    while let Some(entry) = parts.next() {
        if entry.len() < 4 {
            continue;
        }
        // A rename lists its old name next.
        if entry.starts_with('R') || entry.as_bytes().get(1) == Some(&b'R') {
            parts.next();
        }
        let path = &entry[3..];
        let meta = std::fs::metadata(folder.join(path)).ok();
        let at = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as u64);
        files.insert(path.to_string(), (at, meta.map_or(0, |m| m.len())));
        if files.len() >= MOST {
            break;
        }
    }
    Some(Snap { head, files })
}

/// How many files differ between two looks: a file listed in one and not the other, or whose time or size is not the
/// same, and the files of the commits made between the two heads.
pub fn changed(folder: &Path, before: &Snap, after: &Snap) -> u32 {
    let mut paths: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
    for (p, v) in &after.files {
        if before.files.get(p) != Some(v) {
            paths.insert(p);
        }
    }
    for p in before.files.keys() {
        if !after.files.contains_key(p) {
            paths.insert(p);
        }
    }
    let mut n = paths.len();
    if let (Some(a), Some(b)) = (&before.head, &after.head)
        && a != b
        && let Some(list) = git(folder, &["diff", "--name-only", &format!("{a}..{b}")])
    {
        let more: Vec<&str> = list.lines().filter(|l| !paths.contains(l)).collect();
        n += more.len();
    }
    n as u32
}

/// Where the session store of the program whose settings are in `config` is: `data/` beside `config/` in a portable
/// copy (`CODE_ARENA_HOME`), else the system's own place when `config` is the system's own.
pub fn data_dir(config: &Path) -> Option<PathBuf> {
    if config.file_name().is_some_and(|n| n == "config")
        && let Some(p) = config.parent()
        && p.join("data").is_dir()
    {
        return Some(p.join("data"));
    }
    let env = ca_settings::Env::from_process();
    let var = |k: &str| env.get(k).map(PathBuf::from);
    let paths = ca_core::Paths::resolve(var("CODE_ARENA_HOME"), var("XDG_CONFIG_HOME"), var("XDG_DATA_HOME"));
    (paths.config == config).then_some(paths.data)
}

/// A session's turns summed: prompt, cached and completion tokens, the cost and the tokens a second.
pub type Summed = (u64, u64, u64, Option<f64>, Option<f64>);

/// The turns of a session, summed.
pub fn of_session(config: &Path, session: &str) -> Option<Summed> {
    let db = data_dir(config)?.join("sessions.db");
    if !db.is_file() {
        return None;
    }
    let store = ca_session::Store::open(&db).ok()?;
    let filter = ca_session::StatsFilter { session: Some(session.to_string()), ..Default::default() };
    let turns = store.turn_usages(&filter).ok()?;
    if turns.is_empty() {
        return None;
    }
    let mut t = crate::stats::Totals::default();
    for turn in &turns {
        t.add(&turn.usage);
    }
    Some((t.prompt, t.cached, t.completion, t.cost.map(|c| c.to_f64()), t.tokens_per_second()))
}

/// Whether a session has nothing in it to go on with: it was cut off before its first message was kept, or its work was
/// one of those whose prompt is no message (`/best`).
pub fn is_empty(config: &Path, session: &str) -> bool {
    let db = data_dir(config).map(|d| d.join("sessions.db")).filter(|db| db.is_file());
    let view = db.and_then(|db| ca_session::Store::open(&db).ok()).and_then(|s| s.model_view(session).ok());
    view.is_some_and(|v| v.messages.is_empty() && v.summary.is_none())
}

/// The line that says what came of a run: the first line of its answer (160 characters at most); when there is none,
/// the last line of its output.
pub fn summary_line(answer: Option<&str>, log: &Path) -> String {
    let cut = |t: &str| {
        let t = t.trim();
        let line: String = t.chars().take(160).collect();
        if line.chars().count() < t.chars().count() { format!("{line}…") } else { line }
    };
    if let Some(a) = answer.map(str::trim).filter(|a| !a.is_empty()) {
        let first = a.lines().find(|l| !l.trim().is_empty()).unwrap_or(a);
        return cut(first.trim_start_matches(['#', '*', '-', ' ']));
    }
    let text = std::fs::read(log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    text.lines().rev().find(|l| !l.trim().is_empty()).map(cut).unwrap_or_default()
}

/// A time as a short local date and clock.
fn when(t: i64) -> String {
    chrono::DateTime::from_timestamp(t, 0)
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

fn took(ms: u64) -> String {
    let s = ms.div_ceil(1000);
    if s < 60 { format!("{s}s") } else { format!("{}m{:02}s", s / 60, s % 60) }
}

fn tokens(n: u64) -> String {
    if n >= 10_000 { format!("{}k", n / 1000) } else { n.to_string() }
}

/// What the runs add up to: how many of them failed, and the averages of the ones that say.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Trend {
    pub runs: usize,
    pub failed: usize,
    pub avg_ms: Option<u64>,
    pub avg_cost: Option<f64>,
}

/// The ended runs that count (a dry run, one that waits or is taken up, and one still running do not).
fn counted(runs: &[super::Run], now: i64) -> impl Iterator<Item = &super::Run> {
    runs.iter().filter(move |r| {
        !r.dry
            && !r.live(now)
            && matches!(
                r.outcome,
                super::Outcome::Ok
                    | super::Outcome::Failed { .. }
                    | super::Outcome::Interrupted
                    | super::Outcome::Stopped
            )
    })
}

pub fn trend(runs: &[super::Run], now: i64) -> Trend {
    let counted: Vec<&super::Run> = counted(runs, now).collect();
    let failed = counted.iter().filter(|r| matches!(r.outcome, super::Outcome::Failed { .. })).count();
    let ms: Vec<u64> = counted
        .iter()
        .filter_map(|r| r.stats.as_ref()?.took_ms.or(r.ended.map(|e| ((e - r.started).max(0) as u64) * 1000)))
        .collect();
    let costs: Vec<f64> = counted.iter().filter_map(|r| r.stats.as_ref()?.cost.map(|c| c.0)).collect();
    Trend {
        runs: counted.len(),
        failed,
        avg_ms: (!ms.is_empty()).then(|| ms.iter().sum::<u64>() / ms.len() as u64),
        avg_cost: (!costs.is_empty()).then(|| costs.iter().sum::<f64>() / costs.len() as f64),
    }
}

/// The history as the command prints it: one line a run, newest last, then the trend.
pub fn render(name: &str, runs: &[super::Run], now: i64) -> String {
    if runs.is_empty() {
        return format!("{name} has not run yet.\n");
    }
    let mut out = format!("{name}: its last {} run(s)\n", runs.len());
    for r in runs {
        let mut parts = vec![format!("{}  {}", when(r.started), r.words(now))];
        if let Some(s) = &r.stats {
            if let Some(ms) = s.took_ms {
                parts.push(took(ms));
            }
            if s.prompt + s.completion > 0 {
                parts.push(format!("{} in, {} out", tokens(s.prompt), tokens(s.completion)));
            }
            if let Some(v) = s.tok_s {
                parts.push(format!("{:.0} tok/s", v.0));
            }
            if let Some(c) = s.cost {
                parts.push(format!("cost {:.4}", c.0));
            }
            if let Some(f) = s.files {
                parts.push(format!("{f} file(s) changed"));
            }
            if !s.summary.is_empty() {
                parts.push(format!("\"{}\"", s.summary));
            }
        }
        if r.dry {
            parts.push("dry run".into());
        }
        out.push_str(&format!("  {}\n", parts.join(" · ")));
        for a in &r.acted {
            out.push_str(&format!("      then: {a}\n"));
        }
    }
    let t = trend(runs, now);
    if t.runs > 0 {
        let mut line = format!("{} of {} ended run(s) failed ({}%)", t.failed, t.runs, t.failed * 100 / t.runs);
        if let Some(ms) = t.avg_ms {
            line.push_str(&format!(" · {} on average", took(ms)));
        }
        if let Some(c) = t.avg_cost {
            line.push_str(&format!(" · cost {c:.4} on average"));
        }
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// The history as data (`--json`, and the form's history): one object a run.
pub fn json(runs: &[super::Run], now: i64) -> serde_json::Value {
    let rows: Vec<serde_json::Value> = runs
        .iter()
        .map(|r| {
            let s = r.stats.clone().unwrap_or_default();
            serde_json::json!({
                "id": r.id, "started": r.started, "started_words": when(r.started), "ended": r.ended,
                "outcome": r.words(now), "ok": r.outcome == super::Outcome::Ok,
                "failed": matches!(r.outcome, super::Outcome::Failed { .. }),
                "took_ms": s.took_ms, "prompt": s.prompt, "cached": s.cached, "completion": s.completion,
                "cost": s.cost.map(|c| c.0), "tok_s": s.tok_s.map(|c| c.0), "files": s.files,
                "summary": s.summary, "dry": r.dry, "attempt": r.attempt, "then": r.acted,
            })
        })
        .collect();
    let t = trend(runs, now);
    serde_json::json!({
        "runs": rows,
        "trend": {"runs": t.runs, "failed": t.failed, "avg_ms": t.avg_ms, "avg_cost": t.avg_cost},
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: &str, started: i64, outcome: super::super::Outcome, stats: Option<Stats>) -> super::super::Run {
        super::super::Run {
            id: id.into(),
            runner: super::super::Proc { pid: 1, start: None },
            pid: None,
            started,
            ended: Some(started + 30),
            outcome,
            session: None,
            log: PathBuf::from("/nowhere"),
            question: None,
            mode: None,
            folder: None,
            calls: vec![],
            taken_up: None,
            attempt: None,
            dry: false,
            stats,
            acted: vec![],
            tools: vec![],
            answer: None,
            cut: false,
        }
    }

    #[test]
    fn a_summary_is_the_first_line_of_the_answer_or_the_last_of_the_output() {
        let dir = tempfile::tempdir().expect("dir");
        let log = dir.path().join("l.log");
        std::fs::write(&log, "working\nthe tests failed\n\n").expect("log");
        assert_eq!(summary_line(Some("## Two files need a fix\nmore"), &log), "Two files need a fix");
        assert_eq!(summary_line(Some("  \n"), &log), "the tests failed");
        assert_eq!(summary_line(None, &log), "the tests failed");
        assert_eq!(summary_line(None, &dir.path().join("none")), "");
        let long = "x".repeat(300);
        assert!(summary_line(Some(&long), &log).ends_with('…'));
    }

    #[test]
    fn trend_counts_ended_runs_only_and_averages_what_is_said() {
        use super::super::Outcome::{Failed, Ok, Running, Waiting};
        let st = |ms, cost| Some(Stats { took_ms: Some(ms), cost: Some(Num(cost)), ..Stats::default() });
        let mut dry = run("d", 1, Ok, None);
        dry.dry = true;
        let runs = vec![
            run("a", 10, Ok, st(10_000, 0.5)),
            run("b", 20, Failed { code: Some(1) }, st(30_000, 1.5)),
            run("c", 30, Waiting, None),
            dry,
            run("e", 40, Running, None),
        ];
        let t = trend(&runs, 10_000_000_000);
        assert_eq!((t.runs, t.failed, t.avg_ms), (2, 1, Some(20_000)));
        assert_eq!(t.avg_cost, Some(1.0));
        let text = render("n", &runs, 10_000_000_000);
        assert!(text.contains("1 of 2 ended run(s) failed (50%)"), "{text}");
        assert!(text.contains("failed (exit code 1)"));
        let j = json(&runs, 10_000_000_000);
        assert_eq!(j["runs"].as_array().map(Vec::len), Some(5));
        assert_eq!(j["runs"][0]["cost"], 0.5);
        assert_eq!(render("n", &[], 0), "n has not run yet.\n");
    }

    #[test]
    fn files_changed_are_those_that_differ_between_two_looks_in_a_git_folder() {
        let dir = tempfile::tempdir().expect("dir");
        assert!(snapshot(dir.path()).is_none(), "not a git folder");
        if !Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(["init", "-q"])
            .output()
            .is_ok_and(|o| o.status.success())
        {
            return;
        }
        std::fs::write(dir.path().join("keep"), "1").expect("file");
        let before = snapshot(dir.path()).expect("snap");
        std::fs::write(dir.path().join("new"), "1").expect("file");
        std::fs::write(dir.path().join("keep"), "22").expect("file");
        let after = snapshot(dir.path()).expect("snap");
        assert_eq!(changed(dir.path(), &before, &after), 2);
        assert_eq!(changed(dir.path(), &after, &after), 0);
    }

    #[test]
    fn the_store_is_looked_for_beside_a_portable_config_and_not_for_a_stranger() {
        let home = tempfile::tempdir().expect("dir");
        std::fs::create_dir_all(home.path().join("config")).expect("config");
        std::fs::create_dir_all(home.path().join("data")).expect("data");
        assert_eq!(data_dir(&home.path().join("config")), Some(home.path().join("data")));
        let other = tempfile::tempdir().expect("dir");
        assert_eq!(data_dir(other.path()), None);
        assert_eq!(of_session(other.path(), "s"), None);
    }
}
