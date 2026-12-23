//! What is asked of a forge and sent to it, with a stand-in for its program.

use super::super::run::Stop;
use super::stand_in::StandIn;
use super::*;

const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn client(on: &StandIn, forge: Forge) -> Client {
    let host = if forge == Forge::GitHub { "github.com" } else { "gitlab.com" };
    Client::find((forge, host.into()), on.folder().as_os_str(), &on.folder(), &Stop::default()).expect("found")
}

fn github() -> (StandIn, Client, Repo) {
    let gh = StandIn::new("gh");
    let c = client(&gh, Forge::GitHub);
    gh.on(
        "/pulls/7",
        &json!({"number": 7, "html_url": "https://github.com/o/r/pull/7", "title": "Add\nx", "body": null, "state": "open",
               "user": {"login": "who"}, "base": {"ref": "main"}, "head": {"sha": SHA}}),
    );
    gh.on("graphql", &json!({"data": {"viewer": {"login": "helper[bot]"}}}));
    (gh, c, Repo::sample("o/r"))
}

fn gitlab() -> (StandIn, Client, Repo) {
    let glab = StandIn::new("glab");
    let c = client(&glab, Forge::GitLab);
    let sha = |c: &str| c.repeat(40);
    glab.on(
        "/merge_requests/7",
        &json!({"iid": 7, "web_url": "https://gitlab.com/g/r/-/merge_requests/7", "title": "T", "description": "D",
               "state": "opened", "author": {"username": "who"}, "target_branch": "main",
               "diff_refs": {"base_sha": sha("b"), "start_sha": sha("c"), "head_sha": SHA}}),
    );
    glab.on("GET user", &json!({"username": "me"}));
    let repo = Repo { at: "projects/2".into(), id: 2, name: "g/r".into(), default_branch: "main".into(), parent: None };
    (glab, c, repo)
}

fn comment(line: u64, body: &str) -> Comment {
    let body = format!("{LINE_MARK}\n{body}");
    Comment { path: "a.rs".into(), was: "a.rs".into(), first: None, line, old: None, body }
}

#[test]
fn a_page_too_large_is_read_in_smaller_ones_and_a_file_too_large_alone_is_counted() {
    let (gh, c, repo) = github();
    let pull = c.pull(&repo, 7).expect("read");
    assert_eq!((pull.title.as_str(), pull.author.as_str(), pull.open), ("Add x", "who", true));
    let file = |n: u32| json!({"filename": format!("{n}.rs"), "status": "added", "patch": "@@ -0,0 +1 @@\n+x"});
    gh.on("files?", &json!([]));
    // A cut answer, as one past what is read of a program is.
    gh.raw("files?per_page=50&page=1", "[{\"filename\": \"cut", None);
    gh.on("files?per_page=10&page=1", &json!((1..=10).map(file).collect::<Vec<_>>()));
    gh.raw("files?per_page=10&page=2", "[{", None);
    gh.on("files?per_page=1&page=11", &json!([file(11)]));
    gh.raw("files?per_page=1&page=12", "[{", None);
    gh.on(
        "files?per_page=1&page=13",
        &json!([{"filename": "new.rs", "previous_filename": "old.rs", "status": "renamed"}]),
    );
    let d = c.pull_diff(&repo, &pull).expect("read");
    assert_eq!((d.files.len(), d.unread, d.more), (12, 1, false));
    assert_eq!((d.files[0].what, d.files[0].hunks.len()), ("added", 1));
    let last = d.files.last().expect("one");
    assert_eq!((last.was.as_deref(), last.hunks.len()), (Some("old.rs"), 0));
    assert!(gh.sent().is_empty());
}

#[test]
fn a_forge_that_answers_with_a_page_and_no_json_is_not_asked_a_thousand_times() {
    let (gh, c, repo) = github();
    let pull = c.pull(&repo, 7).expect("read");
    gh.raw("files?", "<html>Sign in</html>", None);
    gh.raw("/pulls/7/reviews", "<html>Sign in</html>", None);
    let before = gh.calls().len();
    assert!(c.pull_diff(&repo, &pull).expect_err("no diff").to_string().contains("not JSON"));
    let summary = |_: &[usize]| REVIEW_MARK.to_string();
    assert!(c.put_review(&repo, &pull, &[], &summary).expect_err("unread").to_string().contains("not JSON"));
    assert!(gh.calls().len() - before < 60, "{}", gh.calls().len());
    assert!(gh.sent().is_empty());
}

