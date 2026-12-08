//! Code completion as one types (the grey text ahead of the cursor), asked of the model.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver (its messages and their turn rules, its
//! fields in `state` and `tasks`, its part around a turn).
//!
//! - `complete{id, path, prefix, suffix}` [T] → `completion{id, text}` (empty: nothing worth showing) or
//!   `completion{id, error, retry_after?}` (`retry_after`, in seconds: how long the window should ask nothing: what
//!   a key past its limit says, 600 when the model or its route has no completions, and after a request that got no
//!   answer, timed out or met a server's error 30, 60, 120, 300 then 600 as they follow each other on one model; none
//!   for any other refusal, which may be about the one file: the window's own 30 s). The session's
//!   model fills in the middle (`Gateway::fill`: its family's tokens, `/v1/completions`, 96 tokens at most, 15 s at
//!   most), its requests counted where the session's are. One at a time: a newer request ends the one before, which
//!   is then answered by nothing (the window asks only for the newest). Neither the prefix nor the suffix is kept
//!   or written anywhere.
//! - `complete_stop{id}` [T]: the request of that id, when it is the one being asked, is ended and answered by
//!   nothing (the window no longer waits for it). A turn that begins ends the one being asked too.

use std::sync::{Mutex, MutexGuard, PoisonError};

use ca_llm::LlmError;
use serde_json::{Value, json};
use tokio::task::AbortHandle;

use crate::ide_ext::{Area, Ctx, Rule, Shared, kind, send};

/// The rests asked for as failures that may pass follow each other, in seconds; the last is the longest there is.
const RESTS: [u64; 5] = [30, 60, 120, 300, 600];

/// This area in the driver.
pub struct Here;

/// The request being asked, with its id, and the failures that may pass counted in a row, with their model.
#[derive(Default)]
struct Asking {
    now: Mutex<Option<(Value, AbortHandle)>>,
    failed: Mutex<(String, u32)>,
}

impl Asking {
    fn now(&self) -> MutexGuard<'_, Option<(Value, AbortHandle)>> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A request begins: the one before is ended.
    fn begin(&self, id: Value, task: AbortHandle) {
        if let Some((_, before)) = self.now().replace((id, task)) {
            before.abort();
        }
    }

    /// Ends the request of this id, when it is the one being asked (a stop that comes late ends no newer one).
    fn stop(&self, id: &Value) {
        if let Some((_, task)) = self.now().take_if(|(asked, _)| asked == id) {
            task.abort();
        }
    }

    /// Ends whatever is being asked.
    fn stop_all(&self) {
        if let Some((_, task)) = self.now().take() {
            task.abort();
        }
    }

    /// How long the window should rest after what a model said, in seconds. An answer or another model ends the row
    /// of failures; a request ended before its answer is never counted here.
    fn rest(&self, model: &str, said: Result<(), &LlmError>) -> Option<u64> {
        let mut failed = self.failed.lock().unwrap_or_else(PoisonError::into_inner);
        if said.is_ok() || failed.0 != model {
            *failed = (model.to_string(), 0);
        }
        let e = said.err()?;
        let before = failed.1;
        if may_pass(e) {
            failed.1 = before.saturating_add(1);
        }
        rest_after(e, before)
    }
}

/// A failure that may pass by itself: no answer (a time-out too) or a server's error.
fn may_pass(e: &LlmError) -> bool {
    matches!(e, LlmError::Net(_) | LlmError::Stalled(_) | LlmError::Status { status: 500.., .. })
}

/// Whether a refusal says that the model or its route has no completions: `Gateway::fill`'s own words for a provider
/// without them and a model no provider has, or a server's that completions are not supported.
fn no_completions(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.starts_with("no provider has the model")
        || m.contains("has no code completion")
        || m.contains("completion") && ["not supported", "not support"].iter().any(|w| m.contains(w))
}

/// The rest after a failure, `before` failures that may pass having come right before it. `None`: the window's own.
fn rest_after(e: &LlmError, before: u32) -> Option<u64> {
    let longest = RESTS[RESTS.len() - 1];
    match e {
        LlmError::TooMany { again, .. } => Some(again.as_secs()),
        LlmError::NoApi { .. } | LlmError::Status { status: 404, .. } => Some(longest),
        LlmError::Refused(m) if no_completions(m) => Some(longest),
        e if may_pass(e) => Some(RESTS.get(before as usize).copied().unwrap_or(longest)),
        _ => None,
    }
}

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[("complete", Rule::Turn), ("complete_stop", Rule::Turn)];

    fn shared(sh: &Shared, m: &Value) -> bool {
        match kind(m) {
            "complete" => {}
            "complete_stop" => {
                sh.kept.of::<Asking>().stop(&m["id"]);
                return true;
            }
            _ => return false,
        }
        let id = m["id"].clone();
        let text = |k: &str| m[k].as_str().unwrap_or("").to_string();
        let (path, prefix, suffix) = (text("path"), text("prefix"), text("suffix"));
        let asking = sh.kept.of::<Asking>();
        let (sh2, id2, asking2) = (sh.clone(), id.clone(), asking.clone());
        let task = tokio::spawn(async move {
            let said = sh2.gateway.fill(&sh2.was.model, &path, &prefix, &suffix, &sh2.tags).await;
            let rest = asking2.rest(&sh2.was.model, said.as_ref().map(|_| ()));
            send(&sh2.out, answer(id2, said, rest));
        });
        asking.begin(id, task.abort_handle());
        true
    }

    // The turn has the model to itself: what is being asked would only make it wait.
    async fn before_turn(ctx: &mut Ctx<'_>, _message: &str) {
        ctx.sh.kept.of::<Asking>().stop_all();
    }
}

