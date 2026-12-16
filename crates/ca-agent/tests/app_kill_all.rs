//! A way out of the program that drops nothing (`std::process::exit` on a hang-up or a TERM) ends every app it
//! started, with what each started: each leads a process group of its own, which the terminal's signal does not
//! reach. Its own test program, since `kill_all` ends every app of the process.
#![cfg(target_os = "linux")]

use std::time::Duration;

use ca_agent::apps::peer::{Peer, Wire};

fn alive_now(pid: i32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(s) => !s.rsplit(')').next().is_some_and(|rest| rest.trim_start().starts_with('Z')),
        Err(_) => false,
    }
}

#[tokio::test]
async fn every_app_started_is_ended_with_what_it_started_when_the_program_leaves_without_dropping_them() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().expect("temp");
    let marker = dir.path().join("child.pid");
    let app = dir.path().join("fake-app");
    std::fs::write(&app, format!("#!/bin/sh\nsleep 60 &\necho $! > {}\nwait\n", marker.display())).expect("write");
    std::fs::set_permissions(&app, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let env = vec![("PATH".to_string(), "/usr/bin:/bin".to_string())];
    let p = Peer::start("fake", &app, &[], dir.path(), &env, Wire::Lines).expect("started");
    let mut pid = None;
    for _ in 0..200 {
        pid = std::fs::read_to_string(&marker).ok().and_then(|s| s.trim().parse::<i32>().ok());
        if pid.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let pid = pid.expect("its child started");
    // Still held (never dropped), as at a hang-up.
    ca_agent::apps::kill_all();
    let mut ended = false;
    for _ in 0..200 {
        if !alive_now(pid) {
            ended = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(ended, "its child was ended");
    drop(p);
}
