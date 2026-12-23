//! The forge a repository's remote is on (GitHub, GitLab, or a host of one's own that runs either), reached through
//! the program the person installed and signed in to: `gh` or `glab`. Code Arena holds no token for it.
//!
//! Which program is the host's to say ([`known`]): github.com and gitlab.com are known, another host is named in the
//! setting `git.forges`. A name that only looks like a forge's is not taken for one: the program could hand its token
//! to that host.
//!
//! Every question and every change goes through the program's `api` command ([`Client::get`], [`Client::post`]): both
//! have it, it speaks JSON both ways, it never asks or opens an editor, never pushes, reads nothing of the project,
//! and takes the person's words on its standard input, so that nothing of them is read as an option. What is done
//! with it has one function for both forges: [`Client::repo`], [`Client::branch`], [`Client::open_request`] and
//! [`Client::create`]. A new verb is one more such function.
//!
//! [`draft`] is the schedules' own way, which pushes nothing; [`run`] is how a program is run and stopped.

pub mod checks;
pub mod draft;
#[cfg(test)]
pub mod fake;
pub mod issues;
pub mod pull;
pub mod run;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};

use run::{Halt, Stop};

/// How long the forge's program is waited for.
pub const WAIT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Forge {
    GitHub,
    GitLab,
}

impl Forge {
    /// The person's program for it.
    pub fn program(self) -> &'static str {
        match self {
            Forge::GitHub => "gh",
            Forge::GitLab => "glab",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Forge::GitHub => "GitHub",
            Forge::GitLab => "GitLab",
        }
    }

    /// What it calls a request to merge a branch.
    pub fn request(self) -> &'static str {
        match self {
            Forge::GitHub => "pull request",
            Forge::GitLab => "merge request",
        }
    }
}

/// Where a remote is: its host and the repository's path there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    /// In small letters, with its port when it is reached over http at one of its own.
    pub host: String,
    /// `owner/repository`, on GitLab with every group before it.
    pub path: String,
}

/// Reads a remote's address, however it is written (`https://…`, `ssh://…`, `git@host:path`). None: it is a folder,
/// or not one a forge has.
pub fn address(remote: &str) -> Option<Address> {
    let remote = remote.trim();
    let (host, path) = if remote.contains("://") {
        let url = url::Url::parse(remote).ok()?;
        let host = url.host_str()?.trim_end_matches('.').to_ascii_lowercase();
        let host = match (url.scheme(), url.port()) {
            ("http" | "https", Some(port)) => format!("{host}:{port}"),
            ("http" | "https" | "ssh" | "git" | "git+ssh" | "ssh+git", _) => host,
            _ => return None,
        };
        (host, url.path().to_string())
    } else {
        let (host, path) = short(remote)?;
        (host.to_ascii_lowercase(), path.to_string())
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let plain = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '+' | '~'))
    };
    (path.contains('/') && path.split('/').all(plain)).then(|| Address { host, path: path.to_string() })
}

/// `[user@]host:path`, as ssh's short form has it. A single letter before the colon is a drive of Windows'.
fn short(remote: &str) -> Option<(&str, &str)> {
    let (host, path) = remote.split_once(':')?;
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    (host.len() > 1 && host.chars().all(plain)).then_some((host, path))
}

