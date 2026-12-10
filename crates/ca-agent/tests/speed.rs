//! How long the agent loop itself takes, with a model that answers at once: every millisecond here is Code Arena's,
//! none the model's or the network's. Run `cargo test -p ca-agent --test speed --release -- --nocapture --test-threads=1`
//! for the numbers; the tests assert only generous ceilings, so a slow machine does not fail them, and a change that
//! makes the loop many times slower does.

mod common;

use std::time::{Duration, Instant};

use ca_agent::Window;
use ca_agent::policy::Mode;
use common::*;
use serde_json::json;

/// A turn of `steps` steps: each one a call of `tool`, then an answer; the model answers at once. Gives the
/// milliseconds the whole turn took and how many requests were sent.
async fn turn_of(
    steps: usize,
    files: usize,
    calls: impl Fn(usize) -> (String, serde_json::Value),
) -> (Duration, usize) {
    let dir = tempfile::tempdir().expect("temp");
    for i in 0..files {
        let body: String = (0..120).map(|l| format!("fn f{i}_{l}() -> usize {{ {l} }}\n")).collect();
        std::fs::write(dir.path().join(format!("f{i}.rs")), body).expect("write");
    }
    let mut answers: Vec<String> = (1..=steps)
        .map(|n| {
            let (name, args) = calls(n);
            call(n, &name, args)
        })
        .collect();
    answers.push(say("Done."));
    let (server, seen) = model(answers, "Summary of the work so far.").await;
    let mut agent = agent(
        &server,
        dir.path(),
        shell_tools(),
        Window::new(Some(1_000_000), Some(8_192), Some(90), 25),
        Mode::Yolo,
        "You are a coding agent.",
    );
    let t = Instant::now();
    agent.turn("Go through the files.", &mut Quiet).await.expect("turn");
    let took = t.elapsed();
    let requests = seen.lock().expect("lock").len();
    (took, requests)
}

fn per_step(label: &str, took: Duration, requests: usize) -> f64 {
    let ms = took.as_secs_f64() * 1000.0 / requests as f64;
    println!(
        "SPEED {label:<44} {:>8.1} ms total {:>7.2} ms per request ({requests} requests)",
        took.as_secs_f64() * 1000.0,
        ms
    );
    ms
}

#[tokio::test]
async fn the_loop_around_the_model_stays_short_as_the_history_grows() {
    for steps in [10usize, 40, 120] {
        let (took, n) = turn_of(steps, 12, |n| ("read_file".into(), json!({"path": format!("f{}.rs", n % 12)}))).await;
        let ms = per_step(&format!("{steps} reads, one after another"), took, n);
        assert!(ms < 400.0, "{ms} ms a request, with nothing but the loop");
    }
}

#[tokio::test]
async fn shell_calls_one_after_another() {
    let (took, n) = turn_of(20, 1, |_| ("run_shell".into(), json!({"command": "true"}))).await;
    let ms = per_step("20 shell calls (no sandbox in a test)", took, n);
    assert!(ms < 600.0, "{ms} ms a request");
}

#[tokio::test]
async fn edits_one_after_another() {
    let (took, n) = turn_of(30, 30, |n| {
        ("edit_file".into(), json!({"path": format!("f{}.rs", n - 1), "old_string": format!("fn f{}_0() -> usize {{ 0 }}", n - 1), "new_string": format!("fn f{}_0() -> usize {{ 1 }}", n - 1)}))
    })
    .await;
    let ms = per_step("30 edits of 30 files", took, n);
    assert!(ms < 400.0, "{ms} ms a request");
}
