//! The programs a sub-agent may hand its task to ([`crate::task`], a definition with `app: NAME`): the provider apps
//! the person turned on, and any program that speaks the Agent Client Protocol which the person named in their own
//! settings (`apps.acp`). A definition gives a name and never a command: a repository's files must not say what is
//! started.
//!
//! Such a program is started for one task and ended with it. It gets the variables [`super::scrubbed_env`] lists, and
//! where the session's commands run in a sandbox it runs in the same one, in which it sees and writes its own settings
//! folders too: it can reach no more than a sub-agent's own commands can.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use ca_tools::sandbox::Sandbox;
use serde_json::Value;
use tokio::sync::Semaphore;

use super::{AppKind, Launch, Source, acp, claude, codex, find_app, find_program, own_env, runnable, shared_use};

/// How long such a program may work on one task when the person's settings do not say.
pub const TASK_TIME: Duration = Duration::from_secs(20 * 60);

/// One at a time in this process, whichever session or sub-agent starts it: they share one sign-in and one plan.
static PLACE: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(1)));

/// A program as it is named to the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Who {
    /// Its name in the settings and in a definition.
    pub name: String,
    pub product: String,
    /// How the person signs in, inside it.
    pub hint: String,
}

impl From<AppKind> for Who {
    fn from(kind: AppKind) -> Who {
        Who { name: kind.name().into(), product: kind.product().into(), hint: kind.sign_in_hint().into() }
    }
}

/// A program of the person's that speaks the Agent Client Protocol (`apps.acp`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub name: String,
    /// A whole path, or a name to find on PATH.
    pub command: String,
    pub args: Vec<String>,
    /// Where it keeps its own settings and sign-in: seen and written by it in the sandbox.
    pub folders: Vec<PathBuf>,
}

impl Program {
    /// Where it is, when it is there.
    pub fn found(&self, path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
        let whole = Path::new(&self.command);
        if whole.is_absolute() {
            return runnable(whole).then(|| whole.to_path_buf());
        }
        find_program(&self.command, path)
    }
}

fn a_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.'))
}

/// What the person's `apps.acp` names, and what is wrong with the entries that are left out. `home` stands for `~`.
pub fn programs(setting: &Value, home: Option<&Path>) -> (Vec<Program>, Vec<String>) {
    let (mut out, mut wrong) = (Vec::new(), Vec::new());
    for (name, v) in setting.as_object().into_iter().flatten() {
        match program(name, v, home) {
            Ok(p) => out.push(p),
            Err(why) => wrong.push(format!("apps.acp, {name:?}: {why}: it is not used")),
        }
    }
    (out, wrong)
}

