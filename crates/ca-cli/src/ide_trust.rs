//! Whether the folder is trusted: what of its own (formatters, language servers, tasks, debugging, kernels, the
//! project's tools) may run. VS Code's workspace trust, kept on this computer in the data folder's `trust.json`.
//!
//! - `trust` [T] is answered with `trust{folder, trusted, asked}`: the folder open now, whether its programs may
//!   run, and whether the person has answered for it (or for a folder it is in) already, so a face asks only once.
//! - `trust_set{trusted, parent?, typed?}` [T] keeps the answer for the folder (for the folder it is in, with
//!   `parent`) and says `trust{folder, trusted, asked}` to every face, in the thread too when it was `typed` there
//!   (`/trust`). Taking trust back calls what the areas gave
//!   [`on_stop`], so the servers the folder's programs run stop. The IDE ending calls them too ([`stop_all`]).
//!
//! The other areas ask [`trusted`] before they run anything of the folder's, and refuse with `kind: "not_trusted"`
//! in their reply when it is not: the window shows that as a toast with "Trust".
//!
//! Without a window the person answers with `/trust` in the terminal's chat ([`slash`]) or `code-arena trust`
//! ([`command`]), which keep the same answers.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};

use crate::ide_ext::{Area, Kept, Rule, Shared, kind, send};

/// The file in the data folder the answers are kept in: `{"folders": {"/abs/path": true}}`.
const FILE: &str = "trust.json";

/// The folders whose person was told once what trust would start there ([`tell_once`]), in the same form. Apart from
/// the answers: a chat that notes what it said must not write over an answer given elsewhere at that moment.
const TOLD: &str = "trust-told.json";

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[("trust", Rule::Turn), ("trust_set", Rule::Turn)];

    fn shared(sh: &Shared, m: &Value) -> bool {
        let (data, root) = (sh.paths.data.clone(), sh.workspace.root().to_path_buf());
        match kind(m) {
            "trust" => {
                let out = sh.out.clone();
                tokio::task::spawn_blocking(move || send(&out, message(&data, &root)));
            }
            "trust_set" => {
                let on = m["trusted"].as_bool().unwrap_or(false);
                let parent = m["parent"].as_bool().unwrap_or(false);
                let typed = m["typed"].as_bool().unwrap_or(false);
                let sh = sh.clone();
                tokio::task::spawn_blocking(move || {
                    let was = trusted(&data, &root);
                    let kept = set(&data, &root, on, parent);
                    if was && !trusted(&data, &root) {
                        stop_all(&sh, Why::Revoked);
                    }
                    let mut reply = message(&data, &root);
                    if let Err(e) = &kept {
                        reply["error"] = json!(format!("The folder's trust was not kept: {e}"));
                    } else if typed {
                        // Answered in the chat, it is said there as in a terminal's.
                        crate::ide_ext::say(&sh.out, &answered(&data, &root, on));
                    }
                    send(&sh.out, reply);
                });
            }
            _ => return false,
        }
        true
    }
}

/// Whether the folder's own programs may run: the nearest answer kept for it or for a folder it is in.
pub fn trusted(data: &Path, root: &Path) -> bool {
    decision(&read(data), root).unwrap_or(false)
}

/// The `trust` message for a folder.
pub fn message(data: &Path, root: &Path) -> Value {
    let kept = decision(&read(data), root);
    json!({"type": "trust", "folder": root.display().to_string(), "trusted": kept.unwrap_or(false), "asked": kept.is_some()})
}

/// Why the programs an area runs stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The folder's trust was taken back: the area says so, and the IDE goes on.
    Revoked,
    /// The IDE ends: what the area stops has ended (or been killed) when its stop returns, since the process is
    /// about to end and a program in a group of its own would outlive it.
    Quit,
}

/// What an area stops when the folder's trust is taken back or the IDE ends (its servers, its runs), by the area's
/// name: given again from `start`, it takes the place of the one before.
pub fn on_stop(kept: &Kept, area: &'static str, stop: impl Fn(&Shared, Why) + Send + Sync + 'static) {
    let stops = kept.of::<Stops>();
    let mut all = stops.0.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|(name, _)| *name != area);
    all.push((area, Arc::new(stop)));
}

