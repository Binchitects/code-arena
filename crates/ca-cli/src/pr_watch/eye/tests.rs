use super::*;
use crate::forge::fake::Fake;
use crate::forge::run::Stop;
use crate::forge::{Client, Forge, Repo};

const SEC: Duration = Duration::from_secs(1);

fn target() -> Target {
    let gh = Fake::new("gh");
    let client =
        Client::find((Forge::GitHub, "github.com".into()), &gh.path(), &std::env::temp_dir(), &Stop::default());
    Target {
        client: client.expect("found"),
        base: Repo::sample("o/r"),
        remote: "origin".into(),
        branch: "feature".into(),
        number: 7,
        url: "https://github.com/o/r/pull/7".into(),
    }
}

/// A commit's checks: `p` passed, `f` failed, `w` waits, `h` waits for a person.
fn seen(head: &str, checks: &str) -> Result<Seen, Trouble> {
    let checks = checks.chars().enumerate().map(|(i, c)| {
        let state = match c {
            'p' => State::Passed,
            'f' => State::Failed,
            'h' => State::Person,
            _ => State::Waiting,
        };
        Check::sample(&format!("check {i}"), state)
    });
    Ok(Seen { standing: Standing::Open, head: head.into(), checks: checks.collect(), run: 0 })
}

fn wait(next: Next) -> Duration {
    match next {
        Next::Again(wait, _) => wait,
        next => panic!("{next:?}"),
    }
}

fn over(next: Next) -> String {
    match next {
        Next::Over(said) => said,
        next => panic!("{next:?}"),
    }
}

#[test]
fn it_looks_less_often_while_nothing_changes_and_never_more_than_the_pace() {
    let (mut eye, t) = (Eye::new(Pace::default(), None), target());
    let mut now = Duration::ZERO;
    let mut waits = Vec::new();
    for _ in 0..20 {
        let w = wait(eye.look(now, &seen("a", "pw"), &t));
        waits.push(w);
        now += w;
    }
    assert_eq!(waits[0], SEC * 30);
    assert!(waits.windows(2).all(|w| w[0] <= w[1]) && waits[19] == MINUTE * 5, "{waits:?}");
    assert_eq!(wait(eye.look(now, &seen("a", "ppw"), &t)), SEC * 30, "something changed");
    assert_eq!(eye.counts(), Counts { all: 3, passed: 2, failed: 0 });
    assert!(over(eye.look(MINUTE * 60 * 24, &seen("a", "ppw"), &t)).contains("have not ended in 24 hours"));
}

#[test]
fn all_passed_is_said_at_the_second_look_as_one_more_may_join() {
    let (mut eye, t) = (Eye::new(Pace::default(), None), target());
    wait(eye.look(SEC, &seen("a", "p"), &t));
    wait(eye.look(SEC * 31, &seen("a", "pw"), &t));
    wait(eye.look(SEC * 61, &seen("a", "pp"), &t));
    let said = over(eye.look(SEC * 91, &seen("a", "pp"), &t));
    assert_eq!(said, "All checks of pull request #7 have passed (2): https://github.com/o/r/pull/7");
    // Another's push meanwhile: its commit is looked at anew.
    let mut eye = Eye::new(Pace::default(), None);
    wait(eye.look(SEC, &seen("a", "pp"), &t));
    wait(eye.look(SEC * 31, &seen("b", "pp"), &t));
    over(eye.look(SEC * 61, &seen("b", "pp"), &t));
    let mut eye = Eye::new(Pace::default(), None);
    wait(eye.look(SEC, &seen("a", "ph"), &t));
    assert!(over(eye.look(SEC * 31, &seen("a", "ph"), &t)).starts_with("check 1 waits for somebody"));
}

#[test]
fn a_failure_waits_one_look_for_the_others() {
    let (mut eye, t) = (Eye::new(Pace::default(), None), target());
    assert_eq!(wait(eye.look(SEC, &seen("a", "fw"), &t)), SEC * 30);
    assert_eq!(eye.look(SEC * 31, &seen("a", "fw"), &t), Next::Failed);
    let mut eye = Eye::new(Pace::default(), None);
    assert_eq!(eye.look(SEC, &seen("a", "pf"), &t), Next::Failed, "nothing else runs");
}

#[test]
fn after_a_push_the_commit_before_it_says_nothing_and_no_check_at_all_ends_it() {
    let (mut eye, t) = (Eye::new(Pace::default(), Some("a".into())), target());
    wait(eye.look(SEC * 30, &seen("a", "f"), &t));
    wait(eye.look(SEC * 60, &seen("b", ""), &t));
    wait(eye.look(MINUTE * 10, &seen("b", ""), &t));
    assert!(over(eye.look(MINUTE * 11, &seen("b", ""), &t)).starts_with("No check has begun for it in 10 minutes"));
}

#[test]
fn an_outage_is_said_once_waited_for_longer_each_time_and_not_for_ever() {
    let (mut eye, t) = (Eye::new(Pace::default(), None), target());
    let away: Result<Seen, Trouble> = Err(Trouble::Away("no network".into()));
    let Next::Again(first, Some(said)) = eye.look(SEC, &away, &t) else { panic!("not said") };
    assert!(said.contains("no network") && said.contains("The watch goes on"), "{said}");
    let mut now = SEC + first;
    let mut last = first;
    for _ in 0..10 {
        let next = eye.look(now, &away, &t);
        assert!(matches!(next, Next::Again(w, None) if w >= last), "{next:?}");
        last = wait(next);
        now += last;
    }
    assert_eq!(last, MINUTE * 10);
    let Next::Again(again, Some(said)) = eye.look(now, &seen("a", "w"), &t) else { panic!("not said") };
    assert_eq!((again, said.as_str()), (SEC * 30, "The forge answers again."));
    wait(eye.look(now, &away, &t));
    assert!(over(eye.look(now + MINUTE * 60 * 6, &away, &t)).contains("has not answered for 6 hours"));
}

#[test]
fn the_time_the_forge_was_away_is_not_time_without_a_check() {
    let (mut eye, t) = (Eye::new(Pace::default(), None), target());
    wait(eye.look(SEC, &seen("a", ""), &t));
    wait(eye.look(SEC * 31, &Err(Trouble::Busy(Some(MINUTE * 50))), &t));
    wait(eye.look(MINUTE * 52, &seen("a", ""), &t));
    assert!(over(eye.look(MINUTE * 62, &seen("a", ""), &t)).starts_with("No check has begun"));
}

#[test]
fn a_forge_that_asks_for_a_pause_without_an_end_is_not_given_one() {
    let (pace, long) = (Pace::default(), Duration::from_secs(u64::MAX));
    assert_eq!((pause(&pace, Some(long)), pause(&pace, Some(Duration::ZERO))), (pace.away, pace.first));
}

#[test]
fn a_limit_is_honoured_and_what_will_not_change_ends_it() {
    let (mut eye, t) = (Eye::new(Pace::default(), None), target());
    assert_eq!(wait(eye.look(SEC, &Err(Trouble::Busy(Some(MINUTE * 50))), &t)), MINUTE * 50 + SEC * 5);
    assert!(wait(eye.look(MINUTE * 51, &Err(Trouble::Busy(None)), &t)) >= MINUTE * 2);
    assert_eq!(over(eye.look(SEC, &Err(Trouble::Refused("Sign in.".into())), &t)), "Sign in.");
    let gone = Seen { standing: Standing::Merged, head: "a".into(), checks: vec![], run: 0 };
    assert_eq!(over(eye.look(SEC, &Ok(gone), &t)), "The pull request #7 was merged: https://github.com/o/r/pull/7");
}
