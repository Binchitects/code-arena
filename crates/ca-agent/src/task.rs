//! The `task` tool: the model hands a piece of work to a sub-agent (one of the `agents/NAME.md` the project or the
//! person wrote, or a general one), which works in a context of its own (its instructions, model and tools) and
//! reports back; its report is the call's result. Several calls in one answer run at once (four at most). Its calls ask
//! as the session's do; it has no `task` of its own (no sub-agent of a sub-agent) and not the session's plan.
//! One is built in, `explore`: read-only, with a short prompt of its own and a short report. A sub-agent that can
//! change files works alone in its folder (the others wait), and every one is stopped at a step limit and made to
//! report what it has. One whose definition or call asks for a git worktree of its own works in that, at the same time
//! as others, and what it changed is put back at its end ([`crate::worktree`]). One whose definition names a program
//! (`app: NAME`) has its task done by that ([`outside`]).
//!
//! While it works, the crew's `watch` (when there is one, and the turn said the call's id) is told how it goes, by
//! [`SubEvent`]: `Started` once, a `Step` for each piece of its work (its thinking and words gathered, told at most
//! every [`SAY_EVERY`] and whenever a call or a step begins or ends), `Ended` once, even when its turn is dropped.

mod outside;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use ca_llm::{Gateway, Thinking, ToolDef};
use ca_tools::{Context, Kind, Output, Tool};
use serde_json::{Value, json};

use crate::context::Window;
use crate::library::{Source, WORKTREE};
use crate::policy::{Approver, Policy};
use crate::second_model::{self, Helper};
use crate::worktree::helper::{self as apart, Own};
use crate::{Agent, Call, Events, Refused, TurnError, TurnOutcome};

/// What a sub-agent starts from: the session as it is (kept up to date by the session: its model, its mode).
#[derive(Clone)]
pub struct Crew {
    pub gateway: Gateway,
    pub model: String,
    pub thinking: Thinking,
    pub ctx: Context,
    pub policy: Policy,
    pub approver: Arc<dyn Approver>,
    /// The session's system prompt: the sub-agent's starts from it.
    pub system: String,
    /// The tools a sub-agent may have (the session's, but `task` and `plan`).
    pub tools: Vec<Arc<dyn Tool>>,
    /// The session's tools listed, not sent whole (the browser's): a sub-agent loads them as the session's agent does.
    pub deferred: Vec<Arc<dyn Tool>>,
    pub sources: Vec<Source>,
    /// What `sources` held when the crew was made: the sub-agents `task` lists (no disk read per definition, which
    /// is built several times a step).
    pub library: Arc<crate::library::Library>,
    pub hooks: Arc<crate::hooks::Hooks>,
    pub window: Window,
    /// What a sub-agent's steps show the person (a line each).
    pub say: Arc<dyn Fn(String) + Send + Sync>,
    /// Who is told how each sub-agent goes (the IDE's Tasks view), when someone is.
    pub watch: Option<Watch>,
    /// The sub-agents' calls that would have asked the person and could not (nobody to answer), each once, until
    /// the run takes them ([`Crew::take_refused`]): a sub-agent's turn is not the session's, so they are kept here.
    pub refused: Arc<Mutex<Vec<Refused>>>,
    /// Team mode, when the session's message runs in it: its cap on the sub-agents the message starts (a clone
    /// counts with the session's), and the built-in `verify` listed.
    pub team: Option<crate::team::Team>,
    /// The programs a sub-agent's definition may hand its task to, as the person's settings name them.
    pub apps: crate::apps::Others,
}

impl Crew {
    /// The crew for work that is not the model's own `task` call (the person's tasks, loops, a goal's check, a
    /// review): it starts sub-agents outside the message's team-mode count, and offers no checker. Nor is it one of the
    /// model's helpers: the model it works with is not the `subagent` route's.
    pub fn without_team(mut self) -> Crew {
        self.team = None;
        self.gateway.router.set("subagent", None);
        self
    }

    /// A sub-agent's calls that could not ask, kept for the run (each once).
    pub fn keep_refused(&self, refused: &[Refused]) {
        if let Ok(mut kept) = self.refused.lock() {
            for r in refused {
                if !kept.contains(r) {
                    kept.push(r.clone());
                }
            }
        }
    }

    /// The sub-agents' calls that could not ask, since they were last taken.
    pub fn take_refused(&self) -> Vec<Refused> {
        self.refused.lock().map(|mut kept| std::mem::take(&mut *kept)).unwrap_or_default()
    }

    /// What a sub-agent's turn refused: its outcome's list, or what it noted before it failed.
    fn keep_turns_refused(&self, result: &Result<TurnOutcome, TurnError>, sub: &Agent) {
        match result {
            Ok(out) => self.keep_refused(&out.refused),
            Err(_) => self.keep_refused(&sub.refused),
        }
    }
}

/// Who is told how a sub-agent goes.
pub type Watch = Arc<dyn Fn(SubEvent) + Send + Sync>;

/// How often a sub-agent's thinking and words are told while they stream.
pub const SAY_EVERY: Duration = Duration::from_millis(300);

/// How a sub-agent goes, each told with the id of the `task` call it answers.
#[derive(Debug, Clone)]
pub enum SubEvent {
    Started(Begun),
    Step { call: String, work: Work },
    Ended { call: String, end: End },
}

/// A sub-agent as it began.
#[derive(Debug, Clone)]
pub struct Begun {
    pub call: String,
    /// Its agent's name ("sub-agent": a general one).
    pub name: String,
    pub description: String,
    /// What it was asked, whole.
    pub prompt: String,
    pub tools: Vec<String>,
    pub model: String,
    /// One of its tools changes files or runs commands.
    pub edits: bool,
    /// Its own policy, whose mode is the one it works in now (a loop's run, a plan's step: not always the session's;
    /// one forced is made stricter by the session's at once).
    pub policy: Box<crate::policy::Policy>,
    /// Asked, it stops where it is.
    pub stop: Arc<Stop>,
}

/// A piece of a sub-agent's work.
#[derive(Debug, Clone, PartialEq)]
pub enum Work {
    /// Its thinking since the last piece.
    Thinking(String),
    /// Its words since the last piece.
    Text(String),
    Notice(String),
    ToolStart {
        id: String,
        name: String,
        subject: String,
    },
    ToolEnd {
        id: String,
        ok: bool,
        text: String,
        ms: u64,
    },
    /// A step ended, its window this full.
    StepEnd {
        tokens: u64,
    },
}

/// How a sub-agent ended.
#[derive(Debug, Clone, PartialEq)]
pub struct End {
    /// "done", "failed" or "stopped".
    pub status: &'static str,
    /// Its last words (empty: it said none, or it did not finish).
    pub report: String,
    pub error: Option<String>,
}

/// A sub-agent's stop: asked once, its turn ends where it is.
#[derive(Debug, Default)]
pub struct Stop {
    asked: AtomicBool,
    notify: tokio::sync::Notify,
}

