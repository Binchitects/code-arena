//! What each model call measured about its own speed, summed per session until a turn takes it: the time to the
//! first token, the generation time (from the first token to the end, not the wall time), the tokens written in it and
//! the time and tokens spent thinking. Kept in this process only; the turn writes the sums into its stored usage as
//! optional fields. Nothing here is sent anywhere.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// The speed of one call, or the sum of the calls of a turn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Timing {
    /// Calls that streamed something (those with no first token are not counted: their speed is unknown).
    pub calls: u64,
    /// The waits for the first token, summed.
    pub first_ms: u64,
    /// The time from the first token to the end of the answer, summed.
    pub gen_ms: u64,
    /// The tokens written in that time.
    pub gen_tokens: u64,
    /// The time the model streamed its thinking, summed (where it streams it).
    pub think_ms: u64,
    /// The tokens it thought in, where the provider says them.
    pub think_tokens: u64,
    /// Tries that failed before the call answered.
    pub retries: u64,
}

/// A generation shorter than this says nothing of speed (a tool call written in one chunk).
pub const SHORTEST_GENERATION_MS: u64 = 20;

impl Timing {
    /// One call's: `total` is the attempt that answered, `first` where its first token came and `think` how long its
    /// thinking streamed (none: not streamed), `completion` the tokens it wrote and `thought` of them the thinking.
    pub fn of_call(
        total: Duration,
        first: Option<Duration>,
        think: Option<Duration>,
        completion: u64,
        thought: u64,
        retries: u32,
    ) -> Timing {
        let ms = |d: Duration| u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
        let Some(first) = first else { return Timing { retries: u64::from(retries), ..Timing::default() } };
        Timing {
            calls: 1,
            first_ms: ms(first),
            gen_ms: ms(total.saturating_sub(first)),
            gen_tokens: completion,
            think_ms: think.map_or(0, ms),
            think_tokens: thought,
            retries: u64::from(retries),
        }
    }

    pub fn add(&mut self, o: Timing) {
        self.calls += o.calls;
        self.first_ms += o.first_ms;
        self.gen_ms += o.gen_ms;
        self.gen_tokens += o.gen_tokens;
        self.think_ms += o.think_ms;
        self.think_tokens += o.think_tokens;
        self.retries += o.retries;
    }

    /// Tokens written per second of generation; none when no call measured one (no first token, no time, no tokens).
    pub fn tokens_per_second(&self) -> Option<f64> {
        (self.gen_ms >= SHORTEST_GENERATION_MS && self.gen_tokens > 0)
            .then(|| self.gen_tokens as f64 * 1000.0 / self.gen_ms as f64)
    }

    /// The wait for the first token, by call.
    pub fn first_token_ms(&self) -> Option<u64> {
        (self.calls > 0).then(|| self.first_ms / self.calls)
    }

    /// The fields a stored usage gains: only those measured, so a turn that measured nothing adds none (and a session
    /// from before reads as it did).
    pub fn put(&self, usage: &mut serde_json::Value) {
        let Some(o) = usage.as_object_mut() else { return };
        if self.calls == 0 {
            return;
        }
        o.insert("first_ms".into(), self.first_token_ms().into());
        o.insert("gen_ms".into(), self.gen_ms.into());
        o.insert("gen_tokens".into(), self.gen_tokens.into());
        if self.think_ms > 0 {
            o.insert("think_ms".into(), self.think_ms.into());
        }
        if self.think_tokens > 0 {
            o.insert("think_tokens".into(), self.think_tokens.into());
        }
        if self.retries > 0 {
            o.insert("retries".into(), self.retries.into());
        }
        if let Some(t) = self.tokens_per_second() {
            o.insert("tok_s".into(), serde_json::json!((t * 10.0).round() / 10.0));
        }
    }
}

fn kept() -> &'static Mutex<HashMap<String, Timing>> {
    static KEPT: OnceLock<Mutex<HashMap<String, Timing>>> = OnceLock::new();
    KEPT.get_or_init(Mutex::default)
}

/// Adds a call's speed to what its session has so far.
pub fn record(session: &str, t: Timing) {
    if let Ok(mut k) = kept().lock() {
        k.entry(session.to_string()).or_default().add(t);
    }
}

