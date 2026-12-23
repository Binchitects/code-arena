//! `/review [security] [BASE]`: the reviewer the IDE runs (`crate::review_run`), in this terminal. Its steps are said while it
//! works, then its findings, the worst first, each with its path and line. It only reads, and Ctrl+C stops it.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ca_agent::review::{Focus, Review, rank, security};

use super::{Keys, Working};
use crate::review_run::{Hear, Heard};
use crate::session::Prepared;
use crate::ui::Ui;

/// What is looked for, and the branch it is over: `security` first is the kind of review, and a branch of that name is
/// meant by `refs/heads/security`.
fn asked(words: &str) -> (Focus, Option<String>) {
    let words = words.trim();
    let (first, rest) = words.split_once(char::is_whitespace).unwrap_or((words, ""));
    let focus = Focus::named(Some(first));
    let base = if focus == Focus::Security { rest.trim() } else { words };
    (focus, Some(base).filter(|b| !b.is_empty()).map(str::to_string))
}

/// Runs it and says what it found. Gives what the model reads of it with the person's next message (none: it was
/// stopped, or found nothing to say).
pub(super) async fn run(
    words: &str,
    p: &mut Prepared,
    ui: Ui,
    keys: &mut Keys<'_>,
    working: Working<'_>,
) -> Option<String> {
    let (focus, base) = asked(words);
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
    ui.say(&ui.dim(&format!("Reviewing {scope}{}. It only reads; Ctrl+C stops it.", focus.words())));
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
    let reviewing = crate::review_run::review(dir, base, focus, &crew, run, &hear, || false);
    let Some(done) = keys.while_working(reviewing, working).await else {
        ui.say(&ui.yellow("The review was stopped."));
        return None;
    };
    match done {
        Ok(r) => {
            ui.say(&shown(&r, focus, ui));
            if focus == Focus::Security {
                ui.say(&ui.dim(security::NO_SCAN));
            }
            if r.findings.is_empty() {
                return None;
            }
            ui.say(&ui.dim("The model reads these with your next message: say which to fix."));
            Some(told(&r, focus, &scope, p.agent.ctx.result_chars))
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
fn shown(r: &Review, focus: Focus, ui: Ui) -> String {
    let mut out = Vec::new();
    if !r.summary.is_empty() {
        out.push(r.summary.clone());
    }
    if r.findings.is_empty() {
        out.push(focus.nothing().into());
    }
    for (i, f) in by_severity(r).into_iter().enumerate() {
        let severity = match rank(&f.severity) {
            0 => ui.red(&f.severity),
            1 => ui.yellow(&f.severity),
            _ => ui.dim(&f.severity),
        };
        out.push(format!("{}. {severity} {}  {}", i + 1, ui.bold(&format!("{}:{}", f.path, f.line)), f.title));
        out.extend(f.parts().iter().map(|part| format!("   {}", part.replace('\n', "\n   "))));
    }
    out.join("\n")
}

/// What the model reads of it, at most `most` characters: whole findings, the worst first.
fn told(r: &Review, focus: Focus, scope: &str, most: usize) -> String {
    let mut out = format!("I had {scope} reviewed{} (/review). What it found, by number:", focus.words());
    let all = by_severity(r);
    for (i, f) in all.iter().enumerate() {
        let line = format!("\n{}. {} {}:{} {} {}", i + 1, f.severity, f.path, f.line, f.title, f.parts().join(" "));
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
        let said = shown(&review(), Focus::All, ui.ui);
        assert!(said.starts_with("Two things.\n1. error src/a.rs:4  Panics\n   It shows on"), "{said}");
        assert!(said.contains("\n2. info b.rs:9  Name"), "{said}");
        assert_eq!(shown(&Review::default(), Focus::All, ui.ui), "Nothing found to fix.");
    }

    #[test]
    fn security_first_is_the_kind_of_review_and_the_rest_is_the_branch() {
        let of = |w: &str| asked(w);
        assert_eq!(of(""), (Focus::All, None));
        assert_eq!(of(" main "), (Focus::All, Some("main".into())));
        assert_eq!(of("security"), (Focus::Security, None));
        assert_eq!(of("security  origin/main"), (Focus::Security, Some("origin/main".into())));
        assert_eq!(of("security-fixes"), (Focus::All, Some("security-fixes".into())));
        assert_eq!(of("refs/heads/security"), (Focus::All, Some("refs/heads/security".into())));
    }

    #[test]
    fn a_security_finding_says_how_it_could_be_used_and_how_sure_it_is() {
        let mut r = review();
        r.findings[1].attack = Some("Anybody who sends a name.".into());
        r.findings[1].confidence = Some("medium".into());
        let ui = Ui::capture();
        let said = shown(&r, Focus::Security, ui.ui);
        assert!(said.contains("   How it could be used: Anybody who sends a name.\n   How sure: medium."), "{said}");
        let read = told(&r, Focus::Security, "the changes", 16_000);
        assert!(
            read.contains("the changes reviewed for security faults") && read.contains("How sure: medium."),
            "{read}"
        );
        assert!(shown(&Review::default(), Focus::Security, ui.ui).starts_with("No security fault found in these"));
    }

    #[test]
    fn what_the_model_reads_of_it_keeps_to_its_share_and_says_what_is_left_out() {
        let whole = told(&review(), Focus::All, "the changes", 16_000);
        assert!(whole.contains("1. error src/a.rs:4 Panics") && whole.contains("2. info b.rs:9"), "{whole}");
        let cut = told(&review(), Focus::All, "the changes", 140);
        assert!(cut.contains("src/a.rs:4") && cut.ends_with("(1 more are not shown here.)"), "{cut}");
    }
}