impl Stop {
    pub fn ask(&self) {
        self.asked.store(true, Ordering::SeqCst);
        self.notify.notify_one();
    }

    pub fn asked(&self) -> bool {
        self.asked.load(Ordering::SeqCst)
    }

    /// Comes back once it is asked (at once when it was).
    pub(crate) async fn wait(&self) {
        if !self.asked() {
            self.notify.notified().await;
        }
    }
}

/// The most of a call's result a step tells.
const TOLD_RESULT: usize = 2000;

/// Tells the watcher a sub-agent ended, once: when its run ends, or when it is dropped (its turn was stopped).
struct Ending {
    watch: Option<(Watch, String)>,
}

impl Ending {
    fn end(&mut self, end: End) {
        if let Some((w, call)) = self.watch.take() {
            w(SubEvent::Ended { call, end });
        }
    }
}

impl Drop for Ending {
    fn drop(&mut self) {
        self.end(End { status: "stopped", report: String::new(), error: Some("The turn was stopped.".into()) });
    }
}

/// A skill run as a sub-agent's task (`context: fork` in its front matter).
pub struct Fork<'a> {
    pub skill: &'a str,
    /// The sub-agent it runs in (none: a general one), and the model it names, which wins over the agent's.
    pub agent: Option<&'a str>,
    pub model: Option<&'a str>,
    /// Its `allowed-tools`: what it may use of the tools the sub-agent has (empty: all of them).
    pub allowed: &'a [String],
    /// What went with the person's message that asked for it: files, pages, pictures.
    pub with: crate::turn::Attached,
}

/// A sub-agent's work, as `task` or a skill asks for it.
struct Job<'a> {
    def: Option<crate::library::SubAgent>,
    name: String,
    description: String,
    prompt: String,
    model: Option<String>,
    /// The call asks for a worktree of its own; the definition may too.
    own_worktree: bool,
    skill: Option<(&'a str, &'a [String])>,
    with: crate::turn::Attached,
}

pub struct TaskTool {
    pub crew: Arc<Mutex<Option<Crew>>>,
    pub at_once: Arc<tokio::sync::Semaphore>,
    /// The prompts are the person's own words (a loop, a background task), whose `@files` are
    /// sent with them. Never for the model's own calls.
    persons_words: bool,
}

impl TaskTool {
    pub fn new(crew: Arc<Mutex<Option<Crew>>>) -> Self {
        TaskTool { crew, at_once: Arc::new(tokio::sync::Semaphore::new(4)), persons_words: false }
    }

    /// For a run whose prompt the person wrote.
    pub fn of_the_persons_words(mut self) -> Self {
        self.persons_words = true;
        self
    }

    /// The sub-agent named `n`, read as the call starts (once per call, not per definition): an agent written since
    /// the crew was made can be started.
    fn agent_named(crew: &Crew, n: &str) -> Result<crate::library::SubAgent, Output> {
        let lib = crate::library::load(&crew.sources);
        match lib.agents.iter().find(|a| a.name == n) {
            Some(a) => Ok(a.clone()),
            None if n == EXPLORE => Ok(explore_def()),
            None if n == VERIFY => Ok(built_in(VERIFY, VERIFY_DESCRIPTION)),
            None => {
                let mut names: Vec<&str> = lib.agents.iter().map(|a| a.name.as_str()).collect();
                names.insert(0, EXPLORE);
                if crew.team.is_some() {
                    names.insert(1, VERIFY);
                }
                Err(Output::error(format!(
                    "There is no sub-agent {n} (there are: {}). Leave out agent for a general one.",
                    names.join(", ")
                )))
            }
        }
    }

    /// Runs a skill as a sub-agent's task: `prompt` is its instructions, filled, and its report is the result. `None`
    /// where the session starts no sub-agents (a run without them, `task` turned off or refused by a rule): the skill is followed inline.
    pub async fn fork(&self, f: Fork<'_>, prompt: String, ctx: &Context) -> Option<Output> {
        let crew = self.crew.lock().ok().and_then(|c| c.clone())?;
        let listed = crew.tools.iter().chain(&crew.deferred).any(|t| t.def().name == "task");
        // What the person said of `task` (a rule that refuses it, a setting that has it ask) is not got round by a
        // skill: only where it would run unasked does the skill run in a sub-agent.
        let description = format!("the skill {}", f.skill);
        let subject = f.agent.map_or_else(|| description.clone(), |n| format!("{n}: {description}"));
        if !listed || crew.policy.decide("task", Kind::Read, &subject) != crate::policy::Decision::Run {
            return None;
        }
        let def = match f.agent.map(|n| Self::agent_named(&crew, n)).transpose() {
            Ok(def) => def,
            Err(o) => return Some(o),
        };
        let job = Job {
            name: def.as_ref().map_or_else(|| "sub-agent".into(), |d| d.name.clone()),
            def,
            description,
            prompt,
            model: f.model.map(str::to_string),
            own_worktree: false,
            skill: Some((f.skill, f.allowed)),
            with: f.with,
        };
        Some(self.work(crew, job, ctx).await)
    }
}

/// An agent of the crew's for work of its own: its history empty, asking as the session's does, kept nowhere.
#[allow(clippy::too_many_arguments)]
pub(crate) fn agent_of(
    crew: &Crew,
    gateway: Gateway,
    model: String,
    window: Window,
    tools: Vec<Arc<dyn Tool>>,
    deferred: Vec<Arc<dyn Tool>>,
    ctx: Context,
    system: String,
) -> Agent {
    Agent {
        gateway,
        model,
        thinking: crew.thinking.clone(),
        max_tokens: None,
        tools,
        deferred,
        joins: None,
        ctx,
        policy: crew.policy.clone(),
        approver: crew.approver.clone(),
        step_budget: None,
        goal_left: None,
        persist: Some(false),
        system,
        history: vec![],
        call_ids: Default::default(),
        recorder: None,
        inbox: None,
        window,
        aside: None,
        notes: vec![],
        opening: vec![],
        plain_summary: None,
        skill_record: None,
        streamed: Default::default(),
        tags: vec![],
        skip: Arc::default(),
        second_reading: false,
        nothing_older_said: false,
        repo_key: None,
        hooks: crew.hooks.clone(),
        attached: Default::default(),
        by_itself: false,
        persons_part: None,
        prompt_checked: None,
        persons_words: false,
        // It calls its tools one by one: run_code is the session's.
        tool_mode: crate::code_mode::ToolMode::Direct,
        kernel: None,
        safe_code: Default::default(),
        refused: vec![],
        first_task: None,
        team: None,
        critic: None,
        apps: Default::default(),
    }
}

