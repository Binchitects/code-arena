//! Files written so that a power cut, a kill or a full disk leaves the old content or the new, not a part of either:
//! the bytes go into a temporary file beside the target, are flushed to the disk, the temporary file takes the
//! target's place, and the folder is flushed.

use std::io::{self, Seek, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

/// One of the person's files written. A symbolic link is followed: the file it leads to is written. A file keeps its
/// permissions and owner; one with a second name (a hard link) is written in place, so that both names keep leading
/// to it.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let real = follow(path)?;
    // A device or a pipe is written to, never replaced.
    if std::fs::metadata(&real).is_ok_and(|m| !m.is_file()) {
        return std::fs::write(&real, bytes);
    }
    replace(&real, bytes)
}

/// As [`write`], but a link in the file's place is replaced by the file, what it leads to left alone, and anything
/// else that is no file is refused. The file is made, with its folders, when it is gone. A file that may not be
/// written is not replaced either.
pub fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let real = match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => {
            let temp = beside(path, bytes, None)?
                .ok_or_else(|| io::Error::other("a link is in its place, and no file can be made beside it"))?;
            return put(&temp, path).inspect_err(|_| {
                let _ = std::fs::remove_file(&temp);
            });
        }
        Ok(m) if !m.is_file() => return Err(io::Error::other("what is there now is not a file")),
        Ok(m) => Some(m),
        Err(_) => None,
    };
    if real.is_none()
        && let Some(dir) = path.parent()
    {
        std::fs::create_dir_all(dir)?;
    }
    if real.as_ref().is_some_and(|m| m.permissions().readonly() || other_names(m) || marked(m)) {
        return in_place(path, bytes);
    }
    // Its folder's permissions would let a new file take its place; the file's own decide. The write bits alone do not
    // say whether this person may write it (another's bit, an access list).
    if real.is_some()
        && let Err(e) = std::fs::OpenOptions::new().write(true).open(path)
        && e.kind() == io::ErrorKind::PermissionDenied
    {
        return Err(e);
    }
    let Some(temp) = beside(path, bytes, real.as_ref())? else { return in_place(path, bytes) };
    put(&temp, path).or_else(|_| {
        // A file that may be written but not replaced: held open (Windows), or mounted by itself.
        let _ = std::fs::remove_file(&temp);
        in_place(path, bytes)
    })
}

/// A file of Code Arena's own that only its owner reads, made with its folder. It is replaced whole or not at all.
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temp = temp_name(path)?;
    let made = (|| {
        let mut f = open_new(&temp, true)?;
        f.write_all(bytes)?;
        synced(&f)?;
        drop(f);
        put(&temp, path)
    })();
    made.inspect_err(|_| {
        let _ = std::fs::remove_file(&temp);
    })
}

/// A folder's own entries (a file made, renamed or removed in it) flushed to the disk. Where a folder cannot be
/// opened for that (Windows) this does nothing.
pub fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    {
        let dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
        if let Ok(f) = std::fs::File::open(dir) {
            let _ = f.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
}

fn put(temp: &Path, path: &Path) -> io::Result<()> {
    std::fs::rename(temp, path)?;
    if let Some(dir) = path.parent() {
        sync_dir(dir);
    }
    Ok(())
}

/// The file's content on the disk; a file system with no such thing is taken as it is.
fn synced(f: &std::fs::File) -> io::Result<()> {
    match f.sync_all() {
        Err(e) if e.kind() == io::ErrorKind::Unsupported => Ok(()),
        r => r,
    }
}

/// Where a chain of symbolic links ends, whether a file is there or not.
fn follow(path: &Path) -> io::Result<PathBuf> {
    let mut at = path.to_path_buf();
    for _ in 0..40 {
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() => {
                let to = std::fs::read_link(&at)?;
                at = at.parent().unwrap_or(Path::new("")).join(to);
            }
            _ => return Ok(at),
        }
    }
    Err(io::Error::other("too many symbolic links"))
}

