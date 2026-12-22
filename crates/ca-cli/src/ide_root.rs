//! sudo's password, asked of the person when a command they allowed to run as root needs it (`ca_tools::root`).
//!
//! One of the IDE's areas (`ide_ext`). Before every turn, and for a `!command`, it gives the session's tools (and
//! its sub-agents') who asks: the faces that can ask in private, through these messages. With none (the web page
//! alone, a headless run), nobody is asked, and the command fails with words that say to run it in a terminal.
//!
//! Messages:
//! - `root_password_here{}` [T]: a face that asks for a password in a field of its own (the window) is here; it
//!   says so again with every `state` it is sent. Its `bye` (it left) takes that back: with no such face left, the
//!   questions waiting are answered as cancelled, and nobody is asked until one says it again.
//! - Event `root_password{id, command}`: a command waits for sudo's password.
//! - `root_password_answer{id, password}` or `root_password_answer{id, cancel: true}` [T]: the first face to answer
//!   decides; every face is told `root_password_done{id}`, which a stopped turn also sends, and so does a question
//!   nobody answered within [`WAIT`] (taken as cancelled: the command is not run).
//! - `state` gains `root_passwords`: the questions still waiting, for a face that comes while one does.
//!
//! The password goes to sudo only: it is never said to the faces, kept, written to the log, the session or the
//! history, given to a hook or the model, and the copy held here is wiped once given.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
        // Both are taken as the driver reads them ([`seen`]): `root_password_here` with the face that said it, and an
        // answer before anything else reads it, its password wiped from the message once given. An answer that comes
        // here without having been seen is given all the same (a question is answered once, by its id).
        if crate::ide_ext::kind(m) == "root_password_answer"
            && let Some(id) = m["id"].as_u64()
        {
            answer(&sh.kept.of::<Waiting>(), &sh.out, id, m);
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

/// How long a question waits for its answer: as long as sudo itself waits for a password typed at a terminal. Past
/// it the question is taken back and the command is not run.
pub const WAIT: Duration = Duration::from_secs(5 * 60);

/// Who asks for sudo's password here: the faces, when one that can ask in private is here.
pub fn asker(sh: &Shared) -> Option<Asker> {
    let waiting = sh.kept.of::<Waiting>();
    waiting.is_here().then(|| {
        let faces: Arc<dyn Password> = Arc::new(Faces { waiting: waiting.clone(), out: sh.out.clone(), within: WAIT });
        Asker(Arc::new(crate::ide_notify::Told::new(sh, faces)))
    })
}

/// A face's message, with the face that sent it (none: the driver's own), as the driver reads it, first: one that
/// can ask in private says so, one that leaves (`bye`) is no longer asked, and an answer is given to its command,
/// its password then wiped from the message (no later reader of it sees one).
pub fn seen(sh: &Shared, face: Option<u64>, m: &mut Value) {
    match (crate::ide_ext::kind(m), face) {
        ("root_password_here", Some(face)) => sh.kept.of::<Waiting>().came(face),
        ("bye", Some(face)) => sh.kept.of::<Waiting>().left(face, &sh.out),
        ("root_password_answer", _) => {
            if let Some(id) = m["id"].as_u64() {
                answer(&sh.kept.of::<Waiting>(), &sh.out, id, m);
            }
            wipe(m);
        }
        _ => {}
    }
}

/// The password an answer carried, wiped: its bytes zeroed, and the message left with none.
fn wipe(m: &mut Value) {
    if let Some(Value::String(p)) = m.get_mut("password") {
        zeroize::Zeroize::zeroize(p);
    }
    if let Some(o) = m.as_object_mut() {
        o.remove("password");
    }
}

/// A question waiting: who is told the answer, and the question as the faces were sent it.
type Asked = HashMap<u64, (oneshot::Sender<Option<Zeroizing<String>>>, Value)>;

/// The questions waiting for an answer, by id, and the faces here that can answer one.
#[derive(Default)]
pub struct Waiting {
    next: AtomicU64,
    asked: Mutex<Asked>,
    here: Mutex<HashSet<u64>>,
}

impl Waiting {
    fn with<R>(&self, f: impl FnOnce(&mut Asked) -> R) -> R {
        match self.asked.lock() {
            Ok(mut g) => f(&mut g),
            Err(e) => f(&mut e.into_inner()),
        }
    }

    fn is_here(&self) -> bool {
        self.here.lock().map(|h| !h.is_empty()).unwrap_or(false)
    }

    fn came(&self, face: u64) {
        if let Ok(mut h) = self.here.lock() {
            h.insert(face);
        }
    }

    /// A face left: with none that can answer left, the questions waiting are answered as cancelled (the faces told
    /// each is done), so no command waits for a window that is gone.
    fn left(&self, face: u64, out: &broadcast::Sender<String>) {
        let none = self.here.lock().map(|mut h| h.remove(&face) && h.is_empty()).unwrap_or(false);
        if !none {
            return;
        }
        let gone: Vec<(u64, oneshot::Sender<Option<Zeroizing<String>>>)> =
            self.with(|a| a.drain().map(|(id, (tell, _))| (id, tell)).collect());
        for (id, tell) in gone {
            let _ = tell.send(None);
            send(out, json!({"type": "root_password_done", "id": id}));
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

/// Who asks: every face, the first to answer decides, within `within`.
struct Faces {
    waiting: Arc<Waiting>,
    out: broadcast::Sender<String>,
    within: Duration,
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
        // Unanswered in time (the window gone, or the person away): taken back, as if cancelled.
        tokio::time::timeout(self.within, rx).await.ok().and_then(Result::ok).flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answers_password_is_wiped_from_its_message() {
        let mut m = json!({"type": "root_password_answer", "id": 1, "password": "canary-7731"});
        wipe(&mut m);
        assert_eq!(m, json!({"type": "root_password_answer", "id": 1}));
    }

    #[test]
    fn an_answer_is_read_and_a_cancel_is_none() {
        let a = answer_of(&json!({"id": 1, "password": "fake-pass"}));
        assert_eq!(a.as_deref().map(String::as_str), Some("fake-pass"));
        assert!(answer_of(&json!({"id": 1, "cancel": true, "password": "x"})).is_none());
        assert!(answer_of(&json!({"id": 1})).is_none());
    }

    /// A question nobody answers in time is taken back, and the command is not run: the faces are told it is done.
    #[tokio::test]
    async fn a_question_nobody_answers_in_time_is_taken_back() {
        let (out, mut heard) = broadcast::channel(16);
        let waiting = Arc::new(Waiting::default());
        let faces = Faces { waiting: waiting.clone(), out, within: Duration::from_millis(50) };
        assert!(faces.ask("sudo apt update").await.is_none());
        assert!(waiting.asked().is_empty());
        let said: Vec<Value> =
            std::iter::from_fn(|| heard.try_recv().ok()).map(|t| serde_json::from_str(&t).expect("json")).collect();
        assert_eq!(said.last(), Some(&json!({"type": "root_password_done", "id": 1})), "{said:?}");
    }

    /// Once the last face that can ask has left, nobody is asked, and a question waiting is answered as cancelled.
    #[tokio::test]
    async fn with_the_window_gone_nobody_is_asked_and_a_waiting_question_ends() {
        let (out, mut heard) = broadcast::channel(16);
        let waiting = Arc::new(Waiting::default());
        assert!(!waiting.is_here());
        waiting.came(1);
        waiting.came(2);
        waiting.left(1, &out);
        assert!(waiting.is_here(), "another window still asks");
        let faces = Faces { waiting: waiting.clone(), out: out.clone(), within: WAIT };
        let asking = faces.ask("sudo apt update");
        tokio::pin!(asking);
        tokio::select! {
            _ = &mut asking => panic!("answered with nobody answering"),
            said = heard.recv() => assert!(said.expect("asked").contains("\"root_password\"")),
        }
        waiting.left(2, &out);
        assert!(!waiting.is_here());
        assert!(asking.await.is_none(), "the command is not run");
        let done: Value = serde_json::from_str(&heard.recv().await.expect("done")).expect("json");
        assert_eq!(done, json!({"type": "root_password_done", "id": 1}));
        waiting.came(3);
        assert!(waiting.is_here(), "a window that comes back asks again");
    }

    #[tokio::test]
    async fn the_question_says_the_command_and_the_answer_goes_to_the_command_alone() {
        let (out, mut heard) = broadcast::channel(16);
        let waiting = Arc::new(Waiting::default());
        let faces = Faces { waiting: waiting.clone(), out: out.clone(), within: WAIT };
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
