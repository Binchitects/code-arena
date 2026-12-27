//! A program on a pseudo-terminal: its output read as it comes, what is typed written to it, its size changed, and it
//! stopped when the terminal is closed: openpty on Unix, the pseudo console (ConPTY) on Windows ([`conpty`]). And
//! the little Windows asks of a program that has no console: [`message_box`]. And a program held to limits and
//! stopped whole ([`contain`]), for `run_code`'s safe mode. And a Windows process's standard input and output taken
//! for a protocol ([`take_stdio`]). And, on macOS and Windows, whether a process runs and since when (`process`). And
//! this computer's own addresses ([`addresses`]).
//!
//! The only `unsafe` in Code Arena is here, each with why: the child's new session and controlling terminal (between
//! fork and exec, where only such calls are safe), the terminal's size, a contained program's limits, this
//! computer's addresses, and Windows' calls.

use std::io::{Read, Write};
use std::path::Path;

pub mod addresses;
mod conpty;
pub mod contain;
#[cfg(any(windows, target_os = "macos"))]
pub mod process;
mod stdio_guard;
pub mod tray;

#[cfg(windows)]
pub use stdio_guard::take_stdio;
pub use stdio_guard::{keep_socket, keep_stdio};

/// A program running on a pseudo-terminal.
pub struct Pty {
    #[cfg(unix)]
    master: std::fs::File,
    #[cfg(unix)]
    child: std::process::Child,
    #[cfg(windows)]
    con: conpty::Conpty,
}

impl Pty {
    /// Runs `program` (with `args`) in `cwd` on a terminal of `cols` × `rows`, `env` added to its environment.
    pub fn spawn(
        program: &Path,
        args: &[String],
        cwd: &Path,
        env: &[(String, String)],
        cols: u16,
        rows: u16,
    ) -> std::io::Result<Pty> {
        Pty::spawn_without(program, args, cwd, env, &[], cols, rows)
    }

    /// As [`Pty::spawn`], the variables named in `without` taken out of what it inherits (a key the program is not
    /// to see).
    #[cfg(unix)]
    pub fn spawn_without(
        program: &Path,
        args: &[String],
        cwd: &Path,
        env: &[(String, String)],
        without: &[&str],
        cols: u16,
        rows: u16,
    ) -> std::io::Result<Pty> {
        use std::os::unix::process::CommandExt;
        let size = nix::pty::Winsize { ws_row: rows.max(1), ws_col: cols.max(1), ws_xpixel: 0, ws_ypixel: 0 };
        let pair = nix::pty::openpty(Some(&size), None).map_err(std::io::Error::from)?;
        // Closed in every program started from here on, this terminal's own with them: a shell that holds the other end
        // of its terminal is never hung up, and went on when the program that had opened it was ended by a signal.
        for end in [&pair.master, &pair.slave] {
            use nix::fcntl::{FcntlArg, FdFlag, fcntl};
            fcntl(end, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC)).map_err(std::io::Error::from)?;
        }
        let slave = std::fs::File::from(pair.slave);
        let mut cmd = std::process::Command::new(program);
        for name in without {
            cmd.env_remove(name);
        }
        cmd.args(args)
            .current_dir(cwd)
            .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .stdin(slave.try_clone()?)
            .stdout(slave.try_clone()?)
            .stderr(slave);
        // SAFETY: between fork and exec only async-signal-safe calls may run; setsid and ioctl are. The child leaves
        // this process's session and takes the terminal on its stdin (fd 0) as its controlling one, so Ctrl+C and job
        // control reach the programs run in it.
        #[allow(unsafe_code)]
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = cmd.spawn()?;
        Ok(Pty { master: std::fs::File::from(pair.master), child })
    }

    #[cfg(windows)]
    pub fn spawn_without(
        program: &Path,
        args: &[String],
        cwd: &Path,
        env: &[(String, String)],
        without: &[&str],
        cols: u16,
        rows: u16,
    ) -> std::io::Result<Pty> {
        Ok(Pty { con: conpty::Conpty::spawn(program, args, cwd, env, without, cols, rows)? })
    }

    /// Where its output is read from (blocking reads; the end of it when the program ends).
    pub fn reader(&self) -> std::io::Result<Box<dyn Read + Send>> {
        #[cfg(unix)]
        return Ok(Box::new(self.master.try_clone()?));
        #[cfg(windows)]
        return Ok(Box::new(self.con.reader()?));
    }

    /// Where what is typed is written.
    pub fn writer(&self) -> std::io::Result<Box<dyn Write + Send>> {
        #[cfg(unix)]
        return Ok(Box::new(self.master.try_clone()?));
        #[cfg(windows)]
        return Ok(Box::new(self.con.writer()?));
    }

    /// The terminal's new size; the program is told (SIGWINCH on Unix).
    pub fn resize(&self, cols: u16, rows: u16) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let size = libc::winsize { ws_row: rows.max(1), ws_col: cols.max(1), ws_xpixel: 0, ws_ypixel: 0 };
            // SAFETY: TIOCSWINSZ reads one winsize from the pointer given, which lives for the call.
            #[allow(unsafe_code)]
            let r = unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ as _, &size) };
            if r == -1 {
                return Err(std::io::Error::last_os_error());
            }
        }
        #[cfg(windows)]
        self.con.resize(cols, rows)?;
        Ok(())
    }

    /// Its exit code, once it has ended (`None` while it runs, or ended by a signal).
    pub fn ended(&mut self) -> Option<Option<i32>> {
        #[cfg(unix)]
        return self.child.try_wait().ok().flatten().map(|s| s.code());
        #[cfg(windows)]
        return self.con.ended();
    }

    /// Stops it (its whole session: what it started too).
    pub fn stop(&mut self) {
        #[cfg(unix)]
        {
            let pid = nix::unistd::Pid::from_raw(-(self.child.id() as i32));
            let _ = nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGHUP);
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        #[cfg(windows)]
        self.con.stop();
    }
}

