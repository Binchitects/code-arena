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
    let l = *limits;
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

/// Gives a folder a contained program may have closed (its permissions taken away) back to its owner, who may then
/// list it and remove what is in it (`0700`). A link is never followed: only a folder itself is changed.
#[cfg(unix)]
pub fn open_up(dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    // SAFETY: fchmodat reads the path, a NUL-ended copy owned for the call, and touches no other memory. With
    // AT_SYMLINK_NOFOLLOW it fails on a link instead of changing what the link names.
    #[allow(unsafe_code)]
    let r = unsafe { libc::fchmodat(libc::AT_FDCWD, path.as_ptr(), 0o700 as libc::mode_t, libc::AT_SYMLINK_NOFOLLOW) };
    if r == -1 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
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

    /// A closed folder is opened up to its owner; a link is not followed.
    #[test]
    fn a_closed_folder_is_opened_up_and_a_link_is_not_followed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("dir");
        let (closed, file, link) = (dir.path().join("c"), dir.path().join("f"), dir.path().join("l"));
        std::fs::create_dir(&closed).expect("dir");
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).expect("close");
        std::fs::write(&file, "x").expect("write");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).expect("mode");
        std::os::unix::fs::symlink(&file, &link).expect("link");
        open_up(&closed).expect("opened up");
        assert_eq!(std::fs::metadata(&closed).expect("dir").permissions().mode() & 0o777, 0o700);
        // Linux refuses to change a link; macOS changes the link's own mode. Neither changes what it names.
        let _ = open_up(&link);
        assert_eq!(std::fs::metadata(&file).expect("file").permissions().mode() & 0o777, 0o644, "what it names");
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