/// What the areas gave [`on_stop`].
#[derive(Default)]
struct Stops(Mutex<Vec<(&'static str, Stop)>>);

/// What an area stops.
type Stop = Arc<dyn Fn(&Shared, Why) + Send + Sync>;

/// Every area's programs stopped, one area after another (a blocking call: `Why::Quit` waits for them to end).
pub fn stop_all(sh: &Shared, why: Why) {
    let all: Vec<_> =
        sh.kept.of::<Stops>().0.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(_, f)| f.clone()).collect();
    for stop in all {
        stop(sh, why);
    }
}

/// The answers kept, by folder; nothing when the file is not there or not read.
fn read(data: &Path) -> Map<String, Value> {
    folders_in(data, FILE)
}

fn folders_in(data: &Path, file: &str) -> Map<String, Value> {
    std::fs::read_to_string(data.join(file))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("folders").and_then(Value::as_object).cloned())
        .unwrap_or_default()
}

fn write(data: &Path, file: &str, folders: &Map<String, Value>) -> std::io::Result<()> {
    std::fs::create_dir_all(data)?;
    let tmp = data.join(format!("{file}.{}", std::process::id()));
    std::fs::write(&tmp, serde_json::to_string_pretty(&json!({"folders": folders}))?)?;
    std::fs::rename(tmp, data.join(file))
}

/// Whether the person is to be told now what trust would start in this folder: once for each, and never where they
/// have answered.
pub fn tell_once(data: &Path, root: &Path) -> bool {
    let mut told = folders_in(data, TOLD);
    if decision(&read(data), root).is_some() || told.contains_key(&root.display().to_string()) {
        return false;
    }
    told.insert(root.display().to_string(), Value::Bool(true));
    // One that cannot be kept would be said at every start.
    write(data, TOLD, &told).is_ok()
}

/// What trust starts, in the words of the terminal.
const STARTS: &str = "In a trusted folder the programs that run its own code start by themselves: the language servers that are \
                      installed, and the project's own tools.";

/// Whether the folder is trusted, and by which answer.
fn stands(data: &Path, root: &Path) -> String {
    let folders = read(data);
    let of = root.ancestors().find(|p| folders.get(&p.display().to_string()).is_some_and(Value::is_boolean));
    let through = match of {
        Some(p) if p != root => format!(" (the answer kept for {})", p.display()),
        _ => String::new(),
    };
    match decision(&folders, root) {
        Some(true) => format!("{} is trusted{through}.", root.display()),
        Some(false) => format!("{} is not trusted{through}.", root.display()),
        None => format!("{} is not trusted: you have not answered for it yet.", root.display()),
    }
}

/// `/trust` in the terminal's chat: what to say, and whether the answer changed.
pub fn slash(data: &Path, root: &Path, rest: &str) -> (String, bool) {
    let (on, parent) = match rest.trim() {
        "" => {
            let how = "/trust yes trusts it, /trust parent trusts the folder it is in with all in it, /trust no takes trust back.";
            return (format!("{}\n{STARTS}\n{how}", stands(data, root)), false);
        }
        "yes" => (true, false),
        "parent" => (true, true),
        "no" => (false, false),
        _ => {
            return (
                "/trust shows whether this folder is trusted; /trust yes, /trust parent, /trust no.".into(),
                false,
            );
        }
    };
    match set(data, root, on, parent) {
        Ok(()) => (answered(data, root, on), true),
        Err(e) => (format!("The folder's trust was not kept: {e}"), false),
    }
}

fn answered(data: &Path, root: &Path, on: bool) -> String {
    let then = if on { STARTS } else { "No language server and no tool of the project's own starts in it." };
    format!("{}\n{then}", stands(data, root))
}

/// Whether `/trust` is this program's: a command or skill of the person's own of that name goes before it.
pub fn is_ours(sources: &[ca_agent::library::Source]) -> bool {
    let lib = ca_agent::library::load(sources);
    !lib.commands.iter().any(|c| c.name == "trust") && !lib.skills.iter().any(|s| s.name == "trust")
}

