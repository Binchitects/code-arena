//! When each tool call of a session began, how long it ran, how long it waited for the person, whether it ended well
//! and who let it run or refused it, by session until the turn's end takes it (`code-arena trace` shows it). It is
//! measured where the turn says its events, so it is the same for every face. In this process's memory only: numbers
//! and fixed words, and apart from them ([`take_words`]) who decided it in words, which may hold a rule or a path.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ca_tools::Output;

use crate::{Call, Decided, Events};

/// The most calls remembered of a session whose turns nobody takes them from.
const MOST: usize = 10_000;

/// How a call went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Went {
    /// When it began to run, or was not run, in milliseconds since the epoch.
    pub began: i64,
    /// How long it ran.
    pub ms: u64,
    /// How long its question waited for the person before that.
    pub asked_ms: u64,
    /// How it ended when it did not end well: `failed` or `denied`, the faces' words.
    pub status: Option<&'static str>,
    /// Who let it run or refused it, as a fixed word ([`crate::Decided::word`]); none where that was not told.
    pub decided: Option<&'static str>,
}

type Kept = HashMap<String, HashMap<String, Went>>;

fn kept() -> &'static Mutex<Kept> {
    static KEPT: OnceLock<Mutex<Kept>> = OnceLock::new();
    KEPT.get_or_init(Mutex::default)
}

/// Who decided each call, in words, by session and call.
fn kept_words() -> &'static Mutex<HashMap<String, HashMap<String, String>>> {
    static KEPT: OnceLock<Mutex<HashMap<String, HashMap<String, String>>>> = OnceLock::new();
    KEPT.get_or_init(Mutex::default)
}

fn put<T>(kept: &Mutex<HashMap<String, HashMap<String, T>>>, session: &str, call: &str, value: T) {
    if let Ok(mut all) = kept.lock() {
        let of = all.entry(session.to_string()).or_default();
        if of.len() < MOST {
            of.insert(call.to_string(), value);
        }
    }
}

/// The calls of `session` that ended since it was last asked, by their ids.
pub fn take(session: &str) -> HashMap<String, Went> {
    kept().lock().ok().and_then(|mut all| all.remove(session)).unwrap_or_default()
}

/// Who decided those calls, in words ([`crate::Decided::line`]), by their ids; as [`take`], since it was last asked.
pub fn take_words(session: &str) -> HashMap<String, String> {
    kept_words().lock().ok().and_then(|mut all| all.remove(session)).unwrap_or_default()
}

fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
}

fn ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// A call the faces are not told of, from when it began.
pub(crate) struct Began(Instant, i64);

impl Began {
    pub(crate) fn now() -> Self {
        Began(Instant::now(), now())
    }

    /// It ended well: its time is kept.
    pub(crate) fn ended(self, session: &str, call: &str) {
        let went = Went { began: self.1, ms: ms(self.0.elapsed()), asked_ms: 0, status: None, decided: None };
        put(kept(), session, call, went);
    }
}

/// A turn's events, passed on as they are, with each call's times kept.
pub(crate) struct Timed<'a> {
    inner: &'a mut dyn Events,
    /// None: a sub-agent's turn, or one that is not kept. Nothing is measured.
    session: Option<String>,
    asked: HashMap<String, Instant>,
    begun: HashMap<String, (Instant, i64, u64)>,
    /// Who decided each call that has not ended.
    decided: HashMap<String, (&'static str, String)>,
}

impl<'a> Timed<'a> {
    pub(crate) fn new(inner: &'a mut dyn Events, session: Option<String>) -> Self {
        Timed { inner, session, asked: HashMap::new(), begun: HashMap::new(), decided: HashMap::new() }
    }

    fn waited(&mut self, id: &str) -> u64 {
        self.asked.remove(id).map_or(0, |at| ms(at.elapsed()))
    }

    fn keep(&mut self, id: &str, mut went: Went) {
        let Some(session) = &self.session else { return };
        if let Some((word, words)) = self.decided.remove(id) {
            went.decided = Some(word);
            put(kept_words(), session, id, words);
        }
        put(kept(), session, id, went);
    }
}