/// A remote's address as it may be shown: no user, password, query or anything else that may be a secret in it.
pub fn shown(remote: &str) -> String {
    const UNREAD: &str = "an address that cannot be read";
    let remote = remote.trim();
    // `HELPER::…`, for a program of git's own that reaches the remote: what follows is an address or its own words.
    if let Some((helper, rest)) = remote.split_once("::")
        && !helper.is_empty()
        && helper.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '.'))
    {
        return format!("{helper}::{}", if rest.contains("://") { shown(rest) } else { "…".into() });
    }
    if remote.contains("://") {
        let Ok(mut url) = url::Url::parse(remote) else { return UNREAD.into() };
        // No host is read in it, so nor is what stands before the host.
        if url.cannot_be_a_base() {
            return UNREAD.into();
        }
        let _ = url.set_username("");
        let _ = url.set_password(None);
        url.set_query(None);
        url.set_fragment(None);
        return visible(url.as_str());
    }
    // A name and a password written before the host without `https://`, or with it written wrong: none of it is said.
    let cut = |text: &str| text.rsplit_once('@').map(|(_, rest)| format!("***@{rest}"));
    match short(remote) {
        Some((host, path)) => visible(&cut(path).unwrap_or_else(|| format!("{host}:{path}"))),
        None => {
            let folder = remote.replace('\\', "/");
            let named = folder.starts_with(['/', '.', '~']) || folder.get(1..3) == Some(":/");
            visible(&if named { folder } else { cut(&folder).unwrap_or(folder) })
        }
    }
}

/// Text as it is, without what would hide or turn round a part of it on a screen: control characters (a line's end
/// and a tab stay), and the marks that change the direction of writing or show nothing.
pub fn visible(text: &str) -> String {
    let hides = |c: char| {
        c.is_control() && !matches!(c, '\n' | '\t')
            || matches!(c, '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{061c}' | '\u{e0000}'..='\u{e007f}')
    };
    text.chars().filter(|c| !hides(*c)).collect()
}

/// The forge on a host, and the host its program is told: known by itself, or named by the setting `git.forges`
/// (`forges`), where a host may also stand for another (an alias of the person's ssh settings). Else what to do.
pub fn known(host: &str, forges: &Value) -> Result<(Forge, String), String> {
    let itself = |host: &str| match host {
        "github.com" | "www.github.com" | "ssh.github.com" => Some((Forge::GitHub, "github.com".to_string())),
        "gitlab.com" | "www.gitlab.com" | "altssh.gitlab.com" => Some((Forge::GitLab, "gitlab.com".to_string())),
        _ if host.ends_with(".ghe.com") => Some((Forge::GitHub, host.to_string())),
        _ => None,
    };
    if let Some(found) = itself(host) {
        return Ok(found);
    }
    // Its name as the setting has it, with or without the port.
    let bare = host.split(':').next().unwrap_or(host);
    let named = forges.as_object().and_then(|all| {
        [host, bare].iter().find_map(|h| all.iter().find(|(k, _)| k.trim().eq_ignore_ascii_case(h)).map(|(_, v)| v))
    });
    let named = named.and_then(Value::as_str).map(|v| v.trim().to_ascii_lowercase());
    match named.as_deref() {
        Some("github") => Ok((Forge::GitHub, host.to_string())),
        Some("gitlab") => Ok((Forge::GitLab, host.to_string())),
        Some(other) => itself(other).ok_or_else(|| {
            format!(
                "The setting git.forges says {} of {host}: it takes github, gitlab, or the host it is another name of (github.com).",
                visible(other)
            )
        }),
        None => Err(format!(
            "Code Arena does not know what runs on {host}. Say it in your settings, with github or gitlab: \"git.forges\": {{\"{host}\": \"gitlab\"}}."
        )),
    }
}

/// How the words of a program that answered with something else end: a whole answer, or one past what is read of it.
const NOT_JSON: &str = "answered with something that is not JSON";

