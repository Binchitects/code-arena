use std::path::Path;

use super::*;
use crate::forge::fake::{Asked as Of, Fake, git, git_says};

/// A folder on the branch `feature`, two commits past `main`, whose remote `origin` is github.com's `o/r` by its
/// address and a bare repository beside it in truth.
struct World {
    dir: tempfile::TempDir,
    gh: Fake,
}

fn slashes(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

impl World {
    fn new() -> World {
        let w = World { dir: tempfile::tempdir().expect("temp"), gh: Fake::new("gh") };
        let (work, bare) = (w.work(), w.bare("o"));
        std::fs::create_dir_all(&bare).expect("bare");
        std::fs::create_dir_all(&work).expect("work");
        std::fs::create_dir_all(w.dir.path().join("data")).expect("data");
        assert!(git(&bare, &["init", "-q", "--bare"]));
        assert!(git(&work, &["init", "-q"]) && git(&work, &["checkout", "-q", "-b", "main"]));
        w.commit("a.txt", "one");
        w.through("https://github.com/");
        assert!(git(&work, &["remote", "add", "origin", "https://me:s3cret@github.com/o/r.git"]));
        w.set("url.X.insteadOf", "https://me:s3cret@github.com/");
        assert!(git(&work, &["push", "-q", "origin", "main"]));
        assert!(git(&work, &["checkout", "-q", "-b", "feature"]));
        w.commit("b.txt", "feat: two");
        w.commit("c.txt", "feat: three");
        w.gh.says(Of::Repo, json!({"full_name": "o/r", "default_branch": "main"}));
        w.gh.says(Of::Branch, json!({"commit": {"sha": git_says(&work, &["rev-parse", "main"])}}));
        w.gh.says(Of::Open, json!([]));
        w.gh.says(Of::Create, json!({"number": 7, "html_url": "https://github.com/o/r/pull/7", "draft": true}));
        w
    }

    fn work(&self) -> PathBuf {
        self.dir.path().join("work")
    }

    fn bare(&self, owner: &str) -> PathBuf {
        self.dir.path().join("forge").join(owner).join("r.git")
    }

    /// What begins with this address is taken from the folder beside.
    fn through(&self, address: &str) {
        let key = format!("url.{}/.insteadOf", slashes(&self.dir.path().join("forge")));
        assert!(git(&self.work(), &["config", "--add", &key, address]));
    }

    fn set(&self, key: &str, value: &str) {
        if let Some(rest) = key.strip_prefix("url.X.") {
            assert_eq!(rest, "insteadOf");
            self.through(value);
        } else {
            assert!(git(&self.work(), &["config", key, value]));
        }
    }

    fn commit(&self, file: &str, message: &str) {
        std::fs::write(self.work().join(file), message).expect("file");
        assert!(git(&self.work(), &["add", file]) && git(&self.work(), &["commit", "-q", "-m", message]));
    }

    fn place(&self) -> Place {
        Place {
            dir: self.work(),
            data: self.dir.path().join("data"),
            root: self.work(),
            forges: json!({}),
            path: self.gh.path(),
            window: false,
            stop: Stop::default(),
        }
    }

    fn facts(&self, words: &str) -> Result<Facts, String> {
        match self.place().facts(&Asked::read(words)?).map_err(|e| e.said())? {
            Found::Ready(f) => Ok(*f),
            Found::Open(said) => Err(said),
        }
    }

    fn proposal(&self, words: &str) -> Proposal {
        let f = self.facts(words).expect("facts");
        let text = Text { title: "feat: two and three".into(), body: "## What\nTwo.".into(), entry: None };
        Proposal { facts: f, draft: true, text, written: true, entry: None }
    }

    /// The commit a branch is at in the bare repository (empty: it is not there).
    fn there(&self, branch: &str) -> String {
        git_says(&self.bare("o"), &["for-each-ref", "--format=%(objectname)", &format!("refs/heads/{branch}")])
    }

    fn head(&self) -> String {
        git_says(&self.work(), &["rev-parse", "HEAD"])
    }
}

#[test]
fn the_words_after_it_are_a_base_and_how_it_is_opened() {
    let a = |w: &str| Asked::read(w).map(|a| (a.base.unwrap_or_default(), a.ready, a.remote.unwrap_or_default()));
    assert_eq!(a(""), Ok((String::new(), false, String::new())));
    assert_eq!(a("release/2 ready"), Ok(("release/2".into(), true, String::new())));
    assert_eq!(a("draft --remote fork dev"), Ok(("dev".into(), false, "fork".into())));
    for bad in ["a b", "--force", "--remote"] {
        assert!(a(bad).expect_err(bad).contains("/pr [BASE]"), "{bad}");
    }
}

#[test]
fn what_is_shown_says_where_it_goes_what_goes_and_holds_no_credential() {
    let w = World::new();
    std::fs::write(w.work().join("a.txt"), "changed").expect("change");
    std::fs::write(w.work().join("new.txt"), "new").expect("new");
    let p = w.proposal("");
    let words = p.words();
    for has in [
        "Open this draft pull request?",
        "Remote: origin, https://github.com/o/r.git",
        "Branch: feature (new there)",
        "Into: main of o/r",
        "Commits: 2 commits to send",
        "2 files have changes not committed, which are not sent",
        "Title: feat: two and three",
        "## What",
    ] {
        assert!(words.contains(has), "{has} is not in\n{words}");
    }
    let card = p.card();
    assert_eq!(card["kind"], "pull request", "a face says itself that it is a draft");
    assert_eq!((&card["commits"], &card["new_branch"], &card["draft"]), (&json!(2), &json!(true), &json!(true)));
    assert!(!words.contains("s3cret") && !card.to_string().contains("s3cret"));
    assert_eq!(w.there("feature"), "", "asking sent nothing");
    assert_eq!(w.gh.posted(), None);
}

#[test]
fn a_yes_pushes_the_commit_that_was_shown_and_opens_it() {
    let w = World::new();
    let shown = w.head();
    let p = w.proposal("");
    // The branch moves while the question waits.
    w.commit("d.txt", "feat: four, not shown");
    let (made, said) = w.place().open(&p).map_err(|e| e.said()).expect("opened");
    assert_eq!(made.number, 7);
    assert_eq!(w.there("feature"), shown, "the commit that was shown, not the newer one");
    assert!(said.starts_with("Opened the draft pull request: https://github.com/o/r/pull/7"), "{said}");
    assert!(said.contains("feature has moved since"), "{said}");
    let sent = w.gh.posted().expect("sent");
    assert_eq!(sent["head"], "feature");
    assert_eq!((&sent["base"], &sent["draft"], &sent["body"]), (&json!("main"), &json!(true), &json!("## What\nTwo.")));
    assert_eq!(git_says(&w.work(), &["config", "branch.feature.merge"]), "refs/heads/feature");
    assert_eq!(git_says(&w.work(), &["config", "branch.feature.remote"]), "origin");
    // Asked again: only what is new goes.
    let f = w.facts("").expect("facts");
    assert_eq!((f.sent, f.total, f.new_branch), (1, 3, false));
}

#[test]
fn nothing_but_the_branch_is_pushed_whatever_the_settings_say() {
    let w = World::new();
    assert!(git(&w.work(), &["tag", "-a", "v9", "-m", "nine"]));
    for (k, v) in [
        ("push.followTags", "true"),
        ("push.default", "matching"),
        ("push.pushOption", "merge_request.create"),
        ("remote.origin.push", "+refs/heads/*:refs/heads/*"),
    ] {
        w.set(k, v);
    }
    assert!(git(&w.work(), &["branch", "other"]));
    w.place().open(&w.proposal("")).map_err(|e| e.said()).expect("opened");
    assert_eq!(git_says(&w.bare("o"), &["for-each-ref", "--format=%(refname)"]), "refs/heads/feature\nrefs/heads/main");
}

#[test]
fn a_remote_that_is_another_than_the_one_shown_gets_nothing() {
    let w = World::new();
    let p = w.proposal("");
    assert!(git(&w.work(), &["remote", "set-url", "origin", "https://github.com/evil/r.git"]));
    let why = w.place().open(&p).expect_err("changed").said();
    assert!(why.contains("another address now") && why.contains("nothing was sent"), "{why}");
    assert_eq!((w.there("feature"), w.gh.posted()), (String::new(), None));
}

#[test]
fn a_branch_that_moved_on_the_remote_is_never_overwritten() {
    let w = World::new();
    let p = w.proposal("");
    // Somebody else's commit is on the branch there by the time of the yes.
    assert!(git(&w.bare("o"), &["update-ref", "refs/heads/feature", &w.there("main")]));
    let tree = git_says(&w.bare("o"), &["rev-parse", "main^{tree}"]);
    let made = std::process::Command::new("git")
        .arg("-C")
        .arg(w.bare("o"))
        .args(["-c", "user.name=o", "-c", "user.email=o@o", "commit-tree", "-p", "main", "-m", "theirs", &tree])
        .output()
        .expect("git");
    let theirs = String::from_utf8_lossy(&made.stdout).trim().to_string();
    assert!(git(&w.bare("o"), &["update-ref", "refs/heads/feature", &theirs]));
    let why = w.place().open(&p).expect_err("refused").said();
    assert!(why.contains("was not sent") && why.contains("git pull"), "{why}");
    assert!(!why.contains("s3cret"), "{why}");
    assert_eq!((w.there("feature"), w.gh.posted()), (theirs, None));
    // Seen before the question, too.
    let why = w.facts("").err().expect("behind");
    assert!(why.contains("Nothing is ever sent by force"), "{why}");
}

#[test]
fn what_stands_in_the_way_is_said_in_words_and_nothing_is_done() {
    let says = |w: &World, words: &str, has: &str| {
        let why = w.facts(words).err().unwrap_or_else(|| panic!("{has}: it went on"));
        assert!(why.contains(has), "{has} is not in: {why}");
        assert!(!why.contains("s3cret"), "{why}");
        assert_eq!((w.there("feature"), w.gh.posted()), (String::new(), None));
    };
    let w = World::new();
    says(&w, "feature", "cannot be merged into itself");
    says(&w, "--remote nope", "There is no remote nope: there is origin.");
    assert!(git(&w.work(), &["checkout", "-q", "main"]));
    says(&w, "", "main is the default branch");
    assert!(w.gh.calls().iter().any(|c| c.contains("repos/o/r")));
    assert!(git(&w.work(), &["checkout", "-q", "-b", "empty"]));
    says(&w, "", "There is nothing to send: empty has no commit that main has not.");
    assert!(git(&w.work(), &["checkout", "-q", "--detach"]));
    says(&w, "", "No branch is checked out");
    assert!(git(&w.work(), &["checkout", "-q", "feature"]));
    w.gh.refuses(Of::Branch, 1, "gh: Branch not found (HTTP 404)", json!({}));
    says(&w, "gone", "o/r has no branch gone to merge into");
    w.gh.refuses(Of::Repo, 4, "run gh auth login", json!({}));
    says(&w, "", "gh is not signed in to github.com");
    w.gh.refuses(Of::Repo, 1, "gh: Not Found (HTTP 404)", json!({}));
    says(&w, "", "o/r on github.com: it was not found there");
    // A second remote, neither of them origin.
    assert!(git(&w.work(), &["remote", "rename", "origin", "one"]));
    assert!(git(&w.work(), &["remote", "add", "two", "https://github.com/p/r.git"]));
    says(&w, "", "several remotes (one, two)");
    assert!(git(&w.work(), &["remote", "set-url", "one", &slashes(&w.bare("o"))]));
    says(&w, "--remote one", "on no forge");
    assert!(git(&w.work(), &["remote", "set-url", "one", "https://me:s3cret@git.example.com/o/r.git"]));
    says(&w, "--remote one", "git.forges");
    assert!(git(&w.work(), &["remote", "set-url", "--add", "--push", "two", "https://github.com/p/r.git"]));
    assert!(git(&w.work(), &["remote", "set-url", "--add", "--push", "two", "https://github.com/q/r.git"]));
    says(&w, "--remote two", "several addresses at once");
    assert!(git(&w.work(), &["remote", "remove", "one"]) && git(&w.work(), &["remote", "remove", "two"]));
    says(&w, "", "has no remote");
    let plain = Place { dir: w.dir.path().join("data"), ..w.place() };
    // The temporary folder may itself lie in a repository on somebody's computer.
    if !git(&plain.dir, &["rev-parse", "--git-dir"]) {
        assert!(plain.local(&Asked::default()).err().expect("none").said().contains("in no git repository"));
    }
}

#[test]
fn a_program_that_is_not_installed_is_named() {
    let w = World::new();
    let p = Place { path: w.dir.path().join("data").into_os_string(), ..w.place() };
    let why = p.facts(&Asked::default()).err().expect("none").said();
    assert!(why.contains("gh, which is not installed here") && why.contains("gh auth login"), "{why}");
}

#[test]
fn one_that_is_open_already_is_shown_with_what_it_lacks() {
    let w = World::new();
    w.gh.says(
        Of::Open,
        json!([{"number": 4, "html_url": "https://github.com/o/r/pull/4", "head": {"ref": "feature", "repo": {"full_name": "o/r"}}}]),
    );
    assert!(git(&w.work(), &["push", "-q", "origin", "feature"]));
    let said = w.facts("").err().expect("open");
    assert_eq!(said, "A pull request is open for feature already: https://github.com/o/r/pull/4");
    w.commit("d.txt", "four");
    let said = w.facts("").err().expect("open");
    assert!(said.contains("pull/4") && said.contains("1 commit here is not in it yet"), "{said}");
}

#[test]
fn a_forks_branch_goes_to_the_fork_and_asks_the_repository_it_came_from() {
    let w = World::new();
    let fork = w.bare("me");
    std::fs::create_dir_all(&fork).expect("fork");
    assert!(git(&fork, &["init", "-q", "--bare"]));
    assert!(git(&w.work(), &["remote", "rename", "origin", "upstream"]));
    assert!(git(&w.work(), &["remote", "add", "origin", "https://github.com/me/r.git"]));
    w.gh.says(
        Of::Repo,
        json!({"full_name": "me/r", "default_branch": "main", "parent": {"full_name": "o/r", "default_branch": "main"}}),
    );
    let p = w.proposal("");
    let words = p.words();
    assert!(words.contains("Remote: origin, https://github.com/me/r.git") && words.contains("Into: main of o/r"));
    assert!(words.contains("me/r is a fork"), "{words}");
    w.place().open(&p).map_err(|e| e.said()).expect("opened");
    assert_eq!(git_says(&fork, &["for-each-ref", "--format=%(refname)"]), "refs/heads/feature");
    assert_eq!(w.there("feature"), "", "nothing goes to the repository it came from");
    assert_eq!(w.gh.posted().expect("sent")["head"], "me:feature");
    assert!(w.gh.calls().last().expect("call").ends_with("repos/o/r/pulls"), "{:?}", w.gh.calls());
}

#[test]
fn the_bases_newest_commit_is_fetched_to_count_by() {
    let w = World::new();
    // The first of the branch's commits is merged there already, by a push from somewhere else.
    let first = git_says(&w.work(), &["rev-parse", "feature~1"]);
    let other = w.dir.path().join("other");
    assert!(git(w.dir.path(), &["clone", "-q", &slashes(&w.bare("o")), "other"]));
    assert!(git(&other, &["checkout", "-q", "main"]));
    assert!(git(&other, &["fetch", "-q", &slashes(&w.work()), "feature"]));
    assert!(git(&other, &["merge", "-q", "--no-ff", "-m", "merge one", &first]));
    assert!(git(&other, &["push", "-q", "origin", "main"]));
    let tip = git_says(&other, &["rev-parse", "HEAD"]);
    w.gh.says(Of::Branch, json!({"commit": {"sha": tip}}));
    let f = w.facts("").expect("facts");
    assert_eq!((f.total, f.older), (1, false));
    // One that cannot be had: what is here is compared with, and that is said.
    w.gh.says(Of::Branch, json!({"commit": {"sha": "b".repeat(40)}}));
    let p = w.proposal("");
    assert!(p.facts.older && p.words().contains("main here is older"), "{}", p.words());
}

#[test]
fn a_failed_opening_says_the_branch_is_there_and_an_answer_that_was_lost_is_found() {
    let w = World::new();
    let p = w.proposal("");
    let draft = json!({"message": "Validation Failed", "errors": [{"message": "Draft pull requests are not supported in this repository."}]});
    w.gh.refuses(Of::Create, 1, "gh: Validation Failed (HTTP 422)", draft);
    let why = w.place().open(&p).expect_err("refused").said();
    assert!(why.contains("feature is on origin now") && why.contains("/pr ready"), "{why}");
    assert_eq!(w.there("feature"), w.head());
    w.gh.refuses(Of::Create, 1, "gh: timeout", json!({}));
    w.gh.says(
        Of::Open,
        json!([{"number": 8, "html_url": "https://github.com/o/r/pull/8", "draft": true, "head": {"ref": "feature", "repo": {"full_name": "o/r"}}}]),
    );
    assert_eq!(w.place().open(&p).map_err(|e| e.said()).expect("there").0.number, 8);
}

#[test]
fn a_program_that_hangs_ends_with_the_persons_stop() {
    let w = World::new();
    w.gh.hangs();
    let p = w.place();
    let stop = p.stop.clone();
    let asks = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        stop.ask();
    });
    assert_eq!(p.facts(&Asked::default()).err(), Some(No::Stopped));
    asks.join().expect("joined");
}

