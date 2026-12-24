//! `/pr`: a pull request (GitLab: a merge request) opened from the chat. The terminal's chat (`chat::pr`) and the
//! driver of the window and the page (`ide_pr`) share what is here.
//!
//! 1. [`Place::local`] reads the folder: the branch, its commit, the remote it goes to. Nothing is asked of anybody.
//! 2. [`Place::facts`] asks the remote and the forge: whether the branch is there, how many commits would go, what it
//!    is merged into, whether a request is open for it already.
//! 3. [`compose`] has the model write the title and the body.
//! 4. The person is shown a [`Proposal`] and answers it. Nothing before their yes changes anything outside this
//!    computer, and no mode of the session answers for them.
//! 5. [`Place::open`] pushes the commit that was shown, by its name, to the branch and the remote that were shown,
//!    never by force; then opens the request.
//!
//! A remote's programs (a credential helper, a hook) run only as the person allows: in a folder they trust as git
//! runs them; in the terminal's chat, where a folder is not asked about, none of the repository's own ([`programs`]).

pub mod push;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use ca_agent::changelog::{Entry, Log};
use ca_agent::pull_request::{Material, Text, tidy};
use serde_json::{Value, json};

use crate::forge::run::{Halt, Ran, Stop, limited, own_group};
use crate::forge::{Client, Forge, New, Refused, Repo, Request, address, is_commit, known, shown, visible};
use crate::ide_git::{How, scrub};

/// How long git may take for what is on this computer.
const NEAR: Duration = Duration::from_secs(60);

/// How long the remote is waited for when it is asked something.
const FAR: Duration = Duration::from_secs(60);

/// How long a push may take (its hook with it).
const PUSH: Duration = Duration::from_secs(10 * 60);

/// The most commits whose messages the model reads.
const MOST_COMMITS: &str = "--max-count=60";

/// What `/pr` was given.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Asked {
    pub base: Option<String>,
    pub remote: Option<String>,
    /// Open for review at once, not as a draft.
    pub ready: bool,
}

pub const USAGE: &str = "/pr [BASE] [draft|ready] [--remote NAME]";

impl Asked {
    /// The words after `/pr`.
    pub fn read(words: &str) -> Result<Asked, String> {
        let mut asked = Asked::default();
        let mut words = words.split_whitespace();
        while let Some(w) = words.next() {
            match w {
                "draft" | "--draft" => asked.ready = false,
                "ready" | "--ready" => asked.ready = true,
                "--remote" => asked.remote = Some(words.next().ok_or(format!("Say {USAGE}."))?.to_string()),
                _ if w.starts_with('-') || asked.base.is_some() => return Err(format!("Say {USAGE}.")),
                _ => asked.base = Some(w.to_string()),
            }
        }
        Ok(asked)
    }
}

/// Where it is done.
#[derive(Clone)]
pub struct Place {
    pub dir: PathBuf,
    /// Code Arena's data folder: which folders are trusted, and where the forge's program runs.
    pub data: PathBuf,
    /// The project's top, whose trust counts with the folder's own.
    pub root: PathBuf,
    /// The setting `git.forges`.
    pub forges: Value,
    /// The PATH the forge's program is looked for on.
    pub path: OsString,
    /// A window or page is there, which asks whether a folder is trusted; in one that is not, no remote is reached.
    pub window: bool,
    pub stop: Stop,
}

/// Where the person's own programs are looked for.
pub fn search_path() -> OsString {
    std::env::var_os("PATH").unwrap_or_default()
}

/// Why it does not go on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum No {
    /// The folder must be trusted first (the window offers it).
    NotTrusted(String),
    Stopped,
    Said(String),
}

impl No {
    pub fn said(&self) -> String {
        match self {
            No::NotTrusted(s) | No::Said(s) => s.clone(),
            No::Stopped => "Stopped: nothing was sent.".into(),
        }
    }
}

impl From<String> for No {
    fn from(s: String) -> No {
        No::Said(s)
    }
}

fn no<T>(why: impl Into<String>) -> Result<T, No> {
    Err(No::Said(why.into()))
}

/// What the folder says.
#[derive(Clone)]
pub struct Local {
    pub branch: String,
    /// The commit the branch is at: this one goes, and no other.
    pub head: String,
    pub remote: String,
    /// The remote's address as git has it, which may hold a credential: only compared, never said.
    secret: String,
    /// The address to be shown.
    pub address: String,
    pub forge: Forge,
    host: String,
    /// The repository's path on the forge.
    path: String,
    /// Files with changes that are in no commit.
    pub uncommitted: usize,
    /// The repository's own hook before a push does not run.
    pub hook_off: bool,
    /// The branch follows no branch of a remote yet.
    follows: bool,
}

/// All that is known before anything is written or sent.
#[derive(Clone)]
pub struct Facts {
    pub local: Local,
    pub head: Repo,
    pub base: Repo,
    pub target: String,
    /// The commit of the base that the branch was compared with.
    over: String,
    /// The base's own commit could not be had, so an older one was compared with.
    pub older: bool,
    /// Commits the request holds.
    pub total: usize,
    /// Commits the remote does not have yet.
    pub sent: usize,
    pub new_branch: bool,
}

/// What the person is asked about.
#[derive(Clone)]
pub struct Proposal {
    pub facts: Facts,
    pub draft: bool,
    pub text: Text,
    /// The model wrote it (else the commits' own words).
    pub written: bool,
    /// An entry for the changelog, which has none for the branch, and the changelog as it was then.
    pub entry: Option<(Log, Entry)>,
}

