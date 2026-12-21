//! A skill that is not user-invocable is not in the slash menu, and several skills used at once are recorded.

use ca_agent::library::{Source, load};
use ca_agent::skill_record::SkillRecord;

use super::{expand_recorded, listed};

fn put(dir: &std::path::Path, rel: &str, text: &str) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

#[test]
fn the_menu_leaves_out_a_skill_that_is_not_user_invocable_and_each_skill_used_is_recorded() {
    let d = tempfile::tempdir().expect("temp");
    put(d.path(), "skills/shown/SKILL.md", "---\nname: shown\ndescription: Shown\n---\nShown body.");
    put(
        d.path(),
        "skills/hidden/SKILL.md",
        "---\nname: hidden\ndescription: Hidden\nuser-invocable: false\n---\nHidden body.",
    );
    let lib = load(&[Source { label: "yours".into(), dir: d.path().to_path_buf() }]);
    let menu = listed(&lib, serde_json::json!([]));
    let names: Vec<&str> =
        menu["skills"].as_array().expect("skills").iter().filter_map(|k| k["name"].as_str()).collect();
    assert_eq!(names, vec!["shown"]);
    let rec = SkillRecord::default();
    let said = expand_recorded(&lib, "/shown /hidden now", &rec, 9).expect("expanded");
    assert!(said.contains("Shown body.") && said.contains("Hidden body."), "{said}");
    let got: Vec<(String, i64)> = rec.list().into_iter().map(|i| (i.name, i.when)).collect();
    assert_eq!(got, vec![("shown".to_string(), 9), ("hidden".to_string(), 9)]);
}
