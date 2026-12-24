//! What a session does once text that strangers wrote came into it (a page, the answer of a server the person did not
//! mark as trusted; [`ca_tools::untrusted`]): an "always" the person had said before that, for a command that reaches
//! the network or writes outside the workspace, asks once more, since what the model wants may no longer be only what
//! the person asked for. An "always" said after it holds as ever.
//!
//! The question is never one more thing a run can hang on: where nobody can be asked the "always" holds as it did,
//! and a person who does not answer in [`WAIT`] leaves the call not run and the turn going on.
//!
//! Which commands those are is read off their words, as a deny rule reads them. A script or a build that reaches the
//! network by itself is not seen: the sandbox is the boundary.

use std::collections::HashSet;
use std::future::Future;
use std::sync::OnceLock;
use std::time::Duration;

use super::reach::{ONLY_READ, reach};
use super::why::{TakenBack, Who};
use super::{Decision, Kind, Mode, Policy, waits};

/// How long the question waits for the person.
pub(crate) const WAIT: Duration = Duration::from_secs(300);

/// What the question adds to its first line.
pub(crate) const WHY: &str = "You said \"always\" to this before text from outside came into the session.";

/// What was said "always" to in a session.
#[derive(Debug, Default)]
pub(super) struct Always {
    said: HashSet<String>,
    /// Those said before text from outside came, and not again since.
    before: HashSet<String>,
    /// Such text came.
    came: bool,
    /// A question about one of `before` was not answered in time, and the person has not been heard of since.
    unanswered: bool,
}

impl Always {
    pub(super) fn holds(&self, key: &str) -> bool {
        self.said.contains(key)
    }

    pub(super) fn say(&mut self, key: String) {
        self.before.remove(&key);
        self.said.insert(key);
    }
}

impl Policy {
    /// Text from outside came into the session (or into one of its copies, whose report goes to it).
    pub fn outside_text(&self) {
        // Nearly every time it came before: only read then.
        if self.always.read().is_ok_and(|a| a.came) {
            return;
        }
        if let Ok(mut a) = self.always.write()
            && !a.came
        {
            a.came = true;
            a.before = a.said.clone();
        }
    }

    /// Whether such text came.
    pub fn has_outside_text(&self) -> bool {
        self.always.read().is_ok_and(|a| a.came)
    }

    /// Whether a call that would run does so only by an "always" that asks once more: said before text from outside
    /// came, for what reaches the network or writes outside the workspace. Not in yolo, where nothing asks.
    pub fn asks_again(&self, tool: &str, kind: Kind, subject: &str) -> bool {
        if kind != Kind::Shell || self.mode() == Mode::Yolo || self.always.read().map_or(true, |a| a.before.is_empty())
        {
            return false;
        }
        let Some(key) = self.always_key(tool, kind, subject) else { return false };
        self.always.read().is_ok_and(|a| a.before.contains(&key))
            && self.goes_out(tool, subject)
            // A rule of the person's, or a tool they set to Allow, lets it run without the "always".
            && self.decide_with(tool, kind, subject, false).says != Decision::Run
    }

    /// Whether a call reaches the network or writes outside the workspace, as far as its words say. A tool of a
    /// server, of the person's Arena or of a virtual machine that changes something does so there: every tool does
    /// that is not known to stay here, so that a new one is asked about and not forgotten.
    fn goes_out(&self, tool: &str, subject: &str) -> bool {
        match tool {
            // The sandbox lets it reach nothing.
            "run_shell" | "goal_check" if self.contained => false,
            // A goal's check is a command too, run after each turn.
            "run_shell" | "goal_check" => command_goes_out(waits(subject).2, &|path| match &self.files {
                Some(w) => w.resolve(path).is_ok(),
                None => !path.starts_with(['/', '\\']) && !path.contains("..") && path.get(1..2) != Some(":"),
            }),
            // Said "always" to only where its sandbox keeps it from both.
            crate::code_mode::RUN_CODE => false,
            // For one site.
            ca_tools::web::NAME => false,
            _ if tool.starts_with("browser_") => false,
            // A tick of the person's own list.
            "checklist_check" => false,
            _ => true,
        }
    }

