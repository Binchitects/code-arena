//! Arena's security review in the Problems view: the latest review of the folder's repository (its project in
//! Arena's GitLab, named by the `origin` remote) at the branch checked out, its open findings as problems.
//!
//! - `security_review{refresh?, key?}` [T] → `problems{source: "security", items, review, key}`. Without `refresh`
//!   the review read last for this folder is said again; with it (or when none was read) Arena is asked, one call
//!   at a time (a request while one runs is answered when it ends) and for 20 s at most. It is also asked when the
//!   driver starts and when the folder is another, kept until a face asks for it.
//! - `items`: `{path, line, col: 0, severity, code, message, fix}`: critical and high are errors, medium warnings,
//!   low infos; `code` the CWE (else the rule); `message` the title, "(known exploited)" after it when CISA lists
//!   it; `fix` Arena's words asking the agent to fix it (the weakness, its path, its data flow, the references).
//!   Paths are the folder's: a finding outside it (the folder is part of its repository) is left out.
//! - `review`: `{name, url, at, count}` (`name` "group/project at branch", `url` its page in Arena, `at` when it
//!   ended), or `{said}` when there is none to show: not signed in, no origin, an older Arena, none yet, or why it
//!   could not be read.

use std::path::Path;
use std::sync::{Mutex, PoisonError};

use ca_arena::ArenaClient;
use ca_arena::security::{Finding, Latest, ReviewError};
use serde_json::{Value, json};

use crate::ide_ext::{Shared, send};

/// What the review keeps for the driver's life: the folder it is for, the reply said last, and whether a call
/// runs (with the key of a request that came meanwhile: it is answered when the call ends).
#[derive(Default)]
struct Kept {
    folder: Mutex<String>,
    said: Mutex<Option<Value>>,
    running: Mutex<Option<Option<Value>>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The driver started, or the folder is another: the review is read for it.
pub fn start(sh: &Shared) {
    let kept = sh.kept.of::<Kept>();
    let other = {
        let mut f = lock(&kept.folder);
        let other = *f != sh.folder;
        f.clone_from(&sh.folder);
        other
    };
    if other {
        *lock(&kept.said) = None;
    }
    ask(sh, Value::Null, true, false);
}

/// `security_review{refresh?, key?}`.
pub fn asked(sh: &Shared, m: &Value) {
    let key = m.get("key").filter(|k| k.is_string() || k.is_number()).cloned().unwrap_or(Value::Null);
    ask(sh, key, m["refresh"].as_bool().unwrap_or(false), true);
}

/// Arena is asked (or the reply kept is said again). `tell` false keeps the reply without saying it: the read at
/// start, before any face has its state, is said when a face asks for it.
fn ask(sh: &Shared, key: Value, refresh: bool, tell: bool) {
    let kept = sh.kept.of::<Kept>();
    if !refresh && let Some(said) = lock(&kept.said).clone() {
        send(&sh.out, keyed(said, &key));
        return;
    }
    {
        let mut running = lock(&kept.running);
        if let Some(waiting) = running.as_mut() {
            *waiting = Some(key);
            return;
        }
        *running = Some(None);
    }
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        *lock(&kept.running) = None;
        return;
    };
    let sh = sh.clone();
    rt.spawn(async move {
        let mut key = key;
        let mut tell = tell;
        loop {
            let reply = read(&sh).await;
            let kept = sh.kept.of::<Kept>();
            if *lock(&kept.folder) == sh.folder {
                *lock(&kept.said) = Some(reply.clone());
                if tell {
                    send(&sh.out, keyed(reply, &key));
                }
            }
            let mut running = lock(&kept.running);
            match running.as_mut().and_then(Option::take) {
                Some(next) => (key, tell) = (next, true),
                None => {
                    *running = None;
                    return;
                }
            }
        }
    });
}

fn keyed(mut v: Value, key: &Value) -> Value {
    if !key.is_null() {
        v["key"] = key.clone();
    }
    v
}

