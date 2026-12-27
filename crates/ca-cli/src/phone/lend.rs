//! A program with a session open lends it to the phone process: it says how the session stands (`lend_session`), and
//! passes on what the session says (`lend`) only while a phone follows it.
//!
//! [`Teller`] makes the session's words the phone's: every message of the driver's is looked at by its name first, and
//! what no phone is told is not read further. It runs on a thread of its own, so that neither the session's loop nor a
//! window waits for it. [`pipe`] is how a driver the phone process started itself (`ide --stdio --client phone`) says
//! them, over the pipes it has; `lend/line.rs` is how a window, a page and an extension do, over a line of their own.

use std::borrow::Cow;
use std::collections::HashSet;
use std::io::Write;
use std::sync::{Arc, Mutex, PoisonError};

use ca_phone::wire::names::{self, Right, Way};
use ca_phone::wire::shape;
use serde_json::{Value, json};
use tokio::sync::broadcast::{self, error::RecvError};

use crate::ide::Asks;
use crate::ide_ext::Shared;
use crate::ide_phone::question::{Place, Told};
use crate::ide_phone::{FOLLOWED, LEFT, Now, PHONES, Phones, TOLD};
use crate::remote_face::begins_as;

use super::passes;

pub mod line;

/// This line's own number (`lend_hello.lend`): a program of another version is lent as long as both know it.
pub const LINE: u64 = 1;

/// What a message of the driver's is said with on a line of this kind.
fn lent(session: &str, to: Option<u64>, m: Value) -> Value {
    let mut v = json!({"type": "lend", "session": session, "m": m});
    if let Some(to) = to {
        v["to"] = json!(to);
    }
    v
}

/// How the session stands, as `lend_session` says it.
pub fn stands(now: &Now, ask: Option<&str>) -> Value {
    let mut v = json!({"type": "lend_session"});
    if now.session.is_empty() {
        return v;
    }
    v["session"] = json!(now.session);
    v["folder"] = json!(now.folder);
    v["mode"] = json!(now.mode);
    if !now.title.is_empty() {
        v["title"] = json!(now.title);
    }
    let waits = ask.is_some() || now.asking > 0;
    // A turn is over and its work is not: who looks at this does not end the program, nor say that all is done.
    let beside = now.state != "working" && now.beside != 0;
    v["state"] = json!(match now.state {
        _ if waits => "waiting",
        _ if beside => "working",
        "" => "idle",
        state => state,
    });
    if let Some(ask) = ask {
        v["ask"] = json!(ask);
    }
    let since = if beside { now.beside_since } else { now.since };
    if since > 0 {
        v["since"] = json!(since);
    }
    shape::tell(Way::LenderToComputer, &v).unwrap_or(json!({"type": "lend_session"}))
}

/// The one line of phones a message is for, read off its beginning (`to_face` comes first). `None`: it is another
/// face's; `Some(None)`: it is everybody's.
fn addressed(text: &str) -> Option<Option<u64>> {
    if !text.starts_with("{\"to_face\":") {
        return Some(None);
    }
    let digits = text.strip_prefix("{\"to_face\":")?;
    let end = digits.bytes().take_while(u8::is_ascii_digit).count();
    let face: u64 = digits[..end].parse().ok()?;
    face.checked_sub(PHONES).map(Some)
}

/// A message's name, read off its beginning; one that says it further back is read for it.
fn named(text: &str) -> Option<Cow<'_, str>> {
    #[derive(serde::Deserialize)]
    struct Head<'a> {
        #[serde(borrow, rename = "type")]
        kind: Cow<'a, str>,
    }
    first(text).map(Cow::Borrowed).or_else(|| serde_json::from_str::<Head>(text).ok().map(|h| h.kind))
}

fn first(text: &str) -> Option<&str> {
    let mut rest = text.strip_prefix('{')?;
    if let Some(to) = rest.strip_prefix("\"to_face\":") {
        rest = to.trim_start_matches(|c: char| c.is_ascii_digit()).strip_prefix(',')?;
    }
    let name = rest.strip_prefix("\"type\":\"")?;
    // Looked for in a name's length alone: the rest of a long message is not read.
    let end = name.bytes().take(64).position(|b| b == b'"')?;
    Some(&name[..end])
}

