//! Skill front matter v2, the filled body, the note's budget, and the skill tool's args and query.

use super::*;
use crate::skill_record::{SkillRecord, read_usage, usage_path};

fn put(dir: &Path, rel: &str, text: &str) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

fn src(label: &str, dir: &Path) -> Source {
    Source { label: label.into(), dir: dir.to_path_buf() }
}

fn ctx(root: &Path) -> Context {
    let ws = ca_workspace::Workspace::open(root, &[]).expect("ws");
    Context::new(Arc::new(ws), None, std::time::Duration::from_secs(5))
}

#[test]
fn a_built_in_skills_placeholders_are_filled_for_the_person_and_for_the_model() {
    let d = tempfile::tempdir().expect("temp");
    let (repo, config, data) = (d.path().join("repo"), d.path().join("config"), d.path().join("data"));
    std::fs::create_dir_all(&repo).expect("mk");
    keep_builtin(&data, &[], true).expect("kept");
    let srcs = sources(&repo, &config, None, Some(&data), &Default::default());
    let lib = load(&srcs);
    // 35 built-in skills, each with a parameter declared (they were never filled before).
    assert!(crate::builtin_skills::ALL.len() >= 35);
    assert!(lib.skills.iter().all(|k| !k.parameters.is_empty()), "every built-in declares parameters");
    let said = lib.slash("/debug the login fails on Tuesdays").expect("slash");
    assert!(said.contains("Debug the login fails on Tuesdays systematically"), "{said}");
    assert!(!said.contains("{{"), "{said}");
    let default = lib.slash("/debug").expect("slash");
    assert!(default.contains("Debug the problem described in this conversation systematically"), "{default}");
    assert!(!default.contains("The request:"));
    // The model's tool, with args.
    let t = SkillTool::new(srcs);
    let o = futures_block(t.run(json!({"name": "debug", "args": "the cache"}), &ctx(&repo)));
    assert!(o.text.contains("Debug the cache systematically"), "{}", o.text);
}

fn futures_block<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread().build().expect("rt").block_on(f)
}

#[test]
fn the_optional_keys_are_read_and_an_old_skill_has_the_defaults() {
    let d = tempfile::tempdir().expect("temp");
    put(
        d.path(),
        "skills/full/SKILL.md",
        "---\nname: full\ndescription: Does it\nwhen_to_use: When asked to do it\nargument-hint: [what]\ndisable-model-invocation: true\nuser-invocable: false\nallowed-tools: [Bash(git:*), read_file]\nmodel: small\ncontext: fork\nagent: explore\npaths:\n  - src/**\n  - docs/**\nparameters:\n  - { name: what, default: \"it\" }\n---\nBody {{what}}.",
    );
    put(d.path(), "skills/old/SKILL.md", "---\nname: old\ndescription: Old way\n---\nBody.");
    let lib = load(&[src("yours", d.path())]);
    let full = lib.skills.iter().find(|k| k.name == "full").expect("full");
    assert_eq!(full.when_to_use, "When asked to do it");
    assert_eq!(full.argument_hint, "what");
    assert!(full.disable_model_invocation && !full.user_invocable);
    assert_eq!(full.allowed_tools, vec!["Bash(git:*)", "read_file"]);
    assert_eq!(
        (full.model.as_deref(), full.context.as_deref(), full.agent.as_deref()),
        (Some("small"), Some("fork"), Some("explore"))
    );
    assert_eq!(full.paths, vec!["src/**", "docs/**"]);
    assert_eq!(full.parameters.len(), 1);
    assert_eq!(full.description, "Does it");
    let old = lib.skills.iter().find(|k| k.name == "old").expect("old");
    assert!(!old.disable_model_invocation && old.user_invocable);
    assert!(old.parameters.is_empty() && old.paths.is_empty() && old.model.is_none());
    // The old skill reads and renders as it did.
    assert!(lib.slash("/old now").expect("slash").ends_with("Body.\n\nnow\n</skill>\n\nThe request: now"));
}

