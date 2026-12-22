use super::fake::{Asked, Fake};
use super::*;

fn none() -> Value {
    json!({})
}

#[test]
fn a_remotes_address_is_read_however_it_is_written() {
    let a = |r: &str| address(r).map(|a| format!("{} {}", a.host, a.path));
    for (remote, is) in [
        ("https://github.com/o/r.git", "github.com o/r"),
        ("https://me:tok%40en@GitHub.com/o/r", "github.com o/r"),
        ("git@github.com:o/r.git", "github.com o/r"),
        ("work:o/r", "work o/r"),
        ("ssh://git@gitlab.example.com:2222/group/sub/r.git", "gitlab.example.com group/sub/r"),
        ("https://gitlab.example.com:8443/group/r/", "gitlab.example.com:8443 group/r"),
        ("git@[bad]:o/r", ""),
        ("/srv/git/r.git", ""),
        ("../r.git", ""),
        ("C:/src/r", ""),
        ("C:\\src\\r", ""),
        ("file:///srv/r.git", ""),
        ("https://github.com/only", ""),
        ("https://github.com/o/../r", ""),
        ("https://github.com/o/r?x=1&y=2 z", "github.com o/r"),
        ("git@github.com:o/r;rm", ""),
        ("", ""),
    ] {
        assert_eq!(a(remote).unwrap_or_default(), is, "{remote}");
    }
}

#[test]
fn a_shown_address_has_no_credential_in_it() {
    for remote in [
        "https://me:s3cret@github.com/o/r.git",
        "https://s3cret@github.com/o/r.git",
        "https://me:s3/cr@et@github.com/o/r.git",
        "https://github.com/o/r.git?private_token=s3cret#s3cret",
        "ssh://s3cret@github.com/o/r.git",
        "s3cret@github.com:o/r.git",
        // Written wrong, or for a helper of git's own: the address is no use, and still not said whole.
        "me:s3cret@github.com:o/r.git",
        "s3cret:x-oauth-basic@github.com/o/r.git",
        "https:/me:s3cret@github.com/o/r.git",
        "s3cret@github.com/o/r.git",
        "gcrypt::https://me:s3cret@github.com/o/r.git",
        "keep::s3cret",
        "a:s3cret@b://github.com/o/r.git",
    ] {
        let s = shown(remote);
        assert!(!s.contains("s3") && !s.contains("cr@et"), "{remote}: {s}");
    }
    assert_eq!(shown("https://me:s3cret@github.com/o/r.git"), "https://github.com/o/r.git");
    assert_eq!(shown("git@github.com:o/r.git"), "github.com:o/r.git");
    assert_eq!(shown("C:\\src\\r"), "C:/src/r");
    assert_eq!(shown("C:\\a@b\\r"), "C:/a@b/r");
    assert_eq!(shown("/srv/a@b/r"), "/srv/a@b/r", "a folder's own name");
    assert_eq!(visible("a\u{202e}b\u{1b}[31mc\u{200b}\n\td"), "ab[31mc\n\td");
}

#[test]
fn the_host_says_which_program_and_one_that_only_looks_like_a_forges_does_not() {
    let own = json!({"git.example.com": "gitlab", "Code.example.com": "GitHub", "work": "github.com", "odd": "svn"});
    let k = |h: &str| known(h, &own).map(|(f, h)| format!("{} {h}", f.program()));
    assert_eq!(k("github.com"), Ok("gh github.com".into()));
    assert_eq!(k("ssh.github.com"), Ok("gh github.com".into()));
    assert_eq!(k("altssh.gitlab.com"), Ok("glab gitlab.com".into()));
    assert_eq!(k("corp.ghe.com"), Ok("gh corp.ghe.com".into()));
    assert_eq!(k("git.example.com"), Ok("glab git.example.com".into()));
    assert_eq!(k("git.example.com:8443"), Ok("glab git.example.com:8443".into()));
    assert_eq!(k("code.example.com"), Ok("gh code.example.com".into()));
    assert_eq!(k("work"), Ok("gh github.com".into()), "an alias of ssh's");
    assert!(k("odd").expect_err("odd").contains("svn"));
    for no in ["gitlab.evil.example", "github.com.evil.example", "bitbucket.org"] {
        let why = k(no).expect_err("unknown");
        assert!(why.contains(no) && why.contains("git.forges"), "{why}");
    }
    assert!(known("x.example", &Value::Null).is_err());
}

