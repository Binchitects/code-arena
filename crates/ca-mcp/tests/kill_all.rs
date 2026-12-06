//! `kill_all` in a process of its own: it ends every stdio server this process started, which would end the other
//! tests' servers too.

#![cfg(target_os = "linux")]

use std::time::Duration;

use ca_mcp::{Client, StdioSpec};

/// Whether a process is gone: not there, or only its exit left (a zombie no one has reaped yet).
fn gone(pid: &str) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Err(_) => true,
        Ok(stat) => stat.rsplit_once(") ").is_some_and(|(_, rest)| rest.starts_with('Z')),
    }
}

/// The way out of the program that drops nothing (a closed terminal, a TERM) ends what a wrapper started, even one
/// that a closed stdin would not end, while its client is still held.
#[tokio::test]
async fn kill_all_ends_what_a_wrapper_started_without_its_client_dropped() {
    let file = std::env::temp_dir().join(format!("ca-mcp-kill-all-{}", std::process::id()));
    let _ = std::fs::remove_file(&file);
    let spec = StdioSpec {
        name: "wrapped".into(),
        command: "sh".into(),
        args: vec!["-c".into(), "sleep 1000 & echo $! > \"$PID_FILE\"; wait".into()],
        env: vec![("PID_FILE".into(), Some(file.display().to_string()))],
        cwd: None,
    };
    let client = Client::stdio(spec).await.expect("start");
    let mut pid = String::new();
    for _ in 0..200 {
        pid = std::fs::read_to_string(&file).unwrap_or_default().trim().to_string();
        if !pid.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let _ = std::fs::remove_file(&file);
    assert!(!pid.is_empty() && !gone(&pid), "the wrapper started {pid:?}");
    ca_mcp::kill_all();
    let mut waited = 0;
    while !gone(&pid) && waited < 200 {
        tokio::time::sleep(Duration::from_millis(25)).await;
        waited += 1;
    }
    assert!(gone(&pid), "{pid} still runs");
    drop(client);
}