impl Events for Timed<'_> {
    fn text(&mut self, d: &str) {
        self.inner.text(d);
    }
    fn reasoning(&mut self, d: &str) {
        self.inner.reasoning(d);
    }
    fn notice(&mut self, t: &str) {
        self.inner.notice(t);
    }
    fn tool_waiting(&mut self, c: &Call<'_>) {
        self.asked.insert(c.id.to_string(), Instant::now());
        self.inner.tool_waiting(c);
    }
    fn tool_decided(&mut self, c: &Call<'_>, d: &Decided) {
        if self.session.is_some() {
            self.decided.insert(c.id.to_string(), (d.word(), d.line()));
        }
        self.inner.tool_decided(c, d);
    }
    fn tool_files(&mut self, c: &Call<'_>, files: &[ca_tools::Touched]) {
        self.inner.tool_files(c, files);
    }
    fn tool_start(&mut self, c: &Call<'_>) {
        let waited = self.waited(c.id);
        self.begun.insert(c.id.to_string(), (Instant::now(), now(), waited));
        self.inner.tool_start(c);
    }
    fn tool_end(&mut self, c: &Call<'_>, o: &Output, took: Duration) {
        let (since, began, asked_ms) =
            self.begun.remove(c.id).unwrap_or_else(|| (Instant::now(), now().saturating_sub_unsigned(ms(took)), 0));
        // A provider's app says when its call ends, not how long it ran.
        let ran = if took.is_zero() { since.elapsed() } else { took };
        let status = o.is_error.then_some("failed");
        self.keep(c.id, Went { began, ms: ms(ran), asked_ms, status, decided: None });
        self.inner.tool_end(c, o, took);
    }
    fn tool_not_run(&mut self, c: &Call<'_>, why: &str, denied: bool) {
        let asked_ms = self.waited(c.id);
        let status = Some(if denied { "denied" } else { "failed" });
        self.keep(c.id, Went { began: now(), ms: 0, asked_ms, status, decided: None });
        self.inner.tool_not_run(c, why, denied);
    }
    fn tool_progress(&mut self, id: &str, progress: f64, total: Option<f64>, message: &str) {
        self.inner.tool_progress(id, progress, total, message);
    }
    fn step_end(&mut self) {
        self.inner.step_end();
    }
    fn step_window(&mut self, used: u64, size: u64, compact_at: Option<u64>) {
        self.inner.step_window(used, size, compact_at);
    }
    fn steps_compacted(&mut self, summary: &str, steps: usize) {
        self.inner.steps_compacted(summary, steps);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[derive(Default)]
    struct Counts(usize, Vec<String>);

    impl Events for Counts {
        fn tool_decided(&mut self, call: &Call<'_>, decided: &Decided) {
            self.1.push(format!("{} {}", call.id, decided.word()));
        }
        fn tool_files(&mut self, _: &Call<'_>, files: &[ca_tools::Touched]) {
            self.0 += files.len();
        }
        fn tool_end(&mut self, _: &Call<'_>, _: &Output, _: Duration) {
            self.0 += 1;
        }
    }

    fn call(id: &str) -> Call<'_> {
        Call { id, name: "run_shell", subject: "", arguments: &Value::Null }
    }

    #[test]
    fn a_calls_times_and_its_end_are_kept_until_they_are_taken_and_passed_on() {
        let mut inner = Counts::default();
        let mut t = Timed::new(&mut inner, Some("times-1".into()));
        t.tool_waiting(&call("a"));
        t.tool_start(&call("a"));
        t.tool_end(&call("a"), &Output::ok("x"), Duration::from_millis(40));
        t.tool_start(&call("b"));
        t.tool_end(&call("b"), &Output::error("no"), Duration::from_millis(7));
        t.tool_not_run(&call("c"), "said no", true);
        t.tool_not_run(&call("d"), "no such tool", false);
        assert_eq!(inner.0, 2);
        let kept = take("times-1");
        assert_eq!((kept["a"].ms, kept["a"].status), (40, None));
        assert_eq!((kept["b"].ms, kept["b"].status), (7, Some("failed")));
        assert_eq!((kept["c"].ms, kept["c"].status, kept["d"].status), (0, Some("denied"), Some("failed")));
        assert!(kept["a"].began > 1_600_000_000_000 && kept["a"].began <= kept["c"].began);
        assert!(take("times-1").is_empty());
    }

    #[test]
    fn who_decided_a_call_is_passed_on_and_kept_with_its_times() {
        use crate::policy::why::Ground;
        let mut inner = Counts::default();
        let mut t = Timed::new(&mut inner, Some("times-2".into()));
        t.tool_decided(&call("a"), &Decided::runs(Ground::AllowRule("run_shell(make)".into())));
        t.tool_start(&call("a"));
        t.tool_end(&call("a"), &Output::ok("x"), Duration::from_millis(1));
        t.tool_decided(&call("b"), &Decided::refused(Ground::PlanMode, "no"));
        t.tool_not_run(&call("b"), "no", true);
        // A provider's app made this one without asking: nobody said who decided it.
        t.tool_start(&call("c"));
        t.tool_end(&call("c"), &Output::ok("x"), Duration::from_millis(1));
        assert_eq!(inner.1, ["a allow-rule", "b plan-mode"]);
        let (kept, words) = (take("times-2"), take_words("times-2"));
        assert_eq!((kept["a"].decided, kept["b"].decided), (Some("allow-rule"), Some("plan-mode")));
        assert_eq!(kept["c"].decided, None);
        assert_eq!(
            (words["a"].as_str(), words["b"].as_str(), words.len()),
            ("your rule run_shell(make)", "plan mode", 2)
        );
        assert!(take_words("times-2").is_empty());
    }

    #[test]
    fn the_files_a_call_would_change_are_passed_on() {
        let mut inner = Counts::default();
        let mut t = Timed::new(&mut inner, None);
        t.tool_files(&call("a"), &[ca_tools::Touched::new("a", "new"), ca_tools::Touched::new("b", "new")]);
        assert_eq!(inner.0, 2);
    }

    #[test]
    fn a_sub_agents_calls_are_not_kept_as_the_sessions() {
        let mut inner = Counts::default();
        let mut t = Timed::new(&mut inner, None);
        t.tool_start(&call("a"));
        t.tool_end(&call("a"), &Output::ok("x"), Duration::from_millis(1));
        assert_eq!(inner.0, 1);
    }
}