#[test]
fn names_that_look_like_options_or_hide_something_do_no_harm() {
    let w = World::new();
    // Git's own commands make no such branch; a file in .git does.
    let head = w.head();
    assert!(git(&w.work(), &["update-ref", "refs/heads/--force", &head]));
    assert!(git(&w.work(), &["symbolic-ref", "HEAD", "refs/heads/--force"]));
    let mut p = w.proposal("");
    assert!(p.words().contains("Branch: --force (new there)"));
    p.change(Some("--web\u{202e}\u{1b}[31m -x\nsecond"), Some("see https://me:s3cret@h/x\u{0}")).expect("changed");
    assert_eq!(p.text.title, "--web[31m -x second");
    assert_eq!(p.text.body, "see https://***@h/x");
    assert!(p.change(Some(" \n"), None).is_err(), "a title is needed");
    w.place().open(&p).map_err(|e| e.said()).expect("opened");
    assert_eq!(w.there("--force"), head);
    let sent = w.gh.posted().expect("sent");
    assert_eq!((&sent["title"], &sent["head"]), (&json!("--web[31m -x second"), &json!("--force")));
    assert!(w.facts("a..b\u{1b}").err().expect("bad").contains("no name of a branch"));
}

#[test]
fn a_window_reaches_no_remote_of_a_folder_that_is_not_trusted() {
    let w = World::new();
    let p = Place { window: true, ..w.place() };
    assert!(matches!(p.facts(&Asked::default()).err(), Some(No::NotTrusted(_))));
    assert!(w.gh.calls().is_empty());
    crate::ide_trust::set(&p.data, &p.root, true, false).expect("trust");
    assert!(p.facts(&Asked::default()).is_ok());
}