#[test]
fn a_skill_the_model_may_not_load_is_left_out_of_every_listing_and_refused_but_the_person_has_it() {
    let d = tempfile::tempdir().expect("temp");
    put(
        d.path(),
        "skills/secret/SKILL.md",
        "---\nname: secret\ndescription: Only by hand\ndisable-model-invocation: true\n---\nDo the thing {{x}}.\nparameters-less",
    );
    put(d.path(), "skills/open/SKILL.md", "---\nname: open\ndescription: Open to all\n---\nOpen.");
    let srcs = vec![src("yours", d.path())];
    let lib = load(&srcs);
    let note = lib.skills_note().expect("note");
    assert!(note.contains("- open: Open to all") && !note.contains("secret"), "{note}");
    assert!(lib.slash("/secret").expect("the person's /name works").contains("Do the thing"));
    let t = SkillTool::new(srcs);
    let c = ctx(d.path());
    let refused = futures_block(t.run(json!({"name": "secret"}), &c));
    assert!(refused.is_error && refused.text.contains("for the person"), "{}", refused.text);
    let missing = futures_block(t.run(json!({"name": "nope"}), &c));
    assert!(missing.is_error && missing.text.contains("open") && !missing.text.contains("secret"), "{}", missing.text);
    let found = futures_block(t.run(json!({"query": "only by hand"}), &c));
    assert!(!found.text.contains("secret"), "{}", found.text);
    // Only a disabled skill: no note at all.
    let only =
        Library { skills: lib.skills.iter().filter(|k| k.name == "secret").cloned().collect(), ..Default::default() };
    assert!(only.skills_note().is_none());
}

#[test]
fn the_notes_size_follows_the_window_and_the_setting() {
    assert_eq!(list_chars(0, 16_384, 3.5), 2_293);
    assert_eq!(list_chars(0, 262_144, 3.5), 8_000);
    assert_eq!(list_chars(0, 4_096, 3.5), 1_500);
    assert_eq!(list_chars(0, 32_768, 3.5), 4_587);
    assert_eq!(list_chars(3_000, 16_384, 3.5), 3_000);
    assert_eq!(list_chars(-5, 262_144, 3.5), 8_000);
}

#[test]
fn over_its_size_the_note_drops_arenas_lines_first_then_plugins_then_yours_then_the_projects() {
    let mk = |n: &str, source: &str| Skill {
        name: n.into(),
        description: format!("{n} {}", "word ".repeat(30)),
        path: PathBuf::from(format!("{n}/SKILL.md")),
        source: source.into(),
        when_to_use: String::new(),
        argument_hint: String::new(),
        disable_model_invocation: false,
        user_invocable: true,
        allowed_tools: vec![],
        model: None,
        context: None,
        agent: None,
        paths: vec![],
        parameters: vec![],
    };
    let lib = Library {
        skills: vec![
            mk("proj-a", "this project (.code-arena)"),
            mk("proj-b", "this project (.code-arena)"),
            mk("mine-a", "yours"),
            mk("plug-a", "the plugin x"),
            mk("arna-a", "Arena's"),
            mk("arna-b", "Arena's"),
            mk("builtin-a", BUILT_IN),
        ],
        ..Default::default()
    };
    let whole = lib.skills_note().expect("note");
    for n in ["proj-a", "proj-b", "mine-a", "plug-a", "arna-a", "arna-b"] {
        assert!(whole.contains(&format!("- {n}:")), "{n}");
    }
    assert!(!whole.contains("more: skill"));
    let line = |n: &str| format!("- {n}: {n} {}\n", "word ".repeat(30)).chars().count();
    let fixed = whole.chars().count() - 6 * line("proj-a");
    // Room for four lines and the "more" line: Arena's two go first.
    let four = lib.skills_note_within(fixed + 4 * line("proj-a") + 40).expect("note");
    assert!(!four.contains("arna-"), "{four}");
    assert!(four.contains("plug-a") && four.contains("mine-a") && four.contains("proj-a") && four.contains("proj-b"));
    assert!(four.contains("+2 more: skill{query}"), "{four}");
    assert!(four.contains("Built-in skills, load with skill: builtin-a"));
    // Room for two: the plugin's and yours go too, the project's stay.
    let two = lib.skills_note_within(fixed + 2 * line("proj-a") + 40).expect("note");
    assert!(
        two.contains("proj-a") && two.contains("proj-b") && !two.contains("mine-a") && !two.contains("plug-a"),
        "{two}"
    );
    assert!(two.contains("+4 more"), "{two}");
    // Room for none: only the header and the built-in names (always kept), and the count.
    let none = lib.skills_note_within(10).expect("note");
    assert!(!none.contains("- ") && none.contains("+6 more") && none.contains("builtin-a"), "{none}");
    assert!(two.chars().count() <= fixed + 2 * line("proj-a") + 40);
}

