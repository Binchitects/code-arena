//! What `validate` says of a skill's front matter keys: the unknown, the idle, the wrong; and nothing of a clean set.

use ca_agent::library::{Source, keep_builtin};
use ca_agent::validate::{Level, check};

fn put(dir: &std::path::Path, rel: &str, text: &str) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

fn say(dir: &std::path::Path) -> Vec<String> {
    let r = check(&[Source { label: "yours".into(), dir: dir.to_path_buf() }], &[], &[]);
    r.findings.iter().filter(|f| f.level == Level::Warning || f.level == Level::Error).map(|f| f.what.clone()).collect()
}

#[test]
fn unknown_idle_and_wrong_keys_are_said_and_the_known_ones_are_not() {
    let d = tempfile::tempdir().expect("temp");
    put(
        d.path(),
        "skills/odd/SKILL.md",
        "---\nname: odd\ndescription: Odd one\ncolour: red\nallowed-tools: [read_file]\nmodel: small\ncontext: sideways\ndisable-model-invocation: maybe\nparameters:\n  - { name: a }\n  - { name: a }\n---\nBody {{a}}.",
    );
    let said = say(d.path());
    let has = |part: &str| said.iter().any(|w| w.contains(part));
    assert!(has("`colour:` is not a key"), "{said:?}");
    assert!(has("`allowed-tools:` has an effect only with `context: fork`"), "{said:?}");
    assert!(has("`model:` has an effect only with `context: fork`"), "{said:?}");
    assert!(has("`context:` is \"sideways\""), "{said:?}");
    assert!(has("`disable-model-invocation:` is \"maybe\""), "{said:?}");
    assert!(has("parameter \"a\" is declared twice"), "{said:?}");
    assert!(!has("`name:`") && !has("`description:`") && !has("`parameters:` declares none"), "{said:?}");
}

#[test]
fn a_clean_set_has_no_findings_not_for_arenas_keys_nor_for_nested_ones_nor_for_the_built_in_skills() {
    let d = tempfile::tempdir().expect("temp");
    put(
        d.path(),
        "skills/tidy/SKILL.md",
        "---\nname: tidy\ntitle: Tidy\ndescription: Tidies\nlearned: 2026-12-01\nupdated: 2026-12-02\nsessions: 3\nwhen_to_use: when messy\nargument-hint: [where]\nuser-invocable: true\nmetadata:\n  author: someone\n  version: 2\nparameters:\n  - name: where\n    description: the place\n    required: false\n---\nTidy {{where}}.",
    );
    assert_eq!(say(d.path()), Vec::<String>::new());
    let data = tempfile::tempdir().expect("temp");
    keep_builtin(data.path(), &[], true).expect("kept");
    let built = data.path().join("builtin-skills");
    let r = check(&[Source { label: "built in".into(), dir: built }], &[], &[]);
    let bad: Vec<String> = r.findings.iter().map(|f| format!("{}: {}", f.path.display(), f.what)).collect();
    assert!(bad.is_empty(), "{bad:?}");
}