#[test]
fn the_first_review_goes_up_in_one_go_and_without_its_lines_when_the_forge_refuses_one() {
    let (gh, c, repo) = github();
    let pull = c.pull(&repo, 7).expect("read");
    gh.on("/pulls/7/reviews", &json!([]));
    gh.on("--method POST", &json!({"id": 5, "html_url": "https://github.com/o/r/pull/7#pullrequestreview-5"}));
    gh.on("graphql", &json!({"data": {"viewer": {"login": "me"}}}));
    let mut two = comment(9, "two");
    two.first = Some(4);
    let summary = |off: &[usize]| format!("{REVIEW_MARK}\noff: {off:?}");
    let put = c.put_review(&repo, &pull, &[comment(3, "one"), two.clone()], &summary).expect("put");
    assert_eq!((put.updated, put.on_lines), (false, 2));
    assert_eq!(put.url.as_deref(), Some("https://github.com/o/r/pull/7#pullrequestreview-5"));
    let sent = gh.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "POST repos/o/r/pulls/7/reviews");
    assert_eq!((&sent[0].1["event"], &sent[0].1["commit_id"]), (&json!("COMMENT"), &json!(SHA)));
    assert_eq!(
        sent[0].1["comments"][0],
        json!({"path": "a.rs", "line": 3, "side": "RIGHT", "body": comment(3, "one").body})
    );
    assert_eq!((&sent[0].1["comments"][1]["start_line"], &sent[0].1["comments"][1]["line"]), (&json!(4), &json!(9)));

    let (gh, c, repo) = github();
    gh.on("/pulls/7/reviews", &json!([]));
    gh.refuses(
        "--method POST",
        &json!({"message": "Unprocessable Entity", "errors": ["Line could not be resolved"]}),
        "gh: HTTP 422",
    );
    gh.on("graphql", &json!({"data": {"viewer": {"login": "me"}}}));
    assert!(c.put_review(&repo, &pull, &[comment(3, "one")], &summary).is_err(), "refused without lines too");
    let sent = gh.sent();
    assert_eq!((sent.len(), &sent[1].1["comments"]), (2, &json!([])));
    assert!(sent[1].1["body"].as_str().is_some_and(|b| b.ends_with("off: [0]")), "{sent:?}");
    // GitHub's other words for the same.
    let (gh, c, repo) = github();
    gh.on("/pulls/7/reviews", &json!([]));
    gh.refuses(
        "--method POST",
        &json!({"message": "Validation Failed", "errors": [{"message": "line must be part of the diff"}]}),
        "gh: Validation Failed (HTTP 422)",
    );
    gh.on("graphql", &json!({"data": {"viewer": {"login": "me"}}}));
    assert!(c.put_review(&repo, &pull, &[comment(3, "one")], &summary).is_err());
    assert_eq!(gh.sent().len(), 2);
    // Another failure is not asked again: it may have gone up.
    let (gh, c, repo) = github();
    gh.on("/pulls/7/reviews", &json!([]));
    gh.refuses("--method POST", &json!({}), "gh: HTTP 502");
    gh.on("graphql", &json!({"data": {"viewer": {"login": "me"}}}));
    assert!(c.put_review(&repo, &pull, &[comment(3, "one")], &summary).is_err());
    assert_eq!(gh.sent().len(), 1);
}

#[test]
fn a_second_review_changes_what_is_the_persons_own_and_nothing_of_anothers() {
    let (gh, c, repo) = github();
    let pull = c.pull(&repo, 7).expect("read");
    let bot = json!({"login": "helper[bot]", "type": "Bot"});
    let (mine, other) = (|text: &str| format!("{LINE_MARK}\n{text}"), json!({"login": "helper", "type": "User"}));
    gh.on("--method", &json!({"id": 1, "html_url": "https://github.com/o/r/pull/7#pullrequestreview-2"}));
    gh.on("graphql", &json!({"data": {"viewer": {"login": "helper[bot]"}}}));
    gh.on(
        "GET repos/o/r/pulls/7/reviews",
        &json!([
            {"id": 1, "body": format!("{REVIEW_MARK} a stranger's"), "user": other},
            {"id": 2, "body": format!("{REVIEW_MARK} mine"), "user": bot},
            {"id": 3, "body": "my own words", "user": bot},
        ]),
    );
    gh.on(
        "GET repos/o/r/pulls/7/comments",
        &json!([
            {"id": 10, "body": mine("one"), "path": "a.rs", "line": 3, "user": bot},
            {"id": 11, "body": mine("before"), "path": "a.rs", "line": 5, "user": bot},
            {"id": 12, "body": mine("no more"), "path": "a.rs", "line": 6, "user": bot},
            {"id": 13, "body": mine("out of date"), "path": "a.rs", "line": null, "user": bot},
            {"id": 14, "body": mine("not mine"), "path": "a.rs", "line": 8, "user": other},
            {"id": 15, "body": "said by hand", "path": "a.rs", "line": 9, "user": bot},
        ]),
    );
    let summary = |off: &[usize]| format!("{REVIEW_MARK}\noff: {off:?}");
    let all = [comment(3, "one"), comment(5, "after"), comment(8, "new")];
    let put = c.put_review(&repo, &pull, &all, &summary).expect("put");
    assert_eq!((put.updated, put.on_lines, put.gone), (true, 3, 1));
    let sent = gh.sent();
    let to: Vec<&str> = sent.iter().map(|(to, _)| to.as_str()).collect();
    assert_eq!(
        to,
        [
            "PATCH repos/o/r/pulls/comments/11",
            "POST repos/o/r/pulls/7/comments",
            "PATCH repos/o/r/pulls/comments/12",
            "PUT repos/o/r/pulls/7/reviews/2",
        ],
        "one is as it was, and the rest is not touched"
    );
    assert_eq!((&sent[1].1["line"], &sent[1].1["commit_id"]), (&json!(8), &json!(SHA)));
    assert_eq!(sent[2].1["body"], format!("{}\n\n{GONE}", mine("no more")));
    // Who it is signed in as is not known: nothing is put up.
    gh.on("graphql", &json!({"data": {"viewer": null}}));
    let before = gh.sent().len();
    assert!(c.put_review(&repo, &pull, &all, &summary).expect_err("unknown").to_string().contains("signed in as"));
    assert_eq!(gh.sent().len(), before);
}

