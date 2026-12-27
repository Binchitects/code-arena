//! A Windows process's standard input and output taken for a protocol: what the protocol reads and writes is a
//! private duplicate of the process's own, which no program started from here inherits, and the process's own
//! standard input is the null device and its standard output its standard error. Nothing a tool, a hook, a shell or
//! a tool server prints or reads can then meet the protocol.
//!
//! The Unix side of this (a moved descriptor) is in the program that serves the protocol: it holds no `unsafe`.

#[cfg(windows)]
pub use imp::take_stdio;

/// What is started from here on gets no handle of this process' own standard input, output and error but those it is
/// given. On Windows a program inherits them beside its own, whatever its own are: one that lives on would keep the
/// caller's pipe open, and whoever reads this process' output to its end would wait for as long as that one lives.
/// Elsewhere there is nothing to do: they are replaced by the program's own.
pub fn keep_stdio() {
    #[cfg(windows)]
    imp::keep_stdio();
}

/// The connection `s` is this process' alone: no program started from here gets it. On Windows one that was accepted, or
/// made by the asynchronous runtime, is handed on otherwise, and it does not end for the other side before the last
/// program that has it ends.
#[cfg(windows)]
pub fn keep_socket(s: &impl std::os::windows::io::AsRawSocket) {
    imp::keep_socket(s.as_raw_socket());
}

/// The connection `s` is this process' alone: it is so by itself here.
#[cfg(not(windows))]
pub fn keep_socket<S>(_: &S) {}

/// Where the process's standard output and standard error point once the protocol has taken the output `out`: the
/// output goes to the error (`err`) and the error stays, or both go to `null` when there is no error or it is the
/// very handle of the protocol (a launcher that merges them): anything written to either would be in the protocol.
#[cfg(any(windows, test))]
fn redirected<T: PartialEq + Copy>(out: T, err: Option<T>, null: T) -> (T, T) {
    match err {
        Some(e) if e != out => (e, e),
        _ => (null, null),
    }
}

#[cfg(test)]
mod tests {
    use super::redirected;

    #[test]
    fn the_output_follows_the_error_unless_they_are_one_handle_or_there_is_no_error() {
        assert_eq!(redirected(1, Some(2), 9), (2, 2));
        assert_eq!(redirected(1, Some(1), 9), (9, 9), "merged with the protocol: neither is left pointing at it");
        assert_eq!(redirected(1, None, 9), (9, 9));
    }
}

/// Run on Windows by CI only: the handles after the guard are the ones the guard promises.
#[cfg(all(windows, test))]
mod windows_tests {
    use std::os::windows::io::AsRawHandle;

    use windows_sys::Win32::Foundation::{GetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT};
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};

    fn inheritable(h: HANDLE) -> bool {
        let mut flags = 0u32;
        // SAFETY: `h` is a live handle of this process; `flags` is a valid place to write to.
        #[allow(unsafe_code)]
        let ok = unsafe { GetHandleInformation(h, &mut flags) };
        assert_ne!(ok, 0, "handle information");
        flags & HANDLE_FLAG_INHERIT != 0
    }

    fn std_handle(which: u32) -> HANDLE {
        // SAFETY: only reads the process's table of standard handles.
        #[allow(unsafe_code)]
        unsafe {
            GetStdHandle(which)
        }
    }

    fn same(a: HANDLE, b: HANDLE) -> bool {
        std::ptr::eq(a, b)
    }

    #[test]
    fn a_connection_that_is_kept_is_inherited_by_no_program() {
        use std::os::windows::io::AsRawSocket;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let _to = std::net::TcpStream::connect(listener.local_addr().expect("its address")).expect("connects");
        let (from, _) = listener.accept().expect("accepted");
        super::keep_socket(&from);
        assert!(!inheritable(from.as_raw_socket() as HANDLE));
    }

    #[test]
    fn after_the_guard_a_child_inherits_neither_the_protocol_handles_nor_the_original_ones() {
        let (before_in, before_out) = (std_handle(STD_INPUT_HANDLE), std_handle(STD_OUTPUT_HANDLE));
        let Ok((input, output)) = super::take_stdio() else { return }; // no standard input or output: nothing to guard
        assert!(!inheritable(input.as_raw_handle() as HANDLE), "the protocol's input is private");
        assert!(!inheritable(output.as_raw_handle() as HANDLE), "the protocol's output is private");
        assert!(!inheritable(before_in) && !inheritable(before_out), "the originals are not inherited");
        let (now_in, now_out) = (std_handle(STD_INPUT_HANDLE), std_handle(STD_OUTPUT_HANDLE));
        assert!(
            !same(now_in, before_in) && !same(now_in, input.as_raw_handle() as HANDLE),
            "the input is the null device"
        );
        assert!(
            !same(now_out, before_out) && !same(now_out, output.as_raw_handle() as HANDLE),
            "the output is not the protocol"
        );
    }
}