#[test]
fn a_long_line_is_cut_at_a_thousand_characters_with_when_to_use_after_the_description() {
    let d = tempfile::tempdir().expect("temp");
    put(
        d.path(),
        "skills/long/SKILL.md",
        &format!("---\nname: long\ndescription: {}\nwhen_to_use: Never mind\n---\nx", "d".repeat(1_500)),
    );
    put(d.path(), "skills/short/SKILL.md", "---\nname: short\ndescription: Brief\nwhen_to_use: when brief\n---\nx");
    let note = load(&[src("yours", d.path())]).skills_note().expect("note");
    let long = note.lines().find(|l| l.starts_with("- long")).expect("long");
    assert_eq!(long.chars().count(), 1_000, "the line, without its newline");
    assert!(long.ends_with('…'));
    assert!(note.contains("- short: Brief when brief\n"), "{note}");
}

#[tokio::test]
async fn the_tool_loads_with_args_records_the_skill_counts_it_and_lists_files_two_deep() {
    let d = tempfile::tempdir().expect("temp");
    let data = d.path().join("data");
    put(
        d.path(),
        "skills/ship/SKILL.md",
        "---\nname: ship\ndescription: Ships\nparameters:\n  - { name: tag, default: v0 }\n---\nTag {{tag}} with ${SKILL_DIR}/tag.sh",
    );
    put(d.path(), "skills/ship/scripts/tag.sh", "echo");
    put(d.path(), "skills/ship/notes.md", "n");
    put(d.path(), "skills/ship/scripts/deep/never.txt", "n");
    let rec = SkillRecord::counting_in(&data);
    let t =
        SkillTool { record: rec.clone(), clock: Arc::new(|| 1_234), ..SkillTool::new(vec![src("yours", d.path())]) };
    let c = ctx(d.path());
    let o = t.run(json!({"name": "ship", "args": "v2.3"}), &c).await;
    assert!(!o.is_error, "{}", o.text);
    let base = d.path().join("skills/ship").to_string_lossy().replace('\\', "/");
    assert!(o.text.starts_with(&format!("Tag v2.3 with {base}/tag.sh")), "{}", o.text);
    assert!(o.text.contains(&format!("Base directory: {base}\n")), "{}", o.text);
    assert!(o.text.contains("notes.md, scripts/tag.sh."), "{}", o.text);
    assert!(!o.text.contains("never.txt"));
    let got = rec.list();
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].name.as_str(), got[0].when), ("ship", 1_234));
    assert!(got[0].body.starts_with("Tag v2.3"));
    assert!(rec.skills_in_use_note(5_000).expect("note").contains("Tag v2.3"));
    assert_eq!(read_usage(&usage_path(&data))["ship"].count, 1);
    // Reading a file or searching is not a use.
    t.run(json!({"name": "ship", "file": "notes.md"}), &c).await;
    t.run(json!({"query": "ships"}), &c).await;
    assert_eq!(read_usage(&usage_path(&data))["ship"].count, 1);
    assert!(t.run(json!({"name": "ship", "file": "scripts/../../x"}), &c).await.is_error);
    assert!(t.run(json!({}), &c).await.is_error);
}

#[tokio::test]
async fn query_answers_with_the_top_five_as_name_and_description() {
    let d = tempfile::tempdir().expect("temp");
    for i in 0..8 {
        put(
            d.path(),
            &format!("skills/garden-{i}/SKILL.md"),
            &format!("---\nname: garden-{i}\ndescription: Water the garden bed {i}\n---\nx"),
        );
    }
    put(d.path(), "skills/other/SKILL.md", "---\nname: other\ndescription: Something else\n---\nx");
    let t = SkillTool::new(vec![src("yours", d.path())]);
    let o = t.run(json!({"query": "watering gardens"}), &ctx(d.path())).await;
    let lines: Vec<&str> = o.text.lines().collect();
    assert_eq!(lines.len(), 5, "{}", o.text);
    assert_eq!(lines[0], "garden-0: Water the garden bed 0");
    let none = t.run(json!({"query": "astronomy"}), &ctx(d.path())).await;
    assert!(!none.is_error && none.text.contains("No skill matches"));
}