/// A message in a box of the system's own, for a program with no console to say why it stopped (Windows); elsewhere
/// it is written to stderr.
pub fn message_box(title: &str, text: &str) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (text, title) = (wide(text), wide(title));
        // SAFETY: both strings are NUL-ended and live for the call; no owner window.
        #[allow(unsafe_code)]
        unsafe {
            MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR);
        }
    }
    #[cfg(not(windows))]
    eprintln!("{title}: {text}");
}

/// The bytes this process may still write on the disk `path` is on; none where the system does not say.
pub fn free_room(path: &std::path::Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let name = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: statvfs is a plain structure, all zeroes a valid one; the name is NUL-ended and both live for the call.
        #[allow(unsafe_code)]
        let said = unsafe {
            let mut said: libc::statvfs = std::mem::zeroed();
            (libc::statvfs(name.as_ptr(), &mut said) == 0).then_some(said)
        }?;
        // Their types differ by system.
        #[allow(clippy::unnecessary_cast)]
        Some((said.f_bavail as u64).saturating_mul(said.f_frsize as u64))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut free = 0u64;
        // SAFETY: the name is NUL-ended, and it and the number live for the call; the other two answers are not asked.
        #[allow(unsafe_code)]
        let said = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                name.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (said != 0).then_some(free)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        None
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        if self.ended().is_none() {
            self.stop();
        }
    }
}

