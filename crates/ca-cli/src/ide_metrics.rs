//! What the Metrics view and the status bar's live line show, for every face (the native window, a browser's page, the
//! editor extension's page).
//!
//! One of the IDE's areas (`ide_ext` says how an area joins the driver).
//!
//! Messages:
//! - `metrics{key?, scope?, since?}` [T], answered while a turn runs too: `scope` is `session` (the default), `project`
//!   (this folder's sessions) or `all`; `since` is `7d`, `12h`, `2w` or a day. The reply `metrics{key, scope, since,
//!   total, tool_calls, cost_known, turns, sessions, tools}` is ready to draw and bounded (the last [`TURNS_SHOWN`]
//!   turns, [`SESSIONS_SHOWN`] sessions, [`TOOLS_SHOWN`] tools): numbers, model names, days and tool names, never a
//!   prompt, an answer, a path or a call's subject. It is worked out when asked, from the session store, and the faces
//!   keep it until the next turn ends or the person asks again.
//! - `live{tokens, tok_s, approx}`, said by the driver while a turn writes, at most about once a second: the tokens
//!   written so far in the turn (counted from the words streamed, so `approx`) and the speed now (none: not writing).
//!   The faces count the elapsed time themselves, from the turn's start.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use ca_session::{StatsFilter, TurnUsage};
use serde_json::{Value, json};

use crate::ide_ext::{Area, Rule, Shared, kind, send};
use crate::stats::{Totals, parse_since, project_mark};

/// The most turns, sessions and tools one reply holds.
pub const TURNS_SHOWN: usize = 40;
pub const SESSIONS_SHOWN: usize = 8;
pub const TOOLS_SHOWN: usize = 6;

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[("metrics", Rule::Turn)];

    fn shared(sh: &Shared, m: &Value) -> bool {
        if kind(m) != "metrics" {
            return false;
        }
        let (sh, key) = (sh.clone(), m["key"].clone());
        let scope = Scope::of(m["scope"].as_str());
        let since = m["since"].as_str().map(str::to_string);
        // The store is shared with the turn's recorder: read where no turn's loop waits on it.
        tokio::task::spawn_blocking(move || {
            let reply = answer(&sh, scope, since.as_deref(), key);
            send(&sh.out, reply);
        });
        true
    }
}

/// Whose turns are counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Session,
    Project,
    All,
}

impl Scope {
    pub fn of(word: Option<&str>) -> Scope {
        match word {
            Some("project") => Scope::Project,
            Some("all") => Scope::All,
            _ => Scope::Session,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Scope::Session => "session",
            Scope::Project => "project",
            Scope::All => "all",
        }
    }
}

/// Which turns a scope counts: this session's, this folder's sessions (the folder as the session was created with it),
/// or all, from `since` on.
pub fn filter_of(scope: Scope, folder: &str, session: &str, since: Option<i64>) -> StatsFilter {
    StatsFilter {
        folder: (scope == Scope::Project).then(|| folder.to_string()),
        session: (scope == Scope::Session).then(|| session.to_string()),
        since,
    }
}

fn answer(sh: &Shared, scope: Scope, since: Option<&str>, key: Value) -> Value {
    let now = chrono::Utc::now().timestamp_millis();
    let since_ms = match since.map(|s| parse_since(s, now)).transpose() {
        Ok(v) => v,
        Err(e) => return json!({"type": "metrics", "key": key, "scope": scope.word(), "error": e.to_string()}),
    };
    let filter = filter_of(scope, &sh.folder, &sh.session, since_ms);
    let read = sh.store.lock().map_err(|_| "the session store is busy".to_string()).and_then(|store| {
        let turns = store.turn_usages(&filter).map_err(|e| e.to_string())?;
        let calls = store.tool_calls(&filter).map_err(|e| e.to_string())?;
        Ok((turns, calls))
    });
    match read {
        Ok((turns, calls)) => {
            let mut v = view(&turns, calls);
            v["type"] = json!("metrics");
            v["key"] = key;
            v["scope"] = json!(scope.word());
            v["since"] = json!(since);
            v
        }
        Err(e) => json!({"type": "metrics", "key": key, "scope": scope.word(), "error": e}),
    }
}

