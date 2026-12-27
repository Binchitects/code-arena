//! The agent's own tools: files, search, commands and git, inside the folders it may use.

pub mod backlog;
pub mod bigfile;
pub mod browser;
pub mod changes;
pub mod checkpoints;
pub mod code_change;
pub mod code_index;
pub mod code_nav;
pub mod commits;
pub mod coverage;
pub mod diagnostics;
pub mod docs_check;
mod edit;
mod feedback;
mod files;
pub mod flaky;
pub mod formatters;
pub mod git;
pub mod hosts;
pub mod jobs;
mod line_edit;
pub mod media;
pub mod notebook;
pub mod outline;
pub mod plan;
pub mod profile;
pub mod project_check;
pub mod root;
pub mod rules;
pub mod sandbox;
pub mod screen;
mod search;
pub mod secrets;
mod shell;
pub mod stamps;
mod syntax;
pub mod text;
pub mod turn_diff;
pub mod untrusted;
pub mod vm;
pub mod web;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ca_llm::ToolDef;
use ca_workspace::Workspace;
use serde_json::Value;

pub use files::{EditFile, ListDir, ReadFile, WriteFile, drop_to_fit, lines_within, numbered_line, window_within};
pub use git::Git;
pub use line_edit::LineEdit;
pub use search::{Glob, Grep};
pub use shell::{
    CommandOutput, EXIT_CODE, HIDDEN_VARS, JOB, NOT_ROOT_HERE, RunShell, StopCommand, ordinary, shell_for,
};

/// How a tool's calls ask the person, as the mode says for its kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Reads only: never asks.
    Read,
    /// Changes files: asks in `ask` mode.
    Edit,
    /// Runs commands: asks in `ask` and `auto-edit`.
    Shell,
}

/// What a call gave the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub text: String,
    pub is_error: bool,
    /// The files it wrote, for the turn's list and its checkpoint.
    pub wrote: Vec<PathBuf>,
    /// All it gave, when the model reads only part of it (a command's output past the result budget, `text` cut in
    /// the middle past what a command shows): kept aside whole by the turn, whose view of it lists the lines it leaves
    /// out that look like errors. Only the turn's store takes it; what is shown and the hooks get `text`.
    pub whole: Option<String>,
    /// Pictures it made or read for the model to see, as files (PNG, JPEG, GIF, WebP). `text` only names them: the turn
    /// reads them, holds them to its limits and says in the result whether each is shown. A program that called the
    /// tool gets the text alone.
    pub pictures: Vec<PathBuf>,
}

impl Output {
    pub fn ok(text: impl Into<String>) -> Self {
        Self { text: text.into(), is_error: false, wrote: vec![], whole: None, pictures: vec![] }
    }
    pub fn error(text: impl Into<String>) -> Self {
        Self { text: text.into(), is_error: true, wrote: vec![], whole: None, pictures: vec![] }
    }
}

/// Whose work a call is: what the commands it starts and the files it writes belong to, so that stopping or rewinding
/// one turn reaches only what that turn did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    /// The session's own agent: each of its turns takes what it starts, by the turn's place in the session (`None`
    /// before its first).
    Session(Option<i64>),
    /// A sub-agent at work for the turn at this place: what it starts is that turn's.
    Turn(i64),
    /// Work that no turn owns, by its name (`task 3`, `loop 2`): a background task, a loop's run. A turn's stop and
    /// rewind leave it alone.
    Apart(String),
}

impl Default for Owner {
    fn default() -> Self {
        Owner::Session(None)
    }
}

impl Owner {
    /// The turn it belongs to, if any.
    pub fn turn(&self) -> Option<i64> {
        match self {
            Owner::Session(t) => *t,
            Owner::Turn(t) => Some(*t),
            Owner::Apart(_) => None,
        }
    }

    /// The session's own agent, and not a sub-agent or work apart.
    pub fn is_session(&self) -> bool {
        matches!(self, Owner::Session(_))
    }

    /// The owner of a sub-agent this one starts: the turn at work, or the same work apart.
    pub fn within(&self) -> Owner {
        match self {
            Owner::Session(Some(t)) | Owner::Turn(t) => Owner::Turn(*t),
            Owner::Session(None) => Owner::Apart("sub-agent".into()),
            Owner::Apart(n) => Owner::Apart(n.clone()),
        }
    }
}

/// What the model reads of one tool result at most, in characters: past it, the turn keeps the result aside and the
/// model reads its start and its end. A read gives as many whole lines as fit in it.
pub const RESULT_CHARS: usize = 16_000;

