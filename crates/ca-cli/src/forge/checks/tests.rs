use serde_json::json;

use super::*;
use crate::forge::fake::{Asked, Fake};
use crate::forge::run::Stop;

fn client(fake: &Fake, forge: Forge) -> Client {
    let host = if forge == Forge::GitHub { "github.com" } else { "gitlab.com" };
    Client::find((forge, host.into()), &fake.path(), &std::env::temp_dir(), &Stop::default()).expect("found")
}

fn states(seen: &Seen) -> Vec<(&str, State)> {
    seen.checks.iter().map(|c| (c.name.as_str(), c.state)).collect()
}

#[test]
fn githubs_runs_and_statuses_are_the_checks_of_the_requests_commit() {
    let (gh, sha) = (Fake::new("gh"), "a".repeat(40));
    let c = client(&gh, Forge::GitHub);
    let base = Repo::sample("o/r");
    let run = |id: u64, name: &str, status: &str, end: Option<&str>| {
        json!({"id": id, "name": name, "status": status, "conclusion": end, "app": {"slug": "github-actions"},
            "output": {"title": null, "summary": "Two\u{202e} lines"}})
    };
    gh.answers("/pulls/7", &json!({"state": "open", "head": {"sha": sha}}).to_string());
    gh.answers(
        "/check-runs",
        &json!({"check_runs": [
            run(1, "build", "completed", Some("success")),
            run(2, "test\n(linux)", "completed", Some("failure")),
            run(3, "docs", "in_progress", None),
            run(4, "old", "completed", Some("cancelled")),
            {"id": 5, "name": "other", "status": "completed", "conclusion": "timed_out", "app": {"slug": "elsewhere"},
             "output": {"title": "Late", "summary": "It took too long."}},
        ]})
        .to_string(),
    );
    let statuses =
        json!({"statuses": [{"context": "ci/x", "state": "pending"}, {"context": "ci/y", "state": "error"}]});
    gh.answers("/status", &statuses.to_string());
    let seen = c.look(&base, 7, 0).expect("seen");
    assert_eq!((seen.standing, seen.head.as_str()), (Standing::Open, sha.as_str()));
    assert_eq!(
        states(&seen),
        [
            ("build", State::Passed),
            ("test (linux)", State::Failed),
            ("docs", State::Waiting),
            ("old", State::Person),
            ("other", State::Failed),
            ("ci/x", State::Waiting),
            ("ci/y", State::Failed),
        ]
    );
    gh.answers("/actions/jobs/2/logs", "one\ntwo\n");
    assert_eq!(c.log(&seen.checks[1]), Ok(Some("one\ntwo\n".into())), "a log is no JSON");
    assert_eq!((c.log(&seen.checks[4]), seen.checks[4].said.as_str()), (Ok(None), "Late\nIt took too long."));
    gh.fails("/actions/jobs/2/logs", "gh: Not Found (HTTP 404)");
    assert_eq!(c.log(&seen.checks[1]), Ok(None), "an old log is gone");
    assert!(gh.calls().iter().all(|l| l.contains("--method GET")), "it only asks: {:?}", gh.calls());

    for (state, merged, is) in [("closed", true, Standing::Merged), ("closed", false, Standing::Closed)] {
        gh.answers("/pulls/7", &json!({"state": state, "merged": merged, "head": {"sha": sha}}).to_string());
        assert_eq!(c.standing(&base, 7), Ok(is));
        assert!(c.look(&base, 7, 0).expect("seen").checks.is_empty());
    }
}

