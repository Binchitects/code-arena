//! Windows' own pseudo-terminal (ConPTY): two pipes, the pseudo console between them, and the program started on
//! it. The pseudo console is closed once the program ends (a thread waits for that), which is what ends its output:
//! the pipe it writes to does not end before then. Its command line and environment are made by the pure functions
//! at the end, which are tested on every system.

#[cfg(windows)]
pub use imp::Conpty;

#[cfg(windows)]
mod imp {
    use std::fs::File;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use windows_sys::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Console::{
        COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
    };
    use windows_sys::Win32::System::Pipes::CreatePipe;
    use windows_sys::Win32::System::Threading::{
        CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
        GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
        PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW,
        TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
    };

    /// A program on a pseudo console.
    pub struct Conpty {
        /// The pseudo console, until it is closed (once, by whoever comes first: the waiting thread or a resize
        /// that finds it gone).
        console: Arc<Mutex<Option<HPCON>>>,
        process: Arc<OwnedHandle>,
        input: File,
        output: File,
    }

    fn size(cols: u16, rows: u16) -> COORD {
        COORD { X: cols.clamp(1, i16::MAX as u16) as i16, Y: rows.clamp(1, i16::MAX as u16) as i16 }
    }

    /// A pipe's two ends (read, write).
    fn pipe() -> std::io::Result<(OwnedHandle, OwnedHandle)> {
        let (mut r, mut w): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
        // SAFETY: CreatePipe writes two handles to the pointers given, which live for the call; on success both are
        // new handles owned here and nowhere else.
        #[allow(unsafe_code)]
        unsafe {
            if CreatePipe(&mut r, &mut w, std::ptr::null(), 0) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok((OwnedHandle::from_raw_handle(r), OwnedHandle::from_raw_handle(w)))
        }
    }

    fn hresult(hr: i32) -> std::io::Result<()> {
        if hr < 0 { Err(std::io::Error::from_raw_os_error(hr)) } else { Ok(()) }
    }

    impl Conpty {
        pub fn spawn(
            program: &Path,
            args: &[String],
            cwd: &Path,
            env: &[(String, String)],
            without: &[&str],
            cols: u16,
            rows: u16,
        ) -> std::io::Result<Conpty> {
            let (in_read, in_write) = pipe()?;
            let (out_read, out_write) = pipe()?;
            let mut console: HPCON = 0;
            // SAFETY: the two handles are valid pipe ends for the call; the pseudo console duplicates what it needs,
            // so they are closed (dropped) right after.
            #[allow(unsafe_code)]
            hresult(unsafe {
                CreatePseudoConsole(
                    size(cols, rows),
                    in_read.as_raw_handle(),
                    out_write.as_raw_handle(),
                    0,
                    &mut console,
                )
            })?;
            drop((in_read, out_write));
            let close = |c: HPCON| {
                // SAFETY: c is the pseudo console made above, closed once.
                #[allow(unsafe_code)]
                unsafe {
                    ClosePseudoConsole(c)
                }
            };
            match start(program, args, cwd, env, without, console) {
                Ok(process) => {
                    let process = Arc::new(process);
                    let console = Arc::new(Mutex::new(Some(console)));
                    let (p, c) = (process.clone(), console.clone());
                    // The program's end closes the pseudo console, which ends its output for the reader.
                    std::thread::spawn(move || {
                        // SAFETY: the process handle is kept alive by the Arc for the wait.
                        #[allow(unsafe_code)]
                        unsafe {
                            WaitForSingleObject(p.as_raw_handle(), INFINITE);
                        }
                        if let Some(c) = c.lock().ok().and_then(|mut c| c.take()) {
                            close(c);
                        }
                    });
                    Ok(Conpty { console, process, input: File::from(in_write), output: File::from(out_read) })
                }
                Err(e) => {
                    close(console);
                    Err(e)
                }
            }
        }

        pub fn reader(&self) -> std::io::Result<File> {
            self.output.try_clone()
        }

        pub fn writer(&self) -> std::io::Result<File> {
            self.input.try_clone()
        }

        pub fn resize(&self, cols: u16, rows: u16) -> std::io::Result<()> {
            // Held across the call: the waiting thread takes the pseudo console out under it before closing it.
            let Ok(held) = self.console.lock() else { return Ok(()) };
            let Some(c) = *held else { return Ok(()) };
            // SAFETY: c is an open pseudo console: it cannot be taken out and closed while `held` is.
            #[allow(unsafe_code)]
            hresult(unsafe { ResizePseudoConsole(c, size(cols, rows)) })
        }

        /// Its exit code once it has ended.
        pub fn ended(&self) -> Option<Option<i32>> {
            let h = self.process.as_raw_handle();
            // SAFETY: h is the process handle, open while self lives; a wait of 0 only asks.
            #[allow(unsafe_code)]
            unsafe {
                if WaitForSingleObject(h, 0) != WAIT_OBJECT_0 {
                    return None;
                }
                let mut code = 0u32;
                Some((GetExitCodeProcess(h, &mut code) != 0).then_some(code as i32))
            }
        }

        /// Ends it; the waiting thread then closes the pseudo console, which ends what that started too.
        pub fn stop(&self) {
            // SAFETY: the process handle is open while self lives.
            #[allow(unsafe_code)]
            unsafe {
                TerminateProcess(self.process.as_raw_handle(), 1);
            }
        }
    }