/// `code-arena trust`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// The folder (this one, or -C's, when not given).
    pub folder: Option<PathBuf>,
    /// Trust the folder it is in, with every folder in that.
    #[arg(long, conflicts_with_all = ["revoke", "list"])]
    pub parent: bool,
    /// Take trust back from the folder.
    #[arg(long, conflicts_with = "list")]
    pub revoke: bool,
    /// Only show the answers kept, and change nothing.
    #[arg(long)]
    pub list: bool,
    /// Answer where there is no terminal: in a script of your own, or on a server.
    #[arg(long)]
    pub yes: bool,
}

/// The answers kept, a line each.
fn listed(data: &Path) -> String {
    let folders = read(data);
    let lines: Vec<String> = folders
        .iter()
        .filter_map(|(f, on)| Some(format!("{}  {f}", if on.as_bool()? { "trusted    " } else { "not trusted" })))
        .collect();
    if lines.is_empty() { "You have answered for no folder yet.".into() } else { lines.join("\n") }
}

/// `code-arena trust`: what to say and the exit code. `typed`: a person is at a terminal. A program that has none (a
/// command the agent runs, say) must not answer in passing: it needs --yes.
pub fn command(data: &Path, cwd: &Path, args: &Args, typed: bool) -> anyhow::Result<(String, i32)> {
    use anyhow::Context as _;
    if args.list {
        return Ok((listed(data), 0));
    }
    let folder = args.folder.as_ref().map_or_else(|| cwd.to_path_buf(), |f| cwd.join(f));
    // The folder as every session names it.
    let root = ca_workspace::Workspace::open(&folder, &[]).with_context(|| format!("{}", folder.display()))?;
    let root = root.root();
    if !typed && !args.yes {
        let said = format!(
            "{}\nNothing was changed: there is no terminal here, so this has to be your own answer, with --yes.",
            stands(data, root)
        );
        return Ok((said, 2));
    }
    set(data, root, !args.revoke, args.parent).context("the folder's trust was not kept")?;
    Ok((answered(data, root, !args.revoke), 0))
}

/// The nearest answer for a folder: its own, else that of the nearest folder it is in.
fn decision(folders: &Map<String, Value>, root: &Path) -> Option<bool> {
    root.ancestors().find_map(|p| folders.get(&p.display().to_string()).and_then(Value::as_bool))
}

