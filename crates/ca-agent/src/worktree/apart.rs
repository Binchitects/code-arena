//! A worktree the person's own command works in (`/best`, `/upgrade`, `test-strength`): commands run in it as the
//! session's do (its rules, its sandbox), an agent may be put to work there, and what was changed is put back whole,
//! left for the person, or thrown away.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ca_tools::{Kind, Owner, RunShell, Tool};
use serde_json::json;

use super::helper::{self, Own};
pub use super::{Back, Changed, Mark, Put, Start};
use crate::Agent;
use crate::policy::why::Who;
use crate::policy::{Answer, Decision, Policy, Question, elevates, outside, weigh};
use crate::task::{Crew, Stop, agent_of, sub_tools};

/// A change a command of the person's makes in the folder, begun as a turn of the session's: what it writes belongs to
/// it, and `/rewind` to its question takes it back. `words` are what the person typed.
pub fn turn_begins(agent: &mut Agent, words: &str) -> Owner {
    match agent.add(ca_llm::Message::user(words), true) {
        Some(seq) => {
            agent.ctx.checkpoints.begin(seq);
            Owner::Turn(seq)
        }
        // A session that keeps nothing has nothing to go back to.
        None => Owner::Apart("a command".into()),
    }
}

/// What came of it, as that turn's answer: the model reads both with the next message.
pub fn turn_ends(agent: &mut Agent, said: &str) {
    agent.add(ca_llm::Message::assistant(said), false);
}

/// How long a check may run: a build from nothing is part of it, since a worktree begins without what git ignores.
pub const CHECK_TIME: Duration = Duration::from_secs(30 * 60);

/// Whether the person lets `command` run: their rules, the mode, their hooks, and a question where those would ask.
/// Asked once, it may be run again for the same work. It is judged, and its question waits, as a call of `run_shell` in
/// a turn is: an "always" from before text from outside came in asks once more, and a mode that refuses the command
/// takes the question back.
pub async fn may_run(crew: &Crew, command: &str) -> Result<(), String> {
    let policy = &crew.policy;
    // Watched from before it is decided, so that no change of the mode is missed while it waits.
    let changes = policy.live().map(|l| l.watch());
    if elevates(command) {
        return Err("it runs as root, which is not done here".into());
    }
    let hook = if crew.hooks.has("PreToolUse") {
        let call = json!({"tool_name": "run_shell", "tool_input": {"command": command}});
        crew.hooks.run("PreToolUse", "run_shell", call).await
    } else {
        Default::default()
    };
    if let Some(why) = hook.block {
        return Err(format!("a hook blocked it: {why}"));
    }
    let hooked = hook.permission.as_deref();
    let decide = || policy.merged("run_shell", Kind::Shell, command, hooked, false, None).says;
    let risk = match decide() {
        Decision::Refuse(_) => None,
        _ => policy.risk("run_shell", command).await,
    };
    // By the mode in force once Laya has read it.
    let again = match weigh(decide(), risk.as_ref()) {
        Decision::Refuse(why) => return Err(why),
        Decision::Run
            if hooked != Some("allow")
                && crew.approver.has_a_person()
                && policy.asks_again("run_shell", Kind::Shell, command) =>
        {
            true
        }
        Decision::Run => return Ok(()),
        Decision::Ask => false,
    };
    let title = crate::policy::title("run_shell", Kind::Shell);
    let title = if again { format!("{title} {}", outside::WHY) } else { title };
    // A question that would come back anyway offers no "always".
    let always = policy
        .always_text("run_shell", Kind::Shell, command)
        .filter(|_| hooked != Some("ask") && !risk.is_some_and(|r| r.asks()));
    let arguments = json!({"command": command});
    let withdrawn = std::sync::OnceLock::new();
    let q = Question {
        always: always.as_deref(),
        risk,
        withdrawn: Some(&withdrawn),
        ..Question::new("run_shell", command, &title, &arguments)
    };
    let refuses = |p: &Policy| p.ruled("run_shell", Kind::Shell, command).refusal();
    let (hooks, approver) = (crew.hooks.clone(), crew.approver.clone());
    let asking = Agent::ask_while(policy, hooks, approver, &q, &withdrawn, changes, refuses);
    let answer = match policy.within(again, outside::WAIT, &withdrawn, asking).await {
        Ok(answer) => answer,
        Err(back) => {
            return Err(match back.who {
                Who::ModeChanged => format!("the mode changed to {}", policy.mode().name()),
                _ => format!("nobody answered. {}", outside::WHY.trim_end_matches('.')),
            });
        }
    };
    if answer.is_some() && crew.approver.has_a_person() {
        policy.person_is_here();
    }
    match answer {
        // Nobody can be asked in this run: what was said "always" to holds, as in a turn.
        None if again => Ok(()),
        Some(Answer::Always) => {
            if always.is_some() {
                policy.remember("run_shell", Kind::Shell, command);
            }
            Ok(())
        }
        Some(Answer::Yes) => Ok(()),
        Some(Answer::No) => Err("you said no to it".into()),
        None => Err(format!(
            "nobody can be asked, and commands are asked about in {} mode (a rule that allows it, or --mode yolo, lets it run)",
            policy.mode().name()
        )),
    }
}