    /// The person wrote or answered: they are there to be asked.
    pub(crate) fn person_is_here(&self) {
        if self.always.read().is_ok_and(|a| a.unanswered)
            && let Ok(mut a) = self.always.write()
        {
            a.unanswered = false;
        }
    }

    /// The question about a call as it is asked, for no longer than `most` when it is one that [`Policy::asks_again`]
    /// (`again`): past that it is taken back (`withdrawn`, set before its asking is dropped), and until the person is
    /// heard of again no other such question waits.
    pub(crate) async fn within<T>(
        &self,
        again: bool,
        most: Duration,
        withdrawn: &OnceLock<String>,
        asking: impl Future<Output = Result<T, TakenBack>>,
    ) -> Result<T, TakenBack> {
        if !again {
            return asking.await;
        }
        let why = || {
            format!(
                "Nobody answered. {WHY} It asks once more, and was not run: go on with what does not need it, and say at the end what is left."
            )
        };
        let nobody = || TakenBack { who: Who::TimedOut, why: why() };
        if self.always.read().is_ok_and(|a| a.unanswered) {
            return Err(nobody());
        }
        tokio::pin!(asking);
        tokio::select! {
            biased;
            said = &mut asking => said,
            () = tokio::time::sleep(most) => {
                if let Ok(mut a) = self.always.write() {
                    a.unanswered = true;
                }
                let _ = withdrawn.set(why());
                Err(nobody())
            }
        }
    }
}

/// Programs that reach another machine, whatever they are told.
const NETWORK: &[&str] = &[
    "ssh",
    "scp",
    "sftp",
    "rsync",
    "rclone",
    "nc",
    "ncat",
    "netcat",
    "socat",
    "telnet",
    "ftp",
    "tftp",
    "ping",
    "dig",
    "nslookup",
    "host",
    "whois",
    "mail",
    "mailx",
    "sendmail",
    "ssh-copy-id",
    "lftp",
    "docker-compose",
    "gh",
    "glab",
    "hub",
    "tea",
    // Its `review --post` writes on a forge, and any run of it asks a model.
    "code-arena",
    "svn",
    "aws",
    "gcloud",
    "gsutil",
    "az",
    "doctl",
    "heroku",
    "fly",
    "flyctl",
    "vercel",
    "netlify",
    "wrangler",
    "firebase",
    "kubectl",
    "helm",
    "terraform",
    "tofu",
    "pulumi",
    "ansible",
    "ansible-playbook",
    "psql",
    "mysql",
    "mariadb",
    "redis-cli",
    "mongosh",
    "npx",
    "bunx",
    "pnpx",
    "uvx",
    "apt",
    "apt-get",
    "dnf",
    "yum",
    "zypper",
    "pacman",
    "apk",
    "brew",
    "winget",
    "choco",
    "scoop",
    "snap",
    "flatpak",
];

/// Programs that reach the addresses they are given: those of this machine alone do not count.
const FETCHES: &[&str] =
    &["curl", "wget", "http", "https", "xh", "aria2c", "iwr", "irm", "invoke-webrequest", "invoke-restmethod"];