/// A tool of a forked skill whose `allowed-tools` names it with a pattern (`run_shell(git log*)`): what does not
/// match is refused before anyone is asked. What matches asks as it always did: a skill gives no permission.
struct Narrowed {
    tool: Arc<dyn Tool>,
    /// Passes a call its rules allow, and nothing else.
    gate: Policy,
    why: String,
}

#[async_trait::async_trait]
impl Tool for Narrowed {
    fn def(&self) -> ToolDef {
        self.tool.def()
    }
    fn kind(&self) -> Kind {
        self.tool.kind()
    }
    fn subject(&self, args: &Value) -> String {
        self.tool.subject(args)
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        self.tool.run(args, ctx).await
    }
    async fn touches(&self, args: &Value, ctx: &Context) -> Option<Vec<ca_tools::Touched>> {
        self.tool.touches(args, ctx).await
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
    fn placed(&self, args: Value, ctx: &Context) -> Result<Value, String> {
        self.tool.placed(args, ctx)
    }
    fn refuses(&self, subject: &str) -> Option<String> {
        // A `*` spans folders, so a path that climbs could match by its start and lead anywhere.
        let climbs =
            !matches!(self.tool.def().name.as_str(), "run_shell" | ca_tools::profile::NAME | ca_tools::web::NAME)
                && subject.split(['/', '\\']).any(|part| part == "..");
        // Asked as of a command, since the gate lets every read pass.
        let passes =
            !climbs && self.gate.decide(&self.tool.def().name, Kind::Shell, subject) == crate::policy::Decision::Run;
        (!passes).then(|| self.why.clone())
    }
}

/// `list` with only the tools `allowed` names, each held to its patterns where it has some. Never one more than
/// `list` has.
fn narrowed(list: Vec<Arc<dyn Tool>>, skill: &str, allowed: &[String]) -> Vec<Arc<dyn Tool>> {
    let readable: Vec<&String> = allowed.iter().filter(|a| crate::policy::Rule::parse(a).is_some()).collect();
    list.into_iter()
        .filter_map(|tool| {
            let name = tool.def().name;
            let own: Vec<&String> = readable
                .iter()
                .copied()
                .filter(|a| {
                    let named = a.split('(').next().unwrap_or(a).trim().to_string();
                    crate::policy::tool_listed(&[named], &name)
                })
                .collect();
            if own.is_empty() {
                return None;
            }
            if own.iter().any(|a| !a.contains('(')) {
                return Some(tool);
            }
            let mut rules = crate::policy::Rules::default();
            for a in &own {
                rules.allow(a);
            }
            let said: Vec<&str> = own.iter().map(|a| a.as_str()).collect();
            Some(Arc::new(Narrowed {
                tool,
                gate: Policy::new(crate::policy::Mode::Ask, rules),
                why: format!("the skill {skill} allows only {} of it", said.join(", ")),
            }) as Arc<dyn Tool>)
        })
        .collect()
}

/// A sub-agent's steps, shown to the person as lines of their own and told to the watcher.
pub(crate) struct Steps {
    name: String,
    say: Arc<dyn Fn(String) + Send + Sync>,
    watch: Option<(Watch, String)>,
    thinking: String,
    text: String,
    told: Instant,
    tokens: u64,
    /// The files its calls wrote, for a turn that fails and is taken over: its outcome says none.
    wrote: Vec<std::path::PathBuf>,
}

impl Steps {
    pub(crate) fn new(name: &str, say: Arc<dyn Fn(String) + Send + Sync>, watch: Option<(Watch, String)>) -> Steps {
        Steps {
            name: name.to_string(),
            say,
            watch,
            thinking: String::new(),
            text: String::new(),
            told: Instant::now(),
            tokens: 0,
            wrote: vec![],
        }
    }

    fn tell(&self, work: Work) {
        if let Some((w, call)) = &self.watch {
            w(SubEvent::Step { call: call.clone(), work });
        }
    }

    /// What it thought and said since the last piece, told.
    fn flush(&mut self) {
        self.told = Instant::now();
        if !self.thinking.is_empty() {
            let t = std::mem::take(&mut self.thinking);
            self.tell(Work::Thinking(t));
        }
        if !self.text.is_empty() {
            let t = std::mem::take(&mut self.text);
            self.tell(Work::Text(t));
        }
    }

    fn streamed(&mut self) {
        if self.told.elapsed() >= SAY_EVERY {
            self.flush();
        }
    }
}

impl Events for Steps {
    fn text(&mut self, delta: &str) {
        if self.watch.is_some() {
            if !self.thinking.is_empty() {
                self.flush();
            }
            self.text.push_str(delta);
            self.streamed();
        }
    }
    fn reasoning(&mut self, delta: &str) {
        if self.watch.is_some() {
            if !self.text.is_empty() {
                self.flush();
            }
            self.thinking.push_str(delta);
            self.streamed();
        }
    }
    fn notice(&mut self, t: &str) {
        (self.say)(format!("  ↳ {}: {t}", self.name));
        self.flush();
        self.tell(Work::Notice(t.to_string()));
    }
    fn tool_start(&mut self, call: &Call<'_>) {
        self.flush();
        self.tell(Work::ToolStart { id: call.id.into(), name: call.name.into(), subject: call.subject.into() });
    }
    fn tool_end(&mut self, call: &Call<'_>, o: &Output, took: Duration) {
        for w in &o.wrote {
            if !self.wrote.contains(w) {
                self.wrote.push(w.clone());
            }
        }
        let s: String = call.subject.lines().next().unwrap_or("").chars().take(80).collect();
        (self.say)(format!("  ↳ {}: ● {} {s}{}", self.name, call.name, if o.is_error { " (failed)" } else { "" }));
        self.flush();
        let text = told(&o.text);
        self.tell(Work::ToolEnd { id: call.id.into(), ok: !o.is_error, text, ms: took.as_millis() as u64 });
    }
    fn tool_not_run(&mut self, call: &Call<'_>, why: &str, _denied: bool) {
        self.flush();
        self.tell(Work::ToolStart { id: call.id.into(), name: call.name.into(), subject: call.subject.into() });
        self.tell(Work::ToolEnd { id: call.id.into(), ok: false, text: told(why), ms: 0 });
    }
    fn step_window(&mut self, used: u64, _size: u64, _compact_at: Option<u64>) {
        self.tokens = used;
    }
    fn step_end(&mut self) {
        self.flush();
        self.tell(Work::StepEnd { tokens: self.tokens });
    }
}

/// A result as a step tells it: its start.
fn told(text: &str) -> String {
    match text.char_indices().nth(TOLD_RESULT) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_string(),
    }
}

/// The steps a sub-agent may take before it is made to report (an explorer's are fewer).
pub const SUB_STEPS: usize = 40;
pub const EXPLORE_STEPS: usize = 25;

/// The name of the built-in sub-agent that only reads.
pub const EXPLORE: &str = "explore";

/// What a sub-agent says it is, as the label of the definitions that ship with the program.
const BUILT_IN: &str = "built in";