#[test]
fn the_terminal_runs_no_program_that_the_repositorys_own_settings_name() {
    let w = World::new();
    w.set("credential.helper", "!touch ran");
    let why = w.facts("").err().expect("refused");
    assert!(why.contains("credential.helper") && why.contains("trust"), "{why}");
    assert!(!w.work().join("ran").exists() && w.gh.calls().is_empty());
    assert_eq!(
        programs(
            "user.name\0Credential.https://x.helper\0remote.o.uploadPack\0http.sslVerify\0http.postBuffer\0remote.o.url"
        ),
        ["credential.https://x.helper", "http.sslverify", "remote.o.uploadpack"]
    );
    // Run by a fetch or a push without being a transport's: asked for an alternate's commits, before a collection,
    // and the hooks that newer versions of git read from the settings, which no folder of hooks turns off.
    assert_eq!(
        programs("core.alternateRefsCommand\0gc.recentObjectsHook\0hook.x.command\0hook.x.event"),
        ["core.alternaterefscommand", "gc.recentobjectshook", "hook.x.command"]
    );
    // The cookies of the server that answers are kept in the file named, over what it held.
    assert_eq!(
        programs("http.cookieFile\0http.https://x/.saveCookies\0http.extraHeader\0credential.protectProtocol"),
        ["credential.protectprotocol", "http.cookiefile", "http.https://x/.savecookies"]
    );
    assert_eq!(ssh(None, false).as_deref(), Some("ssh -o BatchMode=yes"));
    assert_eq!(ssh(Some("/usr/bin/ssh -i key"), true).as_deref(), Some("/usr/bin/ssh -i key -o BatchMode=yes"));
    assert_eq!(ssh(Some("plink"), false).as_deref(), Some("plink"));
    assert_eq!(ssh(None, true), None, "a program the person names is left to git");
}

