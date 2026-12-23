//! `/review [BASE]`: the reviewer the IDE runs (`crate::review_run`), in this terminal. Its steps are said while it
//! works, then its findings, the worst first, each with its path and line. It only reads, and Ctrl+C stops it.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ca_agent::review::{Review, rank};

use super::{Keys, Working};
use crate::review_run::{Hear, Heard};
use crate::session::Prepared;
use crate::ui::Ui;

/// Runs it and says what it found. Gives what the model reads of it with the person's next message (none: it was
/// stopped, or found nothing to say).
pub(super) async fn run(
    base: &str,
    p: &mut Prepared,
    ui: Ui,
    keys: &mut Keys<'_>,
    working: Working<'_>,
) -> Option<String> {
    let base = Some(base.trim()).filter(|b| !b.is_empty()).map(str::to_string);
    crate::projects::settled(p).await;
    if let Some(why) = crate::projects::refusal(p) {
        ui.say(&ui.yellow(&why));
        return None;
    }
    // The model, the folder and the tools as they are now, not as the last turn left them.
    crate::session::refresh_crew(p, ui);
    let Some(crew) = p.crew.lock().ok().and_then(|c| c.clone()).map(ca_agent::task::Crew::without_team) else {
        ui.say(&ui.red("The reviewer cannot start: the session has no model set up."));
        return None;
    };
    static NUMBER: AtomicU64 = AtomicU64::new(1);
    let run = NUMBER.fetch_add(1, Ordering::Relaxed);
    let scope = ca_agent::review::scope_words(base.as_deref());
    ui.say(&ui.dim(&format!("Reviewing {scope}. It only reads; Ctrl+C stops it.")));
    let hear: Hear = Arc::new(move |heard| {
        let said = match heard {
            Heard::Step(text) => Some(text),
            Heard::Unchecked(why) => Some(ca_agent::reviewer::unchecked(&why)),
            Heard::Began(_) | Heard::Given { .. } => None,
        };
        if let Some(text) = said {
            let line: String = text.lines().next().unwrap_or_default().chars().take(120).collect();
            ui.say(&ui.dim(&format!("  ↳ {line}")));
        }
    });
    let dir = PathBuf::from(p.agent.ctx.workspace.cwd());
    let reviewing = crate::review_run::review(dir, base, &crew, run, &hear, || false);
    let Some(done) = keys.while_working(reviewing, working).await else {
        ui.say(&ui.yellow("The review was stopped."));
        return None;
    };
    match done {
        Ok(r) => {
            ui.say(&shown(&r, ui));
            if r.findings.is_empty() {
                return None;
            }
            ui.say(&ui.dim("The model reads these with your next message: say which to fix."));
            Some(told(&r, &scope, p.agent.ctx.result_chars))
        }
        Err(e) => {
            ui.say(&ui.red(&e));
            None
        }
    }
}

/// The findings, the worst first, then by path and line.
fn by_severity(r: &Review) -> Vec<&ca_agent::review::Finding> {
    let mut all: Vec<_> = r.findings.iter().collect();
    all.sort_by(|a, b| (rank(&a.severity), &a.path, a.line).cmp(&(rank(&b.severity), &b.path, b.line)));
    all
}

/// `1. error src/a.rs:12  what is wrong`, with why and the fix under it.
fn shown(r: &Review, ui: Ui) -> String {
    let mut out = Vec::new();
    if !r.summary.is_empty() {
        out.push(r.summary.clone());
    }
    if r.findings.is_empty() {
        out.push("Nothing found to fix.".into());
    }
    for (i, f) in by_severity(r).into_iter().enumerate() {
        let severity = match rank(&f.severity) {
            0 => ui.red(&f.severity),
            1 => ui.yellow(&f.severity),
            _ => ui.dim(&f.severity),
        };
        out.push(format!("{}. {severity} {}  {}", i + 1, ui.bold(&format!("{}:{}", f.path, f.line)), f.title));
        for part in [f.why.trim(), f.fix.trim()].into_iter().filter(|t| !t.is_empty()) {
            out.push(format!("   {}", part.replace('\n', "\n   ")));
        }
    }
    out.join("\n")
}

/// What the model reads of it, at most `most` characters: whole findings, the worst first.
fn told(r: &Review, scope: &str, most: usize) -> String {
    let mut out = format!("I had {scope} reviewed (/review). What it found, by number:");
    let all = by_severity(r);
    for (i, f) in all.iter().enumerate() {
        let line = format!("\n{}. {} {}:{} {} {} {}", i + 1, f.severity, f.path, f.line, f.title, f.why, f.fix);
        if out.chars().count() + line.chars().count() > most {
            out.push_str(&format!("\n({} more are not shown here.)", all.len() - i));
            break;
        }
        out.push_str(line.trim_end());
    }
    out
}

#[cfg(test)]
mod tests {
    use ca_agent::review::Finding;

    use super::*;

    fn review() -> Review {
        let f = |path: &str, line, severity: &str, title: &str| Finding {
            path: path.into(),
            line,
            severity: severity.into(),
            title: title.into(),
            why: "It shows on an empty list.".into(),
            ..Finding::default()
        };
        Review {
            verdict: "changes".into(),
            summary: "Two things.".into(),
            findings: vec![f("b.rs", 9, "info", "Name"), f("src/a.rs", 4, "error", "Panics")],
        }
    }

    #[test]
    fn the_findings_are_shown_worst_first_with_their_path_and_line() {
        let ui = Ui::capture();
        let said = shown(&review(), ui.ui);
        assert!(said.starts_with("Two things.\n1. error src/a.rs:4  Panics\n   It shows on"), "{said}");
        assert!(said.contains("\n2. info b.rs:9  Name"), "{said}");
        assert_eq!(shown(&Review::default(), ui.ui), "Nothing found to fix.");
    }

    #[test]
    fn what_the_model_reads_of_it_keeps_to_its_share_and_says_what_is_left_out() {
        let whole = told(&review(), "the changes", 16_000);
        assert!(whole.contains("1. error src/a.rs:4 Panics") && whole.contains("2. info b.rs:9"), "{whole}");
        let cut = told(&review(), "the changes", 140);
        assert!(cut.contains("src/a.rs:4") && cut.ends_with("(1 more are not shown here.)"), "{cut}");
    }
}