/// What the view draws, from the turns read: the totals, the last turns' timeline and speeds, the sessions by cost and
/// the slowest tools. Bounded, and only numbers, names of models and tools, and days.
pub fn view(turns: &[TurnUsage], tool_calls: u64) -> Value {
    let mut total = Totals::default();
    let mut by_session: BTreeMap<&str, (Totals, i64, String)> = BTreeMap::new();
    let mut by_tool: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    for t in turns {
        total.add(&t.usage);
        let e = by_session.entry(&t.session).or_insert_with(|| (Totals::default(), t.at, crate::stats::day_of(t.at)));
        e.0.add(&t.usage);
        e.1 = e.1.max(t.at);
        for tool in t.usage["slow_tools"].as_array().into_iter().flatten() {
            let name = tool["tool"].as_str().unwrap_or("").trim();
            if name.is_empty() {
                continue;
            }
            let e = by_tool.entry(name.chars().take(80).collect()).or_default();
            e.0 += tool["ms"].as_u64().unwrap_or(0);
            e.1 += tool["calls"].as_u64().unwrap_or(1);
        }
    }
    let n = |u: &Value, k: &str| u[k].as_u64().unwrap_or(0);
    let timeline: Vec<Value> = turns
        .iter()
        .skip(turns.len().saturating_sub(TURNS_SHOWN))
        .map(|t| {
            let u = &t.usage;
            let (ms, tools, wait) = (n(u, "ms"), n(u, "tools_ms"), n(u, "wait_ms"));
            let tools = tools.min(ms);
            let wait = wait.min(ms - tools);
            let mut one = Totals::default();
            one.add(u);
            json!({"at": t.at, "ms": ms, "model_ms": ms - tools - wait, "tools_ms": tools, "wait_ms": wait,
                   "tok_s": one.rate_median().map(|r| (r * 10.0).round() / 10.0),
                   "model": crate::stats::model_name(u["model"].as_str().filter(|m| !m.is_empty()).unwrap_or(&t.model))})
        })
        .collect();
    let mut sessions: Vec<(&str, (Totals, i64, String))> = by_session.into_iter().collect();
    // The dearest first (a session whose cost is not known after the ones whose is), then the longest.
    sessions.sort_by(|a, b| {
        let cost = |s: &(Totals, i64, String)| s.0.cost;
        cost(&b.1).cmp(&cost(&a.1)).then(b.1.0.ms.cmp(&a.1.0.ms)).then(b.1.1.cmp(&a.1.1))
    });
    let sessions: Vec<Value> = sessions
        .into_iter()
        .take(SESSIONS_SHOWN)
        .map(|(id, (t, _, day))| {
            json!({"id": project_mark(id), "day": day, "turns": t.turns, "ms": t.ms, "cost": t.cost.map(|c| c.to_f64()),
                   "currency": t.currency, "cost_approx": t.cost_approx, "prompt": t.prompt, "completion": t.completion})
        })
        .collect();
    let mut tools: Vec<(String, (u64, u64))> = by_tool.into_iter().collect();
    tools.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(&b.0)));
    let tools: Vec<Value> = tools
        .into_iter()
        .take(TOOLS_SHOWN)
        .map(|(tool, (ms, calls))| json!({"tool": tool, "ms": ms, "calls": calls}))
        .collect();
    json!({"total": total.to_json(), "tool_calls": tool_calls, "cost_known": total.cost.is_some(),
           "turns": timeline, "sessions": sessions, "tools": tools})
}

/// The calls of a turn by the tool's name, kept to be said at its end as the slowest ones in its stored usage.
#[derive(Debug, Default)]
pub struct ToolTimes {
    by_name: Vec<(String, u64, u64)>,
}

/// The most distinct tools one turn keeps.
const MOST_TOOLS: usize = 64;
/// How many a turn's stored usage names.
const KEPT_TOOLS: usize = 3;

