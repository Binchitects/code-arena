//! `code-arena-ide`: the IDE started from the desktop (a shortcut, a file manager's "Open in Code Arena"),
//! where there is no terminal to type `code-arena ide` in. It runs the `code-arena` beside it with `ide` and
//! what it was given, and ends as that ends.
//!
//! On Windows it is a program without a console (no black window opens with it), and `code-arena` runs on a hidden
//! console that what it starts shares (the language servers, git, the terminals' ConPTY). When `code-arena` stops
//! with an error, its last words (the reason, and where its log is) are shown in a message box, since nobody sees
//! its stderr; elsewhere they are written to stderr as they come, and shown in a box of the desktop's (zenity,
//! kdialog) only when there is no terminal to read them in.
//!
//! `code-arena-ide --pet` starts the PET's process that stays and ends at once, and `--phone` the one phones are
//! answered by: what Windows runs at login.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};

/// How many of the last lines of stderr are kept for the message.
const TAIL: usize = 12;

/// The message box's title.
const TITLE: &str = "Code Arena";

fn main() -> ExitCode {
    let Ok(me) = std::env::current_exe() else {
        say("Code Arena could not find where it is installed.");
        return ExitCode::FAILURE;
    };
    let program = me.with_file_name(if cfg!(windows) { "code-arena.exe" } else { "code-arena" });
    // What stays, started by the desktop at login: this one does not wait for it.
    if let Some(args) = std::env::args_os().nth(1).and_then(|a| stays(&a.to_string_lossy())) {
        let started = quiet(Command::new(&program).args(args)).spawn();
        return if started.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    let mut cmd = Command::new(&program);
    cmd.arg("ide")
        .args(ide_args(std::env::args_os().skip(1).collect(), |a| Path::new(a).is_dir(), |a| Path::new(a).is_file()))
        .stdin(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: a console of its own that is never shown.
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            say(&format!("Code Arena could not start {}: {e}", program.display()));
            return ExitCode::FAILURE;
        }
    };
    // Read as it comes (the IDE runs for hours), on a thread of its own: what code-arena started (a browser) may
    // keep its stderr open after it has ended, so its end is waited for, not that of stderr.
    let tail = std::sync::Arc::new(std::sync::Mutex::new(VecDeque::new()));
    let reader = child.stderr.take().map(|err| {
        let tail = tail.clone();
        std::thread::spawn(move || {
            let mut out = std::io::stderr();
            for line in std::io::BufReader::new(err).lines().map_while(Result::ok) {
                let _ = writeln!(out, "{line}");
                if let Ok(mut t) = tail.lock() {
                    keep(&mut t, line);
                }
            }
        })
    });
    let code = child.wait().ok().and_then(|s| s.code());
    if code == Some(0) {
        return ExitCode::SUCCESS;
    }
    // Its last words, given a moment to arrive.
    let until = std::time::Instant::now() + std::time::Duration::from_millis(500);
    while reader.as_ref().is_some_and(|r| !r.is_finished()) && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let tail: Vec<String> = tail.lock().map(|t| t.iter().cloned().collect()).unwrap_or_default();
    let text = failure_text(code, &tail);
    if cfg!(windows) || !std::io::stderr().is_terminal() {
        show(&text);
    }
    ExitCode::from(code.unwrap_or(1).clamp(1, 255) as u8)
}

/// What `code-arena` is given for a flag of the desktop's start at login.
fn stays(flag: &str) -> Option<&'static [&'static str]> {
    match flag {
        "--pet" => Some(&["pet", "stay", "--login"]),
        "--phone" => Some(&["phone", "serve"]),
        _ => None,
    }
}

/// With nothing of a terminal: its streams nowhere, and on Windows a console of its own that is never shown.
fn quiet(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
}

/// What `code-arena ide` is given: what this was, but paths given alone (a desktop's "Open With" or a file
/// manager's item) say where to work: the first folder (`-C FOLDER`), else the first file's folder with the file
/// opened (`-C FOLDER --open FILE`).
fn ide_args(
    args: Vec<OsString>,
    is_dir: impl Fn(&OsString) -> bool,
    is_file: impl Fn(&OsString) -> bool,
) -> Vec<OsString> {
    let paths =
        !args.is_empty() && args.iter().all(|a| !a.to_string_lossy().starts_with('-') && (is_dir(a) || is_file(a)));
    if !paths {
        return args;
    }
    if let Some(dir) = args.iter().find(|a| is_dir(a)) {
        return vec!["-C".into(), dir.clone()];
    }
    let file = args[0].clone();
    let folder = Path::new(&file).parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    vec!["-C".into(), folder.into(), "--open".into(), file]
}

/// A line kept at the end of `tail`, the oldest let go past [`TAIL`]; blank lines are not kept.
fn keep(tail: &mut VecDeque<String>, line: String) {
    if line.trim().is_empty() {
        return;
    }
    if tail.len() == TAIL {
        tail.pop_front();
    }
    tail.push_back(line);
}

