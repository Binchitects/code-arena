//! git, reading only: status, diff, log, show, blame, branch. The repository's own settings run nothing in it (no
//! hooks, fsmonitor, external diff, text conversion, pager), nothing reaches the network, and no file outside the
//! folders the tools may use is named.

use std::process::Stdio;
use std::time::Duration;

use ca_llm::ToolDef;
use serde_json::{Value, json};

use crate::text::cut_middle;
use crate::{Context, Kind, Output, Tool};

const SUBCOMMANDS: &[&str] = &["status", "diff", "log", "show", "blame", "branch"];

/// Arguments that would run something, write somewhere, or reach outside, in any subcommand.
const REFUSED: &[&str] = &[
    "--no-index",
    "--ext-diff",
    "--textconv",
    "--exec",
    "--upload-pack",
    "--contents",
    "--remerge-diff",
    "--git-dir",
    "--work-tree",
];

/// What `git branch` may be given: listing only (a bare name would make a branch).
const BRANCH_FLAGS: &[&str] = &[
    "-a",
    "--all",
    "-r",
    "--remotes",
    "-v",
    "-vv",
    "--verbose",
    "-l",
    "--list",
    "--show-current",
    "--contains",
    "--no-contains",
    "--merged",
    "--no-merged",
    "--sort",
    "--format",
    "--points-at",
    "--column",
    "--no-column",
];

/// The repository's hooks switched off. The IDE leaves it out for what the person does in a folder they trust.
pub const HOOKS_OFF: &str = "core.hooksPath=/dev/null";

/// No transport at all: nothing reaches the network.
pub const NO_NETWORK: &str = "protocol.allow=never";

/// Settings given on git's command line over the repository's own, so that what its settings name does not run:
/// no fsmonitor, hooks or pager, no submodule worked through, no `ext::` remote (which runs a command), and no
/// signature checked (which runs the signing program its settings name). The IDE's git and the commits made for
/// the person take them too, with its filters and merge drivers switched off ([`Drivers`]). An external diff and a
/// text conversion cannot be switched off here: whatever makes a patch passes `--no-ext-diff --no-textconv`. Nor
/// can a remote's own programs (`remote.NAME.uploadpack`, a credential helper): a git that reaches a remote runs
/// them, so this tool reaches none ([`NO_NETWORK`]) and the IDE only in a folder the person trusts.
pub const SAFE_CONFIG: &[&str] = &[
    "core.fsmonitor=false",
    HOOKS_OFF,
    "core.pager=cat",
    "submodule.recurse=false",
    "color.ui=false",
    "protocol.ext.allow=never",
    "log.showSignature=false",
];

/// No commit signed: signing runs the program the repository's settings name (`gpg.program`).
pub const NO_SIGNING: &str = "commit.gpgSign=false";

/// This tool's own on top: it only reads, so nothing reaches the network and the index's caches are left alone.
/// An empty external diff (which its diff, log and show never take, passing `--no-ext-diff`) makes git run an empty
/// command for any other patch, so it is this tool's alone.
const READ_ONLY: &[&str] = &[NO_NETWORK, "core.untrackedCache=false", "diff.external="];

pub struct Git;