/// What a program is started with, so that it asks nothing, colours nothing and never has Arena's key.
fn quiet(cmd: &mut Command) {
    cmd.env("GH_PROMPT_DISABLED", "1")
        .env("NO_COLOR", "1")
        .env("GLAB_NO_PROMPT", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GLAB_CHECK_UPDATE", "false")
        .env_remove("GH_FORCE_TTY")
        .env_remove("CLICOLOR_FORCE")
        // With either on, they print what they send and get.
        .env_remove("GH_DEBUG")
        .env_remove("DEBUG")
        .env_remove("ARENA_API_KEY");
}

/// What the CLI said, as a person reads it: its last non-empty line.
fn last_line(text: &str) -> String {
    text.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(300).collect()
}

/// Text as it stands in an address: everything but letters, digits and `-_.~` written as bytes.
fn encoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Why the forge did not do what it was asked.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    NotFound,
    /// The person's program holds no sign-in that this host takes. With what to do.
    NotSignedIn(String),
    Stopped,
    /// Anything else, as it is said to the person.
    Said(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::NotFound => write!(f, "it was not found there, or your sign-in may not see it"),
            Refused::NotSignedIn(said) | Refused::Said(said) => write!(f, "{said}"),
            Refused::Stopped => write!(f, "it was stopped"),
        }
    }
}

/// A repository on the forge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    /// What its address in the program's `api` begins with (`repos/owner/name`, `projects/12`).
    at: String,
    /// GitLab's number for it (0: GitHub's have none here).
    id: u64,
    pub name: String,
    pub default_branch: String,
    /// The one it was forked from.
    pub parent: Option<Box<Repo>>,
}

#[cfg(test)]
impl Repo {
    pub fn sample(name: &str) -> Repo {
        Repo { at: format!("repos/{name}"), id: 0, name: name.into(), default_branch: "main".into(), parent: None }
    }
}

/// A pull request or a merge request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub number: u64,
    pub url: String,
    pub draft: bool,
}

/// What a new one says.
pub struct New<'a> {
    pub title: &'a str,
    pub body: &'a str,
    pub draft: bool,
}

/// The person's program for one host.
#[derive(Clone)]
pub struct Client {
    pub forge: Forge,
    host: String,
    program: PathBuf,
    /// Where it runs: never in the project, whose own files it would read.
    folder: PathBuf,
    stop: Stop,
}

impl Client {
    /// The program for `host`, looked for on `path`; when it is not there, what to do.
    pub fn find(
        (forge, host): (Forge, String),
        path: &std::ffi::OsStr,
        folder: &Path,
        stop: &Stop,
    ) -> Result<Client, String> {
        let name = forge.program();
        let program = run::find(name, path).ok_or_else(|| {
            format!(
                "{host} is reached through {}'s own program {name}, which is not installed here. Install it, then sign in with {name} auth login --hostname {host}.",
                forge.name()
            )
        })?;
        Ok(Client { forge, host, program, folder: folder.to_path_buf(), stop: stop.clone() })
    }

    pub fn get(&self, at: &str) -> Result<Value, Refused> {
        self.api("GET", at, None)
    }

    pub fn post(&self, at: &str, body: &Value) -> Result<Value, Refused> {
        self.api("POST", at, Some(body))
    }

    fn api(&self, method: &str, at: &str, body: Option<&Value>) -> Result<Value, Refused> {
        let mut cmd = Command::new(&self.program);
        cmd.args(["api", "--hostname", &self.host, "--method", method]);
        if body.is_some() {
            cmd.args(["--header", "Content-Type: application/json", "--input", "-"]);
        }
        cmd.arg(at).current_dir(&self.folder);
        quiet(&mut cmd);
        run::own_group(&mut cmd);
        let name = self.forge.program();
        let ran = run::limited(cmd, body.map(|b| b.to_string().into_bytes()), WAIT, &self.stop, true)
            .map_err(|h| if h == Halt::Stopped { Refused::Stopped } else { Refused::Said(format!("{name}: {h}")) })?;
        if ran.ok {
            return serde_json::from_str(ran.out.trim()).map_err(|_| Refused::Said(format!("{name} {NOT_JSON}")));
        }
        Err(self.refused(ran.code, &ran.out, &ran.err))
    }

