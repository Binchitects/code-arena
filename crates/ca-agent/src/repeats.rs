//! A model going round in a circle: the same call again and again, two calls in turn, or the same command failing
//! again with nothing changed between. The last eight steps of a turn are watched, each as the calls it made (a
//! tool and its arguments, a command's whitespace collapsed). A pattern is told to the model in three levels: a note,
//! a stronger note that names what was repeated, and a last request with no tool for it to call, in which it says
//! what it tried and what blocks it. Nothing here is kept with the agent: a turn makes a watch and drops it.

use std::collections::VecDeque;

/// The steps looked at.
const WINDOW: usize = 8;
/// The same step this many times in a row.
const SAME: usize = 3;
/// A failing command, run again with nothing written in between, this many times in all.
const FAILING: usize = 3;
/// Steps with no pattern after which the level starts again at the first.
const FORGIVEN_AFTER: usize = WINDOW;

/// One call of a step, as it was made and what came of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    /// The tool's name.
    pub tool: String,
    /// The arguments as [`normal`] writes them.
    pub args: String,
    /// What it gave, as a hash (so that a step of the same calls with other results is not the same step).
    pub result: u64,
    /// It ran and its result is an error (a command that exited with a failure).
    pub failed: bool,
    /// It wrote a file.
    pub wrote: bool,
}

impl Made {
    pub fn new(tool: &str, arguments: &str, result: &str, failed: bool, wrote: bool) -> Made {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        result.hash(&mut h);
        Made { tool: tool.into(), args: normal(tool, arguments), result: h.finish(), failed, wrote }
    }

    fn key(&self) -> (&str, &str) {
        (&self.tool, &self.args)
    }
}

/// A call's arguments as they are compared: the JSON as one value (the keys in a fixed order), a command's
/// whitespace collapsed to single spaces. What is not JSON is compared as it is.
pub fn normal(tool: &str, arguments: &str) -> String {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(arguments) else { return arguments.trim().to_string() };
    let mut v = sorted(v);
    if tool == "run_shell"
        && let Some(c) = v.get("command").and_then(|c| c.as_str())
    {
        v["command"] = serde_json::Value::String(c.split_whitespace().collect::<Vec<_>>().join(" "));
    }
    v.to_string()
}

/// A value with the keys of every object in order.
fn sorted(v: serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match v {
        Value::Object(m) => {
            let mut keys: Vec<String> = m.keys().cloned().collect();
            keys.sort();
            let mut out = serde_json::Map::new();
            for k in keys {
                let inner = m[&k].clone();
                out.insert(k, sorted(inner));
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.into_iter().map(sorted).collect()),
        other => other,
    }
}

/// The three levels a pattern is told at, and what the model is then given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// A note.
    Note = 1,
    /// A stronger note that names what was repeated.
    Stronger = 2,
    /// The next request has no tool to call, and the turn ends with its answer.
    Stop = 3,
}

/// A pattern found: its level, what was repeated, and how many steps it took.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub level: Level,
    pub what: String,
    pub steps: usize,
}

impl Found {
    /// What the model reads of it.
    pub fn note(&self) -> String {
        let what = &self.what;
        match self.level {
            Level::Note => format!(
                "(Code Arena: your last {} steps repeated one another: {what}. Doing it again will not change the result: try something else, or say what blocks you.)",
                self.steps
            ),
            Level::Stronger => format!(
                "(Code Arena: you are still repeating yourself: {what}. Stop doing this: read what it gave, change what you do (look at other files, run a smaller check), or say what blocks you. Once more and this turn ends.)"
            ),
            Level::Stop => format!(
                "(Code Arena: you kept repeating yourself after two notes: {what}. Stop now and call no tool: say what you tried and what blocks you.)"
            ),
        }
    }

    /// What the model reads of it in a run that goes on until the work is done ([`crate::persist`]): there the last
    /// level does not end the turn, the model's context is started afresh after its answer.
    pub fn note_going_on(&self) -> String {
        let what = &self.what;
        match self.level {
            Level::Note => self.note(),
            Level::Stronger => format!(
                "(Code Arena: you are still repeating yourself: {what}. Stop doing this: read what it gave, change what you do (look at other files, run a smaller check), or say what blocks you. Once more and your context is started afresh.)"
            ),
            Level::Stop => format!(
                "(Code Arena: you kept repeating yourself after two notes: {what}. Call no tool now: say what you tried, what it gave, and what you will do differently. Your context is then started afresh with the task, the plan and the files written, and the work goes on another way.)"
            ),
        }
    }

    /// What the person is told in a run that goes on until the work is done.
    pub fn notice_going_on(&self) -> String {
        match self.level {
            Level::Stop => format!(
                "The model kept repeating itself ({}): it is asked what it tried, and its context is then started afresh.",
                self.what
            ),
            _ => self.notice(),
        }
    }