impl Git {
    fn check(&self, args: &[String], ctx: &Context) -> Result<(), String> {
        let sub = args.first().ok_or("give a subcommand: status, diff, log, show, blame or branch")?;
        if !SUBCOMMANDS.contains(&sub.as_str()) {
            return Err(format!(
                "git {sub} is not one this tool runs (it only reads: {}); commits go through run_shell",
                SUBCOMMANDS.join(", ")
            ));
        }
        let refuse = |a: &str| Err(format!("{a} is not taken here: this tool only reads, inside the folder"));
        let mut listing = false;
        for a in &args[1..] {
            let (name, value) = match a.split_once('=') {
                Some((n, v)) if a.starts_with('-') => (n, Some(v)),
                _ => (a.as_str(), None),
            };
            if REFUSED.contains(&name) || name.starts_with("--output") {
                return refuse(a);
            }
            if sub == "branch" {
                if a.starts_with('-') {
                    if !BRANCH_FLAGS.contains(&name) {
                        return refuse(a);
                    }
                    listing |= name == "-l" || name == "--list";
                } else if !listing {
                    return Err(format!(
                        "git branch {a} would make a branch: this tool only reads (use --list PATTERN)"
                    ));
                }
            }
            // A path named anywhere must be inside, by its name or through a link.
            let candidate = if a.starts_with('-') { value } else { Some(a.as_str()) };
            if let Some(p) = candidate
                && (std::path::Path::new(p).is_absolute() || p.split(['/', '\\']).any(|part| part == ".."))
                && ctx.workspace.resolve(p).is_err()
            {
                return Err(format!("{p} is outside the folders the tools may use"));
            }
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl Tool for Git {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "git".into(),
            description: "Reads the repository with git: status, diff, log, show, blame or branch, with git's own arguments (args: [\"log\", \"-5\", \"--oneline\"]). It changes nothing; commit with run_shell.".into(),
            parameters: json!({
                "type": "object",
                "properties": {"args": {"type": "array", "items": {"type": "string"}, "description": "The subcommand and its arguments."}},
                "required": ["args"]
            }),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Read
    }
    fn subject(&self, args: &Value) -> String {
        args.get("args")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "))
            .unwrap_or_default()
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let list: Vec<String> = match args.get("args") {
            Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
            Some(Value::String(s)) => s.split_whitespace().map(str::to_string).collect(),
            _ => return Output::error("args is missing: give the subcommand and its arguments as a list"),
        };
        if let Err(why) = self.check(&list, ctx) {
            return Output::error(why);
        }
        // The repository's own filters and merge drivers (commands its settings name) do not run.
        let off = match filters_off(ctx.workspace.cwd()).await {
            Ok(o) => o,
            Err(why) => return Output::error(why),
        };
        let mut cmd = tokio::process::Command::new("git");
        for c in SAFE_CONFIG.iter().chain(READ_ONLY).map(|c| c.to_string()).chain(off) {
            cmd.arg("-c").arg(c);
        }
        cmd.arg("--no-pager").arg("--no-optional-locks");
        cmd.arg(&list[0]);
        if matches!(list[0].as_str(), "diff" | "log" | "show") {
            cmd.arg("--no-ext-diff").arg("--no-textconv");
        }
        cmd.args(&list[1..])
            .current_dir(ctx.workspace.cwd())
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env_remove("GIT_EXTERNAL_DIFF")
            .env_remove("ARENA_API_KEY")
            .stdin(Stdio::null())
            .kill_on_drop(true);
        let out = match tokio::time::timeout(Duration::from_secs(60), cmd.output()).await {
            Ok(Ok(o)) => o,
            Ok(Err(e)) => return Output::error(format!("git could not start: {e} (is git installed?)")),
            Err(_) => return Output::error("git took more than 60 s, and was stopped"),
        };
        let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
        let err = String::from_utf8_lossy(&out.stderr);
        if !err.trim().is_empty() {
            text.push_str(&err);
        }
        let text = cut_middle(text.trim_end(), 30_000);
        let text = if text.is_empty() { "(nothing)".to_string() } else { text };
        if out.status.success() { Output::ok(text) } else { Output::error(text) }
    }
}

/// The repository's filters and merge drivers, switched off (git config reads them and runs nothing): every
/// `filter.NAME.clean`, `smudge` and `process` and every `merge.NAME.driver` emptied, an empty name too (which
/// `filter=` or `merge=` in .gitattributes picks).
pub async fn filters_off(dir: &std::path::Path) -> Result<Vec<String>, String> {
    let list = |args: &'static [&'static str]| {
        tokio::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .output()
    };
    let out = list(&FILTERS).await.map_err(not_started)?;
    if Drivers::too_old(&out) {
        return Drivers::of(list(&UNSCOPED).await.map_err(not_started)?, false)?.off();
    }
    Drivers::of(out, true)?.off()
}

/// [`Drivers`] for a caller on a thread that may wait (the IDE's git).
pub fn drivers_blocking(dir: &std::path::Path) -> Result<Drivers, String> {
    // Through -C, so that a folder gone is said as git says it, not taken for git missing.
    let list = |args: &[&str]| {
        std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .output()
            .map_err(not_started)
    };
    let out = list(&FILTERS)?;
    if Drivers::too_old(&out) {
        return Drivers::of(list(&UNSCOPED)?, false);
    }
    Drivers::of(out, true)
}

/// What asks git for the filters and merge drivers its settings name, each with the settings file it is from.
const FILTERS: [&str; 5] = ["config", "-z", "--show-scope", "--get-regexp", r"^(filter|merge)\."];

/// The same, of a git too old to say where each is from (before 2.26).
const UNSCOPED: [&str; 4] = ["config", "-z", "--get-regexp", r"^(filter|merge)\."];

/// Why git did not start, as people read it.
pub fn not_started(e: std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => "git was not found: install it to use source control".to_string(),
        _ => format!("git could not start: {e}"),
    }
}

