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

/// The provider apps on PATH are listed with their version and whether the person is signed in inside each, in
/// Code Arena's words only (never the app's, which may name the account), and on only when the person's own settings
/// say so: a project's cannot.
#[cfg(unix)]
#[test]
fn doctor_lists_the_provider_apps_without_their_words() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().expect("home");
    let bin = tempfile::tempdir().expect("bin");
    let project = tempfile::tempdir().expect("project");
    let fake = |name: &str, script: &str| {
        let p = bin.path().join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{script}\n")).expect("write");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    };
    fake(
        "codex",
        r#"case "$1 $2" in
  "--version ") echo "codex-cli 0.99.0";;
  "login status") echo "Logged in as someone@example.com"; exit 0;;
esac"#,
    );
    fake("copilot", r#"echo "1.0.3""#);
    std::fs::create_dir_all(home.path().join("config")).expect("mkdir");
    std::fs::write(home.path().join("config/settings.json"), r#"{"apps.enabled": ["codex"]}"#).expect("settings");
    std::fs::create_dir_all(project.path().join(".code-arena")).expect("mkdir");
    std::fs::write(project.path().join(".code-arena/settings.json"), r#"{"apps.enabled": ["copilot"]}"#)
        .expect("settings");
    let out = Command::new(env!("CARGO_BIN_EXE_code-arena"))
        .env("CODE_ARENA_HOME", home.path())
        .env("NO_COLOR", "1")
        .env("PATH", format!("{}:/usr/bin:/bin", bin.path().display()))
        .env_remove("ARENA_URL")
        .env_remove("ARENA_API_KEY")
        .arg("--cd")
        .arg(project.path())
        .arg("doctor")
        .output()
        .expect("runs");
    let said = String::from_utf8_lossy(&out.stdout);
    let line = |name: &str| said.lines().find(|l| l.trim_start().starts_with(name)).unwrap_or_default().to_string();
    let codex = line("codex ");
    assert!(codex.contains("codex-cli 0.99.0") && codex.contains("signed in") && codex.ends_with("· on"), "{said}");
    assert!(!said.contains("someone@example.com"), "{said}");
    assert!(line("copilot ").contains("off (turn on"), "a project cannot turn an app on: {said}");
    assert!(line("claude-code ").contains("not found on PATH"), "{said}");
}

#[tokio::test]
async fn doctor_says_where_core_intel_is_and_who_said_so() {
    let server = wiremock::MockServer::start().await;
    let at = format!("{}/argus/mcp", server.uri());
    wiremock::Mock::given(wiremock::matchers::path("/api/info"))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({"coreIntelUrl": at})))
        .mount(&server)
        .await;
    let home = tempfile::tempdir().expect("home");
    let project = tempfile::tempdir().expect("project");
    let out = Command::new(env!("CARGO_BIN_EXE_code-arena"))
        .env("CODE_ARENA_HOME", home.path())
        .env("NO_COLOR", "1")
        .env("ARENA_URL", server.uri())
        .env_remove("ARENA_API_KEY")
        .env_remove("ARENA_CORE_INTEL_URL")
        .arg("--cd")
        .arg(project.path())
        .arg("doctor")
        .output()
        .expect("runs");
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains(&format!("core      {at} (as Arena gives it)")), "{said}");
}
