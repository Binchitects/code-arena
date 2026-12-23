//! How a catalogue's files are reached: a git repository fetched whole at one commit, or a folder of this computer. All
//! of it is a stranger's, so:
//!
//! - an address is checked before git sees it ([`git_address`]): https, http or ssh, no option, no helper program
//!   (`ext::…`), no password; and git is told on its command line and in its environment to use that way only;
//! - what is fetched goes into a bare repository of Code Arena's own, made with no template: nothing is checked out, so no
//!   hook, filter or submodule of the repository is ever run or followed. Files are read out of git's store by their ids;
//! - nothing asks (a password, a host's key): what needs an answer fails with words, and all of it has a time limit;
//! - paths stay inside the folder ([`fits`]), links are left out and never made, and sizes are bounded.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::text;
use crate::forge::run::{Halt, Keep, Stop, limited_kept, own_group};

/// The most a catalogue's repository may take on the disk, one entry's files together, and one file. A file has to stay
/// under what [`crate::hook_trust::hash_file`] reads, or a change to it would not be seen.
const MOST_REPO: u64 = 200 * 1024 * 1024;
const MOST_ENTRY: u64 = 20 * 1024 * 1024;
const MOST_FILE: u64 = 4 * 1024 * 1024;
const MOST_FILES: usize = 2_000;
/// The most of all files read at once for a catalogue's list: a small repository can name one large file a thousand
/// times.
const MOST_READ: u64 = 64 * 1024 * 1024;
/// The most of git's list of files that is read: more than an entry of [`MOST_FILES`] needs.
const MOST_LIST: usize = 4 * 1024 * 1024;

/// How long a fetch may take, and git reading what is here.
const FAR: Duration = Duration::from_secs(180);
const NEAR: Duration = Duration::from_secs(30);

/// The name the commit fetched is kept under in our own repository.
const AT: &str = "refs/code-arena/at";

/// A folder of our own that goes when it is let go of.
pub struct Temp(pub PathBuf);