    /// What the person is told.
    pub fn notice(&self) -> String {
        match self.level {
            Level::Note => format!("The model is repeating itself ({}): it is asked to try another way.", self.what),
            Level::Stronger => format!("The model is still repeating itself ({}): it is told to stop.", self.what),
            Level::Stop => {
                format!(
                    "The model kept repeating itself ({}): it is asked to say what blocks it, and the turn ends.",
                    self.what
                )
            }
        }
    }
}

/// The last steps of a turn, and how far a pattern has been told.
#[derive(Debug, Default)]
pub struct RepeatWatch {
    steps: VecDeque<Vec<Made>>,
    level: usize,
    /// Steps since the last pattern.
    quiet: usize,
}

/// The tools and arguments of a step's calls.
fn keys(s: &[Made]) -> Vec<(&str, &str)> {
    s.iter().map(Made::key).collect()
}

fn short(s: &str) -> String {
    let t: String = s.chars().take(100).collect();
    if t.len() < s.len() { format!("{t}…") } else { t }
}

fn named(m: &Made) -> String {
    format!("{} {}", m.tool, short(&m.args))
}

impl RepeatWatch {
    /// A step ended: the calls it made, in order. Gives the pattern the last steps make, if one is new.
    pub fn step(&mut self, calls: Vec<Made>) -> Option<Found> {
        if calls.is_empty() {
            return None;
        }
        self.steps.push_back(calls);
        while self.steps.len() > WINDOW {
            self.steps.pop_front();
        }
        self.quiet += 1;
        if self.level > 0 && self.quiet >= FORGIVEN_AFTER {
            self.level = 0;
        }
        let (what, steps) = self.pattern()?;
        self.level = (self.level + 1).min(3);
        self.quiet = 0;
        // What follows a pattern starts from the last step: the same again, twice, is the next.
        let last = self.steps.pop_back();
        self.steps.clear();
        self.steps.extend(last);
        let level = match self.level {
            1 => Level::Note,
            2 => Level::Stronger,
            _ => Level::Stop,
        };
        Some(Found { level, what, steps })
    }

    /// What the last steps repeat, and over how many steps.
    fn pattern(&self) -> Option<(String, usize)> {
        if let Some(found) = self.failing_again() {
            return Some(found);
        }
        let n = self.steps.len();
        // The same step again and again, with the same results (or each one a failure).
        if n >= SAME {
            let last = &self.steps[n - 1];
            if self.steps.iter().skip(n - SAME).all(|s| {
                s.len() == last.len()
                    && s.iter()
                        .zip(last)
                        .all(|(a, b)| a.key() == b.key() && (a.result == b.result || (a.failed && b.failed)))
            }) {
                return Some((format!("the same call again: {}", named(&last[0])), SAME));
            }
        }
        // Two steps in turn, A B A B.
        if n >= 4 {
            let s = |i: usize| &self.steps[n - i];
            let same = |a: &Vec<Made>, b: &Vec<Made>| {
                a.len() == b.len()
                    && a.iter()
                        .zip(b)
                        .all(|(x, y)| x.key() == y.key() && (x.result == y.result || (x.failed && y.failed)))
            };
            if same(s(1), s(3)) && same(s(2), s(4)) && keys(s(1)) != keys(s(2)) {
                return Some((format!("two calls in turn: {} and {}", named(&s(2)[0]), named(&s(1)[0])), 4));
            }
        }
        None
    }