/// The session's words made a phone's.
pub struct Teller {
    sh: Shared,
    asks: Arc<Asks>,
    phones: Arc<Phones>,
    /// The session phones follow (none: none does).
    followed: Option<String>,
    /// The questions of jobs the followers were told, by their number.
    jobs: HashSet<u64>,
    /// The question whose answer was told to the line it came from: said to everybody a moment later, it is known.
    settled: Option<Value>,
    /// The store read from here, on a connection of its own.
    store: Option<ca_session::Store>,
}

impl Teller {
    pub fn new(sh: Shared) -> Teller {
        let (asks, phones) = (sh.kept.of::<Asks>(), sh.kept.of::<Phones>());
        Teller { sh, asks, phones, followed: None, jobs: HashSet::new(), settled: None, store: None }
    }

    /// The driver works in another session now.
    pub fn moved(&mut self, sh: Shared) {
        self.sh = sh;
    }

    /// The line went: nobody follows from here on.
    fn gone(&mut self) {
        self.followed = None;
        self.jobs.clear();
    }

    pub fn follows(&self) -> bool {
        self.followed.is_some()
    }

    /// Some messages were passed over, as this end was too slow for them.
    pub fn behind(&self) -> Option<Value> {
        self.followed.as_deref().map(|s| lent(s, None, json!({"type": "behind"})))
    }

    /// Words a phone named by a key came to nothing after all (the session refused them, a task was not begun): they
    /// are not remembered as taken, so that the same words sent again under that key are new. Looked at before the
    /// phone is told, and read no further than the name unless it is one of the two.
    fn not_taken(&self, text: &str) {
        if !matches!(first(text), Some("refused" | "agent_task_new")) {
            return;
        }
        let Ok(m) = serde_json::from_str::<Value>(text) else { return };
        if m["type"] == "refused" || !m["error"].is_null() {
            self.phones.forget(&m["key"]);
        }
    }

    /// What of a message of the driver's goes to the phones, as lines of this kind.
    pub fn lines(&mut self, text: &str) -> Vec<Value> {
        self.not_taken(text);
        let Some(to) = addressed(text) else { return vec![] };
        let Some(name) = named(text) else { return vec![] };
        // The answer to a line that asked is that line's, followed or not.
        let to = to.or_else(|| self.phones.asker(&name));
        if to.is_none() && self.followed.is_none() {
            return vec![];
        }
        let own = matches!(&*name, FOLLOWED | LEFT | TOLD);
        if (own && to.is_none()) || (!own && name != "ask" && names::find(Way::ComputerToPhone, &name).is_none()) {
            return vec![];
        }
        let Ok(mut m) = serde_json::from_str::<Value>(text) else { return vec![] };
        if let Some(o) = m.as_object_mut() {
            o.shift_remove("to_face");
        }
        let named_in_it = m["session"].as_str().map(str::to_string);
        let mut out = Vec::new();
        match m["type"].as_str().unwrap_or("") {
            FOLLOWED => {
                self.followed = named_in_it;
                self.jobs.clear();
            }
            LEFT => {
                self.followed = None;
                self.jobs.clear();
            }
            kind => {
                let kind = kind.to_string();
                let session = named_in_it.filter(|_| to.is_some()).or_else(|| self.followed.clone());
                let session = session.unwrap_or_else(|| self.sh.session.clone());
                let told: Vec<Value> = match kind.as_str() {
                    // One question by its name (a line that asked for it).
                    TOLD => vec![self.asked(m["id"].as_str().unwrap_or(""), &m)],
                    "ask" => {
                        let id = format!("turn:{}", m["id"].as_u64().unwrap_or(0));
                        self.question(&id).into_iter().collect()
                    }
                    "answered" => {
                        if let Some(n) = m["id"].as_u64() {
                            m["id"] = json!(match m["job"].as_str() {
                                Some(job) => format!("job:{job}:{n}"),
                                None => format!("turn:{n}"),
                            });
                            self.jobs.remove(&n);
                        }
                        let id = Some(m["id"].clone());
                        if to.is_some() {
                            self.settled = id;
                        } else if self.settled.take_if(|s| Some(&*s) == id.as_ref()).is_some() {
                            return vec![];
                        }
                        vec![m]
                    }
                    "jobs" => self.jobs(m),
                    "agent_task" => vec![worded(m)],
                    "state" => self.state(m, to.is_some()),
                    _ => vec![m],
                };
                // What a line asked with a number of its own is answered with that number.
                let n = to.and_then(|line| self.phones.number(line, if kind == TOLD { "phone_ask" } else { &kind }));
                for mut m in told {
                    m["session"] = json!(session);
                    if let Some(n) = n.as_ref().filter(|_| numbered(&kind, &m)) {
                        m["n"] = n.clone();
                    }
                    if let Some(mut m) = passes::to_phone(Right::Work, &m) {
                        if let Some(o) = m.as_object_mut() {
                            o.shift_remove("session");
                        }
                        out.push(lent(&session, to, m));
                    }
                }
            }
        }
        out
    }