impl Temp {
    pub fn new(beside: &Path) -> Result<Temp, String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let at = beside.join(format!(".new-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&at);
        sweep(beside);
        std::fs::create_dir_all(&at).map_err(|e| format!("{}: {e}", at.display()))?;
        Ok(Temp(at))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Folders of ours that a Code Arena which was ended in the middle left behind. A day old: no work takes that long.
fn sweep(beside: &Path) {
    for e in std::fs::read_dir(beside).into_iter().flatten().flatten() {
        let old = || e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if e.file_name().to_string_lossy().starts_with(".new-") && old().is_some_and(|t| t.as_secs() > 86_400) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// `user@host:path`, as ssh's short form has it.
fn short(address: &str) -> Option<(&str, &str, &str)> {
    let (user, rest) = address.split_once('@')?;
    let (host, path) = rest.split_once(':')?;
    let plain = |s: &str| {
        !s.is_empty()
            && !s.starts_with('-')
            && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    (plain(user) && plain(host)).then_some((user, host, path))
}

/// Whether an address is a repository elsewhere, not a folder here.
pub fn is_remote(address: &str) -> bool {
    address.contains("://") || short(address).is_some()
}

/// An address git may be given, or why not.
pub fn git_address(address: &str) -> Result<String, String> {
    let address = address.trim();
    let no = |why: &str| Err(format!("the address {} {why}", text::line(&no_password(address), 200)));
    if let Some((helper, _)) = address.split_once("::")
        && helper.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '.'))
    {
        return no("would run a program of git's to reach it: only https, http and ssh are taken");
    }
    // Plain letters only: a host's name in look-alike letters is not the host it looks like.
    if address.is_empty() || address.len() > 2_000 || !address.chars().all(|c| c.is_ascii_graphic()) {
        return no("has characters an address does not have");
    }
    if !address.contains("://") {
        return match short(address) {
            Some((_, _, path)) if !path.is_empty() && !path.starts_with('-') => Ok(address.to_string()),
            _ => no("is not one of a git repository (https://…, ssh://…, git@host:path)"),
        };
    }
    let Ok(url) = url::Url::parse(address) else { return no("does not read as one") };
    // What git and this would read as two hosts: a `\\` is a `/` to one and a letter to the other, and what is written
    // as `%2D` is read here as it stands and by git as `-`.
    let place = address.split_once("://").map_or("", |(_, rest)| rest);
    let place = place.split('/').next().unwrap_or("");
    if address.contains('\\') || place.is_empty() || place.contains('%') {
        return no("does not say plainly which host it is of");
    }
    if !matches!(url.scheme(), "https" | "http" | "ssh") {
        return no("is reached another way than https, http or ssh (give a folder of this computer by its path)");
    }
    let host = url.host_str().unwrap_or("");
    if host.is_empty() || host.starts_with('-') || url.username().starts_with('-') {
        return no("has no host that can be taken");
    }
    if url.password().is_some() || (url.scheme() != "ssh" && !url.username().is_empty()) {
        return no("holds a name or a password: leave them out, git asks your credential helper for them");
    }
    if url.query().is_some() || url.fragment().is_some() || url.path().trim_matches('/').is_empty() {
        return no("does not name a repository only");
    }
    Ok(address.to_string())
}

/// An address with what stands between `://` and `@` taken out: it may be a password.
fn no_password(address: &str) -> String {
    match address.split_once("://") {
        Some((scheme, rest)) => match rest.rsplit_once('@') {
            Some((_, host)) => format!("{scheme}://***@{host}"),
            None => address.to_string(),
        },
        None => address.to_string(),
    }
}

/// A whole commit id.
pub fn is_commit(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.chars().all(|c| c.is_ascii_hexdigit())
}

/// A branch's or a tag's name, which git cannot read as an option or as more than a name.
pub fn is_reference(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with(['-', '/', '.'])
        && !name.contains("..")
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
}

/// Whether a path of a repository can be a file's here, on every system, and inside its folder; else why not.
pub fn fits(path: &str) -> Result<(), String> {
    if path.len() > 300 {
        return Err("is too long".into());
    }
    if path.contains(char::REPLACEMENT_CHARACTER) || !text::hidden(path).is_empty() || path.contains(['\n', '\t']) {
        return Err("has hidden characters in its name".into());
    }
    for part in path.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err("leads out of its folder".into());
        }
        // Git's own folder, also by the short name Windows gives it: what is in it would not be seen in the hash.
        let low = part.to_ascii_lowercase();
        if low == ".git" || low.starts_with("git~") {
            return Err("is git's own folder".into());
        }
        if part.contains(['\\', ':', '*', '?', '"', '<', '>', '|']) || part.ends_with(['.', ' ']) {
            return Err("has a name that not every system takes".into());
        }
        let stem = low.split('.').next().unwrap_or("").trim_end();
        let device = matches!(stem, "con" | "prn" | "aux" | "nul")
            || stem.strip_prefix("com").or(stem.strip_prefix("lpt")).is_some_and(|n| {
                n.chars().count() == 1 && n.chars().all(|c| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³'))
            });
        if device {
            return Err("has the name of a device".into());
        }
    }
    Ok(())
}

/// What is asked of a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Want {
    /// What it gives by itself.
    Head,
    /// A branch or a tag.
    Named(String),
    Commit(String),
}

impl Want {
    pub fn of(reference: Option<&str>, commit: Option<&str>) -> Want {
        match (commit, reference) {
            (Some(c), _) => Want::Commit(c.to_string()),
            (None, Some(r)) => Want::Named(r.to_string()),
            (None, None) => Want::Head,
        }
    }

    fn name(&self) -> &str {
        match self {
            Want::Head => "HEAD",
            Want::Named(n) | Want::Commit(n) => n,
        }
    }
}

/// Where files are read from: a repository of ours at one commit, or a folder.
#[derive(Debug, Clone)]
pub enum Tree {
    Git { repo: PathBuf, commit: String },
    Folder(PathBuf),
}

/// One file of a tree.
struct Item {
    path: String,
    size: u64,
    exec: bool,
    /// Its id in git's store; a folder's file is read by its path.
    id: String,
}

/// What was written of an entry.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Written {
    /// The files that may be run as programs.
    pub programs: Vec<String>,
    pub left_out: Vec<String>,
}

/// git, told what it may not do. `ways`: the ways to a repository it may use.
fn git(ways: &str, home: &Path) -> Command {
    let mut c = Command::new("git");
    for s in ca_tools::git::SAFE_CONFIG.iter().copied().chain([
        "gc.auto=0",
        "maintenance.auto=false",
        "fetch.recurseSubmodules=false",
        "fetch.unpackLimit=1",
        "fetch.writeCommitGraph=false",
        "credential.interactive=false",
        // Its own end to a server that says nothing more: this may have been ended, and is not there to stop it.
        "http.lowSpeedLimit=1",
        "http.lowSpeedTime=120",
        "core.longpaths=true",
    ]) {
        c.arg("-c").arg(s);
    }
    // Not the project's repository, whatever this runs in (a hook of git's names one in the environment).
    for v in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_NAMESPACE",
        "GIT_TEMPLATE_DIR",
        "GIT_EXTERNAL_DIFF",
        "ARENA_API_KEY",
    ] {
        c.env_remove(v);
    }
    c.current_dir(home)
        // Over every setting of the person's: a way that is not named here is not used.
        .env("GIT_ALLOW_PROTOCOL", ways)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("LC_ALL", "C");
    own_group(&mut c);
    c
}

