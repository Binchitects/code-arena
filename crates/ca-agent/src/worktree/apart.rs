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
use crate::policy::{Answer, Decision, Mode, Question, elevates, weigh};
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
/// Asked once, it may be run again for the same work.
pub async fn may_run(crew: &Crew, command: &str) -> Result<(), String> {
    let policy = &crew.policy;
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
    let decision = match (policy.decide("run_shell", Kind::Shell, command), hook.permission.as_deref()) {
        (Decision::Ask, Some("allow")) => policy.unasked("run_shell", command).map_or(Decision::Run, Decision::Refuse),
        (Decision::Run, Some("ask")) => Decision::Ask,
        (d, _) => d,
    };
    let risk = match decision {
        Decision::Refuse(_) => None,
        _ => policy.risk("run_shell", command).await,
    };
    match weigh(decision, risk.as_ref()) {
        Decision::Run => return Ok(()),
        Decision::Refuse(why) => return Err(why),
        Decision::Ask => {}
    }
    let title = crate::policy::title("run_shell", Kind::Shell);
    let always = policy.always_text("run_shell", Kind::Shell, command);
    let q = Question {
        tool: "run_shell",
        subject: command,
        title: &title,
        arguments: &json!({"command": command}),
        always: always.as_deref(),
        risk,
        timeless: false,
        background: false,
        withdrawn: None,
    };
    match crew.approver.ask(&q).await {
        // The mode may have changed while the question waited.
        Some(Answer::Yes | Answer::Always) if policy.mode() == Mode::Plan => Err("the mode changed to plan".into()),
        Some(Answer::Always) => {
            policy.remember("run_shell", Kind::Shell, command);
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

    /// An agent of the session's kind that works in it, with `more` said in its system prompt. It has no tool that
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
        a.persons_words = true;
        self.own.move_in(&mut a, &mut String::new(), crew)?;
        Ok(a)
    }

    /// `text` with the folder's paths as this worktree's.
    pub fn paths_in(&self, text: &str) -> String {
        helper::as_the_worktrees(text, &self.own.root, self.top())
    }

    /// Runs a command the person let run ([`may_run`]), for at most `time`. With `lend`, the packages installed in the
    /// folder's `node_modules` are there while it runs, since git ignores them and the worktree has none.
    pub async fn run(&self, command: &str, time: Duration, lend: bool, stop: &Stop) -> Ran {
        let mut ctx = self.inside.ctx.clone();
        ctx.shell_timeout = time;
        ctx.as_root = false;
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

impl Lent {
    fn of(root: &Path, top: &Path) -> Option<Lent> {
        let (from, to) = (root.join("node_modules"), top.join("node_modules"));
        if !from.is_dir() || std::fs::symlink_metadata(&to).is_ok() {
            return None;
        }
        super::files::link(&from, &to).ok().map(|()| Lent(to))
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        // The link alone, never what it leads to; on Windows one to a folder goes as a folder does.
        if std::fs::symlink_metadata(&self.0).is_ok_and(|m| m.file_type().is_symlink()) {
            let _ = std::fs::remove_file(&self.0).or_else(|_| std::fs::remove_dir(&self.0));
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
}
