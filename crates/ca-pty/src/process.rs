//! Whether a process runs, and when it began: its id alone does not tell it from a later one that was given the same.
//! macOS and Windows; on Linux `/proc` says both, and is read where it is asked (`schedules.rs` in the program).

/// What the system says of a process id now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    /// No process has it, or the one that had it has ended (its parent may not have asked how yet).
    Gone,
    /// One runs that began at `start`: microseconds since 1970 on macOS, a file time (100 ns since 1601) on Windows.
    /// It is only ever compared with another of the same system.
    Runs { start: u64 },
    /// It could not be told: another person's process, or a call that failed.
    Unknown,
}

/// What the system says of `pid`.
#[cfg(target_os = "macos")]
pub fn seen(pid: u32) -> Seen {
    let Some(pid) = i32::try_from(pid).ok().filter(|p| *p > 0) else { return Seen::Gone };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: proc_bsdinfo is a plain structure, all zeroes a valid one; the call writes `size` bytes of it at most, and
    // it lives for the call.
    #[allow(unsafe_code)]
    let (wrote, info) = unsafe {
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let to = std::ptr::from_mut(&mut info).cast::<libc::c_void>();
        // With 1 an ended process that nobody asked about yet is said too, with its status.
        (libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 1, to, size), info)
    };
    if wrote == size {
        if info.pbi_status == libc::SZOMB {
            return Seen::Gone;
        }
        return Seen::Runs { start: info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec };
    }
    match std::io::Error::last_os_error().raw_os_error() {
        Some(libc::ESRCH) if wrote <= 0 => Seen::Gone,
        _ => Seen::Unknown,
    }
}

/// What the system says of `pid`.
#[cfg(windows)]
pub fn seen(pid: u32) -> Seen {
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_INVALID_PARAMETER, FILETIME, GetLastError, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    // SAFETY: the handle is this function's own and closed on every way out; the four times are plain structures that
    // live for the call.
    #[allow(unsafe_code)]
    unsafe {
        let held = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, pid);
        if held.is_null() {
            return if GetLastError() == ERROR_INVALID_PARAMETER { Seen::Gone } else { Seen::Unknown };
        }
        // One that ended can still be opened while somebody holds a handle to it: it is signalled then.
        let how = match WaitForSingleObject(held, 0) {
            WAIT_OBJECT_0 => Seen::Gone,
            WAIT_TIMEOUT => {
                let mut times: [FILETIME; 4] = std::mem::zeroed();
                let [began, ended, kernel, user] = &mut times;
                if GetProcessTimes(held, began, ended, kernel, user) != 0 {
                    Seen::Runs { start: (u64::from(began.dwHighDateTime) << 32) | u64::from(began.dwLowDateTime) }
                } else {
                    Seen::Unknown
                }
            }
            _ => Seen::Unknown,
        };
        CloseHandle(held);
        how
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program that waits for its input to end.
    fn waits() -> std::process::Child {
        let mut c = std::process::Command::new(if cfg!(windows) { "findstr" } else { "cat" });
        if cfg!(windows) {
            c.arg("x");
        }
        c.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).spawn().expect("starts")
    }

    #[test]
    fn a_process_is_known_by_when_it_began_until_it_ends() {
        let me = seen(std::process::id());
        assert!(matches!(me, Seen::Runs { start } if start > 0), "{me:?}");
        assert_eq!(seen(std::process::id()), me, "said the same each time");
        assert_eq!(seen(u32::MAX), Seen::Gone, "no process has this id");
        let mut child = waits();
        let first = seen(child.id());
        assert!(matches!(first, Seen::Runs { .. }) && first != me, "{first:?}");
        drop(child.stdin.take());
        // It ends now; this process holds it (its handle, or its status not asked for) till the end of the test.
        let by = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while seen(child.id()) != Seen::Gone && std::time::Instant::now() < by {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(seen(child.id()), Seen::Gone, "ended, and held still");
        child.wait().expect("ended");
    }
}
