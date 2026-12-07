//! A small window with a fixed prefix that takes most of it (the instructions and the tools): 60 steps of a model
//! reading files, a summary of about 2K tokens each time it is asked for one. After each compaction the next
//! request must be under the threshold, the compactions must be few, and none may be a loop of "nothing older".

mod common;

use ca_agent::policy::Mode;
use ca_agent::{Agent, Events, Window};
use common::*;
use serde_json::json;

/// Compactions the same script makes on the code before the window's room was counted (measured, 16K window).
const HEAD_COMPACTIONS_16K: usize = 58;
/// The same at a 32K window.
const HEAD_COMPACTIONS_32K: usize = 24;

#[derive(Default)]
struct Watch {
    notices: Vec<String>,
    /// The tokens each request held (as Code Arena counted them).
    used: Vec<u64>,
    /// The first request after each compaction.
    after_compaction: Vec<u64>,
    pending: bool,
    nothing_older: usize,
}

impl Events for Watch {
    fn notice(&mut self, t: &str) {
        self.notices.push(t.to_string());
        if t.starts_with("Compacted:") {
            self.pending = true;
        }
        if t.starts_with("Nothing older") {
            self.nothing_older += 1;
        }
    }
    fn step_window(&mut self, used: u64, _size: u64, _compact_at: Option<u64>) {
        if std::mem::take(&mut self.pending) {
            self.after_compaction.push(used);
        }
        self.used.push(used);
    }
}

struct Run {
    watch: Watch,
    compactions: usize,
    window: Window,
    answer: String,
}

/// Grows the system prompt until the next request, with nothing yet in the history, holds about `tokens`.
fn pad_prefix(a: &mut Agent, tokens: u64) {
    let have = a.context_used();
    assert!(have < tokens, "the tools alone are {have} tokens");
    let extra = ((tokens - have) as f64 * a.window.chars_per_token) as usize;
    a.system = format!("{}{}", a.system, "x".repeat(extra));
}

async fn run(size: u64, prefix_tokens: u64, steps: usize) -> Run {
    let dir = tempfile::tempdir().expect("temp");
    for f in 0..8 {
        let body: String =
            (1..=200).map(|i| format!("module {f} line {i:04}: let value_{i} = compute({i}) + offset;\n")).collect();
        std::fs::write(dir.path().join(format!("f{f}.rs")), body).expect("write");
    }
    let mut answers: Vec<String> = (0..steps)
        .map(|n| call(n + 1, "read_file", json!({"path": format!("f{}.rs", n % 8), "offset": 1 + n, "limit": 80})))
        .collect();
    answers.push(say("Read them all."));
    // About 2,000 tokens of summary at the 3.5 characters a token Code Arena starts from.
    let summary = format!("## Goal\nread the modules\n## Files\n{}", "f0.rs: read, 200 lines of values; ".repeat(210));
    let (server, seen) = model(answers, &summary).await;
    let window = Window::new(Some(size), Some(4_096), Some(80), 25);
    let mut a = agent(&server, dir.path(), file_tools(), window, Mode::Yolo, "You are a coding agent.");
    pad_prefix(&mut a, prefix_tokens);
    let mut watch = Watch::default();
    let out = a.turn("Read every module, one part at a time, and say when done.", &mut watch).await.expect("turn");
    let compactions = seen.lock().expect("lock").iter().filter(|(_, b)| b["tool_choice"] == "none").count();
    Run { watch, compactions, window: a.window.clone(), answer: out.answer }
}

#[tokio::test]
async fn a_16k_window_with_a_9k_prefix_compacts_to_room_and_not_in_a_loop() {
    let r = run(16_384, 9_300, 60).await;
    eprintln!(
        "16K: compactions {} after {:?} max {:?}",
        r.compactions,
        r.watch.after_compaction,
        r.watch.used.iter().max()
    );
    assert_eq!(r.answer, "Read them all.");
    assert!(r.compactions >= 1, "a 16K window compacts");
    assert!(r.compactions < HEAD_COMPACTIONS_16K, "{} compactions, HEAD made {HEAD_COMPACTIONS_16K}", r.compactions);
    for u in &r.watch.after_compaction {
        assert!(
            *u <= r.window.threshold(),
            "a compaction left the request at {u} tokens, past {}",
            r.window.threshold()
        );
    }
    assert!(r.watch.used.iter().all(|u| *u <= r.window.limit()), "a request held more than the window less the answer");
    assert_eq!(r.watch.nothing_older, 0, "no 'nothing older to summarize' loop");
}

#[tokio::test]
async fn a_32k_window_with_a_17k_prefix_still_compacts_and_keeps_its_room() {
    let r = run(32_768, 17_600, 60).await;
    eprintln!(
        "32K: compactions {} after {:?} max {:?}",
        r.compactions,
        r.watch.after_compaction,
        r.watch.used.iter().max()
    );
    assert_eq!(r.answer, "Read them all.");
    assert!(r.compactions >= 1, "a 32K window compacts (the R6-like script)");
    assert!(r.compactions < HEAD_COMPACTIONS_32K, "{} compactions, HEAD made {HEAD_COMPACTIONS_32K}", r.compactions);
    for u in &r.watch.after_compaction {
        assert!(
            *u <= r.window.threshold(),
            "a compaction left the request at {u} tokens, past {}",
            r.window.threshold()
        );
    }
    assert!(r.watch.used.iter().all(|u| *u <= r.window.limit()));
    assert_eq!(r.watch.nothing_older, 0);
}

