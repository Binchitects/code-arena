//! Issues on the forge, as a schedule that starts from one asks about them: which open ones carry a label
//! ([`Client::issues`]), who put the label on last ([`Client::labelled`]), and whether that person may write to the
//! repository ([`Client::may_write`]). All of it only reads.
//!
//! Who put it on is asked because a label alone says little: an issue form can put one on whatever a stranger opens,
//! and so can a robot that reads the issue's text.

use std::path::Path;

use serde_json::Value;

use super::{Client, Forge, NOT_JSON, Refused, address, encoded, known, visible};

/// How many issues are asked for at a time: each comes with its whole text, and what is read of a program's answer
/// has an end.
pub const PAGE: usize = 10;

/// How many of an issue's events are asked for at a time, and how many times at most.
const EVENTS: usize = 100;
const EVENT_PAGES: usize = 5;

/// GitLab's level from which a member may push (a developer).
const DEVELOPER: u64 = 30;

/// An open issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    pub body: String,
    /// Its page (empty: the forge's answer had none that is one).
    pub url: String,
    /// When it was last changed, in the forge's own words: another label, comment or text is another time.
    pub updated: String,
}

/// Who put a label on, and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct By {
    pub name: String,
    /// What the forge calls them in an address: a name, or a number.
    id: String,
    /// Seconds since 1970.
    pub at: i64,
}

/// The repository a folder's issues are asked of: what runs on the host of its remote (`origin`, else the only one),
/// and the repository's path there. Else what to do.
pub fn here(folder: &Path, forges: &Value) -> Result<((Forge, String), String), String> {
    let git =
        |args: &[&str]| crate::ide_git::git(folder, args, None).map(|o| String::from_utf8_lossy(&o).trim().to_string());
    let remotes = git(&["remote"]).map_err(|_| "the folder is not in a git repository".to_string())?;
    let names: Vec<&str> = remotes.lines().collect();
    let name = match names.as_slice() {
        [] => return Err("the repository has no remote, so there is no forge to ask for issues".into()),
        [one] => one,
        all => all.iter().find(|n| **n == "origin").ok_or("the repository has several remotes, none named origin")?,
    };
    let at = git(&["remote", "get-url", name])?;
    let at = address(&at).ok_or_else(|| format!("its remote {} is on no forge", visible(name)))?;
    Ok((known(&at.host, forges)?, at.path))
}

/// A time as both forges write it.
fn seconds(v: &Value) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(v.as_str()?).ok().map(|t| t.timestamp())
}

/// Whether two labels are one: GitHub's names are the same in small and capital letters, GitLab's are not.
fn same(forge: Forge, a: &str, b: &str) -> bool {
    match forge {
        Forge::GitHub => a.to_lowercase() == b.to_lowercase(),
        Forge::GitLab => a == b,
    }
}

impl Client {
    /// What a repository's address in the program's `api` begins with.
    fn of_repository(&self, path: &str) -> String {
        match self.forge {
            Forge::GitHub => format!("repos/{path}"),
            Forge::GitLab => format!("projects/{}", encoded(path)),
        }
    }

    /// So many of the open issues with the label as the forge lists them, those changed last first.
    fn listed(&self, path: &str, label: &str, (many, page): (usize, usize)) -> Result<Vec<Value>, Refused> {
        let (at, label) = (self.of_repository(path), encoded(label));
        let v = self.get(&match self.forge {
            Forge::GitHub => {
                format!("{at}/issues?state=open&labels={label}&sort=updated&direction=desc&per_page={many}&page={page}")
            }
            Forge::GitLab => format!(
                "{at}/issues?state=opened&labels={label}&order_by=updated_at&sort=desc&per_page={many}&page={page}"
            ),
        })?;
        v.as_array().cloned().ok_or_else(|| Refused::Said("the forge's answer has no list of issues in it".into()))
    }

