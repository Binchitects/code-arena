//! A program held to limits, and stopped whole: what `run_code`'s safe mode runs its interpreter with.
//!
//! On Unix the limits are the system's resource limits (`setrlimit`), set in the child between fork and exec so
//! that they hold from its first instruction and its children inherit them; the hard limit equals the soft one,
//! so the program cannot raise them again. On Windows they are a Job Object's: the memory of the whole job, its
//! processes' CPU time, how many may run at once, and every one of them ended when the job is closed.

/// What a contained program may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Its address space, in bytes (Linux; macOS does not hold a program to it, Windows counts the job's memory).
    pub memory: u64,
    /// The CPU time of each of its processes, in seconds (on Windows, of the whole job).
    pub cpu_seconds: u64,
    /// The largest file it may write, in bytes (not on Windows).
    pub file_size: u64,
    /// The processes it may run at once.
    pub processes: u64,
    /// The files it may hold open at once (not on Windows).
    pub open_files: u64,
}

impl Default for Limits {
    /// 1 GiB of address space, 120 s of CPU, files of 100 MiB, 64 processes and 256 open files.
    fn default() -> Self {
        Limits {
            memory: 1024 * 1024 * 1024,
            cpu_seconds: 120,
            file_size: 100 * 1024 * 1024,
            processes: 64,
            open_files: 256,
        }
    }
}

/// Holds the program `cmd` starts to `limits` (no core files either). `processes` is the limit on processes to set
/// here, `None` to leave it to the program: on Linux it counts every process the person runs (outside a user
/// namespace), so bubblewrap's sandbox sets it inside its own namespace instead (the runner does).
#[cfg(unix)]
pub fn limit(cmd: &mut std::process::Command, limits: &Limits, processes: Option<u64>) {
    use std::os::unix::process::CommandExt;
    // Each limit no higher than the hard one the program would have: a person's own lower limit holds, and the
    // program starts (raising a hard limit is refused). Read here, so the child only sets them.
    let hard = |resource| {
        let mut r = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: getrlimit writes only the rlimit it is given, which lives for the call.
        #[allow(unsafe_code)]
        let read = unsafe { libc::getrlimit(resource, &mut r) } == 0;
        if read { r.rlim_max } else { libc::RLIM_INFINITY }
    };
    let l = Limits {
        memory: limits.memory.min(hard(libc::RLIMIT_AS)),
        cpu_seconds: limits.cpu_seconds.min(hard(libc::RLIMIT_CPU)),
        file_size: limits.file_size.min(hard(libc::RLIMIT_FSIZE)),
        processes: limits.processes,
        open_files: limits.open_files.min(hard(libc::RLIMIT_NOFILE)),
    };
    let processes = processes.map(|n| n.min(hard(libc::RLIMIT_NPROC)));
    // SAFETY: between fork and exec only async-signal-safe calls may run; setrlimit is a plain system call, and the
    // closure allocates nothing (its values are copied in).
    #[allow(unsafe_code)]
    unsafe {
        cmd.pre_exec(move || {
            let set = |resource, value: u64| {
                let r = libc::rlimit { rlim_cur: value as libc::rlim_t, rlim_max: value as libc::rlim_t };
                if libc::setrlimit(resource, &r) == -1 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
            };
            // macOS refuses an address-space limit below what is mapped already; it does not hold a program to it
            // anyway, so a refusal there is not an error.
            let memory = set(libc::RLIMIT_AS, l.memory);
            if cfg!(not(target_os = "macos")) {
                memory?;
            }
            set(libc::RLIMIT_CPU, l.cpu_seconds)?;
            set(libc::RLIMIT_FSIZE, l.file_size)?;
            set(libc::RLIMIT_NOFILE, l.open_files)?;
            set(libc::RLIMIT_CORE, 0)?;
            if let Some(n) = processes {
                set(libc::RLIMIT_NPROC, n)?;
            }
            Ok(())
        });
    }
}

