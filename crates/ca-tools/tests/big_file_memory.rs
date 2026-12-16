//! A file far bigger than what reading it may hold: read_file (a page, its end, about a line, its outline) and grep
//! hold pages and counts, never the file. Alone in its own test program, so the process's peak memory (Linux's
//! VmHWM) is this test's.

#![cfg(target_os = "linux")]

use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use ca_tools::{Context, Grep, ReadFile, Tool};
use serde_json::json;

/// The process's peak resident memory, in KiB.
fn peak_kib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").expect("status");
    let line = status.lines().find(|l| l.starts_with("VmHWM:")).expect("VmHWM");
    line.split_whitespace().nth(1).and_then(|n| n.parse().ok()).expect("a number")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_of_150_mb_is_read_searched_and_outlined_holding_a_few_mb() {
    let d = tempfile::tempdir().expect("temp");
    let path = d.path().join("huge.log");
    let lines = 1_600_000;
    {
        let mut f = std::io::BufWriter::new(std::fs::File::create(&path).expect("create"));
        for i in 1..=lines {
            if i == lines / 2 {
                // One line of 8 MB with no break in it.
                writeln!(f, "{}", "z".repeat(8 * 1024 * 1024)).expect("write");
            } else if i % 1000 == 0 {
                writeln!(f, "2026-12-16 10:00:00 ERROR request {i} failed after {}ms {:>40}", i % 97, "")
                    .expect("write");
            } else {
                writeln!(f, "2026-12-16 10:00:00 INFO request {i} served in {}ms {:>40}", i % 89, "").expect("write");
            }
        }
    }
    let size = std::fs::metadata(&path).expect("meta").len();
    assert!(size > 150 * 1024 * 1024, "{size}");
    let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("workspace");
    let ctx = Context::new(Arc::new(ws), None, Duration::from_secs(30));
    let before = peak_kib();

    let o = ReadFile.run(json!({"path": "huge.log", "limit": 3}), &ctx).await;
    assert!(o.text.starts_with("     1\t2026-12-16 10:00:00 INFO request 1 served"), "{}", o.text);
    let o = ReadFile.run(json!({"path": "huge.log", "tail": 2}), &ctx).await;
    assert!(o.text.contains("1600000\t2026-12-16 10:00:00 ERROR request 1600000 failed"), "{}", o.text);
    let o = ReadFile.run(json!({"path": "huge.log", "around": lines / 2, "limit": 3}), &ctx).await;
    assert!(o.text.contains("(line cut at 2000 characters)"), "{}", &o.text[..300]);
    let o = ReadFile.run(json!({"path": "huge.log", "outline": true}), &ctx).await;
    assert!(o.text.contains("1,600,000 lines, UTF-8, a log."), "{}", o.text);
    assert!(o.text.contains("Levels: ERROR 1,599, INFO 1,598,400."), "{}", o.text);
    let o = Grep.run(json!({"pattern": "ERROR", "path": "huge.log", "output": "count"}), &ctx).await;
    assert_eq!(o.text, "huge.log: 1599");
    let o = Grep.run(json!({"pattern": "ERROR", "path": "huge.log", "output": "shapes"}), &ctx).await;
    assert!(o.text.starts_with("1,599 matching lines, of 1 kinds"), "{}", o.text);
    // JSON that only opens containers, 8 MB of them over 500 lines: the outline holds 256 levels, not millions.
    std::fs::write(d.path().join("deep.json"), format!("{}\n", "[".repeat(16_000)).repeat(500)).expect("write");
    let o = ReadFile.run(json!({"path": "deep.json", "outline": true}), &ctx).await;
    assert!(o.text.contains("nests deeper than 256 containers"), "{}", o.text);

    let grew = peak_kib().saturating_sub(before);
    println!("the file is {} MB; the peak grew by {} MB", size / (1024 * 1024), grew / 1024);
    assert!(grew < 48 * 1024, "the peak grew by {} MB", grew / 1024);
}