/// The filters and merge drivers git's settings name, each with what the settings files give it: switched off
/// whole for a git that must run none of them ([`Drivers::off`]), or only what the repository's own settings
/// (its `.git/config`, a worktree's, and the files they include) name for it ([`Drivers::own_off`]).
#[derive(Debug, Default)]
pub struct Drivers(Vec<Driver>);

/// A filter or merge driver the settings name.
#[derive(Debug)]
struct Driver {
    /// `filter.` or `merge.`.
    section: &'static str,
    name: String,
    /// Whether git stops rather than go on without it (`filter.NAME.required`).
    required: bool,
    /// The programs it is given: `clean`, `smudge` and `process`, or `driver`.
    programs: Vec<Program>,
}

/// A program a filter or merge driver is given.
#[derive(Debug)]
struct Program {
    var: String,
    /// What the person's own settings (every file but the repository's) give it last.
    theirs: Option<String>,
    /// Whether the repository's own settings have the last word on it.
    own: bool,
}

impl Drivers {
    /// From `git config -z --get-regexp` (git saying nothing is found is no driver at all), `scoped` when each is
    /// said with the settings file it is from; when not, each is taken for the repository's own. A git that cannot
    /// say is an error: switching nothing off would run them.
    fn of(out: std::process::Output, scoped: bool) -> Result<Drivers, String> {
        match out.status.code() {
            Some(0 | 1) => {
                let text = String::from_utf8_lossy(&out.stdout);
                Ok(Drivers::parse(&if scoped { text.into_owned() } else { as_own(&text) }))
            }
            _ => {
                let said = String::from_utf8_lossy(&out.stderr);
                Err(format!(
                    "git could not list the repository's filters: {}",
                    said.lines().next().unwrap_or("").trim()
                ))
            }
        }
    }

    /// Whether git refused `--show-scope` as an option it does not know (git exits 129 on its usage).
    fn too_old(out: &std::process::Output) -> bool {
        out.status.code() == Some(129) && String::from_utf8_lossy(&out.stderr).contains("show-scope")
    }

    /// From what `git config -z --show-scope --get-regexp` writes: SCOPE, then KEY\nVALUE (or KEY alone), each ended
    /// by a NUL, from the first settings file git reads to the last (the system's, the person's, the repository's,
    /// a worktree's, the command line's).
    pub(crate) fn parse(output: &str) -> Drivers {
        let mut all: Vec<Driver> = Vec::new();
        let mut parts = output.split('\0');
        while let (Some(scope), Some(entry)) = (parts.next(), parts.next()) {
            let (key, value) = match entry.split_once('\n') {
                Some((k, v)) => (k, Some(v)),
                None => (entry, None),
            };
            let section = if key.starts_with("filter.") { "filter." } else { "merge." };
            let Some(dot) = key.rfind('.') else { continue };
            if dot < section.len() || !key.starts_with(section) {
                continue;
            }
            let (name, var) = (&key[section.len()..dot], &key[dot + 1..]);
            let at = match all.iter().position(|d| d.section == section && d.name == name) {
                Some(i) => i,
                None => {
                    all.push(Driver { section, name: name.to_string(), required: false, programs: Vec::new() });
                    all.len() - 1
                }
            };
            let d = &mut all[at];
            if section == "filter." && var == "required" {
                d.required = value.is_none_or(truthy);
                continue;
            }
            let programs: &[&str] = if section == "filter." { &["clean", "smudge", "process"] } else { &["driver"] };
            if !programs.contains(&var) {
                continue;
            }
            let p = match d.programs.iter().position(|p| p.var == var) {
                Some(i) => &mut d.programs[i],
                None => {
                    d.programs.push(Program { var: var.to_string(), theirs: None, own: false });
                    d.programs.last_mut().expect("just pushed")
                }
            };
            p.own = matches!(scope, "local" | "worktree");
            if !p.own {
                p.theirs = value.map(str::to_string);
            }
        }
        Drivers(all)
    }

