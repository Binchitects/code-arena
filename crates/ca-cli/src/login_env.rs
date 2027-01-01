//! The variables a person's own terminal on the host has. `ssh` starts a window's driver there without them (a PATH
//! that `~/.bashrc` makes, say), so the driver asks the login shell for them and starts itself anew with them.
//!
//! The shell is started as a terminal's is (`-i -l`), with this program as its command, which writes its variables to a
//! pipe of the driver's between two marks: what the person's files print goes before the first one. Nothing of the
//! shell reaches the driver's own output, which is the window's. It is given [`MOST`]; one that takes longer, or ends
//! without an answer, leaves the driver with the variables `ssh` gave it, and the window says so ([`words`]).
//!
//! While the shell runs its files [`LOGIN_ENV`] is `asking`, so that a line of theirs which is no good without a
//! terminal (`exec tmux`) can leave itself out. In the driver started anew it is that process's own number: a driver never
//! takes the word of another, and every program it starts can be told by it (`remote_ports`).
//!
//! The variables are in no log, no message and no file.

use std::ffi::{OsStr, OsString};

use ca_settings::env::LOGIN_ENV;

/// The first argument of this program when the login shell runs it to say its variables; the second is the mark.
const CHILD: &str = "__login-env";
/// The variable's value while the person's files run.
#[cfg(unix)]
const ASKING: &str = "asking";
/// What is said at most.
#[cfg(unix)]
const MOST_SAID: usize = 8 << 20;

/// How long the shell may take.
#[cfg(unix)]
const MOST: std::time::Duration = std::time::Duration::from_secs(5);

/// How this driver came by its variables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(unix), allow(dead_code))]
pub enum How {
    /// Started anew with the login shell's.
    Asked,
    /// The shell took longer than it may.
    Slow,
    /// The shell could not be started, ended without an answer, or said more than is read.
    Failed,
    /// Not asked: a session that goes on was to be taken up, which has its own, and it was begun anew after all.
    TakenUp,
}

/// How this process came by its variables; none where nothing was asked.
static HERE: std::sync::OnceLock<How> = std::sync::OnceLock::new();

/// The variable that everything this driver starts has, when it was started anew. Only Linux says it of another process.
#[cfg(target_os = "linux")]
pub fn mark() -> Option<String> {
    (HERE.get() == Some(&How::Asked)).then(|| format!("{LOGIN_ENV}={}", of_process(std::process::id())))
}

/// The variable's value in the driver that is process `pid`. It has an end: what has it is looked for by how its
/// variables begin (`ca_pty::contain::started_with`), and 12 is not to be found in 123.
#[cfg(unix)]
fn of_process(pid: u32) -> String {
    format!("{pid}.")
}

/// How it went, for the log: none where nothing was asked.
pub fn how() -> Option<How> {
    HERE.get().copied()
}

/// This program run by the login shell: what it ends with. None when it was started for anything else.
pub fn child(first: Option<&OsStr>) -> Option<i32> {
    if first? != CHILD {
        return None;
    }
    use std::io::Write as _;
    let mark = std::env::args_os().nth(2).unwrap_or_default();
    let mut out = std::io::stdout().lock();
    let said = out.write_all(&said_of(std::env::vars_os(), mark.as_encoded_bytes())).and_then(|()| out.flush());
    Some(i32::from(said.is_err()))
}

/// The variables between two marks, each ended by a NUL, which none can hold.
fn said_of(vars: impl Iterator<Item = (OsString, OsString)>, mark: &[u8]) -> Vec<u8> {
    let mut all = Vec::new();
    all.extend_from_slice(mark);
    all.push(0);
    for (k, v) in vars {
        all.extend_from_slice(k.as_encoded_bytes());
        all.push(b'=');
        all.extend_from_slice(v.as_encoded_bytes());
        all.push(0);
    }
    all.extend_from_slice(mark);
    all.push(b'\n');
    all
}