/// Keeps `file` open in the program `cmd` starts, at the descriptor it has here (what this process opens is closed
/// when a program starts otherwise): how a program is handed a file by its number (bubblewrap's `--seccomp`). The
/// file is held for as long as `cmd` is.
#[cfg(unix)]
pub fn keep_open(cmd: &mut std::process::Command, file: std::fs::File) {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    // SAFETY: between fork and exec only async-signal-safe calls may run; fcntl is a plain system call on a
    // descriptor the closure's own file holds open, and nothing is allocated.
    #[allow(unsafe_code)]
    unsafe {
        cmd.pre_exec(move || {
            if libc::fcntl(file.as_raw_fd(), libc::F_SETFD, 0) == -1 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
}

/// How many processes this person runs now: macOS counts a process limit over all of them, so a program's own is
/// this and its own allowance together. `None` when it cannot be told.
#[cfg(target_os = "macos")]
pub fn processes_now() -> Option<u64> {
    // SAFETY: getuid cannot fail and touches no memory.
    #[allow(unsafe_code)]
    let uid = unsafe { libc::getuid() }.to_string();
    let out = std::process::Command::new("ps").args(["-A", "-o", "uid="]).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).lines().filter(|l| l.trim() == uid).count() as u64)
}

/// Stops a process group whole (the one a program was started as the leader of).
#[cfg(unix)]
pub fn kill_group(pid: u32) {
    if let Ok(pid) = i32::try_from(pid) {
        let _ = nix::sys::signal::killpg(nix::unistd::Pid::from_raw(pid), nix::sys::signal::Signal::SIGKILL);
    }
}

/// Whether anything of a process group still runs (asked, nothing is signalled). One that ended and that nobody has
/// taken note of yet (a container without an init) does not, where the system says so (Linux).
#[cfg(unix)]
pub fn group_runs(pid: u32) -> bool {
    let there =
        i32::try_from(pid).is_ok_and(|pid| nix::sys::signal::killpg(nix::unistd::Pid::from_raw(pid), None).is_ok());
    #[cfg(target_os = "linux")]
    if there && let Ok(all) = std::fs::read_dir("/proc") {
        // After the name, which may hold anything but ends at the last `)`: the state, the parent, the group.
        return all.flatten().filter_map(|e| std::fs::read_to_string(e.path().join("stat")).ok()).any(|s| {
            let mut f = s.rsplit(')').next().unwrap_or_default().split_whitespace();
            let state = f.next();
            f.nth(1).and_then(|g| g.parse().ok()) == Some(pid) && !matches!(state, Some("Z" | "X"))
        });
    }
    there
}

/// Ends one process.
#[cfg(unix)]
pub fn kill_one(pid: u32) {
    if let Ok(pid) = i32::try_from(pid) {
        let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), nix::sys::signal::Signal::SIGKILL);
    }
}

/// The processes that were started with a variable that begins with `mark` (`NAME=VALUE`): what a program started,
/// also what left its process group and its parent. Only Linux says it of another process; none elsewhere, nor one that
/// was started with other variables.
#[cfg(unix)]
pub fn started_with(mark: &str) -> Vec<u32> {
    #[cfg(target_os = "linux")]
    if let Ok(all) = std::fs::read_dir("/proc") {
        let own = std::process::id();
        return all
            .flatten()
            .filter_map(|e| {
                let pid: u32 = e.file_name().to_str()?.parse().ok().filter(|p| *p != own)?;
                // One that ended and waits to be taken note of has none.
                let vars = std::fs::read(e.path().join("environ")).ok()?;
                vars.split(|b| *b == 0).any(|v| v.starts_with(mark.as_bytes())).then_some(pid)
            })
            .collect();
    }
    let _ = mark;
    vec![]
}

/// The processes `pid` started and those they did, however deep, as they are now: told before it is ended, since what
/// it leaves is nobody's after. For where [`started_with`] cannot tell (macOS).
#[cfg(unix)]
pub fn descendants(pid: u32) -> Vec<u32> {
    let said = std::process::Command::new("ps").args(["-A", "-o", "pid=,ppid="]).output();
    said.map_or(vec![], |o| below(&String::from_utf8_lossy(&o.stdout), pid))
}

