//! How a turn's time went, for its footer: each moment of it is the person's while one of the turn's questions waits
//! for them, else the calls' while one runs, else the model's. A question asked within a call (a sub-agent's, code
//! mode's) is the person's time, and calls that run at once count once. The driver's clock is told of each, as they
//! happen: the turn's start and end, a call's start and end, a question put and answered. Only the turn's own
//! questions count: a background sub-agent's (its tasks and loops share the session's approver) waits while the turn
//! goes on working.

use std::future::Future;
use std::sync::Mutex;
use std::time::{Duration, Instant};

tokio::task_local! {
    /// Set while the running turn's own work runs: its steps, its calls and the sub-agents they wait on, its goal's
    /// check. Work apart (a background sub-agent, a loop) runs in tasks of its own, without it.
    static OWN: ();
}

/// `work`, run as the running turn's own: a question asked within it is the turn's.
pub(crate) fn own<F: Future>(work: F) -> impl Future<Output = F::Output> {
    OWN.scope((), work)
}

/// Whether what runs now is the running turn's own work (else: work apart, whose questions are not the turn's).
pub(crate) fn turns_own() -> bool {
    OWN.try_with(|_| ()).is_ok()
}

/// The running turn's clock, shared by the turn's events and its questions.
#[derive(Default)]
pub(crate) struct TurnTimes(Mutex<Times>);

/// Where the time went, from the turn's start to now.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Times {
    /// Counted to (none: no turn runs).
    since: Option<Instant>,
    /// When the turn began, in milliseconds since the epoch, as its `turn_start` says it.
    pub began_at: Option<u64>,
    calls: usize,
    asks: usize,
    pub model: Duration,
    pub tools: Duration,
    pub wait: Duration,
}

impl Times {
    /// The time since it was last counted to `now`, given to whoever had it.
    fn count(&mut self, now: Instant) {
        let Some(since) = self.since else { return };
        let d = now.saturating_duration_since(since);
        if self.asks > 0 {
            self.wait += d;
        } else if self.calls > 0 {
            self.tools += d;
        } else {
            self.model += d;
        }
        self.since = Some(now);
    }
}

/// One more, or one less (never below none).
fn moved(n: usize, on: bool) -> usize {
    if on { n + 1 } else { n.saturating_sub(1) }
}

impl TurnTimes {
    fn held(&self) -> std::sync::MutexGuard<'_, Times> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A turn begins at `now` (`at` milliseconds since the epoch): counted from nothing.
    pub fn begin(&self, now: Instant, at: u64) {
        *self.held() = Times { since: Some(now), began_at: Some(at), ..Times::default() };
    }

    /// When the running turn began (none: no turn runs), for a face that comes while it runs.
    pub fn began_at(&self) -> Option<u64> {
        self.held().began_at
    }

    /// A call began (`true`) or ended at `now`.
    pub fn call(&self, now: Instant, on: bool) {
        let mut t = self.held();
        t.count(now);
        t.calls = moved(t.calls, on);
    }

    /// A question of the turn's was put to the person (`true`) or answered at `now`.
    pub fn ask(&self, now: Instant, on: bool) {
        let mut t = self.held();
        t.count(now);
        t.asks = moved(t.asks, on);
    }

    /// The turn ends at `now`: where its time went.
    pub fn end(&self, now: Instant) -> Times {
        let mut t = self.held();
        t.count(now);
        let done = *t;
        *t = Times::default();
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_moment_is_the_persons_the_calls_or_the_models_and_calls_at_once_count_once() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let times = TurnTimes::default();
        // Before a turn, nothing is counted.
        times.call(at(0), true);
        assert_eq!(times.began_at(), None);
        times.begin(at(0), 1_700_000_000_000);
        assert_eq!(times.began_at(), Some(1_700_000_000_000));
        // The model 0..2; two reads at once 2..5 (one ends at 4); the model 5..6; a question 6..9; the command it let
        // run 9..12, asking again within it 10..11; the model 12..13.
        times.call(at(2), true);
        times.call(at(2), true);
        times.call(at(4), false);
        times.call(at(5), false);
        times.ask(at(6), true);
        times.ask(at(9), false);
        times.call(at(9), true);
        times.ask(at(10), true);
        times.ask(at(11), false);
        times.call(at(12), false);
        let t = times.end(at(13));
        let secs = |d: Duration| d.as_secs();
        assert_eq!((secs(t.model), secs(t.tools), secs(t.wait)), (4, 5, 4));
        assert_eq!(t.model + t.tools + t.wait, Duration::from_secs(13), "every moment once");
        // Ended: counted no more, and an end too many is none.
        times.call(at(14), false);
        assert_eq!(times.end(at(20)), Times::default());
        assert_eq!(times.began_at(), None, "no turn runs");
    }

    #[tokio::test]
    async fn only_the_turns_own_work_asks_its_questions_not_work_apart_it_started() {
        assert!(!turns_own());
        let (apart,) = own(async {
            assert!(turns_own(), "the turn's steps and calls");
            // A background sub-agent: a task of its own (its handle held, to be awaited outside the turn).
            (tokio::spawn(async { turns_own() }),)
        })
        .await;
        assert!(!apart.await.expect("task"));
    }
}