    /// A command that failed, run again, with no file written in between.
    fn failing_again(&self) -> Option<(String, usize)> {
        let last = self.steps.back()?;
        let command = last.iter().find(|m| m.failed && m.tool == "run_shell")?;
        let mut times = 0;
        for step in self.steps.iter().rev() {
            if step.iter().any(|m| m.failed && m.key() == command.key()) {
                times += 1;
            }
            if step.iter().any(|m| m.wrote) {
                break;
            }
        }
        (times >= FAILING).then(|| {
            (format!("the command failed again and again with no file changed: {}", short(&command.args)), times)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &str) -> Vec<Made> {
        vec![Made::new("read_file", &format!(r#"{{"path":"{path}"}}"#), &format!("the lines of {path}"), false, false)]
    }

    fn test_run(output: &str) -> Vec<Made> {
        vec![Made::new("run_shell", r#"{"command":"cargo   test  -p x"}"#, output, true, false)]
    }

    /// An edit of the file, each one another (the text it puts in differs).
    fn edit(path: &str) -> Vec<Made> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        vec![Made::new("edit_file", &format!(r#"{{"path":"{path}","new_string":"v{n}"}}"#), "edited", false, true)]
    }

    #[test]
    fn a_command_is_compared_by_its_words_and_arguments_by_their_value() {
        assert_eq!(
            normal("run_shell", r#"{"command":"ls   -la\n  src"}"#),
            normal("run_shell", r#"{"command":"ls -la src"}"#)
        );
        assert_eq!(normal("read_file", r#"{"a": 1, "b": 2}"#), normal("read_file", r#"{"b":2,"a":1}"#));
        assert_ne!(normal("read_file", r#"{"path":"a"}"#), normal("read_file", r#"{"path":"b"}"#));
        assert_eq!(normal("x", "not json "), "not json");
    }

    #[test]
    fn the_same_call_three_times_is_a_note_and_varied_reads_are_none() {
        let mut w = RepeatWatch::default();
        assert!(w.step(read("a.rs")).is_none() && w.step(read("a.rs")).is_none());
        let f = w.step(read("a.rs")).expect("the third");
        assert_eq!(f.level, Level::Note);
        assert!(f.what.starts_with("the same call again: read_file"), "{}", f.what);
        let mut w = RepeatWatch::default();
        for i in 0..60 {
            assert!(w.step(read(&format!("f{i}.rs"))).is_none(), "{i}");
        }
        // Read, edit, read, edit, each edit another: three rounds of work are no pattern.
        let mut w = RepeatWatch::default();
        let mut found = 0;
        for _ in 0..3 {
            found += usize::from(w.step(read("a.rs")).is_some()) + usize::from(w.step(edit("a.rs")).is_some());
        }
        assert_eq!(found, 0, "three rounds of read and edit are not four steps of A B A B");
    }

    #[test]
    fn a_test_run_many_times_by_one_call_is_no_repeat() {
        let mut w = RepeatWatch::default();
        let call = Made::new("flaky_test", r#"{"test":"a::b","runs":50}"#, "a::b: failed 50 of 50", false, false);
        assert!(w.step(vec![call.clone()]).is_none() && w.step(vec![call]).is_none());
    }

    #[test]
    fn a_b_a_b_is_a_note_in_four_steps_and_not_more_in_six() {
        let mut w = RepeatWatch::default();
        let mut found = vec![];
        for i in 0..6 {
            found.extend(w.step(read(if i % 2 == 0 { "a.rs" } else { "b.rs" })));
        }
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].level, Level::Note);
        assert!(found[0].what.starts_with("two calls in turn: read_file"), "{}", found[0].what);
    }

    #[test]
    fn the_same_failing_command_three_times_is_a_note_then_a_stronger_one_then_a_stop() {
        let mut w = RepeatWatch::default();
        let mut levels = vec![];
        // The output differs every time (timings, addresses): the command and its failure are what repeat.
        for i in 0..7 {
            if let Some(f) = w.step(test_run(&format!("test result: FAILED in {i}.0s"))) {
                levels.push((i, f.level));
            }
        }
        assert_eq!(levels, vec![(2, Level::Note), (4, Level::Stronger), (6, Level::Stop)]);
    }

    #[test]
    fn a_failing_command_after_a_write_starts_over_and_other_steps_between_do_not_hide_it() {
        let mut w = RepeatWatch::default();
        assert!(w.step(test_run("x")).is_none());
        assert!(w.step(edit("a.rs")).is_none());
        assert!(w.step(test_run("y")).is_none());
        assert!(w.step(edit("a.rs")).is_none());
        assert!(w.step(test_run("z")).is_none(), "each run follows a change");
        let mut w = RepeatWatch::default();
        assert!(w.step(test_run("x")).is_none());
        assert!(w.step(read("a.rs")).is_none());
        assert!(w.step(test_run("y")).is_none());
        assert!(w.step(read("b.rs")).is_none());
        let f = w.step(test_run("z")).expect("the third run, nothing written");
        assert!(f.what.contains("failed again and again"), "{}", f.what);
        assert_eq!(f.steps, 3);
    }

    #[test]
    fn the_same_call_with_other_results_is_polling_and_goes_on() {
        let mut w = RepeatWatch::default();
        for i in 0..20 {
            let poll = vec![Made::new("run_shell", r#"{"command":"tail log"}"#, &format!("line {i}"), false, false)];
            assert!(w.step(poll).is_none(), "{i}");
        }
    }

    #[test]
    fn the_level_starts_again_after_a_quiet_stretch() {
        let mut w = RepeatWatch::default();
        for _ in 0..3 {
            w.step(read("a.rs"));
        }
        assert_eq!(w.level, 1);
        for i in 0..8 {
            assert!(w.step(read(&format!("f{i}.rs"))).is_none());
        }
        assert_eq!(w.level, 0);
        for _ in 0..2 {
            w.step(read("a.rs"));
        }
        assert_eq!(w.step(read("a.rs")).map(|f| f.level), Some(Level::Note));
    }

    #[test]
    fn what_the_model_reads_at_each_level() {
        let at = |level| Found { level, what: "the same call again: read_file {\"path\":\"a\"}".into(), steps: 3 };
        assert_eq!(
            at(Level::Note).note(),
            "(Code Arena: your last 3 steps repeated one another: the same call again: read_file {\"path\":\"a\"}. Doing it again will not change the result: try something else, or say what blocks you.)"
        );
        assert!(
            at(Level::Stronger)
                .note()
                .starts_with("(Code Arena: you are still repeating yourself: the same call again")
        );
        assert_eq!(
            at(Level::Stop).note(),
            "(Code Arena: you kept repeating yourself after two notes: the same call again: read_file {\"path\":\"a\"}. Stop now and call no tool: say what you tried and what blocks you.)"
        );
    }
}