    /// `phone_ask` for the question that goes by `id`, when it still waits.
    fn question(&self, id: &str) -> Option<Value> {
        let (n, whole) = self.asks.whole(id)?;
        let now = self.phones.now();
        // The string is written once: what goes in it is looked for that one time.
        let title = whole
            .job()
            .filter(|_| whole.was_told().is_none())
            .and_then(|job| crate::ide_jobs::list(&self.sh).into_iter().find(|j| j.id == job).map(|j| j.title));
        let place = Place {
            session: &self.sh.session,
            folder: &now.folder,
            chat: Some(&now.title),
            computer: crate::ide_phone::computer(),
        };
        let Told { body, cut, .. } = whole.told(n, &place, title.as_deref());
        let mut v = json!({"type": "phone_ask", "id": id, "body": body});
        // An app that does not know the string's own mark has no Allow for one that is `cut`.
        if *cut || whole.computer_only() {
            v["cut"] = json!(true);
        }
        Some(v)
    }

    /// The answer to `phone_question`.
    fn asked(&self, id: &str, m: &Value) -> Value {
        self.question(id).unwrap_or_else(|| {
            let of = json!({"type": "phone_question", "session": m["session"], "id": id});
            passes::Refused::new("gone", "It is not asked any more.").told(&of)
        })
    }

    /// The jobs, each question by the name it goes by, and before them the questions nobody here was told yet.
    fn jobs(&mut self, mut m: Value) -> Vec<Value> {
        let mut out = Vec::new();
        for j in m["items"].as_array_mut().into_iter().flatten() {
            let Some(n) = j["ask"].as_u64() else { continue };
            let id = format!("job:{}:{n}", j["id"].as_str().unwrap_or(""));
            // A schedule's run asks nobody here: the phone process answers it.
            if self.asks.whole(&id).is_none() {
                if let Some(o) = j.as_object_mut() {
                    o.shift_remove("ask");
                }
                continue;
            }
            if self.jobs.insert(n) {
                out.extend(self.question(&id));
            }
            j["ask"] = json!(id);
        }
        out.push(m);
        out
    }

    /// The session's state, its thread a phone's page; and to a line that begins to follow, what jobs wait to be told.
    fn state(&mut self, mut m: Value, asked: bool) -> Vec<Value> {
        let last = m["messages"].as_array().and_then(|all| all.iter().rev().find_map(|m| m["turn"].as_u64()));
        // Of a turn that runs the thread holds nothing: what it said so far comes after.
        let page = last.and_then(|last| {
            if self.store.is_none() {
                let file = self.sh.paths.data.join("sessions.db");
                self.store = ca_session::Store::open(&file)
                    .inspect_err(|e| crate::log::line(&format!("a phone's page of the session: {e}")))
                    .ok();
            }
            self.store.as_ref().map(|s| super::threads::page(s, &self.sh.session, Some(last + 1), true))
        });
        let page = page.filter(|p| p["error"].is_null()).unwrap_or(json!({"messages": [], "earlier": 0}));
        for k in ["messages", "earlier", "first_turn"] {
            m[k] = page[k].clone();
        }
        m["title"] = json!(self.phones.now().title);
        let mut out = vec![m];
        if asked {
            for (n, id) in self.asks.jobs() {
                self.jobs.insert(n);
                out.extend(self.question(&id));
            }
        }
        out
    }
}