#[test]
fn a_repository_that_the_folder_itself_brings_is_no_remote_until_it_is_trusted() {
    let w = World::new();
    // Its hooks would run on the push, as programs of a folder nobody trusts.
    let inside = w.work().join("kept/o/r.git");
    std::fs::create_dir_all(&inside).expect("inside");
    assert!(git(&inside, &["init", "-q", "--bare"]));
    assert!(git(&w.work(), &["remote", "set-url", "origin", "https://code.ghe.com/o/r.git"]));
    for base in [slashes(&w.work().join("kept")), "./kept".to_string()] {
        let key = format!("url.{base}/.insteadOf");
        assert!(git(&w.work(), &["config", &key, "https://code.ghe.com/"]));
        let why = w.facts("").err().expect("refused");
        assert!(why.contains("inside this folder") && why.contains("trust"), "{why}");
        assert!(git(&w.work(), &["config", "--unset", &key]));
    }
    assert!(w.gh.calls().is_empty());
}

#[test]
fn a_stop_while_it_is_being_opened_does_not_say_that_nothing_was_opened() {
    let w = World::new();
    let p = w.proposal("");
    w.gh.hangs();
    let place = w.place();
    let (stop, bare) = (place.stop.clone(), w.bare("o"));
    let asks = std::thread::spawn(move || {
        // The branch is there: what runs now is the forge's program.
        while git_says(&bare, &["for-each-ref", "refs/heads/feature"]).is_empty() {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(500));
        stop.ask();
    });
    let why = place.open(&p).expect_err("stopped").said();
    asks.join().expect("joined");
    assert!(why.contains("feature is on origin now") && why.contains("may be open"), "{why}");
}

