//! What the agent's tools may touch: the working directory and the folders added beside it, nothing else. A link
//! is followed as the system follows it, so a link inside that leads outside counts as outside.
//!
//! Besides the folders given at the start (`--add-dir`, `tools.allowedPaths`), the IDE's window adds folders to the
//! workspace while it runs (Add Folder to Workspace, a `.code-workspace` file opened). Those are shared by every
//! copy of the workspace and every one made from it with [`Workspace::widened`], so a folder added for the window
//! is one the agent's tools may use at once.

use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};

/// A path the tools may not use, and why.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("{path} is outside the folders the tools may use ({why})")]
pub struct Outside {
    pub path: String,
    pub why: String,
}

#[derive(Debug, Clone)]
pub struct Workspace {
    /// The working directory, its links resolved.
    cwd: PathBuf,
    /// The repository's root (the folder holding `.git`), else the working directory.
    root: PathBuf,
    /// The working directory and the folders given at the start, links resolved.
    allowed: Vec<PathBuf>,
    /// The folders the window added while it runs, and the `.code-workspace` file they came from.
    added: Arc<RwLock<Added>>,
}

/// The workspace's folders added while it runs: each a whole real path, in the order added.
#[derive(Debug, Default)]
struct Added {
    folders: Vec<PathBuf>,
    file: Option<PathBuf>,
}

/// More links than this on one path is a loop, as the system says (ELOOP).
const MOST_LINKS: usize = 40;

impl Workspace {
    pub fn open(cwd: &Path, added: &[PathBuf]) -> std::io::Result<Self> {
        let cwd = std::fs::canonicalize(cwd)?;
        let root = repository_root(&cwd).unwrap_or_else(|| cwd.clone());
        let mut allowed = vec![cwd.clone()];
        for a in added {
            let p = if a.is_absolute() { a.clone() } else { cwd.join(a) };
            allowed.push(std::fs::canonicalize(&p)?);
        }
        Ok(Self { cwd, root, allowed, added: Arc::default() })
    }

    /// This workspace with one more folder given at the start, its added folders still shared with this one.
    pub fn widened(&self, also: &Path) -> std::io::Result<Self> {
        let mut w = self.clone();
        w.allowed.push(std::fs::canonicalize(also)?);
        Ok(w)
    }

    /// A folder added to the workspace (once; never the project's own top): its real path.
    pub fn add_folder(&self, dir: &Path) -> std::io::Result<PathBuf> {
        let real = std::fs::canonicalize(dir)?;
        if !real.is_dir() {
            return Err(std::io::Error::new(std::io::ErrorKind::NotADirectory, "not a folder"));
        }
        if real != self.root
            && let Ok(mut a) = self.added.write()
            && !a.folders.contains(&real)
        {
            a.folders.push(real.clone());
        }
        Ok(real)
    }

    /// A folder taken out of the workspace; false when it was not in it.
    pub fn remove_folder(&self, dir: &Path) -> bool {
        let Ok(mut a) = self.added.write() else { return false };
        let before = a.folders.len();
        a.folders.retain(|f| f != dir);
        a.folders.len() != before
    }

    /// The folders added while it runs, in the order added.
    pub fn folders(&self) -> Vec<PathBuf> {
        self.added.read().map(|a| a.folders.clone()).unwrap_or_default()
    }

    /// The added folder a real path is in (the folder itself too), when it is in one.
    pub fn folder_of(&self, real: &Path) -> Option<PathBuf> {
        self.added.read().ok()?.folders.iter().find(|f| real.starts_with(f)).cloned()
    }

    /// The `.code-workspace` file the folders came from, when one is open.
    pub fn file(&self) -> Option<PathBuf> {
        self.added.read().ok()?.file.clone()
    }

