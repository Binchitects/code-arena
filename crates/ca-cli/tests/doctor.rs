//! `code-arena doctor` reads the folder's set-up as a session started there would.

use std::process::Command;

#[test]
fn doctor_checks_the_repository_of_the_folder_it_is_given() {
    let home = tempfile::tempdir().expect("home");
    let repo = tempfile::tempdir().expect("repo");
    let write = |rel: &str, text: &str| {
        let p = repo.path().join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    };
    write(".git/HEAD", "ref: refs/heads/main\n");
    write("src/lib.rs", "");
    write(".code-arena/agents/team/reader.md", "---\ndescription: Reads\ntools: Read, Grep\n---\nRead.\n");
    write("ARENA.md", "Rules.\n");
    // A folder's second file is not read, so not counted.
    write("AGENTS.md", &"rule\n".repeat(3_000));
    let elsewhere = tempfile::tempdir().expect("elsewhere");
    let out = Command::new(env!("CARGO_BIN_EXE_code-arena"))
        .env("CODE_ARENA_HOME", home.path())
        .env("NO_COLOR", "1")
        .env_remove("ARENA_URL")
        .env_remove("ARENA_API_KEY")
        .current_dir(elsewhere.path())
        .arg("--cd")
        .arg(repo.path().join("src"))
        .arg("doctor")
        .output()
        .expect("runs");
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("it runs with no tools"), "{said}");
    assert!(said.contains("instructions 7"), "{said}");
}
