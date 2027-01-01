use super::*;

fn source(dir: &Path) -> Vec<Source> {
    vec![Source { label: "yours".into(), dir: dir.to_path_buf() }]
}

fn write(dir: &Path, name: &str, text: &str) {
    let d = dir.join("skills").join(name);
    std::fs::create_dir_all(&d).expect("dir");
    std::fs::write(d.join("SKILL.md"), text).expect("write");
}

const SHIP: &str = "---\nname: ship\ndescription: How this project cuts a release and tags a version.\nparameters:\n  - { name: version, description: \"the tag\", required: false, default: \"next\" }\n---\nCut the release {{version}}. The script is ${SKILL_DIR}/tag.sh and it runs the checks first.\n\nRun the checks before tagging so that a broken tree never gets a version number.\n\nRun the checks before tagging so that a broken tree never gets a version number.\n\n\n\nPush the tag last.   \n";
const RELEASE: &str = "---\nname: release\ndescription: How this project cuts a release and tags a version, with notes.\nparameters:\n  - { name: version }\n---\nCut the release {{version}}. The script is ${SKILL_DIR}/tag.sh and it runs the checks first.\n\nWrite the release notes from the merged pull requests since the last tag.\n";
const OTHER: &str = "---\nname: pets\ndescription: Feeds the desk pet.\n---\nThe pet eats at noon.\n";

fn docs(d: &Path) -> Vec<SkillDoc> {
    write(d, "ship", SHIP);
    write(d, "release", RELEASE);
    write(d, "pets", OTHER);
    let mut usage = BTreeMap::new();
    usage.insert("ship".to_string(), Use { count: 9, last: 1_700_000_000 });
    usage.insert("release".to_string(), Use { count: 1, last: 1_600_000_000 });
    read_docs(&source(d), &usage)
}

fn snapshot(d: &Path) -> Vec<(String, Vec<u8>)> {
    let mut v = Vec::new();
    for e in std::fs::read_dir(d.join("skills")).expect("dir").flatten() {
        v.push((
            e.file_name().to_string_lossy().into_owned(),
            std::fs::read(e.path().join("SKILL.md")).unwrap_or_default(),
        ));
    }
    v.sort();
    v
}

#[test]
fn only_the_persons_and_the_projects_skills_are_read() {
    let d = tempfile::tempdir().expect("t");
    let other = tempfile::tempdir().expect("t");
    write(d.path(), "ship", SHIP);
    write(other.path(), "arena-one", OTHER);
    let sources = vec![
        Source { label: "yours".into(), dir: d.path().into() },
        Source { label: "Arena's".into(), dir: other.path().into() },
        Source { label: "built in".into(), dir: other.path().into() },
    ];
    let names: Vec<String> = read_docs(&sources, &BTreeMap::new()).into_iter().map(|d| d.name).collect();
    assert_eq!(names, vec!["ship"]);
}

#[test]
fn overlapping_skills_merge_into_the_one_used_most_with_where_they_came_from() {
    let d = tempfile::tempdir().expect("t");
    let docs = docs(d.path());
    let p = plan(&docs, &Options { shrink: false, ..Options::default() }, 1_800_000_000);
    assert_eq!(p.changes.len(), 1, "{p:?}");
    let c = &p.changes[0];
    assert_eq!(
        (c.kind, c.ids.as_slice(), c.keep.as_deref()),
        (Kind::Merge, &["ship".to_string(), "release".to_string()][..], Some("ship"))
    );
    let into = c.into.as_deref().expect("text");
    assert!(into.contains("metadata: merged_from=release on 2027-01-15"), "{into}");
    assert!(into.contains("## From release") && into.contains("Write the release notes"), "{into}");
    // What the other already said is not said twice.
    assert_eq!(into.matches("Cut the release").count(), 1, "{into}");
    assert!(keeps(&docs[1].text, into) || keeps(&docs.iter().find(|d| d.name == "ship").expect("s").text, into));
    assert!(!p.changes.iter().any(|c| c.ids.contains(&"pets".to_string())));
}

#[test]
fn a_plan_changes_nothing_and_makes_no_backup() {
    let d = tempfile::tempdir().expect("t");
    let docs = docs(d.path());
    let before = snapshot(d.path());
    let _ = plan(&docs, &Options::default(), 1_800_000_000);
    assert_eq!(snapshot(d.path()), before);
    assert!(!backups_dir(&d.path().join("data")).exists());
}

#[test]
fn apply_backs_up_first_and_undo_restores_every_byte() {
    let d = tempfile::tempdir().expect("t");
    let data = d.path().join("data");
    let docs = docs(d.path());
    let before = snapshot(d.path());
    let p = plan(&docs, &Options::default(), 1_800_000_000);
    let done = apply(&docs, &data, &p, None, 42).expect("apply");
    assert_eq!(done.applied, 1, "{done:?}");
    assert!(backups_dir(&data).join(&done.backup).join("manifest.json").is_file());
    assert!(!d.path().join("skills/release").exists());
    let now = std::fs::read_to_string(d.path().join("skills/ship/SKILL.md")).expect("r");
    assert!(now.contains("## From release") && now.starts_with("---\nname: ship\n"));
    assert_ne!(snapshot(d.path()), before);
    assert_eq!(undo(&data, &done.backup).expect("undo"), 2);
    assert_eq!(snapshot(d.path()), before);
}

