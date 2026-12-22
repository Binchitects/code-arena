//! When a conversation's notices are sent: after the run has taken as long as the person set, once an event, and only
//! while they seem away. The run is everything since the person last had their turn: a goal's turns are one run.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::{Said, Sender, What};

/// How long nothing was typed before the person seems away with the terminal in front.
pub const IDLE: Duration = Duration::from_secs(120);

/// How long a question waits before it is told of where nobody knows whether the person is there.
const UNSURE: Duration = Duration::from_secs(10);

/// How often a question that waits looks whether the person has gone.
const LOOK: Duration = Duration::from_millis(500);

/// Whether the person seems away: none where that is not known.
pub type Away = Arc<dyn Fn() -> Option<bool> + Send + Sync>;

#[derive(Default)]
struct Run {
    began: Option<Instant>,
    sender: Option<Sender>,
    /// The turn that ended said another follows: the next one belongs to the same run.
    goes_on: bool,
}

/// What waits for the person now, and whether they were told: several questions at once are one event.
#[derive(Default)]
struct Asked {
    waiting: usize,
    told: bool,
}

/// The notices of one conversation.
pub struct Teller {
    run: Mutex<Run>,
    away: Away,
    waiting: Arc<Mutex<Asked>>,
    /// Told once why a notice was not sent; the next ones that fail are quiet.
    failed: Arc<Mutex<Option<Tell>>>,
}

type Tell = Box<dyn FnOnce(String) + Send>;

impl Teller {
    /// `failed` is told once, in words without the address, when a notice could not be sent.
    pub fn new(away: Away, failed: impl FnOnce(String) + Send + 'static) -> Teller {
        Teller {
            run: Mutex::default(),
            away,
            waiting: Arc::default(),
            failed: Arc::new(Mutex::new(Some(Box::new(failed)))),
        }
    }

    fn held(&self) -> MutexGuard<'_, Run> {
        self.run.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A turn begins: the run's first, or one the session carries it on with (`ended` said it goes on).
    pub fn begins(&self, sender: Option<Sender>) {
        let mut run = self.held();
        if !std::mem::take(&mut run.goes_on) || run.began.is_none() {
            run.began = Some(Instant::now());
        }
        run.sender = sender;
    }

    /// Something waits for the person: told once it has lasted, for as long as what this gives is held.
    pub fn waits(&self) -> Waiting {
        let sender = self.held().sender.clone();
        self.waits_by(sender)
    }

    /// The same for what waits outside a turn (a job's question), with who sends it.
    pub fn waits_by(&self, sender: Option<Sender>) -> Waiting {
        let Some(sender) = sender else { return Waiting(None) };
        let began = self.held().began.unwrap_or_else(Instant::now);
        let (away, failed, waiting) = (self.away.clone(), self.failed.clone(), self.waiting.clone());
        let mine = waiting.clone();
        if let Ok(mut w) = waiting.lock() {
            w.waiting += 1;
        }
        let task = tokio::spawn(async move {
            let asked = Instant::now();
            tokio::time::sleep(sender.after().saturating_sub(began.elapsed())).await;
            loop {
                match away() {
                    Some(true) => break,
                    None if asked.elapsed() >= UNSURE => break,
                    _ => tokio::time::sleep(LOOK).await,
                }
            }
            if mine.lock().is_ok_and(|mut w| !std::mem::replace(&mut w.told, true)) {
                tell(&sender, What::Waits, began.elapsed(), &failed);
            }
        });
        Waiting(Some((task, waiting)))
    }

    /// A turn ended. `goes_on`: the session carries on by itself, so the run is not over. `what` is none for one the person
    /// stopped.
    pub fn ended(&self, what: Option<What>, goes_on: bool) {
        let mut run = self.held();
        run.goes_on = goes_on;
        if goes_on {
            return;
        }
        let run = std::mem::take(&mut *run);
        let (Some(what), Some(began), Some(sender)) = (what, run.began, run.sender) else { return };
        let took = began.elapsed();
        if took >= sender.after() && (self.away)() != Some(false) {
            tell(&sender, what, took, &self.failed);
        }
    }
}

/// Sends it, and says once why when it was not.
fn tell(sender: &Sender, what: What, took: Duration, failed: &Arc<Mutex<Option<Tell>>>) {
    let (said, failed) = (sender.tell(what, took), failed.clone());
    std::thread::spawn(move || {
        let Some(line) = said.recv().unwrap_or_default().iter().find(|s| s.result.is_err()).map(Said::line) else {
            return;
        };
        let once = failed.lock().ok().and_then(|mut f| f.take());
        if let Some(say) = once {
            say(format!("A notice was not sent to you. {line} (code-arena notify test tries it again.)"));
        }
    });
}

/// Something that waits for the person: once it is let go, nothing more is told of it.
pub struct Waiting(Option<(tokio::task::JoinHandle<()>, Arc<Mutex<Asked>>)>);

impl Drop for Waiting {
    fn drop(&mut self) {
        let Some((task, waiting)) = &self.0 else { return };
        task.abort();
        if let Ok(mut w) = waiting.lock() {
            w.waiting = w.waiting.saturating_sub(1);
            if w.waiting == 0 {
                w.told = false;
            }
        }
    }
}

/// The person at a terminal: whether it is in front, where it says so, and when they last pressed a key.
pub struct Seat(Mutex<(bool, Instant)>);

impl Default for Seat {
    fn default() -> Seat {
        Seat(Mutex::new((true, Instant::now())))
    }
}

impl Seat {
    fn set(&self, front: bool) {
        if let Ok(mut s) = self.0.lock() {
            *s = (front, Instant::now());
        }
    }

    /// A key was pressed here: they are here, whether or not the terminal says when it is in front.
    pub fn key(&self) {
        self.set(true);
    }

    /// The terminal came to the front, or went behind.
    pub fn front(&self, front: bool) {
        self.set(front);
    }

    pub fn away(&self) -> bool {
        self.away_at(Instant::now())
    }

    fn away_at(&self, now: Instant) -> bool {
        self.0.lock().is_ok_and(|s| !s.0 || now.saturating_duration_since(s.1) >= IDLE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_person_is_away_when_the_terminal_is_behind_or_nothing_was_typed_for_a_while() {
        let s = Seat::default();
        let now = Instant::now();
        assert!(!s.away_at(now));
        assert!(s.away_at(now + IDLE + Duration::from_secs(1)));
        s.front(false);
        assert!(s.away());
        s.key();
        assert!(!s.away(), "a key says they are back");
    }
}