/// Whether `m` is the answer to what was asked and answered by a message named `kind` (a question asked for by its
/// name is answered by `phone_ask`, or by why not).
fn numbered(kind: &str, m: &Value) -> bool {
    match m["type"].as_str() {
        Some("phone_ask" | "phone_refused") => kind == TOLD,
        Some(name) => name == kind,
        None => false,
    }
}

/// `agent_task` with its work in lines of words, the thinking left out.
fn worded(mut m: Value) -> Value {
    let steps = m["work"].as_array().map(Vec::as_slice).unwrap_or_default();
    let words = steps.iter().flat_map(|s| s.as_array().map(Vec::as_slice).unwrap_or_default()).filter_map(|p| {
        let text = |k: &str| p[k].as_str().unwrap_or("").trim().to_string();
        let line = match p["kind"].as_str()? {
            "thinking" => return None,
            "tool" => format!("{} {}", text("name"), text("subject")).trim().to_string(),
            _ => text("text"),
        };
        (!line.is_empty()).then_some(line)
    });
    let words: Vec<String> = words.collect();
    m["work"] = json!(words);
    m
}

/// The pipe of a driver the phone process started: taken by the session once it stands ([`begin`]).
type Out = Box<dyn Write + Send>;
/// Shown each session the driver works in (its lock follows it).
type Seen = Box<dyn FnMut(&str) -> Option<String> + Send>;

struct Pipe {
    heard: broadcast::Receiver<String>,
    out: Out,
    seen: Seen,
    /// Told when its last line is written, or it broke.
    over: Box<dyn FnOnce(bool) + Send>,
}

static PIPE: Mutex<Option<Pipe>> = Mutex::new(None);

/// Everything the driver says goes to `out` from now on, in a phone's words: from the moment its session stands.
/// `over` is called once it ended: with true when the pipe broke.
pub fn pipe(
    heard: broadcast::Receiver<String>,
    out: impl Write + Send + 'static,
    seen: impl FnMut(&str) -> Option<String> + Send + 'static,
    over: impl FnOnce(bool) + Send + 'static,
) {
    let pipe = Pipe { heard, out: Box::new(out), seen: Box::new(seen), over: Box::new(over) };
    *PIPE.lock().unwrap_or_else(PoisonError::into_inner) = Some(pipe);
}

/// The session stands: what goes over the pipe begins, on a thread of its own. Nothing where there is no pipe, or it
/// began already.
pub fn begin(sh: &Shared) {
    let Some(pipe) = PIPE.lock().unwrap_or_else(PoisonError::into_inner).take() else { return };
    let teller = Teller::new(sh.clone());
    std::thread::spawn(move || {
        let Pipe { heard, mut out, seen, over } = pipe;
        let rt = tokio::runtime::Builder::new_current_thread().build();
        let broke = match rt {
            Ok(rt) => rt.block_on(says(teller, heard, &mut out, seen)).is_err(),
            Err(e) => {
                crate::log::line(&format!("the phone's session has no thread to speak from: {e}"));
                true
            }
        };
        over(broke);
    });
}

