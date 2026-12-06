//! An answer's rating: thumbs up or down, a reason with a down one, words, and whether the admins may read the chat.
//!
//! - `rate{q, up, reason?, comment?, share?}` or `rate{q, clear: true}` → `rated{q, up, rating, before_running?}`
//!   (`up` and `rating` null: taken back, or nothing to rate), with the request's `key`; `q` left out (`/rate`) is
//!   the last question answered, the running turn's never (it has no answer yet), and `q` 0 the answer before the
//!   first question (a job's end). A goal's start is a question of its own. The answer of a question runs to the
//!   next question: the turns a note of Code Arena's starts (a job's end, a goal's next turn) are part of it, and a
//!   user message of such a turn says `within` (the question it is part of). The rating is kept on the answer's
//!   last message, the only one of the answer's (shown again in `state`'s messages as `rating`, whole), in every
//!   session, kept in Arena or not; while a note's turn of the answer runs, on the last message before that turn
//!   (`before_running`: the running turn's steps do not hold it). The session's chat in Arena is told it by the
//!   sync's own sending: at once when the chat is kept there, else once it is (`/sync on`, a sign-in), each change
//!   once.
//! - `state.rating`: `{can, arena}`: answers can be rated (always), and whether the session is kept with a chat in
//!   Arena (the box offers to share the chat with the admins only then).

use serde_json::{Value, json};

use crate::ide_ext::{Shared, kind, send};
use crate::session::questions_in;

/// The reasons Arena takes for a down vote, as its web chat offers them.
pub const REASONS: &[&str] = &["wrong", "incomplete", "too_long", "unsafe", "ignored_instructions", "other"];

/// The most of a comment Arena keeps.
const MOST: usize = 1000;

/// Answers `rate`. `true`: it was one.
pub fn asked(sh: &Shared, m: &Value) -> bool {
    if kind(m) != "rate" {
        return false;
    }
    let synced = synced(sh);
    let rating = rating_of(m).map(|r| kept_here_only(r, synced));
    let q = m["q"].as_u64().map(|q| q as usize);
    let kept = sh.store.lock().ok().and_then(|store| keep(&store, &sh.session, q, rating.as_ref()));
    let shown = kept.and(rating);
    let up = shown.as_ref().map(|r| r["up"].clone());
    let mut reply = json!({"type": "rated", "q": kept.map(|k| k.q).or(q), "up": up, "rating": shown});
    if kept.is_some_and(|k| k.before_running) {
        reply["before_running"] = json!(true);
    }
    if let Some(key) = m.get("key").filter(|k| k.is_string() || k.is_number()) {
        reply["key"] = key.clone();
    }
    send(&sh.out, reply);
    if kept.is_some()
        && let Some(sync) = &sh.sync
    {
        sync.poke();
    }
    true
}

/// Where [`keep`] kept a rating.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kept {
    /// The question whose answer holds it (0: the answer before the first question).
    pub q: usize,
    /// A note's turn of that answer runs: the rating is on the last step before it.
    pub before_running: bool,
}

/// Keeps `rating` (none: taken back) on the answer of question `q` (0: the answer before the first question), the
/// last question answered when `q` is left out: where it is kept, none when there is no such answer. The answer is
/// the question's last step before the next question, and holds the question's only rating: one an earlier step
/// held (before a job's end or a goal's next turn went on) is taken back. The running turn has no answer yet (what
/// it wrote so far is not its last step), whether it is a question's or a note's.
pub fn keep(store: &ca_session::Store, session: &str, q: Option<usize>, rating: Option<&Value>) -> Option<Kept> {
    let questions = questions_in(store, session).ok()?;
    let running = crate::session::open_turn(store, session);
    // Question `n`'s answer runs from its request to the next question's (the answer before the first, from the start).
    let range = |n: usize| {
        let from = if n == 0 { 0 } else { questions[n - 1].1 };
        (from, questions.get(n).map(|(_, seq, _)| *seq))
    };
    let answer_of = |n: usize| {
        let (from, next) = range(n);
        if running.is_some_and(|r| from >= r) {
            return None;
        }
        let to = match (next, running) {
            (Some(n), Some(r)) => Some(n.min(r)),
            (n, r) => n.or(r),
        };
        store.last_answer(session, from, to).ok().flatten()
    };
    let (n, seq) = match q {
        None => (0..=questions.len()).rev().find_map(|n| Some((n, answer_of(n)?)))?,
        Some(n) if n <= questions.len() => (n, answer_of(n)?),
        Some(_) => return None,
    };
    store.set_rating_alone(session, seq, range(n), rating).ok()?;
    let (from, next) = range(n);
    let before_running = running.is_some_and(|r| r > from && next.is_none_or(|next| r < next));
    Some(Kept { q: n, before_running })
}