    /// Why it was not done, from what the program said: a line on its standard error, and the forge's own answer
    /// (`message`, `errors`) on its standard output.
    fn refused(&self, code: Option<i32>, out: &str, err: &str) -> Refused {
        let name = self.forge.program();
        let answer: Value = serde_json::from_str(out.trim()).unwrap_or_default();
        let mut said: Vec<String> = Vec::new();
        for v in [&answer["message"], &answer["error"], &answer["errors"]] {
            words(v, &mut said);
        }
        let line = last_line(err);
        let all = format!("{err}\n{}", said.join("\n")).to_lowercase();
        // gh ends with 4 when it has no sign-in.
        if (self.forge == Forge::GitHub && code == Some(4))
            || ["auth login", "http 401", "401 unauthorized", "bad credentials", "not logged in"]
                .iter()
                .any(|w| all.contains(w))
        {
            return Refused::NotSignedIn(format!(
                "{name} is not signed in to {host}, or its sign-in is no longer good. In a terminal: {name} auth login --hostname {host}",
                host = self.host
            ));
        }
        if all.contains("http 404") || all.contains("404 not found") || all.contains("project not found") {
            return Refused::NotFound;
        }
        said.dedup();
        let said = if said.is_empty() { line } else { said.join("; ") };
        let said = crate::ide_git::scrub(&visible(&said));
        Refused::Said(if said.is_empty() {
            format!("{name} failed and did not say why")
        } else {
            format!("{name}: {}", said.chars().take(500).collect::<String>())
        })
    }

    /// The repository at `path`, with the one it was forked from.
    pub fn repo(&self, path: &str) -> Result<Repo, Refused> {
        match self.forge {
            Forge::GitHub => github_repo(&self.get(&format!("repos/{path}"))?),
            Forge::GitLab => {
                let v = self.get(&format!("projects/{}", encoded(path)))?;
                let mut repo = gitlab_repo(&v)?;
                // The one it was forked from is told there in short.
                if let Some(p) = &mut repo.parent
                    && p.default_branch.is_empty()
                {
                    **p = gitlab_repo(&self.get(&p.at)?)?;
                }
                Ok(repo)
            }
        }
    }

