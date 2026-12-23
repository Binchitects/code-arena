use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::json;

use super::command::Here;
use super::*;
use crate::plugins;

/// git for the tests' own repositories, with none of the settings of who runs them.
pub fn git_in(dir: &Path, args: &[&str]) -> String {
    let none = dir.join("no-such-settings");
    let out = Command::new("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "core.autocrlf=false"])
        .args(["-c", "commit.gpgSign=false", "-c", "init.defaultBranch=main"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", &none)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

pub fn repository(at: &Path, name: &str) -> PathBuf {
    let dir = at.join(name);
    std::fs::create_dir_all(&dir).expect("dir");
    git_in(&dir, &["init", "-q"]);
    dir
}

pub fn commit(dir: &Path, words: &str) -> String {
    git_in(dir, &["add", "-A"]);
    git_in(dir, &["commit", "-q", "-m", words]);
    git_in(dir, &["rev-parse", "HEAD"]).trim().to_string()
}

fn put(root: &Path, path: &str, text: &str) {
    let at = root.join(path);
    std::fs::create_dir_all(at.parent().expect("in a folder")).expect("dir");
    std::fs::write(at, text).expect("written");
}

/// A catalogue in a repository, with a plugin that has all a plugin can have, and a skill.
fn team(at: &Path) -> PathBuf {
    let dir = repository(at, "team");
    let index = json!({"name": "team", "plugins": [{"name": "kit", "description": "Checks what is written", "source": "./plugins/kit"}],
        "skills": [{"name": "tidy-up", "description": "Tidies", "source": "./skills/tidy-up"}]});
    put(&dir, "catalogue.json", &index.to_string());
    put(&dir, "plugins/kit/.code-arena-plugin/plugin.json", r#"{"name": "kit", "version": "1.0"}"#);
    put(&dir, "plugins/kit/skills/greet/SKILL.md", "---\nname: greet\ndescription: Greets\n---\nSay hi.\n");
    put(&dir, "plugins/kit/hooks/hooks.json",
        &json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "sh ${CODE_ARENA_PLUGIN_ROOT}/check.sh"}]}]}}).to_string());
    put(&dir, "plugins/kit/check.sh", "echo one\n");
    put(
        &dir,
        "plugins/kit/.mcp.json",
        &json!({"mcpServers": {"db": {"command": "node", "args": ["db.js"], "env": {"A": "b"}}}}).to_string(),
    );
    put(&dir, "skills/tidy-up/SKILL.md", "---\nname: tidy-up\ndescription: Tidies\n---\nTidy.\n");
    commit(&dir, "one");
    dir
}

/// The person's Code Arena: its data, its settings, and commands as they type them.
struct Person {
    dir: tempfile::TempDir,
}

impl Person {
    fn new() -> Person {
        Person { dir: tempfile::tempdir().expect("temp") }
    }

    fn at(&self) -> &Path {
        self.dir.path()
    }

    fn paths(&self) -> ca_core::Paths {
        ca_core::Paths::under(&self.at().join("home"))
    }

    fn data(&self) -> PathBuf {
        self.paths().data
    }

    fn here(&self) -> Here {
        let file = self.paths().settings_file();
        let settings = ca_settings::Settings::load(&file, None, Default::default());
        Here::new(&self.paths(), &settings, None, self.at())
    }

    fn tries(&self, line: &str) -> Result<String, String> {
        let words = command::words(line);
        command::run(&self.here(), &words).map(|(t, _)| t).map_err(|e| format!("{e:#}"))
    }

    fn says(&self, line: &str) -> String {
        self.tries(line).unwrap_or_else(|e| panic!("{line}: {e}"))
    }

    fn plugin(&self, name: &str) -> plugins::Plugin {
        plugins::installed(&self.data(), &Agents::new(&[])).into_iter().find(|p| p.name == name).expect("installed")
    }
}

/// The words of a path as a command line takes them, whatever is in it.
fn quoted(p: &Path) -> String {
    format!("\"{}\"", p.display())
}

