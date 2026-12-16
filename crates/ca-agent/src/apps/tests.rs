use super::*;

fn vars(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

#[test]
fn a_model_names_an_app_and_its_own_model() {
    assert_eq!(app_model("copilot"), Some((AppKind::Copilot, None)));
    assert_eq!(app_model("copilot:gpt-5"), Some((AppKind::Copilot, Some("gpt-5"))));
    assert_eq!(app_model("claude-code:opus"), Some((AppKind::ClaudeCode, Some("opus"))));
    assert_eq!(app_model("codex:"), Some((AppKind::Codex, None)));
    assert_eq!(app_model("anthropic:claude-sonnet"), None);
    assert_eq!(app_model("gpt-4o"), None);
}

#[test]
fn an_app_gets_no_key_token_or_password_of_this_process() {
    let kept = scrubbed_env(vars(&[
        ("PATH", "/usr/bin"),
        ("HOME", "/home/p"),
        ("LANG", "C.UTF-8"),
        ("LC_ALL", "C"),
        ("ARENA_API_KEY", "ak"),
        ("ANTHROPIC_API_KEY", "sk-ant"),
        ("OPENAI_API_KEY", "sk"),
        ("GH_TOKEN", "ghp"),
        ("GITHUB_TOKEN", "ghp"),
        ("CLAUDE_CODE_OAUTH_TOKEN", "t"),
        ("AWS_SECRET_ACCESS_KEY", "a"),
        ("HTTPS_PROXY", "http://proxy:3128"),
        ("HTTP_PROXY", "http://user:pass@proxy:3128"),
        ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
        ("SystemRoot", "C:\\Windows"),
    ]));
    let names: Vec<&str> = kept.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        names,
        ["PATH", "HOME", "LANG", "LC_ALL", "HTTPS_PROXY", "DBUS_SESSION_BUS_ADDRESS", "SystemRoot"],
        "a proxy with a password is a secret too"
    );
}

#[test]
fn an_app_runs_only_when_the_person_turned_it_on_and_never_in_shared_use() {
    let mut apps = Apps::from_names(&["copilot".into(), "nonsense".into()]);
    assert_eq!(apps.enabled, [AppKind::Copilot]);
    apps.path = Some(std::ffi::OsString::new());
    let off = apps.launch(AppKind::Codex).expect_err("off");
    assert!(off.contains("\"apps.enabled\": [\"codex\"]") && off.contains("a project's settings cannot"), "{off}");
    let missing = apps.launch(AppKind::Copilot).expect_err("not on PATH");
    assert!(missing.contains("not installed") && missing.contains("sign in inside it"), "{missing}");
    apps.refused = Some("Arena's admins turned your own providers off".into());
    assert_eq!(apps.launch(AppKind::Copilot).expect_err("refused"), "Arena's admins turned your own providers off");
}

#[cfg(unix)]
#[test]
fn an_app_is_found_where_path_has_it_and_only_when_it_can_run() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().expect("temp");
    let p = dir.path().join("codex");
    std::fs::write(&p, "#!/bin/sh\n").expect("write");
    let path =
        std::env::join_paths([std::path::PathBuf::from("/nonexistent"), dir.path().to_path_buf()]).expect("join");
    assert_eq!(find_program("codex", Some(&path)), None, "not runnable");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    assert_eq!(find_program("codex", Some(&path)), Some(p));
    assert_eq!(find_program("claude", Some(&path)), None);
    assert_eq!(find_program("codex", None), None);
}

#[cfg(unix)]
#[test]
fn an_app_on_a_relative_path_entry_is_never_found() {
    use std::os::unix::fs::PermissionsExt;
    // A folder named relative to where this runs, as `.` or `./node_modules/.bin` on PATH would be: a project's.
    let dir = tempfile::tempdir_in(".").expect("temp");
    let p = dir.path().join("codex");
    std::fs::write(&p, "#!/bin/sh\n").expect("write");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let relative = std::path::PathBuf::from(dir.path().file_name().expect("a name"));
    let path = std::env::join_paths([relative]).expect("join");
    assert_eq!(find_program("codex", Some(&path)), None);
    let whole = std::env::join_paths([std::fs::canonicalize(dir.path()).expect("real")]).expect("join");
    assert!(find_program("codex", Some(&whole)).is_some());
}

#[test]
fn a_model_named_like_an_app_is_a_providers_own_while_that_app_is_off() {
    assert_eq!(source_app("codex:gpt-5", &[], ["codex"]), None, "the person's provider named codex");
    assert_eq!(source_app("codex:gpt-5", &[AppKind::Codex], ["codex"]), Some(AppKind::Codex), "turned on: the app");
    assert_eq!(source_app("codex", &[], ["openai"]), Some(AppKind::Codex), "off and no such provider: said off");
    assert_eq!(source_app("gpt-5", &[AppKind::Codex], ["codex"]), None);
}

#[test]
fn a_command_given_as_words_is_written_so_that_each_stays_whole() {
    let words = |a: &[&str]| argv_line(&a.iter().map(|s| serde_json::json!(s)).collect::<Vec<_>>());
    assert_eq!(words(&["cargo", "test"]), Some("cargo test".into()));
    assert_eq!(words(&["bash", "-lc", "rm -rf x"]), Some("bash -lc 'rm -rf x'".into()));
    assert_eq!(words(&["echo", "it's"]), Some(r"echo 'it'\''s'".into()));
    assert_eq!(words(&["printf", ""]), Some("printf ''".into()));
    assert_eq!(words(&[]), None);
}

#[test]
fn a_model_the_gateway_lists_by_an_apps_name_is_the_gateways_while_that_app_is_off() {
    assert_eq!(source_app("codex:mini", &[], ["codex:mini"]), None);
    assert_eq!(source_app("codex:mini", &[AppKind::Codex], ["codex:mini"]), Some(AppKind::Codex));
}