/// How a command ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ran {
    Passed(String),
    Failed(String),
    /// The person stopped it.
    Stopped,
}

impl Ran {
    pub fn text(&self) -> &str {
        match self {
            Ran::Passed(t) | Ran::Failed(t) => t,
            Ran::Stopped => "",
        }
    }
}

/// The end of a long output, on whole lines: a check says what failed there.
pub fn tail(text: &str, chars: usize) -> &str {
    let from = text.len().saturating_sub(chars);
    let Some(from) = (from..=text.len()).find(|i| text.is_char_boundary(*i)) else { return text };
    match (from, text[from..].find('\n')) {
        (0, _) | (_, None) => &text[from..],
        (_, Some(n)) => &text[from + n + 1..],
    }
}

/// A worktree of the crew's folder at work for a command.
pub struct Apart {
    own: Own,
    /// The session as it is in the folder.
    crew: Crew,
    /// The same moved into the worktree.
    inside: Crew,
}

impl Apart {
    /// Made for `what`, beginning as `like` did where that is given.
    pub async fn make(crew: &Crew, what: &str, like: Option<Start>, stop: &Arc<Stop>) -> Result<Apart, String> {
        let own = helper::begin_like(crew, what, like, stop).await?;
        let mut idle = agent_of(
            crew,
            crew.gateway.clone(),
            crew.model.clone(),
            crew.window.clone(),
            vec![],
            vec![],
            crew.ctx.clone(),
            String::new(),
        );
        own.move_in(&mut idle, &mut String::new(), crew)?;
        let system = helper::as_the_worktrees(&crew.system, &own.root, own.tree.top());
        let (ctx, policy, hooks) = (idle.ctx.clone(), idle.policy.clone(), idle.hooks.clone());
        let inside = Crew { ctx, policy, hooks, system, ..crew.clone() };
        Ok(Apart { own, crew: crew.clone(), inside })
    }

    /// It is one of several, thrown away when nobody takes it: also when the program is stopped at it.
    pub fn passing(mut self) -> Apart {
        self.own.tree.passing = true;
        self
    }

    /// Nothing works in it any more, though it stays to be looked at: another may be made in its place.
    pub fn rest(mut self) -> Apart {
        self.own.place = None;
        self
    }

    pub fn start(&self) -> Start {
        self.own.tree.start()
    }

    /// These files at the folder's top are in it too, though git ignores them: as if it had begun with them, so that a
    /// change to one goes the way of any other.
    pub fn also(&mut self, names: &[&str]) -> Result<(), String> {
        tokio::task::block_in_place(|| self.own.tree.also(&self.own.root, names))
    }