const EXPLORE_DESCRIPTION: &str = "reads only, short report";

/// The name of the built-in sub-agent that checks a result (team mode's): read-only, it tries to find what is wrong.
pub const VERIFY: &str = "verify";

const VERIFY_DESCRIPTION: &str = "reads only, tries to find what is wrong with a result";

/// A built-in sub-agent: no file to write, no tools to name (it has the read ones, whatever they are).
fn built_in(name: &str, description: &str) -> crate::library::SubAgent {
    crate::library::SubAgent {
        name: name.into(),
        description: description.into(),
        tools: vec![],
        model: None,
        own_worktree: false,
        app: None,
        minutes: None,
        instructions: String::new(),
        path: PathBuf::new(),
        source: BUILT_IN.into(),
    }
}

/// The built-in explorer.
fn explore_def() -> crate::library::SubAgent {
    built_in(EXPLORE, EXPLORE_DESCRIPTION)
}

/// The checker's whole system prompt: a fresh reading, not the session's.
fn verify_system(root: &std::path::Path) -> String {
    format!(
        "You are a read-only checker for a coding agent. You are given what was asked and what was done; your job is to find what is wrong with it, not to praise it. Read the changed files and what they touch (read_file, grep, glob); you cannot edit files or run commands. Look for: what was asked and not done, wrong logic, cases not handled, broken callers, missing or weak tests, and claims the work does not back. Report in under 300 words: each problem with path:line and why it is one, most serious first; then what you checked and found sound. If you find nothing wrong, say so plainly and say what you checked. Your report is all the caller sees.\n\nWorking folder: {}",
        root.display()
    )
}

/// The explorer's whole system prompt: it does not start from the session's.
fn explore_system(root: &std::path::Path) -> String {
    format!(
        "You are a read-only explorer for a coding agent. Search and read the working folder to answer the question you are given; you cannot edit files or run commands. Start wide (glob, grep, list_dir, code search), then read only the parts that matter (read_file with a line range). Stop as soon as you can answer. Report in under 300 words: the answer, files read as path:line, open questions. Your report is all the caller sees.\n\nWorking folder: {}",
        root.display()
    )
}

/// One lock per folder, process-wide: the sub-agents that may change it work one at a time.
pub(crate) fn folder_lock(root: PathBuf) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let mut all = LOCKS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    all.entry(root).or_default().clone()
}

/// The calls that hand work to sub-agents. They ask nothing of their own, as a call that reads, and what they wrote is
/// the turn's all the same.
pub(crate) const HANDS_ON: [&str; 2] = ["task", "run_steps"];

const SUB_TOOLS_LEFT_OUT: &[&str] = &[
    "task",
    "plan",
    "run_steps",
    "goal_check",
    // It puts back files as they were at the session's last passing check, which may take the session's own later
    // edits, and those of other sub-agents, away.
    "restore_passing",
    // The person is asked by the session's agent alone.
    crate::ask_person::NAME,
    crate::code_mode::RUN_CODE,
];

/// The tools of a list a sub-agent is given (sent whole, or listed for it to load): the crew's, but those only the
/// session's agent has, and only those its definition names when it names some.
pub(crate) fn sub_tools(list: &[Arc<dyn Tool>], def: Option<&crate::library::SubAgent>) -> Vec<Arc<dyn Tool>> {
    let reads_only = def.is_some_and(|d| is_explore(d) || is_verify(d));
    list.iter()
        .filter(|t| !SUB_TOOLS_LEFT_OUT.contains(&t.def().name.as_str()))
        .filter(|t| !reads_only || (t.kind() == Kind::Read && t.def().name != ca_tools::backlog::NAME))
        .filter(|t| def.is_none_or(|d| d.tools.is_empty() || d.tools.iter().any(|n| *n == t.def().name)))
        .cloned()
        .collect()
}

/// The built-in explorer (not a definition of the person's that has its name).
fn is_explore(d: &crate::library::SubAgent) -> bool {
    d.name == EXPLORE && d.source == BUILT_IN
}

/// The built-in checker (not a definition of the person's that has its name).
fn is_verify(d: &crate::library::SubAgent) -> bool {
    d.name == VERIFY && d.source == BUILT_IN
}

#[async_trait::async_trait]
impl Tool for TaskTool {
    fn def(&self) -> ToolDef {
        let (lib, team) =
            self.crew.lock().ok().and_then(|c| c.as_ref().map(|c| (c.library.clone(), c.team.is_some()))).unzip();
        let mut agents: Vec<String> = lib
            .map(|l| l.agents.iter().map(|a| format!("{}: {}", a.name, a.description)).collect())
            .unwrap_or_default();
        // The checker is listed in team mode alone: the tool reads as it did for a session without it.
        if team == Some(true) && !agents.iter().any(|a| a.starts_with("verify: ")) {
            agents.insert(0, format!("{VERIFY}: {VERIFY_DESCRIPTION}"));
        }
        if !agents.iter().any(|a| a.starts_with("explore: ")) {
            agents.insert(0, format!("{EXPLORE}: {EXPLORE_DESCRIPTION}"));
        }
        let mut parameters = json!({"type": "object", "properties": {
            "description": {"type": "string", "description": "What it does, in a few words (shown to the person)."},
            "prompt": {"type": "string", "description": "The task, whole: what to do, where, and what to report."},
            "agent": {"type": "string", "description": "Which sub-agent (leave out for a general one)."}
        }, "required": ["description", "prompt"]});
        // Told where it can be had, and not to a small window, which has no room for several changes at once.
        let offered = self.crew.lock().ok().is_none_or(|c| {
            c.as_ref()
                .is_none_or(|c| c.window.size >= crate::instructions::SMALL_WINDOW && c.ctx.workspace.in_repository())
        });
        if offered {
            parameters["properties"]["isolation"] = json!({"type": "string", "enum": [WORKTREE], "description": "It edits a git copy, put back at the end: for several that change files at once."});
        }
        ToolDef {
            name: "task".into(),
            description: format!(
                "Hands a piece of work to a sub-agent, which works in a context of its own and reports back: to search or read widely without filling your window, to review, or to do independent parts at once (several task calls in one answer run together). Give it all it needs in prompt: it does not see this conversation. Its report is what it says at the end.{}",
                if agents.is_empty() {
                    String::new()
                } else {
                    format!(" Agents (none: a general one): {}.", agents.join("; "))
                }
            ),
            parameters,
        }
    }
    fn kind(&self) -> Kind {
        // Handing it on changes nothing: the sub-agent's own calls ask as the session's do.
        Kind::Read
    }
    fn subject(&self, a: &Value) -> String {
        let d = a.get("description").and_then(Value::as_str).unwrap_or_default();
        match a.get("agent").and_then(Value::as_str) {
            Some(n) => format!("{n}: {d}"),
            None => d.to_string(),
        }
    }
    /// A sub-agent's own words are the session's; those of another program are marked, where a definition names one.
    fn outside(&self) -> bool {
        self.crew
            .lock()
            .ok()
            .is_some_and(|c| c.as_ref().is_some_and(|c| c.library.agents.iter().any(|a| a.app.is_some())))
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let Some(crew) = self.crew.lock().ok().and_then(|c| c.clone()) else {
            return Output::error("Sub-agents are not set up in this run.");
        };
        let prompt = args.get("prompt").and_then(Value::as_str).unwrap_or_default().trim().to_string();
        let description = args.get("description").and_then(Value::as_str).unwrap_or("a task").to_string();
        if prompt.is_empty() {
            return Output::error("Give the sub-agent its task in prompt: it does not see this conversation.");
        }
        let named = args.get("agent").and_then(Value::as_str).filter(|n| !n.is_empty());
        let def = match named.map(|n| Self::agent_named(&crew, n)).transpose() {
            Ok(def) => def,
            Err(o) => return o,
        };
        let name = def.as_ref().map(|d| d.name.clone()).unwrap_or_else(|| "sub-agent".into());
        let own_worktree = args.get("isolation").and_then(Value::as_str) == Some(WORKTREE);
        let job =
            Job { def, name, description, prompt, model: None, own_worktree, skill: None, with: Default::default() };
        self.work(crew, job, ctx).await
    }
}