fn temp_name(path: &Path) -> io::Result<PathBuf> {
    let name = path.file_name().ok_or_else(|| io::Error::other("no file name"))?.to_string_lossy();
    // A long name is cut: with what is added it could be longer than a file system takes.
    let name: String = name.chars().take(60).collect();
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    Ok(path.with_file_name(format!(".{name}.{}-{n}.code-arena-tmp", std::process::id())))
}

fn open_new(temp: &Path, private: bool) -> io::Result<std::fs::File> {
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    open.open(temp)
}

/// Whether an error says there is no room for the bytes.
fn no_room(e: &io::Error) -> bool {
    use io::ErrorKind::{FileTooLarge, QuotaExceeded, StorageFull};
    matches!(e.kind(), StorageFull | QuotaExceeded | FileTooLarge)
}

/// The bytes in a new file beside `path`, on the disk, with the permissions of `real`. `None` when no such file can
/// stand in for it (the folder takes none, or it would have another owner); an error when the bytes could not be
/// written, which writing over the file itself would not mend.
fn beside(path: &Path, bytes: &[u8], real: Option<&std::fs::Metadata>) -> io::Result<Option<PathBuf>> {
    let temp = temp_name(path)?;
    // Not readable by others while it has not the file's own permissions yet.
    let mut f = match open_new(&temp, real.is_some()) {
        Ok(f) => f,
        Err(e) if no_room(&e) => return Err(e),
        Err(_) => return Ok(None),
    };
    let made = f.write_all(bytes).and_then(|()| {
        if let Some(m) = real
            && (!f.metadata().is_ok_and(|t| same_owner(&t, m))
                || std::fs::set_permissions(&temp, m.permissions()).is_err())
        {
            return Ok(false);
        }
        synced(&f).map(|()| true)
    });
    drop(f);
    if matches!(made, Ok(true)) {
        return Ok(Some(temp));
    }
    let _ = std::fs::remove_file(&temp);
    made.map(|_| None)
}

/// The file itself written over, for what cannot be replaced. What is past the old end goes first: that is where a
/// full disk refuses, with the old content still untouched. A power cut in the middle can leave a mix of the two.
fn in_place(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(path)?;
    let old = f.metadata()?.len();
    let over = usize::try_from(old).unwrap_or(usize::MAX).min(bytes.len());
    if over < bytes.len() {
        f.seek(SeekFrom::Start(old))?;
        if let Err(e) = f.write_all(&bytes[over..]).and_then(|()| synced(&f)) {
            let _ = f.set_len(old);
            return Err(e);
        }
    }
    f.seek(SeekFrom::Start(0))?;
    f.write_all(&bytes[..over])?;
    f.set_len(bytes.len() as u64)?;
    synced(&f)
}

/// Whether the file has another name too (a hard link), which would keep the old content.
#[cfg(unix)]
fn other_names(m: &std::fs::Metadata) -> bool {
    std::os::unix::fs::MetadataExt::nlink(m) > 1
}
#[cfg(not(unix))]
fn other_names(_: &std::fs::Metadata) -> bool {
    false
}

/// Whether the file is hidden or a system file (Windows), which a new file in its place would not be.
#[cfg(windows)]
fn marked(m: &std::fs::Metadata) -> bool {
    std::os::windows::fs::MetadataExt::file_attributes(m) & (0x2 | 0x4) != 0
}
#[cfg(not(windows))]
fn marked(_: &std::fs::Metadata) -> bool {
    false
}