/// Subcommands that reach a registry, a remote or a server.
const NETWORK_BY_SUBCOMMAND: &[(&str, &[&str])] = &[
    ("git", &["push", "pull", "fetch", "clone", "ls-remote", "submodule", "remote", "send-email", "lfs", "svn"]),
    (
        "npm",
        &[
            "install",
            "i",
            "ci",
            "add",
            "update",
            "publish",
            "exec",
            "x",
            "create",
            "init",
            "login",
            "deprecate",
            "unpublish",
            "dist-tag",
        ],
    ),
    ("pnpm", &["install", "i", "add", "update", "up", "publish", "dlx", "create"]),
    ("yarn", &["install", "add", "upgrade", "up", "npm", "publish", "dlx", "create"]),
    ("bun", &["install", "i", "add", "update", "publish", "x", "create"]),
    ("deno", &["install", "add", "publish", "deploy", "run"]),
    ("cargo", &["install", "publish", "add", "update", "fetch", "search", "login", "yank", "owner"]),
    ("go", &["get", "install", "mod"]),
    ("pip", &["install", "download"]),
    ("pip3", &["install", "download"]),
    ("pipx", &["install", "run", "upgrade"]),
    ("uv", &["add", "sync", "pip", "tool", "publish", "lock"]),
    ("poetry", &["install", "add", "update", "publish", "lock"]),
    ("conda", &["install", "create", "update"]),
    ("gem", &["install", "push", "update"]),
    ("bundle", &["install", "update"]),
    ("composer", &["install", "require", "update"]),
    ("dotnet", &["restore", "add", "nuget", "publish"]),
    ("mvn", &["deploy"]),
    ("twine", &["upload"]),
    ("docker", &["push", "pull", "run", "build", "login", "compose", "exec"]),
    ("podman", &["push", "pull", "run", "build", "login", "compose", "exec"]),
];

/// Programs that change the system or the person's account, wherever they are run.
const SYSTEM: &[&str] = &[
    "crontab",
    "at",
    "systemctl",
    "launchctl",
    "service",
    "schtasks",
    "reg",
    "setx",
    "defaults",
    "chsh",
    "usermod",
    "netsh",
];

/// Programs that write, delete or change the files they are given.
const WRITES: &[&str] = &[
    "cp",
    "mv",
    "ln",
    "tee",
    "touch",
    "mkdir",
    "install",
    "dd",
    "tar",
    "unzip",
    "rm",
    "rmdir",
    "unlink",
    "shred",
    "truncate",
    "chmod",
    "chown",
    "chgrp",
    "sed",
    "gsed",
    "patch",
    "split",
    "sponge",
    "copy",
    "move",
    "ren",
    "rename",
    "md",
    "mklink",
    "zip",
    "gzip",
    "gunzip",
    "xcopy",
    "robocopy",
    "del",
    "erase",
    "rd",
    "copy-item",
    "move-item",
    "remove-item",
    "ri",
    "ni",
    "new-item",
    "set-content",
    "add-content",
    "out-file",
];

/// Whether a command, or one that is seen to run in it, reaches the network or writes outside the folders that
/// `inside` knows. One too deep to be read is taken to.
fn command_goes_out(command: &str, inside: &dyn Fn(&str) -> bool) -> bool {
    let r = reach(command);
    r.too_deep() || r.commands().iter().any(|c| one_goes_out(c, inside))
}

