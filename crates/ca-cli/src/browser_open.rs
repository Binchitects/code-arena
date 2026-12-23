//! The person's own browser, opened at an address: where they are signed in to what a page asks of. (The IDE's page
//! has a window of its own, `ide.rs`.)

use std::process::{Command, Stdio};

/// Whether a browser opened here would be seen by the person: not over SSH, nor with no display.
pub fn seen() -> bool {
    let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    let remote = ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"].iter().any(|k| set(k));
    let display = cfg!(any(windows, target_os = "macos"))
        || ["DISPLAY", "WAYLAND_DISPLAY", "WSL_DISTRO_NAME"].iter().any(|k| set(k));
    !remote && display
}

/// Opens an address where the person would see it: whether it was opened.
pub fn shown(url: &str) -> bool {
    seen() && open(url)
}

/// Opens an http or https address in the system's browser; false when nothing could be started. The address is one
/// argument of a program, never a shell's to read.
pub fn open(url: &str) -> bool {
    let (program, before): (&str, &[&str]) = if cfg!(windows) {
        ("rundll32", &["url.dll,FileProtocolHandler"])
    } else if cfg!(target_os = "macos") {
        ("open", &[])
    } else {
        ("xdg-open", &[])
    };
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return false;
    }
    let started = Command::new(program)
        .args(before)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = started else { return false };
    // Waited for beside what goes on, so that nothing is left of it.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    true
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_web_address_is_opened() {
        assert!(!super::open("file:///etc/passwd") && !super::open("-h") && !super::open(""));
    }
}