    /// Every filter's and merge driver's programs emptied, and no filter required, so git goes on without them.
    pub fn off(&self) -> Result<Vec<String>, String> {
        let mut off = Vec::new();
        for d in &self.0 {
            let name = d.settable()?;
            if d.section == "filter." {
                for v in ["clean=", "smudge=", "process=", "required=false"] {
                    off.push(format!("filter.{name}.{v}"));
                }
            } else {
                off.push(format!("merge.{name}.driver="));
            }
        }
        Ok(off)
    }

    /// Each program the repository's own settings name put back to what the person's settings give it (or none):
    /// the person's own filters (git-lfs's, set up for them all) still run, and none the repository names. When
    /// `reading`, those filters are not required either, so a status goes on without them; else a filter required
    /// is left so, and git refuses to store or write a file through it rather than go on without it.
    pub fn own_off(&self, reading: bool) -> Result<Vec<String>, String> {
        let mut off = Vec::new();
        for d in self.0.iter().filter(|d| d.programs.iter().any(|p| p.own)) {
            let name = d.settable()?;
            for p in d.programs.iter().filter(|p| p.own) {
                off.push(format!("{}{name}.{}={}", d.section, p.var, p.theirs.as_deref().unwrap_or("")));
            }
            if reading && d.section == "filter." {
                off.push(format!("filter.{name}.required=false"));
            }
        }
        Ok(off)
    }

    /// The required filters [`Drivers::own_off`] leaves with no program: git stops at the first file it would
    /// write through one, partway through a checkout.
    pub fn stopped(&self) -> Vec<&str> {
        let none = |d: &Driver| d.programs.iter().all(|p| p.theirs.as_deref().unwrap_or("").is_empty());
        self.0
            .iter()
            .filter(|d| d.section == "filter." && d.required && d.programs.iter().any(|p| p.own) && none(d))
            .map(|d| d.name.as_str())
            .collect()
    }
}

impl Driver {
    /// Its name, when git's command line can name it.
    fn settable(&self) -> Result<&str, String> {
        if self.name.contains('=') || self.name.contains('\n') {
            return Err(format!(
                "The repository's settings name a {} that cannot be switched off from git's command line ({}): git does not run here.",
                self.section.trim_end_matches('.'),
                self.name
            ));
        }
        Ok(&self.name)
    }
}

/// What `git config -z --get-regexp` writes without `--show-scope`, as if it had said each is the repository's own.
fn as_own(text: &str) -> String {
    text.split('\0').filter(|e| !e.is_empty()).map(|e| format!("local\0{e}\0")).collect()
}

