//! `/pr watch` in the driver: the checks of the branch's open request followed for the window and the page
//! (`crate::pr_watch` does it).
//!
//! - `pr_watch_start{tries?}` [T]: begins one for the project's own repository, or says how the one that runs stands.
//! - `pr_watch_answer{id?, yes: true|false}` [T]: the person's answer to the question before a push. An answer to
//!   another `id` changes nothing.
//! - `pr_watch_stop{}` [T]: ends it.
//! - `pr_watch{id, state, text, …}`, to every face, and in `state` (`pr_watch`) while one runs: `finding`, `waiting`,
//!   `fixing`, `question{proposal}`, `pushing`, then `ended{said}`. `text` says it in a line.
//!
//! What it says is also a `notice`. The question's carries `card: "pr_watch"`: a face that shows the card passes it
//! over, and one that knows nothing of this shows its words, which say how to answer by typing (`/pr yes`).
//!
//! The turn for a failure is the session's own next one, begun when nothing of the person's waits. A window that is
//! closed with a question open pushes nothing.

use std::sync::Arc;
use std::time::Instant;

use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::ide_ext::{Area, Ctx, Rule, Shared, TurnEnd, kind, say, send};
use crate::pr_watch::eye::Pace;
use crate::pr_watch::{Desk, Ended, Face, TRIES, USAGE, Words};
use crate::pull_request::Place;
use crate::push::teller::Waiting;
use crate::session::Prepared;
use crate::session::left;

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("pr_watch_start", Rule::Turn),
        ("pr_watch_answer", Rule::Turn),
        ("pr_watch_stop", Rule::Turn),
        ("_pr_watch_due", Rule::Latest),
    ];

    /// Another session or folder: its watch ends.
    fn start(sh: &Shared) {
        desk(sh).left(&here(sh));
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        match kind(m) {
            "pr_watch_start" => begin(sh, m),
            "pr_watch_answer" => {
                if let Some(yes) = m["yes"].as_bool() {
                    answer(sh, m["id"].as_u64(), yes);
                }
            }
            "pr_watch_stop" => {
                keep(sh, &[]);
                if !desk(sh).stop() {
                    say(&sh.out, "No pull request is watched: /pr watch begins.");
                }
            }
            _ => return false,
        }
        true
    }

    async fn idle(ctx: &mut Ctx<'_>, m: &Value) -> bool {
        if kind(m) != "_pr_watch_due" {
            return false;
        }
        // Something else is next (a goal's turn, a plan's review): it is asked again when that has ended.
        if ctx.p.said_next.is_none() {
            ctx.p.said_next = desk(ctx.sh).hand_over(&ctx.p.agent.window);
        }
        true
    }

    async fn before_turn(ctx: &mut Ctx<'_>, message: &str) {
        desk(ctx.sh).before(ctx.p, message).await;
    }

    async fn after_turn(ctx: &mut Ctx<'_>, end: &TurnEnd) {
        let ended = match (&end.outcome, &end.error) {
            (_, Some(why)) => Ended::Failed(why),
            (Some(o), None) if !end.stopped => Ended::of(o),
            _ => Ended::Stopped,
        };
        desk(ctx.sh).after(ctx.p, &end.message, ended).await;
    }

    fn state(sh: &Shared, _p: Option<&Prepared>, v: &mut Value) {
        if let Some(now) = desk(sh).state() {
            v["pr_watch"] = now;
        }
    }
}

/// The driver's one watch.
#[derive(Default)]
struct Kept(Arc<Desk>);

fn desk(sh: &Shared) -> Arc<Desk> {
    sh.kept.of::<Kept>().0.clone()
}

/// The session and its folder: in another of either, the watch ends.
fn here(sh: &Shared) -> String {
    format!("{}\n{}", sh.session, sh.folder)
}

/// Whether the turn that runs, or has just ended, is the watch's fix, whose changes it commits itself.
pub fn fixing(sh: &Shared) -> bool {
    desk(sh).fixing()
}

/// Whether the turn that has just ended goes on in the watch's question, which is told of by itself. Asked once a turn.
pub fn offers(sh: &Shared) -> bool {
    desk(sh).offers()
}

/// The turn that this message was to begin was refused, and why.
pub fn not_begun(sh: &Shared, message: &str, why: &str) {
    desk(sh).not_begun(message, why);
}

pub fn busy(sh: &Shared) -> bool {
    desk(sh).busy()
}

/// Every face of the driver.
struct Faces {
    out: broadcast::Sender<String>,
    sh: Shared,
}