/// What is below `pid` in lines of a process and its parent.
#[cfg(unix)]
fn below(ps: &str, pid: u32) -> Vec<u32> {
    let pairs: Vec<(u32, u32)> = ps
        .lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace().map(|w| w.parse().ok());
            Some((w.next()??, w.next()??))
        })
        .collect();
    let mut out = vec![pid];
    let mut at = 0;
    while let Some(parent) = out.get(at).copied() {
        at += 1;
        for (p, _) in pairs.iter().filter(|(_, up)| *up == parent) {
            if !out.contains(p) {
                out.push(*p);
            }
        }
    }
    out.remove(0);
    out
}

/// Takes `f`'s exclusive lock without waiting: whether it was free. The lock is held while the file is open, and
/// goes with this process however it ends (a session's safe-run folder is told left behind by it).
#[cfg(unix)]
pub fn try_lock(f: &std::fs::File) -> bool {
    use std::os::fd::AsRawFd;
    // SAFETY: flock takes a descriptor `f` owns for the call, and touches no memory.
    #[allow(unsafe_code)]
    let r = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    r == 0
}

/// How many steps [`clear`] takes at most (an entry removed, a folder gone into or come back from): a process still
/// ending that makes entries as fast as they go cannot hold it for ever.
#[cfg(unix)]
const CLEAR_STEPS: u64 = 1 << 24;

/// Removes what is in `dir`, and `dir` itself where `itself` is set, however deep, where a contained program took
/// the permissions of the folders in it away: each is given back to its owner (`0700`) before it is listed. `dir`
/// is named by its path, its last part not a link (what holds it is the caller's, out of the program's reach); each
/// folder in it is reached from the one holding it by a descriptor, and no link is followed at any step, so a
/// program still running that puts a link in a folder's place never sends the walk out of `dir`. Only the folder the
/// walk is in is held open: it goes back up by `..`, and only to the very folder it came from. Whether all of it is
/// gone (a `dir` not there is): not where an entry could not be removed, a folder moved under the walk, or a program
/// still ending kept making entries past [`CLEAR_STEPS`].
#[cfg(unix)]
pub fn clear(dir: &std::path::Path, itself: bool) -> bool {
    use nix::dir::{Dir, Type};
    use nix::errno::Errno;
    use nix::fcntl::{AT_FDCWD, OFlag};
    use nix::sys::stat::{FchmodatFlags, Mode, fchmodat, fstat};
    use nix::unistd::{UnlinkatFlags, unlinkat};
    const FOLDER: OFlag = OFlag::O_RDONLY.union(OFlag::O_DIRECTORY).union(OFlag::O_NOFOLLOW).union(OFlag::O_CLOEXEC);
    // How many entries are listed at once, the rest found when the folder is listed again.
    const AT_ONCE: usize = 1024;
    let open = |at: &Dir, name: &std::ffi::CStr| {
        let _ = fchmodat(at, name, Mode::S_IRWXU, FchmodatFlags::NoFollowSymlink);
        Dir::openat(at, name, FOLDER, Mode::empty())
    };
    let id = |d: &Dir| fstat(d).ok().map(|s| (s.st_dev, s.st_ino));
    let _ = fchmodat(AT_FDCWD, dir, Mode::S_IRWXU, FchmodatFlags::NoFollowSymlink);
    let mut here = match Dir::open(dir, FOLDER, Mode::empty()) {
        Ok(d) => d,
        Err(Errno::ENOENT) => return true,
        Err(_) => return false,
    };
    // The folders above the one the walk is in, from `dir` down: each the one it went into's name and its own id.
    let mut above: Vec<(std::ffi::CString, Option<(libc::dev_t, libc::ino_t)>)> = Vec::new();
    let mut steps = CLEAR_STEPS;
    loop {
        let mut names = Vec::new();
        for e in here.iter() {
            let Ok(e) = e else { return false };
            if !matches!(e.file_name().to_bytes(), b"." | b"..") {
                names.push((e.file_name().to_owned(), e.file_type()));
            }
            if names.len() == AT_ONCE {
                break;
            }
        }
        if names.is_empty() {
            // This folder is empty: back to the one holding it, and it goes.
            let Some((name, up_id)) = above.pop() else { break };
            let Ok(up) = Dir::openat(&here, c"..", FOLDER, Mode::empty()) else { return false };
            if up_id.is_none() || id(&up) != up_id {
                return false;
            }
            here = up;
            // Refilled meanwhile (a program still ending): listed again.
            if let Err(e) = unlinkat(&here, name.as_c_str(), UnlinkatFlags::RemoveDir)
                && !matches!(e, Errno::ENOENT | Errno::ENOTEMPTY | Errno::EEXIST)
            {
                return false;
            }
            steps = steps.saturating_sub(1);
            continue;
        }
        let mut into = None;
        for (name, kind) in names {
            steps = match steps.checked_sub(1) {
                Some(s) => s,
                None => return false,
            };
            // A folder's kind may not be told: it is then found by unlink refusing it (macOS says EPERM).
            if kind != Some(Type::Directory) {
                match unlinkat(&here, name.as_c_str(), UnlinkatFlags::NoRemoveDir) {
                    Ok(()) | Err(Errno::ENOENT) => continue,
                    Err(Errno::EISDIR | Errno::EPERM) => {}
                    Err(_) => return false,
                }
            }
            match unlinkat(&here, name.as_c_str(), UnlinkatFlags::RemoveDir) {
                Ok(()) | Err(Errno::ENOENT) => {}
                Err(Errno::ENOTEMPTY | Errno::EEXIST) => {
                    into = Some(name);
                    break;
                }
                Err(_) => return false,
            }
        }
        if let Some(name) = into {
            let Ok(down) = open(&here, name.as_c_str()) else { return false };
            above.push((name, id(&here)));
            here = down;
        }
    }
    drop(here);
    !itself
        || std::fs::remove_dir(dir)
            .or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
            .is_ok()
}