/// What the session's calls measured since it was last taken (a turn takes it at its start, to drop what an earlier
/// stop left, and at its end).
pub fn take(session: &str) -> Timing {
    kept().lock().ok().and_then(|mut k| k.remove(session)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn speed_is_the_tokens_over_the_generation_time_not_the_wall_time() {
        let t = Timing::of_call(ms(10_800), Some(ms(800)), None, 410, 0, 0);
        assert_eq!((t.first_ms, t.gen_ms, t.gen_tokens), (800, 10_000, 410));
        assert_eq!(t.tokens_per_second(), Some(41.0));
    }

    #[test]
    fn no_first_token_zero_time_or_no_tokens_is_no_speed() {
        assert_eq!(Timing::of_call(ms(5000), None, None, 100, 0, 2).tokens_per_second(), None);
        assert_eq!(Timing::of_call(ms(5000), None, None, 100, 0, 2).retries, 2);
        assert_eq!(Timing::of_call(ms(800), Some(ms(800)), None, 100, 0, 0).tokens_per_second(), None);
        assert_eq!(Timing::of_call(ms(810), Some(ms(800)), None, 100, 0, 0).tokens_per_second(), None);
        assert_eq!(Timing::of_call(ms(5000), Some(ms(800)), None, 0, 0, 0).tokens_per_second(), None);
    }

    #[test]
    fn calls_add_up_and_the_first_token_is_by_call() {
        let mut t = Timing::of_call(ms(2000), Some(ms(1000)), Some(ms(300)), 50, 20, 0);
        t.add(Timing::of_call(ms(3000), Some(ms(500)), None, 100, 0, 1));
        assert_eq!((t.calls, t.first_token_ms(), t.gen_ms, t.gen_tokens), (2, Some(750), 3500, 150));
        assert_eq!((t.think_ms, t.think_tokens, t.retries), (300, 20, 1));
        assert_eq!(Timing::default().first_token_ms(), None);
    }

    #[test]
    fn a_provider_that_says_no_reasoning_count_leaves_no_thinking_fields_and_a_cached_answer_no_speed() {
        // Thinking streamed but the provider counted none: the time is kept, the tokens are not invented.
        let mut u = serde_json::json!({"ms": 3000});
        Timing::of_call(ms(3000), Some(ms(500)), Some(ms(400)), 100, 0, 0).put(&mut u);
        assert_eq!(u["think_ms"], 400);
        assert!(u.get("think_tokens").is_none(), "{u}");
        // An answer replayed from a cache streams nothing a first token could be told of: no speed, no fields.
        let mut cached = serde_json::json!({"ms": 40});
        Timing::of_call(ms(40), None, None, 100, 0, 0).put(&mut cached);
        assert_eq!(cached, serde_json::json!({"ms": 40}));
    }

    #[test]
    fn a_generation_just_over_the_floor_is_a_speed_and_just_under_it_is_not() {
        let at = |took: u64| Timing::of_call(ms(100 + took), Some(ms(100)), None, 10, 0, 0).tokens_per_second();
        assert_eq!(at(SHORTEST_GENERATION_MS - 1), None);
        assert_eq!(at(SHORTEST_GENERATION_MS), Some(500.0));
    }

    #[test]
    fn a_stored_usage_gains_only_what_was_measured() {
        let mut none = serde_json::json!({"ms": 5});
        Timing::default().put(&mut none);
        assert_eq!(none, serde_json::json!({"ms": 5}));
        let mut u = serde_json::json!({"ms": 12_000});
        Timing::of_call(ms(10_800), Some(ms(800)), Some(ms(3200)), 410, 100, 0).put(&mut u);
        assert_eq!(
            u,
            serde_json::json!({"ms": 12_000, "first_ms": 800, "gen_ms": 10_000, "gen_tokens": 410,
                               "think_ms": 3200, "think_tokens": 100, "tok_s": 41.0})
        );
    }

    #[test]
    fn a_session_takes_what_it_has_once() {
        record("metrics-test-a", Timing::of_call(ms(2000), Some(ms(1000)), None, 10, 0, 0));
        record("metrics-test-a", Timing::of_call(ms(2000), Some(ms(1000)), None, 10, 0, 0));
        assert_eq!(take("metrics-test-a").calls, 2);
        assert_eq!(take("metrics-test-a"), Timing::default());
    }
}
