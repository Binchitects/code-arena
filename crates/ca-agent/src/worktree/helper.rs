//! A worktree for the `task` tool: made before the sub-agent begins, the sub-agent moved into it, and what it changed
//! put back at its end. A sub-agent in one does not wait for the others that change the folder.

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use ca_tools::{Context, Kind, Output, Owner, Tool};
use ca_workspace::Workspace;
use serde_json::Value;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::{Back, Limits, Put, Tree, git, left};
use crate::Agent;
use crate::policy::Mode;
use crate::task::{Crew, Stop, folder_lock};

/// The worktrees of this process at once, whoever starts the sub-agents: each is a copy of the folder on the disk.
pub const MOST_AT_ONCE: usize = 4;

/// The most files a result names.
const NAMED: usize = 20;

static PLACES: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(MOST_AT_ONCE)));

/// A sub-agent's worktree, with its place among those at once.
pub struct Own {
    pub(super) tree: Tree,
    pub(super) root: PathBuf,
    /// Its place among those at work.
    pub(super) place: Option<OwnedSemaphorePermit>,
}

/// What came of a worktree at its sub-agent's end.
pub struct Ended {
    /// What the model is told.
    pub said: String,
    /// What it changed is not in the folder.
    pub kept: bool,
    /// The files changed in the folder, those that are gone from it too.
    pub wrote: Vec<PathBuf>,
}

/// Where the worktrees go: the session's place for them, else the system's folder for temporary files.
pub fn place(ctx: &Context) -> PathBuf {
    ctx.worktrees.clone().unwrap_or_else(|| std::env::temp_dir().join("code-arena-worktrees"))
}

/// A worktree of the crew's folder for `what`, or why there is none. It waits for the folder, so that it does not start
/// from another's half-made change.
pub async fn begin(crew: &Crew, what: &str, stop: &Arc<Stop>) -> Result<Own, String> {
    begin_like(crew, what, None, stop).await
}

/// The same, beginning with what another began with where that is given.
pub(super) async fn begin_like(
    crew: &Crew,
    what: &str,
    like: Option<super::Start>,
    stop: &Arc<Stop>,
) -> Result<Own, String> {
    let ended = || "this run is ending".to_string();
    let root = crew.ctx.workspace.root().to_path_buf();
    let turn = async {
        let place = PLACES.clone().acquire_owned().await.map_err(|_| ended())?;
        Ok::<_, String>((place, folder_lock(root.clone()).lock_owned().await))
    };
    let (place_held, alone) = tokio::select! {
        held = turn => held?,
        // The person need not wait for others to end to be rid of it.
        () = async { while !stop.asked() { tokio::time::sleep(std::time::Duration::from_millis(100)).await } } => return Err("it was stopped".into()),
    };
    let (under, what, say, stop) = (place(&crew.ctx), what.to_string(), crew.say.clone(), stop.clone());
    let made = tokio::task::spawn_blocking(move || {
        // Held until the copy is done, also when the turn is dropped meanwhile.
        let _alone = alone;
        for said in left::sweep(&under, &root) {
            say(said);
        }
        let tree = Tree::make_like(&root, &under, &what, &Limits::default(), say, &|| stop.asked(), like.as_ref())?;
        Ok::<_, String>((tree, root))
    });
    let (tree, root) = made.await.map_err(|_| ended())??;
    Ok(Own { tree, root, place: Some(place_held) })
}

/// What a crash left of the folder's worktrees, looked at as a turn that was cut off is gone on with: those with nothing
/// to lose are removed, and what is said of the others, once.
pub async fn left_behind(ctx: &Context) -> Vec<String> {
    let (under, root) = (place(ctx), ctx.workspace.root().to_path_buf());
    tokio::task::spawn_blocking(move || left::sweep(&under, &root)).await.unwrap_or_default()
}

/// The paths of the folder in `text`, as those of the worktree; also the other way round. A longer name that only
/// begins with the path is left as it is.
fn moved(text: &str, from: &Path, to: &Path) -> String {
    let (from, to) = (from.to_string_lossy(), to.to_string_lossy());
    if Path::new(from.as_ref()).components().count() < 2 {
        return text.to_string();
    }
    let in_a_name = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
    let (mut out, mut rest) = (String::with_capacity(text.len()), text);
    while let Some(at) = rest.find(from.as_ref()) {
        let after = &rest[at + from.len()..];
        let mut next = after.chars();
        let longer = match next.next() {
            Some('.') => next.next().is_some_and(in_a_name),
            c => c.is_some_and(in_a_name),
        };
        let inside = out.chars().last().filter(|_| at == 0).or(rest[..at].chars().last());
        let whole = !longer && !inside.is_some_and(|c| in_a_name(c) || matches!(c, '.' | '~'));
        out.push_str(&rest[..at]);
        out.push_str(if whole { &to } else { &from });
        rest = after;
    }
    out + rest
}