/// What every call runs with.
#[derive(Debug, Clone)]
pub struct Context {
    pub workspace: Arc<Workspace>,
    /// What the model reads of one result at most, in characters ([`RESULT_CHARS`]).
    pub result_chars: usize,
    /// `tools.shell`, when set.
    pub shell: Option<String>,
    pub shell_timeout: Duration,
    /// What each file held before the turn first wrote it, for `/rewind`.
    pub checkpoints: Arc<checkpoints::Checkpoints>,
    /// Commands with no time limit and in the background; `None` where a run cannot keep them (`-p`).
    pub jobs: Option<Arc<jobs::Jobs>>,
    /// Where the agent's commands run: `None` runs them as the person.
    pub sandbox: Option<Arc<sandbox::Sandbox>>,
    /// The session's working plan.
    pub plan: Arc<plan::PlanBook>,
    /// Where the session's backlog is (shared with its sub-agents).
    pub backlog: Arc<backlog::Handle>,
    /// The mode is plan: a plan made now is proposed, for the person's review.
    pub planning: bool,
    /// The id of the call this run answers, when the turn says it (a sub-agent's progress is told by it).
    pub call: Option<String>,
    /// How the call this run answers was allowed: as a call of this kind, when the turn decided it. A tool that is
    /// now of a stricter kind than that (an MCP server's, listed as only reading until its server said otherwise)
    /// does not send it.
    pub allowed_as: Option<Kind>,
    /// Who asks the person for a virtual machine's guest sign-in; `None` where nobody can be asked.
    pub vm_login: Option<vm::Asker>,
    /// The call this run answers was allowed as one that runs as root (every time, by the person): a command runs
    /// outside the sandbox, sudo's password asked of the person ([`root`]).
    pub as_root: bool,
    /// Who asks the person for sudo's password; `None` where nobody can be asked.
    pub root_password: Option<root::Asker>,
    /// The folder's code index the code tools read; `None` makes one in memory for the workspace's root.
    pub index: Option<Arc<code_index::CodeIndex>>,
    /// Whose work its calls are: the commands they start and the files they write are kept as that owner's.
    pub owner: Owner,
    /// The session's browser (none running until a page is opened): its sub-agents share it, and the browser tools
    /// are made with it.
    pub browser: Arc<browser::Browsers>,
    /// Who shows a running call's progress on it (an MCP server's reports); `None` where nobody shows it.
    pub progress: Option<Reporter>,
    /// Who tells what is wrong in a file the agent wrote; `None` where nothing but a parser does.
    pub diagnostics: Option<Arc<dyn diagnostics::Diagnostics>>,
    /// Who answers questions about code (the language servers); `None` where none are used (a sub-agent's own copy).
    pub navigator: Option<Arc<dyn code_nav::Navigator>>,
    /// What the session has read of each file: write_file replaces only a file read whole.
    pub reads: Arc<stamps::ReadStamps>,
    /// Whether the session edits by line number ([`LineEdit`]): a read then ends with its text's tag.
    pub line_edits: bool,
    /// The project's rules by path, said with the result of the call that reads or changes a file they are for.
    pub rules: Arc<rules::Rules>,
    /// What reads a page the person names in a message (`@https://…`); `None` where the web is not read
    /// (`tools.webFetch` off, a benchmark's run).
    pub pages: Option<web::Reader>,
    /// Where a sub-agent's own git worktree is made; `None`: in the system's folder for temporary files.
    pub worktrees: Option<std::path::PathBuf>,
    /// `verify.command`: what checks the project, in the place of what its files say.
    pub verify: Option<String>,
    /// Whether secrets in what its calls give are hidden, and which files the person was told hold one.
    pub secrets: Arc<secrets::Secrets>,
}

/// What shows a call's progress: given the call's id, so much done, of how much when known, and its words.
pub type ShowProgress = dyn Fn(&str, f64, Option<f64>, &str) + Send + Sync;

/// Shows a running call's progress.
#[derive(Clone)]
pub struct Reporter(pub Arc<ShowProgress>);

impl std::fmt::Debug for Reporter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Reporter")
    }
}

impl Context {
    /// A program as the agent's commands run it: in the sandbox when there is one.
    pub fn command(&self, program: &str, args: &[String]) -> (String, Vec<String>) {
        match &self.sandbox {
            Some(s) => s.wrap(program, args, self.workspace.cwd()),
            None => (program.to_string(), args.to_vec()),
        }
    }

    pub fn new(workspace: Arc<Workspace>, shell: Option<String>, shell_timeout: Duration) -> Self {
        Context {
            workspace,
            result_chars: RESULT_CHARS,
            shell,
            shell_timeout,
            checkpoints: Arc::new(checkpoints::Checkpoints::default()),
            jobs: None,
            sandbox: None,
            plan: Arc::new(plan::PlanBook::default()),
            backlog: Arc::default(),
            planning: false,
            call: None,
            allowed_as: None,
            vm_login: None,
            as_root: false,
            root_password: None,
            index: None,
            owner: Owner::default(),
            browser: Arc::default(),
            progress: None,
            diagnostics: None,
            navigator: None,
            reads: Arc::default(),
            line_edits: false,
            rules: Arc::default(),
            pages: None,
            worktrees: None,
            verify: None,
            secrets: Arc::default(),
        }
    }
}