impl TaskTool {
    /// Runs one sub-agent to its report.
    async fn work(&self, crew: Crew, job: Job<'_>, ctx: &Context) -> Output {
        if let Some(app) = job.def.as_ref().and_then(|d| d.app.clone()) {
            return outside::work(self, crew, job, &app, ctx).await;
        }
        let answers = ctx_call(ctx);
        let Job { def, name, description, mut prompt, model, own_worktree, skill, mut with } = job;
        let (mut tools, mut deferred) = (sub_tools(&crew.tools, def.as_ref()), sub_tools(&crew.deferred, def.as_ref()));
        if let Some((skill, allowed)) = skill.filter(|(_, a)| !a.is_empty()) {
            (tools, deferred) = (narrowed(tools, skill, allowed), narrowed(deferred, skill, allowed));
            if tools.is_empty() && deferred.is_empty() {
                return Output::error(format!(
                    "The skill {skill} did not run: none of its allowed-tools ({}) is one {name} has. Tell the person.",
                    allowed.join(", ")
                ));
            }
        }
        let explorer = def.as_ref().is_some_and(is_explore);
        let checker = def.as_ref().is_some_and(is_verify);
        let own_worktree = own_worktree || def.as_ref().is_some_and(|d| d.own_worktree);
        let review = crew.gateway.agent.as_deref() == Some(crate::reviewer::AGENT);
        let model_of = |m: Option<String>| m.filter(|m| !m.is_empty() && m != "inherit");
        let named = model_of(model).or_else(|| model_of(def.as_ref().and_then(|d| d.model.clone())));
        // Its kind of request, for a route of its own: a model its definition names wins over one.
        let kinds: &[&str] = match (&named, review, checker) {
            (Some(_), ..) => &[],
            (_, true, _) => &["review"],
            (_, _, true) => &["review", "subagent"],
            _ => &["subagent"],
        };
        let mut helper = second_model::helper(&crew, kinds);
        if let Some(named) = named.as_ref().filter(|n| **n != crew.model) {
            helper.window = second_model::window_of(&helper.gateway, &crew, named);
            helper.model.clone_from(named);
            // As with a route's: the session's model is there to go on with, so no outage of this one is waited through.
            helper.second = true;
            helper.gateway.outage_wait = Duration::ZERO;
        }
        // What the task holds was sized for the session's window (a message's files): it is not cut for a smaller one. A
        // review's is.
        let chars = prompt.len() + with.section.len();
        if helper.second && !review && second_model::too_long(&crew, &helper.window, chars) {
            (crew.say)(format!("  ↳ {name}: the task is too long for {}: {} does it.", helper.model, crew.model));
            helper = second_model::helper(&crew, &[]);
        }
        let Helper { mut gateway, model, window, second } = helper;
        second_model::hold_back(&mut tools, &mut deferred, &window, &crew.window);
        let edits = tools.iter().chain(deferred.iter()).any(|t| t.kind() != Kind::Read);
        // Team mode starts no more than its cap for the message.
        if let Some(team) = &crew.team
            && !team.take()
        {
            return Output::error(team.full());
        }
        let mut system = if explorer {
            explore_system(crew.ctx.workspace.root())
        } else if checker {
            verify_system(crew.ctx.workspace.root())
        } else {
            format!(
                "{}\n\n# You are a sub-agent\n\nThe session's agent handed you one task; you work on it in a context of your own and report back. Do the task, then end with your report: what you found or did, with paths and lines, and what is left. Your report is all the session's agent sees of your work.{}",
                crew.system,
                def.as_ref()
                    .map(|d| format!("\n\n# Your instructions ({})\n\n{}", d.name, d.instructions))
                    .unwrap_or_default()
            )
        };
        // The session's prompt says what the markers mean; the explorer's and the checker's own do not yet.
        if tools.iter().chain(&deferred).any(|t| t.outside()) {
            crate::instructions::keep_outside_line(&mut system, true);
        }
        let step_limit = if explorer || checker { EXPLORE_STEPS } else { SUB_STEPS };
        let owner = ctx.owner.within();
        let mut ctx = crew.ctx.clone();
        // Its own plan: never the session's.
        ctx.plan = Arc::new(ca_tools::plan::PlanBook::default());
        // Whose work it is: the calling turn's, or the work apart that started it (not the crew's, read before).
        ctx.owner = owner.clone();
        // The usage log's name for it: its sort, this process's mark and a number, never the name the person gave an
        // agent. A session resumed appends to the same log, so the number alone would name two sub-agents the same.
        let kind = gateway.agent.take().unwrap_or_else(|| {
            match (explorer, checker) {
                (true, _) => "explore",
                (_, true) => "verify",
                _ => "sub",
            }
            .into()
        });
        static NUMBER: AtomicU32 = AtomicU32::new(1);
        static RUN: LazyLock<u32> = LazyLock::new(|| {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos());
            (now.unwrap_or(0) as u32 ^ std::process::id()) & 0xff_ffff
        });
        gateway.agent = Some(format!("{kind}-{:06x}-{}", *RUN, NUMBER.fetch_add(1, Ordering::Relaxed)));
        // A model its definition names wins over a route's for its steps.
        if named.is_some() {
            gateway.router.keep_model(&["turn", "followup"]);
        }
        // The skill's model may be another than the one the message was made for: its list's word is enough then, as the
        // session's own can look.
        let sees = gateway.sees_pictures(&model);
        if !with.images.is_empty() && if model == crew.model { !sees.sent() } else { sees.says_no() } {
            with.images.clear();
            with.section = with.section.replace(crate::pictures::SHOWN, crate::pictures::UNSEEN);
        }
        let mut sub = agent_of(&crew, gateway, model, window, tools, deferred, ctx, system);
        // A sub-agent runs until it reports, or is stopped (its own Stop, or the turn that called it), or has
        // taken its steps: then it is made to report.
        sub.step_budget = Some(step_limit);
        sub.attached = with;
        sub.persons_words = self.persons_words;
        (crew.say)(format!("  ↳ {name} starts: {description}"));
        let watch = crew.watch.clone().zip(answers);
        let stop = Arc::new(Stop::default());
        if let Some((w, call)) = &watch {
            // The model its first step is asked of, a route's included.
            let mut first = ca_llm::Request { model: sub.model.clone(), what: Some("turn"), ..Default::default() };
            sub.gateway.router.resolve(&mut first);
            w(SubEvent::Started(Begun {
                call: call.clone(),
                name: name.clone(),
                description: description.clone(),
                prompt: prompt.clone(),
                tools: sub.tools.iter().map(|t| t.def().name).collect(),
                model: first.model,
                edits,
                policy: Box::new(sub.policy.clone()),
                stop: stop.clone(),
            }));
        }
        let mut ending = Ending { watch: watch.clone() };
        let mut events = Steps::new(&name, crew.say.clone(), watch);
        // A worktree of its own, where it was asked for and something may be changed: made before it takes a place.
        let (mut own, mut no_worktree) = (None, None);
        if own_worktree && edits && sub.policy.mode() != crate::policy::Mode::Plan {
            let made = tokio::select! {
                m = apart::begin(&crew, &description, &stop) => m,
                _ = stop.wait() => return stopped(&name, &mut events, &mut ending),
            };
            match made.and_then(|o: Own| o.move_in(&mut sub, &mut prompt, &crew).map(|()| o)) {
                Ok(o) => {
                    events.notice(&format!("works in a worktree of its own: {}", o.top().display()));
                    own = Some(o);
                }
                Err(why) => {
                    events.notice(&format!("no worktree: {why}. It works in the folder, alone."));
                    no_worktree = Some(why);
                }
            }
        }
        let alone_in_folder = edits && own.is_none();
        // Those that may change the folder go one at a time, and four at most run at once; a waiting one holds a
        // place only once it has the folder, and it may be stopped while it waits.
        let places = tokio::select! {
            got = async {
                let alone = match alone_in_folder {
                    true => Some(folder_lock(crew.ctx.workspace.root().to_path_buf()).lock_owned().await),
                    false => None,
                };
                (alone, self.at_once.clone().acquire_owned().await)
            } => got,
            _ = stop.wait() => return given_up(own, stopped(&name, &mut events, &mut ending)).await,
        };
        let (_alone, Ok(slot)) = places else {
            return Output::error("No sub-agent may start now.");
        };
        let mut result = tokio::select! {
            r = sub.turn(&prompt, &mut events) => r,
            _ = stop.wait() => {
                crew.keep_refused(&sub.refused);
                return given_up(own, stopped(&name, &mut events, &mut ending)).await;
            }
        };
        // Kept now: a second turn starts its list anew.
        crew.keep_turns_refused(&result, &sub);
        // A model of its own that cannot answer (away, refused, gone) does not end the work: the session's takes it over
        // where it stands. A review starts its pass again instead, cut anew to the session's window.
        if let Err(TurnError::Llm(e)) = &result
            && second
            && !review
            // Past a limit in money the session's own model may not be asked either.
            && !matches!(e, ca_llm::LlmError::Cost(_))
        {
            events.notice(&format!("{} could not go on ({e}): {} takes over.", sub.model, crew.model));
            // One with no price under a limit in money did answer: it is asked again once the limit is gone.
            if !matches!(e, ca_llm::LlmError::Unpriced(_)) {
                sub.gateway.rest(&sub.model);
            }
            let mut gateway = crew.gateway.clone();
            gateway.router.for_helper(None);
            gateway.agent = sub.gateway.agent.take();
            sub.gateway = gateway;
            sub.model.clone_from(&crew.model);
            sub.window = crew.window.clone();
            let note = second_model::taken_over(&prompt, sub.context_used() > sub.window.threshold());
            result = tokio::select! {
                r = sub.turn(&note, &mut events) => r,
                _ = stop.wait() => {
                    crew.keep_refused(&sub.refused);
                    return given_up(own, stopped(&name, &mut events, &mut ending)).await;
                }
            };
            crew.keep_turns_refused(&result, &sub);
            if let Ok(out) = &mut result {
                out.wrote.clone_from(&events.wrote);
            }
        }
        let mut limited = false;
        // Its steps are used: it is made to say what it has, and that is its report.
        if matches!(&result, Ok(o) if o.budget_spent) {
            limited = true;
            if !wrap_up(&mut sub, &mut result, &mut events, &stop).await {
                crew.keep_refused(&sub.refused);
                return given_up(own, stopped(&name, &mut events, &mut ending)).await;
            }
            crew.keep_turns_refused(&result, &sub);
        }
        // A SubagentStop hook may send it on, once (not one made to wrap up: it has no tools left).
        if let Ok(out) = &result
            && !limited
            && crew.hooks.has("SubagentStop")
        {
            let said = crew
                .hooks
                .run("SubagentStop", &name, json!({"agent": name, "description": description, "report": out.answer}))
                .await;
            if let Some(why) = said.block {
                (crew.say)(format!("  ↳ {name}: a SubagentStop hook sends it on: {why}"));
                let before = out.clone();
                let again = format!("(Code Arena: a hook of the person's says the task is not done: {why})");
                result = tokio::select! {
                    r = sub.turn(&again, &mut events) => r,
                    _ = stop.wait() => {
                        crew.keep_refused(&sub.refused);
                        return given_up(own, stopped(&name, &mut events, &mut ending)).await;
                    }
                };
                crew.keep_turns_refused(&result, &sub);
                if let Ok(o) = &mut result {
                    o.steps += before.steps;
                    o.usage.add(before.usage);
                }
                if matches!(&result, Ok(o) if o.budget_spent) {
                    limited = true;
                    if !wrap_up(&mut sub, &mut result, &mut events, &stop).await {
                        crew.keep_refused(&sub.refused);
                        return given_up(own, stopped(&name, &mut events, &mut ending)).await;
                    }
                    crew.keep_turns_refused(&result, &sub);
                }
            }
        }
        // Cut short by the cost limit: what it had said so far is no report.
        if let Ok(TurnOutcome { cost_limit: Some(why), .. }) = &result {
            result = Err(TurnError::Llm(ca_llm::LlmError::Cost(why.clone())));
        }
        events.flush();
        // Its place is another's now: what is left waits for the folder, whose holder may wait for a place.
        drop(slot);
        let root = crew.ctx.workspace.root();
        let mut back = None;
        if result.is_ok()
            && let Some(own) = own.take()
        {
            let top = own.top();
            let ended = own.put_back(&crew, &owner, &stop).await;
            if let Ok(out) = result.as_mut()
                && !ended.kept
            {
                out.answer = apart::as_the_folders(&out.answer, &top, root);
            }
            events.notice(&ended.said);
            back = Some(ended);
        }
        let not_back = back.as_ref().filter(|b| b.kept).map(|b| b.said.clone());
        match &result {
            Ok(out) if not_back.is_some() => {
                ending.end(End { status: "done", report: out.answer.trim().to_string(), error: not_back.clone() });
            }
            Ok(out) => ending.end(End { status: "done", report: out.answer.trim().to_string(), error: None }),
            Err(e) => ending.end(End { status: "failed", report: String::new(), error: Some(e.to_string()) }),
        }
        match result {
            Ok(out) => {
                (crew.say)(format!("  ↳ {name} is done ({} steps)", out.steps));
                let mut o = Output::ok(format!(
                    "{name} reports ({description}, {} steps{}):\n{}",
                    out.steps,
                    if limited {
                        format!("; it was stopped at its limit of {step_limit} steps and asked to report")
                    } else {
                        String::new()
                    },
                    if out.answer.trim().is_empty() { "(it said nothing at the end)".to_string() } else { out.answer }
                ));
                o.wrote = out.wrote;
                match back {
                    // First, so that a report of work done is not taken for a change that is there.
                    Some(b) if b.kept => {
                        o.text = format!("{}\n\n{}", b.said, o.text);
                        (o.is_error, o.wrote) = (true, vec![]);
                    }
                    Some(b) => {
                        o.text = format!("{}\n\n{}", o.text, b.said);
                        o.wrote = b.wrote;
                    }
                    None => {}
                }
                if let Some(why) = no_worktree {
                    o.text.push_str(&format!("\n\n(No worktree: {why}. It worked in the folder itself, alone.)"));
                }
                o
            }
            Err(e) => given_up(own, Output::error(format!("{name} could not finish: {e}"))).await,
        }
    }
}