fn one_goes_out(command: &str, inside: &dyn Fn(&str) -> bool) -> bool {
    let words: Vec<&str> = command.split_whitespace().map(|w| w.trim_matches(['"', '\''])).collect();
    let Some((program, args)) = words.split_first() else { return false };
    let name = program.to_ascii_lowercase();
    let is = |list: &[&str]| list.contains(&name.as_str());
    if is(NETWORK) || is(SYSTEM) {
        return true;
    }
    let far = args.iter().any(|a| address(a) == Some(false));
    let elsewhere = || args.iter().any(|a| address(a).is_none() && path_of(a).is_some_and(|p| !inside(p)));
    if is(FETCHES) {
        return far || !args.iter().any(|a| address(a) == Some(true)) || another_host(args) || elsewhere();
    }
    // `python3 -m pip install x` is pip's.
    let bare = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    if matches!(bare, "python" | "py" | "pypy")
        && let Some(at) = args.iter().position(|a| *a == "-m")
        && one_goes_out(&args[at + 1..].join(" "), inside)
    {
        return true;
    }
    // `find` changes what it finds only when told to.
    let finds = matches!(bare, "find" | "gfind" | "bfs" | "fd" | "fdfind")
        && args.iter().any(|a| matches!(*a, "-x" | "-X") || FIND_CHANGES.iter().any(|f| a.starts_with(f)));
    // `git -C ../other commit`, `git worktree add ../b`: anywhere else it writes in the repository it is in.
    let there = name == "git"
        && args.iter().enumerate().any(|(i, a)| {
            let place = matches!(*a, "worktree" | "init") || a.starts_with("--git-dir") || a.starts_with("--work-tree");
            (place && args[i..].iter().any(|p| path_of(p).is_some_and(|p| !inside(p))))
                || (*a == "-C" && args.get(i + 1).is_some_and(|p| path_of(p).is_some_and(|p| !inside(p))))
        });
    (far && !is(ONLY_READ))
        || NETWORK_BY_SUBCOMMAND.iter().any(|(p, subs)| *p == name && args.iter().any(|a| subs.contains(a)))
        || there
        || ((is(WRITES) || finds) && elsewhere())
}

/// What makes `find` and its like delete, write or run something.
const FIND_CHANGES: &[&str] = &["-delete", "-exec", "-ok", "-fprint", "-fls", "--exec"];

/// Options of the fetching programs whose next word is no address: a file, a header, what is sent.
const NOT_AN_ADDRESS: &[&str] = &[
    "-o",
    "--output",
    "-O",
    "--output-document",
    "-H",
    "--header",
    "-d",
    "--data",
    "--data-raw",
    "--data-binary",
    "--data-urlencode",
    "--json",
    "-F",
    "--form",
    "-T",
    "--upload-file",
    "-u",
    "--user",
    "-A",
    "--user-agent",
    "-b",
    "--cookie",
    "-c",
    "--cookie-jar",
    "-w",
    "--write-out",
    "-m",
    "--max-time",
    "-P",
    "-outfile",
];

/// Whether a fetch of this machine names another host beside it, without its scheme (`curl localhost:1 b.example`).
fn another_host(args: &[&str]) -> bool {
    args.iter().enumerate().any(|(i, a)| {
        let given = i > 0 && NOT_AN_ADDRESS.contains(&args[i - 1]);
        !given && !a.starts_with(['-', '@', '{', '/', '.']) && address(a).is_none() && a.contains(['.', ':'])
    })
}

/// Whether a word is an address, and then whether it is one of this machine.
fn address(word: &str) -> Option<bool> {
    let word = word.split_once('=').filter(|(k, _)| k.starts_with('-')).map_or(word, |(_, v)| v);
    let (scheme, rest) = word.split_once("://").map_or((None, word), |(s, r)| (Some(s), r));
    let place = rest.split(['/', '?', '#']).next().unwrap_or("");
    let place = place.rsplit('@').next().unwrap_or(place);
    let host = match place.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(v6),
        None => place.split(':').next().unwrap_or(place),
    };
    let here = matches!(host, "localhost" | "0.0.0.0" | "::1")
        || host.ends_with(".localhost")
        || host.parse::<std::net::Ipv4Addr>().is_ok_and(|a| a.is_loopback());
    match scheme {
        Some(s) if s.eq_ignore_ascii_case("file") => None,
        Some(_) => Some(here),
        None => here.then_some(true),
    }
}

