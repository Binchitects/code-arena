//! The agent's own questions (`ask_person`) in the driver: said to every face, settled by the first to answer.
//!
//! - `question{id, questions: [{header, question, options: [{label, description?}], multi}]}` is said to the faces
//!   when the agent asks, and again (marked `replay`) to a face that comes while it waits, with the rest of the turn.
//! - `question_answer{id, answers: [{picked: [label], text?}]}` or `question_answer{id, skipped: true}` [T] settles it.
//!   A late or repeated answer changes nothing, and neither does one that is neither of the two.
//! - `question_closed{id, answers}`, `question_closed{id, skipped: true}` or `question_closed{id, why}` ends it in every
//!   face: answered, skipped, or no longer asked (the turn stopped, a goal was started).

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use ca_agent::ask_person::{Ask, Asking, Reply, Said, WITHDRAWN, fitted};
use serde_json::{Value, json};
use tokio::sync::{broadcast, oneshot};

use crate::ide_chat::times::TurnTimes;
use crate::ide_ext::{Area, Rule, Shared, send};

/// Why a question ends when its asking is dropped with no reason of its own.
const TURN_ENDED: &str = "the turn ended";

/// The questions that wait, by their number.
#[derive(Default)]
pub(crate) struct Questions {
    waiting: Mutex<HashMap<u64, Waits>>,
    /// A goal set meanwhile waits for the turn's end: what the turn asks until then is not waited for either.
    goal: AtomicBool,
}

struct Waits {
    asked: Vec<Ask>,
    tx: oneshot::Sender<Reply>,
}

impl Questions {
    fn held(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Waits>> {
        self.waiting.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Puts the questions to every face as number `id`, and waits for as long as the person takes: the time is theirs.
    pub(crate) async fn ask(
        &self,
        id: u64,
        q: &Asking<'_>,
        out: &broadcast::Sender<String>,
        times: &TurnTimes,
    ) -> Reply {
        if self.goal.load(Ordering::SeqCst) {
            return Reply::Goal;
        }
        let (tx, rx) = oneshot::channel();
        self.held().insert(id, Waits { asked: q.questions.to_vec(), tx });
        let turns = crate::ide_chat::times::turns_own();
        if turns {
            times.ask(Instant::now(), true);
        }
        let _asked = Asked { all: self, id, q: *q, out, times: turns.then_some(times) };
        send(out, json!({"type": "question", "id": id, "questions": q.questions}));
        rx.await.unwrap_or(Reply::Skipped)
    }

    /// Whether question `id` waits.
    pub(crate) fn waits(&self, id: u64) -> bool {
        self.held().contains_key(&id)
    }

    /// What a face said of a question: the message that closes it in every face. None when it changes nothing: none
    /// waits by that number, or it is no answer.
    fn settle(&self, m: &Value) -> Option<Value> {
        let id = m["id"].as_u64()?;
        let mut held = self.held();
        let waits = held.get(&id)?;
        let reply = if m["skipped"] == true {
            Reply::Skipped
        } else {
            let said: Vec<Said> = m["answers"].as_array()?.iter().map(said).collect();
            fitted(&waits.asked, &said)
        };
        let closed = match &reply {
            Reply::Answered(all) => json!({"type": "question_closed", "id": id, "answers": all}),
            _ => json!({"type": "question_closed", "id": id, "skipped": true}),
        };
        held.remove(&id)?.tx.send(reply).ok()?;
        Some(closed)
    }

    /// A goal set while a turn runs begins once the turn is over: the questions the turn waits on are taken back in
    /// every face, and it waits on no other, so that the goal does not wait for somebody who set it and left.
    pub(crate) fn goal_comes(&self, out: &broadcast::Sender<String>) {
        self.goal.store(true, Ordering::SeqCst);
        let waiting: Vec<(u64, Waits)> = self.held().drain().collect();
        for (id, w) in waiting {
            if w.tx.send(Reply::Goal).is_ok() {
                send(out, json!({"type": "question_closed", "id": id, "why": WITHDRAWN}));
            }
        }
    }

    /// The goal that waited is set (or was refused): from here on the goals themselves say whether to wait.
    pub(crate) fn goal_came(&self) {
        self.goal.store(false, Ordering::SeqCst);
    }
}

/// One answer as a face sends it; what is not one is taken as nothing said.
fn said(v: &Value) -> Said {
    Said {
        picked: v["picked"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect(),
        text: v["text"].as_str().map(str::to_string),
    }
}

/// A question that waits: its wait ends with it, however it ends, and one let go unanswered is closed in every face
/// with why.
struct Asked<'a> {
    all: &'a Questions,
    id: u64,
    q: Asking<'a>,
    out: &'a broadcast::Sender<String>,
    /// The running turn's clock, when the question is the turn's own.
    times: Option<&'a TurnTimes>,
}

impl Drop for Asked<'_> {
    fn drop(&mut self) {
        if let Some(t) = self.times {
            t.ask(Instant::now(), false);
        }
        // Still held: nobody answered it.
        if self.all.held().remove(&self.id).is_some() {
            let why = self.q.withdrawn.get().map_or(TURN_ENDED, String::as_str);
            send(self.out, json!({"type": "question_closed", "id": self.id, "why": why}));
        }
    }
}

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[("question_answer", Rule::Turn)];