/// Runs git to its end: what it wrote, or why it did not work.
fn ran(cmd: Command, limit: Duration, stop: &Stop) -> Result<String, String> {
    match limited_kept(cmd, None, limit, stop, true, Keep::First(MOST_LIST)) {
        Ok(r) if r.ok => Ok(r.out),
        Ok(r) => {
            // What the other side says is a stranger's too.
            let said = r.err.lines().rev().find(|l| l.contains("fatal:") || l.contains("error:"));
            let said = said.or(r.err.lines().next()).unwrap_or("git said nothing");
            Err(text::line(said, 300))
        }
        Err(Halt::Failed(why)) => Err(format!("git {why} (is git installed?)")),
        Err(halt) => Err(halt.to_string()),
    }
}

/// The bytes a folder's files take.
fn size_of(dir: &Path) -> u64 {
    walkdir::WalkDir::new(dir).into_iter().flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum()
}

/// Has git reach a repository over ssh as the person set it up, asking nothing.
fn over_ssh(c: &mut Command, home: &Path) {
    let own = std::env::var("GIT_SSH_COMMAND").ok().or_else(|| {
        let mut ask = git("", home);
        ask.args(["config", "--global", "--get", "core.sshCommand"]);
        ran(ask, NEAR, &Stop::default()).ok()
    });
    let program = std::env::var_os("GIT_SSH").is_some_and(|p| !p.is_empty());
    if let Some(ssh) = crate::pull_request::ssh(own.as_deref(), program) {
        c.env("GIT_SSH_COMMAND", ssh);
    }
}