/// The repository as git says it: the `origin` remote's URL (else the first remote's), the branch checked out and
/// the folder's place in the repository (`sub/dir/`, or empty).
struct Repo {
    url: Option<String>,
    branch: Option<String>,
    prefix: String,
}

fn repo(dir: &Path) -> Repo {
    let text = |args: &[&str]| {
        crate::ide_git::git(dir, args, None)
            .ok()
            .map(|o| String::from_utf8_lossy(&o).trim().to_string())
            .filter(|t| !t.is_empty())
    };
    let url = text(&["remote", "get-url", "origin"]).or_else(|| {
        let first = text(&["remote"])?.lines().next()?.to_string();
        text(&["remote", "get-url", &first])
    });
    Repo {
        url,
        branch: text(&["symbolic-ref", "--quiet", "--short", "HEAD"]),
        prefix: text(&["rev-parse", "--show-prefix"]).unwrap_or_default(),
    }
}

/// A remote's URL as Arena names the repository: its path on the host (`group/sub/project`), without `.git`. None
/// for a remote on this machine. The URL's user and password are never part of it.
pub fn project_of(url: &str) -> Option<String> {
    let url = url.trim();
    let path = if let Some((_, rest)) = url.split_once("://") {
        if url.starts_with("file://") {
            return None;
        }
        let (_, path) = rest.split_once('/')?;
        path
    } else {
        // scp-like: user@host:group/project.
        let (host, path) = url.split_once(':')?;
        if host.is_empty() || host.contains('/') || host.contains('\\') || host.len() == 1 {
            return None;
        }
        path
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path).trim_end_matches('/');
    (path.contains('/') && !path.split('/').any(str::is_empty)).then(|| path.to_string())
}

/// The reply with the review, or with why there is none.
async fn read(sh: &Shared) -> Value {
    let Some(arena) = sh.arena.clone().filter(ArenaClient::has_key) else {
        return none("Not signed in to Arena: its security reviews are not read here.");
    };
    let dir = sh.workspace.root().to_path_buf();
    let Ok(repo) = tokio::task::spawn_blocking(move || repo(&dir)).await else {
        return none("This folder has no origin to name its repository by.");
    };
    let Some(project) = repo.url.as_deref().and_then(project_of) else {
        return none("This folder has no origin to name its repository by.");
    };
    match arena.latest_security_review(&project, repo.branch.as_deref()).await {
        Ok(latest) => reply(&latest, &project, repo.branch.as_deref(), &repo.prefix, arena.base()),
        Err(ReviewError::Arena(e)) => none(&format!("Arena did not give its security reviews: {e}")),
        Err(e) => none(&e.to_string()),
    }
}

fn none(said: &str) -> Value {
    json!({"type": "problems", "source": "security", "items": [], "review": {"said": said}})
}

/// The problems of a review, in the folder `prefix` is of its repository.
pub fn reply(latest: &Latest, project: &str, branch: Option<&str>, prefix: &str, base: &str) -> Value {
    let Some(scan) = &latest.scan else {
        let at = branch.map(|b| format!(" at {b}")).unwrap_or_default();
        return none(&format!(
            "No security review of {project}{at} in Arena yet: start one in Code Studio \u{2192} Security."
        ));
    };
    let items: Vec<Value> = latest.findings.iter().filter_map(|f| item(f, prefix)).collect();
    let name = match &scan.branch {
        Some(b) if !b.is_empty() => format!("{} at {b}", scan.project),
        _ => scan.project.clone(),
    };
    let url = if scan.link.starts_with('/') {
        format!("{}{}", base.trim_end_matches('/'), scan.link)
    } else {
        scan.link.clone()
    };
    json!({"type": "problems", "source": "security", "items": items,
        "review": {"name": name, "url": url, "at": scan.finished_at, "count": latest.findings.len()}})
}