impl ToolTimes {
    /// A call of `name` that ran `ms` (one that never ran says none).
    pub fn add(&mut self, name: &str, ms: u64) {
        if ms == 0 || name.is_empty() {
            return;
        }
        if let Some(e) = self.by_name.iter_mut().find(|(n, _, _)| n == name) {
            e.1 += ms;
            e.2 += 1;
        } else if self.by_name.len() < MOST_TOOLS {
            self.by_name.push((name.to_string(), ms, 1));
        }
    }

    /// The turn's usage gains `slow_tools: [{tool, ms, calls}]`, the longest first, when a call ran (an optional field:
    /// a turn with none, and a session from before, say nothing).
    pub fn put(&self, usage: &mut Value) {
        let Some(o) = usage.as_object_mut() else { return };
        let mut all: Vec<&(String, u64, u64)> = self.by_name.iter().collect();
        all.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let top: Vec<Value> = all
            .into_iter()
            .take(KEPT_TOOLS)
            .map(|(tool, ms, calls)| json!({"tool": tool, "ms": ms, "calls": calls}))
            .collect();
        if !top.is_empty() {
            o.insert("slow_tools".into(), json!(top));
        }
    }
}

/// How the live line is counted: from the words as they stream, a token taken as four characters (the faces say "~").
const CHARS_PER_TOKEN: u64 = 4;
/// Words further apart than this are two stretches of writing (the model wrote, a call ran, it wrote again).
const GAP: Duration = Duration::from_millis(1500);
/// The line is said at most this often.
const EVERY: Duration = Duration::from_millis(700);
/// A stretch shorter than this says no speed yet.
const SHORTEST_STRETCH: Duration = Duration::from_millis(1000);

/// The turn's live line: what it has written so far and how fast it writes now.
#[derive(Debug, Default)]
pub struct Live {
    chars: u64,
    /// The stretch of writing now: when its first words came, when the last did, and what came after the first.
    stretch: Option<(Instant, Instant, u64)>,
    said: Option<Instant>,
    said_speed: bool,
}

impl Live {
    /// Words of `chars` characters streamed at `now`; the line to say when it is time.
    pub fn words(&mut self, now: Instant, chars: usize) -> Option<Value> {
        let chars = chars as u64;
        self.chars += chars;
        self.stretch = match self.stretch {
            Some((first, last, after)) if now.saturating_duration_since(last) <= GAP => {
                Some((first, now, after + chars))
            }
            // The first words of a stretch start its clock: the time to them is not writing time.
            _ => Some((now, now, 0)),
        };
        if self.said.is_some_and(|s| now.saturating_duration_since(s) < EVERY) {
            return None;
        }
        let speed = self.stretch.and_then(|(first, last, after)| {
            let span = last.saturating_duration_since(first);
            (span >= SHORTEST_STRETCH && after > 0).then(|| {
                let tokens = after as f64 / CHARS_PER_TOKEN as f64;
                (tokens / span.as_secs_f64() * 10.0).round() / 10.0
            })
        });
        self.said = Some(now);
        self.said_speed = speed.is_some();
        Some(self.line(speed))
    }

    /// The writing stopped (a call began, a question was put, the step ended): the speed is none now. Said once.
    pub fn pause(&mut self) -> Option<Value> {
        self.stretch = None;
        if !self.said_speed {
            return None;
        }
        self.said_speed = false;
        self.said = None;
        Some(self.line(None))
    }

