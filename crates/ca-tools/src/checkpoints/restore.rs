//! A file put back whole: written beside it and moved into its place, so that a crash in the middle leaves the file as
//! it was or as it is put back, never half of it.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

/// Writes `bytes` as the whole of `path`. Where a file cannot be moved into its place and stay what it was (it has
/// another owner or another name, its folder takes no new file, it is held open), it is written in place. A link in its
/// place was put there since (files are known by where they are, their links followed): the file takes its place, and
/// what the link leads to is never written. What is neither a file nor a link (a folder, a pipe) is left.
pub fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let real = match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => {
            let temp = beside(path, bytes, None)
                .ok_or_else(|| std::io::Error::other("a link is in its place, and no file can be made beside it"))?;
            return std::fs::rename(&temp, path).inspect_err(|_| {
                let _ = std::fs::remove_file(&temp);
            });
        }
        Ok(m) if !m.is_file() => return Err(std::io::Error::other("what is there now is not a file")),
        Ok(m) => Some(m),
        Err(_) => None,
    };
    if real.is_none()
        && let Some(dir) = path.parent()
    {
        std::fs::create_dir_all(dir)?;
    }
    if real.as_ref().is_some_and(|m| m.permissions().readonly() || other_names(m)) {
        return std::fs::write(path, bytes);
    }
    match beside(path, bytes, real.as_ref()) {
        Some(temp) => match std::fs::rename(&temp, path) {
            Ok(()) => Ok(()),
            Err(_) => {
                let _ = std::fs::remove_file(&temp);
                std::fs::write(path, bytes)
            }
        },
        None => std::fs::write(path, bytes),
    }
}

/// The bytes in a new file beside `path`, with its permissions and its owner; `None` when that cannot be.
fn beside(path: &Path, bytes: &[u8], real: Option<&std::fs::Metadata>) -> Option<PathBuf> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    // A long name is cut: with what is added it could be longer than a file system takes.
    let name: String = name.chars().take(60).collect();
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let temp = path.with_file_name(format!(".{name}.{}-{n}.code-arena-tmp", std::process::id()));
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    // Not readable by others while it has not the file's own permissions yet.
    #[cfg(unix)]
    if real.is_some() {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600);
    }
    let mut f = open.open(&temp).ok()?;
    let made = f.write_all(bytes).is_ok()
        && real.is_none_or(|m| {
            f.metadata().is_ok_and(|t| same_owner(&t, m)) && std::fs::set_permissions(&temp, m.permissions()).is_ok()
        });
    drop(f);
    if made {
        return Some(temp);
    }
    let _ = std::fs::remove_file(&temp);
    None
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

#[cfg(unix)]
fn same_owner(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.uid() == b.uid() && a.gid() == b.gid()
}
#[cfg(not(unix))]
fn same_owner(_: &std::fs::Metadata, _: &std::fs::Metadata) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d)
            .expect("dir")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn a_file_is_replaced_whole_a_missing_one_is_made_with_its_folder_and_nothing_is_left_beside() {
        let d = tempfile::tempdir().expect("temp");
        let (a, b) = (d.path().join("a.txt"), d.path().join("sub/b.txt"));
        std::fs::write(&a, "a longer text than the new one").expect("w");
        write_whole(&a, b"new").expect("put back");
        write_whole(&b, b"made").expect("made");
        assert_eq!(std::fs::read(&a).expect("r"), b"new");
        assert_eq!(std::fs::read(&b).expect("r"), b"made");
        assert_eq!(names(d.path()), ["a.txt", "sub"]);
        assert_eq!(names(&d.path().join("sub")), ["b.txt"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_program_stays_one_a_second_name_keeps_leading_to_the_file_and_a_link_is_replaced_not_followed() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().expect("temp");
        let run = d.path().join("run.sh");
        std::fs::write(&run, "one").expect("w");
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o750)).expect("mode");
        write_whole(&run, b"two").expect("put back");
        assert_eq!(std::fs::metadata(&run).expect("meta").permissions().mode() & 0o777, 0o750);
        let (link, second) = (d.path().join("link"), d.path().join("second"));
        std::fs::hard_link(&run, &second).expect("second name");
        write_whole(&run, b"four").expect("put back");
        assert_eq!(std::fs::read(&second).expect("r"), b"four");
        std::os::unix::fs::symlink(&run, &link).expect("link");
        write_whole(&link, b"three").expect("put back");
        assert!(std::fs::symlink_metadata(&link).expect("meta").is_file());
        assert_eq!(std::fs::read(&run).expect("r"), b"four", "what it led to is not written");
        assert!(write_whole(d.path(), b"five").is_err(), "a folder is left");
    }

    #[test]
    fn a_file_that_may_not_be_written_is_not_replaced() {
        let d = tempfile::tempdir().expect("temp");
        let a = d.path().join("a.txt");
        std::fs::write(&a, "kept").expect("w");
        let mut p = std::fs::metadata(&a).expect("meta").permissions();
        p.set_readonly(true);
        std::fs::set_permissions(&a, p.clone()).expect("read only");
        // Root writes it all the same: what matters is that nothing goes around a refusal.
        if let Err(e) = write_whole(&a, b"new") {
            assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied);
            assert_eq!(std::fs::read(&a).expect("r"), b"kept");
        }
        #[cfg(windows)]
        {
            #[allow(clippy::permissions_set_readonly_false)]
            p.set_readonly(false);
            std::fs::set_permissions(&a, p).expect("writable again");
        }
    }
}
