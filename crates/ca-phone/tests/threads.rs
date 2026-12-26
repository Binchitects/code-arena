//! Nothing runs before the engine is started and nothing after it was stopped. A program of its own, as the threads
//! are looked at by their names; on Linux alone, where /proc shows them.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::{Duration, Instant};

#[path = "stand_in/shell.rs"]
mod shell;

fn ours() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir("/proc/self/task")
        .unwrap()
        .filter_map(|t| std::fs::read_to_string(t.ok()?.path().join("comm")).ok())
        .map(|n| n.trim().to_string())
        .filter(|n| n.starts_with("phone-"))
        .collect();
    names.sort();
    names
}

#[test]
fn its_threads_are_there_from_start_to_stop() {
    assert!(ours().is_empty());
    let dir = tempfile::tempdir().unwrap();
    let setup = serde_json::json!({"folder": dir.path(), "name": "x", "app": "1"}).to_string();
    let s = shell::StandIn::new();
    let e = Arc::new(ca_phone::Engine::start(setup.as_bytes(), s.clone()).unwrap());
    s.give_to(&e);
    e.page(br#"{"type":"page_ready"}"#);
    s.page(|m| m["type"] == "app_state");
    // The four that stay. Beside them the runtime may have a thread for a moment, numbered on, for something that
    // blocks (a file read at the start): whether one is there just now depends on the machine, and it ends by itself.
    // Until such a one has set its own name it has the name of the thread that made it: it is looked at once more then.
    let until = Instant::now() + shell::WAIT;
    let there = loop {
        let there = ours();
        if there.windows(2).all(|two| two[0] != two[1]) {
            break there;
        }
        assert!(Instant::now() < until, "two of one name: {there:?}");
        std::thread::sleep(Duration::from_millis(5));
    };
    for name in ["phone-1", "phone-2", "phone-calls", "phone-keep"] {
        assert!(there.iter().any(|t| t == name), "{name} is not among {there:?}");
    }
    let numbered = |t: &String| t.strip_prefix("phone-").is_some_and(|n| n.parse::<u32>().is_ok_and(|n| n > 2));
    let others: Vec<&String> = there.iter().filter(|t| !numbered(t)).collect();
    assert_eq!(others, ["phone-1", "phone-2", "phone-calls", "phone-keep"]);
    Arc::into_inner(e).unwrap().stop();
    let until = Instant::now() + shell::WAIT;
    while !ours().is_empty() {
        assert!(Instant::now() < until, "still there: {:?}", ours());
        std::thread::sleep(Duration::from_millis(5));
    }
}