/// [`moved`], on Windows also for the paths written with slashes, as git and its bash have them.
fn moved_all(text: &str, from: &Path, to: &Path) -> String {
    let text = moved(text, from, to);
    if cfg!(windows) { moved(&text, Path::new(&git::shown(from)), Path::new(&git::shown(to))) } else { text }
}

/// A tool whose place is the session's, not the worktree: its virtual machines' and browser's files, the memory and the
/// backlog. It runs as it would in the folder.
struct AtHome {
    tool: Arc<dyn Tool>,
    home: Context,
}

fn is_at_home(name: &str) -> bool {
    name == ca_tools::backlog::NAME
        || ["recall", "memory_edit", "skill_save", ca_tools::screen::NAME].contains(&name)
        || ["vm_", "browser_", "remember"].iter().any(|p| name.starts_with(p))
}

#[async_trait::async_trait]
impl Tool for AtHome {
    fn def(&self) -> ca_llm::ToolDef {
        self.tool.def()
    }
    fn kind(&self) -> Kind {
        self.tool.kind()
    }
    fn subject(&self, args: &Value) -> String {
        self.tool.subject(args)
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let mut home = self.home.clone();
        home.call.clone_from(&ctx.call);
        home.owner = ctx.owner.clone();
        home.allowed_as = ctx.allowed_as;
        home.as_root = ctx.as_root;
        home.result_chars = ctx.result_chars;
        home.planning = ctx.planning;
        self.tool.run(args, &home).await
    }
    async fn touches(&self, args: &Value, _ctx: &Context) -> Option<Vec<ca_tools::Touched>> {
        self.tool.touches(args, &self.home).await
    }
    fn group(&self) -> String {
        self.tool.group()
    }
    fn arena_tool(&self) -> Option<String> {
        self.tool.arena_tool()
    }
    fn outside(&self) -> bool {
        self.tool.outside()
    }
    fn given(&self, args: Value) -> Value {
        self.tool.given(args)
    }
    fn placed(&self, args: Value, _ctx: &Context) -> Result<Value, String> {
        self.tool.placed(args, &self.home)
    }
    fn refuses(&self, subject: &str) -> Option<String> {
        self.tool.refuses(subject)
    }
}

impl Own {
    /// The sub-agent moved into its worktree: its tools, commands, hooks and rules work there as they would in the
    /// folder.
    pub fn move_in(&self, sub: &mut Agent, prompt: &mut String, crew: &Crew) -> Result<(), String> {
        let (root, top) = (&self.root, self.tree.top());
        let home = crew.ctx.workspace.cwd();
        let cwd = top.join(home.strip_prefix(root).unwrap_or(Path::new("")));
        let opened = std::fs::create_dir_all(&cwd).and_then(|()| Workspace::open(&cwd, &[]));
        let ws = opened.map_err(|e| format!("its worktree could not be opened: {e}"))?;
        let hooks_in = moved_path(&sub.hooks.cwd, root, top);
        if let Some(script) = sub.hooks.guard_missing_in(&hooks_in) {
            return Err(format!(
                "a hook that guards its calls runs {script}, which git ignores, so it would not be there"
            ));
        }
        let mut at_home = crew.ctx.clone();
        at_home.plan = sub.ctx.plan.clone();
        // A command in the background would outlive the worktree, so it has no place for them; what asks about one goes.
        for list in [&mut sub.tools, &mut sub.deferred] {
            list.retain(|t| !matches!(t.def().name.as_str(), "stop_command" | "command_output"));
            for t in list.iter_mut().filter(|t| is_at_home(&t.def().name)) {
                *t = Arc::new(AtHome { tool: t.clone(), home: at_home.clone() });
            }
        }
        sub.policy.stands_for(ws.root(), root);
        let ctx = &mut sub.ctx;
        self.tree.wrote.stay_in(&ws);
        ctx.checkpoints = self.tree.wrote.clone();
        ctx.reads = Arc::default();
        ctx.jobs = None;
        ctx.index = Some(Arc::new(ca_tools::code_index::CodeIndex::new(ws.root(), None)));
        // The window's language servers know the folder's files, not these.
        ctx.diagnostics = None;
        ctx.navigator = None;
        ctx.sandbox = ctx.sandbox.as_ref().map(|s| Arc::new(s.moved(root, ws.root())));
        let more = ws.allowed().len() < crew.ctx.workspace.allowed().len();
        ctx.workspace = Arc::new(ws);
        let mut hooks = (*sub.hooks).clone();
        hooks.cwd = hooks_in;
        sub.hooks = Arc::new(hooks);
        for text in [&mut sub.system, &mut *prompt] {
            *text = moved_all(text, &crate::code_mode::plain(root.clone()), top);
        }
        sub.system.push_str(&format!(
            "\n\n# Your worktree\n\nYou work in a git worktree of your own, {}: a copy of the folder as it is now. Name files by paths relative to it. What git ignores (built files, installed packages) is not in it{}. When you end, the files you changed are put back into the folder: do not copy them yourself, and commit nothing.",
            cwd.display(),
            if more { ", nor are the session's other folders" } else { "" },
        ));
        Ok(())
    }