/// The reply to a request, carrying its id and how long to rest.
fn answer(id: Value, said: Result<(String, ca_llm::Usage), LlmError>, rest: Option<u64>) -> Value {
    match said {
        Ok((text, u)) => json!({
            "type": "completion",
            "id": id,
            "text": text,
            "usage": {"prompt": u.prompt, "cached": u.cached, "completion": u.completion},
        }),
        Err(e) => {
            let mut v = json!({"type": "completion", "id": id, "error": e.to_string()});
            if let Some(rest) = rest {
                v["retry_after"] = json!(rest);
            }
            v
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::ide_ext::rule;

    #[test]
    fn a_request_is_answered_at_once_with_its_id() {
        assert_eq!(rule("complete"), Some(Rule::Turn));
        assert_eq!(rule("complete_stop"), Some(Rule::Turn));
        let usage = ca_llm::Usage { prompt: 9, cached: 0, completion: 3, reasoning: 0 };
        let ok = answer(json!(7), Ok(("x + 1".into(), usage)), None);
        assert_eq!((ok["id"].as_u64(), ok["text"].as_str()), (Some(7), Some("x + 1")));
        assert_eq!(ok["usage"]["completion"], 3);
        let limit = LlmError::TooMany { message: "slow down".into(), again: Duration::from_secs(30) };
        let busy = answer(json!(8), Err(limit), Some(30));
        assert_eq!((busy["id"].as_u64(), busy["retry_after"].as_u64()), (Some(8), Some(30)));
        assert_eq!(busy["error"], "slow down");
        let other = answer(json!(9), Err(LlmError::Parse("bad".into())), None);
        assert_eq!(other["error"], "bad");
        assert!(other.get("retry_after").is_none());
    }

    #[test]
    fn failures_in_a_row_rest_longer_each_time_until_an_answer_comes() {
        let status = |status| LlmError::Status { status, message: "no".into() };
        let asking = Asking::default();
        let rests: Vec<_> = (0..7).map(|_| asking.rest("m", Err(&status(503)))).collect();
        assert_eq!(rests, [30, 60, 120, 300, 600, 600, 600].map(Some));
        assert_eq!(asking.rest("m", Ok(())), None);
        assert_eq!(asking.rest("m", Err(&LlmError::Stalled(15))), Some(30), "an answer ends the row");
        // A key's limit says its own time, and counts for nothing in the row.
        let limit = LlmError::TooMany { message: "slow down".into(), again: Duration::from_secs(7) };
        assert_eq!(asking.rest("m", Err(&limit)), Some(7));
        assert_eq!(asking.rest("m", Err(&status(500))), Some(60));
        // Another model's row is its own.
        assert_eq!(asking.rest("n", Err(&status(500))), Some(30));
        // What will not pass by itself rests the longest at once.
        let unsupported = LlmError::Refused("This model does not support the Completions API".into());
        for e in [LlmError::NoApi { url: "u".into() }, unsupported, status(404)] {
            assert_eq!(rest_after(&e, 0), Some(600), "{e}");
        }
        // Anything else is left to the window.
        let refused = LlmError::Refused("Arena's safeguards refused the request".into());
        for e in [LlmError::Key, LlmError::Parse("bad".into()), status(422), refused] {
            assert_eq!(rest_after(&e, 3), None, "{e}");
        }
    }

    #[tokio::test]
    async fn a_route_without_completions_rests_the_longest() {
        let mut g = ca_llm::Gateway::new("http://127.0.0.1:9", ca_core::Secret::new("sk-test"), None).expect("gw");
        let p = ca_llm::providers::Provider::parse("anthropic", &json!({})).expect("p");
        g.set_providers(vec![(p, ca_core::Secret::new("sk-other"))]);
        let e = g.fill("anthropic:m", "a.rs", "", "", &[]).await.expect_err("it has none");
        assert_eq!(rest_after(&e, 0), Some(600), "{e}");
        assert!(no_completions("no provider has the model m"));
    }

    #[tokio::test]
    async fn a_stop_ends_only_the_request_of_its_id() {
        let waits = || tokio::spawn(std::future::pending::<()>());
        let asking = Asking::default();
        let (first, second, third) = (waits(), waits(), waits());
        asking.begin(json!(1), first.abort_handle());
        asking.begin(json!(2), second.abort_handle());
        assert!(first.await.expect_err("a newer one ends it").is_cancelled());
        asking.stop(&json!(1));
        tokio::task::yield_now().await;
        assert!(!second.is_finished(), "an older id's stop ends nothing");
        asking.stop(&json!(2));
        assert!(second.await.expect_err("stopped").is_cancelled());
        asking.begin(json!(3), third.abort_handle());
        asking.stop_all();
        assert!(third.await.expect_err("stopped").is_cancelled());
    }
}