/// Opens a file a contained program named, to read: only a regular file, its last part not a link, and never
/// waiting on what is not a file (a pipe it named would hold the opener until something writes it).
#[cfg(unix)]
pub fn open_named(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW).open(path)?;
    if f.metadata()?.is_file() {
        Ok(f)
    } else {
        Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a regular file"))
    }
}

/// A Windows Job Object holding a program and what it starts (to [`Limits`], or to none): closing it (dropping this)
/// ends them all.
#[cfg(windows)]
pub struct Job(isize);

#[cfg(windows)]
impl Job {
    /// A job with these limits: the whole job's memory, its CPU time, the processes in it at once; every process
    /// in it ended when it is closed.
    pub fn new(limits: &Limits) -> std::io::Result<Job> {
        use windows_sys::Win32::System::JobObjects::*;
        Job::with(|info| {
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_JOB_MEMORY
                | JOB_OBJECT_LIMIT_JOB_TIME
                | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
                | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
                | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
            info.JobMemoryLimit = usize::try_from(limits.memory).unwrap_or(usize::MAX);
            // In 100-nanosecond ticks.
            info.BasicLimitInformation.PerJobUserTimeLimit =
                i64::try_from(limits.cpu_seconds.saturating_mul(10_000_000)).unwrap_or(i64::MAX);
            info.BasicLimitInformation.ActiveProcessLimit = u32::try_from(limits.processes).unwrap_or(u32::MAX);
        })
    }

    /// A job with no limits but one: every process in it ended when it is closed (dropped, or by the system as the
    /// program holding it ends, however it ends).
    pub fn kill_on_close() -> std::io::Result<Job> {
        use windows_sys::Win32::System::JobObjects::JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        Job::with(|info| info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)
    }