fn program(name: &str, v: &Value, home: Option<&Path>) -> Result<Program, String> {
    if !a_name(name) {
        return Err("a name is of small letters, digits, - _ and .".into());
    }
    if AppKind::parse(name).is_some() {
        return Err("that name is an app's of apps.enabled".into());
    }
    let o = v.as_object().ok_or("it takes {\"command\": ..., \"args\": [...], \"folders\": [...]}")?;
    if let Some(k) = o.keys().find(|k| !matches!(k.as_str(), "command" | "args" | "folders")) {
        return Err(format!("{k:?} is not known (command, args and folders are)"));
    }
    let words = |k: &str| match &v[k] {
        Value::Null => Ok(vec![]),
        Value::Array(a) => a
            .iter()
            .map(|w| w.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()
            .ok_or(format!("{k} takes a list of strings")),
        _ => Err(format!("{k} takes a list of strings")),
    };
    let command = v["command"].as_str().map(str::trim).filter(|c| !c.is_empty()).ok_or("it has no command")?;
    if !Path::new(command).is_absolute() && command.contains(['/', '\\', ':']) {
        return Err("its command is a whole path, or a name on PATH (a relative one would be a project's)".into());
    }
    let mut folders = Vec::new();
    for f in words("folders")? {
        let whole = match (f.strip_prefix("~/"), home) {
            (Some(rest), Some(h)) => h.join(rest),
            _ => PathBuf::from(&f),
        };
        let climbs = whole.components().any(|c| c == Component::ParentDir);
        if !whole.is_absolute() || climbs || home.is_some_and(|h| h.starts_with(&whole)) {
            return Err(format!("its folder {f:?} is not a folder of its own (~/.NAME, or a whole path)"));
        }
        folders.push(whole);
    }
    Ok(Program { name: name.into(), command: command.into(), args: words("args")?, folders })
}

/// What a session's sub-agents may start of these programs: a part of [`super::Apps`] that is copied with the crew,
/// with nothing running in it.
#[derive(Clone, Default)]
pub struct Others {
    pub enabled: Vec<AppKind>,
    pub programs: Vec<Program>,
    /// Why none is started in this session.
    pub refused: Option<String>,
    pub path: Option<std::ffi::OsString>,
    pub env: Option<Vec<(String, String)>>,
    /// How long one may work on a task; none: [`TASK_TIME`].
    pub limit: Option<Duration>,
    /// How long one that is stopped at its limit may take to end by itself; none: ten seconds.
    pub settle: Option<Duration>,
    /// The person had them run outside the sandbox, or without one (`apps.sandbox` off).
    pub free: bool,
    /// Folders whose files Code Arena takes for the person's own (sub-agents, hooks): no program held in the sandbox
    /// writes there.
    pub persons: Vec<PathBuf>,
    /// The definitions not of the person's own that they said "always" to in this session.
    pub agreed: Arc<Mutex<HashSet<String>>>,
    /// Its place, one at a time; none: this process's.
    pub place: Option<Arc<Semaphore>>,
}

impl std::fmt::Debug for Others {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Others").field("enabled", &self.enabled).field("programs", &self.programs).finish()
    }
}

/// A program found and ready to be started.
#[derive(Debug, Clone)]
pub struct Ready {
    pub who: Who,
    kind: Option<AppKind>,
    pub launch: Launch,
    args: Vec<String>,
    folders: Vec<PathBuf>,
    /// One of its folders that is, or holds, or is in one of [`Others::persons`].
    shared: Option<PathBuf>,
}

impl Others {
    pub fn time(&self) -> Duration {
        self.limit.unwrap_or(TASK_TIME)
    }

    pub(crate) fn places(&self) -> Arc<Semaphore> {
        self.place.clone().unwrap_or_else(|| PLACE.clone())
    }

    /// The program a definition names, or why it cannot be started. One inside `folder` is not: what is in it is the
    /// project's, and the agent's to change.
    pub fn ready(&self, name: &str, folder: &Path) -> Result<Ready, String> {
        let program = self.programs.iter().find(|p| p.name == name);
        let kind = AppKind::parse(name);
        let who = match (kind, program) {
            (Some(k), _) => Who::from(k),
            (None, Some(p)) => Who {
                name: p.name.clone(),
                product: p.name.clone(),
                hint: format!("sign in inside {}, as its own pages say", p.name),
            },
            (None, None) => {
                let known: Vec<&str> = AppKind::ALL
                    .iter()
                    .map(|k| k.name())
                    .chain(self.programs.iter().map(|p| p.name.as_str()))
                    .collect();
                return Err(format!(
                    "no program is named {name:?} (there are: {}). The person names one in their own settings, under \"apps.acp\"; a project's cannot",
                    known.join(", ")
                ));
            }
        };
        if let Some(why) = shared_use() {
            return Err(format!(
                "{} is not used here: {why}, and its sign-in is for its own person on their own machine",
                who.product
            ));
        }
        if let Some(why) = &self.refused {
            return Err(why.clone());
        }
        let path = self.path.clone().or_else(|| std::env::var_os("PATH"));
        let env = self.env.clone().unwrap_or_else(own_env);
        let (at, args, folders) = match (kind, program) {
            (Some(k), _) => {
                if !self.enabled.contains(&k) {
                    return Err(super::off(k));
                }
                let at = find_app(k, path.as_deref())?;
                let home = ["HOME", "USERPROFILE"].iter().find_map(|h| env.iter().find(|(k, _)| k == h));
                let folders = home.map_or(vec![], |(_, h)| k.folders().iter().map(|f| Path::new(h).join(f)).collect());
                (at, vec!["--acp".to_string()], folders)
            }
            (None, Some(p)) => {
                let at = p
                    .found(path.as_deref())
                    .ok_or_else(|| format!("{} ({}) is not there, or cannot be run", p.name, p.command))?;
                (at, p.args.clone(), p.folders.clone())
            }
            (None, None) => return Err("no such program".into()),
        };
        let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        if at.starts_with(folder) || real(&at).starts_with(real(folder)) {
            return Err(format!(
                "{} ({}) is inside the folder that is worked on, whose files are not the person's word: it is not started",
                who.product,
                at.display()
            ));
        }
        let persons: Vec<PathBuf> = self.persons.iter().map(|p| real(p)).collect();
        let both = |f: &&PathBuf| {
            let f = real(f);
            persons.iter().any(|p| f.starts_with(p) || p.starts_with(&f))
        };
        let shared = folders.iter().find(both).cloned();
        Ok(Ready { who, kind, launch: Launch::for_a_task(at, env), args, folders, shared })
    }
}

