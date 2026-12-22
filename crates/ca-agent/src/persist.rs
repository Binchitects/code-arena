//! A run that goes on until the work is done does not end because the model stopped talking: while the
//! plan has steps doing or to do, or the model's last words say that it goes on ("next I will ...", "shall I
//! continue?") after work was done, the model is sent back to its work with a note. It is sent back at most
//! [`MOST_NUDGES`] times in a row with no tool call between them, and [`MOST_IN_TURN`] times in a turn; then the turn
//! ends and says why, with what was left ([`crate::TurnOutcome::unfinished`]). A model that cannot go on says so by
//! starting a line of its answer with `BLOCKED:`: that ends the turn as a real blocker, with its words.
//!
//! Such a run (`-p`, a goal's run, a chat, the IDE, the web page and the VS Code extension: `agent.persistence`) does
//! not give up on its own while work is left: where it would end (sent back five times, an answer still cut after the carries, a call cut again and again, the repeat guard's
//! last word, a window that compacting could not make room in), it starts the model's context afresh with the task,
//! the plan and the files written ([`afresh`]), and goes on; a provider that stays away is waited for, and a
//! `BLOCKED:` is questioned once ([`challenge`]) before it ends the turn. Each recovery that follows another with no
//! file written between waits first, longer each time ([`Recovery`]), so nothing goes round at speed.

use std::time::Duration;

use ca_tools::plan::{Checklist, Plan};

/// Times in a row the model is sent back with no tool call in between.
pub const MOST_NUDGES: usize = 5;
/// Times in a turn.
pub const MOST_IN_TURN: usize = 100;
/// Times a text answer cut at the limit is carried on in a run that persists (a chat's is `CARRY_ON`).
pub const MOST_CARRIED: usize = 40;
/// Times the same call cut at the limit is told to the model again before the turn fails.
pub const MOST_CUTS: usize = 4;

/// The longest wait between recoveries, and between asking again a provider that stays away.
pub const MOST_PAUSE: Duration = Duration::from_secs(600);
/// The characters of the model's own words a fresh start quotes.
const QUOTED: usize = 1500;

/// The wait before the `n`th recovery in a row (from 1): none for the first, then `base`, doubling, up to
/// [`MOST_PAUSE`]. A zero `base` (a test's) never waits.
pub fn pause(base: Duration, n: u32) -> Duration {
    if n <= 1 {
        return Duration::ZERO;
    }
    base.saturating_mul(1u32 << (n - 2).min(16)).min(MOST_PAUSE)
}

/// Recoveries in a row with no file written between them, for the wait before the next.
#[derive(Debug, Default)]
pub struct Recovery {
    in_a_row: u32,
    writes_at: usize,
}

impl Recovery {
    /// A recovery begins, after `writes` writes in the turn: its number in a row, and the wait before it.
    pub fn next(&mut self, writes: usize, base: Duration) -> (u32, Duration) {
        if writes > self.writes_at {
            self.in_a_row = 0;
        }
        self.writes_at = writes;
        self.in_a_row += 1;
        (self.in_a_row, pause(base, self.in_a_row))
    }
}

