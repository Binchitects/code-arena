//! What a session had besides its messages when Code Arena ended, kept with the session so that it is there when the
//! session is taken up again: the messages that waited for a turn, the loops, the watch of a pull request and the
//! background commands. Nothing of it is sent, started or stopped unasked: the person is told what there is and how
//! to have it (`/queued`, `/loop again`, `/pr watch`, `/jobs stop-left`). The messages are taken into the queue of the
//! run that takes the session up ([`queue_left`], `session::line`), which holds them until the person continues it.
//!
//! Each is kept twice over: what this run has now (`queued`), and what an earlier run left and nobody has answered for
//! (`queued_left`), moved there as the session is taken up, so that what this run keeps does not write over it.

use std::sync::{Arc, Mutex};

use ca_llm::Role;
use ca_session::Store;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::schedules::Proc;

pub const QUEUED: &str = "queued";
pub const LOOPS: &str = "loops";
pub const WATCH: &str = "watch";
pub const JOBS: &str = "jobs";
const DRAFT: &str = "draft";

/// A message that waited for a turn. `after`: the session's last message when it was sent, so that one the turn read
/// meanwhile (it is in the session then) is not offered again.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Queued {
    pub text: String,
    #[serde(default)]
    pub after: i64,
    /// One of the queue (`session::line`), which runs as a turn of its own: the whole of it. A version that does not
    /// know the queue reads the words, and offers them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<InLine>,
    /// The phone that sent it, by its name. In a session that is in yolo mode by then it does not begin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
}

/// Words that wait for the running turn's next step, or its end.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Words {
    pub text: String,
    /// The phone that sent them, by its name.
    pub phone: Option<String>,
}

/// What a message of the queue is kept with.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct InLine {
    /// Its own name, the same in every run.
    pub uid: String,
    /// The process that has it in its queue ([`super::holder`]).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
    /// The message as the face sent it (null: the words are all of it).
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub msg: serde_json::Value,
    /// What the faces show with it (its quote, the names of its files).
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub fields: serde_json::Map<String, serde_json::Value>,
    /// What the editor showed as it was sent, as the model is to read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Its turn was begun, with this as the session's last message then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub began: Option<i64>,
    /// An earlier run began its turn and ended before the session had anything of it: it may have been done already.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub again: bool,
}

