//! Whether an Arena answers: known to every client of one address in this process, so that one that hangs is waited
//! for once, not once by each part that asks it. Only a request that got no answer in time marks it (a refused
//! connection costs nothing to find out), and any answer clears it.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::ArenaClient;

/// How long a request waits before Arena is taken to be silent, though it goes on waiting for its answer.
pub(crate) const SLOW: Duration = if cfg!(test) { Duration::from_millis(100) } else { Duration::from_secs(8) };

/// How long an Arena that did not answer is taken to be silent. Past it, it is asked again as ever.
const SILENT_FOR: Duration = Duration::from_secs(30);

#[derive(Debug, Default, Clone, Copy)]
struct Reach {
    answered: Option<Instant>,
    unanswered: Option<Instant>,
}

static KNOWN: LazyLock<Mutex<HashMap<String, Reach>>> = LazyLock::new(Default::default);

fn known<T>(base: &str, f: impl FnOnce(&mut Reach) -> T) -> T {
    f(KNOWN.lock().unwrap_or_else(PoisonError::into_inner).entry(base.to_string()).or_default())
}

impl ArenaClient {
    /// It did not answer a moment ago, and has not since.
    pub fn silent(&self) -> bool {
        known(self.base(), |r| r.unanswered.is_some_and(|at| at.elapsed() < SILENT_FOR))
    }

    /// Returns once it is [`silent`](Self::silent): for a wait on it to end with another's.
    pub async fn went_silent(&self) {
        while !self.silent() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub(crate) fn answered_now(&self) {
        known(self.base(), |r| *r = Reach { answered: Some(Instant::now()), unanswered: None });
    }

    /// A request begun at `since` got no answer: nothing when another was answered meanwhile (one slow route is not
    /// an Arena that hangs).
    pub(crate) fn unanswered(&self, since: Instant) {
        known(self.base(), |r| {
            if r.answered.is_none_or(|at| at < since) {
                r.unanswered = Some(Instant::now());
            }
        });
    }

    /// `asked`, waited for `limit` at most: none then, and Arena is taken to be silent.
    pub async fn within<T>(&self, limit: Duration, asked: impl Future<Output = T>) -> Option<T> {
        let since = Instant::now();
        let got = tokio::time::timeout(limit, asked).await.ok();
        if got.is_none() {
            self.unanswered(since);
        }
        got
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(base: &str) -> ArenaClient {
        ArenaClient::new(base, None, None).expect("client")
    }

    #[tokio::test]
    async fn one_that_did_not_answer_is_silent_to_every_client_of_it_until_it_answers() {
        let (a, b) = (client("http://reach-one.test"), client("http://reach-one.test/"));
        assert!(!a.silent());
        assert_eq!(a.within(Duration::from_millis(5), std::future::pending::<()>()).await, None);
        assert!(b.silent());
        assert!(!client("http://reach-other.test").silent());
        b.answered_now();
        assert!(!a.silent());
    }

    #[tokio::test]
    async fn a_request_waiting_long_marks_it_silent_and_its_answer_clears_that() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(wiremock::ResponseTemplate::new(200).set_delay(Duration::from_millis(400)))
            .mount(&server)
            .await;
        let a = client(&server.uri());
        let watched = async {
            tokio::time::sleep(Duration::from_millis(250)).await;
            a.silent()
        };
        let (answer, silent) = tokio::join!(a.raw(reqwest::Method::GET, "/x", None), watched);
        assert!(silent);
        assert!(answer.is_ok(), "the request is not given up");
        assert!(!a.silent());
    }

    #[tokio::test]
    async fn an_answer_to_another_request_meanwhile_keeps_it_from_being_silent() {
        let a = client("http://reach-two.test");
        let slow = a.within(Duration::from_millis(30), std::future::pending::<()>());
        let other = async {
            tokio::time::sleep(Duration::from_millis(5)).await;
            a.answered_now();
        };
        tokio::join!(slow, other);
        assert!(!a.silent());
    }
}