async fn says(
    mut teller: Teller,
    mut heard: broadcast::Receiver<String>,
    out: &mut (impl Write + ?Sized),
    mut seen: Seen,
) -> std::io::Result<()> {
    let (mut now, mut ask) = (teller.phones.watch(), teller.asks.watch());
    let mut out = std::io::BufWriter::new(out);
    let mut stood = Value::Null;
    loop {
        // What stands now, when it is another than was said.
        let v = {
            let (now, ask) = (now.borrow_and_update(), ask.borrow_and_update());
            stands(&now, ask.as_deref())
        };
        if v != stood {
            if v["session"] != stood["session"] {
                seen(&json!({"type": "state", "session": v["session"]}).to_string());
            }
            crate::remote_face::write_line(&mut out, &v.to_string())?;
            stood = v;
        }
        if heard.is_empty() {
            out.flush()?;
        }
        tokio::select! {
            biased;
            r = now.changed() => if r.is_err() { break },
            r = ask.changed() => if r.is_err() { break },
            r = heard.recv() => match r {
                Ok(text) => {
                    // Its last word; or that another program took the session, said as it is.
                    if begins_as(&text, "bye") {
                        break;
                    }
                    if begins_as(&text, "remote_refused") {
                        crate::remote_face::write_line(&mut out, &text)?;
                    }
                    for v in teller.lines(&text) {
                        crate::remote_face::write_line(&mut out, &v.to_string())?;
                    }
                }
                Err(RecvError::Lagged(_)) => {
                    if let Some(v) = teller.behind() {
                        crate::remote_face::write_line(&mut out, &v.to_string())?;
                    }
                }
                Err(RecvError::Closed) => break,
            },
        }
    }
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whose_a_message_is_and_its_name_are_read_off_its_beginning() {
        let to = |face: u64| ca_server::to_face(face, json!({"type": "state", "x": "\"type\":\"y\""})).to_string();
        assert_eq!(addressed(&to(3)), None, "a page's");
        assert_eq!(addressed(&to(PHONES + 3)), Some(Some(3)));
        assert_eq!(addressed(&to(PHONES)), Some(Some(0)));
        assert_eq!(addressed("{\"type\":\"text\"}"), Some(None));
        assert_eq!(named(&to(PHONES + 3)).as_deref(), Some("state"));
        for m in [
            json!({"type": "text", "delta": "é".repeat(200)}),
            json!({"delta": "é".repeat(200), "type": "text"}),
            json!({"of": {"type": "state"}, "delta": "x".repeat(200), "type": "text"}),
        ] {
            assert_eq!(named(&m.to_string()).as_deref(), Some("text"), "{m}");
        }
        assert_eq!(named("{\"type\":7}"), None);
    }

    #[test]
    fn a_tasks_work_is_told_in_words_without_its_thinking() {
        let m = json!({"type": "agent_task", "id": "you-1", "work": [
            [{"kind": "thinking", "text": "hm"}, {"kind": "text", "text": "I look."}],
            [{"kind": "tool", "id": "c1", "name": "read_file", "subject": "a.rs", "done": true}],
            []
        ]});
        assert_eq!(worded(m)["work"], json!(["I look.", "read_file a.rs"]));
        assert_eq!(worded(json!({"type": "agent_task", "error": "no"}))["work"], json!([]));
    }

    #[test]
    fn how_a_session_stands_is_said_with_the_question_it_waits_with() {
        let mut now = Now { session: "s1".into(), folder: "/w".into(), mode: "ask".into(), ..Now::default() };
        assert_eq!(
            stands(&now, None),
            json!({"type": "lend_session", "session": "s1", "folder": "/w", "mode": "ask", "state": "idle"})
        );
        now.state = "working";
        now.since = 5;
        let v = stands(&now, Some("turn:3"));
        assert_eq!((&v["state"], &v["ask"], &v["since"]), (&json!("waiting"), &json!("turn:3"), &json!(5)));
        now.asking = 1;
        assert_eq!(stands(&now, None)["state"], "waiting", "the agent's own question");
        assert_eq!(stands(&Now::default(), None), json!({"type": "lend_session"}));
        // The turn is over and a task goes on: at work since the task began.
        (now.asking, now.state, now.beside, now.beside_since) = (0, "done", crate::ide_phone::AGENTS, 9);
        let v = stands(&now, None);
        assert_eq!((&v["state"], &v["since"]), (&json!("working"), &json!(9)));
        now.beside = 0;
        let v = stands(&now, None);
        assert_eq!((&v["state"], &v["since"]), (&json!("done"), &json!(5)));
    }
}
