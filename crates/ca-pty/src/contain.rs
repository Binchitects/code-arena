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

/// A Windows Job Object holding a program and what it starts to [`Limits`]: closing it (dropping this) ends them all.
#[cfg(windows)]
pub struct Job(isize);

#[cfg(windows)]
impl Job {
    /// A job with these limits: the whole job's memory, its CPU time, the processes in it at once; every process
    /// in it ended when it is closed.
    pub fn new(limits: &Limits) -> std::io::Result<Job> {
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

    /// The limits hold in the program started, and it cannot raise them again.
    #[test]
    fn a_limited_program_has_its_limits() {
        let limits = Limits { file_size: 4096, open_files: 32, ..Limits::default() };
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", "ulimit -f; ulimit -n; ulimit -c; ulimit -n 64 2>/dev/null && echo raised || echo held"]);
        limit(&mut cmd, &limits, None);
        let out = cmd.output().expect("sh");
        let text = String::from_utf8_lossy(&out.stdout);
        // ulimit -f counts blocks of 512 bytes (of 1024 in macOS' sh).
        let blocks = if cfg!(target_os = "macos") { "4" } else { "8" };
        assert_eq!(text.lines().collect::<Vec<_>>(), [blocks, "32", "0", "held"], "{text}");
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