impl Ready {
    /// Held to `sandbox`, the one the sub-agent's own commands would run in, unless the person had it run outside
    /// (`free`): `Err` where what they limited could not be kept then. With no sandbox it runs only by that word of
    /// theirs, too: a sub-agent's commands ask there, and what it does by its own rules does not.
    pub fn held(mut self, sandbox: Option<&Sandbox>, free: bool) -> Result<Ready, String> {
        let Some(s) = sandbox else {
            if free {
                return Ok(self);
            }
            return Err(format!(
                "no sandbox holds commands here, so {} would run as the person: it could read and write all they can, whatever it asks about. Where they want that, they set \"apps.sandbox\": false in their own settings",
                self.who.product
            ));
        };
        if !s.network {
            return Err(format!("{} needs the network, and the sandbox reaches none here", self.who.product));
        }
        if free {
            if s.hosts.is_some() {
                return Err(format!(
                    "the hosts commands may reach are limited (\"tools.sandboxHosts\"), and {} would run outside the sandbox that holds them (\"apps.sandbox\" is off)",
                    self.who.product
                ));
            }
            return Ok(self);
        }
        if let Some(f) = &self.shared {
            return Err(format!(
                "{} keeps its settings in {}, where Code Arena reads the person's own sub-agents and hooks too (\"compat.agents\"): what it writes there would run as theirs, outside the sandbox. Only one of the two can use that folder",
                self.who.product,
                f.display()
            ));
        }
        self.launch.sandbox = Some(Arc::new(s.for_program(&self.folders)));
        Ok(self)
    }

    /// Whether it runs in a sandbox.
    pub fn contained(&self) -> bool {
        self.launch.sandbox.is_some()
    }