impl Face for Faces {
    fn say(&self, text: &str) {
        say(&self.out, text);
    }

    fn asks(&self, words: &str) {
        send(&self.out, json!({"type": "notice", "text": words, "card": "pr_watch"}));
    }

    fn shows(&self, state: Value) {
        send(&self.out, state);
    }

    fn due(&self) {
        self.sh.post(json!({"type": "_pr_watch_due"}));
    }

    fn waits(&self, since: Instant) -> Option<Waiting> {
        Some(crate::ide_notify::waits_since(&self.sh, since))
    }

    fn unasked(&self, since: Instant) {
        crate::ide_notify::unasked(&self.sh, since);
    }

    fn over(&self) {
        keep(&self.sh, &[]);
    }
}

/// The watch of this session, kept until it ends by itself or is stopped, so that one the program ends with is
/// offered again (`session::left`).
fn keep(sh: &Shared, tries: &[u32]) {
    if let Ok(s) = sh.store.lock() {
        left::forget(&s, &sh.session, left::WATCH);
        left::keep(&s, &sh.session, left::WATCH, tries);
    }
}

fn begin(sh: &Shared, m: &Value) {
    let tries = match &m["tries"] {
        Value::Null => TRIES,
        n => match Words::read(&format!("watch {n}")) {
            Some(Words::Begin(n)) => n,
            _ => return say(&sh.out, USAGE),
        },
    };
    if sh.mode_now() == ca_agent::Mode::Plan.name() && !busy(sh) {
        return say(&sh.out, crate::pr_watch::PLANNING);
    }
    let root = sh.workspace.root().to_path_buf();
    let place = Place {
        dir: root.clone(),
        data: sh.paths.data.clone(),
        root,
        forges: crate::ide_settings::current(sh).value(&ca_settings::schema::FORGES),
        path: crate::pull_request::search_path(),
        window: true,
        stop: Default::default(),
    };
    let face = Arc::new(Faces { out: sh.out.clone(), sh: sh.clone() });
    keep(sh, &[tries]);
    desk(sh).start(place, &here(sh), tries, Pace::default(), face);
}

fn answer(sh: &Shared, id: Option<u64>, yes: bool) {
    // One from a card that is gone changes nothing; one typed is told so.
    if !desk(sh).answer(id, yes) && id.is_none() {
        say(&sh.out, "No fix waits for an answer: /pr watch follows the checks of this branch's pull request.");
    }
}

/// A plain `/pr yes`, `/pr no` or `/pr stop` that is the watch's: done, and true. `other`: the question of a pull
/// request that is being opened waits as well, so a yes would not say to which.
pub fn takes_from(sh: &Shared, m: &Value, other: bool) -> bool {
    let desk = desk(sh);
    match kind(m) {
        "pr_stop" if m["watch"] == true => {
            // The rest of `/pr` is stopped too.
            keep(sh, &[]);
            desk.stop();
            false
        }
        "pr_answer" if m["id"].is_null() && m["yes"].is_boolean() && desk.asks() => {
            if other {
                say(
                    &sh.out,
                    "Two questions wait: /pr watch yes (or no) answers the one about the fix. After it, /pr yes is about the new pull request.",
                );
            } else {
                answer(sh, None, m["yes"] == true);
            }
            true
        }
        _ => false,
    }
}

/// What a line `/pr watch …` of the chat is, as a face's own message. None: it is another `/pr`.
pub fn typed(words: &str) -> Option<Value> {
    Some(match Words::read(words)? {
        Words::Begin(tries) => json!({"type": "pr_watch_start", "tries": tries}),
        Words::Answer(yes) => json!({"type": "pr_watch_answer", "yes": yes}),
        Words::Stop => json!({"type": "pr_watch_stop"}),
        // Not a number it takes: it is told how to say it.
        Words::Wrong => json!({"type": "pr_watch_start", "tries": 0}),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_typed_is_the_faces_own_message() {
        assert_eq!(typed("watch"), Some(json!({"type": "pr_watch_start", "tries": 3})));
        assert_eq!(typed("watch 5 tries"), Some(json!({"type": "pr_watch_start", "tries": 5})));
        assert_eq!(typed("watch yes"), Some(json!({"type": "pr_watch_answer", "yes": true})));
        assert_eq!(typed("watch stop"), Some(json!({"type": "pr_watch_stop"})));
        assert_eq!(typed("watch everything").expect("its own")["tries"], 0);
        assert_eq!(typed("watcher"), None);
        assert_eq!(typed("dev"), None);
    }
}