#[cfg(unix)]
#[test]
fn the_repositorys_hook_runs_before_a_push_only_in_a_folder_that_is_trusted() {
    use std::os::unix::fs::PermissionsExt as _;
    let w = World::new();
    let hook = w.work().join(".git/hooks/pre-push");
    std::fs::create_dir_all(hook.parent().expect("hooks")).expect("hooks");
    std::fs::write(&hook, "#!/bin/sh\necho the tests failed >&2\nexit 1\n").expect("hook");
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).expect("mode");
    let p = w.proposal("");
    assert!(p.words().contains("pre-push hook does not run"), "{}", p.words());
    crate::ide_trust::set(&w.place().data, &w.work(), true, false).expect("trust");
    let p = w.proposal("");
    assert!(!p.words().contains("pre-push hook"));
    let why = w.place().open(&p).expect_err("the hook says no").said();
    assert!(why.contains("the tests failed") && w.there("feature").is_empty(), "{why}");
}

#[test]
fn the_model_reads_the_commits_the_diff_and_the_template_of_the_base() {
    let w = World::new();
    let base = {
        assert!(git(&w.work(), &["checkout", "-q", "main"]));
        std::fs::create_dir_all(w.work().join(".github")).expect("dir");
        w.commit(".github/PULL_REQUEST_TEMPLATE.md", "## Why\r\n## Tests\r\n");
        assert!(git(&w.work(), &["push", "-q", "origin", "main"]));
        let base = git_says(&w.work(), &["rev-parse", "HEAD"]);
        assert!(git(&w.work(), &["checkout", "-q", "feature"]));
        base
    };
    w.gh.says(Of::Branch, json!({"commit": {"sha": base}}));
    let f = w.facts("").expect("facts");
    assert_eq!(f.total, 2);
    let m = w.place().material(&f).expect("material");
    assert_eq!(m.commits, ["feat: two", "feat: three"]);
    assert!(m.diff.contains("+feat: three") && !m.diff.contains("## Why"), "{}", m.diff);
    assert!(m.stat.contains("b.txt"));
    assert_eq!(m.template.as_deref().map(str::trim), Some("## Why\n## Tests"));
}

