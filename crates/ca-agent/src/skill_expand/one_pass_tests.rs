use super::*;

fn one(name: &str) -> Vec<Param> {
    vec![Param { name: name.into(), ..Param::default() }]
}

fn run(body: &str, params: &[Param], args: &str) -> String {
    expand_skill(body, params, args, Path::new("d"))
}

#[test]
fn a_shell_snippet_of_a_skill_is_whole_when_no_arguments_are_given() {
    let body = "Run: awk '{print $1}' f; echo $2 $ARGUMENTS";
    assert_eq!(run(body, &[], ""), body);
    assert_eq!(run(body, &one("x"), ""), body);
}

#[test]
fn what_is_put_in_is_not_read_again_for_placeholders() {
    let got = run("Debug {{problem}}", &one("problem"), "cost is $5 too high");
    assert_eq!(got, "Debug cost is $5 too high");
    let got = run("Debug {{problem}}", &one("problem"), "use $ARGUMENTS here");
    assert_eq!(got, "Debug use $ARGUMENTS here");
    assert_eq!(run("Say $ARGUMENTS", &[], "{{x}} $1"), "Say {{x}} $1");
}

#[test]
fn a_dollar_with_two_digits_is_not_the_first_word_and_a_zero() {
    assert_eq!(run("Price $10 and $1", &[], "a b"), "Price $10 and a");
}

#[test]
fn indexed_and_positional_arguments_still_fill_when_given() {
    assert_eq!(run("$ARGUMENTS[1]-$ARGUMENTS[0] $2 $1", &[], "a b"), "b-a b a");
    assert_eq!(run("${SKILL_DIR}/x", &[], ""), "d/x");
}