fn client(fake: &Fake, forge: Forge, folder: &Path) -> Client {
    let host = if forge == Forge::GitHub { "github.com" } else { "gitlab.com" };
    Client::find((forge, host.into()), &fake.path(), folder, &Stop::default()).expect("found")
}

#[test]
fn a_github_repository_its_fork_its_branch_and_its_open_request_are_read() {
    let (fake, d) = (Fake::new("gh"), tempfile::tempdir().expect("temp"));
    let gh = client(&fake, Forge::GitHub, d.path());
    fake.says(
        Asked::Repo,
        json!({"full_name": "me/r", "default_branch": "main", "parent": {"full_name": "o/r", "default_branch": "trunk"}}),
    );
    let mine = gh.repo("me/r").expect("repo");
    let theirs = mine.parent.clone().expect("fork");
    assert_eq!((mine.name.as_str(), theirs.default_branch.as_str()), ("me/r", "trunk"));
    let sha = "a".repeat(40);
    fake.says(Asked::Branch, json!({"commit": {"sha": sha}}));
    assert_eq!(gh.branch(&theirs, "feat/x y"), Ok(Some(sha)));
    fake.refuses(Asked::Branch, 1, "gh: Branch not found (HTTP 404)", json!({"message": "Branch not found"}));
    assert_eq!(gh.branch(&theirs, "gone"), Ok(None));
    fake.says(
        Asked::Open,
        json!([
            {"number": 3, "html_url": "https://github.com/o/r/pull/3", "head": {"ref": "x", "repo": {"full_name": "other/r"}}},
            {"number": 4, "html_url": "https://github.com/o/r/pull/4", "draft": true, "head": {"ref": "x", "repo": {"full_name": "Me/r"}}},
        ]),
    );
    let open = gh.open_request(&theirs, &mine, "x").expect("asked").expect("open");
    assert_eq!(open, Request { number: 4, url: "https://github.com/o/r/pull/4".into(), draft: true });
    let calls = fake.calls().join("\n");
    assert!(calls.contains("api --hostname github.com --method GET"), "{calls}");
    assert!(calls.contains("feat%2Fx%20y") && calls.contains("head=me%3Ax"), "{calls}");
}

#[test]
fn a_request_is_made_by_what_is_sent_on_the_standard_input() {
    let (gh, glab, d) = (Fake::new("gh"), Fake::new("glab"), tempfile::tempdir().expect("temp"));
    let new = New { title: "--web -x \"q\" & del", body: "a\nb %PATH% $(x)", draft: true };
    let repo = |at: &str, id, name: &str| Repo {
        at: at.into(),
        id,
        name: name.into(),
        default_branch: "main".into(),
        parent: None,
    };
    let (mine, theirs) = (repo("repos/me/r", 0, "me/r"), repo("repos/o/r", 0, "o/r"));
    gh.says(Asked::Create, json!({"number": 7, "html_url": "https://github.com/o/r/pull/7", "draft": true}));
    let made = client(&gh, Forge::GitHub, d.path()).create(&theirs, "main", &mine, "-x", &new).expect("made");
    assert_eq!((made.number, made.url.as_str()), (7, "https://github.com/o/r/pull/7"));
    assert_eq!(
        gh.posted(),
        Some(json!({"title": new.title, "body": new.body, "base": "main", "head": "me:-x", "draft": true}))
    );
    assert!(!gh.calls().join("").contains("--web"), "the person's words are no argument: {:?}", gh.calls());
    let (mine, theirs) = (repo("projects/2", 2, "me/r"), repo("projects/1", 1, "g/r"));
    glab.says(Asked::Create, json!({"iid": 9, "web_url": "https://gitlab.com/g/r/-/merge_requests/9"}));
    let made = client(&glab, Forge::GitLab, d.path()).create(&theirs, "main", &mine, "x", &new).expect("made");
    assert_eq!(made.number, 9);
    let sent = glab.posted().expect("sent");
    assert_eq!(sent["title"], format!("Draft: {}", new.title));
    assert_eq!((&sent["target_project_id"], &sent["description"]), (&json!(1), &json!(new.body)));
    assert!(glab.calls()[0].contains("projects/2/merge_requests"), "{:?}", glab.calls());
}