#[cfg(unix)]
fn same_owner(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.uid() == b.uid() && a.gid() == b.gid()
}
#[cfg(not(unix))]
fn same_owner(_: &std::fs::Metadata, _: &std::fs::Metadata) -> bool {
    true
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::Read as _;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_file_is_replaced_and_not_rewritten_and_keeps_its_mode_its_links_and_its_other_name() {
        let d = tempfile::tempdir().expect("temp");
        let (a, link, hard) = (d.path().join("a"), d.path().join("link"), d.path().join("hard"));
        std::fs::write(&a, "old").expect("w");
        std::fs::set_permissions(&a, std::fs::Permissions::from_mode(0o750)).expect("mode");
        std::os::unix::fs::symlink("a", &link).expect("link");
        let mut before = std::fs::File::open(&a).expect("open");
        write(&link, b"new").expect("written");
        let mut said = String::new();
        before.read_to_string(&mut said).expect("read");
        assert_eq!(said, "old", "the old file is whole until the new one takes its place");
        assert!(std::fs::symlink_metadata(&link).expect("meta").file_type().is_symlink());
        assert_eq!(std::fs::read(&a).expect("r"), b"new");
        assert_eq!(std::fs::metadata(&a).expect("meta").permissions().mode() & 0o777, 0o750);
        std::fs::hard_link(&a, &hard).expect("hard");
        write(&a, b"longer than before").expect("written");
        assert_eq!(std::fs::read(&hard).expect("r"), b"longer than before");
        write(&a, b"short").expect("written");
        assert_eq!(std::fs::read(&hard).expect("r"), b"short");
        assert_eq!(std::fs::read_dir(d.path()).expect("dir").count(), 3, "no temporary file is left");
    }

    #[test]
    fn a_file_this_person_may_not_write_is_not_replaced_though_its_folder_would_let_it() {
        let d = tempfile::tempdir().expect("temp");
        let a = d.path().join("a");
        std::fs::write(&a, "old").expect("w");
        // Writable by others than its owner, so that it does not count as read-only.
        std::fs::set_permissions(&a, std::fs::Permissions::from_mode(0o464)).expect("mode");
        // Root may write any file: nothing to refuse there.
        if std::fs::OpenOptions::new().write(true).open(&a).is_ok() {
            return;
        }
        for wrote in [write(&a, b"new"), replace(&a, b"new")] {
            assert_eq!(wrote.expect_err("refused").kind(), io::ErrorKind::PermissionDenied);
        }
        assert_eq!(std::fs::read(&a).expect("r"), b"old");
        assert_eq!(std::fs::read_dir(d.path()).expect("dir").count(), 1);
    }

    #[test]
    fn a_writable_file_in_a_folder_that_takes_no_new_file_is_written() {
        let d = tempfile::tempdir().expect("temp");
        let a = d.path().join("a");
        std::fs::write(&a, "old").expect("w");
        std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o555)).expect("mode");
        let wrote = write(&a, b"new");
        std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o755)).expect("mode");
        wrote.expect("written");
        assert_eq!(std::fs::read(&a).expect("r"), b"new");
    }

    #[test]
    fn a_full_disk_leaves_the_file_that_was_there() {
        const CHILD: &str = "CA_DURABLE_FULL";
        let new = vec![b'n'; 64 * 1024];
        if let Some(d) = std::env::var_os(CHILD).map(PathBuf::from) {
            for name in ["a", "hard", "own"] {
                let wrote = if name == "own" { write_private(&d.join(name), &new) } else { write(&d.join(name), &new) };
                assert!(wrote.is_err(), "{name}");
            }
            return;
        }
        let d = tempfile::tempdir().expect("temp");
        for name in ["a", "hard", "own"] {
            std::fs::write(d.path().join(name), "old").expect("w");
        }
        std::fs::hard_link(d.path().join("hard"), d.path().join("second")).expect("hard");
        // A limit on the size of files stands in for a disk with no room left.
        let ran = std::process::Command::new("sh")
            .args(["-c", "trap '' XFSZ; ulimit -f 4; exec \"$0\" \"$@\""])
            .arg(std::env::current_exe().expect("this program"))
            .args(["--exact", "durable::tests::a_full_disk_leaves_the_file_that_was_there"])
            .env(CHILD, d.path())
            .output()
            .expect("run");
        assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stdout));
        for name in ["a", "hard", "second", "own"] {
            assert_eq!(std::fs::read(d.path().join(name)).expect("r"), b"old", "{name}");
        }
        assert_eq!(std::fs::read_dir(d.path()).expect("dir").count(), 4);
    }
}