/// The note a fresh start ends with: why it was made, what the turn wrote, the calls refused because nobody could
/// ask (each its tool and subject), what to do differently, and the plan.
///
/// `nobody`: the run has nobody to answer (`-p`, a loop); in a chat the person is there.
pub fn afresh(why: &str, advice: &str, wrote: &[String], plan_text: &str, refused: &[String], nobody: bool) -> String {
    let files = match wrote.len() {
        0 => "none yet".to_string(),
        n if n > 200 => format!("{}, and {} more", wrote[..200].join(", "), n - 200),
        _ => wrote.join(", "),
    };
    let refused = match refused.len() {
        0 => String::new(),
        _ => format!(" {} {}", refused_list(refused, nobody), refused_wait(nobody)),
    };
    let who = if nobody {
        "this run has nobody to answer and goes on until the work is done"
    } else {
        "this task goes on until the work is done"
    };
    let end = if nobody {
        "If you really cannot go on, begin a line of your answer with \"BLOCKED:\" and say what blocks you."
    } else {
        "If you need the person's decision, ask it as a plain question and end your answer with it: the turn then waits for their answer. If you cannot go on for any other reason, begin a line of your answer with \"BLOCKED:\" and say what blocks you."
    };
    format!(
        "(Code Arena: {who}, and {why}. So your context was started afresh: what you read and said before is gone from it (the session keeps every message), and the task above stands. Files this turn wrote: {files}.{refused} Read them, and look at the workspace, to see where the work stands; do not redo what is done. {advice} Then go on with the next step, with a tool call, until every step is done and checked. {end}){plan_text}"
    )
}

/// The calls the person said no to, told again after a fresh start: their no stands.
pub fn denied(calls: &[String]) -> String {
    let shown: Vec<String> = calls.iter().take(20).map(|c| c.chars().take(200).collect()).collect();
    let more = calls.len().saturating_sub(shown.len());
    let more = if more > 0 { format!(", and {more} more") } else { String::new() };
    format!(
        "(Code Arena: the person said no to these calls: {}{more}. Their no stands: do not run them again and do not get round them another way. Do the rest of the work, or ask what they would like instead.)",
        shown.join("; ")
    )
}

/// How the note begins that says, after a fresh start, what the person answered in this turn (`ask_person`).
pub const ANSWERED: &str =
    "(Code Arena: the person answered your questions in this turn. Go by it, and do not ask it again.)\n";

/// What is said of calls refused because nobody could ask: they wait for the person, and are not to be got round.
fn refused_wait(nobody: bool) -> &'static str {
    if nobody {
        "They wait for the person, who decides on them after the run: do not try them again, and do not get round them another way; do the rest of the work."
    } else {
        "They were not run, as the person's answer did not come: do not try them again unasked, and do not get round them another way; do the rest of the work, and ask again, in one plain question, only if nothing else is left."
    }
}

/// The calls refused because nobody could ask, in a line.
fn refused_list(refused: &[String], nobody: bool) -> String {
    let shown: Vec<String> = refused.iter().take(20).map(|r| r.chars().take(200).collect()).collect();
    let more = refused.len().saturating_sub(shown.len());
    let more = if more > 0 { format!(", and {more} more") } else { String::new() };
    let because = if nobody { "this run cannot ask the person" } else { "the question to the person was not answered" };
    format!("Calls refused because {because}: {}{more}.", shown.join("; "))
}

/// The note that sends the model back while calls wait for the person: the rest of the work is its to do.
pub fn note_refused(left: Option<&str>, refused: &[String], nobody: bool) -> String {
    let left = left.map(|l| format!(" Left: {l}")).unwrap_or_default();
    let who = if nobody { "this run has nobody to answer, and it is not done" } else { "the task is not done" };
    let end = if nobody {
        "If nothing else is left to do, say so in a line that begins with \"BLOCKED:\"."
    } else {
        "If nothing else is left to do, ask the person for what you need, as a plain question that ends your answer."
    };
    format!(
        "(Code Arena: {who}.{left} {} {} Carry on now with a step that needs none of them, with a tool call, and mark a step that needs one blocked in the plan. {end})",
        refused_list(refused, nobody),
        refused_wait(nobody)
    )
}

/// The model's words, cut to what a fresh start quotes of them.
pub fn quoted(words: &str) -> String {
    let w = words.trim();
    match w.char_indices().nth(QUOTED) {
        Some((i, _)) => format!("{}…", &w[..i]),
        None => w.to_string(),
    }
}

