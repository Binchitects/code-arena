//! sudo's password, asked of the person when a command they allowed to run as root needs it (`ca_tools::root`).
//!
//! One of the IDE's areas (`ide_ext`). Before every turn, and for a `!command`, it gives the session's tools (and
//! its sub-agents') who asks: the faces that can ask in private, through these messages. With none (the web page
//! alone, a headless run), nobody is asked, and the command fails with words that say to run it in a terminal.
//!
//! Messages:
//! - `root_password_here{}` [T]: a face that asks for a password in a field of its own (the window) is here.
//! - Event `root_password{id, command}`: a command waits for sudo's password.
//! - `root_password_answer{id, password}` or `root_password_answer{id, cancel: true}` [T]: the first face to answer
//!   decides; every face is told `root_password_done{id}`, which a stopped turn also sends.
//! - `state` gains `root_passwords`: the questions still waiting, for a face that comes while one does.
//!
//! The password goes to sudo only: it is never said to the faces, kept, written to the log, the session or the
//! history, given to a hook or the model, and the copy held here is wiped once given.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ca_tools::root::{Asker, Password};
use serde_json::{Value, json};
use tokio::sync::{broadcast, oneshot};
use zeroize::Zeroizing;

use crate::ide_ext::{Area, Ctx, Rule, Shared, send};
use crate::session::Prepared;

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] =
        &[("root_password_answer", Rule::Turn), ("root_password_here", Rule::Turn)];

    fn shared(sh: &Shared, m: &Value) -> bool {
        let waiting = sh.kept.of::<Waiting>();
        if crate::ide_ext::kind(m) == "root_password_here" {
            waiting.here.store(true, Ordering::SeqCst);
        } else if let Some(id) = m["id"].as_u64() {
            answer(&waiting, &sh.out, id, m);
        }
        true
    }

    async fn before_turn(ctx: &mut Ctx<'_>, _message: &str) {
        let asker = asker(ctx.sh);
        ctx.p.agent.ctx.root_password = asker.clone();
        if let Ok(mut c) = ctx.p.crew.lock()
            && let Some(crew) = c.as_mut()
        {
            crew.ctx.root_password = asker;
        }
    }

    fn state(sh: &Shared, _p: Option<&Prepared>, v: &mut Value) {
        v["root_passwords"] = Value::Array(sh.kept.of::<Waiting>().asked());
    }
}

/// Who asks for sudo's password here: the faces, when one that can ask in private is here.
pub fn asker(sh: &Shared) -> Option<Asker> {
    let waiting = sh.kept.of::<Waiting>();
    waiting
        .here
        .load(Ordering::SeqCst)
        .then(|| Asker(Arc::new(Faces { waiting: waiting.clone(), out: sh.out.clone() })))
}

/// A question waiting: who is told the answer, and the question as the faces were sent it.
type Asked = HashMap<u64, (oneshot::Sender<Option<Zeroizing<String>>>, Value)>;

/// The questions waiting for an answer, by id, and whether a face that can answer one is here.
#[derive(Default)]
pub struct Waiting {
    next: AtomicU64,
    asked: Mutex<Asked>,
    here: AtomicBool,
}

impl Waiting {
    fn with<R>(&self, f: impl FnOnce(&mut Asked) -> R) -> R {
        match self.asked.lock() {
            Ok(mut g) => f(&mut g),
            Err(e) => f(&mut e.into_inner()),
        }
    }

    /// The questions still waiting, oldest first.
    fn asked(&self) -> Vec<Value> {
        let mut all: Vec<(u64, Value)> = self.with(|a| a.iter().map(|(id, (_, q))| (*id, q.clone())).collect());
        all.sort_by_key(|(id, _)| *id);
        all.into_iter().map(|(_, q)| q).collect()
    }
}

/// The question as the faces are sent it: the command, never a password.
pub fn question(id: u64, command: &str) -> Value {
    json!({"type": "root_password", "id": id, "command": command})
}

/// What a face answered: none when it cancelled.
pub fn answer_of(m: &Value) -> Option<Zeroizing<String>> {
    if m["cancel"] == true {
        return None;
    }
    m["password"].as_str().map(|p| Zeroizing::new(p.to_string()))
}

/// A face answered: the command is told (once: a later answer to the same question is nothing), every face hears it
/// is answered.
fn answer(waiting: &Waiting, out: &broadcast::Sender<String>, id: u64, m: &Value) {
    if let Some((tell, _)) = waiting.with(|a| a.remove(&id)) {
        let _ = tell.send(answer_of(m));
        send(out, json!({"type": "root_password_done", "id": id}));
    }
}

/// Who asks: every face, the first to answer decides.
struct Faces {
    waiting: Arc<Waiting>,
    out: broadcast::Sender<String>,
}

/// Takes a question away when its command stops waiting for it (the turn was stopped), and tells the faces.
struct Gone<'a> {
    faces: &'a Faces,
    id: u64,
}

impl Drop for Gone<'_> {
    fn drop(&mut self) {
        if self.faces.waiting.with(|a| a.remove(&self.id)).is_some() {
            send(&self.faces.out, json!({"type": "root_password_done", "id": self.id}));
        }
    }
}

#[async_trait::async_trait]
impl Password for Faces {
    async fn ask(&self, command: &str) -> Option<Zeroizing<String>> {
        let id = self.waiting.next.fetch_add(1, Ordering::SeqCst) + 1;
        let (tx, rx) = oneshot::channel();
        let q = question(id, command);
        self.waiting.with(|w| w.insert(id, (tx, q.clone())));
        let _gone = Gone { faces: self, id };
        send(&self.out, q);
        rx.await.ok().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_read_and_a_cancel_is_none() {
        let a = answer_of(&json!({"id": 1, "password": "fake-pass"}));
        assert_eq!(a.as_deref().map(String::as_str), Some("fake-pass"));
        assert!(answer_of(&json!({"id": 1, "cancel": true, "password": "x"})).is_none());
        assert!(answer_of(&json!({"id": 1})).is_none());
    }

    #[tokio::test]
    async fn the_question_says_the_command_and_the_answer_goes_to_the_command_alone() {
        let (out, mut heard) = broadcast::channel(16);
        let waiting = Arc::new(Waiting::default());
        let faces = Faces { waiting: waiting.clone(), out: out.clone() };
        let asking = faces.ask("sudo apt update");
        tokio::pin!(asking);
        tokio::select! {
            _ = &mut asking => panic!("answered with nobody answering"),
            said = heard.recv() => {
                let q: Value = serde_json::from_str(&said.expect("said")).expect("json");
                assert_eq!(q, json!({"type": "root_password", "id": 1, "command": "sudo apt update"}));
            }
        }
        assert_eq!(waiting.asked().len(), 1, "a face that comes later is told of it");
        answer(&waiting, &out, 1, &json!({"id": 1, "password": "canary-7731"}));
        let given = asking.await;
        assert_eq!(given.as_deref().map(String::as_str), Some("canary-7731"));
        let done: Value = serde_json::from_str(&heard.recv().await.expect("done")).expect("json");
        assert_eq!(done, json!({"type": "root_password_done", "id": 1}), "the faces hear no password");
        assert!(waiting.asked().is_empty());
        // A late answer to the same question is nothing.
        answer(&waiting, &out, 1, &json!({"id": 1, "password": "again"}));
        assert!(heard.try_recv().is_err());
    }
}