/// Fetches one commit of a repository into a new one of ours at `repo`.
fn fetch(repo: &Path, address: &str, want: &Want, most: u64) -> Result<Tree, String> {
    let home = repo.parent().unwrap_or(repo);
    let remote = is_remote(address);
    let mut init = git("", home);
    init.args(["init", "--quiet", "--bare", "--template=", "--"]).arg(repo);
    let stop = Stop::default();
    ran(init, NEAR, &stop)?;

    let mut c = git(if remote { "https:http:ssh" } else { "file" }, home);
    if remote && !address.starts_with("http") {
        over_ssh(&mut c, home);
    }
    c.arg("--git-dir").arg(repo).args(["fetch", "--quiet", "--depth=1", "--no-tags", "--no-recurse-submodules", "--"]);
    c.arg(address).arg(format!("+{}:{AT}", want.name()));
    // Git has no limit of its own for what it takes in, so its folder is looked at while it does.
    let (ended, large) = (AtomicBool::new(false), AtomicBool::new(false));
    let done = std::thread::scope(|s| {
        s.spawn(|| {
            while !ended.load(Ordering::SeqCst) {
                if size_of(repo) > most {
                    large.store(true, Ordering::SeqCst);
                    stop.ask();
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let done = ran(c, FAR, &stop);
        ended.store(true, Ordering::SeqCst);
        done
    });
    if large.load(Ordering::SeqCst) || size_of(repo) > most {
        return Err(format!("it is larger than {} MB", most / 1024 / 1024));
    }
    done?;
    let mut c = git("", home);
    c.arg("--git-dir").arg(repo).args(["rev-parse", "--verify", "--quiet", &format!("{AT}^{{commit}}")]);
    let commit = ran(c, NEAR, &Stop::default())?.trim().to_string();
    if !is_commit(&commit) {
        return Err("git did not say which commit it is".into());
    }
    if let Want::Commit(asked) = want
        && *asked != commit
    {
        return Err(format!("it gave another commit than the one asked for ({commit})"));
    }
    Ok(Tree::Git { repo: repo.to_path_buf(), commit })
}

/// The commit a repository has under a name now, with nothing fetched.
pub fn newest(address: &str, want: &Want, home: &Path) -> Result<String, String> {
    let mut c = git("https:http:ssh", home);
    if !address.starts_with("http") {
        over_ssh(&mut c, home);
    }
    c.args(["ls-remote", "--quiet", "--", address, want.name()]);
    if let Want::Named(n) = want {
        // An annotated tag is another object than its commit.
        c.arg(format!("{n}^{{}}"));
    }
    let said = ran(c, NEAR, &Stop::default())?;
    named_in(&said, want).ok_or_else(|| format!("it has no {} any more", want.name()))
}

/// The commit of a name in what `ls-remote` lists. That lists every name that ends in it too (`team/main` for `main`),
/// so it is looked for as a fetch of it would: as it stands, then as a tag, then as a branch.
fn named_in(said: &str, want: &Want) -> Option<String> {
    let of = |name: String| said.lines().filter_map(|l| l.split_once('\t')).find(|(_, n)| *n == name).map(|(id, _)| id);
    let n = want.name();
    ["", "refs/", "refs/tags/", "refs/heads/"]
        .iter()
        .find_map(|at| of(format!("{at}{n}^{{}}")).or_else(|| of(format!("{at}{n}"))))
        .filter(|c| is_commit(c))
        .map(str::to_string)
}

/// Whether a folder is the top of a git repository: one with files, or a bare one.
fn is_repository(dir: &Path) -> bool {
    dir.join(".git").exists()
        || (dir.join("HEAD").is_file() && dir.join("objects").is_dir() && dir.join("refs").is_dir())
}

/// A repository or a folder opened: fetched into `repo` when git has it, at one commit then.
pub fn open(address: &str, want: &Want, repo: &Path) -> Result<Tree, String> {
    if is_remote(address) || is_repository(Path::new(address)) {
        return fetch(repo, address, want, MOST_REPO);
    }
    let dir = Path::new(address);
    if !dir.is_dir() {
        return Err("there is no such folder".into());
    }
    if *want != Want::Head {
        return Err("it is not a git repository, so it has no branch or commit to take".into());
    }
    Ok(Tree::Folder(dir.to_path_buf()))
}

impl Tree {
    pub fn commit(&self) -> Option<&str> {
        match self {
            Tree::Git { commit, .. } => Some(commit),
            Tree::Folder(_) => None,
        }
    }

    /// Files by their paths, each `None` when it is not there, is not a file or is longer than `most`.
    pub fn read(&self, paths: &[String], most: u64) -> Result<Vec<Option<Vec<u8>>>, String> {
        self.read_within(paths, most, MOST_READ)
    }

    /// The same, with the most all of them together may be.
    fn read_within(&self, paths: &[String], most: u64, whole: u64) -> Result<Vec<Option<Vec<u8>>>, String> {
        let mut all = 0u64;
        let mut room = |n: u64| {
            all = all.saturating_add(n);
            if all > whole { Err(format!("what it lists is larger than {} MB", whole / 1024 / 1024)) } else { Ok(()) }
        };
        match self {
            Tree::Folder(root) => {
                let mut out = Vec::with_capacity(paths.len());
                for p in paths {
                    let bytes = read_file(root, p, most);
                    room(bytes.as_ref().map_or(0, |b| b.len() as u64))?;
                    out.push(bytes);
                }
                Ok(out)
            }
            Tree::Git { repo, commit } => {
                if paths.is_empty() {
                    return Ok(Vec::new());
                }
                let asked: String = paths.iter().map(|p| format!("{commit}:{p}\n")).collect();
                let said = cat(repo, "--batch-check", asked)?;
                let said = String::from_utf8_lossy(&said);
                let mut ids: Vec<Option<&str>> = Vec::with_capacity(paths.len());
                for l in said.lines() {
                    let w: Vec<&str> = l.split(' ').collect();
                    let one = match w.as_slice() {
                        [id, "blob", n] if is_commit(id) => {
                            n.parse::<u64>().ok().filter(|n| *n <= most).map(|n| (*id, n))
                        }
                        _ => None,
                    };
                    room(one.map_or(0, |(_, n)| n))?;
                    ids.push(one.map(|(id, _)| id));
                }
                if ids.len() != paths.len() {
                    return Err("git did not answer for every file".into());
                }
                let mut found =
                    blobs(repo, &ids.iter().flatten().map(|s| s.to_string()).collect::<Vec<_>>())?.into_iter();
                Ok(ids.iter().map(|id| id.and_then(|_| found.next())).collect())
            }
        }
    }

    /// The folders directly in a folder, by name (none: it is not there).
    pub fn folders(&self, dir: &str) -> Vec<String> {
        let mut out: Vec<String> = match self {
            Tree::Folder(root) => std::fs::read_dir(root.join(dir))
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect(),
            Tree::Git { .. } => self
                .list(dir, false)
                .unwrap_or_default()
                .split('\0')
                .filter_map(|l| l.split_once('\t'))
                .filter(|(head, _)| head.split_whitespace().nth(1) == Some("tree"))
                .map(|(_, name)| name.to_string())
                .collect(),
        };
        out.sort();
        out
    }

    /// git's own list of what is in a folder.
    fn list(&self, dir: &str, deep: bool) -> Result<String, String> {
        let Tree::Git { repo, commit } = self else { return Ok(String::new()) };
        let mut c = git("", repo.parent().unwrap_or(repo));
        c.arg("--git-dir").arg(repo).args(["ls-tree", "-z", "-l"]);
        if deep {
            c.arg("-r");
        }
        c.arg(if dir.is_empty() { commit.clone() } else { format!("{commit}:{dir}") });
        ran(c, NEAR, &Stop::default())
    }

    /// The files of a folder, by their paths in it, and what is not taken.
    fn items(&self, dir: &str) -> Result<(Vec<Item>, Vec<String>), String> {
        let (mut items, mut left) = (Vec::new(), Vec::new());
        match self {
            Tree::Folder(root) => {
                let top = inside(root, dir).filter(|p| p.is_dir()).ok_or_else(|| not_there(dir))?;
                walk(&top, &top, &mut items, &mut left)?;
            }
            Tree::Git { .. } => {
                let list = self.list(dir, true).map_err(|_| not_there(dir))?;
                if list.len() >= MOST_LIST {
                    return Err(too_many());
                }
                for l in list.split('\0').filter(|l| !l.is_empty()) {
                    let Some((head, path)) = l.split_once('\t') else { continue };
                    let head: Vec<&str> = head.split_whitespace().collect();
                    let [mode, what, id, size] = head[..] else { continue };
                    let shown = text::line(path, 120);
                    match (mode, what) {
                        ("120000", _) => left.push(format!("{shown} (a link)")),
                        (_, "blob") => items.push(Item {
                            path: path.to_string(),
                            size: size.parse().unwrap_or(u64::MAX),
                            exec: mode == "100755",
                            id: id.to_string(),
                        }),
                        _ => left.push(format!("{shown} (another repository inside this one)")),
                    }
                }
            }
        }
        items.sort_by(|a, b| a.path.cmp(&b.path));
        Ok((items, left))
    }

    /// Writes a folder's files into a new folder of ours. Nothing is written when any of it does not fit: half an entry
    /// is not the entry.
    pub fn write(&self, dir: &str, into: &Path) -> Result<Written, String> {
        let (items, left_out) = self.items(dir)?;
        if items.is_empty() {
            return Err("there is nothing in its folder".into());
        }
        if items.len() > MOST_FILES {
            return Err(too_many());
        }
        // Two names that differ in capitals only are one file on many computers: the second would take the first's place.
        let mut names: BTreeMap<String, &str> = BTreeMap::new();
        let mut all = 0u64;
        for i in &items {
            let shown = text::line(&i.path, 120);
            fits(&i.path).map_err(|why| format!("its file {shown} {why}"))?;
            if i.size > MOST_FILE {
                return Err(format!("its file {shown} is larger than {} MB", MOST_FILE / 1024 / 1024));
            }
            all = all.saturating_add(i.size);
            for (at, _) in i.path.match_indices('/').chain([(i.path.len(), "")]) {
                let part = &i.path[..at];
                if *names.entry(part.to_lowercase()).or_insert(part) != part {
                    return Err(format!("two of its names differ in capitals only ({shown})"));
                }
            }
        }
        if all > MOST_ENTRY {
            return Err(format!("it is larger than {} MB", MOST_ENTRY / 1024 / 1024));
        }
        let bytes: Vec<Option<Vec<u8>>> = match self {
            Tree::Git { repo, .. } => {
                blobs(repo, &items.iter().map(|i| i.id.clone()).collect::<Vec<_>>())?.into_iter().map(Some).collect()
            }
            Tree::Folder(root) => {
                let top = inside(root, dir).ok_or_else(|| not_there(dir))?;
                items.iter().map(|i| read_file(&top, &i.path, MOST_FILE)).collect()
            }
        };
        let mut done = Written { left_out, ..Default::default() };
        for (i, bytes) in items.iter().zip(bytes) {
            let bytes = bytes.ok_or_else(|| format!("its file {} could not be read", text::line(&i.path, 120)))?;
            let to = into.join(&i.path);
            let made = to.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&to, bytes));
            made.map_err(|e| format!("{}: {e}", to.display()))?;
            if i.exec {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    let _ = std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o755));
                }
                done.programs.push(i.path.clone());
            }
        }
        Ok(done)
    }
}