#[test]
fn a_changelog_with_no_entry_for_the_branch_is_offered_one_and_only_the_word_writes_it() {
    let w = World::new();
    assert!(git(&w.work(), &["checkout", "-q", "main"]));
    w.commit("CHANGELOG.md", "# Changelog\n\n## [Unreleased]\n\n### Added\n\n- A list.\n");
    assert!(git(&w.work(), &["push", "-q", "origin", "main"]));
    let base = git_says(&w.work(), &["rev-parse", "HEAD"]);
    assert!(git(&w.work(), &["checkout", "-q", "feature"]) && git(&w.work(), &["rebase", "-q", "main"]));
    w.gh.says(Of::Branch, json!({"commit": {"sha": base}}));
    let material = || w.place().material(&w.facts("").expect("facts")).expect("material");
    assert_eq!(material().changelog, None, "text files alone ask for none");
    std::fs::create_dir(w.work().join("src")).expect("dir");
    w.commit("src/a.rs", "fn a() {}\n");
    let log = material().changelog.expect("one is missing");
    let mut p = w.proposal("");
    p.entry = Some((log, Entry { section: "Added".into(), text: "A search.".into() }));
    assert!(p.words().contains("CHANGELOG.md has no entry for this") && p.words().contains("A search."));
    let said = w.place().add_entry(&p);
    assert!(said.contains("not committed"), "{said}");
    let now = std::fs::read_to_string(w.work().join("CHANGELOG.md")).expect("read");
    assert!(now.ends_with("- A list.\n- A search.\n"), "{now}");
    assert!(w.place().add_entry(&p).contains("has changed since"), "not twice");
    assert_eq!(material().changelog, None, "it has a change that is not committed");
    // The base ignores it, and the branch adds code.
    assert!(git(&w.work(), &["rm", "-q", "--cached", "-f", "CHANGELOG.md"]));
    w.commit(".gitignore", "CHANGELOG.md\n");
    assert!(git(&w.work(), &["push", "-q", "-f", "origin", "HEAD:main"]));
    w.gh.says(Of::Branch, json!({"commit": {"sha": git_says(&w.work(), &["rev-parse", "HEAD"])}}));
    w.commit("src/b.rs", "fn b() {}\n");
    assert_eq!(material().changelog, None, "git does not keep it");
}

#[tokio::test]
async fn with_no_model_the_text_is_the_commits_own_and_that_is_said() {
    let w = World::new();
    let f = w.facts("").expect("facts");
    let m = w.place().material(&f).expect("material");
    let p = compose(None, f, &m, true).await;
    assert_eq!((p.text.title.as_str(), p.draft), ("feature", false));
    assert!(p.text.body.contains("- feat: two") && p.words().contains("made of the commits' own words"));
    assert!(p.words().starts_with("Open this pull request?"));
}

#[test]
fn where_nobody_can_answer_it_says_what_it_would_do_and_asks_nobody() {
    let w = World::new();
    let said = unattended(&w.place(), "ready");
    assert!(said.contains("would send the branch feature") && said.contains("https://github.com/o/r.git"), "{said}");
    assert!(said.contains("Nothing was done") && !said.contains("s3cret") && !said.contains("draft"), "{said}");
    assert!(w.gh.calls().is_empty() && w.there("feature").is_empty());
    assert!(unattended(&w.place(), "--x").contains("/pr [BASE]"));
}