/// A file a call would change ([`Tool::touches`]): its whole path, and what becomes of it in a few words.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Touched {
    pub path: PathBuf,
    pub what: String,
    /// Its text now and as the call would leave it, for who shows the lines that change. None: the tool does not say,
    /// or no line changes.
    pub before: Option<Arc<str>>,
    pub after: Option<Arc<str>>,
    /// Where the file moves. Of a file named twice (edited, and moved) the first of its two holds this and its texts.
    pub to: Option<PathBuf>,
}

impl Touched {
    pub fn new(path: impl Into<PathBuf>, what: impl Into<String>) -> Touched {
        Touched { path: path.into(), what: what.into(), ..Touched::default() }
    }

    /// Its text before and after, where both are known.
    pub fn texts(&self) -> Option<(&Arc<str>, &Arc<str>)> {
        self.before.as_ref().zip(self.after.as_ref())
    }
}

#[async_trait::async_trait]
pub trait Tool: Send + Sync {
    fn def(&self) -> ToolDef;
    fn kind(&self) -> Kind;
    /// What a kept rule's pattern is matched against, and the question shows: a command, a path.
    fn subject(&self, args: &Value) -> String;
    async fn run(&self, args: Value, ctx: &Context) -> Output;
    /// The files a call would change, worked out before anyone is asked, for a tool whose arguments do not name them
    /// (`code_change`), or that is to be held to the rules of the tools that write files (`notebook_edit`): each is held to the deny rules and named in the question, and [`run`](Self::run) then changes
    /// those or none. Empty: the call changes nothing, and is not asked about. None: the subject says it all.
    async fn touches(&self, _args: &Value, _ctx: &Context) -> Option<Vec<Touched>> {
        None
    }
    /// Its group, as `/tools` lists them and turns them off: Code Arena's own, or a server's.
    fn group(&self) -> String {
        "Code Arena's own".into()
    }
    /// Which of Arena's chat tools it is a function of (an assistant's tool groups name these); none for the rest.
    fn arena_tool(&self) -> Option<String> {
        None
    }
    /// Whether what it gives may hold text that strangers wrote, which it marks ([`untrusted`]): the system prompt says
    /// what the markers mean where such a tool is.
    fn outside(&self) -> bool {
        false
    }
    /// The tool as it is defined, when this one is it with the person's settings applied (Configure Tools); none
    /// for a tool as it is defined.
    fn own(&self) -> Option<Arc<dyn Tool>> {
        None
    }
    /// Why a call for `subject` is refused before anyone is asked, whatever the mode and the rules say (a skill's
    /// `allowed-tools`); none for a tool that is not narrowed.
    fn refuses(&self, _subject: &str) -> Option<String> {
        None
    }
    /// The arguments a call runs with, from the model's: the person's fixed ones and defaults put in. Asked before
    /// the question, so the person is asked about what runs.
    fn given(&self, args: Value) -> Value {
        args
    }
    /// The arguments with the places they name found in the files as they are (an edit's lines as their text), so
    /// that the hooks, the question and its diff say what will change; or why the call cannot run. Asked after
    /// [`Self::given`], again after a hook changed the call; the run finds the places again.
    fn placed(&self, args: Value, _ctx: &Context) -> Result<Value, String> {
        Ok(args)
    }
    /// This tool made of another one in place of its own, the person's settings of it kept; none for a tool that is
    /// not made of one.
    fn made_of(&self, _own: Arc<dyn Tool>) -> Option<Arc<dyn Tool>> {
        None
    }
}

/// Every built-in tool.
pub fn builtin() -> Vec<Arc<dyn Tool>> {
    let mut all: Vec<Arc<dyn Tool>> = vec![
        Arc::new(ReadFile),
        Arc::new(WriteFile),
        Arc::new(EditFile),
        Arc::new(ListDir),
        Arc::new(Glob),
        Arc::new(Grep),
        Arc::new(RunShell),
        Arc::new(CommandOutput),
        Arc::new(StopCommand),
        Arc::new(Git),
        Arc::new(plan::PlanTool),
        Arc::new(backlog::BacklogTool),
        Arc::new(code_index::tools::CodeSearch),
        Arc::new(code_index::tools::CodeSymbol),
        Arc::new(code_index::tools::CodeOutline),
    ];
    // The VM tools, only when a hypervisor is installed.
    all.extend(vm::tools());
    all
}

/// A string argument, or why not.
pub(crate) fn arg_str<'a>(args: &'a Value, name: &str) -> Result<&'a str, Output> {
    args.get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| Output::error(format!("{name} is missing: give it as a string")))
}

pub(crate) fn arg_u64(args: &Value, name: &str) -> Option<u64> {
    args.get(name).and_then(Value::as_u64)
}

pub(crate) fn arg_bool(args: &Value, name: &str) -> bool {
    args.get(name).and_then(Value::as_bool).unwrap_or(false)
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    pub fn context() -> (tempfile::TempDir, Context) {
        let dir = tempfile::tempdir().expect("temp");
        let ws = Workspace::open(dir.path(), &[]).expect("workspace");
        (dir, Context::new(Arc::new(ws), None, Duration::from_secs(30)))
    }
}