/// Whether a variable of the login shell's is this driver's too. Not what belongs to one connection or one shell.
#[cfg_attr(not(unix), allow(dead_code))]
fn taken(name: &[u8]) -> bool {
    !name.starts_with(b"SSH_")
        && !["TERM", "PWD", "OLDPWD", "SHLVL", "_", LOGIN_ENV].iter().any(|n| n.as_bytes() == name)
        && !name.is_empty()
}

/// Called by a driver of a window on another computer (`ide --stdio` with no `--client` and no `--folders`) once its
/// command line is read, before the runtime and before anything is read of its input or written to its output.
/// `session`: the one it is to take up (`--resume`), which may be there still, with the variables it has.
pub fn before_the_driver(session: Option<&str>) {
    #[cfg(unix)]
    unix::before_the_driver(session);
    let _ = session;
}

/// What the window says where the driver is without the variables of the person's terminal; none where it has them.
pub fn words() -> Option<String> {
    let how = *HERE.get()?;
    let shell = shell().map_or("your login shell".to_string(), |s| crate::remote_face::plain(&s.to_string_lossy()));
    words_of(how, &shell)
}

fn words_of(how: How, shell: &str) -> Option<String> {
    let why = match how {
        How::Asked => return None,
        How::Slow => format!("{shell} took longer than 5 seconds to start on this host"),
        How::Failed => format!("{shell} did not say its variables on this host"),
        How::TakenUp => "The session that went on here could not be taken up, and was begun again".to_string(),
    };
    let then = match how {
        How::TakenUp => "Close this window and open the folder again to have the PATH of your terminal.",
        _ => {
            "Look at what the files it reads at its start do without a terminal (~/.bashrc, ~/.profile, ~/.zshrc), then \
             close this window and open the folder again."
        }
    };
    Some(format!(
        "{why}: the agent, tasks and language servers have the short PATH that ssh gives, and may not find programs \
         that your terminal finds. {then}"
    ))
}

/// The person's login shell on this host.
fn shell() -> Option<std::path::PathBuf> {
    std::env::var_os("SHELL").filter(|s| !s.is_empty()).map(Into::into)
}

#[cfg(unix)]
mod unix {
    use std::ffi::{OsStr, OsString};
    use std::io::Read;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::os::unix::process::CommandExt;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use super::{ASKING, CHILD, HERE, How, LOGIN_ENV, MOST, MOST_SAID, taken};

    type Vars = Vec<(OsString, OsString)>;

    pub fn before_the_driver(session: Option<&str>) {
        let own = super::of_process(std::process::id());
        // Started anew already.
        if ca_settings::Env::from_process().get(LOGIN_ENV) == Some(own.as_str()) {
            let _ = HERE.set(How::Asked);
            return;
        }
        // Not by ssh: a stand-in for it, or this computer. Its variables are those it was to have.
        if !std::env::vars_os().any(|(k, _)| k == "SSH_CONNECTION" || k == "SSH_CLIENT") {
            return;
        }
        let (Some(shell), Some(program)) = (super::shell(), crate::own::started()) else { return };
        let how = if session.is_some_and(|s| goes_on(&crate::app::paths().data, s)) {
            How::TakenUp
        } else {
            match ask(&shell, &program, MOST) {
                Ok(vars) => {
                    let mut args = std::env::args_os();
                    let mut anew = Command::new(&program);
                    anew.arg0(args.next().unwrap_or_else(|| program.clone().into()));
                    // The same process, with other variables: nothing that knows it by its number is misled. It comes
                    // back only where it did not work, and is then what it was.
                    let e = anew.args(args).envs(vars).env(LOGIN_ENV, own).exec();
                    eprintln!("code-arena could not be started anew with the login shell's variables: {e}");
                    How::Failed
                }
                Err(how) => how,
            }
        };
        let _ = HERE.set(how);
    }