    /// The open issues with the label, those changed last first, a page of [`PAGE`] at a time (from 1); and whether
    /// there may be more. A page too large to be read whole is read an issue at a time, and one too large alone is
    /// passed over: a few long texts of strangers must not keep every other issue from being seen.
    pub fn issues(&self, path: &str, label: &str, page: usize) -> Result<(Vec<Issue>, bool), Refused> {
        let too_large = |e: &Refused| matches!(e, Refused::Said(why) if why.ends_with(NOT_JSON));
        let (all, more) = match self.listed(path, label, (PAGE, page)) {
            Ok(all) => {
                let more = all.len() >= PAGE;
                (all, more)
            }
            Err(e) if too_large(&e) => {
                let (mut all, mut read, mut more) = (Vec::new(), false, true);
                for one in (page - 1) * PAGE + 1..=page * PAGE {
                    match self.listed(path, label, (1, one)) {
                        Ok(list) => {
                            read = true;
                            more = !list.is_empty();
                            all.extend(list);
                        }
                        Err(e) if too_large(&e) => {}
                        Err(e) => return Err(e),
                    }
                    if !more {
                        break;
                    }
                }
                // Not one of them could be read: it is not their length.
                if !read {
                    return Err(e);
                }
                (all, more)
            }
            Err(e) => return Err(e),
        };
        // What was asked for is looked at again: open, an issue (GitHub lists pull requests among them), with the label.
        let asked_for = |i: &&Value| {
            matches!(i["state"].as_str(), Some("open" | "opened"))
                && i["pull_request"].is_null()
                && i["labels"].as_array().is_some_and(|l| {
                    l.iter().filter_map(|l| l.as_str().or(l["name"].as_str())).any(|l| same(self.forge, l, label))
                })
        };
        Ok((all.iter().filter(asked_for).filter_map(|i| self.issue(i)).collect(), more))
    }

    fn issue(&self, v: &Value) -> Option<Issue> {
        let (number, body, url) = match self.forge {
            Forge::GitHub => (&v["number"], &v["body"], &v["html_url"]),
            Forge::GitLab => (&v["iid"], &v["description"], &v["web_url"]),
        };
        let url = url.as_str().and_then(|u| url::Url::parse(u).ok()).filter(|u| matches!(u.scheme(), "http" | "https"));
        Some(Issue {
            number: number.as_u64()?,
            title: v["title"].as_str().unwrap_or("").to_string(),
            body: body.as_str().unwrap_or("").to_string(),
            url: url.map(|u| super::shown(u.as_str())).unwrap_or_default(),
            updated: v["updated_at"].as_str().unwrap_or("").to_string(),
        })
    }

    /// Who put the label on the issue last, when it is on it still. None: the issue's events do not say.
    pub fn labelled(&self, path: &str, number: u64, label: &str) -> Result<Option<By>, Refused> {
        let at = self.of_repository(path);
        let mut by = None;
        for page in 1..=EVENT_PAGES {
            let v = self.get(&match self.forge {
                Forge::GitHub => format!("{at}/issues/{number}/events?per_page={EVENTS}&page={page}"),
                Forge::GitLab => {
                    format!("{at}/issues/{number}/resource_label_events?per_page={EVENTS}&page={page}")
                }
            })?;
            let all = v.as_array().map(Vec::as_slice).unwrap_or_default();
            // The oldest come first.
            for e in all.iter().filter(|e| e["label"]["name"].as_str().is_some_and(|l| same(self.forge, l, label))) {
                let (what, who, id) = match self.forge {
                    Forge::GitHub => (&e["event"], &e["actor"]["login"], e["actor"]["login"].as_str().map(encoded)),
                    Forge::GitLab => {
                        (&e["action"], &e["user"]["username"], e["user"]["id"].as_u64().map(|n| n.to_string()))
                    }
                };
                match what.as_str() {
                    // One whose account is gone has no name: nobody is known to have put it on.
                    Some("labeled" | "add") => {
                        by = (|| Some(By { name: visible(who.as_str()?), id: id?, at: seconds(&e["created_at"])? }))();
                    }
                    Some("unlabeled" | "remove") => by = None,
                    _ => {}
                }
            }
            if all.len() < EVENTS {
                return Ok(by);
            }
        }
        // The newest were not reached, so what was read may be over.
        Ok(None)
    }