fn not_there(dir: &str) -> String {
    format!("it has no folder {}", text::line(dir, 120))
}

fn too_many() -> String {
    format!("it has more than {MOST_FILES} files")
}

/// A path inside a folder with no link on the way to it.
fn inside(root: &Path, path: &str) -> Option<PathBuf> {
    let mut at = root.to_path_buf();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        if part == ".." || part == "." {
            return None;
        }
        at.push(part);
        if std::fs::symlink_metadata(&at).ok()?.file_type().is_symlink() {
            return None;
        }
    }
    Some(at)
}

fn read_file(root: &Path, path: &str, most: u64) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let at = inside(root, path)?;
    let meta = std::fs::symlink_metadata(&at).ok()?;
    if !meta.is_file() || meta.len() > most {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(at).ok()?.take(most + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= most).then_some(bytes)
}

/// The files under a folder, no link followed.
fn walk(dir: &Path, top: &Path, items: &mut Vec<Item>, left: &mut Vec<String>) -> Result<(), String> {
    for e in walkdir::WalkDir::new(dir).min_depth(1).into_iter().filter_entry(|e| e.file_name() != ".git") {
        let e = e.map_err(|e| e.to_string())?;
        let path = e.path().strip_prefix(top).unwrap_or(e.path()).to_string_lossy().replace('\\', "/");
        let kind = e.file_type();
        if kind.is_symlink() {
            left.push(format!("{} (a link)", text::line(&path, 120)));
        } else if kind.is_file() {
            let meta = e.metadata().map_err(|e| e.to_string())?;
            #[cfg(unix)]
            let exec = std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o111 != 0;
            #[cfg(not(unix))]
            let exec = false;
            items.push(Item { path, size: meta.len(), exec, id: String::new() });
            if items.len() > MOST_FILES {
                return Err(too_many());
            }
        } else if !kind.is_dir() {
            left.push(format!("{} (not a file)", text::line(&path, 120)));
        }
    }
    Ok(())
}