    /// Whether a driver that has `session` is there and answers: this process is then to carry a link to it.
    fn goes_on(data: &Path, session: &str) -> bool {
        let Some(pid) = crate::remote_face::holder(data, session) else { return false };
        let socket = data.join("drivers").join(format!("{pid}.sock"));
        std::os::unix::net::UnixStream::connect(socket).is_ok()
    }

    /// A word of the command line as every shell reads it, those that are no `sh` too.
    fn quoted(path: &Path) -> Option<OsString> {
        let b = path.as_os_str().as_bytes();
        // What is not plain inside single quotes is read otherwise by one shell or another.
        if b.iter().any(|c| matches!(c, b'\'' | b'\\' | b'!' | b'\n')) {
            return None;
        }
        Some(OsString::from_vec([b"'", b, b"'"].concat()))
    }

    /// The variables `shell` has once it has read its files, as `program` says them; `most`: how long it may take.
    pub(super) fn ask(shell: &Path, program: &Path, most: Duration) -> Result<Vars, How> {
        let end = Instant::now() + most;
        // The person's files know nothing of it: what they print does not look like it.
        let mark = format!("ca-{}-{:x}", std::process::id(), now());
        let mut line = OsString::from("exec ");
        line.push(quoted(program).ok_or(How::Failed)?);
        line.push(format!(" {CHILD} {mark}"));
        let mut c = Command::new(shell);
        // As a terminal's shell: a login's files and an interactive shell's. Csh takes `-l` alone, or not at all.
        let csh = shell.file_name().is_some_and(|n| n.as_bytes().ends_with(b"csh"));
        c.args(if csh { &["-i", "-c"][..] } else { &["-i", "-l", "-c"] }).arg(line).env(LOGIN_ENV, ASKING);
        // Away from the terminal too, where there is one: a shell in its background would be stopped as it asks for it.
        ca_pty::new_session(&mut c);
        c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = c.spawn().map_err(|_| How::Failed)?;
        let mut out = child.stdout.take().ok_or(How::Failed)?;
        let (tell, told) = std::sync::mpsc::channel();
        // Read by a thread of its own, to the second mark and not to the end: what a file of the person's left running
        // may hold the pipe for ever. The thread goes when this program is started anew, or with the pipe.
        std::thread::spawn(move || {
            let mut all = Vec::new();
            let mut some = [0u8; 16 * 1024];
            let last = last_of(mark.as_bytes());
            let read = loop {
                // Where the last mark may begin that ends in what comes now: what was looked at is not again.
                let new = all.len().saturating_sub(last.len());
                match out.read(&mut some) {
                    Ok(0) | Err(_) => break None,
                    Ok(n) => all.extend_from_slice(&some[..n]),
                }
                if find(&all[new..], &last).is_some() {
                    break between(&all, mark.as_bytes());
                }
                if all.len() > MOST_SAID {
                    break None;
                }
            };
            let _ = tell.send(read);
        });
        let got = match told.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok(Some(v)) => Ok(v),
            Ok(None) => Err(How::Failed),
            Err(_) => Err(How::Slow),
        };
        // It has ended, or it is ended: started anew, this program would have it as a child it knows nothing of.
        while got.is_ok() && Instant::now() < end && matches!(child.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(1));
        }
        if !matches!(child.try_wait(), Ok(Some(_))) {
            ca_pty::contain::kill_group(child.id());
            let _ = child.kill();
            let _ = child.wait();
            // Its group is killed, not yet gone: what the shell started is other processes of its own, which the
            // kernel ends after this returns. Ended here means ended, so that nothing of it is left running on.
            let by = Instant::now() + Duration::from_secs(2);
            while ca_pty::contain::group_runs(child.id()) && Instant::now() < by {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        got
    }

    fn now() -> u128 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())
    }

    fn find(of: &[u8], what: &[u8]) -> Option<usize> {
        of.windows(what.len()).position(|w| w == what)
    }

    /// The last mark, with the end of the variable before it, or of the first mark where there is none.
    fn last_of(mark: &[u8]) -> Vec<u8> {
        [b"\0", mark, b"\n"].concat()
    }

    /// The variables to take between the first mark and the last; none while they are not both there.
    pub(super) fn between(said: &[u8], mark: &[u8]) -> Option<Vars> {
        let first = [mark, b"\0"].concat();
        // The first mark's own end is the last one's beginning where nothing is between them.
        let rest = &said[find(said, &first)? + mark.len()..];
        let rest = &rest[..find(rest, &last_of(mark))?];
        let var = |v: &[u8]| {
            // A name is not empty: Bash's exported functions have a `=` in neither part of theirs.
            let at = v.iter().position(|b| *b == b'=')?;
            let (name, value) = (&v[..at], &v[at + 1..]);
            taken(name).then(|| (OsStr::from_bytes(name).to_owned(), OsStr::from_bytes(value).to_owned()))
        };
        Some(rest.split(|b| *b == 0).filter_map(var).collect())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use super::unix::{ask, between};
    use super::*;

    /// A program in `dir`.
    fn script(dir: &Path, name: &str, text: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let file = dir.join(name);
        std::fs::write(&file, text).expect("written");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).expect("made a program");
        file
    }

    /// What [`child`] does, in `sh`: these tests' own program has another command line.
    const SAYS: &str = "#!/bin/sh\nprintf '%s\\0' \"$2\"; env -0; printf '%s\\n' \"$2\"\n";

    fn value(vars: &[(OsString, OsString)], name: &str) -> Option<String> {
        vars.iter().find(|(k, _)| k == name).map(|(_, v)| v.to_string_lossy().into_owned())
    }

    #[test]
    fn the_variables_come_whole_through_what_a_persons_files_print() {
        let vars =
            [("A", "1"), ("LINES_IN_IT", "one\ntwo=2\n"), ("EMPTY", ""), ("SSH_AUTH_SOCK", "/x"), ("PATH", "/a:/b")];
        let said = said_of(vars.iter().map(|(k, v)| (k.into(), v.into())), b"ca-1-2");
        let mut all = b"Welcome!\nca-1- PATH=/wrong\n".to_vec();
        for cut in 0..said.len() {
            assert_eq!(between(&[&all[..], &said[..cut]].concat(), b"ca-1-2"), None, "not all is there at {cut}");
        }
        all.extend(said);
        all.extend(b"and more, by what they left running");
        let got = between(&all, b"ca-1-2").expect("all there");
        assert_eq!(got.len(), 4, "{got:?}");
        assert_eq!(value(&got, "LINES_IN_IT").as_deref(), Some("one\ntwo=2\n"));
        assert_eq!(value(&got, "EMPTY").as_deref(), Some(""));
        assert_eq!(value(&got, "PATH").as_deref(), Some("/a:/b"));
        assert_eq!(between(&said_of(std::iter::empty(), b"m"), b"m"), Some(vec![]), "a shell with none");
    }

    #[test]
    fn what_belongs_to_one_connection_or_one_shell_is_not_taken() {
        for no in ["SSH_CONNECTION", "SSH_AUTH_SOCK", "TERM", "PWD", "OLDPWD", "SHLVL", "_", "", LOGIN_ENV] {
            assert!(!taken(no.as_bytes()), "{no}");
        }
        for yes in ["PATH", "LANG", "TERM_PROGRAM", "CARGO_HOME", "BASH_FUNC_module%%"] {
            assert!(taken(yes.as_bytes()), "{yes}");
        }
    }

    #[test]
    fn what_one_driver_started_is_not_taken_for_anothers() {
        let (one, other) = (of_process(12), of_process(123));
        assert!(!other.starts_with(&one) && !one.starts_with(&other), "{one} {other}");
        assert_ne!(one, ASKING);
    }

    #[test]
    fn a_shell_is_asked_as_a_terminals_is_and_its_words_go_nowhere_else() {
        let dir = tempfile::tempdir().expect("dir");
        let program = script(dir.path(), "says it's not", SAYS);
        // A quote is read one way by one shell and another by the next: not tried.
        assert_eq!(ask(Path::new("/bin/sh"), &program, MOST), Err(How::Failed));
        let program = script(dir.path(), "says so", SAYS);
        // The shell writes down how it was started, prints as people's files do, and leaves something running that
        // holds its output open.
        let shell = script(
            dir.path(),
            "shell",
            &format!(
                "#!/bin/sh\necho \"$1 $2 $3|$CODE_ARENA_LOGIN_ENV\" > {0}/how\necho hello\necho hello >&2\nsleep 20 &\n\
                 echo $! > {0}/left\nPATH=/of/the/bashrc:$PATH TERM=x NEW='a b' exec /bin/sh -c \"$4\"\n",
                dir.path().display()
            ),
        );
        let began = Instant::now();
        let got = ask(&shell, &program, MOST).expect("answered");
        assert!(began.elapsed() < MOST, "the program left running is not waited for");
        assert!(value(&got, "PATH").expect("a PATH").starts_with("/of/the/bashrc:"), "{got:?}");
        assert_eq!(value(&got, "NEW").as_deref(), Some("a b"));
        assert_eq!((value(&got, "TERM"), value(&got, LOGIN_ENV)), (None, None));
        assert_eq!(std::fs::read_to_string(dir.path().join("how")).expect("how"), "-i -l -c|asking\n");
        // What the person's files start is theirs, and is not ended.
        let left = std::fs::read_to_string(dir.path().join("left")).expect("left").trim().parse().expect("a number");
        let there = nix::sys::signal::kill(nix::unistd::Pid::from_raw(left), None);
        assert_eq!(there, Ok(()), "it runs");
        ca_pty::contain::kill_one(left.unsigned_abs());
    }

    #[test]
    fn a_shell_that_hangs_costs_its_time_and_one_that_ends_costs_nothing() {
        let dir = tempfile::tempdir().expect("dir");
        let program = script(dir.path(), "says", SAYS);
        let pid = dir.path().join("pid");
        let hangs = script(dir.path(), "hangs", &format!("#!/bin/sh\necho $$ > {}\nsleep 60\n", pid.display()));
        let began = Instant::now();
        assert_eq!(ask(&hangs, &program, Duration::from_millis(700)), Err(How::Slow));
        let took = began.elapsed();
        assert!(took >= Duration::from_millis(700) && took < Duration::from_secs(4), "{took:?}");
        let pid = std::fs::read_to_string(pid).expect("it ran").trim().parse().expect("a number");
        assert!(!ca_pty::contain::group_runs(pid), "it is ended, with what it waited for");
        for (name, text) in [("ends", "#!/bin/sh\nexit 3\n"), ("other", "#!/bin/sh\nexec cat\n")] {
            let began = Instant::now();
            assert_eq!(ask(&script(dir.path(), name, text), &program, MOST), Err(How::Failed), "{name}");
            assert!(began.elapsed() < Duration::from_secs(4), "{name}");
        }
        assert_eq!(ask(&dir.path().join("none"), &program, MOST), Err(How::Failed));
    }

    #[test]
    fn a_shell_that_says_without_end_is_not_read_without_end() {
        let dir = tempfile::tempdir().expect("dir");
        let shell = script(dir.path(), "yes", "#!/bin/sh\nexec yes\n");
        assert_eq!(ask(&shell, Path::new("/bin/true"), Duration::from_secs(60)), Err(How::Failed));
    }

    #[test]
    fn the_window_is_told_only_where_the_variables_are_not_there() {
        assert_eq!(words_of(How::Asked, "/bin/bash"), None);
        let slow = words_of(How::Slow, "/bin/bash").expect("said");
        assert!(slow.starts_with("/bin/bash took longer than 5 seconds") && slow.contains("short PATH"), "{slow}");
    }
}