/// Keeps a program started by `cmd`, and all it starts, from gaining rights by what it runs (Linux's
/// `no_new_privs`): a setuid `sudo`, `su`, `doas` or `pkexec`, or a program with file capabilities, runs with the
/// person's rights alone, however the command line names it. Elsewhere it does nothing. It cannot be undone.
pub fn no_new_privs(cmd: &mut std::process::Command) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: between fork and exec only async-signal-safe calls may run; prctl is a plain system call, and the
        // closure allocates nothing.
        #[allow(unsafe_code)]
        unsafe {
            cmd.pre_exec(|| {
                if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == -1 {
                    Err(std::io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = cmd;
}

/// Starts a program started by `cmd` in a session of its own, with no controlling terminal (Unix; elsewhere it does
/// nothing): it leads its own process group too, so it must not be given one (`process_group`, which would make
/// this fail).
pub fn new_session(cmd: &mut std::process::Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: between fork and exec only async-signal-safe calls may run; setsid is one, and nothing is allocated.
        #[allow(unsafe_code)]
        unsafe {
            cmd.pre_exec(|| if libc::setsid() == -1 { Err(std::io::Error::last_os_error()) } else { Ok(()) });
        }
    }
    #[cfg(not(unix))]
    let _ = cmd;
}

/// Makes a program started by `cmd` end when the thread that starts it does, with this process however it ends (a
/// kill, a panic that aborts, a closed terminal), on Linux; elsewhere it does nothing. For a program in a process
/// group of its own, which no signal to this one's group reaches (the agent's browser). The thread that starts it
/// must live as long as it is to run: a thread kept for the program's life, not a runtime's worker (which may retire).
pub fn end_with_parent(cmd: &mut std::process::Command) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        let parent = std::process::id();
        // SAFETY: between fork and exec only async-signal-safe calls may run; prctl, getppid and raise are. Asked to
        // be killed when its parent goes, the child then looks whether it went already (before the prctl), and ends
        // itself if so.
        #[allow(unsafe_code)]
        unsafe {
            cmd.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                if u32::try_from(libc::getppid()).ok() != Some(parent) {
                    libc::raise(libc::SIGKILL);
                }
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = cmd;
}

/// Gives a program started by `cmd` these two of this process's descriptors as its 3 and 4 (where Chrome's
/// `--remote-debugging-pipe` reads its commands and writes its answers). They must stay open until it is started;
/// the caller's own are its to close then.
#[cfg(unix)]
pub fn fds_3_and_4(cmd: &mut std::process::Command, three: std::os::fd::RawFd, four: std::os::fd::RawFd) {
    use std::os::unix::process::CommandExt;
    // SAFETY: between fork and exec only async-signal-safe calls may run; fcntl, dup2 and close are. Both are copied
    // above 4 first, so that neither is written over by the other's dup2 when one of them is 3 or 4 already; dup2
    // leaves 3 and 4 open across exec (it clears close-on-exec), and the copies are closed.
    #[allow(unsafe_code)]
    unsafe {
        cmd.pre_exec(move || {
            let a = libc::fcntl(three, libc::F_DUPFD, 5);
            if a < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let b = libc::fcntl(four, libc::F_DUPFD, 5);
            if b < 0 || libc::dup2(a, 3) < 0 || libc::dup2(b, 4) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            libc::close(a);
            libc::close(b);
            Ok(())
        });
    }
}

/// Bytes as text without cutting a character in two: what does not end a character yet is kept for the next read.
pub fn utf8_text(carry: &mut Vec<u8>, bytes: &[u8]) -> String {
    carry.extend_from_slice(bytes);
    let mut out = String::new();
    loop {
        match std::str::from_utf8(carry) {
            Ok(s) => {
                out.push_str(s);
                carry.clear();
                return out;
            }
            Err(e) => {
                let good = e.valid_up_to();
                out.push_str(std::str::from_utf8(&carry[..good]).unwrap_or_default());
                match e.error_len() {
                    // The end is the start of a character: kept.
                    None => {
                        carry.drain(..good);
                        return out;
                    }
                    // Not UTF-8: shown as the replacement character.
                    Some(n) => {
                        out.push('\u{fffd}');
                        carry.drain(..good + n);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_program_reads_and_writes_the_pipes_given_as_its_3_and_4() {
        use std::os::fd::AsRawFd;
        let (from_us, to_it) = std::io::pipe().expect("pipe");
        let (from_it, to_us) = std::io::pipe().expect("pipe");
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.args(["-c", "read line <&3; printf 'got %s' \"$line\" >&4"]);
        fds_3_and_4(&mut cmd, from_us.as_raw_fd(), to_us.as_raw_fd());
        let mut child = cmd.spawn().expect("sh");
        // Its ends are its own now: with ours closed, its end of the answer is the only writer.
        drop((from_us, to_us));
        let mut to_it = to_it;
        to_it.write_all(b"hello\n").expect("write");
        drop(to_it);
        let mut said = String::new();
        let mut from_it = from_it;
        from_it.read_to_string(&mut said).expect("read");
        assert_eq!(said, "got hello");
        assert!(child.wait().expect("wait").success());
    }

    #[test]
    fn a_character_cut_between_reads_is_kept_whole() {
        let mut carry = Vec::new();
        let bytes = "héllo ✓".as_bytes();
        let (a, b) = bytes.split_at(2);
        assert_eq!(utf8_text(&mut carry, a), "h");
        assert_eq!(utf8_text(&mut carry, b), "éllo ✓");
        assert!(carry.is_empty());
        assert_eq!(utf8_text(&mut carry, &[0xff, b'x']), "\u{fffd}x");
    }

    #[cfg(unix)]
    #[test]
    fn a_shell_runs_on_its_terminal_at_its_size() {
        let d = tempfile::tempdir().expect("temp");
        let mut p =
            Pty::spawn(Path::new("/bin/sh"), &[], d.path(), &[("PS1".into(), "$ ".into())], 100, 30).expect("spawn");
        let mut w = p.writer().expect("writer");
        let mut r = p.reader().expect("reader");
        w.write_all(b"tty >/dev/null && echo is-a-tty; stty size; exit 3\n").expect("write");
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = r.read(&mut buf) {
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
        }
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("is-a-tty"), "{text}");
        assert!(text.contains("30 100"), "{text}");
        p.stop();
    }

    /// What a signal that ends the app does to its terminals: nothing of ours runs then, and the system closes our end.
    #[cfg(unix)]
    #[test]
    fn a_program_ends_with_the_other_end_of_its_terminal_also_when_nobody_stops_it() {
        let d = tempfile::tempdir().expect("temp");
        let mut p = Pty::spawn(Path::new("sleep"), &["86400".into()], d.path(), &[], 80, 24).expect("spawn");
        assert_eq!(p.child.try_wait().expect("asked"), None);
        p.master = std::fs::File::open("/dev/null").expect("no terminal");
        // The day it sleeps is no way out of here; the wait is for its end, however slow the machine is.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
        let how = loop {
            if let Some(how) = p.child.try_wait().expect("asked") {
                break how;
            }
            assert!(std::time::Instant::now() < until, "it goes on with no terminal");
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(how.signal(), Some(libc::SIGHUP));
    }

    #[cfg(unix)]
    #[test]
    fn a_variable_taken_out_is_not_inherited() {
        let d = tempfile::tempdir().expect("temp");
        let mut p = Pty::spawn_without(Path::new("/bin/sh"), &[], d.path(), &[], &["HOME"], 80, 24).expect("spawn");
        let mut w = p.writer().expect("writer");
        let mut r = p.reader().expect("reader");
        w.write_all(b"echo \"[${HOME-taken}]\"; exit\n").expect("write");
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = r.read(&mut buf) {
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
        }
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("[taken]"), "{text}");
        p.stop();
    }
}