/// Whether the session is kept with a chat in Arena now: not while it is kept here only (`/sync off`, or an Arena that
/// keeps no chats of Code Arena's).
fn synced(sh: &Shared) -> bool {
    sh.sync.as_ref().is_some_and(|s| !s.kept_here())
}

/// A rating of a session kept here only does not share its chat: the person was not offered it, and the chat may be
/// sent to Arena later.
fn kept_here_only(mut r: Value, synced: bool) -> Value {
    if !synced {
        r["share"] = json!(false);
    }
    r
}

/// Answers can always be rated; whether the session is kept with a chat in Arena.
pub fn state(sh: &Shared, v: &mut Value) {
    v["rating"] = json!({"can": true, "arena": synced(sh)});
}

/// The rating a `rate` asks for, as Arena keeps it (none: taken back): a reason only with a down vote and only one
/// Arena knows, words trimmed and cut to what Arena keeps, empty ones left out.
pub fn rating_of(m: &Value) -> Option<Value> {
    if m["clear"] == true || !m["up"].is_boolean() {
        return None;
    }
    let up = m["up"] == true;
    let mut r = json!({"up": up, "share": m["share"] == true});
    if let Some(reason) = m["reason"].as_str().filter(|r| !up && REASONS.contains(r)) {
        r["reason"] = json!(reason);
    }
    if let Some(c) = m["comment"].as_str().map(str::trim).filter(|c| !c.is_empty()) {
        r["comment"] = json!(c.chars().take(MOST).collect::<String>());
    }
    Some(r)
}

/// How `/rate` is said.
pub const USAGE: &str = "Say /rate up or /rate down, then a reason (down only: wrong, incomplete, too_long, unsafe, \
                         ignored_instructions, other) and your words if you like; /rate clear takes it back.";

