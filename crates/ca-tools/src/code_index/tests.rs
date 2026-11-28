use super::*;

fn folder() -> (tempfile::TempDir, tempfile::TempDir) {
    let d = tempfile::tempdir().expect("temp");
    std::fs::create_dir_all(d.path().join("src")).expect("dir");
    std::fs::write(d.path().join("src/run.rs"), "/// Runs them.\npub fn run_tools() {}\nstruct Other;\n").expect("w");
    std::fs::write(d.path().join(".gitignore"), "gen/\n").expect("w");
    std::fs::create_dir_all(d.path().join("gen")).expect("dir");
    std::fs::write(d.path().join("gen/run.rs"), "fn run_tools() {}\n").expect("w");
    // Not text: kept as unread, so that it is not read again (nor the index written again) each time.
    std::fs::write(d.path().join("src/blob.c"), [0x66, 0xff, 0xfe]).expect("w");
    (d, tempfile::tempdir().expect("data"))
}

#[test]
fn a_sync_reads_the_folder_and_its_file_brings_it_back_next_run() {
    let (d, data) = folder();
    let file = store_file(data.path(), d.path());
    let ix = CodeIndex::new(d.path(), Some(file.clone()));
    assert_eq!(ix.sync(None), Synced { whole: true, changed: true });
    assert_eq!(ix.state(), State { files: 1, symbols: 2, whole: true, off: false });
    let e = ix.entry("src/run.rs").expect("indexed");
    assert_eq!((e.symbols[0].doc.as_str(), e.symbols[0].signature.as_str()), ("Runs them.", "pub fn run_tools()"));
    assert!(ix.entry("gen/run.rs").is_none(), "git's ignores are kept");
    // Nothing changed: nothing is read again.
    assert_eq!(ix.sync(None), Synced { whole: true, changed: false });
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).expect("kept").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let dir = std::fs::metadata(file.parent().expect("dir")).expect("dir").permissions().mode();
        assert_eq!(dir & 0o777, 0o700);
    }
    // The next run has it before it looks at the folder.
    let again = CodeIndex::new(d.path(), Some(file.clone()));
    again.load();
    assert_eq!(again.entry("src/run.rs").as_deref(), Some(e.as_ref()));
    // Another folder's file is not this one's index.
    let other = tempfile::tempdir().expect("other");
    std::fs::copy(&file, store_file(data.path(), other.path())).expect("copy");
    let wrong = CodeIndex::new(other.path(), Some(store_file(data.path(), other.path())));
    wrong.load();
    assert_eq!(wrong.state().files, 0);
}

#[test]
fn a_damaged_or_old_file_is_no_index() {
    let (d, data) = folder();
    let file = store_file(data.path(), d.path());
    let ix = CodeIndex::new(d.path(), Some(file.clone()));
    ix.sync(None);
    let bytes = std::fs::read(&file).expect("kept");
    for bad in [b"garbage".to_vec(), bytes[..bytes.len() / 2].to_vec(), [b"CAIX".as_slice(), &[9, 0, 0, 0]].concat()] {
        std::fs::write(&file, bad).expect("w");
        let ix = CodeIndex::new(d.path(), Some(file.clone()));
        ix.load();
        assert_eq!(ix.state().files, 0);
        assert!(ix.sync(None).changed, "read again from the folder");
        assert_eq!(ix.state().files, 1);
    }
}

#[test]
fn changed_removed_and_secret_files() {
    let (d, _data) = folder();
    let ix = CodeIndex::new(d.path(), None);
    ix.sync(None);
    std::fs::write(d.path().join("src/run.rs"), "pub fn walk_tools(a: u8) {}\n").expect("w");
    std::fs::write(d.path().join("src/keys.ts"), "const k = 'sk-abcdefghijklmnopqrstuvwxyz0123';\n").expect("w");
    std::fs::write(d.path().join("src/secrets.py"), "def token(): pass\n").expect("w");
    std::fs::write(d.path().join("src/b.py"), "def b(): pass\n").expect("w");
    assert!(ix.sync(None).changed);
    assert_eq!(ix.entry("src/run.rs").expect("run").symbols[0].name, "walk_tools");
    for secret in ["src/keys.ts", "src/secrets.py"] {
        let e = ix.entry(secret).expect("kept as a secret's");
        assert!(e.secret && e.symbols.is_empty() && e.words.is_empty() && e.names.is_empty(), "{secret}");
    }
    assert_eq!(ix.state().files, 2);
    std::fs::remove_file(d.path().join("src/b.py")).expect("rm");
    assert!(ix.sync(None).changed);
    assert!(ix.entry("src/b.py").is_none());
    // Off, the folder is not looked at.
    ix.set_off(true);
    std::fs::write(d.path().join("src/c.py"), "def c(): pass\n").expect("w");
    assert!(!ix.sync(None).changed && ix.entry("src/c.py").is_none() && ix.state().off);
    ix.set_off(false);
    assert!(ix.rebuild().changed && ix.entry("src/c.py").is_some());
}

#[test]
fn a_sync_out_of_time_keeps_what_it_did_not_reach() {
    let (d, _data) = folder();
    let ix = CodeIndex::new(d.path(), None);
    ix.sync(None);
    std::fs::write(d.path().join("src/run.rs"), "fn changed() {}\n").expect("w");
    let s = ix.sync(Some(Duration::ZERO));
    assert!(!s.whole && !ix.state().whole);
    assert_eq!(ix.entry("src/run.rs").expect("kept").symbols[0].name, "run_tools");
    assert!(ix.sync(None).whole);
    assert_eq!(ix.entry("src/run.rs").expect("read").symbols[0].name, "changed");
}

#[test]
fn one_index_per_folder_and_place() {
    let (d, data) = folder();
    let a = shared(d.path(), Some(data.path()));
    assert!(Arc::ptr_eq(&a, &shared(d.path(), Some(data.path()))));
    assert!(!Arc::ptr_eq(&a, &shared(d.path(), None)));
    assert_eq!(a.file(), Some(store_file(data.path(), d.path()).as_path()));
    assert!(store_file(data.path(), d.path()).to_string_lossy().ends_with(".bin"));
}