#[cfg(windows)]
mod imp {
    use std::fs::File;
    use std::os::windows::io::{FromRawHandle, IntoRawHandle};

    use windows_sys::Win32::Foundation::{
        DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation,
    };
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    fn std_handle(which: u32) -> Option<HANDLE> {
        // SAFETY: GetStdHandle only reads the process's table of standard handles.
        #[allow(unsafe_code)]
        let h = unsafe { GetStdHandle(which) };
        (!h.is_null() && h != INVALID_HANDLE_VALUE).then_some(h)
    }

    fn missing(what: &str) -> std::io::Error {
        std::io::Error::new(std::io::ErrorKind::NotFound, format!("this process has no standard {what}"))
    }

    /// A duplicate of `h` that is not inheritable.
    fn private(h: HANDLE) -> std::io::Result<File> {
        let mut new: HANDLE = std::ptr::null_mut();
        // SAFETY: both ends of the duplication are this process, `h` is a live handle of it (the caller got it from
        // GetStdHandle just now), and `new` is written once on success and then owned here alone (a File closes it).
        // Not inheritable: bInheritHandle is 0.
        #[allow(unsafe_code)]
        unsafe {
            let me = GetCurrentProcess();
            if DuplicateHandle(me, h, me, &mut new, 0, 0, DUPLICATE_SAME_ACCESS) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(File::from_raw_handle(new))
        }
    }

    /// The handle `h` made not inheritable: a program started from here does not get it with its other handles.
    fn not_inherited(h: HANDLE) -> std::io::Result<()> {
        // SAFETY: `h` is a live handle of this process; only its inherit flag is cleared.
        #[allow(unsafe_code)]
        let done = unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0) };
        if done == 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
    }

    pub fn keep_stdio() {
        for h in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE].into_iter().filter_map(std_handle) {
            // One that cannot be marked is inherited as before: the program is started all the same.
            let _ = not_inherited(h);
        }
    }

    pub fn keep_socket(s: std::os::windows::io::RawSocket) {
        let _ = not_inherited(s as HANDLE);
    }

    fn set_std(which: u32, h: HANDLE) -> std::io::Result<()> {
        // SAFETY: `h` is a live handle that stays open for the rest of the process (the null device's is leaked on
        // purpose, the standard error's is the process's own); the standard library reads the table on every use.
        #[allow(unsafe_code)]
        let done = unsafe { SetStdHandle(which, h) };
        if done == 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
    }

    /// The protocol's input and output: private duplicates of the process's standard input and output. The
    /// originals stay open but are not inheritable, the standard input is the null device from now on, and the
    /// standard output is the standard error (or the null device, when there is none). The C runtime's descriptors
    /// are not touched: the standard library does not use them, and a program started from here gets the handles of
    /// the process's table.
    pub fn take_stdio() -> std::io::Result<(File, File)> {
        let in_ = std_handle(STD_INPUT_HANDLE).ok_or_else(|| missing("input"))?;
        let out = std_handle(STD_OUTPUT_HANDLE).ok_or_else(|| missing("output"))?;
        let (input, output) = (private(in_)?, private(out)?);
        not_inherited(in_)?;
        not_inherited(out)?;
        let null = std::fs::OpenOptions::new().read(true).write(true).open("NUL")?;
        let null = null.into_raw_handle();
        set_std(STD_INPUT_HANDLE, null)?;
        let err = std_handle(STD_ERROR_HANDLE);
        let (new_out, new_err) = super::redirected(out, err, null);
        set_std(STD_OUTPUT_HANDLE, new_out)?;
        if new_err != err.unwrap_or(null) {
            set_std(STD_ERROR_HANDLE, new_err)?;
        }
        Ok((input, output))
    }
}