/// The note that questions a blocker the model said, once, before it ends the turn.
pub fn challenge(why: &str, nobody: bool) -> String {
    if !nobody {
        return format!(
            "(Code Arena: you said you are blocked: {why}. Check it once more first: is it really so? Look again at what failed, and look for another way: another tool, another file, a smaller step, or doing without it. A call the person did not allow is not one to get round. If there is another way, go on with it now, with a tool call. If you need the person, ask them a plain question and end your answer with it. If you are still blocked, begin a line with \"BLOCKED:\" again and say what you tried.)"
        );
    }
    format!(
        "(Code Arena: you said you are blocked: {why}. This run has nobody to answer, so check it once more before it ends: is it really so? Look again at what failed, and look for another way: another tool, another file, a smaller step, or doing without it. A call refused because this run cannot ask the person is not one to get round: it waits for them. If there is another way, go on with it now, with a tool call. If you are still blocked, begin a line with \"BLOCKED:\" again and say what you tried.)"
    )
}

/// The words that say the model goes on, or asks leave to.
const GOES_ON: [&str; 21] = [
    "i will now",
    "i'll now",
    "now i will",
    "now i'll",
    "next, i will",
    "next, i'll",
    "next i will",
    "next i'll",
    "i will continue",
    "i'll continue",
    "let me continue",
    "i will carry on",
    "i'll carry on",
    "let me proceed",
    "i will proceed",
    "i'll proceed",
    "shall i continue",
    "shall i go on",
    "want me to continue",
    "want me to go on",
    "want me to proceed",
];

/// The model's answer says it goes on (in its last lines), or says nothing at all.
pub fn goes_on(answer: &str) -> bool {
    let a = answer.trim();
    if a.is_empty() {
        return true;
    }
    let from = a.char_indices().rev().nth(399).map_or(0, |(i, _)| i);
    let tail = a[from..].to_lowercase().replace('\u{2019}', "'");
    GOES_ON.iter().any(|p| tail.contains(p))
}

/// The answer names a blocker: a line begins `BLOCKED:`.
pub fn blocked(answer: &str) -> Option<&str> {
    answer.lines().map(str::trim_start).find_map(|l| l.strip_prefix("BLOCKED:")).map(str::trim)
}

/// What the plan and the checklist have left: steps doing or to do (a step marked blocked is a blocker said, not
/// work left), and items not ticked. `None` when nothing is.
pub fn left(plan: &Plan, list: Option<&Checklist>) -> Option<String> {
    crate::keep_plan::left_to_do(plan, list)
}

/// The note that sends the model back. `nobody`: the run has nobody to answer (`-p`, a loop); in a chat the person
/// may stop it at any time.
pub fn note(left: Option<&str>, nobody: bool) -> String {
    let who = if nobody { "this run has nobody to answer, and it is not done" } else { "the task is not done" };
    let ask = if nobody {
        "Do not ask whether to go on."
    } else {
        "Do not stop to ask whether to go on: the person asked for all of it. A real question for the person, that only they can answer, is the one reason to end your answer with a question."
    };
    match left {
        Some(l) => format!(
            "(Code Arena: {who}: {l} Carry on now with the next step, with a tool call, and keep going until every step is done and checked. {ask} If you really cannot go on, begin a line of your answer with \"BLOCKED:\" and say what blocks you.)"
        ),
        None => format!(
            "(Code Arena: {who}, by your own words: do not end with what you will do next. Do it now with a tool call, or, if the task is done, say so, and what you checked. {ask} If you really cannot go on, begin a line of your answer with \"BLOCKED:\" and say what blocks you.)"
        ),
    }
}

/// Why a turn ended at a blocker the model said, and what the plan has left.
pub fn why_blocked(why: &str, left: Option<&str>) -> String {
    match left {
        Some(l) => format!("stopped at a blocker the model reported: {why}; left: {}", l.trim_end_matches('.')),
        None => format!("stopped at a blocker the model reported: {why}"),
    }
}