    /// A job whose limits `set` writes.
    fn with(
        set: impl FnOnce(&mut windows_sys::Win32::System::JobObjects::JOBOBJECT_EXTENDED_LIMIT_INFORMATION),
    ) -> std::io::Result<Job> {
        use windows_sys::Win32::System::JobObjects::*;
        // SAFETY: the job is made with no name or attributes; the structure handed to it is a local, of the size
        // given; a handle that could not be set up is closed again.
        #[allow(unsafe_code)]
        unsafe {
            let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if h.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let job = Job(h as isize);
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            set(&mut info);
            let ok = SetInformationJobObject(
                h,
                JobObjectExtendedLimitInformation,
                &info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION as *const core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            if ok == 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(job)
        }
    }

    /// Puts the process with this id in the job: what it starts from then on is in it too.
    pub fn assign(&self, pid: u32) -> std::io::Result<()> {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};
        // SAFETY: the process handle is opened for this call alone and closed after it; the job's is this one's own.
        #[allow(unsafe_code)]
        unsafe {
            let p = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
            if p.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let ok = AssignProcessToJobObject(self.0 as _, p);
            let err = std::io::Error::last_os_error();
            CloseHandle(p);
            if ok == 0 { Err(err) } else { Ok(()) }
        }
    }

    /// How many processes are in the job now; `None` when it cannot be told.
    pub fn running(&self) -> Option<u32> {
        use windows_sys::Win32::System::JobObjects::*;
        // SAFETY: the job's handle is this one's own; the structure written to is a local, of the size given.
        #[allow(unsafe_code)]
        unsafe {
            let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
            let ok = QueryInformationJobObject(
                self.0 as _,
                JobObjectBasicAccountingInformation,
                &mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION as *mut core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                std::ptr::null_mut(),
            );
            (ok != 0).then_some(info.ActiveProcesses)
        }
    }

    /// Ends every process in the job now.
    pub fn kill(&self) {
        // SAFETY: the job's handle is this one's own, open until it is dropped.
        #[allow(unsafe_code)]
        unsafe {
            windows_sys::Win32::System::JobObjects::TerminateJobObject(self.0 as _, 1);
        }
    }
}