#[test]
fn trimming_never_touches_the_front_matter_or_a_parameter() {
    let d = tempfile::tempdir().expect("t");
    write(d.path(), "ship", SHIP);
    let docs = read_docs(&source(d.path()), &BTreeMap::new());
    let p = plan(&docs, &Options { merge: false, ..Options::default() }, 0);
    assert_eq!(p.changes.len(), 1, "{p:?}");
    let into = p.changes[0].into.as_deref().expect("trimmed");
    let (old_head, old_body) = split(SHIP);
    let (new_head, new_body) = split(into);
    assert_eq!(new_head, old_head, "front matter byte for byte");
    assert!(new_body.contains("{{version}}") && new_body.contains("${SKILL_DIR}"));
    assert_eq!(new_body.matches("Run the checks before tagging").count(), 1);
    assert!(new_body.len() < old_body.len() && !new_body.contains("\n\n\n") && !new_body.contains("last.   "));
    assert_eq!(crate::skill_expand::parse_params(into), crate::skill_expand::parse_params(SHIP));
    assert!(p.changes[0].saves > 0 && p.after < p.before);
}

#[test]
fn a_change_that_would_lose_a_parameter_or_a_line_of_the_front_matter_is_refused() {
    assert!(keeps(SHIP, SHIP));
    assert!(!keeps(SHIP, &SHIP.replace("parameters:\n", "")), "a line of the front matter gone");
    assert!(!keeps(SHIP, &SHIP.replace("{{version}}", "the version")), "a placeholder gone");
    assert!(!keeps(SHIP, "Cut it.\n"), "front matter gone");
    let d = tempfile::tempdir().expect("t");
    let docs = docs(d.path());
    let mut p = plan(&docs, &Options { merge: false, shrink: true, ..Options::default() }, 0);
    let c = p.changes.iter_mut().find(|c| c.ids == ["ship"]).expect("ship");
    c.into = Some("---\nname: ship\n---\nno parameters\n".into());
    let done = apply(&docs, &d.path().join("data"), &p, None, 1).expect("apply");
    assert_eq!(done.applied, 0);
    assert!(done.skipped[0].contains("lose front matter or a parameter"), "{done:?}");
    assert_eq!(std::fs::read_to_string(d.path().join("skills/ship/SKILL.md")).expect("r"), SHIP);
}

#[test]
fn a_summary_is_taken_only_when_shorter_and_with_its_placeholders() {
    let d = tempfile::tempdir().expect("t");
    let long = format!(
        "---\nname: big\ndescription: Big one.\nparameters: [topic]\n---\nAbout {{{{topic}}}}. {}\n",
        "Many details follow here. ".repeat(300).trim_end()
    );
    write(d.path(), "big", &long);
    let docs = read_docs(&source(d.path()), &BTreeMap::new());
    let mut p = plan(&docs, &Options::default(), 0);
    assert_eq!((p.changes.len(), p.changes[0].kind, p.changes[0].into.is_none()), (1, Kind::Summarise, true));
    assert!(!set_summary(&mut p, &docs, 0, "No placeholder here."));
    assert!(!set_summary(&mut p, &docs, 0, &"long ".repeat(3000)));
    assert!(set_summary(&mut p, &docs, 0, "About {{topic}}. Details in short."));
    let into = p.changes[0].into.as_deref().expect("set");
    assert!(into.starts_with("---\nname: big\ndescription: Big one.\nparameters: [topic]\n---\n"));
    assert!(p.changes[0].saves > 1000);
}

#[test]
fn an_exact_copy_is_dropped_and_an_unused_skill_only_when_asked() {
    let d = tempfile::tempdir().expect("t");
    write(d.path(), "pets", OTHER);
    write(d.path(), "pets-copy", &OTHER.replace("name: pets", "name: pets-copy"));
    write(d.path(), "old", "---\nname: old\ndescription: Something nobody needs anymore.\n---\nNever.\n");
    let mut usage = BTreeMap::new();
    usage.insert("old".to_string(), Use { count: 1, last: 1_000_000_000 });
    let docs = read_docs(&source(d.path()), &usage);
    let p = plan(&docs, &Options::default(), 1_800_000_000);
    assert_eq!(p.changes.len(), 1);
    assert_eq!((p.changes[0].kind, p.changes[0].keep.as_deref()), (Kind::Drop, Some("pets")));
    let p = plan(&docs, &Options { drop_unused: Some(60), ..Options::default() }, 1_800_000_000);
    assert!(
        p.changes.iter().any(|c| c.kind == Kind::Drop && c.ids == ["old"] && c.reason.contains("not used for")),
        "{p:?}"
    );
}

#[test]
fn a_skill_with_files_beside_it_or_other_parameters_is_never_merged_away() {
    let d = tempfile::tempdir().expect("t");
    write(d.path(), "ship", SHIP);
    write(d.path(), "release", &RELEASE.replace("{ name: version }", "{ name: version }\n  - { name: extra }"));
    let docs_a = read_docs(&source(d.path()), &BTreeMap::new());
    let p = plan(&docs_a, &Options { shrink: false, ..Options::default() }, 0);
    // `release` asks for a parameter `ship` lacks, so `ship` cannot stand for both when it is the one that stays; the
    // other way round it can.
    assert!(
        p.changes.iter().all(|c| c.kind != Kind::Merge || c.keep.as_deref() == Some("release") || c.ids.len() == 1),
        "{p:?}"
    );
    std::fs::write(d.path().join("skills/release/notes.md"), "beside").expect("w");
    let docs_b = read_docs(&source(d.path()), &BTreeMap::new());
    assert!(plan(&docs_b, &Options { shrink: false, ..Options::default() }, 0).is_empty());
}

#[test]
fn the_day_is_worked_out_from_unix_seconds() {
    assert_eq!(day(0), "1970-01-01");
    assert_eq!(day(1_700_000_000), "2023-11-14");
    assert_eq!(day(1_800_000_000), "2027-01-15");
    assert_eq!(day(951_782_400), "2000-02-29");
}