    fn line(&self, tok_s: Option<f64>) -> Value {
        json!({"type": "live", "tokens": self.chars.div_ceil(CHARS_PER_TOKEN), "tok_s": tok_s, "approx": true})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(session: &str, at: i64, usage: Value) -> TurnUsage {
        TurnUsage { session: session.into(), folder: "/home/me/secret".into(), model: "qwen".into(), at, usage }
    }

    #[test]
    fn the_view_is_bounded_and_holds_numbers_names_and_days_only() {
        let mut turns = Vec::new();
        for i in 0..60_i64 {
            turns.push(turn(
                &format!("s{}", i % 12),
                86_400_000 + i,
                json!({"ms": 10_000, "tools_ms": 4_000, "wait_ms": 1_000, "prompt": 10, "completion": 5,
                       "gen_ms": 2_000, "gen_tokens": 100, "tok_s": 50.0, "model": "/home/me/models/x.gguf",
                       "slow_tools": [{"tool": format!("tool{}", i % 9), "ms": 1000 + i as u64, "calls": 2}]}),
            ));
        }
        let v = view(&turns, 33);
        assert_eq!(v["turns"].as_array().map(Vec::len), Some(TURNS_SHOWN));
        assert_eq!(v["sessions"].as_array().map(Vec::len), Some(SESSIONS_SHOWN));
        assert_eq!(v["tools"].as_array().map(Vec::len), Some(TOOLS_SHOWN));
        assert_eq!((v["tool_calls"].as_u64(), v["cost_known"].as_bool()), (Some(33), Some(false)));
        let said = v.to_string();
        for private in ["secret", "/home/me", "s11"] {
            assert!(!said.contains(private), "{private} in {said}");
        }
        let one = &v["turns"][0];
        assert_eq!(
            (one["model_ms"].as_u64(), one["tools_ms"].as_u64(), one["wait_ms"].as_u64()),
            (Some(5000), Some(4000), Some(1000))
        );
        assert_eq!((one["tok_s"].as_f64(), one["model"].as_str()), (Some(50.0), Some("x.gguf")));
        let tools = v["tools"].as_array().expect("tools");
        assert!(tools.windows(2).all(|w| w[0]["ms"].as_u64() >= w[1]["ms"].as_u64()), "slowest first");
    }

    #[test]
    fn a_turn_whose_parts_say_more_than_the_whole_still_draws_in_parts_that_add_up() {
        let v = view(&[turn("s", 1, json!({"ms": 1000, "tools_ms": 5000, "wait_ms": 5000}))], 0);
        let t = &v["turns"][0];
        let sum: u64 = ["model_ms", "tools_ms", "wait_ms"].iter().map(|k| t[k].as_u64().unwrap_or(0)).sum();
        assert_eq!(sum, 1000, "{t}");
        assert_eq!(t["tok_s"], Value::Null, "a turn that measured no speed has none");
    }

    #[test]
    fn sessions_are_the_dearest_first_and_a_cost_not_known_is_none_not_zero() {
        let turns = [
            turn("a", 1, json!({"ms": 9000})),
            turn("b", 2, json!({"ms": 100, "cost": 0.5})),
            turn("c", 3, json!({"ms": 100, "cost": 1.5})),
            turn("c", 4, json!({"ms": 100, "cost": 1.0})),
        ];
        let v = view(&turns, 0);
        let costs: Vec<Option<f64>> = v["sessions"].as_array().expect("s").iter().map(|s| s["cost"].as_f64()).collect();
        assert_eq!(costs, [Some(2.5), Some(0.5), None]);
        assert_eq!(v["cost_known"], true);
        assert_eq!(view(&[], 0)["turns"], json!([]));
        assert_eq!(view(&[turn("a", 1, json!({"ms": 1}))], 0)["cost_known"], false);
    }

    #[test]
    fn a_turn_keeps_its_three_slowest_tools_and_none_when_no_call_ran() {
        let mut t = ToolTimes::default();
        let mut none = json!({"ms": 5});
        t.put(&mut none);
        assert_eq!(none, json!({"ms": 5}));
        for (name, ms) in [
            ("read_file", 40),
            ("run_shell", 5000),
            ("read_file", 60),
            ("grep", 300),
            ("edit_file", 90),
            ("never_ran", 0),
        ] {
            t.add(name, ms);
        }
        let mut u = json!({"ms": 6000});
        t.put(&mut u);
        assert_eq!(
            u["slow_tools"],
            json!([{"tool": "run_shell", "ms": 5000, "calls": 1}, {"tool": "grep", "ms": 300, "calls": 1},
                   {"tool": "read_file", "ms": 100, "calls": 2}])
        );
        let mut many = ToolTimes::default();
        for i in 0..200 {
            many.add(&format!("t{i}"), 10);
        }
        assert_eq!(many.by_name.len(), MOST_TOOLS);
    }

    fn at(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    #[test]
    fn the_live_line_counts_tokens_from_the_words_and_says_a_speed_over_the_writing_time_only() {
        let t0 = Instant::now();
        let mut live = Live::default();
        // The first words say the tokens and no speed (the clock of the writing has just begun).
        let first = live.words(at(t0, 3000), 40).expect("said");
        assert_eq!((first["tokens"].as_u64(), first["tok_s"].clone()), (Some(10), Value::Null));
        // Too soon after: nothing is said, though it is counted.
        assert!(live.words(at(t0, 3300), 40).is_none());
        // 40 + 360 characters after the first words: 100 tokens over the 1.3 s of writing since them.
        let said = live.words(at(t0, 4300), 360).expect("said");
        assert_eq!(said["tok_s"].as_f64(), Some(76.9));
        assert_eq!(said["tokens"].as_u64(), Some(110));
        assert_eq!(said["approx"], true);
    }

    #[test]
    fn writing_that_stops_for_a_call_ends_its_speed_once_and_the_next_stretch_starts_its_clock_again() {
        let t0 = Instant::now();
        let mut live = Live::default();
        live.words(at(t0, 0), 4);
        live.words(at(t0, 1000), 400);
        let fast = live.words(at(t0, 2000), 400).expect("said");
        assert_eq!(fast["tok_s"].as_f64(), Some(100.0));
        let ended = live.pause().expect("the speed ends");
        assert_eq!((ended["tok_s"].clone(), ended["tokens"].as_u64()), (Value::Null, Some(201)));
        assert!(live.pause().is_none(), "said once");
        // Words 30 s later are a new stretch: no speed from the time between.
        let again = live.words(at(t0, 32_000), 40).expect("said");
        assert_eq!(again["tok_s"], Value::Null);
        let going = live.words(at(t0, 33_000), 40).expect("said");
        assert_eq!(going["tok_s"].as_f64(), Some(10.0));
        // A gap over the limit starts a stretch again without a pause being told.
        let after_gap = live.words(at(t0, 40_000), 40).expect("said");
        assert_eq!(after_gap["tok_s"], Value::Null);
    }

    #[test]
    fn a_stretch_under_a_second_says_no_speed() {
        let t0 = Instant::now();
        let mut live = Live::default();
        live.words(at(t0, 0), 4);
        let soon = live.words(at(t0, 800), 400).expect("said");
        assert_eq!(soon["tok_s"], Value::Null);
    }

    #[test]
    fn each_scope_counts_its_own_turns_and_a_project_is_the_sessions_of_its_folder() {
        let store = ca_session::Store::in_memory().expect("store");
        let (mine, other, elsewhere) = (
            store.create("/w", "m", "ask").expect("mine"),
            store.create("/w", "m", "ask").expect("other"),
            store.create("/x", "m", "ask").expect("elsewhere"),
        );
        for id in [&mine, &other, &elsewhere] {
            let r = store.append(id, &ca_llm::Message::user("q"), true).expect("user");
            store.append(id, &ca_llm::Message::assistant("a"), false).expect("assistant");
            store.set_usage(id, r, &json!({"ms": 1000})).expect("usage");
        }
        let count = |scope| {
            let f = filter_of(scope, "/w", &mine, None);
            view(&store.turn_usages(&f).expect("turns"), 0)["total"]["turns"].as_u64()
        };
        assert_eq!((count(Scope::Session), count(Scope::Project), count(Scope::All)), (Some(1), Some(2), Some(3)));
        assert_eq!(filter_of(Scope::All, "/w", &mine, Some(5)).since, Some(5));
    }

    #[test]
    fn the_scope_is_named_and_unknown_words_are_the_session() {
        assert_eq!(
            (Scope::of(Some("project")), Scope::of(Some("all")), Scope::of(Some("x")), Scope::of(None)),
            (Scope::Project, Scope::All, Scope::Session, Scope::Session)
        );
        assert_eq!(Scope::Project.word(), "project");
    }
}
