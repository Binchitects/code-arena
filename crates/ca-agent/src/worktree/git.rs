//! git for a sub-agent's worktree: called on a thread that may wait, with bytes in and out (a file's name or text need
//! not be UTF-8), and nothing the repository's settings name run (no hooks, fsmonitor or pager; none of the commands
//! used here runs a filter).

use std::ffi::OsStr;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What a git said: its exit code and its output.
pub struct Ran {
    pub code: Option<i32>,
    pub out: Vec<u8>,
    pub err: String,
}

/// git in `dir`, given `input`. Variables that would point it at another repository are not passed on; `env` is.
pub fn run<S: AsRef<OsStr>>(
    dir: &Path,
    env: &[(&str, &Path)],
    args: &[S],
    input: Option<Vec<u8>>,
) -> Result<Ran, String> {
    let mut cmd = Command::new("git");
    let own = [
        ca_tools::git::NO_NETWORK,
        "core.quotepath=false",
        "core.untrackedCache=false",
        "core.longpaths=true",
        // By its whole path, by which the worktree's folder in the repository is known when it is removed.
        "worktree.useRelativePaths=false",
    ];
    for c in ca_tools::git::SAFE_CONFIG.iter().chain(&own) {
        cmd.arg("-c").arg(c);
    }
    cmd.args(args)
        // On Windows a program may not work in a folder named as canonicalize names it.
        .current_dir(crate::code_mode::plain(dir.to_path_buf()))
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env_remove("ARENA_API_KEY")
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for v in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY", "GIT_COMMON_DIR", "GIT_PREFIX"] {
        cmd.env_remove(v);
    }
    cmd.envs(env.iter().map(|(k, v)| (k, crate::code_mode::plain(v.to_path_buf()))));
    let mut child = cmd.spawn().map_err(ca_tools::git::not_started)?;
    // Written on a thread of its own: git answers while it still reads, and both pipes would fill.
    let writer = input.zip(child.stdin.take()).map(|(bytes, mut to)| std::thread::spawn(move || to.write_all(&bytes)));
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if let Some(w) = writer {
        // A git that ended early says why itself.
        let _ = w.join();
    }
    Ok(Ran {
        code: out.status.code(),
        out: out.stdout,
        err: String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or("").trim().to_string(),
    })
}

/// As [`run`], for a git that must succeed: its output, or why not.
pub fn git<S: AsRef<OsStr>>(
    dir: &Path,
    env: &[(&str, &Path)],
    args: &[S],
    input: Option<Vec<u8>>,
) -> Result<Vec<u8>, String> {
    let r = run(dir, env, args, input)?;
    match r.code {
        Some(0) => Ok(r.out),
        _ => {
            let what = args.first().map(|a| a.as_ref().to_string_lossy().into_owned()).unwrap_or_default();
            Err(format!("git {what}: {}", r.err))
        }
    }
}

/// The first line of what a git said, as text.
pub fn line(out: Vec<u8>) -> String {
    String::from_utf8_lossy(&out).lines().next().unwrap_or("").to_string()
}

/// A path as git names it (`/` between its parts), as this system has it.
pub fn path_of(name: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(OsStr::from_bytes(name))
    }
    #[cfg(not(unix))]
    // Not part by part: `C:` and a name joined are a path in whichever folder is open on that drive.
    PathBuf::from(String::from_utf8_lossy(name).replace('/', std::path::MAIN_SEPARATOR_STR))
}

/// A path as git names it.
pub fn name_of(path: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    }
    #[cfg(not(unix))]
    path.to_string_lossy().replace('\\', "/").into_bytes()
}

/// A path as people read it.
pub fn shown(path: &Path) -> String {
    String::from_utf8_lossy(&name_of(path)).into_owned()
}

/// A path on a line of its own, as `git hash-object --stdin-paths` reads it: quoted where a line could not hold it.
fn on_a_line(path: &Path) -> Vec<u8> {
    let name = name_of(path);
    if name.first() != Some(&b'"') && !name.iter().any(|b| matches!(b, b'\n' | b'\r')) {
        return name;
    }
    let mut out = vec![b'"'];
    for b in name {
        match b {
            b'\n' => out.extend(b"\\n"),
            b'\r' => out.extend(b"\\r"),
            b'"' | b'\\' => out.extend([b'\\', b]),
            _ => out.push(b),
        }
    }
    out.push(b'"');
    out
}

/// The names git gives the bytes of `files` in `tree` as they are (no filter, no line ends changed), in order. With
/// `keep`, those the repository does not hold yet are kept there.
pub fn hashes(tree: &Path, git_dir: &Path, keep: Option<&Path>, files: &[&Path]) -> Result<Vec<String>, String> {
    if files.is_empty() {
        return Ok(vec![]);
    }
    let mut list = Vec::new();
    for f in files {
        list.extend(on_a_line(f));
        list.push(b'\n');
    }
    let mut args = vec!["hash-object", "--no-filters", "--stdin-paths"];
    let mut env = vec![("GIT_DIR", git_dir)];
    if let Some(objects) = keep {
        args.push("-w");
        env.push(("GIT_OBJECT_DIRECTORY", objects));
    }
    let out = git(tree, &env, &args, Some(list))?;
    let ids: Vec<String> = String::from_utf8_lossy(&out).lines().map(str::to_string).collect();
    if ids.len() == files.len() { Ok(ids) } else { Err("git hash-object did not name every file".into()) }
}

/// The bytes kept by these names, in order.
pub fn blobs(git_dir: &Path, objects: &Path, ids: &[&str]) -> Result<Vec<Vec<u8>>, String> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let env = [("GIT_DIR", git_dir), ("GIT_OBJECT_DIRECTORY", objects)];
    let input = ids.iter().map(|i| format!("{i}\n")).collect::<String>().into_bytes();
    let out = git(git_dir, &env, &["cat-file", "--batch"], Some(input))?;
    let missing = || "what a file held when the worktree was made is not there".to_string();
    let (mut rest, mut all) = (out.as_slice(), Vec::new());
    for _ in ids {
        let end = rest.iter().position(|b| *b == b'\n').ok_or_else(missing)?;
        let head = String::from_utf8_lossy(&rest[..end]).into_owned();
        let size: usize = head.rsplit(' ').next().and_then(|n| n.parse().ok()).ok_or_else(missing)?;
        let bytes = rest.get(end + 1..end + 1 + size).ok_or_else(missing)?;
        all.push(bytes.to_vec());
        rest = rest.get(end + 2 + size..).unwrap_or_default();
    }
    Ok(all)
}