    /// The `.code-workspace` file open (none: the folders are not kept in one).
    pub fn set_file(&self, file: Option<PathBuf>) {
        if let Ok(mut a) = self.added.write() {
            a.file = file;
        }
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// The repository's root, else the working directory: where `ARENA.md` and `.code-arena/` are.
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn in_repository(&self) -> bool {
        self.root.join(".git").exists()
    }

    /// The working directory, the folders given at the start and those added since.
    pub fn allowed(&self) -> Vec<PathBuf> {
        let mut all = self.allowed.clone();
        all.extend(self.folders());
        all
    }

    /// A tool's path (relative to the working directory, or whole) as the real path it names, when that is inside.
    pub fn resolve(&self, path: &str) -> Result<PathBuf, Outside> {
        let outside = |why: &str| Outside { path: path.to_string(), why: why.to_string() };
        if path.is_empty() {
            return Err(outside("no path given"));
        }
        if path.contains('\0') {
            return Err(outside("a path cannot hold a NUL"));
        }
        let given = git_bash_path(path);
        let joined = if given.is_absolute() { given } else { self.cwd.join(given) };
        let real = real_path(&joined, 0).map_err(|e| outside(&e))?;
        if self.allowed().iter().any(|a| real.starts_with(a)) { Ok(real) } else { Err(outside("it leads out of them")) }
    }

    /// A real path as people read it: relative to the working directory when inside it.
    pub fn display(&self, real: &Path) -> String {
        match real.strip_prefix(&self.cwd) {
            Ok(rel) if rel.as_os_str().is_empty() => ".".into(),
            Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
            Err(_) => real.to_string_lossy().into_owned(),
        }
    }
}

/// The path as the system resolves it: each link followed where it leads, a `..` after a link applied to where the
/// link led, not to its name. A part that is not there yet is kept by name (a file about to be written).
fn real_path(p: &Path, links: usize) -> Result<PathBuf, String> {
    if links > MOST_LINKS {
        return Err("a loop of links, or too many on the way".into());
    }
    if let Ok(r) = std::fs::canonicalize(p) {
        return Ok(r);
    }
    // Not all of it is there. A dangling link: follow it by hand.
    if let Ok(meta) = std::fs::symlink_metadata(p)
        && meta.file_type().is_symlink()
    {
        let target = std::fs::read_link(p).map_err(|e| e.to_string())?;
        let base = p.parent().unwrap_or(Path::new("/"));
        let next = if target.is_absolute() { target } else { base.join(target) };
        return real_path(&next, links + 1);
    }
    let last = p.components().next_back().ok_or("an empty path")?;
    let parent = p.parent().ok_or("no folder above it")?;
    let parent = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
    let base = real_path(parent, links + 1)?;
    Ok(match last {
        Component::ParentDir => base.parent().map(Path::to_path_buf).unwrap_or(base),
        Component::CurDir => base,
        Component::Normal(name) => base.join(name),
        Component::RootDir | Component::Prefix(_) => base,
    })
}

/// The folder holding `.git`, from `dir` up.
fn repository_root(dir: &Path) -> Option<PathBuf> {
    dir.ancestors().find(|d| d.join(".git").exists()).map(Path::to_path_buf)
}

/// A file's name from a folder it is in, with slashes, as git names it. None: it is not in it. Both are taken by name,
/// and nothing is looked up. On Windows it does not matter which of its forms each has: a resolved path begins with
/// `\\?\`, and what git and the compilers print does not, so that `Path::strip_prefix` finds neither in the other.
pub fn name_below(folder: &Path, file: &Path) -> Option<String> {
    let name = if cfg!(windows) {
        windows_name_below(&folder.to_string_lossy(), &file.to_string_lossy())?
    } else {
        file.strip_prefix(folder).ok()?.to_string_lossy().into_owned()
    };
    (!name.is_empty()).then_some(name)
}

/// [`name_below`] for Windows' paths, as text.
fn windows_name_below(folder: &str, file: &str) -> Option<String> {
    let (folder, file) = (one_form(folder), one_form(file));
    let rest = file.strip_prefix(folder.trim_end_matches('/'))?;
    rest.strip_prefix('/').map(str::to_string)
}

/// A Windows path in the one form its names are compared in: slashes, no `\\?\`, a share as `//server/share`, and the
/// drive in upper case.
fn one_form(path: &str) -> String {
    let path = path.replace('\\', "/");
    let mut path = match path.strip_prefix("//?/") {
        Some(rest) => rest.strip_prefix("UNC/").map_or_else(|| rest.to_string(), |share| format!("//{share}")),
        None => path,
    };
    if path.as_bytes().get(1) == Some(&b':')
        && let Some(drive) = path.get_mut(..1)
    {
        drive.make_ascii_uppercase();
    }
    path
}

/// On Windows a path as Git's bash writes it (`/c/Users/me`) is `C:/Users/me`.
fn git_bash_path(path: &str) -> PathBuf {
    if cfg!(windows) {
        let b = path.as_bytes();
        if b.len() >= 2 && b[0] == b'/' && b[1].is_ascii_alphabetic() && (b.len() == 2 || b[2] == b'/') {
            return PathBuf::from(format!("{}:/{}", b[1] as char, path.get(3..).unwrap_or("")));
        }
    }
    PathBuf::from(path)
}

/// A path `std::fs::canonicalize` gave, as programs name it: on Windows a drive's path loses the `\\?\` that
/// canonicalize puts before it, which `cmd` cannot work in (it falls back to the Windows folder) and other programs
/// may not take. Only where the plain name says the same: a network share's (`\\?\UNC\`), one of `MAX_PATH` or
/// longer, and one with a part that a plain name would read otherwise (a device's name, `CON`; one ending in a dot
/// or a space) are kept as they are. Elsewhere the path itself.
pub fn plain(p: PathBuf) -> PathBuf {
    #[cfg(windows)]
    if let Some(rest) = p.to_str().and_then(plain_name) {
        return PathBuf::from(rest);
    }
    p
}

/// A Windows path canonicalize gave as [`plain`] names it, where the plain name says the same; `None` elsewhere.
/// Its text alone, so that it is told on every system.
#[cfg_attr(not(windows), allow(dead_code))]
fn plain_name(p: &str) -> Option<&str> {
    let rest = p.strip_prefix(r"\\?\")?;
    let b = rest.as_bytes();
    let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    let devices = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];
    let reads_otherwise = |part: &str| {
        let stem = part.split('.').next().unwrap_or(part).trim_end().to_ascii_uppercase();
        // COM1 to LPT9, and with a superscript digit (`COM¹`).
        let numbered = (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.chars().count() == 4
            && !stem.ends_with(|c: char| c.is_ascii_alphabetic());
        part.is_empty()
            || part.ends_with(['.', ' '])
            || part.contains('/')
            || devices.contains(&stem.as_str())
            || numbered
    };
    (drive && rest.len() < 260 && !rest[3..].split('\\').filter(|s| !s.is_empty()).any(reads_otherwise)).then_some(rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_named_from_its_folder_whichever_form_windows_paths_have() {
        for (folder, file, name) in [
            // The top as git prints it, and the file as the workspace resolved it.
            ("C:/Users/me/work", r"\\?\C:\Users\me\work\src\a.rs", Some("src/a.rs")),
            // The other way round, as a compiler prints a file.
            (r"\\?\C:\Users\me\work", r"c:\Users\me\work\a.rs", Some("a.rs")),
            (r"\\?\C:\Users\me\work", r"\\?\C:\Users\me\work\a.rs", Some("a.rs")),
            ("//?/C:/work", r"C:\work/src/a.rs", Some("src/a.rs")),
            ("C:/", r"\\?\C:\a.rs", Some("a.rs")),
            ("//server/share/work", r"\\?\UNC\server\share\work\a.rs", Some("a.rs")),
            ("C:/work", r"\\?\C:\works\a.rs", None),
            ("C:/work", r"\\?\D:\work\a.rs", None),
            ("C:/work", r"\\?\C:\work", None),
        ] {
            assert_eq!(windows_name_below(folder, file).as_deref(), name, "{folder} {file}");
        }
        let (folder, file) = (Path::new("work"), Path::new("work").join("src").join("a.rs"));
        assert_eq!(name_below(folder, &file).as_deref(), Some("src/a.rs"));
        assert_eq!((name_below(folder, folder), name_below(folder, Path::new("works"))), (None, None));
    }

    fn ws() -> (tempfile::TempDir, Workspace, PathBuf) {
        let dir = tempfile::tempdir().expect("temp");
        let inside = dir.path().join("project");
        std::fs::create_dir_all(inside.join("src")).expect("mkdir");
        std::fs::write(inside.join("src/a.rs"), "fn main() {}").expect("write");
        std::fs::write(dir.path().join("secret.txt"), "no").expect("write");
        let w = Workspace::open(&inside, &[]).expect("open");
        let outer = std::fs::canonicalize(dir.path()).expect("canon");
        (dir, w, outer)
    }

    #[test]
    fn relative_and_whole_paths_inside() {
        let (_d, w, outer) = ws();
        assert_eq!(w.resolve("src/a.rs").expect("in"), outer.join("project/src/a.rs"));
        assert_eq!(w.resolve("src/new.rs").expect("in"), outer.join("project/src/new.rs"));
        assert_eq!(w.display(&w.resolve("src/../src/a.rs").expect("in")), "src/a.rs");
        let whole = outer.join("project/src/a.rs");
        assert!(w.resolve(&whole.to_string_lossy()).is_ok());
    }

    #[test]
    fn dot_dot_out_is_outside() {
        let (_d, w, _) = ws();
        assert!(w.resolve("../secret.txt").is_err());
        assert!(w.resolve("src/../../secret.txt").is_err());
        assert!(w.resolve("/etc/passwd").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn links_are_followed_as_the_system_does() {
        let (_d, w, outer) = ws();
        let p = outer.join("project");
        std::os::unix::fs::symlink(&outer, p.join("up")).expect("link");
        assert!(w.resolve("up/secret.txt").is_err(), "a link inside that leads out");
        // d -> /, x -> d/../etc/passwd is /etc/passwd: the .. applies after the link.
        std::os::unix::fs::symlink("/", p.join("d")).expect("link");
        std::os::unix::fs::symlink("d/../etc/passwd", p.join("x")).expect("link");
        assert!(w.resolve("x").is_err());
        // A dangling link to outside.
        std::os::unix::fs::symlink(outer.join("nothing-here"), p.join("dangling")).expect("link");
        assert!(w.resolve("dangling").is_err());
        // A loop.
        std::os::unix::fs::symlink(p.join("loop2"), p.join("loop1")).expect("link");
        std::os::unix::fs::symlink(p.join("loop1"), p.join("loop2")).expect("link");
        assert!(w.resolve("loop1").is_err());
        // A link that stays inside is fine.
        std::os::unix::fs::symlink("src", p.join("code")).expect("link");
        assert_eq!(w.resolve("code/a.rs").expect("in"), p.join("src/a.rs"));
    }

    #[test]
    fn an_added_folder_is_inside() {
        let (d, _w, outer) = ws();
        let w = Workspace::open(&d.path().join("project"), &[d.path().to_path_buf()]).expect("open");
        assert_eq!(w.resolve("../secret.txt").expect("allowed"), outer.join("secret.txt"));
    }

    #[test]
    fn a_folder_added_while_it_runs_is_inside_for_every_copy_until_it_is_taken_out() {
        let (d, w, outer) = ws();
        let other = d.path().join("other");
        std::fs::create_dir_all(&other).expect("mkdir");
        std::fs::write(other.join("b.rs"), "").expect("write");
        let wider = w.widened(d.path().join("project").as_path()).expect("widened");
        assert!(w.resolve(&other.join("b.rs").to_string_lossy()).is_err());
        let real = w.add_folder(&other).expect("added");
        assert_eq!(real, outer.join("other"));
        // Once only, and never the project's top.
        w.add_folder(&other).expect("again");
        w.add_folder(&d.path().join("project")).expect("the top");
        assert_eq!(wider.folders(), std::slice::from_ref(&real));
        assert!(wider.resolve(&other.join("b.rs").to_string_lossy()).is_ok());
        assert_eq!(w.folder_of(&real.join("b.rs")), Some(real.clone()));
        assert_eq!(w.folder_of(&outer.join("project")), None);
        assert!(w.add_folder(&other.join("b.rs")).is_err(), "a file is no folder");
        assert!(w.add_folder(&d.path().join("gone")).is_err());
        w.set_file(Some(outer.join("x.code-workspace")));
        assert_eq!(wider.file(), Some(outer.join("x.code-workspace")));
        assert!(wider.remove_folder(&real));
        assert!(!w.remove_folder(&real));
        assert!(w.resolve(&other.join("b.rs").to_string_lossy()).is_err());
    }

    #[test]
    fn the_repository_root_is_found() {
        let dir = tempfile::tempdir().expect("temp");
        std::fs::create_dir_all(dir.path().join(".git")).expect("git");
        std::fs::create_dir_all(dir.path().join("pkg/a")).expect("mkdir");
        let w = Workspace::open(&dir.path().join("pkg/a"), &[]).expect("open");
        assert_eq!(w.root(), std::fs::canonicalize(dir.path()).expect("canon"));
        assert!(w.in_repository());
    }

    /// A path canonicalize gave is named plainly where the plain name says the same, and kept as it is elsewhere.
    #[test]
    fn a_verbatim_path_is_named_plainly_where_that_says_the_same() {
        let p = |s: &str| plain_name(s).unwrap_or(s).to_string();
        assert_eq!(p(r"\\?\C:\Users\me\AppData\Local\Temp\x"), r"C:\Users\me\AppData\Local\Temp\x");
        assert_eq!(p(r"C:\plain"), r"C:\plain");
        for kept in [
            r"\\?\UNC\server\share\x",
            r"\\?\C:\dir\CON",
            r"\\?\C:\dir\nul.txt",
            r"\\?\C:\dir\COM1",
            r"\\?\C:\dir\ends.",
            r"\\?\C:\dir\ends ",
            r"\\?\Volume{0}\x",
        ] {
            assert_eq!(p(kept), kept);
        }
        let long = format!(r"\\?\C:\{}", "a".repeat(300));
        assert_eq!(p(&long), long);
    }
}