#[test]
fn a_skill_used_by_the_persons_slash_is_recorded_and_a_command_is_not() {
    let d = tempfile::tempdir().expect("temp");
    put(d.path(), "skills/ship/SKILL.md", "---\nname: ship\ndescription: Ships\n---\nTag it $ARGUMENTS[0].");
    put(d.path(), "commands/hello.md", "Hello.");
    let lib = load(&[src("yours", d.path())]);
    let rec = SkillRecord::default();
    assert!(lib.slash_recorded("/hello", &rec, 5).is_some());
    assert!(rec.list().is_empty());
    let said = lib.slash_recorded("/ship v9 extra", &rec, 7).expect("slash");
    assert!(said.contains("Tag it v9."));
    let got = rec.list();
    assert_eq!((got[0].name.as_str(), got[0].body.as_str(), got[0].when), ("ship", "Tag it v9.", 7));
    assert!(lib.slash_recorded("/nothing", &rec, 8).is_none());
    assert_eq!(rec.list().len(), 1);
}

#[test]
fn a_skill_turned_off_for_a_project_is_unknown_to_the_note_the_tool_and_the_slash_and_back_on_again() {
    let d = tempfile::tempdir().expect("temp");
    let (repo, config, data) = (d.path().join("repo"), d.path().join("config"), d.path().join("data"));
    put(&repo, ".code-arena/skills/ship/SKILL.md", "---\nname: ship\ndescription: Cuts a release.\n---\nShip it.\n");
    put(&repo, ".code-arena/skills/lint/SKILL.md", "---\nname: lint\ndescription: Lints.\n---\nLint it.\n");
    keep_builtin(&data, &[], true).expect("kept");
    let srcs = sources(&repo, &config, None, Some(&data), &Default::default());
    assert!(load(&srcs).skills_note().expect("note").contains("- ship: Cuts a release."));

    // Off in the project: gone for the model's note, the tool and `/ship`; the other skill stays.
    assert!(set_off(&repo.join(".code-arena"), "ship", true).expect("off"));
    assert!(!set_off(&repo.join(".code-arena"), "ship", true).expect("again"), "already off: no change");
    let lib = load(&srcs);
    let note = lib.skills_note().expect("note");
    assert!(!note.contains("ship") && note.contains("- lint: Lints."), "{note}");
    assert!(lib.slash("/ship now").is_none());
    let gone = futures_block(SkillTool::new(srcs.clone()).run(json!({"name": "ship"}), &ctx(&repo)));
    assert!(gone.is_error || !gone.text.contains("Ship it."), "{}", gone.text);

    // Off in the person's folder: off in every project, a built-in skill too; comments and other lines are kept.
    std::fs::create_dir_all(&config).expect("mk");
    std::fs::write(config.join(OFF_FILE), "# mine\ndebug # too noisy\n").expect("write");
    let names = off_names(&srcs);
    assert!(names.contains("ship") && names.contains("debug") && !names.contains("lint"), "{names:?}");
    assert!(!load(&srcs).skills.iter().any(|s| s.name == "debug"));
    assert!(set_off(&config, "review-me", true).expect("add"));
    let kept = std::fs::read_to_string(config.join(OFF_FILE)).expect("read");
    assert!(kept.contains("# mine") && kept.contains("debug # too noisy") && kept.contains("review-me"), "{kept}");

    // A plugin's or Arena's file says nothing of the person's skills.
    let plugin = d.path().join("plugin");
    put(&plugin, OFF_FILE, "lint\n");
    let mut with_plugin = srcs.clone();
    with_plugin.insert(0, src("the plugin x", &plugin));
    assert!(!off_names(&with_plugin).contains("lint"));

    // Back on.
    assert!(set_off(&repo.join(".code-arena"), "ship", false).expect("on"));
    assert!(load(&srcs).skills.iter().any(|s| s.name == "ship"));
    assert!(set_off(&repo, "../x", true).is_err(), "a name that is no skill's is refused");
}

#[test]
fn the_listing_for_the_switch_holds_the_skills_that_are_off_and_nothing_else_does() {
    let d = tempfile::tempdir().expect("temp");
    let (repo, config) = (d.path().join("repo"), d.path().join("config"));
    put(&repo, ".code-arena/skills/ship/SKILL.md", "---\nname: ship\ndescription: Cuts a release.\n---\nShip it.\n");
    let srcs = sources(&repo, &config, None, None, &Default::default());
    assert!(set_off(&repo.join(".code-arena"), "ship", true).expect("off"));
    assert!(!load(&srcs).skills.iter().any(|s| s.name == "ship"));
    let all = load_including_off(&srcs);
    assert!(all.skills.iter().any(|s| s.name == "ship"), "listed, to be turned on again");
    assert!(off_names(&srcs).contains("ship"));
}
