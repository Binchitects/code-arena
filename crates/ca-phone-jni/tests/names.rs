//! The `native` lines of Engine.java held against the names the built library gives out: Java looks each up by its name
//! the first time it is called, and a wrong one would be seen on a phone alone. On Linux, where `nm` reads the library
//! cargo has built beside this program.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The names a library gives out to Java.
fn given(library: &Path) -> BTreeSet<String> {
    let out = Command::new("nm").args(["-D", "--defined-only"]).arg(library).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split_whitespace().last())
        .filter(|n| n.starts_with("Java_"))
        .map(str::to_string)
        .collect()
}

/// The names of the library built with this program's features: cargo builds it before the crate's tests. Where it lies
/// depends on cargo's version: beside this program, or in a folder of its own next to this program's. The newest is the
/// one of now, as a change to its names builds it anew.
fn library() -> BTreeSet<String> {
    let me = std::env::current_exe().unwrap();
    let mut found: Vec<PathBuf> = Vec::new();
    for dir in me.ancestors().skip(1).take(3) {
        found.push(dir.join("libca_phone_jni.so"));
        let beside = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path().join("out/libca_phone_jni.so"));
        found.extend(beside);
    }
    let when = |p: &PathBuf| p.metadata().and_then(|m| m.modified()).ok();
    found.retain(|p| when(p).is_some());
    found.sort_by_key(|p| std::cmp::Reverse(when(p)));
    let for_test = |names: &BTreeSet<String>| names.iter().any(|n| n.ends_with("ForTest"));
    let ours = found.iter().map(|p| given(p)).find(|names| for_test(names) == cfg!(feature = "for-test"));
    ours.unwrap_or_else(|| panic!("no libca_phone_jni.so near {}", me.display()))
}

#[test]
fn java_finds_each_of_its_functions_in_the_library() {
    let java =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../android/app/src/main/java/codearena/shell/Engine.java");
    let text = std::fs::read_to_string(java).unwrap();
    let asked: BTreeSet<String> = text
        .lines()
        .filter(|l| l.contains(" native ") && !l.trim_start().starts_with(['*', '/']))
        .map(|l| l.split('(').next().unwrap().rsplit(' ').next().unwrap())
        .filter(|n| cfg!(feature = "for-test") || !n.ends_with("ForTest"))
        .map(|n| format!("Java_codearena_shell_Engine_{n}"))
        .collect();
    assert_eq!(asked.len(), if cfg!(feature = "for-test") { 7 } else { 5 }, "{asked:?}");
    assert_eq!(asked, library());
}