/// What a sub-agent that did not finish leaves: a worktree with something changed in it is kept, and said.
async fn given_up(own: Option<Own>, mut o: Output) -> Output {
    if let Some(own) = own
        && let Some(said) = own.leave("its sub-agent did not finish").await
    {
        o.text = format!("{} What it changed is not in the folder. {said}", o.text);
    }
    o
}

/// The last note a sub-agent that used its steps is given.
const LAST_STEP: &str =
    "(Code Arena: this is your last step, and you have no tools now: say what is done and what is left.)";

/// A sub-agent that used its steps takes one more turn with no tools, and what it says is its report. `false` when it
/// was stopped meanwhile. The turn that ended on the steps is kept in `result` as far as its work goes.
async fn wrap_up(
    sub: &mut Agent,
    result: &mut Result<TurnOutcome, TurnError>,
    events: &mut Steps,
    stop: &Stop,
) -> bool {
    let Ok(before) = std::mem::replace(result, Ok(TurnOutcome::default())) else {
        return true;
    };
    sub.tools.clear();
    sub.deferred.clear();
    // Two steps at most, should it call what it no longer has.
    sub.step_budget = Some(2);
    let last = tokio::select! {
        r = sub.turn(LAST_STEP, events) => r,
        _ = stop.wait() => return false,
    };
    *result = last.map(|mut o| {
        o.steps += before.steps;
        o.tool_calls += before.tool_calls;
        o.usage.add(before.usage);
        o.wrote.extend(before.wrote);
        o
    });
    true
}