    /// What was changed put back into the folder, under its lock, and what the model is told of it.
    pub async fn put_back(self, crew: &Crew, owner: &Owner, stop: &Stop) -> Ended {
        let root = self.root.clone();
        match self.back(crew, owner, stop).await {
            Back::Nothing => nothing(),
            Back::Done(put) => done(&put, &root),
            Back::Kept { why, said } => not_back(&why, &said),
        }
    }

    /// What was changed put back into the folder, under its lock.
    pub(super) async fn back(self, crew: &Crew, owner: &Owner, stop: &Stop) -> Back {
        let alone = tokio::select! {
            // A stop asked for already holds, though the folder is free too.
            biased;
            _ = stop.wait() => return self.not_put_back("it was stopped before its change was put back").await,
            l = folder_lock(self.root.clone()).lock_owned() => l,
        };
        // In plan mode nothing is changed, whatever was allowed before.
        if crew.policy.mode() == Mode::Plan {
            return self.not_put_back("the mode changed to plan while it worked").await;
        }
        let (checkpoints, owner) = (crew.ctx.checkpoints.clone(), owner.clone());
        let Own { tree, place: _place, .. } = self;
        let top = tree.top().to_path_buf();
        let back = tokio::task::spawn_blocking(move || {
            // Held until every file is written, also when the turn is dropped meanwhile.
            let _alone = alone;
            tree.put_back(&checkpoints, &owner)
        });
        back.await.unwrap_or_else(|_| Back::Kept {
            why: vec!["the run is ending".into()],
            said: format!("Its worktree is {}.", top.display()),
        })
    }

    /// Its change may not go into the folder: one that changed nothing is done all the same.
    async fn not_put_back(self, why: &'static str) -> Back {
        match self.leave(why).await {
            Some(said) => Back::Kept { why: vec![why.to_string()], said },
            None => Back::Nothing,
        }
    }

    /// For a sub-agent that did not finish: its worktree goes when nothing was changed in it, else what is said of it.
    pub async fn leave(self, why: &'static str) -> Option<String> {
        let Own { tree, place: _place, .. } = self;
        tokio::task::spawn_blocking(move || tree.leave(why)).await.ok().flatten()
    }

    /// The files changed in it so far, by their paths from its top, to be judged: what is changed after is not put back.
    pub async fn changed_files(mut self) -> Result<(Own, Vec<PathBuf>), String> {
        let looked = tokio::task::spawn_blocking(move || {
            let files = self.tree.to_judge();
            (self, files)
        });
        let (own, files) = looked.await.map_err(|_| "the run is ending".to_string())?;
        Ok((own, files?))
    }

    /// Kept for the person: what was changed in it may not go into the folder, and why.
    pub async fn kept_back(self, why: &str) -> Ended {
        match self.leave("what was changed in it was not allowed into the folder").await {
            Some(said) => not_back(&[why.to_string()], &said),
            None => nothing(),
        }
    }

    /// Taken away with whatever was changed in it: whether something was.
    pub async fn throw_away(self) -> bool {
        tokio::task::spawn_blocking(move || {
            let changed = self.tree.changes().map_or(true, |c| !c.is_empty());
            self.discard();
            changed
        })
        .await
        .unwrap_or(true)
    }

    /// Taken away with whatever was changed in it. It waits for the disk.
    pub(super) fn discard(self) {
        self.tree.discard();
    }

