//! A stand-in for bubblewrap, for tests.

use super::{Kind, Sandbox};

/// A sandbox whose first start fails as bubblewrap's does where a socket it was to cover went just then, and whose
/// next ones run the command as it is. Each start is a line of the file `starts` in `dir`.
pub fn sandbox_that_fails_once(dir: &std::path::Path) -> Sandbox {
    sandbox_that_fails(dir, 1)
}

/// As [`sandbox_that_fails_once`], whose first `times` starts fail so, each for another socket.
pub fn sandbox_that_fails(dir: &std::path::Path, times: usize) -> Sandbox {
    let dir = std::fs::canonicalize(dir).expect("real");
    let gone: Vec<std::path::PathBuf> = (0..times).map(|n| dir.join(format!("gone{n}.sock"))).collect();
    for g in &gone {
        std::fs::write(g, "").expect("written");
    }
    let script = format!(
        r#"echo started >> {d}/starts
for g in {d}/gone*.sock; do
  if [ -e "$g" ]; then rm "$g"; echo "bwrap: Can't create file at $g: Read-only file system" >&2; exit 1; fi
done
while [ "$1" != -- ]; do shift; done
shift
exec "$@"
"#,
        d = dir.display(),
    );
    // Written by a process of its own: one this process writes may still be open in a child of another thread's.
    let bwrap = dir.join("bwrap");
    let made = std::process::Command::new("sh")
        .args(["-c", r#"printf '#!/bin/sh\n%s' "$1" > "$0" && chmod 755 "$0""#])
        .arg(&bwrap)
        .arg(script)
        .status();
    assert!(made.expect("sh").success(), "the stand-in was not written");
    Sandbox {
        kind: Kind::Bubblewrap(bwrap),
        network: true,
        hosts: None,
        writable: vec![],
        read_only: vec![],
        hidden: gone,
        engine: None,
    }
}

/// How often it was started.
pub fn starts(dir: &std::path::Path) -> usize {
    std::fs::read_to_string(dir.join("starts")).unwrap_or_default().lines().count()
}