    /// Its top folder.
    pub fn top(&self) -> &Path {
        self.own.tree.top()
    }

    /// The folder in it the session's stands for.
    pub fn cwd(&self) -> &Path {
        self.inside.ctx.workspace.cwd()
    }

    /// The session's crew as it is in the worktree: for a reader of it.
    pub fn inside(&self) -> &Crew {
        &self.inside
    }

    /// The commit it began at.
    pub fn head(&self) -> &str {
        self.own.tree.head()
    }

    /// An agent of the session's kind that works in it, with `more` said in its system prompt. What it is told is not
    /// taken for the person's words (whose `@files` are sent along) unless the caller says so. It has no tool that
    /// reaches past the folder's files into what the session keeps (the memory, the backlog, other agents).
    pub fn agent(&self, name: &str, more: &str) -> Result<Agent, String> {
        let crew = &self.crew;
        let helper = crate::second_model::helper(crew, &[]);
        let mut gateway = helper.gateway;
        gateway.agent = Some(name.to_string());
        let keeps = |t: &Arc<dyn Tool>| {
            let name = t.def().name;
            t.kind() == Kind::Read && name != ca_tools::backlog::NAME
                || !["remember", "memory_edit", "skill_save", ca_tools::backlog::NAME].contains(&name.as_str())
        };
        let list = |all: &[Arc<dyn Tool>]| sub_tools(all, None).into_iter().filter(keeps).collect::<Vec<_>>();
        let mut ctx = crew.ctx.clone();
        ctx.plan = Arc::default();
        ctx.owner = Owner::Apart(name.to_string());
        let system = format!("{}\n\n{more}", crew.system);
        let (tools, deferred) = (list(&crew.tools), list(&crew.deferred));
        let mut a = agent_of(crew, gateway, helper.model, helper.window, tools, deferred, ctx, system);
        self.own.move_in(&mut a, &mut String::new(), crew)?;
        Ok(a)
    }

    /// `text` with the folder's paths as this worktree's.
    pub fn paths_in(&self, text: &str) -> String {
        helper::as_the_worktrees(text, &self.own.root, self.top())
    }

    /// Runs a command the person let run ([`may_run`]) at the worktree's top, where the project's check is looked for,
    /// for at most `time`. With `lend`, the packages installed in the
    /// folder's `node_modules` are there while it runs, since git ignores them and the worktree has none.
    pub async fn run(&self, command: &str, time: Duration, lend: bool, stop: &Stop) -> Ran {
        let mut ctx = self.inside.ctx.clone();
        ctx.shell_timeout = time;
        ctx.as_root = false;
        // The session may have been started in a folder below the top.
        match ca_workspace::Workspace::open(self.top(), &[]) {
            Ok(ws) => ctx.workspace = Arc::new(ws),
            Err(e) => return Ran::Failed(format!("The worktree could not be opened: {e}")),
        }
        if let Some(s) = ctx.sandbox.take() {
            let mut s = (*s).clone();
            s.writable.push(self.top().to_path_buf());
            ctx.sandbox = Some(Arc::new(s));
        }
        let _lent = lend.then(|| Lent::of(&self.own.root, self.top())).flatten();
        let args = json!({"command": command});
        let done = tokio::select! {
            biased;
            () = stop.wait() => return Ran::Stopped,
            o = RunShell.run(args, &ctx) => o,
        };
        // The whole of it, where the model would read it cut.
        let text = done.whole.unwrap_or(done.text);
        if done.is_error { Ran::Failed(text) } else { Ran::Passed(text) }
    }

    /// What was changed in it since it began, or since `mark`.
    pub fn changed(&self, since: Option<&Mark>) -> Result<Vec<Changed>, String> {
        tokio::task::block_in_place(|| self.own.tree.changed(since))
    }