/// The path a word names: one from the root, the home or a folder above, or only known as the line runs (a variable),
/// which may lead out of the working directory, and any other, as a link on its way may too. None for an option.
fn path_of(word: &str) -> Option<&str> {
    let word = word.split_once('=').map_or(word, |(_, v)| v);
    let variable = word.starts_with('$') || (word.starts_with('%') && word.matches('%').count() > 1);
    let leads = variable
        || word.starts_with(['/', '~', '\\'])
        || word.split(['/', '\\']).any(|p| p == "..")
        || (word.get(1..2) == Some(":") && word.starts_with(|c: char| c.is_ascii_alphabetic()));
    // What every system throws away, and cmd.exe's switches (`/q`), are no places.
    let switch = word.len() == 2 && word.starts_with('/') && word.ends_with(|c: char| c.is_ascii_alphabetic());
    let nowhere = word.is_empty() || word.starts_with('-') || word == "/dev/null" || switch;
    // A home or a variable is not known here: it is taken to lead out.
    (!nowhere).then_some(if leads && (variable || word.starts_with('~')) { "/" } else { word })
}

#[cfg(test)]
mod tests {
    use super::super::{Answer, Rules};
    use super::*;
    use serde_json::json;

    fn goes_out(command: &str) -> bool {
        let below = |p: &str| !p.starts_with(['/', '\\']) && !p.contains("..") && p.get(1..2) != Some(":");
        command_goes_out(command, &|p| p.starts_with("/work/") || p == "sub/../a" || (below(p) && p != "link/b"))
    }

    #[test]
    fn a_command_that_reaches_the_network_or_writes_elsewhere_is_known_by_its_words() {
        for c in [
            "git push origin main",
            "git -C a fetch",
            "/usr/bin/ssh box ls",
            "npm install left-pad",
            "npm --prefix web install",
            "env A=1 pip install x",
            "curl https://example.com/?d=1",
            "curl -s example.com",
            "curl http://localhost:3000 -x http://proxy.example",
            "docker run alpine",
            "node send.js https://example.com",
            "gh pr view 3",
            "crontab -l",
            "cp a.txt ../b.txt",
            "cp a.txt /etc/b.txt",
            "tee ~/.profile",
            "rm $HOME/x",
            "dd if=a of=/other/b",
            "curl localhost:3000 b.example/?d=1",
            "curl -s -o ../b http://localhost:3000",
            "python3 -m pip install x",
            "python3.12 -m twine upload dist/a",
            "rm -rf /",
            "cp a.txt link/b",
            "find /other -name a -delete",
            "find ../other -exec rm {} +",
            "git -C ../other commit -m x",
            "git worktree add ../b",
            "copy a C:\\other\\b",
        ] {
            assert!(goes_out(c), "{c}");
        }
        for c in [
            "npm test",
            "cargo build --release",
            "git commit -m x",
            "git status",
            "ls /etc",
            "grep -rn https://example.com src",
            "curl -s http://localhost:5173/api",
            "curl 127.0.0.1:8080",
            "cp a.txt /work/b.txt",
            "cp a.txt sub/../a",
            "touch a /dev/null",
            "curl -s -o out.json -H X-A:b http://localhost:3000",
            "python3 -m pytest",
            "find . -name a -delete",
            "find /other -xdev -name a",
            "git log --format=%h",
            "git -C sub commit -m x",
            "rm -rf build",
            "make",
        ] {
            assert!(!goes_out(c), "{c}");
        }
    }

    fn said_before(tool: &str, subject: &str) -> Policy {
        let p = Policy::new(Mode::Ask, Rules::default());
        p.remember(tool, Kind::Shell, subject);
        assert!(!p.asks_again(tool, Kind::Shell, subject), "no such text yet");
        p.outside_text();
        p
    }

    #[test]
    fn an_always_said_before_such_text_asks_once_more_and_one_said_since_holds() {
        let push = "git fetch origin";
        let p = said_before("run_shell", push);
        assert!(p.asks_again("run_shell", Kind::Shell, push));
        // A copy (a sub-agent) shares it both ways.
        let copy = p.clone();
        assert!(copy.asks_again("run_shell", Kind::Shell, push));
        copy.remember("run_shell", Kind::Shell, push);
        assert!(!p.asks_again("run_shell", Kind::Shell, push));
        // More such text does not take that back.
        p.outside_text();
        assert!(!p.asks_again("run_shell", Kind::Shell, push));
        // One first said after the text came never asks again.
        p.remember("run_shell", Kind::Shell, "npm install");
        p.outside_text();
        assert!(!p.asks_again("run_shell", Kind::Shell, "npm install"));
    }