#[test]
fn a_gitlab_fork_is_read_with_what_it_came_from() {
    let (fake, d) = (Fake::new("glab"), tempfile::tempdir().expect("temp"));
    let glab = client(&fake, Forge::GitLab, d.path());
    fake.says(
        Asked::Repo,
        json!({"id": 2, "path_with_namespace": "me/r", "default_branch": "main",
               "forked_from_project": {"id": 1, "path_with_namespace": "g/s/r"}}),
    );
    fake.says(Asked::Parent, json!({"id": 1, "path_with_namespace": "g/s/r", "default_branch": "develop"}));
    let mine = glab.repo("me/r").expect("repo");
    let theirs = mine.parent.clone().expect("fork");
    assert_eq!((theirs.name.as_str(), theirs.default_branch.as_str()), ("g/s/r", "develop"));
    assert!(fake.calls()[0].contains("projects/me%2Fr"), "{:?}", fake.calls());
    fake.says(
        Asked::Open,
        json!([{"iid": 3, "web_url": "https://gitlab.com/g/s/r/-/merge_requests/3", "source_branch": "x", "source_project_id": 9},
               {"iid": 4, "web_url": "https://gitlab.com/g/s/r/-/merge_requests/4", "source_branch": "x", "source_project_id": 2}]),
    );
    assert_eq!(glab.open_request(&theirs, &mine, "x").expect("asked").expect("open").number, 4);
}

#[test]
fn what_went_wrong_is_said_with_what_to_do_and_no_credential() {
    let d = tempfile::tempdir().expect("temp");
    let empty = std::env::join_paths([d.path()]).expect("path");
    let why = Client::find((Forge::GitLab, "git.example.com".into()), &empty, d.path(), &Stop::default());
    let why = why.err().expect("none");
    assert!(why.contains("glab") && why.contains("not installed") && why.contains("git.example.com"), "{why}");
    let fake = Fake::new("gh");
    let gh = client(&fake, Forge::GitHub, d.path());
    for (code, said) in
        [(4, "To get started with GitHub CLI, please run:  gh auth login"), (1, "gh: Bad credentials (HTTP 401)")]
    {
        fake.refuses(Asked::Repo, code, said, none());
        let Err(Refused::NotSignedIn(why)) = gh.repo("o/r") else { panic!("{said}") };
        assert!(why.contains("gh auth login --hostname github.com"), "{why}");
    }
    fake.refuses(Asked::Repo, 1, "gh: Not Found (HTTP 404)", json!({"message": "Not Found"}));
    assert_eq!(gh.repo("o/r"), Err(Refused::NotFound));
    fake.refuses(
        Asked::Repo,
        1,
        "gh: Validation Failed (HTTP 422)",
        json!({"message": "Validation Failed", "errors": [{"message": "No commits between main and x"}, {"resource": "PullRequest", "field": "base", "code": "invalid"}]}),
    );
    let Err(Refused::Said(why)) = gh.repo("o/r") else { panic!("said") };
    assert!(why.contains("No commits between main and x") && why.contains("invalid"), "{why}");
    fake.refuses(Asked::Repo, 1, "dial https://me:s3cret@proxy.example/x\u{1b}[2J: refused", none());
    let Err(Refused::Said(why)) = gh.repo("o/r") else { panic!("said") };
    assert!(!why.contains("s3cret") && !why.contains('\u{1b}'), "{why}");
}

#[test]
fn a_program_that_hangs_is_stopped_by_the_person() {
    let (fake, d, stop) = (Fake::new("gh"), tempfile::tempdir().expect("temp"), Stop::default());
    fake.hangs();
    let gh = Client::find((Forge::GitHub, "github.com".into()), &fake.path(), d.path(), &stop).expect("found");
    let asks = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        stop.ask();
    });
    assert_eq!(gh.repo("o/r"), Err(Refused::Stopped));
    asks.join().expect("joined");
}