    pub fn mark(&self) -> Result<Mark, String> {
        tokio::task::block_in_place(|| self.own.tree.mark())
    }

    pub fn back_to(&self, mark: &Mark) -> Result<(), String> {
        tokio::task::block_in_place(|| self.own.tree.back_to(mark))
    }

    /// What was changed put into the folder, every file or none, kept first for `/rewind` as `owner`'s.
    pub async fn put_back(mut self, owner: &Owner, stop: &Stop) -> Back {
        // From here on it is what the person took: refused, it stays for them.
        self.own.tree.passing = false;
        self.own.back(&self.crew, owner, stop).await
    }

    /// Kept for the person when something was changed in it, and where it is.
    pub async fn leave(self, why: &'static str) -> Option<String> {
        self.own.leave(why).await
    }

    /// Taken away with whatever was changed in it.
    pub async fn discard(self) {
        let own = self.own;
        let _ = tokio::task::spawn_blocking(move || own.discard()).await;
    }
}

/// The folder's `node_modules`, linked into a worktree while a command runs there.
struct Lent(PathBuf);

/// The links in `modules` that lead to a package of the project's own (a workspace's), each with where in the project:
/// followed there, a check would run the folder's code in place of the worktree's.
fn own_packages(root: &Path, modules: &Path) -> Vec<(PathBuf, PathBuf)> {
    let real = |p: &Path| std::fs::canonicalize(p).ok();
    let (Some(root), Some(within)) = (real(root), real(modules)) else { return vec![] };
    let named = |dir: &Path| {
        let all = std::fs::read_dir(dir).into_iter().flatten().flatten();
        all.map(|e| (e.path(), e.file_name(), e.file_type())).collect::<Vec<_>>()
    };
    let mut own = Vec::new();
    let mut look = |path: PathBuf, name: PathBuf| {
        let to = real(&path).filter(|t| !t.starts_with(&within));
        if let Some(rel) = to.as_deref().and_then(|t| t.strip_prefix(&root).ok()) {
            own.push((name, rel.to_path_buf()));
        }
    };
    for (path, name, kind) in named(modules) {
        match kind {
            Ok(k) if k.is_symlink() => look(path, name.into()),
            Ok(k) if k.is_dir() && name.to_string_lossy().starts_with('@') => {
                for (inner, last, _) in
                    named(&path).into_iter().filter(|(.., k)| k.as_ref().is_ok_and(|k| k.is_symlink()))
                {
                    look(inner, Path::new(&name).join(last));
                }
            }
            _ => {}
        }
    }
    own
}

impl Lent {
    fn of(root: &Path, top: &Path) -> Option<Lent> {
        let (from, to) = (root.join("node_modules"), top.join("node_modules"));
        if !from.is_dir() || std::fs::symlink_metadata(&to).is_ok() {
            return None;
        }
        let own = own_packages(root, &from);
        if own.is_empty() {
            return super::files::link(&from, &to).ok().map(|()| Lent(to));
        }
        std::fs::create_dir(&to).ok()?;
        // From here on what is made of it goes when it is dropped, also where the rest cannot be made.
        let lent = Lent(to);
        lent.each(&from, top, &own).ok().map(|()| lent)
    }