    fn shared(sh: &Shared, m: &Value) -> bool {
        if let Some(closed) = sh.kept.of::<Questions>().settle(m) {
            send(&sh.out, closed);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;

    use super::*;

    fn asked() -> Vec<Ask> {
        ca_agent::ask_person::read(&json!({"questions": [
            {"header": "Store", "question": "Which store?", "options": ["SQLite", {"label": "Postgres", "description": "a server"}]},
            {"header": "Parts", "question": "Which parts?", "options": ["a", "b", "c"], "multi": true}
        ]}))
        .expect("questions")
    }

    fn got(rx: &mut broadcast::Receiver<String>) -> Vec<Value> {
        std::iter::from_fn(|| rx.try_recv().ok()).map(|t| serde_json::from_str(&t).expect("json")).collect()
    }

    #[tokio::test]
    async fn the_first_answer_decides_and_a_late_or_a_broken_one_changes_nothing() {
        let (out, mut rx) = broadcast::channel(16);
        let (all, times, questions, withdrawn) = (Questions::default(), TurnTimes::default(), asked(), OnceLock::new());
        let q = Asking { questions: &questions, withdrawn: &withdrawn };
        let answer = async {
            let m = got(&mut rx).remove(0);
            assert_eq!(
                m,
                json!({"type": "question", "id": 7, "questions": [
                    {"header": "Store", "question": "Which store?", "multi": false,
                     "options": [{"label": "SQLite"}, {"label": "Postgres", "description": "a server"}]},
                    {"header": "Parts", "question": "Which parts?", "multi": true,
                     "options": [{"label": "a"}, {"label": "b"}, {"label": "c"}]}
                ]})
            );
            assert_eq!(all.settle(&json!({"id": 8, "skipped": true})), None, "another question's");
            assert_eq!(all.settle(&json!({"id": 7})), None, "no answer");
            assert_eq!(all.settle(&json!({"id": 7, "answers": "SQLite"})), None, "no answer");
            let closed =
                all.settle(&json!({"id": 7, "answers": [{"picked": ["SQLite"]}, {"picked": ["c", "a"], "text": "x"}]}));
            assert_eq!(
                closed,
                Some(json!({"type": "question_closed", "id": 7,
                            "answers": [{"picked": ["SQLite"]}, {"picked": ["a", "c"], "text": "x"}]}))
            );
            assert_eq!(all.settle(&json!({"id": 7, "skipped": true})), None, "answered already");
        };
        let (reply, ()) = tokio::join!(all.ask(7, &q, &out, &times), answer);
        let Reply::Answered(said) = reply else { panic!("answered") };
        assert_eq!(said[1].picked, ["a", "c"]);
        assert!(got(&mut rx).is_empty(), "what closes it is the handler's to say, once");
    }

    #[tokio::test]
    async fn one_let_go_is_closed_with_why_and_its_wait_ends() {
        let (out, mut rx) = broadcast::channel(16);
        let (all, times, questions) = (Questions::default(), TurnTimes::default(), asked());
        for why in [None, Some("a goal")] {
            let withdrawn = OnceLock::new();
            {
                let q = Asking { questions: &questions, withdrawn: &withdrawn };
                let asking = crate::ide_chat::times::own(all.ask(3, &q, &out, &times));
                tokio::pin!(asking);
                assert!(futures_util::poll!(&mut asking).is_pending());
                if let Some(w) = why {
                    withdrawn.set(w.to_string()).expect("set");
                }
            }
            let said = got(&mut rx);
            assert_eq!(said[1], json!({"type": "question_closed", "id": 3, "why": why.unwrap_or(TURN_ENDED)}));
            assert!(all.held().is_empty());
        }
    }

    #[tokio::test]
    async fn a_goal_that_waits_for_the_turns_end_takes_back_what_waits_and_what_is_asked_until_it_is_set() {
        let (out, mut rx) = broadcast::channel(16);
        let (all, times, questions, withdrawn) = (Questions::default(), TurnTimes::default(), asked(), OnceLock::new());
        let q = Asking { questions: &questions, withdrawn: &withdrawn };
        let (reply, ()) = tokio::join!(all.ask(3, &q, &out, &times), async { all.goal_comes(&out) });
        assert_eq!(reply, Reply::Goal);
        let said = got(&mut rx);
        assert_eq!(said.len(), 2, "asked, and closed once: {said:?}");
        assert_eq!(said[1], json!({"type": "question_closed", "id": 3, "why": WITHDRAWN}));
        assert_eq!(all.ask(4, &q, &out, &times).await, Reply::Goal, "asked again in the same turn");
        assert!(got(&mut rx).is_empty(), "no face is asked it");
        all.goal_came();
        let asking = all.ask(5, &q, &out, &times);
        tokio::pin!(asking);
        assert!(futures_util::poll!(&mut asking).is_pending(), "the goals decide again");
    }
}