/// Files of git's store by their ids, whole and as they are: no filter or line end of the repository's changes them.
fn blobs(repo: &Path, ids: &[String]) -> Result<Vec<Vec<u8>>, String> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let said = cat(repo, "--batch", ids.iter().map(|i| format!("{i}\n")).collect())?;
    let (mut out, mut rest) = (Vec::with_capacity(ids.len()), said.as_slice());
    for id in ids {
        let one = rest.iter().position(|b| *b == b'\n').and_then(|end| {
            let head = String::from_utf8_lossy(&rest[..end]);
            let size: usize = head.strip_prefix(&format!("{id} blob "))?.parse().ok()?;
            let from = end + 1;
            let bytes = rest.get(from..from.checked_add(size)?)?.to_vec();
            rest = rest.get(from + size + 1..)?;
            Some(bytes)
        });
        out.push(one.ok_or("git did not give a file it lists")?);
    }
    Ok(out)
}

/// `git cat-file` with these lines asked of it. What it says may be any bytes and long, so it goes through files.
fn cat(repo: &Path, how: &str, asked: String) -> Result<Vec<u8>, String> {
    let said = |e: std::io::Error| format!("git's answer could not be kept: {e}");
    let temp = Temp::new(repo.parent().unwrap_or(repo))?;
    let (ask, answer) = (temp.0.join("ask"), temp.0.join("answer"));
    std::fs::write(&ask, asked).map_err(said)?;
    let mut c = git("", repo.parent().unwrap_or(repo));
    c.arg("--git-dir").arg(repo).args(["cat-file", how]);
    c.stdin(Stdio::from(std::fs::File::open(&ask).map_err(said)?));
    c.stdout(Stdio::from(std::fs::File::create(&answer).map_err(said)?)).stderr(Stdio::null());
    let mut child = c.spawn().map_err(ca_tools::git::not_started)?;
    let until = Instant::now() + NEAR;
    let ok = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.success(),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    if !ok {
        return Err("git could not read what was fetched".into());
    }
    std::fs::read(&answer).map_err(said)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalogue::tests::{commit, git_in, repository};

    #[test]
    fn an_address_that_is_an_option_a_program_or_a_secret_is_not_taken() {
        for good in [
            "https://example.com/a/b.git",
            "http://git.example.com:8080/x",
            "ssh://git@example.com:22/a/b",
            "git@example.com:a/b.git",
        ] {
            assert_eq!(git_address(good).as_deref(), Ok(good));
        }
        for bad in [
            "",
            "ext::sh -c touch% /tmp/x",
            "ext::sh",
            "fd::7",
            "file:///etc",
            "git://example.com/a",
            "ftp://example.com/a",
            "--upload-pack=x",
            "-oProxyCommand=x",
            "ssh://-oProxyCommand=x/a",
            "git@-oProxyCommand=x:a",
            "-x@example.com:a",
            "git@example.com:-a",
            "git@example.com:",
            "https://example.com",
            "https://example.com/a?token=x",
            "https://ex\u{430}mple.com/a",
            "https://example.com/a b",
            "https://example.com/a\u{202e}",
            // Read as example.com here, and as evil.example by what git reaches it with.
            "https://example.com\\@evil.example/a",
            "https:///example.com/a",
            "ssh://%2DoProxyCommand=x@example.com/a",
            "/etc",
        ] {
            assert!(git_address(bad).is_err(), "{bad:?}");
        }
        let said = git_address("https://me:s3cret@example.com/a").expect_err("a password");
        assert!(said.contains("password") && !said.contains("s3cret"), "{said}");
        assert!(git_address("https://s3cret@example.com/a").is_err_and(|e| !e.contains("s3cret")));
    }

    #[test]
    fn a_path_that_leads_out_or_that_a_system_reads_as_another_does_not_fit() {
        for good in ["a", "hooks/check.sh", ".code-arena-plugin/plugin.json", "a b/c-1.2.md", "comma.md", "\u{6cc}.md"]
        {
            assert_eq!(fits(good), Ok(()), "{good}");
        }
        for bad in [
            "",
            "/a",
            "../a",
            "a/../b",
            "a//b",
            "./a",
            "a\\..\\b",
            "C:/x",
            "a/.git/config",
            "a/.GIT",
            "GIT~1/x",
            "nul",
            "a/CON.txt",
            "com1.md",
            "a./b",
            "a ",
            "a\u{202e}b",
            "a\nb",
            "a:b",
        ] {
            assert!(fits(bad).is_err(), "{bad:?}");
        }
        assert!(is_reference("v1.2/x") && !is_reference("-x") && !is_reference("a..b") && !is_reference("a:b"));
    }

    #[test]
    fn a_repository_is_read_at_one_commit_as_it_is_with_its_links_left_out() {
        let d = tempfile::tempdir().expect("temp");
        let src = repository(d.path(), "src");
        std::fs::create_dir_all(src.join("kit/bin")).expect("dir");
        // Bytes that are not text, and line ends a checkout of the repository would change.
        std::fs::write(src.join("kit/data.bin"), [0u8, 255, 10, 13, 10]).expect("w");
        std::fs::write(src.join("kit/bin/run"), "#!/bin/sh\r\necho\r\n").expect("w");
        git_in(&src, &["add", "-A"]);
        // Only what is read after this would be changed by it.
        std::fs::write(src.join("kit/.gitattributes"), "* text eol=crlf\n").expect("w");
        git_in(&src, &["add", "kit/.gitattributes"]);
        git_in(&src, &["update-index", "--chmod=+x", "kit/bin/run"]);
        // A link that leads out, made in git itself so that every system has it here.
        let id = git_in(&src, &["hash-object", "-w", "kit/bin/run"]);
        git_in(&src, &["update-index", "--add", "--cacheinfo", &format!("120000,{},kit/out", id.trim())]);
        git_in(&src, &["commit", "-q", "-m", "one"]);
        let head = git_in(&src, &["rev-parse", "HEAD"]);
        let tree = open(&src.to_string_lossy(), &Want::Head, &d.path().join("ours.git")).expect("fetched");
        assert_eq!(tree.commit(), Some(head.trim()));
        assert_eq!(tree.folders(""), ["kit"]);
        let into = d.path().join("out");
        let w = tree.write("kit", &into).expect("written");
        assert_eq!((w.programs, w.left_out), (vec!["bin/run".to_string()], vec!["out (a link)".to_string()]));
        assert!(std::fs::symlink_metadata(into.join("out")).is_err());
        assert_eq!(std::fs::read(into.join("data.bin")).expect("read"), [0u8, 255, 10, 13, 10]);
        // As git keeps it, byte for byte: the repository's own rule for line ends changes nothing.
        let kept = tree.read(&["kit/bin/run".into(), "kit/none".into(), "kit".into()], 1000).expect("read");
        assert_eq!(std::fs::read(into.join("bin/run")).ok(), kept[0]);
        assert!(kept[0].is_some() && kept[1].is_none() && kept[2].is_none());
        assert!(
            tree.write("kit/out", &d.path().join("no")).is_err() && tree.write("none", &d.path().join("no")).is_err()
        );
        // A commit that is asked for is the one given, also when it is no longer the newest.
        std::fs::write(src.join("kit/data.bin"), "two").expect("w");
        commit(&src, "two");
        let want = Want::Commit(head.trim().to_string());
        let old = open(&src.to_string_lossy(), &want, &d.path().join("old.git")).expect("fetched");
        assert_eq!(
            old.read(&["kit/data.bin".into()], 1000).expect("read")[0].as_deref(),
            Some(&[0u8, 255, 10, 13, 10][..])
        );
    }

    #[test]
    fn a_name_is_looked_for_as_itself_and_not_as_the_end_of_another() {
        let id = |c: &str| c.repeat(40);
        let said = format!(
            "{}\trefs/heads/a/main\n{}\trefs/heads/main\n{}\trefs/tags/v1\n{}\trefs/tags/v1^{{}}\n{}\trefs/remotes/x/HEAD\n",
            id("a"),
            id("b"),
            id("c"),
            id("d"),
            id("e")
        );
        let of = |n: &str| named_in(&said, &Want::Named(n.into()));
        assert_eq!(of("main"), Some(id("b")));
        assert_eq!(of("v1"), Some(id("d")), "a tag's commit, not the tag");
        assert_eq!((of("in"), named_in(&said, &Want::Head)), (None, None));
        assert_eq!(named_in(&format!("{}\tHEAD\n", id("f")), &Want::Head), Some(id("f")));
    }

    #[test]
    fn one_file_named_many_times_does_not_fill_the_memory() {
        let d = tempfile::tempdir().expect("temp");
        let src = repository(d.path(), "src");
        std::fs::write(src.join("a"), vec![b'x'; 1000]).expect("w");
        commit(&src, "one");
        let git = open(&src.to_string_lossy(), &Want::Head, &d.path().join("ours.git")).expect("fetched");
        for tree in [git, Tree::Folder(src)] {
            let asked = vec!["a".to_string(); 5];
            assert_eq!(tree.read_within(&asked, 1000, 5000).expect("fits").iter().flatten().count(), 5);
            assert!(tree.read_within(&asked, 1000, 4999).is_err_and(|e| e.contains("larger")));
        }
    }

    #[test]
    fn what_an_ended_one_left_behind_goes_and_what_is_at_work_stays() {
        let d = tempfile::tempdir().expect("temp");
        let (old, new, other) = (d.path().join(".new-1-0"), d.path().join(".new-2-0"), d.path().join("kit"));
        for p in [&old, &new, &other] {
            std::fs::create_dir(p).expect("dir");
        }
        // Only where a folder's time can be set as a file's: elsewhere it is seen that nothing else goes.
        let past = std::time::SystemTime::now() - Duration::from_secs(200_000);
        let set = [&old, &other].iter().all(|p| std::fs::File::open(p).and_then(|f| f.set_modified(past)).is_ok());
        let _temp = Temp::new(d.path()).expect("made");
        assert!(new.is_dir() && other.is_dir());
        assert!(!set || !old.exists());
    }

    #[test]
    fn a_repository_that_is_too_large_is_let_go_of() {
        let d = tempfile::tempdir().expect("temp");
        let src = repository(d.path(), "src");
        std::fs::write(src.join("a"), "x").expect("w");
        commit(&src, "one");
        let said = fetch(&d.path().join("ours.git"), &src.to_string_lossy(), &Want::Head, 1).expect_err("too large");
        assert!(said.contains("larger than"), "{said}");
    }

    #[test]
    fn a_fetch_runs_no_hook_and_uses_no_other_way_than_the_one_it_was_given() {
        let d = tempfile::tempdir().expect("temp");
        let home = d.path();
        // Whatever the settings allow, a helper that runs a program is not used: git says so itself.
        let mut c = git("https:http:ssh", home);
        c.args(["-c", "protocol.ext.allow=always", "ls-remote", "ext::git --version"]);
        let said = ran(c, NEAR, &Stop::default()).expect_err("not allowed");
        assert!(said.contains("not allowed"), "{said}");
        let src = repository(home, "src");
        std::fs::write(src.join("a"), "x").expect("w");
        commit(&src, "one");
        let mut c = git("https:http:ssh", home);
        c.args(["ls-remote", "--"]).arg(&src);
        assert!(ran(c, NEAR, &Stop::default()).expect_err("no folder that way").contains("not allowed"));
        assert!(fetch(&home.join("ours.git"), &src.to_string_lossy(), &Want::Head, MOST_REPO).is_ok());
        assert!(!home.join("ours.git/hooks").exists(), "no template's hooks");
    }

    #[test]
    fn names_that_differ_in_capitals_only_are_refused() {
        let d = tempfile::tempdir().expect("temp");
        let src = repository(d.path(), "src");
        std::fs::write(src.join("a"), "x").expect("w");
        git_in(&src, &["config", "core.ignorecase", "false"]);
        let id = git_in(&src, &["hash-object", "-w", "a"]);
        for p in ["kit/Hooks/a.sh", "kit/hooks/b.sh"] {
            git_in(&src, &["update-index", "--add", "--cacheinfo", &format!("100644,{},{p}", id.trim())]);
        }
        git_in(&src, &["commit", "-q", "-m", "one"]);
        let tree = open(&src.to_string_lossy(), &Want::Head, &d.path().join("ours.git")).expect("fetched");
        let said = tree.write("kit", &d.path().join("out")).expect_err("refused");
        assert!(said.contains("capitals"), "{said}");
        assert!(!d.path().join("out").exists(), "nothing was written");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_a_folder_is_not_followed_whatever_it_leads_to() {
        let d = tempfile::tempdir().expect("temp");
        let root = d.path().join("cat");
        std::fs::create_dir_all(root.join("kit")).expect("dir");
        std::fs::write(d.path().join("secret"), "s").expect("w");
        std::fs::write(root.join("kit/a"), "a").expect("w");
        std::os::unix::fs::symlink(d.path().join("secret"), root.join("kit/b")).expect("link");
        std::os::unix::fs::symlink(d.path(), root.join("kit/c")).expect("link");
        std::os::unix::fs::symlink(d.path(), root.join("up")).expect("link");
        let tree = open(&root.to_string_lossy(), &Want::Head, &d.path().join("x.git")).expect("opened");
        let w = tree.write("kit", &d.path().join("out")).expect("written");
        assert_eq!(w.left_out.len(), 2, "{w:?}");
        assert_eq!(std::fs::read_dir(d.path().join("out")).expect("read").count(), 1);
        assert!(tree.write("up", &d.path().join("no")).is_err(), "an entry's folder that is a link");
        assert_eq!(
            tree.read(&["kit/b".into(), "up/secret".into(), "kit/a".into()], 9).expect("read")[..2],
            [None, None]
        );
    }
}