fn item(f: &Finding, prefix: &str) -> Option<Value> {
    let path = f.path.trim_start_matches('/').strip_prefix(prefix)?;
    if path.is_empty() {
        return None;
    }
    let severity = match f.severity.as_str() {
        "critical" | "high" => "error",
        "medium" => "warning",
        _ => "info",
    };
    let code = if f.cwe.is_empty() { f.rule.clone().unwrap_or_default() } else { f.cwe.clone() };
    let mut message = if f.title.is_empty() { f.kind.clone() } else { f.title.clone() };
    if f.severity == "critical" {
        message.push_str(" (critical");
        message.push_str(if f.exploited { ", known exploited)" } else { ")" });
    } else if f.exploited {
        message.push_str(" (known exploited)");
    }
    Some(json!({"path": path, "line": f.line.max(1), "col": 0, "severity": severity, "code": code,
        "message": message, "fix": f.ask}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ca_arena::security::Scan;

    #[test]
    fn a_remote_names_its_project_without_user_or_password() {
        assert_eq!(project_of("git@gitlab.corp:pay/api.git").as_deref(), Some("pay/api"));
        assert_eq!(project_of("ssh://git@gitlab.corp:2222/pay/sub/api.git").as_deref(), Some("pay/sub/api"));
        assert_eq!(project_of("https://user:fake-token@gitlab.corp/pay/api.git/").as_deref(), Some("pay/api"));
        assert_eq!(project_of("https://gitlab.corp/pay/api/").as_deref(), Some("pay/api"));
        assert_eq!(project_of("/srv/git/api.git"), None);
        assert_eq!(project_of("file:///srv/git/pay/api.git"), None);
        assert_eq!(project_of("C:\\repos\\api"), None);
        assert_eq!(project_of("https://gitlab.corp/api"), None);
    }

    fn finding(path: &str, line: u64, severity: &str, exploited: bool) -> Finding {
        Finding {
            id: "f".into(),
            kind: "code".into(),
            path: path.into(),
            line,
            severity: severity.into(),
            exploited,
            cwe: "CWE-89".into(),
            rule: None,
            title: "SQL injection".into(),
            ask: "Fix this security weakness".into(),
        }
    }

    #[test]
    fn findings_are_problems_by_severity_in_the_folder() {
        let latest = Latest {
            scan: Some(Scan {
                id: "s".into(),
                project: "pay/api".into(),
                branch: Some("main".into()),
                commit: None,
                finished_at: Some("2026-11-02T10:00:00Z".into()),
                link: "/code/security/s".into(),
            }),
            findings: vec![
                finding("srv/a.rs", 0, "critical", true),
                finding("srv/b.rs", 3, "medium", false),
                finding("srv/c.rs", 3, "low", false),
                finding("other/d.rs", 3, "high", false),
            ],
        };
        let r = reply(&latest, "pay/api", Some("main"), "srv/", "https://arena.test/");
        let items = r["items"].as_array().expect("in the test");
        assert_eq!(items.len(), 3);
        assert_eq!(items[0]["path"], "a.rs");
        assert_eq!(items[0]["line"], 1);
        assert_eq!(items[0]["severity"], "error");
        assert_eq!(items[0]["code"], "CWE-89");
        assert_eq!(items[0]["message"], "SQL injection (critical, known exploited)");
        assert_eq!(items[0]["fix"], "Fix this security weakness");
        assert_eq!((items[1]["severity"].as_str(), items[2]["severity"].as_str()), (Some("warning"), Some("info")));
        assert_eq!(r["review"]["name"], "pay/api at main");
        assert_eq!(r["review"]["url"], "https://arena.test/code/security/s");
        assert_eq!(r["review"]["count"], 4);
    }

    #[test]
    fn no_review_yet_is_said() {
        let r = reply(&Latest::default(), "pay/api", Some("dev"), "", "https://arena.test");
        assert_eq!(r["items"], json!([]));
        assert!(
            r["review"]["said"]
                .as_str()
                .expect("in the test")
                .starts_with("No security review of pay/api at dev in Arena yet")
        );
        assert_eq!(keyed(r, &json!(7))["key"], 7);
    }
}