    /// Starts it in `cwd`, in a session of its own.
    pub async fn start(&self, cwd: &Path) -> Result<Box<dyn Source>, String> {
        let said = |e: super::AppError| e.to_string();
        Ok(match self.kind {
            Some(AppKind::ClaudeCode) => Box::new(claude::Claude::new(&self.launch, cwd, None).await.map_err(said)?),
            Some(AppKind::Codex) => Box::new(codex::Codex::start(&self.launch, cwd, None).await.map_err(said)?),
            Some(AppKind::Copilot) | None => {
                Box::new(acp::Acp::start(self.who.clone(), &self.launch, &self.args, cwd, None).await.map_err(said)?)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn whole(p: &str) -> String {
        if cfg!(windows) { format!("C:{}", p.replace('/', "\\")) } else { p.to_string() }
    }

    #[test]
    fn a_program_is_named_by_a_whole_path_or_a_name_on_path_and_keeps_only_folders_of_its_own() {
        let home = PathBuf::from(whole("/home/p"));
        let read = |v: Value| programs(&json!({"helper": v}), Some(&home));
        let (ok, wrong) = read(
            json!({"command": whole("/opt/helper"), "args": ["--acp"], "folders": ["~/.helper", "~/.helper.json"]}),
        );
        assert!(wrong.is_empty(), "{wrong:?}");
        assert_eq!(ok[0].folders, [home.join(".helper"), home.join(".helper.json")]);
        assert_eq!(read(json!({"command": "helper"})).0.len(), 1);
        for bad in [
            json!("helper"),
            json!({}),
            json!({"command": "./helper"}),
            json!({"command": "bin/helper"}),
            json!({"command": "helper", "args": "--acp"}),
            json!({"command": "helper", "env": {"KEY": "x"}}),
            json!({"command": "helper", "folders": ["~/"]}),
            json!({"command": "helper", "folders": [whole("/")]}),
            json!({"command": "helper", "folders": [whole("/home")]}),
            json!({"command": "helper", "folders": [".helper"]}),
            json!({"command": "helper", "folders": ["~/x/../.ssh"]}),
        ] {
            let (ok, wrong) = read(bad.clone());
            assert!(ok.is_empty() && wrong.len() == 1, "{bad}: {ok:?}");
        }
        for name in ["codex", "", "../x", "Has Space"] {
            assert!(programs(&json!({name: {"command": "helper"}}), None).0.is_empty(), "{name}");
        }
    }

    /// What it could write in the sandbox is not taken for the person's word after.
    #[test]
    fn a_program_whose_folder_code_arena_reads_as_the_persons_is_not_held_there() {
        let d = tempfile::tempdir().expect("temp");
        let home = std::fs::canonicalize(d.path()).expect("canon");
        let bin = home.join(if cfg!(windows) { "helper.exe" } else { "helper" });
        std::fs::write(&bin, "x").expect("write");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        }
        let elsewhere = tempfile::tempdir().expect("temp");
        let sandbox = Sandbox {
            kind: ca_tools::sandbox::Kind::SandboxExec,
            network: true,
            hosts: None,
            writable: vec![],
            read_only: vec![],
            hidden: vec![],
            engine: None,
        };
        let held = |folder: &str, free: bool, sandbox: Option<&Sandbox>| {
            let command = bin.display().to_string();
            let program = Program { name: "helper".into(), command, args: vec![], folders: vec![home.join(folder)] };
            let o = Others {
                programs: vec![program],
                env: Some(vec![]),
                persons: vec![home.join(".other"), home.join(".config/code-arena")],
                ..Default::default()
            };
            o.ready("helper", elsewhere.path()).and_then(|r| r.held(sandbox, free))
        };
        assert!(held(".helper", false, Some(&sandbox)).is_ok_and(|r| r.contained()));
        for f in [".other", ".other/agents", ".config"] {
            assert!(held(f, false, Some(&sandbox)).expect_err(f).contains("compat.agents"), "{f}");
        }
        assert!(held(".helper", false, None).expect_err("none").contains("apps.sandbox"));
        assert!(held(".helper", true, None).is_ok_and(|r| !r.contained()));
    }

    #[test]
    fn a_program_that_is_off_unknown_or_in_the_projects_folder_is_not_ready() {
        let d = tempfile::tempdir().expect("temp");
        let bin = d.path().join(if cfg!(windows) { "helper.exe" } else { "helper" });
        std::fs::write(&bin, "x").expect("write");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        }
        let program =
            Program { name: "helper".into(), command: bin.display().to_string(), args: vec![], folders: vec![] };
        let o = Others { programs: vec![program], env: Some(vec![]), ..Default::default() };
        let elsewhere = tempfile::tempdir().expect("temp");
        assert!(o.ready("helper", elsewhere.path()).is_ok());
        assert!(o.ready("helper", d.path()).expect_err("in it").contains("inside the folder"));
        assert!(o.ready("codex", elsewhere.path()).expect_err("off").contains("is off"));
        let e = o.ready("/bin/sh", elsewhere.path()).expect_err("a path");
        assert!(e.contains("no program is named") && e.contains("helper"), "{e}");
        let refused = Others { refused: Some("not here".into()), ..o };
        assert_eq!(refused.ready("helper", elsewhere.path()).expect_err("refused"), "not here");
    }
}