#[test]
fn gitlab_has_a_thread_for_each_line_and_a_note_that_sums_up() {
    let (glab, c, repo) = gitlab();
    let pull = c.pull(&repo, 7).expect("read");
    assert_eq!((pull.commit.as_str(), pull.body.as_str()), (SHA, "D"));
    glab.on(
        "/diffs?",
        &json!([{"new_path": "b.rs", "old_path": "a.rs", "renamed_file": true, "diff": "@@ -1 +1 @@\n-a\n+b\n"}]),
    );
    let d = c.pull_diff(&repo, &pull).expect("read");
    assert_eq!((d.files[0].what, d.files[0].was.as_deref(), d.files[0].hunks.len()), ("renamed", Some("a.rs"), 1));
    glab.on("/notes?", &json!([]));
    glab.on("--method POST", &json!({"id": 90}));
    glab.refuses(
        "POST --header Content-Type: application/json --input - projects/2/merge_requests/7/discussions",
        &json!({"message": "400 Bad request - Note {:line_code=>[\"can't be blank\"]}"}),
        "glab: 400",
    );
    let summary = |off: &[usize]| format!("{REVIEW_MARK}\noff: {off:?}");
    let mut one = comment(3, "one");
    one.old = Some(2);
    let put = c.put_review(&repo, &pull, std::slice::from_ref(&one), &summary).expect("put");
    assert_eq!((put.updated, put.on_lines), (false, 0));
    assert_eq!(put.url.as_deref(), Some("https://gitlab.com/g/r/-/merge_requests/7#note_90"));
    let sent = glab.sent();
    assert_eq!(sent[0].0, "POST projects/2/merge_requests/7/discussions");
    let place = &sent[0].1["position"];
    assert_eq!((&place["new_line"], &place["old_line"], &place["head_sha"]), (&json!(3), &json!(2), &json!(SHA)));
    assert_eq!(
        (sent[1].0.as_str(), sent[1].1["body"].as_str()),
        ("POST projects/2/merge_requests/7/notes", Some(format!("{REVIEW_MARK}\noff: [0]").as_str()))
    );

    // Again: its own notes are changed, a thread that stands on the lines of an older version is left as it is.
    let by = |id: u64, who: &str, body: &str, line: u64, head: &str| {
        json!({"id": id, "author": {"username": who}, "body": format!("{LINE_MARK}\n{body}"),
               "position": {"new_path": "a.rs", "new_line": line, "head_sha": head}})
    };
    glab.on("--method PUT", &json!({"id": 80}));
    glab.on(
        "/notes?",
        &json!([
            {"id": 80, "author": {"username": "me"}, "body": format!("{REVIEW_MARK} mine")},
            by(81, "me", "before", 3, SHA), by(82, "me", "old", 4, "x"), by(83, "other", "theirs", 5, SHA),
        ]),
    );
    let put = c.put_review(&repo, &pull, &[one], &summary).expect("put");
    assert_eq!((put.updated, put.on_lines, put.gone), (true, 1, 0));
    let to: Vec<String> = glab.sent()[2..].iter().map(|(to, _)| to.clone()).collect();
    assert_eq!(to, ["PUT projects/2/merge_requests/7/notes/81", "PUT projects/2/merge_requests/7/notes/80"]);
}