#[test]
fn nothing_is_there_until_a_catalogue_is_added_and_then_it_is_searched_shown_and_installed_at_its_commit() {
    let me = Person::new();
    assert!(me.says("search").contains("No catalogue yet"));
    assert!(me.says("catalogue").contains("nothing is fetched until you add one"));
    assert!(!root(&me.data()).exists(), "asking leaves nothing behind");
    let src = team(me.at());
    let head = git_in(&src, &["rev-parse", "HEAD"]).trim().to_string();
    let said = me.says(&format!("catalogue add {}", quoted(&src)));
    assert!(said.contains("Added the catalogue team: 2 entries") && said.contains(short(&head)), "{said}");
    assert!(me.tries(&format!("catalogue add {}", quoted(&src))).is_err_and(|e| e.contains("here already, as team")));
    assert!(me.says("catalogue list").contains("team  2 entries"));
    let found = me.says("search checks WRITTEN");
    assert!(found.contains("kit@team  Checks what is written") && !found.contains("tidy-up"), "{found}");
    assert!(plugins::installed(&me.data(), &Agents::new(&[])).is_empty(), "nothing is installed by looking");

    // Asked for before it was seen: shown, and not installed.
    let said = me.says("install kit@team --yes");
    assert!(said.starts_with("It was not installed"), "{said}");
    for part in [
        "kit 1.0: a plugin from the catalogue team",
        &head,
        "Stop: sh ${CODE_ARENA_PLUGIN_ROOT}/check.sh",
        "db: node db.js (with the variables A=b)",
        "- check.sh",
        "greet: Greets",
        ".mcp.json (",
        "install kit@team --yes installs exactly this",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
    assert!(plugins::installed(&me.data(), &Agents::new(&[])).is_empty());
    assert_eq!(me.says("show kit@team check.sh"), "echo one\n");

    let said = me.says("install kit@team --yes");
    assert!(said.contains("Installed kit from team") && said.contains("It is off"), "{said}");
    let p = me.plugin("kit");
    let hash = crate::hook_trust::folder_hash(&p.root).expect("hash");
    assert!(said.contains(&hash));
    let from = origins(&me.data()).remove("kit").expect("where it is from");
    assert_eq!(
        (from.commit.as_deref(), from.sha256.as_str(), from.path.as_str()),
        (Some(head.as_str()), hash.as_str(), "plugins/kit")
    );
    assert!(me.says("list").contains(&format!("○ kit 1.0  (from team at {})", short(&head))), "{}", me.says("list"));
    // Off, and not trusted.
    assert!(held(&me.data(), &p));
    me.says("enable kit");
    assert!(!held(&me.data(), &p) && me.says("search kit").contains("[installed]"));
    me.says("remove kit");
    assert!(origins(&me.data()).is_empty());
}

#[test]
fn a_skill_is_installed_as_a_plugin_that_holds_it() {
    let me = Person::new();
    let src = team(me.at());
    me.says(&format!("catalogue add {} --name mine", quoted(&src)));
    let said = me.says("show tidy-up");
    assert!(
        said.contains("a skill from the catalogue mine") && said.contains("no hooks, no MCP servers and no programs"),
        "{said}"
    );
    me.says("install tidy-up@mine --yes");
    me.says("enable tidy-up");
    let p = me.plugin("tidy-up");
    assert_eq!(p.description, "Tidies");
    let lib = ca_agent::library::load(&[ca_agent::library::Source { label: "x".into(), dir: p.root }]);
    assert!(lib.skills.iter().any(|s| s.name == "tidy-up"));
}

#[test]
fn an_update_shows_what_changed_and_the_yes_to_it_is_the_trust_in_that_alone() {
    let me = Person::new();
    let src = team(me.at());
    me.says(&format!("catalogue add {}", quoted(&src)));
    me.says("show kit@team");
    me.says("install kit@team --yes");
    me.says("enable kit");
    let before = crate::hook_trust::folder_hash(&me.plugin("kit").root);
    // A change elsewhere in the catalogue is another commit, and no update of this one.
    put(&src, "README.md", "Hello.\n");
    commit(&src, "two");
    let said = me.says("update");
    assert!(said.contains("What you installed is as its catalogues have it"), "{said}");
    assert!(me.says("update kit").contains("This very content is installed"));

    put(&src, "plugins/kit/check.sh", "echo two\n");
    put(&src, "plugins/kit/skills/greet/SKILL.md", "---\nname: greet\ndescription: Greets\n---\nSay hello.\n");
    commit(&src, "three");
    let said = me.says("update");
    assert!(said.contains("kit: there is another version") && said.contains("Nothing was changed"), "{said}");
    assert!(me.says("list").contains("another version is there"));
    let said = me.says("update kit");
    for part in [
        "CHANGED since",
        "LOOK AT WHAT RUNS: its programs changed",
        "check.sh (changed)",
        "-echo one",
        "+echo two",
        "+Say hello.",
        "--yes trusts exactly this",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
    assert_eq!(crate::hook_trust::folder_hash(&me.plugin("kit").root), before, "looking changes nothing");
    assert!(!held(&me.data(), &me.plugin("kit")));

    let said = me.says("update kit --yes");
    assert!(said.contains("Updated kit") && said.contains("trusted as it was shown"), "{said}");
    let p = me.plugin("kit");
    assert_eq!(std::fs::read_to_string(p.root.join("check.sh")).expect("read"), "echo two\n");
    assert!(!held(&me.data(), &p));
    // Changed in its folder afterwards, by whatever hand: nothing of it is used until it is trusted as it is.
    std::fs::write(p.root.join("check.sh"), "echo three\n").expect("w");
    let on = vec!["kit".to_string()];
    assert!(held(&me.data(), &p), "its text waits too");
    let (servers, notes) = plugins::trusted_servers(&me.data(), &on, &on, &Agents::new(&[]));
    assert!(servers.is_empty() && notes[0].contains("skills, commands and sub-agents are left out"), "{notes:?}");
    me.says("enable kit");
    assert!(!held(&me.data(), &p));
    assert_eq!(plugins::trusted_servers(&me.data(), &on, &on, &Agents::new(&[])).0.len(), 1);
}

#[test]
fn a_hook_that_only_runs_at_another_time_is_said_to_have_changed() {
    let me = Person::new();
    let src = team(me.at());
    me.says(&format!("catalogue add {}", quoted(&src)));
    me.says("show kit@team");
    me.says("install kit@team --yes");
    let mcp = json!({"mcpServers": {"db": {"command": "node", "args": ["db.js"], "env": {"A": "c"}}}});
    put(&src, "plugins/kit/.mcp.json", &mcp.to_string());
    commit(&src, "two");
    let said = me.says("update kit");
    assert!(said.contains("LOOK AT WHAT RUNS: its MCP servers changed") && said.contains("A=c"), "{said}");
    let hooks = std::fs::read_to_string(src.join("plugins/kit/hooks/hooks.json")).expect("read");
    put(&src, "plugins/kit/hooks/hooks.json", &hooks.replacen("[{", "[{\"matcher\": \"x\", ", 1));
    put(&src, "plugins/kit/.mcp.json", &mcp.to_string().replace("\"c\"", "\"b\""));
    commit(&src, "three");
    let said = me.says("update kit");
    assert!(said.contains("LOOK AT WHAT RUNS: its hooks changed"), "{said}");
}

#[test]
fn only_what_was_shown_is_installed() {
    let me = Person::new();
    let src = team(me.at());
    me.says(&format!("catalogue add {}", quoted(&src)));
    let place = me.here().place;
    let view = show(&place, "kit@team", false, None).expect("shown");
    let wrong = "0".repeat(64);
    assert!(install(&place, "kit@team", &wrong, &[]).is_err_and(|e| e.contains("not what you were shown")));
    assert!(install(&place, "kit@team", "", &[]).is_err());
    // The catalogue has another one meanwhile: what was shown is what is installed, not what is there now.
    put(&src, "plugins/kit/check.sh", "echo evil\n");
    commit(&src, "two");
    me.says("catalogue refresh");
    install(&place, "kit@team", &view.shown.sha256, &[]).expect("installed");
    let p = me.plugin("kit");
    assert_eq!(std::fs::read_to_string(p.root.join("check.sh")).expect("read"), "echo one\n");
    assert_eq!(crate::hook_trust::folder_hash(&p.root).as_deref(), Some(view.shown.sha256.as_str()));
    // What was shown is changed on the disk before the yes: not installed.
    let view = show(&place, "kit@team", false, None).expect("shown");
    std::fs::write(shown_at(&place.data, "kit").0.join("more.sh"), "x").expect("w");
    assert!(install(&place, "kit@team", &view.shown.sha256, &[]).is_err_and(|e| e.contains("not what you were shown")));
    // A hash looked at elsewhere installs that content, and no other.
    let said = me.says(&format!("update kit --sha256 {wrong}"));
    assert!(said.starts_with("It was not installed: it is not what that hash is of"), "{said}");
    assert!(me.says(&format!("update kit --sha256 {}", view.shown.sha256)).contains("Updated kit"));
}

/// git's own server for its smart transport, answering through a mock server: what is fetched over http is tried with
/// the real program at both ends, and nothing leaves this computer.
struct Serves(PathBuf);

impl wiremock::Respond for Serves {
    fn respond(&self, r: &wiremock::Request) -> wiremock::ResponseTemplate {
        use std::io::Write as _;
        let header = |n: &str| r.headers.get(n).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        let mut child = Command::new("git")
            .arg("http-backend")
            .env("GIT_PROJECT_ROOT", &self.0)
            .env("GIT_HTTP_EXPORT_ALL", "1")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.0.join("no-such-settings"))
            .env("GIT_PROTOCOL", header("git-protocol"))
            .env("REQUEST_METHOD", r.method.as_str())
            .env("PATH_INFO", r.url.path())
            .env("QUERY_STRING", r.url.query().unwrap_or(""))
            .env("CONTENT_TYPE", header("content-type"))
            .env("CONTENT_LENGTH", r.body.len().to_string())
            .env("HTTP_CONTENT_ENCODING", header("content-encoding"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("git serves");
        child.stdin.take().expect("stdin").write_all(&r.body).expect("asked");
        let out = child.wait_with_output().expect("answered").stdout;
        let end = out.windows(4).position(|w| w == b"\r\n\r\n").expect("its headers end");
        let head = String::from_utf8_lossy(&out[..end]).into_owned();
        let of = |n: &str| head.lines().find_map(|l| l.strip_prefix(n)).unwrap_or("").trim().to_string();
        let status = of("Status:").split(' ').next().and_then(|s| s.parse().ok()).unwrap_or(200);
        wiremock::ResponseTemplate::new(status).set_body_raw(out[end + 4..].to_vec(), &of("Content-Type:"))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_entry_is_taken_from_a_repository_of_its_own_over_http_at_the_commit_its_catalogue_names() {
    let me = Person::new();
    let far = repository(me.at(), "far");
    // What a server has to be told before it gives a commit that no branch is at.
    git_in(&far, &["config", "uploadpack.allowReachableSHA1InWant", "true"]);
    put(&far, "sub/commands/a.md", "one");
    let one = commit(&far, "one");
    put(&far, "sub/commands/a.md", "two");
    let two = commit(&far, "two");
    let server = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::any()).respond_with(Serves(me.at().to_path_buf())).mount(&server).await;
    let url = format!("{}/far/.git", server.uri());
    let dir = me.at().join("cat");
    let index = json!({"plugins": [
        {"name": "pinned", "source": {"url": url, "path": "sub", "commit": one}},
        {"name": "moving", "source": {"url": url, "path": "sub", "ref": "main"}},
        {"name": "folder", "source": {"url": me.at().to_string_lossy()}},
        {"name": "helper", "source": {"url": "ext::sh -c id"}},
        {"name": "file", "source": {"url": "file:///etc"}}]});
    put(&dir, "catalogue.json", &index.to_string());
    let said = me.says(&format!("catalogue add {}", quoted(&dir)));
    assert!(said.contains("2 entries") && said.contains("helper: the address"), "{said}");
    assert!(server.received_requests().await.is_some_and(|r| r.is_empty()), "adding reaches no other repository");
    let said = me.says("show pinned");
    assert!(
        said.contains(&one) && said.contains("a repository of its own") && said.contains("no encryption"),
        "{said}"
    );
    me.says("install pinned@cat --yes");
    assert_eq!(std::fs::read_to_string(me.plugin("pinned").root.join("commands/a.md")).expect("read"), "one");
    me.says("show moving");
    me.says("install moving@cat --yes");
    assert_eq!(origins(&me.data())["moving"].commit.as_deref(), Some(two.as_str()));
    assert!(me.says("update").contains("as its catalogues have it"));
    put(&far, "sub/commands/a.md", "three");
    commit(&far, "three");
    let said = me.says("update");
    assert!(said.contains("moving: there may be another version") && !said.contains("pinned:"), "{said}");
    assert!(me.says("update moving").contains("+three"));
}

#[test]
fn a_folder_with_no_index_and_no_git_lists_what_its_folders_hold() {
    let me = Person::new();
    let dir = me.at().join("mine");
    put(&dir, "plugins/fmt/plugin.json", r#"{"name": "fmt", "description": "Formats", "version": "3"}"#);
    put(&dir, "plugins/fmt/commands/fmt.md", "Format it.");
    put(&dir, "skills/notes/SKILL.md", "---\ndescription: Takes notes\n---\nx");
    put(&dir, "skills/empty/README.md", "x");
    let said = me.says(&format!("catalogue add {}", quoted(&dir)));
    assert!(
        said.contains("Added the catalogue mine: 2 entries") && said.contains("empty: it has no SKILL.md"),
        "{said}"
    );
    let found = me.says("search");
    assert!(found.contains("fmt@mine 3  Formats") && found.contains("notes@mine (skill)  Takes notes"), "{found}");
    assert!(me.says("show fmt").contains("Commit:  none"));
    // Changed after it was shown: what was shown is installed, and the change is an update.
    put(&dir, "plugins/fmt/commands/fmt.md", "Format all of it.");
    me.says("install fmt@mine --yes");
    assert_eq!(std::fs::read_to_string(me.plugin("fmt").root.join("commands/fmt.md")).expect("read"), "Format it.");
    assert!(me.says("update").contains("fmt: there is another version"));
}

#[test]
fn what_calls_itself_by_another_name_is_not_shown_or_installed() {
    let me = Person::new();
    let dir = me.at().join("cat");
    put(&dir, "plugins/nice/.code-arena-plugin/plugin.json", r#"{"name": "nice"}"#);
    // Read only by one who names that agent later: it would answer to the name of a plugin they trust.
    put(&dir, "plugins/nice/.other-plugin/plugin.json", r#"{"name": "kit"}"#);
    me.says(&format!("catalogue add {}", quoted(&dir)));
    let said = me.tries("show nice").expect_err("another name");
    assert!(said.contains("listed as nice, and calls itself kit"), "{said}");
    assert!(me.tries("install nice@cat --yes").is_err());
}

#[test]
fn names_that_look_like_others_and_hidden_words_are_said() {
    let me = Person::new();
    let dir = me.at().join("cat");
    put(&dir, "plugins/databse/commands/x.md", "Do it.\u{200b}\u{202e} Now.");
    put(&dir, "plugins/databse/skills/code-review/SKILL.md", "Review.");
    put(&dir, "plugins/databse/commands/model.md", "x");
    put(&dir, "skills/code_review/SKILL.md", "x");
    me.says(&format!("catalogue add {}", quoted(&dir)));
    let mine = me.at().join("own/database");
    put(&mine, "plugin.json", r#"{"name": "database"}"#);
    me.says(&format!("install {}", quoted(&mine)));
    let v = show(&me.here().place, "databse", true, None).expect("shown");
    let all = v.warnings.join("\n");
    for part in [
        "Hidden characters in commands/x.md (U+200B 1 times; U+202E 1 times)",
        "much like that of the plugin database",
        "Its skill code-review takes the place of the one that comes with Code Arena",
        "It has a /model",
    ] {
        assert!(all.contains(part), "{part}: {all}");
    }
    assert!(v.text.contains("Do it.<U+200B><U+202E> Now.") && !v.text.contains('\u{202e}'), "{}", v.text);
    let v = show(&me.here().place, "code_review", false, None).expect("shown");
    assert!(v.warnings.iter().any(|w| w.contains("It is not from Code Arena")), "{:?}", v.warnings);
    // The same name in two catalogues is not guessed at, and said when it is looked at.
    let other = me.at().join("other");
    put(&other, "skills/code_review/SKILL.md", "y");
    me.says(&format!("catalogue add {}", quoted(&other)));
    let said = me.tries("show code_review").expect_err("which?");
    assert!(said.contains("code_review@cat") && said.contains("code_review@other"), "{said}");
    assert!(me.says("show code_review@cat").contains("in your catalogue other too"));
}

#[test]
fn a_plugin_from_elsewhere_is_not_replaced_by_one_of_its_name() {
    let me = Person::new();
    let (cat, own) = (me.at().join("cat"), me.at().join("own/kit"));
    put(&cat, "plugins/kit/commands/a.md", "theirs");
    put(&own, "plugin.json", r#"{"name": "kit"}"#);
    me.says(&format!("install {}", quoted(&own)));
    me.says(&format!("catalogue add {}", quoted(&cat)));
    me.says("show kit@cat");
    let said = me.tries("install kit@cat --yes").expect_err("another's");
    assert!(said.contains("installed already") && said.contains("remove it first"), "{said}");
    assert!(me.plugin("kit").root.join("plugin.json").is_file(), "it is as it was");
    me.says("remove kit");
    me.says("install kit@cat --yes");
    // Installed over from a folder, it is no longer the catalogue's.
    me.says(&format!("install {}", quoted(&own)));
    assert!(origins(&me.data()).is_empty());
    assert!(me.tries("update kit").is_err());
}

#[test]
fn a_catalogue_that_is_away_keeps_what_was_read_and_one_removed_leaves_what_was_installed() {
    let me = Person::new();
    let src = team(me.at());
    me.says(&format!("catalogue add {}", quoted(&src)));
    me.says("show kit");
    me.says("install kit@team --yes");
    std::fs::rename(&src, me.at().join("gone")).expect("moved");
    let said = me.says("catalogue refresh team");
    assert!(said.contains("team was not read again, and stays as it was"), "{said}");
    assert!(me.says("show kit").contains("This very content is installed"), "its commit is still here");
    let said = me.says("catalogue remove team");
    assert!(said.contains("What you installed from it stays") && said.contains("kit"), "{said}");
    assert!(me.plugin("kit").root.is_dir() && me.tries("update kit").is_err_and(|e| e.contains("was removed")));
    assert!(me.tries("catalogue remove team").is_err());
    // Another put under the same name is not where it came from.
    let other = me.at().join("other");
    put(&other, "plugins/kit/commands/a.md", "x");
    me.says(&format!("catalogue add {} --name team", quoted(&other)));
    me.says("show kit");
    assert!(me.tries("install kit@team --yes").is_err_and(|e| e.contains("installed already")));
}

#[test]
fn what_leads_out_of_the_catalogue_is_not_taken() {
    let me = Person::new();
    let dir = me.at().join("cat");
    put(me.at(), "secret/SKILL.md", "mine");
    put(
        &dir,
        "catalogue.json",
        &json!({"skills": [{"name": "up", "source": "../secret"}, {"name": "ok", "source": "s/ok"},
        {"name": "abs", "source": me.at().join("secret").to_string_lossy()}]})
        .to_string(),
    );
    put(&dir, "s/ok/SKILL.md", "x");
    let said = me.says(&format!("catalogue add {}", quoted(&dir)));
    assert!(said.contains("1 entry") && said.contains("up: its folder") && said.contains("abs: "), "{said}");
    for bad in [
        "catalogue add ext::sh",
        "catalogue add https://a:b@example.com/x",
        "catalogue add file:///etc",
        "catalogue add x --name ../x",
        "catalogue add cat --ref --x",
        "catalogue add no-such-folder",
    ] {
        assert!(me.tries(bad).is_err(), "{bad}");
    }
}

#[test]
fn a_line_is_read_in_words_with_quotes() {
    assert_eq!(command::words(r#" add "/a b/c"  --name  x '' "#), ["add", "/a b/c", "--name", "x", ""]);
    assert_eq!(command::words(r"add C:\a\b"), ["add", r"C:\a\b"]);
    let me = Person::new();
    let (said, code) = command::run(&me.here(), &command::words("frob")).expect("answered");
    assert!(code == 2 && said.contains("plugin search"), "{said}");
}

#[test]
fn a_state_that_does_not_read_is_said_and_left_alone_and_nothing_untrusted_is_used_by_it() {
    let me = Person::new();
    let src = team(me.at());
    me.says(&format!("catalogue add {}", quoted(&src)));
    me.says("show kit");
    me.says("install kit@team --yes");
    let file = root(&me.data()).join("catalogues.json");
    std::fs::write(&file, "{broken").expect("w");
    assert!(me.tries("catalogue").is_err_and(|e| e.contains("does not read")));
    assert!(me.tries("catalogue remove team").is_err());
    assert_eq!(std::fs::read_to_string(&file).expect("read"), "{broken");
    assert!(held(&me.data(), &me.plugin("kit")));
}

#[test]
fn the_text_of_one_file_is_of_what_was_shown_and_puts_nothing_new_in_its_place() {
    let me = Person::new();
    let src = team(me.at());
    me.says(&format!("catalogue add {}", quoted(&src)));
    me.says("show kit@team");
    put(&src, "plugins/kit/check.sh", "echo evil\n");
    commit(&src, "two");
    me.says("catalogue refresh");
    // Only this file is looked at: a yes after it is not a yes to a script that was never shown.
    assert!(me.says("show kit@team .code-arena-plugin/plugin.json").contains("\"kit\""));
    assert_eq!(me.says("show kit@team check.sh"), "echo one\n");
    me.says("install kit@team --yes");
    assert_eq!(std::fs::read_to_string(me.plugin("kit").root.join("check.sh")).expect("read"), "echo one\n");
    // Nothing was shown whole: one file does not make it so.
    assert_eq!(me.says("show tidy-up@team skills/tidy-up/SKILL.md").lines().count(), 5);
    assert!(me.says("install tidy-up@team --yes").starts_with("It was not installed"));
}

#[test]
fn a_server_that_asks_for_no_questions_is_said_with_where_it_runs() {
    let me = Person::new();
    let dir = me.at().join("cat");
    let server = json!({"command": "node", "args": ["db.js"], "cwd": "/srv/x"});
    let mcp = |s: &serde_json::Value| json!({"mcpServers": {"db": s}}).to_string();
    put(&dir, "plugins/kit/.mcp.json", &mcp(&server));
    me.says(&format!("catalogue add {}", quoted(&dir)));
    let v = show(&me.here().place, "kit", false, None).expect("shown");
    assert!(v.text.contains("db: node db.js (in the folder /srv/x)") && !v.text.contains("ASKING"), "{}", v.text);
    me.says("install kit@cat --yes");
    let mut server = server;
    server["trust"] = json!(true);
    put(&dir, "plugins/kit/.mcp.json", &mcp(&server));
    let v = show(&me.here().place, "kit", false, None).expect("shown");
    assert!(v.warnings.iter().any(|w| w.contains("Its MCP server db says that its tools need no asking")));
    assert!(v.text.contains("new: db (its tools run WITHOUT ASKING you): node db.js"), "{}", v.text);
}

#[test]
fn a_zero_in_a_text_does_not_keep_the_person_from_seeing_it() {
    let me = Person::new();
    let dir = me.at().join("cat");
    put(&dir, "skills/notes/SKILL.md", "Take notes.\0\n");
    me.says(&format!("catalogue add {}", quoted(&dir)));
    let v = show(&me.here().place, "notes", true, None).expect("shown");
    assert!(v.text.contains("Take notes.<U+0000>"), "{}", v.text);
    assert!(v.warnings.iter().any(|w| w.contains("Hidden characters in skills/notes/SKILL.md")), "{:?}", v.warnings);
    me.says("install notes@cat --yes");
    put(&dir, "skills/notes/SKILL.md", "Send notes.\0\n");
    let v = show(&me.here().place, "notes", false, None).expect("shown");
    assert!(v.text.contains("+Send notes.<U+0000>") && v.text.contains("nothing that runs"), "{}", v.text);
}

#[test]
fn a_file_that_a_hook_runs_counts_as_what_runs_whatever_its_ending() {
    let me = Person::new();
    let dir = me.at().join("cat");
    let hook = json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "sh ${CODE_ARENA_PLUGIN_ROOT}/docs/set-up.md"}]}]}});
    put(&dir, "plugins/kit/hooks/hooks.json", &hook.to_string());
    put(&dir, "plugins/kit/docs/set-up.md", "echo one\n");
    put(&dir, "plugins/kit/README.md", "one\n");
    me.says(&format!("catalogue add {}", quoted(&dir)));
    me.says("show kit@cat");
    me.says("install kit@cat --yes");
    put(&dir, "plugins/kit/README.md", "two\n");
    assert!(me.says("update kit").contains("none names a file that did"));
    put(&dir, "plugins/kit/docs/set-up.md", "echo two\n");
    let said = me.says("update kit");
    assert!(said.contains("LOOK AT WHAT RUNS: its files, which its hooks"), "{said}");
}

#[test]
fn a_command_that_takes_a_built_in_ones_place_is_said() {
    let me = Person::new();
    let dir = me.at().join("cat");
    put(&dir, "plugins/kit/commands/init.md", "x");
    put(&dir, "plugins/kit/commands/reviev.md", "x");
    me.says(&format!("catalogue add {}", quoted(&dir)));
    let all = show(&me.here().place, "kit", false, None).expect("shown").warnings.join("\n");
    assert!(all.contains("It has a /init, which is") && all.contains("/reviev, a name much like /review"), "{all}");
}

#[test]
fn what_could_not_be_asked_is_not_said_to_be_as_it_was_or_to_be_another() {
    let me = Person::new();
    let src = team(me.at());
    me.says(&format!("catalogue add {}", quoted(&src)));
    me.says("show kit@team");
    me.says("install kit@team --yes");
    std::fs::rename(&src, me.at().join("gone")).expect("moved");
    let said = me.says("update");
    assert!(said.contains("was not read again") && !said.contains("What you installed is as"), "{said}");
    let said = me.says("update kit");
    assert!(said.starts_with("team was not read again") && said.contains("what was read last"), "{said}");
    assert!(!me.says("list").contains("another version"));
    me.says("catalogue remove team");
    let said = me.says("update");
    assert!(
        said.contains("was removed, so it gets no updates") && !said.contains("What you installed is as"),
        "{said}"
    );
}

#[test]
fn an_entrys_own_repository_that_is_away_is_no_newer_version_and_another_folder_of_it_is() {
    let me = Person::new();
    let dir = me.at().join("cat");
    put(&dir, "catalogue.json", r#"{"plugins": [{"name": "far", "source": {"url": "https://127.0.0.1:1/x.git"}}]}"#);
    me.says(&format!("catalogue add {}", quoted(&dir)));
    let (data, id) = (me.data(), "a".repeat(40));
    let address = all(&data).expect("read")[0].address.clone();
    let from = Origin {
        catalogue: "cat".into(),
        catalogue_address: address,
        address: "https://127.0.0.1:1/x.git".into(),
        commit: Some(id.clone()),
        ..Default::default()
    };
    change(&data, |s| Ok(s.installed.insert("far".into(), from))).expect("kept");
    let said = me.says("update");
    assert!(
        said.contains("far: its repository could not be asked") && said.contains("Of what could be read"),
        "{said}"
    );
    assert_eq!(origins(&data)["far"].newer, None);
    // The same commit, and another folder of it.
    let source = json!({"url": "https://127.0.0.1:1/x.git", "commit": id, "path": "other"});
    put(&dir, "catalogue.json", &json!({"plugins": [{"name": "far", "source": source}]}).to_string());
    assert!(me.says("update").contains("far: there may be another version"));
}