    /// Whether they may write to the repository. One the forge does not know there may not; an answer that cannot be
    /// had is an error, never a yes.
    pub fn may_write(&self, path: &str, who: &By) -> Result<bool, Refused> {
        let at = self.of_repository(path);
        let asked = match self.forge {
            Forge::GitHub => self.get(&format!("{at}/collaborators/{}/permission", who.id)),
            Forge::GitLab => self.get(&format!("{at}/members/all/{}", who.id)),
        };
        match asked {
            Ok(v) => Ok(match self.forge {
                Forge::GitHub => matches!(v["permission"].as_str(), Some("admin" | "write")),
                Forge::GitLab => v["state"] == "active" && v["access_level"].as_u64().is_some_and(|l| l >= DEVELOPER),
            }),
            Err(Refused::NotFound) => Ok(false),
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::fake::{Fake, git};
    use super::super::run::Stop;
    use super::*;

    fn client(program: &str, fake: &Fake) -> Client {
        let host = if program == "gh" { (Forge::GitHub, "github.com") } else { (Forge::GitLab, "gitlab.com") };
        Client::find((host.0, host.1.into()), &fake.path(), &std::env::temp_dir(), &Stop::default()).expect("found")
    }

    #[test]
    fn only_open_issues_with_the_label_are_listed_and_a_pull_request_is_none() {
        let gh = Fake::new("gh");
        gh.answers(
            "/issues?state=open",
            &json!([
                {"number": 3, "state": "open", "title": "One", "body": null, "updated_at": "2026-12-01T00:00:00Z",
                 "html_url": "https://github.com/o/r/issues/3", "labels": [{"name": "Agent"}]},
                {"number": 4, "state": "open", "title": "A request", "labels": [{"name": "agent"}], "pull_request": {}},
                {"number": 5, "state": "closed", "title": "Over", "labels": [{"name": "agent"}]},
                {"number": 6, "state": "open", "title": "Other", "labels": [{"name": "bug"}],
                 "html_url": "javascript:alert(1)"},
            ])
            .to_string(),
        );
        let (all, more) = client("gh", &gh).issues("o/r", "agent", 1).expect("listed");
        assert_eq!((all.len(), more), (1, false));
        assert_eq!(
            (all[0].number, all[0].body.as_str(), all[0].url.as_str()),
            (3, "", "https://github.com/o/r/issues/3")
        );
        assert!(
            gh.calls()[0].contains("--method GET") && gh.calls()[0].contains("repos/o/r/issues?"),
            "{:?}",
            gh.calls()
        );

        let glab = Fake::new("glab");
        glab.answers(
            "/issues?state=opened",
            &json!([{"iid": 7, "state": "opened", "title": "T", "description": "D", "labels": ["agent"],
                     "web_url": "https://gitlab.com/g/s/r/-/issues/7", "updated_at": "x"},
                    {"iid": 8, "state": "opened", "title": "T", "labels": ["Agent"]}])
            .to_string(),
        );
        let (all, _) = client("glab", &glab).issues("g/s/r", "agent", 1).expect("listed");
        assert_eq!(all.iter().map(|i| (i.number, i.body.as_str())).collect::<Vec<_>>(), [(7, "D")]);
        assert!(glab.calls()[0].contains("projects/g%2Fs%2Fr/issues?"), "{:?}", glab.calls());
    }

    #[test]
    fn a_page_too_large_to_be_read_is_read_an_issue_at_a_time() {
        let gh = Fake::new("gh");
        let one = |n: u64| {
            json!([{"number": n, "state": "open", "title": "T", "labels": [{"name": "agent"}], "updated_at": "x"}])
                .to_string()
        };
        // Named before the first, whose address is the beginning of its own.
        gh.answers("&per_page=1&page=10", "[]")
            .answers("&per_page=10&page=1", "[{\"number\": 1, \"body\": \"cut he")
            .answers("&per_page=1&page=1", "[{\"number\": 1, \"body\": \"cut he")
            .answers("&per_page=1&page=2", &one(2))
            .answers("&per_page=1&page=3", "[]");
        let (all, more) = client("gh", &gh).issues("o/r", "agent", 1).expect("listed");
        assert_eq!((all.iter().map(|i| i.number).collect::<Vec<_>>(), more), (vec![2], false));
        // A page's worth of them: there may be more after it, though one was passed over.
        for n in 3..=10 {
            gh.answers(&format!("&per_page=1&page={n}"), &one(n));
        }
        let (all, more) = client("gh", &gh).issues("o/r", "agent", 1).expect("listed");
        assert_eq!((all.len(), more), (9, true));
        // A program that never answers with a list is said, not taken for a repository without issues.
        let broken = Fake::new("gh");
        broken.answers("/issues?state=open", "<html>");
        assert!(matches!(client("gh", &broken).issues("o/r", "agent", 1), Err(Refused::Said(s)) if s.contains("JSON")));
    }

    #[test]
    fn the_one_who_put_the_label_on_last_counts_and_one_taken_off_since_is_nobodys() {
        let gh = Fake::new("gh");
        let event = |what: &str, who: &str, label: &str, at: &str| json!({"event": what, "actor": {"login": who}, "label": {"name": label}, "created_at": at});
        let mut all = vec![
            event("labeled", "stranger", "agent", "2026-12-01T00:00:00Z"),
            event("unlabeled", "owner", "agent", "2026-12-02T00:00:00Z"),
            json!({"event": "closed", "actor": {"login": "x"}}),
            event("labeled", "owner", "Agent", "2026-12-03T00:00:00Z"),
            event("labeled", "stranger", "bug", "2026-12-04T00:00:00Z"),
        ];
        gh.answers("/issues/3/events", &json!(all).to_string());
        let c = client("gh", &gh);
        let by = c.labelled("o/r", 3, "agent").expect("asked").expect("known");
        assert_eq!((by.name.as_str(), by.at), ("owner", 1_796_256_000));
        all.push(event("unlabeled", "owner", "agent", "2026-12-05T00:00:00Z"));
        gh.answers("/issues/3/events", &json!(all).to_string());
        assert_eq!(c.labelled("o/r", 3, "agent").expect("asked"), None);
        // An account that is gone.
        gh.answers(
            "/issues/3/events",
            &json!([{"event": "labeled", "actor": null, "label": {"name": "agent"}}]).to_string(),
        );
        assert_eq!(c.labelled("o/r", 3, "agent").expect("asked"), None);
        // More events than are read: the newest are not known.
        let many = vec![event("labeled", "owner", "agent", "2026-12-01T00:00:00Z"); EVENTS];
        gh.answers("/issues/3/events", &json!(many).to_string());
        assert_eq!(c.labelled("o/r", 3, "agent").expect("asked"), None);
    }

    #[test]
    fn a_right_to_write_is_asked_for_and_an_answer_that_cannot_be_had_is_no_yes() {
        let who = |id: &str| By { name: id.into(), id: id.into(), at: 0 };
        let gh = Fake::new("gh");
        gh.answers("/collaborators/owner/", r#"{"permission": "admin"}"#)
            .answers("/collaborators/friend/", r#"{"permission": "write"}"#)
            .answers("/collaborators/reader/", r#"{"permission": "read"}"#)
            .fails("/collaborators/nobody/", "gh: Not Found (HTTP 404)")
            .fails("/collaborators/hidden/", "gh: Must have push access to view this. (HTTP 403)");
        let c = client("gh", &gh);
        for (name, may) in [("owner", true), ("friend", true), ("reader", false), ("nobody", false)] {
            assert_eq!(c.may_write("o/r", &who(name)), Ok(may), "{name}");
        }
        assert!(matches!(c.may_write("o/r", &who("hidden")), Err(Refused::Said(s)) if s.contains("push access")));

        let glab = Fake::new("glab");
        glab.answers("/members/all/1", r#"{"state": "active", "access_level": 30}"#)
            .answers("/members/all/2", r#"{"state": "active", "access_level": 20}"#)
            .answers("/members/all/3", r#"{"state": "blocked", "access_level": 50}"#)
            .fails("/members/all/4", "glab: 404 Not found (HTTP 404)");
        let c = client("glab", &glab);
        for (id, may) in [("1", true), ("2", false), ("3", false), ("4", false)] {
            assert_eq!(c.may_write("g/r", &who(id)), Ok(may), "{id}");
        }
    }

    #[test]
    fn a_folders_repository_is_its_origin_or_its_only_remote_on_a_known_forge() {
        let dir = tempfile::tempdir().expect("ok");
        let at = dir.path();
        let none = Value::Null;
        assert!(here(at, &none).is_err());
        assert!(git(at, &["init", "-q"]));
        assert!(here(at, &none).expect_err("no remote").contains("no remote"));
        assert!(git(at, &["remote", "add", "mine", "git@github.com:o/r.git"]));
        assert_eq!(here(at, &none), Ok(((Forge::GitHub, "github.com".into()), "o/r".into())));
        assert!(git(at, &["remote", "add", "other", "https://gitlab.com/g/s/r"]));
        assert!(here(at, &none).expect_err("two").contains("several remotes"));
        assert!(git(at, &["remote", "add", "origin", "https://git.example.com/g/r"]));
        assert!(here(at, &none).expect_err("unknown host").contains("git.forges"));
        let forges = json!({"git.example.com": "gitlab"});
        assert_eq!(here(at, &forges), Ok(((Forge::GitLab, "git.example.com".into()), "g/r".into())));
    }
}
