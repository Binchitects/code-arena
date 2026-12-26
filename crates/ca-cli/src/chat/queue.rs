//! The queue in the terminal's chat (`session::line` says how it goes): what Enter, or Ctrl+O, keeps for when the work
//! is over, and `/queued`, which works while a turn runs too.

use std::path::Path;
use std::sync::Mutex;

use ca_session::Store;

use super::Prepared;
use crate::phone::phones;
use crate::session::left;
use crate::session::line::{Item, Line, Waits};

/// The queue of the session open here.
pub(super) struct Queue {
    pub line: Line,
    next: u64,
    /// The session it is of.
    session: String,
    /// Enter keeps a message for later while the agent works, and Ctrl+O sends it into the run (`chat.whileWorking`);
    /// else the other way round.
    pub enter_queues: bool,
    /// Why the one begun last was not sent after all.
    pub refused: Option<String>,
    /// How it stood when the person was told last.
    told: String,
}

/// The work the queue waits for when nothing runs.
pub(super) fn waits(p: &Prepared) -> Option<Waits> {
    if p.goals.get().working() {
        Some(Waits::Goal)
    } else if p.agent.ctx.plan.get().review.as_deref() == Some(ca_tools::plan::PROPOSED) {
        Some(Waits::Plan)
    } else {
        None
    }
}

/// What the model reads of a message queued in the IDE and run here: the quote and the lines of files that went with it.
fn read_here(item: &Item, ws: &ca_workspace::Workspace) -> String {
    if item.is_command() {
        return item.text.clone();
    }
    let (lines, _) = crate::ide_chat::pieces::expand(&item.msg["context"], ws);
    let words = format!("{}{lines}", item.text);
    match item.msg["quote"].as_str().and_then(crate::ide_chat::quotes::clean) {
        Some(q) => crate::ide_chat::quotes::for_model(&q, &words),
        None => words,
    }
}

impl Queue {
    pub fn new(enter_queues: bool) -> Queue {
        let line = Line::default();
        Queue { line, next: 0, session: String::new(), enter_queues, refused: None, told: String::new() }
    }

    /// A message kept for when the work is over: what is said of it.
    pub fn add(&mut self, text: &str) -> Result<String, String> {
        self.next += 1;
        self.line.add(Item::new(self.next, text))?;
        Ok(match self.line.items().len() {
            1 => "Queued: it runs when the work is over. /queued shows the queue.".into(),
            n => format!("Queued, number {n}: they run when the work is over. /queued shows the queue."),
        })
    }

    /// The last one added, taken back into the prompt: none that another face gave more than words.
    pub fn take_back(&mut self) -> Option<String> {
        let last = self.line.items().last().filter(|i| !i.msg.is_object())?.id;
        self.line.take(last).map(|i| i.text)
    }

    /// At the loop's top, before anything else begins: the one begun is over, or was not sent; a session taken up has
    /// its own queue; and what waits is kept with it, `words` (for the running turn or its end) too.
    pub fn settle(&mut self, p: &Prepared, words: &[String]) {
        let own = self.line.running().is_some();
        match self.refused.take() {
            Some(why) => self.line.back(why),
            None => self.line.ran(),
        }
        let Ok(store) = p.store.lock() else { return };
        if self.session != p.session {
            let rest = self.line.give();
            // One of the queue itself began this session (`/clear`): what followed it was meant for here.
            if own {
                left::keep_queued(&store, &self.session, &[], &[]);
            }
            self.session.clone_from(&p.session);
            let next = &mut self.next;
            self.line.take_in(left::queue_left(&store, &p.session), || {
                *next += 1;
                *next
            });
            if own {
                self.line.put(rest);
            }
        }
        left::keep_queued(&store, &p.session, words, &self.line.kept());
    }

    /// What waits, kept with the session while the agent works.
    pub fn keep(&self, store: &Mutex<Store>, session: &str, words: &[String]) {
        if let Ok(s) = store.lock() {
            left::keep_queued(&s, session, words, &self.line.kept());
        }
    }

