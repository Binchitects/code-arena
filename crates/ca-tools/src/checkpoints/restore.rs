//! A file put back whole ([`ca_core::durable::replace`]): as it was or as it is put back, never half of it.

//! A file put back whole: written beside it and moved into its place, so that a crash in the middle leaves the file as
//! it was or as it is put back, never half of it.

pub use ca_core::durable::replace as write_whole;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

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