/// What the message box says when `code-arena` stopped with `code` (None: ended by a signal), its last lines of
/// stderr given: those lines (their terminal colours taken out), else that it said nothing.
fn failure_text(code: Option<i32>, tail: &[String]) -> String {
    let how = match code {
        Some(c) => format!("Code Arena stopped with an error (exit code {c})."),
        None => "Code Arena was stopped.".to_string(),
    };
    let said: Vec<String> = tail.iter().map(|l| plain(l)).filter(|l| !l.trim().is_empty()).collect();
    if said.is_empty() {
        return format!("{how}\n\nIt said nothing about why. Run code-arena ide in a terminal to see more.");
    }
    format!("{how}\n\n{}", said.join("\n"))
}

/// A line without its terminal colours (`ESC [ … letter`).
fn plain(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.next() == Some('[') {
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// A problem before `code-arena` could run: on stderr, and in a box where nobody reads that.
fn say(text: &str) {
    eprintln!("{text}");
    if cfg!(windows) || !std::io::stderr().is_terminal() {
        show(text);
    }
}

/// The message in a box: Windows' own; elsewhere the desktop's zenity or kdialog when there is one (else it is on
/// stderr already).
fn show(text: &str) {
    #[cfg(windows)]
    ca_pty::message_box(TITLE, text);
    #[cfg(not(windows))]
    {
        let boxes: [(&str, Vec<&str>); 3] = [
            ("osascript", osascript_args(text)),
            ("zenity", vec!["--error", "--no-markup", "--title", TITLE, "--text", text]),
            ("kdialog", vec!["--title", TITLE, "--error", text]),
        ];
        for (program, args) in boxes {
            let shown = Command::new(program)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if shown.is_ok() {
                return;
            }
        }
    }
}

/// The arguments that make macOS's `osascript` show an alert: the title and text are passed as arguments, not
/// put in the script, so no quote in the text can end it.
#[cfg_attr(windows, allow(dead_code))]
fn osascript_args(text: &str) -> Vec<&str> {
    vec![
        "-e",
        "on run argv",
        "-e",
        "display alert (item 1 of argv) message (item 2 of argv) as critical",
        "-e",
        "end run",
        TITLE,
        text,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_starts_what_stays_and_nothing_else_is_taken_for_it() {
        assert_eq!(stays("--phone"), Some(&["phone", "serve"][..]));
        assert_eq!(stays("--pet"), Some(&["pet", "stay", "--login"][..]));
        assert!(["--web", "-C", "phone"].iter().all(|a| stays(a).is_none()));
    }

    #[test]
    fn the_alert_on_macos_takes_the_text_as_an_argument() {
        let a = osascript_args("it's \"bad\"");
        assert_eq!(a[a.len() - 2..], [TITLE, "it's \"bad\""]);
        assert!(a.iter().filter(|s| s.contains("display alert")).all(|s| !s.contains("bad")));
    }

    #[test]
    fn the_message_has_the_last_lines_without_their_colours() {
        let mut tail = VecDeque::new();
        for i in 0..20 {
            keep(&mut tail, format!("line {i}"));
        }
        keep(&mut tail, "   ".into());
        keep(&mut tail, "\u{1b}[31merror:\u{1b}[0m no GPU adapter".into());
        keep(&mut tail, "The log: C:\\Code Arena\\code-arena.log".into());
        let tail: Vec<String> = tail.into();
        assert_eq!(tail.len(), TAIL);
        assert_eq!(tail[0], "line 10");
        let text = failure_text(Some(101), &tail);
        assert!(text.starts_with("Code Arena stopped with an error (exit code 101).\n\nline 10\n"), "{text}");
        assert!(text.ends_with("error: no GPU adapter\nThe log: C:\\Code Arena\\code-arena.log"), "{text}");
        assert!(failure_text(None, &[]).contains("Run code-arena ide in a terminal"));
    }

    #[test]
    fn paths_given_alone_say_where_to_work() {
        let dir = |a: &OsString| a == "/work";
        let file = |a: &OsString| a == "/w/file.txt" || a == "here.rs";
        let args = |v: &[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
        let given = |v: &[&str]| ide_args(args(v), dir, file);
        assert_eq!(given(&["/work"]), args(&["-C", "/work"]));
        assert_eq!(given(&["/w/file.txt"]), args(&["-C", "/w", "--open", "/w/file.txt"]));
        assert_eq!(given(&["here.rs"]), args(&["-C", ".", "--open", "here.rs"]));
        assert_eq!(given(&["/w/file.txt", "/work"]), args(&["-C", "/work"]));
        assert_eq!(given(&["/nothing"]), args(&["/nothing"]));
        assert_eq!(given(&["-C", "/work"]), args(&["-C", "/work"]));
        assert_eq!(given(&[]), args(&[]));
    }
}