#[test]
fn gitlabs_jobs_are_those_of_the_requests_own_pipeline() {
    let (glab, sha) = (Fake::new("glab"), "b".repeat(40));
    let c = client(&glab, Forge::GitLab);
    glab.says(Asked::Repo, json!({"id": 1, "path_with_namespace": "g/r", "default_branch": "main"}));
    let base = c.repo("g/r").expect("repo");
    let request = |line: Value| {
        glab.answers("/merge_requests/7", &json!({"state": "opened", "sha": sha, "head_pipeline": line}).to_string());
    };
    let line = |status: &str| json!({"id": 30, "project_id": 9, "sha": sha, "ref": "feature", "status": status});
    let job = |id: u64, name: &str, status: &str, optional: bool| json!({"id": id, "name": name, "status": status, "allow_failure": optional, "failure_reason": "script_failure"});
    let jobs = |all: Value| {
        glab.answers("/pipelines/30/jobs", &all.to_string());
    };
    request(line("failed"));
    jobs(json!([job(1, "build", "success", false), job(2, "lint", "failed", true), job(3, "test", "failed", false)]));
    let seen = c.look(&base, 7, 0).expect("seen");
    assert_eq!(states(&seen), [("build", State::Passed), ("lint", State::Passed), ("test", State::Failed)]);
    assert_eq!(seen.run, 30);
    glab.answers("projects/9/jobs/3/trace", "ERROR: Job failed\n");
    assert_eq!(c.log(&seen.checks[2]), Ok(Some("ERROR: Job failed\n".into())), "asked of the fork it ran in");

    // The pipeline from before a push is none of the new commit's.
    assert!(c.look(&base, 7, 30).expect("seen").checks.is_empty());
    let mut other = line("failed");
    other["sha"] = json!("c".repeat(40));
    request(other.clone());
    assert!(c.look(&base, 7, 0).expect("seen").checks.is_empty());
    // One of the merged result is at a commit of the forge's own.
    other["ref"] = json!("refs/merge-requests/7/merge");
    request(other);
    assert_eq!(c.look(&base, 7, 0).expect("seen").checks.len(), 3);

    // A step that waits for a person keeps those after it from ever beginning.
    request(line("manual"));
    jobs(json!([
        job(1, "build", "success", false),
        job(2, "deploy", "manual", false),
        job(3, "after", "created", false)
    ]));
    let seen = c.look(&base, 7, 0).expect("seen");
    assert_eq!(states(&seen), [("build", State::Passed), ("deploy", State::Person)]);
    // What no job explains is the pipeline's word.
    request(line("failed"));
    jobs(json!([job(1, "build", "success", false)]));
    let seen = c.look(&base, 7, 0).expect("seen");
    assert_eq!(states(&seen), [("build", State::Passed), ("pipeline", State::Failed)]);
    request(line("running"));
    assert_eq!(states(&c.look(&base, 7, 0).expect("seen"))[1], ("pipeline", State::Waiting));
    request(Value::Null);
    assert!(c.look(&base, 7, 0).expect("seen").checks.is_empty(), "none has been made yet");
}

#[test]
fn an_outage_passes_a_limit_says_how_long_and_no_right_to_it_does_not() {
    let gh = Fake::new("gh");
    let c = client(&gh, Forge::GitHub);
    let base = Repo::sample("o/r");
    let ask = |said: &str| {
        gh.fails("/pulls/7", said);
        c.look(&base, 7, 0).expect_err("trouble")
    };
    assert!(matches!(ask("error connecting to api.github.com"), Trouble::Away(_)));
    assert!(matches!(ask("gh: Bad gateway (HTTP 502)"), Trouble::Away(_)));
    assert!(matches!(ask("gh: Resource not accessible by personal access token (HTTP 403)"), Trouble::Refused(_)));
    assert!(matches!(ask("gh: Bad credentials (HTTP 401)"), Trouble::Refused(s) if s.contains("gh auth login")));
    assert_eq!(ask("gh: Not Found (HTTP 404)"), Trouble::Missing);

    let now = SystemTime::now().duration_since(UNIX_EPOCH).expect("time").as_secs();
    let limit = |left: u64| json!({"resources": {"core": {"remaining": left, "reset": now + 3000}}}).to_string();
    gh.answers("rate_limit", &limit(0));
    let Trouble::Busy(Some(wait)) = ask("gh: API rate limit exceeded for user ID 1. (HTTP 403)") else {
        panic!("not taken for a limit")
    };
    assert!(wait <= Duration::from_secs(3000) && wait > Duration::from_secs(1000), "{wait:?}");
    gh.answers("rate_limit", &limit(100));
    assert_eq!(ask("gh: You have exceeded a secondary rate limit (HTTP 403)"), Trouble::Busy(None));

    // The request is there and its commit is not known yet to the part of the forge that has the checks.
    gh.answers("/pulls/7", &json!({"state": "open", "head": {"sha": "a".repeat(40)}}).to_string());
    gh.fails("/check-runs", "gh: Not Found (HTTP 404)");
    assert!(matches!(c.look(&base, 7, 0), Err(Trouble::Away(_))));
    gh.answers("/pulls/7", "<html>");
    assert!(matches!(c.look(&base, 7, 0), Err(Trouble::Away(_))));
}