#[cfg(windows)]
impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the handle is closed once, here; the job's kill-on-close ends what is still in it.
        #[allow(unsafe_code)]
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0 as _);
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// The limits hold in the program started, and it cannot raise them again. The file size is told by writing
    /// past it: `ulimit -f` counts blocks of 512 bytes in one shell and of 1024 in another (macOS's `sh`).
    #[test]
    fn a_limited_program_has_its_limits() {
        let dir = tempfile::tempdir().expect("dir");
        let limits = Limits { file_size: 4096, open_files: 32, ..Limits::default() };
        let mut cmd = std::process::Command::new("sh");
        cmd.current_dir(dir.path()).args([
            "-c",
            "(dd if=/dev/zero of=big bs=1024 count=8) 2>/dev/null; wc -c < big | tr -d ' '; ulimit -n; ulimit -c; \
             ulimit -n 64 2>/dev/null && echo raised || echo held",
        ]);
        limit(&mut cmd, &limits, None);
        let out = cmd.output().expect("sh");
        let text = String::from_utf8_lossy(&out.stdout);
        assert_eq!(text.lines().collect::<Vec<_>>(), ["4096", "32", "0", "held"], "{text}");
    }

    /// What a process started is found by who started whom, and by its variables also once it left its group and its
    /// parent ended.
    #[test]
    fn what_a_program_started_is_found_however_deep() {
        assert_eq!(below("  1 0\n 10 1\n 11 10\n 12 11\nnot a line\n 20 1\n 13 10\n", 10), [11, 13, 12]);
        assert_eq!(below("10 10\n", 10), [] as [u32; 0], "its own parent");
        #[cfg(target_os = "linux")]
        {
            let mark = format!("CONTAIN_TEST={}.", std::process::id());
            let (name, value) = mark.split_once('=').expect("a variable");
            let mut c = std::process::Command::new("sh");
            c.args(["-c", "setsid sleep 60 >/dev/null 2>&1 &"]).env(name, format!("{value}1"));
            assert!(c.status().expect("sh").success());
            let mut found = vec![];
            for _ in 0..200 {
                found = started_with(&mark);
                if !found.is_empty() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            assert!(!found.is_empty(), "its child, whose parent ended");
            for _ in 0..200 {
                started_with(&mark).into_iter().for_each(kill_one);
                if started_with(&mark).is_empty() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            panic!("it still runs");
        }
    }

    /// A file kept open is open in the program started, at its number; another is not.
    #[test]
    fn a_file_kept_open_is_open_in_the_program() {
        use std::os::fd::AsRawFd;
        let (kept, other) = (tempfile::tempfile().expect("file"), tempfile::tempfile().expect("file"));
        let (k, o) = (kept.as_raw_fd(), other.as_raw_fd());
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", &format!("[ -e /dev/fd/{k} ] && echo kept; [ -e /dev/fd/{o} ] && echo other; true")]);
        keep_open(&mut cmd, kept);
        let out = cmd.output().expect("sh");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "kept");
        drop(other);
    }

    /// Closed folders are opened up and removed, each from the one before it; a link is removed, never followed nor
    /// entered, at the top or below it: what a link names keeps its permissions, and what is in it too.
    #[test]
    fn closed_folders_are_removed_and_a_link_is_never_followed() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| std::fs::symlink_metadata(p).expect("there").permissions().mode() & 0o777;
        let set = |p: &std::path::Path, m: u32| {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).expect("mode");
        };
        let dir = tempfile::tempdir().expect("dir");
        let (top, outside) = (dir.path().join("top"), dir.path().join("outside"));
        std::fs::create_dir_all(top.join("a/b")).expect("dir");
        std::fs::write(top.join("a/b/f"), "x").expect("file");
        std::fs::create_dir_all(outside.join("x")).expect("dir");
        std::os::unix::fs::symlink(&outside, top.join("a/link")).expect("link");
        std::os::unix::fs::symlink(&outside, dir.path().join("link")).expect("link");
        set(&outside.join("x"), 0o000);
        set(&outside, 0o755);
        set(&top.join("a/b"), 0o000);
        set(&top.join("a"), 0o300);
        set(&top, 0o000);
        assert!(clear(&top, false), "emptied");
        assert_eq!(mode(&top), 0o700);
        assert_eq!(std::fs::read_dir(&top).expect("top").count(), 0, "emptied");
        assert!(!clear(&dir.path().join("link"), true), "a link is not a folder");
        assert!(dir.path().join("link").exists(), "nor removed in its place");
        assert_eq!(mode(&outside), 0o755, "what a link names");
        assert_eq!(mode(&outside.join("x")), 0o000, "what is in it");
        set(&outside.join("x"), 0o700);
        assert!(clear(&top, true), "removed");
        assert!(!top.exists(), "removed");
        assert!(clear(&top, true), "a folder not there is cleared");
    }

    /// Folders far deeper than a path may name, closed at their bottom and on their way down, are removed all the same.
    #[test]
    fn folders_deeper_than_a_path_names_are_removed() {
        use nix::dir::Dir;
        use nix::fcntl::OFlag;
        use nix::sys::stat::{FchmodatFlags, Mode, fchmodat, mkdirat};
        use std::io::Write;
        let dir = tempfile::tempdir().expect("dir");
        let top = dir.path().join("top");
        std::fs::create_dir(&top).expect("dir");
        let folder = OFlag::O_RDONLY | OFlag::O_DIRECTORY;
        let mut here = Dir::open(&top, folder, Mode::empty()).expect("top");
        let depth = 3000;
        for level in 0..depth {
            mkdirat(&here, c"d", Mode::S_IRWXU).expect("mkdir");
            let down = Dir::openat(&here, c"d", folder, Mode::empty()).expect("down");
            if level == depth / 2 {
                // Written into and gone through, not listed.
                fchmodat(&here, c"d", Mode::S_IWUSR | Mode::S_IXUSR, FchmodatFlags::FollowSymlink).expect("mode");
            }
            if level == depth - 1 {
                let f = nix::fcntl::openat(&down, c"f", OFlag::O_CREAT | OFlag::O_WRONLY, Mode::S_IRWXU).expect("f");
                std::fs::File::from(f).write_all(&[0u8; 4096]).expect("write");
                fchmodat(&here, c"d", Mode::empty(), FchmodatFlags::FollowSymlink).expect("close");
            }
            here = down;
        }
        drop(here);
        assert!(clear(&top, false), "emptied");
        assert_eq!(std::fs::read_dir(&top).expect("top").count(), 0, "emptied");
        assert!(clear(&top, true) && !top.exists(), "removed");
    }

    /// A limit past the hard one the program would have is held to that one: the program starts. Each is tried where
    /// its hard limit is not unlimited (a container's process limit often is).
    #[test]
    fn a_limit_past_the_hard_one_is_held_to_it() {
        let hard = |resource| {
            let mut r = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            #[allow(unsafe_code)]
            // SAFETY: getrlimit writes only the rlimit it is given.
            let read = unsafe { libc::getrlimit(resource, &mut r) } == 0;
            assert!(read, "getrlimit");
            Some(r.rlim_max).filter(|&m| m != libc::RLIM_INFINITY)
        };
        if let Some(files) = hard(libc::RLIMIT_NOFILE) {
            let limits = Limits { open_files: files + 1000, ..Limits::default() };
            let mut cmd = std::process::Command::new("sh");
            cmd.args(["-c", "ulimit -n"]);
            limit(&mut cmd, &limits, None);
            let out = cmd.output().expect("started");
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), files.to_string());
        }
        if let Some(processes) = hard(libc::RLIMIT_NPROC) {
            let mut cmd = std::process::Command::new("true");
            limit(&mut cmd, &Limits::default(), Some(processes + 1000));
            assert!(cmd.status().expect("started").success());
        }
    }

    /// A file named by a contained program is opened only where it is a regular file: a pipe is refused at once
    /// (not waited on), and so is a link.
    #[test]
    fn only_a_regular_file_is_opened_and_a_pipe_is_not_waited_on() {
        let dir = tempfile::tempdir().expect("dir");
        let (file, fifo, link) = (dir.path().join("f"), dir.path().join("p"), dir.path().join("l"));
        std::fs::write(&file, "x").expect("write");
        assert!(std::process::Command::new("mkfifo").arg(&fifo).status().expect("mkfifo").success());
        std::os::unix::fs::symlink(&file, &link).expect("link");
        assert!(open_named(&file).is_ok());
        assert!(open_named(&fifo).is_err(), "a pipe");
        assert!(open_named(&link).is_err(), "a link");
        assert!(open_named(dir.path()).is_err(), "a folder");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn this_persons_processes_are_counted() {
        assert!(processes_now().is_some_and(|n| n >= 1));
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    /// A long-lived program, put in `job`.
    fn in_job(job: &Job) -> std::process::Child {
        let child = std::process::Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("ping");
        job.assign(child.id()).expect("in the job");
        child
    }

    /// Waits up to 10 s for `child` to end: whether it did.
    fn ends(child: &mut std::process::Child) -> bool {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < until {
            if child.try_wait().expect("its state").is_some() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        false
    }

    /// A program in a job is ended when the job is killed, and when it is closed (dropped).
    #[test]
    fn a_job_ends_its_programs_when_killed_and_when_closed() {
        let job = Job::new(&Limits::default()).expect("a job");
        let mut child = in_job(&job);
        assert!(child.try_wait().expect("its state").is_none(), "it runs");
        job.kill();
        assert!(ends(&mut child), "killed");

        let job = Job::new(&Limits::default()).expect("a job");
        let mut child = in_job(&job);
        assert!(child.try_wait().expect("its state").is_none(), "it runs");
        drop(job);
        assert!(ends(&mut child), "closed");
    }
}
