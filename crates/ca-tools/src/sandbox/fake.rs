//! A stand-in for bubblewrap, for tests.

use super::{Kind, Sandbox};

/// A sandbox whose first start fails as bubblewrap's does where a socket it was to cover went just then, and whose
/// next ones run the command as it is. Each start is a line of the file `starts` in `dir`.
pub fn sandbox_that_fails_once(dir: &std::path::Path) -> Sandbox {
    let dir = std::fs::canonicalize(dir).expect("real");
    let gone = dir.join("gone.sock");
    std::fs::write(&gone, "").expect("written");
    let script = format!(
        r#"echo started >> {d}/starts
if [ -e {g} ]; then rm {g}; echo "bwrap: Can't create file at {g}: Read-only file system" >&2; exit 1; fi
while [ "$1" != -- ]; do shift; done
shift
exec "$@"
"#,
        d = dir.display(),
        g = gone.display(),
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
        hidden: vec![gone],
        engine: None,
    }
}

/// How often it was started.
pub fn starts(dir: &std::path::Path) -> usize {
    std::fs::read_to_string(dir.join("starts")).unwrap_or_default().lines().count()
}
