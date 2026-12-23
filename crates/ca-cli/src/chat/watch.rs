//! `/pr watch` in this terminal (`crate::pr_watch` does it): what it says is said over the prompt, and its question
//! waits there while the chat goes on, answered with `/pr yes` or `/pr no`. The agent's turn for a failure begins when
//! nothing of the person's waits.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::mpsc;

use crate::app::App;
use crate::pr_watch::eye::Pace;
use crate::pr_watch::{Desk, Face, USAGE, Words};
use crate::pull_request::Place;
use crate::push::teller::{Teller, Waiting};
use crate::push::{Sender, What};
use crate::session::Prepared;
use crate::session::left;
use crate::ui::{self, Ui};

/// What the watch tells this terminal.
pub(super) enum Told {
    Say(String),
    Asks(String),
    /// A failure waits for the agent.
    Due,
}

struct Terminal {
    /// The session whose watch this is, where it is kept for the next run (`session::left`).
    kept: Mutex<Option<(Arc<Mutex<ca_session::Store>>, String)>>,
    tx: mpsc::UnboundedSender<Told>,
    /// Tells a person who is away, as the person had it set when the last turn began.
    teller: Arc<Teller>,
    sender: Mutex<Option<Sender>>,
}

impl Terminal {
    fn tell(&self, told: Told) {
        let _ = self.tx.send(told);
    }

    fn sender(&self) -> Option<Sender> {
        self.sender.lock().ok().and_then(|s| s.clone())
    }
}

impl Face for Terminal {
    fn say(&self, text: &str) {
        self.tell(Told::Say(text.to_string()));
    }

    fn asks(&self, words: &str) {
        self.tell(Told::Asks(words.to_string()));
    }

    fn shows(&self, _state: Value) {}

    fn due(&self) {
        self.tell(Told::Due);
    }

    fn waits(&self, since: Instant) -> Option<Waiting> {
        Some(self.teller.waits_since(self.sender(), since))
    }

    fn unasked(&self, since: Instant) {
        self.teller.over_since(self.sender(), What::Unfinished, since);
    }

    fn over(&self) {
        if let Ok(k) = self.kept.lock()
            && let Some((store, session)) = k.as_ref()
            && let Ok(s) = store.lock()
        {
            left::keep::<u32>(&s, session, left::WATCH, &[]);
        }
    }
}

/// The chat's one watch.
pub(super) struct Watch {
    pub desk: Arc<Desk>,
    pub told: mpsc::UnboundedReceiver<Told>,
    face: Arc<Terminal>,
    due: bool,
}

/// Whether the words after `/pr` answer a watch, or stop it: they are its own though the person has a `/pr` too.
pub(super) fn answers(words: &str) -> bool {
    matches!(words.trim(), "yes" | "no" | "stop") || matches!(Words::read(words), Some(Words::Answer(_) | Words::Stop))
}

impl Watch {
    pub fn new(teller: Arc<Teller>) -> Watch {
        let (tx, told) = mpsc::unbounded_channel();
        let face = Terminal { tx, teller, sender: Mutex::default(), kept: Mutex::default() };
        Watch { desk: Arc::default(), told, face: Arc::new(face), due: false }
    }

    /// Who sends the notices from now on.
    pub fn tells(&self, sender: Option<Sender>) {
        if let Ok(mut s) = self.face.sender.lock() {
            *s = sender;
        }
    }

    /// One thing it told, said.
    pub fn take(&mut self, told: Told, ui: Ui) {
        match told {
            Told::Say(text) => ui.say(&ui.dim(&text)),
            Told::Asks(words) => {
                ui::out("\x07");
                ui.say(&words);
            }
            Told::Due => self.due = true,
        }
    }

    /// The message of the turn for a failure, once the session has nothing else to do.
    pub fn next(&mut self, window: &ca_agent::context::Window) -> Option<String> {
        std::mem::take(&mut self.due).then(|| self.desk.hand_over(window)).flatten()
    }

    /// The chat is left: the watch ends, and a push on its way is given a moment to say how far it came.
    pub async fn leave(&mut self, ui: Ui) {
        self.desk.stop();
        let until = Instant::now() + Duration::from_secs(5);
        while self.desk.busy() && Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        while let Ok(told) = self.told.try_recv() {
            self.take(told, ui);
        }
    }

    /// A `/pr …` that is the watch's: done, and true.
    pub fn command(&mut self, words: &str, p: &Prepared, app: &App, ui: Ui) -> bool {
        let words = match (words.trim(), Words::read(words)) {
            (_, Some(words)) => words,
            ("yes", _) => Words::Answer(true),
            ("no", _) => Words::Answer(false),
            ("stop", _) => Words::Stop,
            _ => return false,
        };
        // Stopped by the person: nothing of it is offered again.
        if matches!(words, Words::Stop)
            && let Ok(s) = p.store.lock()
        {
            left::keep::<u32>(&s, &p.session, left::WATCH, &[]);
            left::forget(&s, &p.session, left::WATCH);
        }
        match words {
            Words::Wrong => ui.say(USAGE),
            Words::Stop if !self.desk.stop() => ui.say("No pull request is watched: /pr watch begins."),
            Words::Answer(yes) if !self.desk.answer(None, yes) => {
                ui.say("Nothing waits for an answer: /pr opens a pull request, /pr watch follows the checks of an open one.");
            }
            Words::Stop | Words::Answer(_) => {}
            Words::Begin(_) if p.agent.policy.mode() == ca_agent::Mode::Plan && !self.desk.busy() => {
                ui.say(crate::pr_watch::PLANNING);
            }
            Words::Begin(tries) => {
                let root = p.agent.ctx.workspace.root().to_path_buf();
                let place = Place {
                    dir: root.clone(),
                    data: app.paths.data.clone(),
                    root,
                    forges: app.settings.value(&ca_settings::schema::FORGES),
                    path: crate::pull_request::search_path(),
                    window: false,
                    stop: Default::default(),
                };
                // Kept until it ends by itself or is stopped, so that one the program ends with is offered again.
                if let Ok(mut k) = self.face.kept.lock() {
                    *k = Some((p.store.clone(), p.session.clone()));
                }
                if let Ok(s) = p.store.lock() {
                    left::forget(&s, &p.session, left::WATCH);
                    left::keep(&s, &p.session, left::WATCH, &[tries]);
                }
                self.desk.start(place, &p.session, tries, Pace::default(), self.face.clone());
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_answer_or_a_stop_is_the_watchs_where_the_person_has_a_pr_of_their_own() {
        for its in [" yes", " no ", " stop", " watch stop", " watch yes"] {
            assert!(answers(its), "{its}");
        }
        for theirs in ["", " dev", " watch", " watch 5", " yes please"] {
            assert!(!answers(theirs), "{theirs}");
        }
    }

    #[test]
    fn what_it_tells_is_said_and_a_failure_waits_for_the_session() {
        let (cap, mut w) = (Ui::capture(), Watch::new(Arc::new(Teller::new(Arc::new(|| None), |_| {}))));
        w.face.say("Watching.");
        w.face.asks("Push it?");
        w.face.due();
        while let Ok(told) = w.told.try_recv() {
            w.take(told, cap.ui);
        }
        assert_eq!(cap.lines(), ["Watching.", "Push it?"]);
        assert!(w.due);
        assert_eq!(w.next(&Default::default()), None, "it is over by now");
        assert!(!w.due);
    }
}