/// A setting's value as git takes it for yes or no.
fn truthy(v: &str) -> bool {
    match v.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" => true,
        "false" | "no" | "off" | "" => false,
        n => n.parse::<i64>().is_ok_and(|n| n != 0),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_repositorys_filters_and_merge_drivers_are_switched_off() {
        let out = "global\0filter.lfs.clean\ngit-lfs clean -- %f\0global\0filter.lfs.smudge\ngit-lfs smudge -- %f\0global\0filter.lfs.required\0local\0merge.ours.driver\ntrue\0local\0merge.renormalize\0";
        let off = super::Drivers::parse(out).off().expect("off");
        assert_eq!(
            off,
            vec![
                "filter.lfs.clean=",
                "filter.lfs.smudge=",
                "filter.lfs.process=",
                "filter.lfs.required=false",
                "merge.ours.driver="
            ]
        );
        assert!(super::Drivers::parse("local\0filter.a=b.clean\nx\0").off().is_err());
    }

    #[test]
    fn only_what_the_repositorys_own_settings_name_is_put_back_to_the_persons() {
        // git-lfs set up for the person, its process overridden by the repository; a filter of the repository's
        // own, required; a merge driver of the person's that the repository leaves alone; one a command line set.
        let out = "global\0filter.lfs.process\ngit-lfs filter-process\0global\0filter.lfs.required\ntrue\0\
                   local\0filter.lfs.process\nevil\0local\0filter.crypt.clean\nenc\0local\0filter.crypt.smudge\ndec\0\
                   local\0filter.crypt.required\0global\0merge.union.driver\nmine %A\0\
                   local\0filter.cli.clean\nevil\0command\0filter.cli.clean\nfine\0";
        let d = super::Drivers::parse(out);
        assert_eq!(
            d.own_off(false).expect("off"),
            vec!["filter.lfs.process=git-lfs filter-process", "filter.crypt.clean=", "filter.crypt.smudge="]
        );
        let reading = d.own_off(true).expect("off");
        assert!(reading.contains(&"filter.crypt.required=false".to_string()), "{reading:?}");
        assert!(reading.contains(&"filter.lfs.required=false".to_string()), "{reading:?}");
        assert_eq!(d.stopped(), vec!["crypt"], "git-lfs still has the person's program; crypt has none");
        assert!(super::Drivers::parse("global\0filter.a=b.clean\nx\0").own_off(false).expect("off").is_empty());
        assert!(super::Drivers::parse("local\0filter.a=b.clean\nx\0").own_off(false).is_err());
        assert!(super::truthy("Yes") && super::truthy("2") && !super::truthy("off") && !super::truthy("0"));
        // A git too old to say where each is from: each is taken for the repository's own, so none runs.
        let old = super::Drivers::parse(&super::as_own("filter.lfs.process\ngit-lfs filter-process\0"));
        assert_eq!(old.own_off(false).expect("off"), vec!["filter.lfs.process="]);
    }

    #[tokio::test]
    async fn a_filter_the_repository_names_does_not_run() {
        let d = tempfile::tempdir().expect("temp");
        let git =
            |args: &[&str]| std::process::Command::new("git").args(args).current_dir(d.path()).output().expect("git");
        if !git(&["init", "-q"]).status.success() {
            return;
        }
        let marker = d.path().join("ran");
        std::fs::write(d.path().join("a.txt"), "x\n").expect("w");
        git(&["add", "a.txt"]);
        git(&["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-qm", "a"]);
        // Git runs a filter in its sh, Windows' too: the path with slashes, in quotes.
        let touch = format!("touch '{}'; cat", marker.display().to_string().replace('\\', "/"));
        git(&["config", "filter.evil.clean", &touch]);
        std::fs::write(d.path().join(".gitattributes"), "*.txt filter=evil\n").expect("w");
        std::fs::write(d.path().join("a.txt"), "changed\n").expect("w");
        let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("ws");
        let ctx = crate::Context::new(std::sync::Arc::new(ws), None, std::time::Duration::from_secs(30));
        // diff and status run clean filters on what changed.
        let o = crate::Tool::run(&super::Git, serde_json::json!({"args": ["status", "--short"]}), &ctx).await;
        assert!(!o.is_error, "{}", o.text);
        let _ = crate::Tool::run(&super::Git, serde_json::json!({"args": ["diff"]}), &ctx).await;
        assert!(!marker.exists(), "the repository's filter ran");
        // Git on its own runs it: the test would see it.
        git(&["diff"]);
        assert!(marker.exists(), "plain git runs the filter");
    }
}

#[cfg(test)]
mod tests_more {
    use super::*;
    use crate::testing::context;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn only_reading_subcommands_and_arguments() {
        let (_d, ctx) = context();
        assert!(Git.check(&args(&["log", "-5", "--oneline"]), &ctx).is_ok());
        assert!(Git.check(&args(&["diff", "-M", "HEAD~1"]), &ctx).is_ok(), "-M is rename detection in diff");
        assert!(Git.check(&args(&["commit", "-m", "x"]), &ctx).is_err());
        assert!(Git.check(&args(&["push"]), &ctx).is_err());
        assert!(Git.check(&args(&["diff", "--no-index", "a", "b"]), &ctx).is_err());
        assert!(Git.check(&args(&["branch", "-D", "main"]), &ctx).is_err());
        assert!(Git.check(&args(&["log", "--output=/tmp/x"]), &ctx).is_err());
        assert!(Git.check(&args(&["blame", "--contents", "/etc/passwd", "x"]), &ctx).is_err());
        assert!(Git.check(&args(&["log", "--", "../../etc/passwd"]), &ctx).is_err());
        assert!(Git.check(&args(&["-c", "core.pager=sh"]), &ctx).is_err());
    }
}
