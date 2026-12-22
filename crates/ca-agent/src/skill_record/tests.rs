use super::*;
use crate::library::Skill;

fn skill(name: &str, description: &str, when: &str) -> Skill {
    Skill {
        name: name.into(),
        description: description.into(),
        path: PathBuf::from(format!("{name}/SKILL.md")),
        source: "yours".into(),
        when_to_use: when.into(),
        argument_hint: String::new(),
        disable_model_invocation: false,
        user_invocable: true,
        allowed_tools: vec![],
        model: None,
        context: None,
        agent: None,
        paths: vec![],
        parameters: vec![],
    }
}

fn inv(name: &str, body: &str, when: i64) -> Invoked {
    Invoked { name: name.into(), body: body.into(), when }
}

#[test]
fn a_record_keeps_each_skill_once_in_the_order_it_was_last_loaded() {
    let r = SkillRecord::default();
    r.record("a", "one", 1);
    r.record("b", "two", 2);
    r.record("a", "three", 3);
    let got = r.list();
    assert_eq!(
        got.iter().map(|i| (i.name.as_str(), i.body.as_str(), i.when)).collect::<Vec<_>>(),
        vec![("b", "two", 2), ("a", "three", 3)]
    );
    // The record is shared by its clones.
    let c = r.clone();
    c.record("z", "x", 4);
    assert_eq!(r.list().len(), 3);
    // Not more than the cap of different ones.
    for i in 0..(MOST_KEPT + 10) {
        r.record(&format!("s{i}"), "x", i as i64);
    }
    let l = r.list();
    assert_eq!(l.len(), MOST_KEPT);
    assert_eq!(l.last().expect("last").name, format!("s{}", MOST_KEPT + 9));
}

#[test]
fn the_note_keeps_the_newest_bodies_within_its_size_and_drops_the_oldest_first() {
    let list = vec![inv("old", &"o".repeat(900), 1), inv("mid", &"m".repeat(900), 2), inv("new", &"n".repeat(900), 3)];
    for max in [200usize, 600, 1_000, 2_000, 5_000] {
        let note = skills_in_use_text(&list, max);
        if let Some(n) = &note {
            assert!(n.chars().count() <= max, "{max}: {}", n.chars().count());
        }
    }
    let big = skills_in_use_text(&list, 5_000).expect("note");
    assert!(big.starts_with("Skills in use"));
    let (o, m, n) = (
        big.find("name=\"old\"").expect("old"),
        big.find("name=\"mid\"").expect("mid"),
        big.find("name=\"new\"").expect("new"),
    );
    assert!(o < m && m < n, "oldest first in the text");
    // Each body is at most a quarter of the size: 900 chars do not go whole into 2,000.
    let mid = skills_in_use_text(&list, 2_000).expect("note");
    assert!(!mid.contains(&"n".repeat(900)));
    assert!(mid.contains("(cut)"));
    // Six skills in 1,000 characters: the newest are kept, the oldest are the ones left out.
    let six: Vec<Invoked> = (0..6).map(|i| inv(&format!("s{i}"), &"x".repeat(900), i)).collect();
    let small = skills_in_use_text(&six, 1_000).expect("note");
    assert!(small.chars().count() <= 1_000);
    assert!(small.contains("name=\"s5\"") && small.contains("name=\"s4\"") && small.contains("name=\"s3\""), "{small}");
    assert!(!small.contains("name=\"s0\"") && !small.contains("name=\"s1\""), "{small}");
    assert!(skills_in_use_text(&[], 5_000).is_none());
    assert!(skills_in_use_text(&list, 10).is_none());
    assert!(SkillRecord::default().skills_in_use_note(5_000).is_none());
}

#[test]
fn uses_are_counted_in_a_file_written_whole_and_unused_ones_found_by_the_given_time() {
    let d = tempfile::tempdir().expect("temp");
    let r = SkillRecord::counting_in(d.path());
    let day = 86_400;
    r.record("old", "x", 1_000);
    r.record("old", "x", 2_000);
    r.record("fresh", "x", 100 * day);
    let usage = read_usage(&usage_path(d.path()));
    assert_eq!(usage["old"], Use { count: 2, last: 2_000 });
    assert_eq!(usage["fresh"], Use { count: 1, last: 100 * day });
    // No temporary file is left.
    let left: Vec<String> = std::fs::read_dir(d.path())
        .expect("dir")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, vec!["skills-usage.json"]);
    let names: Vec<String> = ["old", "fresh", "never"].iter().map(|s| s.to_string()).collect();
    let now = 100 * day + 10;
    let got = unused_since(&usage, &names, now, 60);
    assert_eq!(got, vec![("old".to_string(), 99)]);
    // A skill the file does not know is not said; one used on the 60th day is not either.
    assert!(unused_since(&usage, &names, 2_000 + 60 * day, 60).is_empty());
    assert_eq!(unused_lines(d.path(), &names, now), vec!["old: not used for 99 days".to_string()]);
    // An unreadable file counts as none.
    std::fs::write(usage_path(d.path()), "not json").expect("w");
    assert!(unused_lines(d.path(), &names, now).is_empty());
    r.record("old", "x", 3_000);
    assert_eq!(read_usage(&usage_path(d.path()))["old"].count, 1);
}