/// What [`Place::facts`] found.
pub enum Found {
    Ready(Box<Facts>),
    /// One is open already: what to say of it.
    Open(String),
}

fn count(n: usize, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

/// A commit's name as people read it.
fn brief(commit: &str) -> &str {
    commit.get(..8).unwrap_or(commit)
}

/// A name of a branch or a remote that a person may give.
fn name_ok(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('-') && !name.contains(|c: char| c.is_control() || c.is_whitespace())
}

/// Whether the repository's hooks run with these settings: only in a folder the person trusts.
fn hooks_run(config: &[String]) -> bool {
    config.iter().all(|c| c != ca_tools::git::HOOKS_OFF)
}

/// The settings a repository's own files make that name a program to run, a file of the person's to write, or that turn
/// off how a remote is checked, when it is reached. `list`: git's settings of the repository alone, their names ended
/// by NULs.
fn programs(list: &str) -> Vec<String> {
    let mut found: Vec<String> = list
        .split('\0')
        .map(|k| k.to_ascii_lowercase())
        .filter(|k| {
            let last = k.rsplit('.').next().unwrap_or("");
            (k.starts_with("credential.") && matches!(last, "helper" | "protectprotocol"))
                || matches!(k.as_str(), "core.askpass" | "core.sshcommand" | "core.gitproxy")
                || (k.starts_with("remote.") && matches!(last, "uploadpack" | "receivepack" | "vcs" | "proxy"))
                || (k.starts_with("http.") && (last.starts_with("ssl") || last.starts_with("proxy")))
                // The cookies of whoever answers are written over the file it names, wherever that is: a shell's own
                // start file, with words of the server's choice in it.
                || (k.starts_with("http.") && matches!(last, "cookiefile" | "savecookies"))
                || (k.starts_with("protocol.") && last == "allow")
                // Not of the way there, but run by a fetch or a push all the same.
                || matches!(k.as_str(), "core.alternaterefscommand" | "gc.recentobjectshook")
                // A hook that newer versions of git read from the settings: `core.hooksPath` does not turn it off.
                || (k.starts_with("hook.") && last == "command")
        })
        .collect();
    found.sort();
    found.dedup();
    found
}

/// The person's own ssh command, or ssh, told to ask nothing (a program that is not ssh is not told so: it would not
/// know the option). None: the person has no command but names a program (`GIT_SSH`, as for PuTTY's), which git takes
/// only where no command is given.
pub(crate) fn ssh(own: Option<&str>, names_program: bool) -> Option<String> {
    let own = own.map(str::trim).filter(|c| !c.is_empty());
    if own.is_none() && names_program {
        return None;
    }
    let own = own.unwrap_or("ssh");
    let program = own.split_whitespace().next().unwrap_or("").trim_matches(['"', '\'']);
    Some(match program.rsplit(['/', '\\']).next() {
        Some("ssh" | "ssh.exe") => format!("{own} -o BatchMode=yes"),
        _ => own.to_string(),
    })
}

impl Place {
    /// Git run here with these settings over the repository's own.
    fn run(&self, config: &[String], args: &[&str], limit: Duration) -> Result<Ran, No> {
        self.run_over(config, args, limit, Some("ssh -o BatchMode=yes"))
    }

    /// The same for what reaches a remote: through the ssh the person set up for it (a key of its own for this
    /// repository), which asks nothing either.
    fn reach(&self, how: &How, config: &[String], args: &[&str], limit: Duration) -> Result<Ran, No> {
        let own = match std::env::var("GIT_SSH_COMMAND") {
            Ok(c) => Some(c),
            Err(_) => self.ask(how, &["config", "--get", "core.sshCommand"])?,
        };
        let program = std::env::var_os("GIT_SSH").is_some_and(|p| !p.is_empty());
        // Nothing is tidied up after a fetch: that takes long, and runs what the settings name for it.
        let config: Vec<String> =
            config.iter().cloned().chain(["gc.auto=0".into(), "maintenance.auto=false".into()]).collect();
        self.run_over(&config, args, limit, ssh(own.as_deref(), program).as_deref())
    }

    fn run_over(&self, config: &[String], args: &[&str], limit: Duration, ssh: Option<&str>) -> Result<Ran, No> {
        let mut cmd = Command::new("git");
        cmd.arg("-C").arg(&self.dir);
        for c in config {
            cmd.arg("-c").arg(c);
        }
        cmd.args(["-c", "core.quotepath=false"])
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_PAGER", "cat")
            .env_remove("ARENA_API_KEY");
        match ssh {
            Some(ssh) => cmd.env("GIT_SSH_COMMAND", ssh),
            None => cmd.env_remove("GIT_SSH_COMMAND"),
        };
        own_group(&mut cmd);
        limited(cmd, None, limit, &self.stop, true).map_err(|h| match h {
            Halt::Stopped => No::Stopped,
            h => No::Said(format!("git {}: {h}.", args.first().unwrap_or(&""))),
        })
    }

    /// What git reads here, trimmed (none: it said no).
    fn ask(&self, how: &How, args: &[&str]) -> Result<Option<String>, No> {
        let r = self.run(&how.reading()?, args, NEAR)?;
        Ok(r.ok.then(|| r.out.trim().to_string()))
    }

    /// How git runs here, or why no remote is reached.
    fn how(&self) -> Result<How, No> {
        let trusted =
            crate::ide_trust::trusted(&self.data, &self.root) && crate::ide_trust::trusted(&self.data, &self.dir);
        let how = How::of(&self.dir, trusted, true);
        if trusted {
            return Ok(how);
        }
        if self.window {
            return Err(No::NotTrusted(
                "Opening a pull request reaches the folder's remote, which is off in Restricted Mode: trust the folder first.".into(),
            ));
        }
        let mut list = self.ask(&how, &["config", "--local", "--includes", "-z", "--name-only", "--list"])?;
        if list.as_deref().is_some_and(|l| l.to_ascii_lowercase().contains("extensions.worktreeconfig")) {
            let more = self.ask(&how, &["config", "--worktree", "--includes", "-z", "--name-only", "--list"])?;
            list = Some(format!("{}\0{}", list.unwrap_or_default(), more.unwrap_or_default()));
        }
        let own = programs(&list.unwrap_or_default());
        if !own.is_empty() {
            return no(format!(
                "The repository's own git settings name programs or files, or turn off checks, for reaching a remote ({}). /pr runs them only in a folder you trust: trust it in the Code Arena window, or push yourself.",
                visible(&own.join(", "))
            ));
        }
        Ok(how)
    }

    /// The remote the branch goes to: the one asked for, the one git pushes it to, the only one, or `origin`.
    fn remote(&self, how: &How, branch: &str, asked: Option<&str>) -> Result<String, No> {
        let all = self.ask(how, &["remote"])?.unwrap_or_default();
        let all: Vec<&str> = all.lines().filter(|r| !r.is_empty()).collect();
        if all.is_empty() {
            return no("The repository has no remote to send the branch to. Add one: git remote add origin ADDRESS.");
        }
        if let Some(a) = asked {
            return match all.iter().find(|r| **r == a) {
                Some(r) => Ok(r.to_string()),
                None => no(format!("There is no remote {}: there is {}.", visible(a), visible(&all.join(", ")))),
            };
        }
        for key in
            [format!("branch.{branch}.pushRemote"), "remote.pushDefault".into(), format!("branch.{branch}.remote")]
        {
            if let Some(r) = self.ask(how, &["config", "--get", &key])?
                && all.contains(&r.as_str())
            {
                return Ok(r);
            }
        }
        match all.as_slice() {
            [only] => Ok(only.to_string()),
            many if many.contains(&"origin") => Ok("origin".into()),
            many => no(format!(
                "There are several remotes ({}): say which with /pr --remote NAME.",
                visible(&many.join(", "))
            )),
        }
    }

    /// The one address git pushes to for a remote.
    fn push_address(&self, how: &How, remote: &str) -> Result<String, No> {
        let all = self.ask(how, &["remote", "get-url", "--push", "--all", remote])?.unwrap_or_default();
        let mut all = all.lines().filter(|l| !l.trim().is_empty());
        match (all.next(), all.next()) {
            (Some(one), None) => Ok(one.to_string()),
            (None, _) => no(format!("The remote {} has no address.", visible(remote))),
            _ => no(format!(
                "The remote {} pushes to several addresses at once: /pr sends to one only.",
                visible(remote)
            )),
        }
    }

    /// Reads the folder. Nothing outside this computer is asked.
    pub fn local(&self, asked: &Asked) -> Result<Local, No> {
        let reading = How::of(&self.dir, false, false);
        let inside = self.run(&reading.reading()?, &["rev-parse", "--is-inside-work-tree"], NEAR)?;
        if !inside.ok || inside.out.trim() != "true" {
            if inside.err.contains("dubious ownership") {
                return no(format!("Git does not read this repository: {}", scrub(&visible(inside.err.trim()))));
            }
            return no("This folder is in no git repository.");
        }
        let Some(full) = self.ask(&reading, &["symbolic-ref", "--quiet", "HEAD"])? else {
            return no("No branch is checked out (the head is detached): make one with git switch -c NAME.");
        };
        let Some(branch) = full.strip_prefix("refs/heads/").map(str::to_string) else {
            return no("No branch is checked out.");
        };
        // Its name alone: in a clone that lacks a part of its objects, reading the commit could fetch it, before it is
        // known whether a remote may be reached here.
        let head = self.ask(&reading, &["rev-parse", "--verify", "--quiet", "HEAD"])?;
        let Some(head) = head.filter(|h| is_commit(h)) else {
            return no(format!("The branch {} has no commit yet.", visible(&branch)));
        };
        let how = self.how()?;
        let remote = self.remote(&how, &branch, asked.remote.as_deref())?;
        let secret = self.push_address(&how, &remote)?;
        // As the settings have it, before git rewrites it (`url.….insteadOf`): a mirror or a proxy that git goes
        // through is not where the request is opened.
        let written = match self.ask(&how, &["config", "--get-all", &format!("remote.{remote}.pushurl")])? {
            Some(u) => Some(u),
            None => self.ask(&how, &["config", "--get-all", &format!("remote.{remote}.url")])?,
        };
        let written = written.and_then(|u| u.lines().next().map(str::to_string)).unwrap_or_default();
        let place = |raw: &str| address(raw).map(|a| (known(&a.host, &self.forges), a));
        let direct = place(&secret);
        let through = match &direct {
            Some((Ok(_), _)) => None,
            _ => place(&written).filter(|(f, _)| f.is_ok() && written != secret),
        };
        let mut address = shown(&secret);
        if through.is_some() {
            address = format!("{} (which git reaches through {address})", shown(&written));
        }
        let (found, at) = match through.or(direct) {
            Some(p) => p,
            None => {
                return no(format!(
                    "The remote {} is {address}, which is on no forge: there is nowhere to open a pull request.",
                    visible(&remote)
                ));
            }
        };
        let (forge, host) = found?;
        if !hooks_run(&how.writing()?) && self.brought(&how, &secret)? {
            return no(format!(
                "Git's settings here send the remote {} to a repository inside this folder ({}), whose hooks would run. /pr does that only in a folder you trust: trust it in the Code Arena window, or push yourself.",
                visible(&remote),
                shown(&secret)
            ));
        }
        if let Some(d) = self.ask(&how, &["symbolic-ref", "--quiet", &format!("refs/remotes/{remote}/HEAD")])?
            && d.strip_prefix(&format!("refs/remotes/{remote}/")) == Some(branch.as_str())
        {
            return no(on_default(&branch, forge));
        }
        let args = ["--no-optional-locks", "status", "-z", "--porcelain=v1", "--untracked-files=normal"];
        let status = self.run(&how.reading()?, &args, NEAR)?;
        let (_, files) = crate::ide_git::parse_status(status.out.as_bytes());
        Ok(Local {
            uncommitted: files.len(),
            hook_off: self.hook_off(&how)?,
            follows: self.ask(&how, &["config", "--get", &format!("branch.{branch}.merge")])?.is_some(),
            branch,
            head,
            remote,
            secret,
            address,
            forge,
            host,
            path: at.path,
        })
    }

    /// Whether an address is a repository that lies in this one or in the project: what came with the folder.
    fn brought(&self, how: &How, address: &str) -> Result<bool, No> {
        let file = url::Url::parse(address).ok().filter(|u| u.scheme() == "file").and_then(|u| u.to_file_path().ok());
        let top = self.ask(how, &["rev-parse", "--show-toplevel"])?.map_or_else(|| self.dir.clone(), PathBuf::from);
        // Git reads a relative one from the repository's top.
        let Ok(at) = std::fs::canonicalize(top.join(file.unwrap_or_else(|| address.into()))) else { return Ok(false) };
        Ok([&top, &self.root].into_iter().filter_map(|d| std::fs::canonicalize(d).ok()).any(|d| at.starts_with(d)))
    }

    /// Whether the repository has a hook of its own before a push that will not run (the folder is not trusted).
    fn hook_off(&self, how: &How) -> Result<bool, No> {
        if hooks_run(&how.writing()?) {
            return Ok(false);
        }
        // Asked without the setting that turns the hooks off, which would say where that points.
        let r = self.run(&[], &["rev-parse", "--git-path", "hooks/pre-push"], NEAR)?;
        Ok(r.ok && self.dir.join(r.out.trim()).is_file())
    }

    /// What git says of the remote, fit to be shown.
    fn told(&self, l: &Local, said: &str) -> String {
        let said = said.replace(&l.secret, &l.address);
        let first: Vec<&str> = said.trim().lines().filter(|x| !x.trim().is_empty()).take(6).collect();
        scrub(&visible(&first.join("\n")))
    }

    /// The commit the branch is at on the remote (none: it is not there).
    fn there(&self, how: &How, l: &Local) -> Result<Option<String>, No> {
        let name = format!("refs/heads/{}", l.branch);
        // By its name, or by the address it is pushed to where that is another one than it is fetched from.
        let fetched = self.ask(how, &["remote", "get-url", &l.remote])?;
        let at = if fetched.as_deref() == Some(&l.secret) { &l.remote } else { &l.secret };
        let r = self.reach(how, &how.reading()?, &["ls-remote", "--", at, &name], FAR)?;
        if !r.ok {
            return no(format!("The remote {} could not be asked:\n{}", visible(&l.remote), self.told(l, &r.err)));
        }
        let found = r.out.lines().find_map(|x| x.split_once('\t').filter(|(_, n)| *n == name).map(|(c, _)| c));
        Ok(found.filter(|c| is_commit(c)).map(str::to_string))
    }

    fn has(&self, how: &How, commit: &str) -> Result<bool, No> {
        Ok(self.ask(how, &["cat-file", "-e", &format!("{commit}^{{commit}}")])?.is_some())
    }

    /// How many commits `to` has that `from` does not.
    fn commits(&self, how: &How, from: &str, to: &str) -> Result<usize, No> {
        let n = self.ask(how, &["rev-list", "--count", &format!("{from}..{to}")])?;
        n.and_then(|n| n.parse().ok()).ok_or_else(|| No::Said("git could not count the branch's commits.".into()))
    }

    /// The base's commit here, fetched when it is not; whether an older one had to do.
    fn base_here(&self, how: &How, l: &Local, base: &Repo, target: &str, tip: &str) -> Result<(String, bool), No> {
        if self.has(how, tip)? {
            return Ok((tip.to_string(), false));
        }
        let remotes = self.ask(how, &["remote"])?.unwrap_or_default();
        let mut at: Vec<&str> = Vec::new();
        for r in remotes.lines().filter(|r| name_ok(r)) {
            let url = self.ask(how, &["remote", "get-url", r])?.unwrap_or_default();
            let written = self.ask(how, &["config", "--get", &format!("remote.{r}.url")])?.unwrap_or_default();
            if [url, written].iter().filter_map(|u| address(u)).any(|a| {
                a.path.eq_ignore_ascii_case(&base.name) && known(&a.host, &self.forges).is_ok_and(|(_, h)| h == l.host)
            }) {
                at.push(r);
            }
        }
        if let Some(r) = at.first() {
            let name = format!("refs/heads/{target}");
            let args = ["fetch", "--quiet", "--no-tags", "--no-recurse-submodules", "--", r, &name];
            self.reach(how, &how.reading()?, &args, PUSH)?;
            if self.has(how, tip)? {
                return Ok((tip.to_string(), false));
            }
        }
        for name in at.iter().map(|r| format!("refs/remotes/{r}/{target}")).chain([format!("refs/heads/{target}")]) {
            if let Some(c) = self.ask(how, &["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")])? {
                return Ok((c, true));
            }
        }
        no(format!(
            "The commits of {target} of {} are not here to compare with. Add that repository as a remote and fetch it: git remote add upstream ADDRESS, then git fetch upstream.",
            base.name
        ))
    }

    /// Asks the remote and the forge.
    pub fn facts(&self, asked: &Asked) -> Result<Found, No> {
        let l = self.local(asked)?;
        if let Some(b) = asked.base.as_deref().filter(|b| !name_ok(b)) {
            return no(format!("{} is no name of a branch.", visible(b)));
        }
        let how = self.how()?;
        let forge = self.client(&l)?;
        let request = l.forge.request();
        let refused = |what: &str| {
            let what = what.to_string();
            move |e: Refused| match e {
                Refused::Stopped => No::Stopped,
                Refused::NotFound => No::Said(format!("{what}: {e}.")),
                e => No::Said(e.to_string()),
            }
        };
        let head = forge.repo(&l.path).map_err(refused(&format!("{} on {}", l.path, l.host)))?;
        if l.branch == head.default_branch {
            return no(on_default(&l.branch, l.forge));
        }
        let base = head.parent.as_deref().unwrap_or(&head).clone();
        let target = asked.base.clone().unwrap_or_else(|| base.default_branch.clone());
        if target.is_empty() {
            return no(format!("{} has no branch yet to merge into.", base.name));
        }
        if target == l.branch && base.name == head.name {
            return no(format!("{} cannot be merged into itself: say another base, {USAGE}.", visible(&target)));
        }
        let Some(tip) = forge.branch(&base, &target).map_err(refused(&base.name))? else {
            return no(format!("{} has no branch {} to merge into.", base.name, visible(&target)));
        };
        let there = self.there(&how, &l)?;
        let sent = match &there {
            None => None,
            Some(t) if *t == l.head => Some(0),
            Some(t) => {
                let behind =
                    !self.has(&how, t)? || self.ask(&how, &["merge-base", "--is-ancestor", t, &l.head])?.is_none();
                if behind {
                    return no(format!(
                        "{} has commits on {} that are not in yours. Nothing is ever sent by force: bring them in first (git pull), then /pr again.",
                        visible(&l.branch),
                        visible(&l.remote)
                    ));
                }
                Some(self.commits(&how, t, &l.head)?)
            }
        };
        if let Some(open) = forge.open_request(&base, &head, &l.branch).map_err(refused(&base.name))? {
            let mut said = format!("A {request} is open for {} already: {}", visible(&l.branch), open.url);
            match sent {
                Some(0) => {}
                Some(n) => said.push_str(&format!(
                    "\n{} here {} not in it yet: push the branch to add {}.",
                    count(n, "commit"),
                    if n == 1 { "is" } else { "are" },
                    if n == 1 { "it" } else { "them" }
                )),
                None => said.push_str("\nIts branch is no longer on the remote."),
            }
            return Ok(Found::Open(said));
        }
        let (over, older) = self.base_here(&how, &l, &base, &target, &tip)?;
        if self.ask(&how, &["merge-base", &over, &l.head])?.is_none() {
            return no(format!(
                "{} and {target} have no commit in common here. In a shallow clone, git fetch --unshallow brings the rest.",
                visible(&l.branch)
            ));
        }
        let total = self.commits(&how, &over, &l.head)?;
        if total == 0 {
            let mut said =
                format!("There is nothing to send: {} has no commit that {target} has not.", visible(&l.branch));
            if l.uncommitted > 0 {
                said.push_str(&format!(" {} not committed: /commit makes commits of them.", changed(l.uncommitted)));
            }
            return no(said);
        }
        let new_branch = there.is_none();
        // On a branch the remote has not, those of the base are there already.
        let sent = sent.unwrap_or(total);
        Ok(Found::Ready(Box::new(Facts { local: l, head, base, target, over, older, total, sent, new_branch })))
    }

    fn client(&self, l: &Local) -> Result<Client, No> {
        Ok(Client::find((l.forge, l.host.clone()), &self.path, &self.data, &self.stop)?)
    }

    /// What the model writes from: the commits and the diff, with the repository's template.
    pub fn material(&self, f: &Facts) -> Result<Material, No> {
        let how = self.how()?;
        let range = format!("{}..{}", f.over, f.local.head);
        let log = self.ask(&how, &["log", "--reverse", MOST_COMMITS, "--format=%B%x1e", &range])?.unwrap_or_default();
        let commits = log.split('\u{1e}').map(|c| visible(c.trim())).filter(|c| !c.is_empty()).collect::<Vec<_>>();
        let since = format!("{}...{}", f.over, f.local.head);
        let plain = ["--no-ext-diff", "--no-textconv", "--no-color", "-M"];
        let diff = |more: &[&str]| {
            let args: Vec<&str> = ["diff"].iter().chain(&plain).chain(more).copied().chain([since.as_str()]).collect();
            self.ask(&how, &args).map(Option::unwrap_or_default)
        };
        Ok(Material {
            request: f.local.forge.request(),
            branch: visible(&f.local.branch),
            base: visible(&f.target),
            commits,
            stat: diff(&["--stat=100", "--stat-count=60"])?,
            diff: diff(&[])?,
            template: self.template(&how, f)?,
            changelog: self.changelog(&how, &since)?,
        })
    }

    /// The project's changelog, when the branch changes code and nothing in it, and it has no change of its own here.
    fn changelog(&self, how: &How, since: &str) -> Result<Option<Log>, No> {
        let Some(top) = self.ask(how, &["rev-parse", "--show-toplevel"])? else { return Ok(None) };
        let tags = self.ask(how, &["tag", "--list"])?.unwrap_or_default();
        let tags: Vec<String> = tags.lines().map(str::to_string).collect();
        let Some(log) = Log::find(std::path::Path::new(top.trim()), &tags) else { return Ok(None) };
        let files = self.ask(how, &["diff", "--name-only", "--no-renames", "-z", since])?.unwrap_or_default();
        let files: Vec<&str> = files.split('\0').filter(|f| !f.is_empty()).collect();
        let only = format!(":(top,literal){}", log.path);
        // One git does not keep could go in no commit.
        if self.ask(how, &["ls-files", "--", &only])?.unwrap_or_default().trim().is_empty() {
            return Ok(None);
        }
        let own = self.ask(how, &["status", "--porcelain=v1", "--", &only])?;
        let clean = own.unwrap_or_default().trim().is_empty();
        Ok((clean && ca_agent::changelog::wants(&files, &log)).then_some(log))
    }

    /// The entry that was shown, written into the changelog and nothing else: a commit of it is the person's to ask
    /// for. What to say of it.
    pub fn add_entry(&self, p: &Proposal) -> String {
        let Some((log, entry)) = &p.entry else {
            return "There is no entry for a changelog here.".into();
        };
        let top = self.how().and_then(|how| self.ask(&how, &["rev-parse", "--show-toplevel"]));
        match top {
            Ok(Some(top)) => match crate::commit::write_entry(std::path::Path::new(top.trim()), log, entry) {
                Ok(()) => format!(
                    "The entry is in {} now, not committed. /commit makes a commit of it; then /pr asks again.",
                    log.path
                ),
                Err(e) => e,
            },
            Ok(None) => "This folder is in no git repository.".into(),
            Err(no) => no.said(),
        }
    }

    /// The repository's template, as the base has it (the forge reads it there).
    fn template(&self, how: &How, f: &Facts) -> Result<Option<String>, No> {
        let (folders, one): (&[&str], fn(&str) -> bool) = match f.local.forge {
            Forge::GitHub => {
                (&[".github/", "", "docs/", ".github/pull_request_template/", ".github/PULL_REQUEST_TEMPLATE/"], |n| {
                    n == "pull_request_template.md" || n == "pull_request_template.txt"
                })
            }
            Forge::GitLab => (&[".gitlab/merge_request_templates/"], |n| n == "default.md"),
        };
        for folder in folders {
            let mut args = vec!["ls-tree", "--full-tree", "-z", &f.over];
            if !folder.is_empty() {
                args.extend(["--", folder]);
            }
            let list = self.ask(how, &args)?.unwrap_or_default();
            // `100644 blob HASH\tPATH`: files only, no links.
            let files: Vec<(&str, String)> = list
                .split('\0')
                .filter_map(|x| x.split_once('\t'))
                .filter(|(about, _)| about.starts_with("100"))
                .filter_map(|(about, path)| {
                    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
                    about.split(' ').nth(2).map(|hash| (hash, name))
                })
                .collect();
            let own = folder.to_ascii_lowercase().ends_with("template/") || folder.ends_with("templates/");
            let md: Vec<_> = files.iter().filter(|(_, n)| n.ends_with(".md")).collect();
            let found = match files.iter().find(|(_, n)| one(n)) {
                Some(t) => Some(t),
                // A folder of templates with one in it leaves nothing to choose.
                None if own && md.len() == 1 => md.first().copied(),
                None => None,
            };
            if let Some((hash, _)) = found {
                let text = self.ask(how, &["cat-file", "blob", hash])?.unwrap_or_default();
                return Ok(Some(visible(&text.replace("\r\n", "\n"))).filter(|t| !t.trim().is_empty()));
            }
        }
        Ok(None)
    }

    /// The person said yes: pushes the commit that was shown, then opens the request. What to say of it.
    pub fn open(&self, p: &Proposal) -> Result<(Request, String), No> {
        let (f, l) = (&p.facts, &p.facts.local);
        let how = self.how()?;
        let forge = self.client(l)?;
        if self.push_address(&how, &l.remote)? != l.secret {
            return no(format!(
                "The remote {} has another address now than the one you were shown, so nothing was sent. /pr asks again.",
                visible(&l.remote)
            ));
        }
        let r = match self.send(&how, l) {
            Ok(r) => r,
            Err(No::Stopped) => {
                return no(
                    "Stopped while the branch was being sent: it may be on the remote. No pull request was opened.",
                );
            }
            Err(e) => return no(format!("{} No pull request was opened.", e.said())),
        };
        if !r.ok {
            let mut said = format!("The branch was not sent, and nothing was opened:\n{}", self.told(l, &r.err));
            if ["non-fast-forward", "fetch first"].iter().any(|w| r.err.contains(w)) {
                said.push_str("\nThe branch has moved on the remote: bring its commits in (git pull), then /pr again.");
            }
            return no(said);
        }
        self.follow(&how, l);
        let new = New { title: &p.text.title, body: &p.text.body, draft: p.draft };
        let made = match forge.create(&f.base, &f.target, &f.head, &l.branch, &new) {
            Ok(made) => made,
            Err(Refused::Stopped) => {
                return no(format!(
                    "Stopped while it was being opened. The branch {} is on {} now, and the {} may be open: /pr shows it if it is.",
                    visible(&l.branch),
                    visible(&l.remote),
                    l.forge.request()
                ));
            }
            Err(e) => {
                // It may be there all the same: an answer lost on its way, or one opened meanwhile.
                match forge.open_request(&f.base, &f.head, &l.branch).ok().flatten() {
                    Some(r) => r,
                    None => {
                        let mut said = format!(
                            "The branch {} is on {} now, but the {} was not opened: {e}.",
                            visible(&l.branch),
                            visible(&l.remote),
                            l.forge.request()
                        );
                        if p.draft && e.to_string().to_lowercase().contains("draft") {
                            said.push_str(" /pr ready opens one that is no draft.");
                        } else {
                            said.push_str(" /pr tries again.");
                        }
                        return no(said);
                    }
                }
            }
        };
        let kind = if made.draft || p.draft { "draft " } else { "" };
        let mut said = format!("Opened the {kind}{}: {}", l.forge.request(), made.url);
        let now = self.ask(&how, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{}", l.branch)]);
        if let Ok(Some(now)) = now
            && now != l.head
        {
            said.push_str(&format!(
                "\n{} has moved since you were asked: it holds {}, as you were shown.",
                visible(&l.branch),
                brief(&l.head)
            ));
        }
        Ok((made, said))
    }

    /// Pushes the commit that was shown to its branch and remote.
    ///
    /// By the commit's own name and the branch's whole one: what was shown goes there, wherever the branch is by now.
    /// No force, no tags, nothing of a submodule and none of the options a forge may act on (GitLab opens a request by
    /// one), whatever the settings say.
    fn send(&self, how: &How, l: &Local) -> Result<Ran, No> {
        let refspec = format!("{}:refs/heads/{}", l.head, l.branch);
        let mut config = how.writing()?;
        config.push("push.pushOption=".into());
        if !hooks_run(&config) {
            // Signing runs the program the repository's settings name.
            config.push("push.gpgSign=false".into());
        }
        let args = ["push", "--quiet", "--no-follow-tags", "--recurse-submodules=no", "--", &l.remote, &refspec];
        self.reach(how, &config, &args, PUSH)
    }

    /// The branch follows the one it was sent to from now on, when it followed none: a later push and pull know
    /// where to. Nothing is said when it cannot be kept.
    fn follow(&self, how: &How, l: &Local) {
        if l.follows || !name_ok(&l.branch) {
            return;
        }
        let Ok(config) = how.reading() else { return };
        for (key, value) in [("remote", l.remote.clone()), ("merge", format!("refs/heads/{}", l.branch))] {
            let _ = self.run(&config, &["config", "--local", &format!("branch.{}.{key}", l.branch), &value], NEAR);
        }
    }
}

fn on_default(branch: &str, forge: Forge) -> String {
    format!(
        "{branch} is the default branch, which /pr never pushes: a {} needs a branch of its own. git switch -c NAME makes one with your commits.",
        forge.request(),
        branch = visible(branch)
    )
}

fn changed(n: usize) -> String {
    if n == 1 { "1 file has changes".into() } else { format!("{n} files have changes") }
}

/// The session's model, as it writes the text.
pub struct Writer {
    pub gateway: ca_llm::Gateway,
    pub model: String,
    pub window: ca_agent::context::Window,
}

/// The title and body: the model's, else the commits' own words.
pub async fn compose(writer: Option<Writer>, facts: Facts, material: &Material, ready: bool) -> Proposal {
    let written = match &writer {
        Some(w) if !w.model.is_empty() => {
            ca_agent::pull_request::write(&w.gateway, &w.model, &w.window, material).await
        }
        _ => None,
    };
    let (text, by_model) = match written {
        Some(t) => (t, true),
        None => (ca_agent::pull_request::from_commits(material), false),
    };
    let entry = material.changelog.clone().zip(text.entry.clone());
    let mut p = Proposal { facts, draft: !ready, text: Text::default(), written: by_model, entry };
    if p.change(Some(&text.title), Some(&text.body)).is_err() {
        p.text.title = visible(&p.facts.local.branch);
    }
    p
}

impl Proposal {
    /// The person's own title or body in place of what is there. Refused: a title with nothing in it.
    pub fn change(&mut self, title: Option<&str>, body: Option<&str>) -> Result<(), String> {
        let clean = |t: &str| scrub(&visible(t));
        let title = title.map_or_else(|| self.text.title.clone(), clean);
        let body = body.map_or_else(|| self.text.body.clone(), clean);
        self.text = tidy(&title, &body).ok_or("A title is needed.")?;
        Ok(())
    }

    /// `draft pull request`, `merge request`.
    pub fn kind(&self) -> String {
        format!("{}{}", if self.draft { "draft " } else { "" }, self.facts.local.forge.request())
    }

    /// What the person is shown before the title and body: each fact with its name.
    pub fn lines(&self) -> Vec<(&'static str, String)> {
        let (f, l) = (&self.facts, &self.facts.local);
        let mut out = vec![
            ("Remote", format!("{}, {}", visible(&l.remote), l.address)),
            (
                "Branch",
                format!("{} ({})", visible(&l.branch), if f.new_branch { "new there" } else { "there already" }),
            ),
            ("Into", format!("{} of {}", visible(&f.target), visible(&f.base.name))),
            (
                "Commits",
                match f.sent {
                    0 => format!("{} in it, all on the remote already", count(f.total, "commit")),
                    n if n == f.total => format!("{} to send, up to {}", count(n, "commit"), brief(&l.head)),
                    n => {
                        format!("{} to send, up to {}; {} in all", count(n, "commit"), brief(&l.head), f.total)
                    }
                },
            ),
        ];
        for n in self.notes() {
            out.push(("Note", n));
        }
        if let Some((log, entry)) = &self.entry {
            out.push((
                "Changelog",
                format!(
                    "{} has no entry for this. One like its others: \"{}\" /pr changelog writes it there, for a commit of its own; /pr no changelog asks for none in this session.",
                    log.path, entry.text
                ),
            ));
        }
        out
    }

    fn notes(&self) -> Vec<String> {
        let (f, l) = (&self.facts, &self.facts.local);
        let mut out = Vec::new();
        if l.uncommitted > 0 {
            out.push(format!("{} not committed, which are not sent.", changed(l.uncommitted)));
        }
        if f.head.name != f.base.name {
            out.push(format!("{} is a fork: this asks {} to take it.", visible(&f.head.name), visible(&f.base.name)));
        }
        if f.older {
            out.push(format!(
                "{} here is older than on the forge: the commits are counted over it.",
                visible(&f.target)
            ));
        }
        if l.hook_off {
            out.push("The repository's pre-push hook does not run: the folder is not one you trust.".into());
        }
        if !self.written {
            out.push("The model wrote nothing that could be used: the text is made of the commits' own words.".into());
        }
        out
    }

    /// The question as text, for the terminal and for a face without its card.
    pub fn words(&self) -> String {
        let mut out = format!("Open this {}?\n", self.kind());
        for (name, what) in self.lines() {
            out.push_str(&format!("  {name}: {what}\n"));
        }
        out.push_str(&format!("  Title: {}\n\n{}", self.text.title, self.text.body));
        out.trim_end().to_string()
    }

    /// The question as a face's card has it.
    pub fn card(&self) -> Value {
        let (f, l) = (&self.facts, &self.facts.local);
        json!({
            "kind": l.forge.request(), "forge": l.forge.name(), "remote": visible(&l.remote), "address": l.address,
            "branch": visible(&l.branch), "new_branch": f.new_branch, "base": visible(&f.target),
            "repository": visible(&f.base.name), "commit": brief(&l.head), "commits": f.sent, "total": f.total,
            "draft": self.draft, "title": self.text.title, "body": self.text.body,
            "facts": self.lines().into_iter().map(|(name, text)| json!({"name": name, "text": text})).collect::<Vec<_>>(),
        })
    }
}

/// What `/pr` says where nobody can answer it: what it would do, from the folder alone.
pub fn unattended(place: &Place, words: &str) -> String {
    if crate::pr_watch::Words::read(words).is_some() {
        return "/pr watch needs an open chat: it asks before it pushes a fix, and nobody can answer here. Nothing was done: start it in code-arena chat, or in the window.".into();
    }
    let would = Asked::read(words).map_err(No::Said).and_then(|a| {
        let l = place.local(&a)?;
        let into = a.base.as_deref().map_or("the default branch".to_string(), visible);
        Ok(format!(
            "/pr would send the branch {} at {} to {} ({}) and open a {}{} into {into}.",
            visible(&l.branch),
            brief(&l.head),
            visible(&l.remote),
            l.address,
            if a.ready { "" } else { "draft " },
            l.forge.request()
        ))
    });
    let would = would.unwrap_or_else(|e| e.said());
    format!("{would}\nNothing was done: it asks first, and nobody can answer here.")
}

/// Whether a line is `/pr` of the chat's own: not when a command or a skill of the person's or the project's has that
/// name, which goes on being theirs.
pub fn is_ours(line: &str, sources: &[ca_agent::library::Source]) -> bool {
    let name = line.split_whitespace().next().unwrap_or("");
    name == "/pr" && {
        let lib = ca_agent::library::load(sources);
        !lib.commands.iter().any(|c| c.name == "pr") && !lib.skills.iter().any(|s| s.name == "pr")
    }
}

#[cfg(test)]
impl Proposal {
    /// One to be asked about, for the tests of the faces.
    pub fn sample() -> Proposal {
        let repo = crate::forge::Repo::sample("o/r");
        let local = Local {
            branch: "feature".into(),
            head: "a".repeat(40),
            remote: "origin".into(),
            secret: "https://me:s3cret@github.com/o/r.git".into(),
            address: "https://github.com/o/r.git".into(),
            forge: Forge::GitHub,
            host: "github.com".into(),
            path: "o/r".into(),
            uncommitted: 0,
            hook_off: false,
            follows: false,
        };
        let facts = Facts {
            local,
            head: repo.clone(),
            base: repo,
            target: "main".into(),
            over: "b".repeat(40),
            older: false,
            total: 2,
            sent: 2,
            new_branch: true,
        };
        let text = Text { title: "feat: two".into(), body: "Two.".into(), entry: None };
        Proposal { facts, draft: true, text, written: true, entry: None }
    }
}

#[cfg(test)]
mod tests;