    /// The next one, when it begins now. It is kept as begun at once, so that a terminal closed during its turn does
    /// not offer it again once the session has its request (`left::was_read`). Nothing else waits where this is called:
    /// what was typed for the turn before went first.
    pub fn next(&mut self, p: &Prepared, data: &Path) -> Option<String> {
        let yolo = p.agent.policy.mode() == ca_agent::Mode::Yolo;
        if !self.line.ready(waits(p))
            || self.line.lacks_files()
            || self.line.phone_held(yolo, |name| phones::gone(data, name))
        {
            return None;
        }
        let seq = p.store.lock().map(|s| left::last_seq(&s, &p.session)).unwrap_or(-1);
        let item = self.line.begin(seq)?;
        self.keep(&p.store, &p.session, &[]);
        self.told.clear();
        Some(read_here(&item, &p.agent.ctx.workspace))
    }

    /// How the queue stands, once each time it changes, for the prompt.
    pub fn news(&mut self, p: &Prepared) -> Option<String> {
        if self.line.is_empty() {
            self.told.clear();
            return None;
        }
        let says = self.line.says(waits(p), false);
        let left = self.line.held() == Some(&crate::session::line::Held::Left);
        let said = if left {
            format!("These messages waited when Code Arena ended:\n{}\n{says}", self.line.words())
        } else {
            format!("In the queue: {}. {says}", self.line.items().len())
        };
        let said = format!("{said} (/queued shows it, /queued send continues, /queued discard clears.)");
        (said != self.told).then(|| {
            self.told.clone_from(&said);
            said
        })
    }

    /// `/queued`, typed: what is said. `inbox`: a turn runs, and one asked for now goes into it.
    pub fn typed(&mut self, rest: &str, waits: Option<Waits>, inbox: Option<&Mutex<Vec<String>>>) -> String {
        if let Some(inbox) = inbox
            && let Some(n) = rest.trim().strip_prefix("now ").and_then(|n| n.trim().parse::<usize>().ok())
            && let Some(item) = n.checked_sub(1).and_then(|at| self.line.items().get(at))
            && !item.is_command()
            && !item.msg.is_object()
            && item.phone.is_none()
        {
            let id = item.id;
            if let (Some(item), Ok(mut q)) = (self.line.take(id), inbox.lock()) {
                q.push(item.text);
            }
            return "It goes into this run: read at the next step.".into();
        }
        let says = self.line.says(waits, inbox.is_some());
        self.line.typed(rest, &says).0
    }
}

/// `/queued` alone or with words, of a line typed.
pub(super) fn command(line: &str) -> Option<&str> {
    line.trim().strip_prefix("/queued").filter(|r| r.is_empty() || r.starts_with(char::is_whitespace))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_asked_for_now_goes_into_the_run_and_a_command_waits() {
        let mut q = Queue::new(true);
        for t in ["one", "two", "/explain it"] {
            q.add(t).expect("taken");
        }
        let inbox = Mutex::new(Vec::new());
        assert!(q.typed("now 2", None, Some(&inbox)).contains("this run"));
        assert_eq!(*inbox.lock().expect("inbox"), ["two"]);
        // A command is no words for the running turn: it is the next to run.
        q.typed("now 2", None, Some(&inbox));
        assert_eq!(inbox.lock().expect("inbox").len(), 1);
        assert_eq!(q.line.items()[0].text, "/explain it");
        assert_eq!(q.take_back().as_deref(), Some("one"));
        assert_eq!(command("/queued  hold"), Some("  hold"));
        assert_eq!(command("/queuedx"), None);
    }

    #[test]
    fn a_message_queued_in_the_ide_is_read_here_with_its_quote_and_lines() {
        let d = tempfile::tempdir().expect("dir");
        std::fs::write(d.path().join("a.rs"), "one\ntwo\n").expect("write");
        let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("ws");
        let msg = serde_json::json!({"quote": "a part", "context": [{"path": "a.rs", "start": 1, "end": 1}]});
        let read = read_here(&Item { msg, ..Item::new(1, "why?") }, &ws);
        assert!(
            read.contains("<quote>\na part\n</quote>") && read.contains("why?") && read.contains("1\tone"),
            "{read}"
        );
    }
}