    /// Starts the program on the pseudo console; the process's handle.
    fn start(
        program: &Path,
        args: &[String],
        cwd: &Path,
        env: &[(String, String)],
        without: &[&str],
        console: HPCON,
    ) -> std::io::Result<OwnedHandle> {
        let mut line: Vec<u16> =
            super::command_line(&program.to_string_lossy(), args).encode_utf16().chain([0]).collect();
        let base: Vec<(String, String)> = std::env::vars_os()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned()))
            .collect();
        let block = super::env_block(&base, env, without);
        let dir: Vec<u16> = cwd.as_os_str().to_string_lossy().encode_utf16().chain([0]).collect();
        let mut bytes = 0usize;
        // SAFETY: the first call only says how large the list must be (it fails, as documented, with the size set).
        #[allow(unsafe_code)]
        unsafe {
            InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut bytes);
        }
        let mut list = vec![0u8; bytes.max(1)];
        let attrs = list.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
        // SAFETY: attrs points at `bytes` bytes that live until the list is deleted at the end of this function.
        #[allow(unsafe_code)]
        unsafe {
            if InitializeProcThreadAttributeList(attrs, 1, 0, &mut bytes) == 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        // SAFETY: the pseudo console attribute takes the HPCON value itself as its pointer-sized value; the
        // startup information, command line, environment and folder all outlive CreateProcessW. The standard
        // handles are set to none so that the program takes the pseudo console's and not this process's.
        #[allow(unsafe_code)]
        let started = unsafe {
            let result = (|| {
                if UpdateProcThreadAttribute(
                    attrs,
                    0,
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                    console as *const core::ffi::c_void,
                    std::mem::size_of::<HPCON>(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                ) == 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                let mut si: STARTUPINFOEXW = std::mem::zeroed();
                si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
                si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
                si.lpAttributeList = attrs;
                let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
                if CreateProcessW(
                    std::ptr::null(),
                    line.as_mut_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    0,
                    EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                    block.as_ptr() as *const core::ffi::c_void,
                    dir.as_ptr(),
                    &si.StartupInfo,
                    &mut pi,
                ) == 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                drop(OwnedHandle::from_raw_handle(pi.hThread));
                Ok(OwnedHandle::from_raw_handle(pi.hProcess))
            })();
            DeleteProcThreadAttributeList(attrs);
            result
        };
        drop(list);
        started
    }
}

/// A command line as Windows programs read theirs back into arguments (the C runtime's rules): an argument with a
/// space, a tab or a quote is quoted, its quotes escaped, and the backslashes before a quote (or before the closing
/// one) doubled.
#[cfg(any(windows, test))]
pub(crate) fn command_line(program: &str, args: &[String]) -> String {
    let mut out = String::new();
    for (i, a) in std::iter::once(program).chain(args.iter().map(String::as_str)).enumerate() {
        if i > 0 {
            out.push(' ');
        }
        if !a.is_empty() && !a.contains([' ', '\t', '\n', '"']) {
            out.push_str(a);
            continue;
        }
        out.push('"');
        let mut slashes = 0;
        for c in a.chars() {
            match c {
                '\\' => slashes += 1,
                '"' => {
                    out.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
                    out.push('"');
                    slashes = 0;
                }
                c => {
                    out.extend(std::iter::repeat_n('\\', slashes));
                    out.push(c);
                    slashes = 0;
                }
            }
        }
        out.extend(std::iter::repeat_n('\\', slashes * 2));
        out.push('"');
    }
    out
}

/// The environment block CreateProcessW takes: `base` (this process's) with `env` set over it and the names in
/// `without` taken out, names compared without case as Windows does, sorted, each `NAME=value` ended by a NUL and
/// the whole by another.
#[cfg(any(windows, test))]
pub(crate) fn env_block(base: &[(String, String)], env: &[(String, String)], without: &[&str]) -> Vec<u16> {
    let mut vars: std::collections::BTreeMap<String, (String, String)> = Default::default();
    for (k, v) in base.iter().chain(env) {
        // Windows' per-drive folders (`=C:=C:\…`) are not variables: left out.
        if k.is_empty() || k.starts_with('=') {
            continue;
        }
        vars.insert(k.to_uppercase(), (k.clone(), v.clone()));
    }
    for w in without {
        vars.remove(&w.to_uppercase());
    }
    let mut block: Vec<u16> = Vec::new();
    for (k, v) in vars.values() {
        block.extend(format!("{k}={v}").encode_utf16());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn arguments_are_quoted_as_windows_reads_them_back() {
        assert_eq!(command_line("cmd.exe", &[]), "cmd.exe");
        assert_eq!(
            command_line(r"C:\Program Files\PowerShell\7\pwsh.exe", &s(&["-NoLogo"])),
            r#""C:\Program Files\PowerShell\7\pwsh.exe" -NoLogo"#
        );
        assert_eq!(command_line("a", &s(&["", "x y", r#"say "hi""#])), r#"a "" "x y" "say \"hi\"""#);
        // Backslashes are doubled only before a quote, the closing one too.
        assert_eq!(command_line("a", &s(&[r"C:\dir\", r"C:\a b\"])), r#"a C:\dir\ "C:\a b\\""#);
        assert_eq!(command_line("a", &s(&[r#"x\"y z"#])), r#"a "x\\\"y z""#);
    }

    #[test]
    fn the_environment_block_is_sorted_set_over_and_ends_with_two_nuls() {
        let base = vec![
            ("Path".to_string(), r"C:\Windows".to_string()),
            ("ARENA_KEY".to_string(), "fake".to_string()),
            ("=C:".to_string(), r"C:\".to_string()),
            ("b".to_string(), "1".to_string()),
        ];
        let env = vec![("TERM".to_string(), "xterm-256color".to_string()), ("B".to_string(), "2".to_string())];
        let block = env_block(&base, &env, &["arena_key"]);
        let text = String::from_utf16(&block).expect("utf16");
        assert_eq!(text, "B=2\0Path=C:\\Windows\0TERM=xterm-256color\0\0");
        assert_eq!(env_block(&[], &[], &[]), vec![0, 0]);
    }
}