#[tokio::test]
async fn a_prefix_at_the_limit_is_said_once_and_nothing_is_summarized_for_it() {
    // The person's real prefix of 17.6K tokens in a 16K window: nothing summarized can make room.
    let r = run(16_384, 17_600, 8).await;
    let over =
        r.watch.notices.iter().filter(|n| n.starts_with("The fixed prompt takes 17.6k tokens, past the 14.3k")).count();
    assert_eq!(over, 1, "{:?}", r.watch.notices);
    assert_eq!(r.compactions, 0, "no summary is asked for what a summary cannot fix");
    assert_eq!(r.watch.nothing_older, 0);
    let heavy: Vec<_> =
        r.watch.notices.iter().filter(|n| n.contains("of this window's 16.4k tokens: 107% of it")).collect();
    assert_eq!(heavy.len(), 1, "the share of the window is told once: {:?}", r.watch.notices);
}

#[tokio::test]
async fn a_prefix_that_cannot_shrink_does_not_compact_at_every_step() {
    // 12.8K of the 14.3K a request may hold: every compaction ends within a step of the threshold again.
    let r = run(16_384, 12_800, 60).await;
    eprintln!("12.8K prefix: compactions {} of 60", r.compactions);
    assert_eq!(r.answer, "Read them all.");
    assert!(r.compactions <= 30, "{} compactions in 60 steps", r.compactions);
    assert!(r.watch.nothing_older <= 1, "said once in the turn, not at each step");
}

/// The prefix the gate measured (about 7.5k tokens) in a 16K window: a compaction ends well under the threshold,
/// at four fifths of it at most, not a step or two under it.
#[tokio::test]
async fn a_16k_window_with_a_7_5k_prefix_compacts_to_four_fifths_of_the_threshold() {
    let r = run(16_384, 7_500, 60).await;
    let most = r.window.threshold() * 80 / 100;
    eprintln!("16K, 7.5k prefix: compactions {} after {:?} (at most {most})", r.compactions, r.watch.after_compaction);
    assert_eq!(r.answer, "Read them all.");
    assert!(r.compactions >= 1);
    for u in &r.watch.after_compaction {
        assert!(*u <= most, "a compaction left the request at {u} tokens, past {most}");
    }
    assert_eq!(r.watch.nothing_older, 0);
}

/// One answer with `n` calls to read_file, each of `path`.
fn parallel_reads(paths: &[&str]) -> String {
    let calls: Vec<serde_json::Value> = paths
        .iter()
        .enumerate()
        .map(|(i, p)| json!({"index": i, "id": format!("p{i}"), "function": {"name": "read_file", "arguments": json!({"path": p}).to_string()}}))
        .collect();
    let event =
        json!({"choices": [{"delta": {"content": "Reading.", "tool_calls": calls}, "finish_reason": "tool_calls"}]});
    format!("data: {event}\n\ndata: [DONE]\n\n")
}

/// What a result and a batch of reads may add, at three windows: the results of the first step's five reads, as
/// the model's next request holds them, and the budget the turn set.
async fn five_reads_at(size: u64) -> (usize, usize) {
    let dir = tempfile::tempdir().expect("temp");
    let names: Vec<String> = (0..5).map(|f| format!("m{f}.rs")).collect();
    for n in &names {
        let body: String =
            (1..=140).map(|i| format!("{n} line {i:04}: let value_{i} = compute({i}) + offset;\n")).collect();
        std::fs::write(dir.path().join(n), body).expect("write");
    }
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let (server, seen) = model(vec![parallel_reads(&refs), say("Read.")], "unused").await;
    let window = Window::new(Some(size), Some(4_096), Some(80), 25);
    let mut a = agent(&server, dir.path(), file_tools(), window, Mode::Yolo, "You are a coding agent.");
    a.turn("Read the five modules.", &mut Quiet).await.expect("turn");
    let seen = seen.lock().expect("lock");
    let second = seen[1].1["messages"].as_array().expect("messages");
    let results: usize = second
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| m["content"].as_str().unwrap_or("").chars().count())
        .sum();
    assert_eq!(second.iter().filter(|m| m["role"] == "tool").count(), 5, "every read has its result");
    (results, a.ctx.result_chars)
}

#[tokio::test]
async fn five_parallel_reads_add_at_most_one_and_a_half_budgets_and_the_budget_comes_from_the_window() {
    let (added, budget) = five_reads_at(16_384).await;
    assert_eq!(budget, 5_733, "a tenth of a 16K window, in characters");
    assert!(added as f64 <= budget as f64 * 1.5, "five reads added {added} characters of a budget of {budget}");
    assert!(added > budget / 2, "they are cut, not dropped: {added}");
    let (added, budget) = five_reads_at(131_000).await;
    assert_eq!(budget, 45_850);
    // Five files of 7 KB at 131K are whole: the cut to a share of one and a half budgets does not reach them.
    assert!(added > 30_000 && added as f64 <= budget as f64 * 1.5, "{added}");
}