    /// Its paths in a report as the folder's, since the worktree is gone.
    pub fn top(&self) -> PathBuf {
        self.tree.top().to_path_buf()
    }
}

/// `text`'s paths in a worktree at `top` that was put back, as those of the folder.
pub fn as_the_folders(text: &str, top: &Path, root: &Path) -> String {
    moved_all(text, top, &crate::code_mode::plain(root.to_path_buf()))
}

/// The other way round.
pub(super) fn as_the_worktrees(text: &str, root: &Path, top: &Path) -> String {
    moved_all(text, &crate::code_mode::plain(root.to_path_buf()), top)
}

fn moved_path(p: &Path, root: &Path, top: &Path) -> PathBuf {
    let plain = crate::code_mode::plain(root.to_path_buf());
    p.strip_prefix(root)
        .or_else(|_| p.strip_prefix(&plain))
        .map_or_else(
            |_| std::fs::canonicalize(p).ok().and_then(|p| p.strip_prefix(root).ok().map(|r| top.join(r))),
            |r| Some(top.join(r)),
        )
        .unwrap_or_else(|| top.to_path_buf())
}

fn names(files: &[PathBuf], put: &Put) -> String {
    let mut said: Vec<String> = files
        .iter()
        .take(NAMED)
        .map(|f| match put.deleted.contains(f) {
            true => format!("{} (deleted)", git::shown(f)),
            false => git::shown(f),
        })
        .collect();
    if files.len() > NAMED {
        said.push(format!("and {} more", files.len() - NAMED));
    }
    said.join(", ")
}

fn done(put: &Put, root: &Path) -> Ended {
    let mut said = match put.files.len() {
        0 => "(The folder held what it changed in its worktree already.".to_string(),
        n => format!(
            "(From its worktree {n} file{} put back into the folder: {}.",
            if n == 1 { " was" } else { "s were" },
            names(&put.files, put)
        ),
    };
    if !put.joined.is_empty() {
        said.push_str(&format!(" Joined with another agent's change, so look at them: {}.", names(&put.joined, put)));
    }
    for n in &put.notes {
        said.push(' ');
        said.push_str(n);
    }
    said.push(')');
    // The ones that are gone too: a commit of the turn's changes would else hold a renamed file's new name alone.
    let wrote = put.files.iter().map(|f| root.join(f)).collect();
    Ended { said, kept: false, wrote }
}

fn nothing() -> Ended {
    Ended { said: "(It changed no file in its worktree.)".into(), kept: false, wrote: vec![] }
}

fn not_back(why: &[String], said: &str) -> Ended {
    let mut shown = why.iter().take(NAMED).cloned().collect::<Vec<_>>().join("; ");
    if why.len() > NAMED {
        shown.push_str(&format!("; and {} more", why.len() - NAMED));
    }
    Ended {
        said: format!(
            "NOTHING it changed is in the folder: {shown}. {said} Compare a file with `git diff --no-index FILE WORKTREE/FILE` and make the change in the folder, or tell the person, who sees the kept ones with `code-arena worktrees`."
        ),
        kept: true,
        wrote: vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folders_paths_in_a_text_become_the_worktrees_and_longer_names_stay() {
        let (from, to) = (Path::new("/home/me/proj"), Path::new("/c/wt-1/proj"));
        let m = |t: &str| moved(t, from, to);
        assert_eq!(m("Edit /home/me/proj/src/a.rs in /home/me/proj."), "Edit /c/wt-1/proj/src/a.rs in /c/wt-1/proj.");
        assert_eq!(
            m("/home/me/project /home/me/proj-2 /home/me/proj.old"),
            "/home/me/project /home/me/proj-2 /home/me/proj.old"
        );
        assert_eq!(m("/mnt/home/me/proj"), "/mnt/home/me/proj");
        assert_eq!(m("`/home/me/proj`/home/me/proj"), "`/c/wt-1/proj`/c/wt-1/proj");
        assert_eq!(moved_all("In /home/me/proj/a", from, to), "In /c/wt-1/proj/a");
        #[cfg(windows)]
        assert_eq!(
            moved_all(r"C:\me\proj\a.rs and C:/me/proj/b.rs", Path::new(r"C:\me\proj"), Path::new(r"C:\c\wt-1\proj")),
            r"C:\c\wt-1\proj\a.rs and C:/c/wt-1/proj/b.rs"
        );
        assert_eq!(moved("/ is /a", Path::new("/"), to), "/ is /a", "a folder that short is in every path");
    }
}