#[test]
fn a_query_ranks_by_stems_with_the_name_first_and_gives_five_at_most() {
    let mut all = vec![
        skill("review-code", "Reviews a diff for bugs", "when asked to review changes"),
        skill("write-tests", "Writes tests for code", "after a change that lacks tests"),
        skill("release-notes", "Drafts the notes of a release", ""),
        skill("debug", "Finds the cause of a failure", "errors, crashes"),
    ];
    for i in 0..36 {
        all.push(skill(&format!("filler-{i:02}"), "Something about gardening", "plants"));
    }
    let refs: Vec<&Skill> = all.iter().collect();
    let names = |q: &str| rank(&refs, q, 5).iter().map(|k| k.name.clone()).collect::<Vec<_>>();
    assert_eq!(names("reviewing the changes")[0], "review-code");
    assert_eq!(names("tests")[0], "write-tests");
    assert_eq!(names("why does it crash")[0], "debug");
    assert_eq!(names("releases")[0], "release-notes");
    assert!(names("zebra").is_empty());
    assert!(names("   ").is_empty());
    assert_eq!(names("gardening plants").len(), 5);
    // Ties go by name, so the answer does not depend on the order skills were read in.
    let mut rev = refs.clone();
    rev.reverse();
    assert_eq!(rank(&rev, "gardening", 5).iter().map(|k| k.name.clone()).collect::<Vec<_>>(), names("gardening"));
}

/// The searches a model made in live runs, among sixty-nine skills that all speak of a team and its desk and the
/// built-in ones, some of which speak of features and of removing things: the words that many skills share hid the one
/// that fits.
#[test]
fn a_word_that_few_skills_hold_counts_for_more_than_words_that_all_of_them_hold() {
    let mut all: Vec<Skill> = (0..69)
        .map(|i| {
            let what = format!(
                "Reconciling the invoices for the team, step by step, with the checks that the team of the mote{i:02} \
                 desk keeps before anything is handed on."
            );
            skill(&format!("mote{i:02}"), &what, "")
        })
        .collect();
    let why = "Taking a feature switch that is on for everyone for good out of the code and its configuration, in the \
               order that keeps the build green.";
    all.push(skill("zephyr", why, ""));
    for (name, text) in crate::builtin_skills::ALL {
        let (fm, _) = crate::library::front_matter(text);
        let mut k = skill(name, fm.get("description").map_or("", String::as_str), "");
        k.source = crate::library::BUILT_IN.into();
        all.push(k);
    }
    let refs: Vec<&Skill> = all.iter().collect();
    for q in [
        "remove feature flag",
        "feature flag removal team desk",
        "remove feature flag cleanup team convention",
        "remove a feature flag that is permanently on",
    ] {
        let found: Vec<&str> = rank(&refs, q, 5).iter().map(|k| k.name.as_str()).collect();
        assert!(found.contains(&"zephyr"), "{q}: {found:?}");
    }
}

#[test]
fn the_files_beside_a_skill_are_two_deep_sorted_and_cut_at_the_limit() {
    let d = tempfile::tempdir().expect("temp");
    std::fs::write(d.path().join("SKILL.md"), "x").expect("w");
    std::fs::write(d.path().join("b.md"), "x").expect("w");
    std::fs::create_dir_all(d.path().join("scripts/deep/deeper")).expect("mk");
    std::fs::write(d.path().join("scripts/run.sh"), "x").expect("w");
    std::fs::write(d.path().join("scripts/deep/never.txt"), "x").expect("w");
    let (files, more) = files_beside(d.path(), 10);
    assert_eq!(files, vec!["b.md", "scripts/run.sh"]);
    assert_eq!(more, 0);
    for i in 0..12 {
        std::fs::write(d.path().join(format!("f{i:02}.md")), "x").expect("w");
    }
    let (files, more) = files_beside(d.path(), 10);
    assert_eq!((files.len(), more), (10, 4));
}