    #[test]
    fn what_stays_here_and_what_a_rule_a_setting_or_the_sandbox_lets_run_does_not_ask_again() {
        let p = said_before("run_shell", "npm test");
        assert!(!p.asks_again("run_shell", Kind::Shell, "npm test"));
        assert_eq!(p.decide("run_shell", Kind::Shell, "npm test"), Decision::Run);
        // Nor what the person's rule or their setting lets run, nor in yolo, nor in a sandbox with no network.
        let fetch = "git fetch origin";
        let mut p = said_before("run_shell", fetch);
        p.rules = Rules::from_setting(&json!({"allow": ["run_shell(git fetch*)"]}));
        assert!(!p.asks_again("run_shell", Kind::Shell, fetch));
        let mut p = said_before("run_shell", fetch);
        p.approvals.insert("run_shell".into(), crate::tool_settings::Approval::Allow);
        assert!(!p.asks_again("run_shell", Kind::Shell, fetch));
        let mut p = said_before("run_shell", fetch);
        p.set_mode(Mode::Yolo);
        assert!(!p.asks_again("run_shell", Kind::Shell, fetch));
        let mut p = said_before("run_shell", fetch);
        p.contained = true;
        assert!(!p.asks_again("run_shell", Kind::Shell, fetch));
        // A server's tool that changes something does; one site's "always" is for that site alone and stays.
        assert!(said_before("mcp__mail__send", "{}").asks_again("mcp__mail__send", Kind::Shell, "{}"));
        assert!(!said_before("web_fetch", "a.example").asks_again("web_fetch", Kind::Shell, "a.example"));
        // So does an agent of the person's in Arena or a machine's guest, and a goal's check is a command.
        assert!(said_before("run_arena_agent", "post").asks_again("run_arena_agent", Kind::Shell, "post"));
        assert!(said_before("vm_run", "box: ls").asks_again("vm_run", Kind::Shell, "box: ls"));
        let p = said_before("goal_check", "npm test");
        assert!(!p.asks_again("goal_check", Kind::Shell, "npm test"));
        assert!(p.asks_again("goal_check", Kind::Shell, "curl https://b.example"));
        // Edits stay in the workspace.
        let p = Policy::new(Mode::Ask, Rules::default());
        p.remember("edit_file", Kind::Edit, "a");
        p.outside_text();
        assert!(!p.asks_again("edit_file", Kind::Edit, "a"));
    }

    #[tokio::test]
    async fn a_question_nobody_answers_is_taken_back_and_the_next_does_not_wait() {
        let p = said_before("run_shell", "git fetch origin");
        let (never, withdrawn) = (std::future::pending::<Result<Option<Answer>, TakenBack>>, OnceLock::new());
        let why = p.within(true, Duration::from_millis(1), &withdrawn, never()).await.expect_err("not answered");
        assert!(why.why.starts_with("Nobody answered.") && withdrawn.get() == Some(&why.why), "{why:?}");
        assert_eq!(why.who, Who::TimedOut);
        // The next one is refused at once, however long it could wait.
        let long = Duration::from_secs(1_000_000);
        assert_eq!(p.within(true, long, &OnceLock::new(), never()).await, Err(why));
        // Heard of again, the person is asked again.
        p.person_is_here();
        let yes = async { Ok(Some(Answer::Yes)) };
        assert_eq!(p.within(true, long, &OnceLock::new(), yes).await, Ok(Some(Answer::Yes)));
        // Any other question waits as it always did.
        let yes = async { Ok(Some(Answer::Yes)) };
        assert_eq!(p.within(false, Duration::ZERO, &OnceLock::new(), yes).await, Ok(Some(Answer::Yes)));
    }
}