/// The call a run answers, as the turn said it.
fn ctx_call(ctx: &Context) -> Option<String> {
    ctx.call.clone().filter(|c| !c.is_empty())
}

/// A sub-agent the person stopped: what it did so far is told, and the model hears it was stopped.
fn stopped(name: &str, events: &mut Steps, ending: &mut Ending) -> Output {
    events.flush();
    ending.end(End { status: "stopped", report: String::new(), error: Some("Stopped by you.".into()) });
    Output::error(format!("The person stopped {name} before it reported."))
}

#[cfg(test)]
mod tests {
    use super::*;

    type Heard = Arc<Mutex<Vec<SubEvent>>>;

    fn heard() -> (Watch, Heard) {
        let all: Heard = Arc::default();
        let kept = all.clone();
        (Arc::new(move |e| kept.lock().expect("held").push(e)), all)
    }

    fn steps(watch: Watch) -> Steps {
        Steps {
            name: "sub-agent".into(),
            say: Arc::new(|_| {}),
            watch: Some((watch, "c1".into())),
            thinking: String::new(),
            text: String::new(),
            told: Instant::now(),
            tokens: 0,
            wrote: vec![],
        }
    }

    fn work(all: &Heard) -> Vec<Work> {
        let all = all.lock().expect("held");
        all.iter()
            .filter_map(|e| match e {
                SubEvent::Step { work, .. } => Some(work.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn words_are_gathered_and_told_when_a_call_or_a_step_begins() {
        let (w, all) = heard();
        let mut s = steps(w);
        s.reasoning("Let ");
        s.reasoning("me see.");
        s.text("Reading");
        let args = Value::Null;
        s.tool_start(&Call { id: "r1", name: "read_file", subject: "a.rs", arguments: &args });
        s.step_window(900, 32_000, None);
        s.step_end();
        assert_eq!(
            work(&all),
            [
                Work::Thinking("Let me see.".into()),
                Work::Text("Reading".into()),
                Work::ToolStart { id: "r1".into(), name: "read_file".into(), subject: "a.rs".into() },
                Work::StepEnd { tokens: 900 },
            ]
        );
    }

    #[test]
    fn an_ending_is_told_once_and_a_dropped_one_as_stopped() {
        let (w, all) = heard();
        let mut e = Ending { watch: Some((w.clone(), "c1".into())) };
        e.end(End { status: "done", report: "ok".into(), error: None });
        drop(e);
        drop(Ending { watch: Some((w, "c2".into())) });
        let all = all.lock().expect("held");
        let ends: Vec<(&str, &str)> = all
            .iter()
            .filter_map(|e| match e {
                SubEvent::Ended { call, end } => Some((call.as_str(), end.status)),
                _ => None,
            })
            .collect();
        assert_eq!(ends, [("c1", "done"), ("c2", "stopped")]);
    }

    #[tokio::test]
    async fn team_mode_lists_the_checker_and_starts_no_more_sub_agents_than_its_cap() {
        let d = tempfile::tempdir().expect("temp");
        let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("ws");
        let ctx = Context::new(Arc::new(ws), None, Duration::from_secs(30));
        let crew = |team: Option<crate::team::Team>| Crew {
            gateway: Gateway::new("http://127.0.0.1:9", ca_core::Secret::new("sk-test"), None).expect("gateway"),
            model: "m".into(),
            thinking: Thinking::Default,
            ctx: ctx.clone(),
            policy: Policy::new(crate::Mode::Ask, crate::Rules::default()),
            approver: Arc::new(crate::NoAsking),
            system: "sys".into(),
            tools: vec![],
            deferred: vec![],
            library: Arc::default(),
            sources: vec![],
            hooks: Arc::default(),
            window: Window::default(),
            say: Arc::new(|_| {}),
            watch: None,
            refused: Arc::default(),
            team,
            apps: Default::default(),
        };
        let plain = TaskTool::new(Arc::new(Mutex::new(Some(crew(None)))));
        assert!(!plain.def().description.contains("verify"), "{}", plain.def().description);
        let team = crate::team::Team::new(None, 1);
        let tool = TaskTool::new(Arc::new(Mutex::new(Some(crew(Some(team.clone()))))));
        assert!(
            tool.def().description.ends_with(
                " Agents (none: a general one): explore: reads only, short report; verify: reads only, tries to find what is wrong with a result."
            ),
            "{}",
            tool.def().description
        );
        assert!(team.take(), "the message's one sub-agent");
        let out = tool.run(json!({"description": "d", "prompt": "check it", "agent": "verify"}), &ctx).await;
        assert!(out.is_error && out.text.contains("start 1 sub-agents"), "{}", out.text);
        // Work that is not the model's own call (the person's task, a loop, a goal's check) is not counted.
        let own = crew(Some(team.clone())).without_team();
        assert!(own.team.is_none());
        assert!(!TaskTool::new(Arc::new(Mutex::new(Some(own)))).def().description.contains("verify"));
    }

    #[test]
    fn the_task_tool_lists_the_sub_agents_the_crew_read_without_reading_them_again() {
        let d = tempfile::tempdir().expect("temp");
        let src = d.path().join("src");
        std::fs::create_dir_all(src.join("agents")).expect("mkdir");
        std::fs::write(src.join("agents/reviewer.md"), "---\ndescription: Reviews a change\n---\nReview it.")
            .expect("write");
        let sources = vec![Source { label: "yours".into(), dir: src.clone() }];
        let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("ws");
        let crew = Crew {
            gateway: Gateway::new("http://127.0.0.1:9", ca_core::Secret::new("sk-test"), None).expect("gateway"),
            model: "m".into(),
            thinking: Thinking::Default,
            ctx: Context::new(Arc::new(ws), None, Duration::from_secs(30)),
            policy: Policy::new(crate::Mode::Ask, crate::Rules::default()),
            approver: Arc::new(crate::NoAsking),
            system: "sys".into(),
            tools: vec![],
            deferred: vec![],
            library: Arc::new(crate::library::load(&sources)),
            sources,
            hooks: Arc::default(),
            window: Window::default(),
            say: Arc::new(|_| {}),
            watch: None,
            refused: Arc::default(),
            team: None,
            apps: Default::default(),
        };
        // The files go: the list is the crew's, as it was read when the crew was made.
        std::fs::remove_dir_all(&src).expect("remove");
        let task = TaskTool::new(Arc::new(Mutex::new(Some(crew))));
        let d = task.def();
        assert!(
            d.description.ends_with(
                " Agents (none: a general one): explore: reads only, short report; reviewer: Reviews a change."
            ),
            "{}",
            d.description
        );
    }

    struct Named(&'static str);

    #[async_trait::async_trait]
    impl Tool for Named {
        fn def(&self) -> ToolDef {
            ToolDef { name: self.0.into(), description: String::new(), parameters: serde_json::json!({}) }
        }
        fn kind(&self) -> Kind {
            Kind::Read
        }
        fn subject(&self, _args: &Value) -> String {
            String::new()
        }
        async fn run(&self, _args: Value, _ctx: &Context) -> Output {
            Output::ok("")
        }
    }

    #[test]
    fn a_sub_agent_is_given_the_crews_listed_tools_as_it_is_given_its_others() {
        let listed: Vec<Arc<dyn Tool>> =
            vec![Arc::new(Named("browser_snapshot")), Arc::new(Named("browser_click")), Arc::new(Named("run_code"))];
        let names = |l: Vec<Arc<dyn Tool>>| l.iter().map(|t| t.def().name).collect::<Vec<_>>();
        // What only the session's agent has is left out.
        assert_eq!(names(sub_tools(&listed, None)), ["browser_snapshot", "browser_click"]);
        // A definition that names its tools has only those, sent whole or listed.
        let def = crate::library::SubAgent {
            name: "reader".into(),
            description: String::new(),
            tools: vec!["read_file".into(), "browser_snapshot".into(), "run_code".into()],
            model: None,
            own_worktree: false,
            app: None,
            minutes: None,
            instructions: String::new(),
            path: Default::default(),
            source: String::new(),
        };
        assert_eq!(names(sub_tools(&listed, Some(&def))), ["browser_snapshot"]);
    }

    #[test]
    fn a_crew_that_only_reads_is_not_given_the_backlog_which_changes_a_shared_list() {
        let listed: Vec<Arc<dyn Tool>> = vec![Arc::new(Named("read_file")), Arc::new(ca_tools::backlog::BacklogTool)];
        let names = |l: Vec<Arc<dyn Tool>>| l.iter().map(|t| t.def().name).collect::<Vec<_>>();
        let explorer = crate::library::SubAgent {
            name: EXPLORE.into(),
            description: String::new(),
            tools: vec![],
            model: None,
            own_worktree: false,
            app: None,
            minutes: None,
            instructions: String::new(),
            path: Default::default(),
            source: BUILT_IN.into(),
        };
        assert_eq!(names(sub_tools(&listed, Some(&explorer))), ["read_file"]);
        assert_eq!(names(sub_tools(&listed, None)), ["read_file", "backlog"]);
        // Only the session's agent asks the person: not even a definition that names the tool is given it.
        let asks: Vec<Arc<dyn Tool>> = vec![Arc::new(crate::ask_person::AskPerson {
            approver: Arc::new(crate::NoAsking),
            goals: Arc::default(),
            hooks: Arc::default(),
        })];
        let named = crate::library::SubAgent { tools: vec!["ask_person".into()], source: "yours".into(), ..explorer };
        assert!(sub_tools(&asks, None).is_empty() && sub_tools(&asks, Some(&named)).is_empty());
    }

    #[test]
    fn a_sub_agent_cannot_put_the_sessions_files_back() {
        let listed: Vec<Arc<dyn Tool>> = vec![Arc::new(ca_tools::checkpoints::RestorePassing)];
        assert_eq!(sub_tools(&listed, None).len(), 0);
    }

    #[tokio::test]
    async fn a_stop_asked_before_it_is_waited_for_is_kept() {
        let stop = Stop::default();
        stop.ask();
        stop.wait().await;
        assert!(stop.asked());
    }
}