    /// A folder of links in the worktree: the project's own packages lead to the worktree's, the others to the folder's.
    fn each(&self, from: &Path, top: &Path, own: &[(PathBuf, PathBuf)]) -> std::io::Result<()> {
        let link = |rel: &Path| match own.iter().find(|(name, _)| name == rel) {
            Some((_, at)) => super::files::link(&top.join(at), &self.0.join(rel)),
            None => super::files::link(&from.join(rel), &self.0.join(rel)),
        };
        for e in std::fs::read_dir(from)? {
            let name = PathBuf::from(e?.file_name());
            // A scope with one of the project's own in it is made of links itself.
            if own.iter().any(|(n, _)| n != &name && n.starts_with(&name)) {
                std::fs::create_dir(self.0.join(&name))?;
                for inner in std::fs::read_dir(from.join(&name))? {
                    link(&name.join(inner?.file_name()))?;
                }
            } else {
                link(&name)?;
            }
        }
        Ok(())
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        // The link alone, never what it leads to; on Windows one to a folder goes as a folder does.
        match std::fs::symlink_metadata(&self.0) {
            Ok(m) if m.file_type().is_symlink() => {
                let _ = std::fs::remove_file(&self.0).or_else(|_| std::fs::remove_dir(&self.0));
            }
            // A folder of links, made here: no link in it is followed.
            Ok(m) if m.is_dir() => {
                let _ = std::fs::remove_dir_all(&self.0);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_outputs_end_starts_at_a_line() {
        assert_eq!(tail("one\ntwo\nthree\n", 100), "one\ntwo\nthree\n");
        assert_eq!(tail("one\ntwo\nthree\n", 9), "three\n");
        assert_eq!(tail("ééé", 3), "é");
    }

    #[test]
    fn installed_packages_are_lent_and_taken_back() {
        let (root, top) = (tempfile::tempdir().expect("root"), tempfile::tempdir().expect("top"));
        assert!(Lent::of(root.path(), top.path()).is_none(), "nothing to lend");
        std::fs::create_dir(root.path().join("node_modules")).expect("dir");
        std::fs::write(root.path().join("node_modules/a.js"), "1").expect("file");
        // Windows may not let this account make links: then nothing is lent.
        let Some(lent) = Lent::of(root.path(), top.path()) else {
            // Windows may not let it make links.
            if cfg!(windows) {
                return;
            }
            panic!("nothing was lent")
        };
        assert!(top.path().join("node_modules/a.js").exists());
        drop(lent);
        assert!(!top.path().join("node_modules").exists());
        assert!(root.path().join("node_modules/a.js").exists(), "what it led to stays");
    }

    /// With the project's packages in one repository, `node_modules` holds links to them: a check in the worktree
    /// that followed those would try the folder's code, not the worktree's.
    #[cfg(unix)]
    #[test]
    fn the_projects_own_packages_are_the_worktrees_in_what_is_lent() {
        let (root, top) = (tempfile::tempdir().expect("root"), tempfile::tempdir().expect("top"));
        for (dir, text) in [(root.path(), "folder"), (top.path(), "worktree")] {
            for own in ["packages/x", "packages/y"] {
                std::fs::create_dir_all(dir.join(own)).expect("dir");
                std::fs::write(dir.join(own).join("i.js"), text).expect("file");
            }
        }
        let modules = root.path().join("node_modules");
        for (at, text) in [("left/i.js", "left"), ("@s/z/i.js", "z"), (".bin/run", "run")] {
            std::fs::create_dir_all(modules.join(at).parent().expect("parent")).expect("dir");
            std::fs::write(modules.join(at), text).expect("file");
        }
        std::os::unix::fs::symlink("../packages/x", modules.join("x")).expect("link");
        std::os::unix::fs::symlink("../../packages/y", modules.join("@s/y")).expect("link");
        let lent = Lent::of(root.path(), top.path()).expect("lent");
        let read = |p: &str| std::fs::read_to_string(top.path().join("node_modules").join(p)).expect("read");
        assert_eq!(["x/i.js", "@s/y/i.js"].map(read), ["worktree", "worktree"]);
        assert_eq!(["left/i.js", "@s/z/i.js", ".bin/run"].map(read), ["left", "z", "run"]);
        drop(lent);
        assert!(!top.path().join("node_modules").exists());
        for stays in ["node_modules/left/i.js", "node_modules/@s/y/i.js", "packages/x/i.js"] {
            assert!(root.path().join(stays).exists(), "{stays}");
        }
        assert!(top.path().join("packages/x/i.js").exists());
    }
}
