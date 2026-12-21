use super::*;
use crate::library::front_matter;
use std::path::PathBuf;

fn p(name: &str, default: Option<&str>) -> Param {
    Param { name: name.into(), default: default.map(String::from), ..Param::default() }
}

#[test]
fn every_built_in_skill_declares_what_its_body_asks_for_and_fills_it() {
    for (name, text) in crate::builtin_skills::ALL {
        let params = parse_params(text);
        assert!(!params.is_empty(), "{name} declares parameters");
        let (_, body) = front_matter(text);
        // Each `{{x}}` of the body is a declared parameter.
        let mut rest = body.as_str();
        while let Some(i) = rest.find("{{") {
            let inner = &rest[i + 2..];
            let end = inner.find("}}").expect("closed");
            let used = inner[..end].trim();
            assert!(params.iter().any(|q| q.name == used), "{name}: {{{{{used}}}}} is not declared");
            rest = &inner[end + 2..];
        }
        let said = expand_skill(body.trim(), &params, "", Path::new("d"));
        assert!(!said.contains("{{"), "{name}: {said}");
        let given = expand_skill(body.trim(), &params, "the flaky login", Path::new("d"));
        if body.contains("{{") && params.len() == 1 {
            assert!(given.contains("the flaky login"), "{name}");
        }
    }
}

#[test]
fn the_parameters_are_read_from_inline_maps_blocks_and_lists() {
    let inline = "---\nname: a\nparameters:\n  - { name: topic, description: \"what, exactly\", required: true, default: \"this, here\" }\n  - { name: depth }\n---\nx";
    let got = parse_params(inline);
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].name, "topic");
    assert_eq!(got[0].description, "what, exactly");
    assert!(got[0].required);
    assert_eq!(got[0].default.as_deref(), Some("this, here"));
    assert_eq!(got[1].default, None);

    let block = "---\nname: a\ndescription: Real one\nparameters:\n  - name: topic\n    description: nested one\n    default: x\n  - name: depth\n---\nx";
    let got = parse_params(block);
    assert_eq!(got.iter().map(|q| q.name.as_str()).collect::<Vec<_>>(), vec!["topic", "depth"]);
    assert_eq!(got[0].default.as_deref(), Some("x"));
    // The nested description is not the skill's.
    assert_eq!(front_matter(block).0.get("description").map(String::as_str), Some("Real one"));

    let list = "---\nname: a\nparameters: [one, \"two\"]\n---\nx";
    assert_eq!(parse_params(list).iter().map(|q| q.name.as_str()).collect::<Vec<_>>(), vec!["one", "two"]);
    let bare = "---\nname: a\nparameters:\n  - one\n  - bad name\n---\nx";
    assert_eq!(parse_params(bare).len(), 1);
    assert!(parse_params("no front matter").is_empty());
    assert!(parse_params("---\nname: a\n---\nx").is_empty());
}

#[test]
fn a_lone_parameter_takes_the_whole_text_and_falls_back_to_its_default() {
    let one = [p("topic", Some("this change"))];
    let d = Path::new("d");
    assert_eq!(
        expand_skill("Look at {{topic}}.", &one, "the cache, and the queue", d),
        "Look at the cache, and the queue."
    );
    assert_eq!(expand_skill("Look at {{ topic }}.", &one, "", d), "Look at this change.");
    let bare = [p("topic", None)];
    assert_eq!(expand_skill("Look at {{topic}}.", &bare, "  ", d), format!("Look at {NOT_GIVEN}."));
}

#[test]
fn several_parameters_are_filled_by_name_only() {
    let two = [p("a", Some("dflt")), p("b", None)];
    let d = Path::new("d");
    let body = "A={{a}} B={{b}}";
    assert_eq!(expand_skill(body, &two, "b=\"two words\" a=x", d), "A=x B=two words");
    assert_eq!(expand_skill(body, &two, "b=y", d), "A=dflt B=y");
    assert_eq!(expand_skill(body, &two, "", d), format!("A=dflt B={NOT_GIVEN}"));
    // Free words fill nothing, and are not lost: they follow the text.
    assert_eq!(expand_skill(body, &two, "some words", d), format!("A=dflt B={NOT_GIVEN}\n\nsome words"));
    // A name that is not declared is not a parameter.
    assert_eq!(expand_skill(body, &two, "c=1 b=2", d), "A=dflt B=2");
}

#[test]
fn a_placeholder_that_is_not_a_parameter_is_left_alone() {
    let one = [p("topic", None)];
    let body = "run: ${{ secrets.TOKEN }} and {{other}} and {{topic}} and ${{topic}}";
    assert_eq!(
        expand_skill(body, &one, "x", Path::new("d")),
        "run: ${{ secrets.TOKEN }} and {{other}} and x and ${{topic}}"
    );
    // A body with no parameters declared keeps every `{{...}}`.
    assert_eq!(expand_skill("{{topic}}", &[], "", Path::new("d")), "{{topic}}");
}

#[test]
fn indexed_arguments_are_replaced_before_all_of_them() {
    let d = Path::new("d");
    assert_eq!(expand_skill("$ARGUMENTS[0]|$ARGUMENTS[1]|$ARGUMENTS[7]|$ARGUMENTS", &[], "ab cd", d), "ab|cd||ab cd");
    assert_eq!(expand_skill("$ARGUMENTS[x] $1 $2", &[], "ab cd", d), "ab cd[x] ab cd");
    // Arguments are not added after a body that asked for them.
    assert_eq!(expand_skill("only $ARGUMENTS[1]", &[], "ab cd", d), "only cd");
}

#[test]
fn the_skills_folder_is_filled_in_and_arguments_still_follow_a_body_that_has_no_place_for_them() {
    let dir = PathBuf::from("/skills/ship");
    assert_eq!(expand_skill("run ${SKILL_DIR}/go.sh", &[], "", &dir), "run /skills/ship/go.sh");
    assert_eq!(expand_skill("run ${SKILL_DIR}/go.sh", &[], "fast", &dir), "run /skills/ship/go.sh\n\nfast");
    assert_eq!(expand_skill("Do it.", &[], "now", &dir), "Do it.\n\nnow");
    assert_eq!(expand_skill("Do it.", &[], "", &dir), "Do it.");
    assert!(!asks_for_arguments("Do it.", &[]));
    assert!(asks_for_arguments("Do $1", &[]));
    assert!(asks_for_arguments("Do {{x}}", &[p("x", None)]));
}

#[test]
fn only_the_top_level_keys_are_the_skills() {
    let t = "---\nname: a\nmetadata:\n  author: me\n  version: 2\nparameters:\n  - { name: x }\nwhen_to_use: now\n---\nbody";
    assert_eq!(top_level_keys(t), vec!["name", "metadata", "parameters", "when_to_use"]);
}