impl Queued {
    /// The same message, kept twice over (Code Arena ended between two writes).
    fn is(&self, other: &Queued) -> bool {
        match (&self.line, &other.line) {
            (Some(a), Some(b)) => a.uid == b.uid,
            _ => self.text == other.text && self.after == other.after,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Loop {
    pub every: u64,
    pub prompt: String,
    #[serde(default)]
    pub edits: bool,
}

/// A background command, by the process it ran as.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub proc: Proc,
    pub command: String,
}

impl Job {
    /// It runs for certain: told from a later process given its id by when it started.
    pub fn runs(&self) -> bool {
        self.proc.start.is_some() && self.proc.alive() == Some(true)
    }
}

fn left_of(kind: &str) -> String {
    format!("{kind}_left")
}

fn read<T: DeserializeOwned>(store: &Store, session: &str, kind: &str) -> Vec<T> {
    let text = store.kept(session, kind).ok().flatten();
    text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn write<T: Serialize>(store: &Store, session: &str, kind: &str, all: &[T]) {
    let text = (!all.is_empty()).then(|| serde_json::to_string(all).unwrap_or_default());
    if let Err(e) = store.set_kept(session, kind, text.as_deref()) {
        crate::log::line(&format!("{kind} of the session was not kept: {e}"));
    }
}

/// What this run has of `kind` now.
pub fn keep<T: Serialize>(store: &Store, session: &str, kind: &str, all: &[T]) {
    write(store, session, kind, all);
}

/// What an earlier run left of `kind`.
pub fn left<T: DeserializeOwned>(store: &Store, session: &str, kind: &str) -> Vec<T> {
    read(store, session, &left_of(kind))
}

/// What was left of `kind` is answered for: not offered again.
pub fn forget(store: &Store, session: &str, kind: &str) {
    write::<()>(store, session, &left_of(kind), &[]);
}

/// The last message the session has; -1 before its first, which is number 0.
pub fn last_seq(store: &Store, session: &str) -> i64 {
    store.page(session, 1, None).ok().and_then(|p| p.messages.last().map(|m| m.seq)).unwrap_or(-1)
}

/// The messages that wait now: `texts` for the running turn's next step or its end, and the queue's (`line`).
pub fn keep_queued(store: &Store, session: &str, texts: &[String], line: &[Queued]) {
    let words: Vec<Words> = texts.iter().map(|t| Words { text: t.clone(), phone: None }).collect();
    keep_words(store, session, &words, line);
}

/// [`keep_queued`], each of the words with who sent it.
pub fn keep_words(store: &Store, session: &str, texts: &[Words], line: &[Queued]) {
    let had: Vec<Queued> = read(store, session, QUEUED);
    if had.is_empty() && texts.is_empty() && line.is_empty() {
        return;
    }
    let (lined, mut had): (Vec<Queued>, Vec<Queued>) = had.into_iter().partition(|q| q.line.is_some());
    let now = last_seq(store, session);
    let mut all: Vec<Queued> = texts
        .iter()
        .map(|t| {
            let mut q = match had.iter().position(|q| q.text == t.text) {
                Some(i) => had.remove(i),
                None => Queued { text: t.text.clone(), after: now, ..Default::default() },
            };
            q.phone.clone_from(&t.phone);
            q
        })
        .collect();
    let me = super::holder();
    all.extend(line.iter().cloned().map(|mut q| {
        if let Some(l) = &mut q.line {
            l.by.clone_from(&me);
        }
        q
    }));
    // The queue of another Code Arena that has the session open is its own to change.
    let (gone, others): (Vec<Queued>, Vec<Queued>) = lined
        .into_iter()
        .filter(|q| !line.iter().any(|l| l.is(q)))
        .partition(|q| q.line.as_ref().is_some_and(|l| l.by == me));
    all.extend(others);
    // One a turn took and could not save is not gone yet.
    let mut held = super::held_words(session);
    for q in had.into_iter().chain(gone) {
        if let Some(i) = held.iter().position(|w| *w == q.text) {
            held.remove(i);
            all.push(q);
        }
    }
    write(store, session, QUEUED, &all);
}

/// Whether the session has the message by now: the turn read it before the program ended.
fn was_read(store: &Store, session: &str, q: &Queued) -> bool {
    let line = q.line.as_ref();
    // One of the queue runs only as a turn of its own: before that was begun, the same words are another message's.
    let after = match line.map(|l| l.began) {
        Some(None) => return false,
        Some(Some(began)) => began,
        None => q.after,
    };
    // Far enough back for what one turn adds after it.
    store.page(session, 500, None).is_ok_and(|p| {
        // The words the model read are not those that were kept (a command's text, a quote, files): what the person
        // said first after its turn began is it.
        let own = |m: &ca_llm::Message| m.role == Role::User && (line.is_some() || m.content == q.text);
        p.messages.iter().any(|m| m.seq > after && own(&m.message))
            // A turn so long that its question is further back.
            || line.is_some() && p.messages.len() >= 500 && p.messages[0].seq > after + 1
    })
}

/// The session is taken up by this process, which no other has open: what the run before had is left to the person.
pub fn take_up(store: &Store, session: &str) {
    let mut queued: Vec<Queued> = left(store, session, QUEUED);
    let waited: Vec<Queued> = read(store, session, QUEUED);
    for q in waited {
        if !queued.iter().any(|had| had.is(&q)) && !was_read(store, session, &q) {
            queued.push(q);
        }
    }
    write(store, session, &left_of(QUEUED), &queued);

    let mut loops: Vec<Loop> = left(store, session, LOOPS);
    for l in read::<Loop>(store, session, LOOPS) {
        if !loops.contains(&l) {
            loops.push(l);
        }
    }
    write(store, session, &left_of(LOOPS), &loops);

    let watch: Vec<u32> = read(store, session, WATCH);
    if !watch.is_empty() {
        write(store, session, &left_of(WATCH), &watch);
    }

    let mut jobs: Vec<Job> = left(store, session, JOBS);
    jobs.extend(read::<Job>(store, session, JOBS));
    jobs.retain(|j| j.proc.alive() != Some(false));
    write(store, session, &left_of(JOBS), &jobs);

    for kind in [QUEUED, LOOPS, WATCH, JOBS] {
        write::<()>(store, session, kind, &[]);
    }
}

/// The messages an earlier run left, for the queue of this one: kept as its own from here on, and no longer as left.
pub fn queue_left(store: &Store, session: &str) -> Vec<Queued> {
    let mut queued: Vec<Queued> = left(store, session, QUEUED);
    if queued.is_empty() || super::cut_off::held_elsewhere(store, session) {
        return Vec::new();
    }
    for q in &mut queued {
        let line = q.line.get_or_insert_with(|| InLine { uid: super::line::uid(), ..Default::default() });
        line.by = super::holder();
        line.again |= line.began.take().is_some();
    }
    // Kept as this run's before it is forgotten as left: ended in between, it is there twice, and taken up once.
    let mut all: Vec<Queued> = read(store, session, QUEUED);
    all.retain(|q| !queued.iter().any(|had| had.is(q)));
    all.extend(queued.iter().cloned());
    write(store, session, QUEUED, &all);
    forget(store, session, QUEUED);
    queued
}

/// The background commands an earlier run left that may run still.
pub fn jobs_left(store: &Store, session: &str) -> Vec<Job> {
    let mut jobs: Vec<Job> = left(store, session, JOBS);
    jobs.retain(|j| j.proc.alive() != Some(false));
    jobs
}

fn job_line(j: &Job) -> String {
    let may = if j.runs() { "" } else { ", if it runs still" };
    format!("pid {}{may}: {}", j.proc.pid, j.command)
}

/// What is said of the background commands left.
pub fn jobs_words(jobs: &[Job]) -> Option<String> {
    (!jobs.is_empty()).then(|| {
        format!(
            "Commands Code Arena started before still run, or may (it ended without stopping them):\n{}",
            jobs.iter().map(job_line).collect::<Vec<_>>().join("\n")
        )
    })
}

/// What the model is told of them, so that it does not start them a second time.
pub fn jobs_note(jobs: &[Job]) -> Option<String> {
    jobs_words(jobs).map(|w| {
        format!(
            "(Code Arena: {w}\nDo not start one of these again while it runs: look at it first, or stop it if the task \
             needs a fresh one.)"
        )
    })
}

/// What the person is told of all that was left but the messages (the queue has them), a paragraph each.
pub fn notices(store: &Store, session: &str) -> Vec<String> {
    let mut all = Vec::new();
    let loops: Vec<Loop> = left(store, session, LOOPS);
    if !loops.is_empty() {
        let lines: Vec<String> = loops
            .iter()
            .map(|l| format!("every {}: {}", crate::schedules::interval_words(l.every), l.prompt))
            .collect();
        all.push(format!(
            "These loops ended with the session and do not run now:\n{}\n/loop again starts them, /loop forget drops \
             them.",
            lines.join("\n")
        ));
    }
    if let Some(tries) = left::<u32>(store, session, WATCH).first() {
        all.push(format!(
            "A pull request's checks were watched here, and are not now. /pr watch {tries} watches again, /pr stop \
             drops this."
        ));
    }
    if let Some(w) = jobs_words(&jobs_left(store, session)) {
        all.push(format!("{w}\n/jobs stop-left stops them."));
    }
    all
}

/// What is typed and not sent, kept for the session (empty: nothing).
pub fn keep_draft(store: &Store, session: &str, text: &str) {
    let all = if text.is_empty() { vec![] } else { vec![text] };
    write(store, session, DRAFT, &all);
}

pub fn draft(store: &Store, session: &str) -> Option<String> {
    read::<String>(store, session, DRAFT).pop()
}

/// The session's background commands, kept as they start and end, and those left which are not to be started twice.
pub struct Ledger {
    pub store: Arc<Mutex<Store>>,
    pub session: String,
}

impl ca_tools::jobs::Ledger for Ledger {
    fn running(&self, jobs: &[(u32, String)]) {
        let all: Vec<Job> =
            jobs.iter().map(|(pid, command)| Job { proc: Proc::of(*pid), command: command.clone() }).collect();
        if let Ok(store) = self.store.lock() {
            keep(&store, &self.session, JOBS, &all);
        }
    }

    fn still_runs(&self, command: &str) -> Option<u32> {
        let store = self.store.lock().ok()?;
        jobs_left(&store, &self.session).iter().find(|j| j.command == command && j.runs()).map(|j| j.proc.pid)
    }
}

/// `/jobs stop-left`: those that run for certain are ended with all they started; the rest are forgotten.
pub fn stop_left(store: &Store, session: &str) -> String {
    let jobs = jobs_left(store, session);
    if jobs.is_empty() {
        return "No command is left running from before.".into();
    }
    let mut said = Vec::new();
    for j in &jobs {
        // Looked at again as the last step before it is ended: it may have ended while those before it were, and its id
        // be another process's.
        if j.runs() {
            ca_tools::jobs::kill_group(Some(j.proc.pid));
            said.push(format!("Stopped pid {}: {}", j.proc.pid, j.command));
        } else {
            said.push(format!("Not stopped (it cannot be told whether pid {} is still it): {}", j.proc.pid, j.command));
        }
    }
    forget(store, session, JOBS);
    said.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (Store, String) {
        let store = Store::in_memory().expect("store");
        let id = store.create("/w", "m", "ask").expect("session");
        (store, id)
    }

    #[test]
    fn what_waited_is_offered_by_the_next_run_and_is_not_written_over_or_sent_unasked() {
        let (store, id) = store();
        keep_queued(&store, &id, &["and the tests".into(), "/compact".into()], &[]);
        keep(&store, &id, LOOPS, &[Loop { every: 1800, prompt: "look at CI".into(), edits: false }]);
        keep(&store, &id, WATCH, &[3u32]);
        // The program ends; the next one takes the session up, and keeps its own.
        take_up(&store, &id);
        let said = notices(&store, &id).join("\n\n");
        assert!(said.contains("every 30m: look at CI"), "{said}");
        assert!(said.contains("/pr watch 3"), "{said}");
        let texts = |all: &[Queued]| all.iter().map(|q| q.text.clone()).collect::<Vec<_>>();
        let line = queue_left(&store, &id);
        assert_eq!(texts(&line), ["and the tests", "/compact"]);
        assert!(queue_left(&store, &id).is_empty(), "taken once");
        keep_queued(&store, &id, &["new".into()], &line);
        // It ends again with none of them sent: all three are there, each once.
        take_up(&store, &id);
        let line = queue_left(&store, &id);
        assert_eq!(texts(&line), ["new", "and the tests", "/compact"]);
        let uids: std::collections::HashSet<_> = line.iter().map(|q| q.line.clone().expect("line").uid).collect();
        assert_eq!(uids.len(), 3);
        // Two of them sent or taken back: one is left.
        keep_queued(&store, &id, &[], &line[1..2]);
        take_up(&store, &id);
        assert_eq!(texts(&queue_left(&store, &id)), ["and the tests"]);
    }

    fn lined(text: &str, began: Option<i64>) -> Queued {
        let line = InLine { uid: super::super::line::uid(), began, ..Default::default() };
        Queued { text: text.into(), after: -1, line: Some(line), phone: None }
    }

    #[test]
    fn one_of_the_queue_whose_turn_began_is_offered_again_only_when_the_session_has_nothing_of_it() {
        let (store, id) = store();
        store.append(&id, &ca_llm::Message::user("go"), true).expect("go");
        let now = last_seq(&store, &id);
        // Code Arena ended before the turn's request was kept: it is there still, and said to have been begun.
        keep_queued(&store, &id, &[], &[lined("/explain it", Some(now)), lined("go", None)]);
        take_up(&store, &id);
        let left = queue_left(&store, &id);
        assert_eq!(left.iter().map(|q| q.text.as_str()).collect::<Vec<_>>(), ["/explain it", "go"]);
        assert_eq!(left.iter().map(|q| q.line.as_ref().expect("line").again).collect::<Vec<_>>(), [true, false]);
        // Whatever is said meanwhile is not its turn.
        store.append(&id, &ca_llm::Message::user("something else"), true).expect("another");
        take_up(&store, &id);
        let mut left = queue_left(&store, &id);
        assert_eq!(left.len(), 2);
        // Begun again, and kept by the session: in the command's own words, which are not those of the queue.
        left[0].line.as_mut().expect("line").began = Some(last_seq(&store, &id));
        keep_queued(&store, &id, &[], &left);
        store.append(&id, &ca_llm::Message::user("Explain it at length."), true).expect("its turn");
        take_up(&store, &id);
        let left = queue_left(&store, &id);
        assert_eq!(left.iter().map(|q| q.text.as_str()).collect::<Vec<_>>(), ["go"]);
    }

    #[test]
    fn the_queue_of_another_process_with_the_session_open_is_left_alone() {
        let (store, id) = store();
        let mut theirs = lined("theirs", None);
        theirs.line.as_mut().expect("line").by = "another".into();
        write(&store, &id, QUEUED, &[theirs]);
        keep_queued(&store, &id, &[], &[lined("mine", None)]);
        keep_queued(&store, &id, &[], &[]);
        let all: Vec<Queued> = read(&store, &id, QUEUED);
        assert_eq!(all.iter().map(|q| q.text.as_str()).collect::<Vec<_>>(), ["theirs"]);
    }

    #[test]
    fn a_version_that_knows_no_queue_reads_the_words() {
        #[derive(Deserialize)]
        struct Then {
            text: String,
            #[serde(default)]
            after: i64,
        }
        let all: Vec<Then> =
            serde_json::from_str(&serde_json::to_string(&[lined("go", None)]).expect("json")).expect("read");
        assert_eq!((all[0].text.as_str(), all[0].after), ("go", -1));
        let now: Vec<Queued> = serde_json::from_str(r#"[{"text":"go","after":3}]"#).expect("read");
        assert_eq!(now, [Queued { text: "go".into(), after: 3, ..Default::default() }]);
    }

    #[test]
    fn a_waiting_message_the_turn_could_not_save_stays_kept() {
        use ca_agent::Recorder as _;
        let dir = tempfile::tempdir().expect("dir");
        let store = Arc::new(Mutex::new(Store::open(&dir.path().join("sessions.db")).expect("store")));
        let id = store.lock().expect("lock").create("/w", "m", "ask").expect("session");
        let long = "and the tests ".repeat(20_000);
        keep_queued(&store.lock().expect("lock"), &id, std::slice::from_ref(&long), &[]);
        let mut r = crate::session::StoreRecorder {
            store: store.clone(),
            session: id.clone(),
            sync: None,
            unsaved: Default::default(),
        };
        store.lock().expect("lock").set_full(true).expect("full");
        assert_eq!(r.record(&ca_llm::Message::user(long.clone()), false), None, "held");
        // The turn took it from the queue: nothing waits there, and it is not in the session.
        keep_queued(&store.lock().expect("lock"), &id, &[], &[]);
        assert_eq!(read::<Queued>(&store.lock().expect("lock"), &id, QUEUED).len(), 1);
        store.lock().expect("lock").set_full(false).expect("room");
        assert_eq!(r.unsaved(), None);
        let s = store.lock().expect("lock");
        take_up(&s, &id);
        assert!(left::<Queued>(&s, &id, QUEUED).is_empty(), "saved after all: not offered again");
    }

    #[test]
    fn a_message_the_turn_read_before_the_program_ended_is_not_offered_again() {
        let (store, id) = store();
        store.append(&id, &ca_llm::Message::user("go"), true).expect("go");
        // The same words said before do not count: only what came after it was queued.
        keep_queued(&store, &id, &["go".into(), "also this".into()], &[]);
        store.append(&id, &ca_llm::Message::user("also this"), false).expect("read");
        take_up(&store, &id);
        let texts: Vec<String> = left::<Queued>(&store, &id, QUEUED).into_iter().map(|q| q.text).collect();
        assert_eq!(texts, ["go"]);
    }

    #[test]
    fn the_draft_is_the_sessions_own_and_nothing_typed_leaves_none() {
        let (store, id) = store();
        keep_draft(&store, &id, "a long ask");
        take_up(&store, &id);
        assert_eq!(draft(&store, &id).as_deref(), Some("a long ask"));
        keep_draft(&store, &id, "");
        assert_eq!(draft(&store, &id), None);
    }

    #[test]
    fn a_command_left_running_is_named_blocks_a_second_start_and_is_stopped_when_asked() {
        let (store, id) = store();
        let mut child = crate::schedules::waiting_child();
        // Its input is held open here to the end: it ends only by being stopped.
        let _input = child.stdin.take();
        let store = Arc::new(Mutex::new(store));
        let ledger = Ledger { store: store.clone(), session: id.clone() };
        ca_tools::jobs::Ledger::running(&ledger, &[(child.id(), "npm run dev".into())]);
        assert_eq!(ca_tools::jobs::Ledger::still_runs(&ledger, "npm run dev"), None, "this run's own");
        take_up(&store.lock().expect("store"), &id);
        assert_eq!(ca_tools::jobs::Ledger::still_runs(&ledger, "npm run dev"), Some(child.id()));
        assert!(jobs_note(&jobs_left(&store.lock().expect("store"), &id)).expect("note").contains("npm run dev"));
        let told = notices(&store.lock().expect("store"), &id).join("\n");
        assert!(told.contains("/jobs stop-left") && !told.contains("if it runs still"), "{told}");
        assert!(child.try_wait().expect("looked at").is_none(), "taking the session up stops nothing");
        let said = stop_left(&store.lock().expect("store"), &id);
        assert!(said.starts_with("Stopped pid"), "{said}");
        child.wait().expect("ended");
        assert_eq!(ca_tools::jobs::Ledger::still_runs(&ledger, "npm run dev"), None);
    }

    #[test]
    fn a_process_that_cannot_be_told_from_a_later_one_is_not_stopped_and_that_is_said() {
        let (store, id) = store();
        let mut child = crate::schedules::waiting_child();
        let _input = child.stdin.take();
        let began = Proc::of(child.id());
        let left = |start| Job { proc: Proc { start, ..began.clone() }, command: "npm run dev".into() };
        // Kept by a version that kept no start, and by one whose process ended: its id is another program's now.
        write(&store, &id, &left_of(JOBS), &[left(None), left(began.start.map(|s| s + 1))]);
        assert_eq!(jobs_left(&store, &id), [left(None)], "the other is known to have ended");
        let said = stop_left(&store, &id);
        // On Linux a start is always read: a record without one is from no version of it, and is not stopped either.
        assert!(said.starts_with("Not stopped (it cannot be told"), "{said}");
        assert!(child.try_wait().expect("looked at").is_none(), "it runs on");
        child.kill().expect("ended");
        child.wait().expect("ended");
    }
}