/// `/rate up|down [reason] [words]` or `/rate clear`, as the `rate` it asks for of the last answer (`q` left out).
pub fn words(rest: &str) -> Result<Value, &'static str> {
    let rest = rest.trim();
    let (first, more) = rest.split_once(char::is_whitespace).map(|(a, b)| (a, b.trim())).unwrap_or((rest, ""));
    let up = match first {
        "up" | "+" | "good" => true,
        "down" | "-" | "bad" => false,
        "clear" | "off" | "back" if more.is_empty() => return Ok(json!({"type": "rate", "clear": true})),
        _ => return Err(USAGE),
    };
    let (reason, comment) = match more.split_once(char::is_whitespace).map(|(a, b)| (a, b.trim())) {
        _ if up => (None, more),
        Some((r, c)) if REASONS.contains(&r) => (Some(r), c),
        None if REASONS.contains(&more) => (Some(more), ""),
        _ => (None, more),
    };
    let mut m = json!({"type": "rate", "up": up});
    if let Some(r) = reason {
        m["reason"] = json!(r);
    }
    if !comment.is_empty() {
        m["comment"] = json!(comment);
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The question whose answer a rating was kept on.
    fn at(k: Option<Kept>) -> Option<usize> {
        k.map(|k| k.q)
    }

    #[test]
    fn a_rating_keeps_only_what_arena_takes() {
        let down =
            json!({"type": "rate", "q": 2, "up": false, "reason": "wrong", "comment": "  not so \n", "share": true});
        assert_eq!(rating_of(&down), Some(json!({"up": false, "reason": "wrong", "comment": "not so", "share": true})));
        // A reason goes with a down vote only, and only one Arena knows; empty words are none.
        let up = json!({"q": 2, "up": true, "reason": "wrong", "comment": " "});
        assert_eq!(rating_of(&up), Some(json!({"up": true, "share": false})));
        assert_eq!(rating_of(&json!({"up": false, "reason": "rude"})), Some(json!({"up": false, "share": false})));
        let long = "x".repeat(1200);
        assert_eq!(
            rating_of(&json!({"up": true, "comment": long})).and_then(|r| r["comment"].as_str().map(str::len)),
            Some(1000)
        );
        // Taken back, or no vote said.
        assert_eq!(rating_of(&json!({"q": 2, "clear": true, "up": true})), None);
        assert_eq!(rating_of(&json!({"q": 2})), None);
        // A session kept here only shares nothing.
        assert_eq!(kept_here_only(json!({"up": true, "share": true}), false), json!({"up": true, "share": false}));
        assert_eq!(kept_here_only(json!({"up": true, "share": true}), true), json!({"up": true, "share": true}));
    }

    #[test]
    fn rate_says_up_or_down_a_reason_of_arenas_and_words() {
        assert_eq!(words("up"), Ok(json!({"type": "rate", "up": true})));
        assert_eq!(words("up wrong but nice"), Ok(json!({"type": "rate", "up": true, "comment": "wrong but nice"})));
        assert_eq!(words("down wrong"), Ok(json!({"type": "rate", "up": false, "reason": "wrong"})));
        assert_eq!(
            words("down too_long  three pages "),
            Ok(json!({"type": "rate", "up": false, "reason": "too_long", "comment": "three pages"}))
        );
        assert_eq!(
            words("down it missed the test"),
            Ok(json!({"type": "rate", "up": false, "comment": "it missed the test"}))
        );
        assert_eq!(words("clear"), Ok(json!({"type": "rate", "clear": true})));
        assert_eq!(words(""), Err(USAGE));
        assert_eq!(words("sideways"), Err(USAGE));
    }

    #[test]
    fn a_rating_is_kept_on_the_answer_of_its_question_or_the_last_answered() {
        let store = ca_session::Store::in_memory().expect("store");
        let id = store.create("/w", "m", "ask").expect("create");
        for n in 1..=2 {
            store.append(&id, &ca_llm::Message::user(format!("question {n}")), true).expect("user");
            store.append(&id, &ca_llm::Message::assistant(format!("answer {n}")), false).expect("answer");
        }
        // Asked, not answered yet: the last answered is the one before.
        store.append(&id, &ca_llm::Message::user("question 3"), true).expect("user");
        let up = json!({"up": true});
        assert_eq!(at(keep(&store, &id, None, Some(&up))), Some(2));
        assert_eq!(at(keep(&store, &id, Some(1), Some(&up))), Some(1));
        assert_eq!(at(keep(&store, &id, Some(3), Some(&up))), None, "no answer yet");
        assert_eq!(at(keep(&store, &id, Some(9), Some(&up))), None);
        assert_eq!(at(keep(&store, &id, Some(0), Some(&up))), None, "nothing before the first question");
        assert_eq!(store.rating_counts(&id).expect("counts"), (2, 0));
        assert_eq!(at(keep(&store, &id, Some(2), None)), Some(2));
        assert_eq!(store.rating_counts(&id).expect("counts"), (1, 0));
    }

    #[test]
    fn the_running_turn_has_no_answer_to_rate_yet() {
        let store = ca_session::Store::in_memory().expect("store");
        let id = store.create("/w", "m", "ask").expect("create");
        let running = |seq: i64| {
            let mut fields = serde_json::Map::new();
            fields.insert("ended".into(), json!("running"));
            store.merge_details(&id, seq, &fields).expect("open");
        };
        store.append(&id, &ca_llm::Message::user("question 1"), true).expect("user");
        store.append(&id, &ca_llm::Message::assistant("answer 1"), false).expect("answer");
        // Question 2 runs, a step of it written: not rated, the last ended one is.
        let two = store.append(&id, &ca_llm::Message::user("question 2"), true).expect("user");
        running(two);
        store.append(&id, &ca_llm::Message::assistant("a first step"), false).expect("step");
        let up = json!({"up": true});
        let rated = || {
            let mut at: Vec<i64> = store.ratings(&id, 0).expect("ratings").into_keys().collect();
            at.sort_unstable();
            at
        };
        assert_eq!(keep(&store, &id, None, Some(&up)), Some(Kept { q: 1, before_running: false }));
        assert_eq!(at(keep(&store, &id, Some(2), Some(&up))), None, "no answer yet");
        assert_eq!(rated(), [1]);
        // A job's end runs a turn of its own (no question): question 2's answer is what came before it.
        let mut fields = serde_json::Map::new();
        fields.insert("ended".into(), json!("ok"));
        store.merge_details(&id, two, &fields).expect("ended");
        let job = store.append(&id, &ca_llm::Message::user("(Code Arena: job 1 ended)"), true).expect("job");
        running(job);
        store.append(&id, &ca_llm::Message::assistant("the job's step"), false).expect("step");
        // The faces are told the job's running turn does not hold it.
        assert_eq!(keep(&store, &id, None, Some(&up)), Some(Kept { q: 2, before_running: true }));
        assert_eq!(rated(), [1, 3]);
        // Arena has it, as the sync sent it.
        store.mark_sent(&id, &[(3, "a3".into())]).expect("sent");
        store.rating_sent(&id, 3, Some(&up)).expect("sent");
        // The job's turn ended: question 2's answer is its last step now, and the question's only rating.
        store.merge_details(&id, job, &fields).expect("ended");
        let down = json!({"up": false});
        assert_eq!(keep(&store, &id, Some(2), Some(&down)), Some(Kept { q: 2, before_running: false }));
        assert_eq!(rated(), [1, 5]);
        assert_eq!(store.rating_counts(&id).expect("counts"), (1, 1));
        // The earlier step's vote is taken back in Arena too; taken back, none of question 2's answer is rated.
        store.mark_sent(&id, &[(5, "a5".into())]).expect("sent");
        let unsent: Vec<(i64, Option<Value>)> =
            store.ratings_unsent(&id).expect("unsent").into_iter().map(|(seq, _, r)| (seq, r)).collect();
        assert_eq!(unsent, [(3, None), (5, Some(down))]);
        assert_eq!(at(keep(&store, &id, None, None)), Some(2));
        assert_eq!(rated(), [1]);
    }

    #[test]
    fn a_goals_run_is_an_answer_of_its_own_and_its_next_turns_are_part_of_it() {
        let store = ca_session::Store::in_memory().expect("store");
        let id = store.create("/w", "m", "ask").expect("create");
        let say = |text: &str, first: bool| {
            let m = if first { ca_llm::Message::user(text) } else { ca_llm::Message::assistant(text) };
            store.append(&id, &m, first).expect("kept")
        };
        let rated = || {
            let mut at: Vec<(i64, Value)> = store.ratings(&id, 0).expect("ratings").into_iter().collect();
            at.sort_unstable_by_key(|(seq, _)| *seq);
            at
        };
        let (up, down) = (json!({"up": true}), json!({"up": false}));
        say("question 1", true);
        let one = say("answer 1", false);
        assert_eq!(at(keep(&store, &id, Some(1), Some(&up))), Some(1));
        // A goal the person starts after it is a question of its own; its next turns are part of its answer.
        say("(Code Arena) Goal: make it pass", true);
        say("the goal's step", false);
        say("(Code Arena) Goal (turn 2): make it pass", true);
        let goals = say("the goal's last step", false);
        assert_eq!(questions_in(&store, &id).expect("questions").len(), 2);
        // Its result rated down as the window says it (question 2): answer 1 keeps its vote.
        assert_eq!(at(keep(&store, &id, Some(2), Some(&down))), Some(2));
        assert_eq!(rated(), [(one, up.clone()), (goals, down.clone())]);
        // Answer 1 can still be rated (changed here) once the goal wrote its steps.
        assert_eq!(at(keep(&store, &id, Some(1), Some(&down))), Some(1));
        assert_eq!(rated(), [(one, down.clone()), (goals, down.clone())]);
        say("question 3", true);
        say("answer 3", false);
        assert_eq!(questions_in(&store, &id).expect("questions").len(), 3);
        // A session that starts with a goal: the goal is question 1; a job's end before it is the answer before it.
        let id = store.create("/w", "m", "ask").expect("create");
        store.append(&id, &ca_llm::Message::user("(Code Arena: job 1 ended)"), true).expect("job");
        let job = store.append(&id, &ca_llm::Message::assistant("seen"), false).expect("step");
        store.append(&id, &ca_llm::Message::user("(Code Arena) Goal: make it pass"), true).expect("goal");
        let step = store.append(&id, &ca_llm::Message::assistant("done"), false).expect("step");
        assert_eq!(at(keep(&store, &id, Some(0), Some(&up))), Some(0));
        assert_eq!(at(keep(&store, &id, None, Some(&up))), Some(1));
        let mut kept: Vec<i64> = store.ratings(&id, 0).expect("ratings").into_keys().collect();
        kept.sort_unstable();
        assert_eq!(kept, [job, step]);
    }
}