    /// The commit a branch is at there (none: there is no such branch).
    pub fn branch(&self, repo: &Repo, name: &str) -> Result<Option<String>, Refused> {
        let (at, id) = match self.forge {
            Forge::GitHub => (format!("{}/branches/{}", repo.at, encoded(name)), "/commit/sha"),
            Forge::GitLab => (format!("{}/repository/branches/{}", repo.at, encoded(name)), "/commit/id"),
        };
        match self.get(&at) {
            Ok(v) => Ok(v.pointer(id).and_then(Value::as_str).filter(|s| is_commit(s)).map(str::to_string)),
            Err(Refused::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The request that is open already for a branch of `head`, to be merged into `base`.
    pub fn open_request(&self, base: &Repo, head: &Repo, branch: &str) -> Result<Option<Request>, Refused> {
        let name = encoded(branch);
        let v = match self.forge {
            Forge::GitHub => self.get(&format!(
                "{}/pulls?state=open&per_page=100&head={}%3A{name}",
                base.at,
                encoded(owner(&head.name))
            ))?,
            Forge::GitLab => {
                self.get(&format!("{}/merge_requests?state=opened&per_page=100&source_branch={name}", base.at))?
            }
        };
        // Asked for by its branch, and looked at again: another fork may have a branch of the same name.
        let ours = |r: &&Value| match self.forge {
            Forge::GitHub => {
                r["head"]["ref"] == branch
                    && r["head"]["repo"]["full_name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(&head.name))
            }
            Forge::GitLab => r["source_branch"] == branch && r["source_project_id"].as_u64() == Some(head.id),
        };
        Ok(v.as_array().into_iter().flatten().find(ours).and_then(|r| self.request(r)))
    }

    /// Opens one: `branch` of `head` to be merged into `target` of `base`.
    pub fn create(
        &self,
        base: &Repo,
        target: &str,
        head: &Repo,
        branch: &str,
        new: &New<'_>,
    ) -> Result<Request, Refused> {
        let v = match self.forge {
            Forge::GitHub => {
                let mut body = json!({"title": new.title, "body": new.body, "base": target, "draft": new.draft});
                if head.name == base.name {
                    body["head"] = json!(branch);
                } else {
                    body["head"] = json!(format!("{}:{branch}", owner(&head.name)));
                    // Two repositories of one owner: the owner alone does not say which.
                    if owner(&head.name) == owner(&base.name) {
                        body["head_repo"] = json!(head.name.rsplit('/').next());
                    }
                }
                self.post(&format!("{}/pulls", base.at), &body)?
            }
            Forge::GitLab => {
                // A draft is one by its title there.
                let title = if new.draft { format!("Draft: {}", new.title) } else { new.title.to_string() };
                let body = json!({
                    "title": title, "description": new.body, "source_branch": branch, "target_branch": target,
                    "target_project_id": base.id,
                });
                self.post(&format!("{}/merge_requests", head.at), &body)?
            }
        };
        self.request(&v)
            .ok_or_else(|| Refused::Said(format!("{} answered without the new one's address", self.forge.program())))
    }

    fn request(&self, v: &Value) -> Option<Request> {
        let (url, number) = match self.forge {
            Forge::GitHub => (&v["html_url"], &v["number"]),
            Forge::GitLab => (&v["web_url"], &v["iid"]),
        };
        let url = url::Url::parse(url.as_str()?).ok().filter(|u| matches!(u.scheme(), "http" | "https"))?;
        Some(Request { number: number.as_u64()?, url: shown(url.as_str()), draft: v["draft"] == true })
    }
}

/// Who a repository is of: what comes before its own name.
fn owner(name: &str) -> &str {
    name.split('/').next().unwrap_or(name)
}

/// Whether a text is a commit's whole name.
pub fn is_commit(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The words of a forge's `message` or `errors`, whichever shape they have.
fn words(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) if !s.trim().is_empty() => out.push(s.trim().to_string()),
        Value::Array(all) => all.iter().for_each(|x| words(x, out)),
        Value::Object(o) => match o.get("message") {
            Some(m) => words(m, out),
            // `{"field": "title", "code": "invalid"}`, or GitLab's `{"title": ["is too long"]}`.
            None => {
                for (k, x) in o.iter().filter(|(k, _)| *k != "resource") {
                    let mut said = Vec::new();
                    words(x, &mut said);
                    if !said.is_empty() {
                        out.push(format!("{k}: {}", said.join(", ")));
                    }
                }
            }
        },
        _ => {}
    }
}

const ODD: &str = "the forge's answer has no repository in it";

fn github_repo(v: &Value) -> Result<Repo, Refused> {
    let name = v["full_name"].as_str().filter(|n| n.split('/').count() == 2);
    let name = name.ok_or_else(|| Refused::Said(ODD.into()))?.to_string();
    let parent = v["parent"].is_object().then(|| github_repo(&v["parent"])).transpose()?.map(Box::new);
    Ok(Repo {
        at: format!("repos/{name}"),
        id: 0,
        name,
        default_branch: v["default_branch"].as_str().unwrap_or("").to_string(),
        parent,
    })
}

fn gitlab_repo(v: &Value) -> Result<Repo, Refused> {
    let (Some(id), Some(name)) = (v["id"].as_u64(), v["path_with_namespace"].as_str()) else {
        return Err(Refused::Said(ODD.into()));
    };
    let from = &v["forked_from_project"];
    let parent = from.is_object().then(|| gitlab_repo(from)).transpose()?.map(Box::new);
    Ok(Repo {
        at: format!("projects/{id}"),
        id,
        name: name.to_string(),
        default_branch: v["default_branch"].as_str().unwrap_or("").to_string(),
        parent,
    })
}

#[cfg(test)]
mod tests;