/// Keeps an answer for a folder (or, with `parent`, for the folder it is in), written whole so that a reader
/// never finds half a file.
pub(crate) fn set(data: &Path, root: &Path, on: bool, parent: bool) -> std::io::Result<()> {
    let mut folders = read(data);
    let at: PathBuf = match root.parent() {
        Some(p) if parent && on => p.to_path_buf(),
        _ => root.to_path_buf(),
    };
    folders.insert(at.display().to_string(), Value::Bool(on));
    // An answer of its own given now is the folder's, whatever was kept for it before under the folder it is in.
    if at != root {
        folders.remove(&root.display().to_string());
    }
    write(data, FILE, &folders)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_not_trusted_until_the_person_says_so_and_the_answer_is_kept() {
        let d = tempfile::tempdir().expect("dir");
        let root = Path::new("/work/repo");
        assert!(!trusted(d.path(), root));
        assert_eq!(message(d.path(), root)["asked"], false);
        set(d.path(), root, false, false).expect("set");
        assert!(!trusted(d.path(), root));
        assert_eq!(message(d.path(), root)["asked"], true);
        set(d.path(), root, true, false).expect("set");
        assert!(trusted(d.path(), root));
        let m = message(d.path(), root);
        assert_eq!((m["folder"].as_str(), m["trusted"].as_bool()), (Some("/work/repo"), Some(true)));
        assert!(!trusted(d.path(), Path::new("/work/other")));
    }

    #[test]
    fn trusting_the_parent_trusts_the_folders_in_it_and_the_nearest_answer_wins() {
        let d = tempfile::tempdir().expect("dir");
        set(d.path(), Path::new("/work/repo"), true, true).expect("set");
        assert!(trusted(d.path(), Path::new("/work/repo")));
        assert!(trusted(d.path(), Path::new("/work/other/deep")));
        set(d.path(), Path::new("/work/other"), false, false).expect("set");
        assert!(!trusted(d.path(), Path::new("/work/other/deep")));
        assert!(trusted(d.path(), Path::new("/work/repo")));
        // Taking trust back with "parent" takes it from the folder only.
        set(d.path(), Path::new("/work/repo"), false, true).expect("set");
        assert!(!trusted(d.path(), Path::new("/work/repo")));
        assert!(trusted(d.path(), Path::new("/work/third")));
    }

    #[test]
    fn the_terminals_command_shows_sets_and_takes_back_the_answer() {
        let d = tempfile::tempdir().expect("dir");
        let root = Path::new("/work/repo");
        let (said, changed) = slash(d.path(), root, "");
        assert!(said.contains("you have not answered") && said.contains("/trust yes") && !changed, "{said}");
        let (said, changed) = slash(d.path(), root, "maybe");
        assert!(said.contains("/trust parent") && !changed && !trusted(d.path(), root), "{said}");
        assert!(slash(d.path(), root, "yes").1 && trusted(d.path(), root));
        assert!(!trusted(d.path(), Path::new("/work/other")));
        let (said, _) = slash(d.path(), root, "parent");
        let through = format!("the answer kept for {}", Path::new("/work").display());
        assert!(said.contains(&through) && trusted(d.path(), Path::new("/work/other")), "{said}");
        let (said, changed) = slash(d.path(), root, "no");
        assert!(said.contains("not trusted") && changed && !trusted(d.path(), root), "{said}");
        assert!(trusted(d.path(), Path::new("/work/other")));
    }

    #[test]
    fn a_program_with_no_terminal_does_not_trust_a_folder_unless_told_to_with_yes() {
        let d = tempfile::tempdir().expect("dir");
        let (data, work) = (d.path().join("data"), d.path().join("work"));
        std::fs::create_dir_all(work.join("repo")).expect("folders");
        let args = |parent, revoke, list, yes| Args { folder: Some("repo".into()), parent, revoke, list, yes };
        let ws = ca_workspace::Workspace::open(&work.join("repo"), &[]).expect("workspace");
        let run = |a: Args, typed| command(&data, &work, &a, typed).expect("run");
        let (said, code) = run(args(false, false, false, false), false);
        assert!(code == 2 && said.contains("Nothing was changed") && !data.join(FILE).exists(), "{said}");
        assert_eq!(run(args(false, false, false, true), false).1, 0);
        assert!(trusted(&data, ws.root()));
        assert_eq!(run(args(false, true, false, false), false).1, 2);
        assert!(trusted(&data, ws.root()), "nor does one take it back");
        assert_eq!(run(args(false, true, false, false), true).1, 0);
        assert!(!trusted(&data, ws.root()));
        assert_eq!(run(args(true, false, false, false), true).1, 0);
        assert!(trusted(&data, ws.root()));
        let (said, _) = run(args(false, false, true, false), false);
        assert!(said.contains(&ws.root().parent().expect("parent").display().to_string()), "{said}");
        assert!(command(&data, &work.join("nowhere"), &args(false, false, false, true), false).is_err());
    }

    #[test]
    fn what_trust_would_start_is_told_once_and_not_to_one_who_answered() {
        let d = tempfile::tempdir().expect("dir");
        let root = Path::new("/work/repo");
        assert!(tell_once(d.path(), root));
        assert!(!tell_once(d.path(), root));
        assert!(!d.path().join(FILE).exists(), "what was said is not written where the answers are");
        assert_eq!(message(d.path(), root)["asked"], false, "being told is no answer: the window asks still");
        set(d.path(), Path::new("/work/other"), false, false).expect("set");
        assert!(!tell_once(d.path(), root), "kept beside an answer");
        assert!(!tell_once(d.path(), Path::new("/work/other/deep")));
    }

    #[test]
    fn a_file_that_does_not_read_trusts_nothing() {
        let d = tempfile::tempdir().expect("dir");
        std::fs::write(d.path().join(FILE), "{not json").expect("w");
        assert!(!trusted(d.path(), Path::new("/work/repo")));
        set(d.path(), Path::new("/work/repo"), true, false).expect("set");
        assert!(trusted(d.path(), Path::new("/work/repo")));
    }
}