/// Why a turn ended where what is left waits for the person: `n` calls refused because nobody could ask.
pub fn why_waiting(n: usize, nobody: bool) -> String {
    let s = if n == 1 { " was" } else { "s were" };
    if nobody {
        format!(
            "stopped because what is left waits for the person: {n} call{s} refused because this run cannot ask, and nothing else was done since"
        )
    } else {
        format!(
            "stopped because what is left waits for the person: {n} call{s} not run, as the question to the person was not answered, and nothing else was done since"
        )
    }
}

/// Why a turn ended with work left, as the run reports it.
pub fn why_stopped(left: Option<&str>, nudges: usize) -> String {
    let what = left
        .map_or_else(|| "the model's last words say it goes on".to_string(), |l| l.trim_end_matches('.').to_string());
    format!(
        "stopped because the model ended its turn {nudges} times in a row after being sent back to work, with no tool call: {what}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_that_say_it_goes_on_are_known_and_a_plain_end_is_not() {
        assert!(goes_on("Step 1 is done. I will carry on with steps 2 and 3 next."));
        assert!(goes_on("Done with the first part. Shall I go on?"));
        assert!(goes_on("I\u{2019}ll continue with the tests."));
        assert!(goes_on("  "));
        assert!(!goes_on("All three steps are done, and the tests pass."));
        assert!(!goes_on(&format!("I will now begin.{}", " x".repeat(300))));
    }

    #[test]
    fn recoveries_in_a_row_wait_longer_each_time_and_a_write_starts_them_over() {
        let base = Duration::from_secs(2);
        let mut r = Recovery::default();
        assert_eq!(r.next(0, base), (1, Duration::ZERO));
        assert_eq!(r.next(0, base), (2, Duration::from_secs(2)));
        assert_eq!(r.next(0, base), (3, Duration::from_secs(4)));
        assert_eq!(r.next(3, base), (1, Duration::ZERO), "a file written between them");
        assert_eq!(pause(base, 40), MOST_PAUSE);
        assert_eq!(pause(Duration::ZERO, 40), Duration::ZERO);
    }

    #[test]
    fn a_fresh_start_says_why_and_lists_the_files_written() {
        let n = afresh(
            "the model kept repeating itself",
            "Go another way.",
            &["a.rs".into(), "b.rs".into()],
            "",
            &[],
            true,
        );
        assert!(n.contains("and the model kept repeating itself. So your context"), "{n}");
        assert!(n.contains("Files this turn wrote: a.rs, b.rs.") && n.contains("Go another way."), "{n}");
        assert!(afresh("x", "", &[], "", &[], true).contains("wrote: none yet."));
        let n = afresh("x", "", &[], "", &["run_shell git push".into()], true);
        assert!(
            n.contains("refused because this run cannot ask the person: run_shell git push.")
                && n.contains("do not try them again"),
            "{n}"
        );
        assert_eq!(quoted(&"é".repeat(2000)).chars().count(), QUOTED + 1);
    }

    #[test]
    fn what_a_chat_is_told_is_true_of_a_chat() {
        let n = afresh("x", "", &[], "", &["run_shell git push".into()], false);
        assert!(!n.contains("nobody to answer") && !n.contains("cannot ask"), "{n}");
        assert!(n.contains("ask it as a plain question") && n.contains("not answered"), "{n}");
        let n = note_refused(None, &["edit a.rs".into()], false);
        assert!(!n.contains("nobody to answer") && !n.contains("cannot ask") && n.contains("plain question"), "{n}");
        let n = challenge("no key", false);
        assert!(!n.contains("nobody to answer") && n.contains("ask them a plain question"), "{n}");
        assert!(!why_waiting(2, false).contains("cannot ask") && why_waiting(2, true).contains("cannot ask"));
        assert!(!note(None, false).contains("nobody"));
    }

    #[test]
    fn a_blocker_is_a_line_that_begins_with_the_word() {
        assert_eq!(blocked("tried\nBLOCKED: the key is missing"), Some("the key is missing"));
        assert_eq!(blocked("it is blocked: no"), None);
    }
}
