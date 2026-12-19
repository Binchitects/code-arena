//! A run that has nobody to answer (`-p`, a goal's run) does not end because the model stopped talking: while the
//! plan has steps doing or to do, or the model's last words say that it goes on ("next I will ...", "shall I
//! continue?") after work was done, the model is sent back to its work with a note. It is sent back at most
//! [`MOST_NUDGES`] times in a row with no tool call between them, and [`MOST_IN_TURN`] times in a turn; then the turn
//! ends and says why, with what was left ([`crate::TurnOutcome::unfinished`]). A model that cannot go on says so by
//! starting a line of its answer with `BLOCKED:`: that ends the turn as a real blocker, with its words.

use ca_tools::plan::{Checklist, Plan};

/// Times in a row the model is sent back with no tool call in between.
pub const MOST_NUDGES: usize = 5;
/// Times in a turn.
pub const MOST_IN_TURN: usize = 100;
/// Times a text answer cut at the limit is carried on in a run that persists (a chat's is `CARRY_ON`).
pub const MOST_CARRIED: usize = 40;
/// Times the same call cut at the limit is told to the model again before the turn fails.
pub const MOST_CUTS: usize = 4;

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
        "Do not stop to ask whether to go on: the person asked for all of it."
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
    fn a_blocker_is_a_line_that_begins_with_the_word() {
        assert_eq!(blocked("tried\nBLOCKED: the key is missing"), Some("the key is missing"));
        assert_eq!(blocked("it is blocked: no"), None);
    }
}
