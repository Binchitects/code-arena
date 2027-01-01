//! What `-p` and the chat share: the folder, the project's settings and `.code-arena/`, the model, the agent, and
//! the session it is kept in.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, bail};
use ca_agent::instructions::{self, Environment};
use ca_agent::policy::Policy;
use ca_agent::{Agent, Approver, Mode, Recorder, Rules};
use ca_llm::{Message, Role, Thinking};
use ca_session::Store;
use ca_settings::schema;
use ca_tools::Context;
use ca_tools::checkpoints::Changed;
use ca_workspace::Workspace;
use serde_json::json;

use crate::app::App;

pub mod cut_off;
pub mod left;
pub mod line;
pub mod reads;

#[derive(Clone)]
pub struct Opts {
    pub cwd: Option<PathBuf>,
    pub add_dirs: Vec<PathBuf>,
    pub mode: Option<String>,
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub interactive: bool,
    /// `--plan`: carry on the plan an earlier session of this folder left.
    pub carry_plan: bool,
    /// The IDE's: a session with no model when there is none to ask (not signed in, or the gateway lists none), its
    /// model empty, instead of no session; the editor, the terminal, git and the tasks work without one.
    pub modelless: bool,
    /// The IDE's: the models and Arena's word on the account as they were kept the last time they were asked, so the
    /// session is there before the gateway or Arena answers; the IDE asks them again in the background
    /// ([`ask_account`], then [`take_account`]).
    pub kept_account: bool,
}

/// Which session to work in. (A run that is kept going has it in its record.)
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Resume {
    New,
    /// This folder's last one (`--continue`).
    Latest,
    Id(String),
    /// A fork of that one (`--fork-session`): a new session with all of it, the one it came from left as it was.
    Fork(Box<Resume>),
}

pub struct Prepared {
    pub agent: Agent,
    pub store: Arc<Mutex<Store>>,
    pub session: String,
    pub folder: String,
    /// Said when a session was taken up: how many messages, and how many the model reads as a summary.
    pub resumed: Option<String>,
    pub servers: crate::servers::Servers,
    /// Where commands, skills and sub-agents are read from (again at each message).
    pub sources: Vec<ca_agent::library::Source>,
    /// The skills loaded in this session (by the model, by the person's `/name`), and counted in the usage file.
    pub skill_record: ca_agent::skill_record::SkillRecord,
    /// The job this session works on (see `crate::job`).
    pub job: Option<String>,
    /// Tools turned off for this session (`/tools off`).
    pub disabled: Vec<Arc<dyn ca_tools::Tool>>,
    /// The tools an assistant's tool groups set aside (in `disabled`), by name: back with `/assistant off`.
    pub assistant_off: Vec<String>,
    /// The tools turned off by their own settings (Configure Tools), by name: back when turned on.
    pub tools_off: Vec<String>,
    /// The tools a small window holds back.
    pub held: Held,
    /// The chat in Arena this session is kept with, when there is an Arena to keep it with.
    pub sync: Option<Arc<ca_sync::ChatSync>>,
    /// What went on in the background (the chat's sync), said at the next prompt.
    pub notices: Notices,
    /// Words a command says to the agent as the person's next message (a plan's review).
    pub said_next: Option<String>,
    /// What the person typed of a plan's review that waits in `said_next` (the rest is Code Arena's words).
    pub said_words: Option<String>,
    pub memory: Arc<ca_memory::Memory>,
    /// The last turn was long: the next is reminded to keep what it worked out.
    pub nudge: bool,
    /// What the task tool's sub-agents start from.
    pub crew: Arc<Mutex<Option<ca_agent::task::Crew>>>,
    /// The session's goals (goal mode).
    pub goals: Arc<ca_agent::goal::GoalBook>,
    pub ui: crate::ui::Ui,
    /// Commits the model proposed, waiting for `/commit yes`.
    pub pending_commits: Option<crate::commit::Pending>,
    /// `git.commitTrailer`: the commits Code Arena makes end with its trailers (off: they are the message alone).
    pub commit_trailer: bool,
    /// The project's hooks as `/hooks` last printed them in this chat, not trusted then: what `/hooks trust` may
    /// trust.
    pub hooks_shown: Option<serde_json::Value>,
    /// The session's loops, and their reports for the next message.
    pub loops: Vec<crate::loops::Loop>,
    pub loop_reports: crate::loops::Reports,
    /// This process holds the session open, so another session of the folder does not offer its plan as one left.
    _hold: Hold,
    /// The window the gateway says, and where the one the engine holds is kept: the gateway and the model.
    pub window_said: (u64, String),
    /// Who said that window (see [`window_from`]).
    window_from: &'static str,
    /// The system prompt as it is for each model the session has had.
    prompts: Prompts,
    /// The account being asked beside the session ([`look_again`]).
    looking: Option<Looking>,
    /// Arena's compaction point, still to be taken into the window.
    pub late_compact: Option<LateCompact>,
    /// The models the session was prepared with: the gateway's, or as they were kept (`Opts::kept_account`).
    pub listed: Vec<ca_llm::ModelInfo>,
    /// Team mode (`agent.teamMode`, the "+" menu, `/team`): the sub-agents one message may start; none: off.
    pub team: Option<usize>,
    /// Said that team mode is set aside for the model's small window (once, until the model changes).
    pub team_small_said: Option<String>,
    /// The model is the first of the models kept, not one named (`--model`, the settings, the session, the picker):
    /// another is chosen when the gateway no longer lists it (`take_account`).
    pub defaulted: bool,
    /// The session's Farzan project, and whether it needs one before Arena's models are asked (`projects::start`).
    pub project: crate::projects::Choice,
}

/// What the session's start is made of for a model in a window: the system prompt, with the instructions and the
/// skills' note cut to that window and what a Qwen model is told, and the rules by path.
#[derive(Clone)]
struct Start {
    system: String,
    rules: Arc<ca_tools::rules::Rules>,
    /// The instructions' files cut to fit the window, each with how much is left out.
    cut: Vec<String>,
}

/// The start of a request for a model, in a window of so many tokens.
type MakeStart = Box<dyn Fn(&str, u64) -> Start + Send + Sync>;

/// The start for each model the session has had, as it was made when the model first came: one gone back to begins its
/// requests as it did, to the byte, and what its provider kept of them is still of use.
struct Prompts {
    make: MakeStart,
    made: Vec<(String, Start)>,
}

impl Prompts {
    fn of(&mut self, model: &str, window: u64) -> Start {
        if let Some((_, had)) = self.made.iter().find(|(m, _)| m == model) {
            return had.clone();
        }
        let start = (self.make)(model, window);
        self.made.push((model.to_string(), start.clone()));
        start
    }
}

/// An unanswered listing (no network, the gateway down) takes the list kept from the last answered one, with its
/// window sizes; an answered one stands, empty too. Whether the kept one was taken.
fn use_kept_list(listed: &mut Vec<ca_llm::ModelInfo>, answered: bool, kept: Vec<ca_llm::ModelInfo>) -> bool {
    let take = !answered && !kept.is_empty();
    if take {
        *listed = kept;
    }
    take
}

/// Said when Arena's admins turn the person's own providers off.
pub const NO_PROVIDERS: &str = "Arena's admins do not let Code Arena use other providers (Admin → Settings → Code Arena): only Arena's models are offered.";

/// What the gateway and Arena said of the account the last time they were asked (`account.json` in the data folder):
/// the models, and in the Managed edition whether the person's own providers may be used and when to compact.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Account {
    /// Whose it is: the edition, Arena's address, its gateway's and the providers' names (no key).
    pub of: String,
    pub listed: Vec<ca_llm::ModelInfo>,
    /// Arena's chat config's `codeArenaProviders` (not said there: true).
    pub providers: Option<bool>,
    /// The Arena account's compaction point, in percent (0: never).
    pub compact_at: Option<i64>,
    /// What Arena's chat config says of thinking: its presets and its default level.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking: Option<ca_llm::thinking::Arena>,
}

impl Account {
    /// Whose an account is, as the app is signed in now.
    pub fn of(c: &ca_settings::Connection) -> String {
        let names: Vec<&str> = c.usable_providers().map(|(n, _)| n.as_str()).collect();
        let (url, gateway) = (c.url.as_deref().unwrap_or(""), c.gateway_url().unwrap_or_default());
        format!("{:?} {url} {gateway} {}", c.edition(), names.join(","))
    }

    fn file(data: &std::path::Path) -> PathBuf {
        data.join("account.json")
    }

    /// As it was kept for `of`; an empty one when none was, or only another's.
    pub fn kept(data: &std::path::Path, of: &str) -> Account {
        std::fs::read_to_string(Self::file(data))
            .ok()
            .and_then(|t| serde_json::from_str::<Account>(&t).ok())
            .filter(|a| a.of == of)
            .unwrap_or_else(|| Account { of: of.to_string(), ..Default::default() })
    }
}

/// What the gateway and Arena answered when the account was asked ([`ask_account`]): a part they did not answer is
/// `None`, and the one kept stays ([`Told::keep`]); a part answered with nothing (no model, no compaction point) is
/// kept so.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Told {
    pub of: String,
    pub listed: Option<Vec<ca_llm::ModelInfo>>,
    pub providers: Option<bool>,
    /// The account's compaction point; `Some(None)`: the account says none.
    pub compact_at: Option<Option<i64>>,
    /// What Arena's chat config says of thinking (its presets and default level), when it said it.
    pub thinking: Option<ca_llm::thinking::Arena>,
}

impl Told {
    /// The parts answered, put over those kept: kept so, and the whole returned.
    pub fn keep(self, data: &std::path::Path) -> Account {
        let mut all = Account::kept(data, &self.of);
        if let Some(listed) = self.listed {
            all.listed = listed;
        }
        all.providers = self.providers.or(all.providers);
        if let Some(c) = self.compact_at {
            all.compact_at = c;
        }
        if self.thinking.is_some() {
            all.thinking = self.thinking;
        }
        let _ = std::fs::create_dir_all(data);
        let _ = std::fs::write(Account::file(data), serde_json::to_string_pretty(&all).unwrap_or_default());
        all
    }

    /// `newer` put over it: the parts it answered.
    pub fn merge(&mut self, newer: Told) {
        self.of = newer.of;
        self.listed = newer.listed.or(self.listed.take());
        self.providers = newer.providers.or(self.providers);
        self.compact_at = newer.compact_at.or(self.compact_at);
        self.thinking = newer.thinking.or(self.thinking.take());
    }

    /// As answered, a part not answered as if never kept (the command line's, which waits for the answer).
    pub fn fresh(self) -> Account {
        let compact_at = self.compact_at.flatten();
        Account {
            of: self.of,
            listed: self.listed.unwrap_or_default(),
            providers: self.providers,
            compact_at,
            thinking: self.thinking,
        }
    }
}

/// Arena's chat config, within 8 s. None: it did not answer.
pub async fn arena_config(arena: &ca_arena::ArenaClient) -> Option<serde_json::Value> {
    arena.within(Duration::from_secs(8), arena.config()).await?.ok()
}

/// Arena's word on the person's own providers in its chat config: `codeArenaProviders` (not said there: they may be
/// used).
pub fn allows_in(config: &serde_json::Value) -> bool {
    config.get("codeArenaProviders").and_then(serde_json::Value::as_bool).unwrap_or(true)
}

/// When the person's Arena account says their chats compact, within 8 s. None: it did not answer.
pub async fn ask_compact_at(arena: &ca_arena::ArenaClient) -> Option<Option<i64>> {
    arena.within(Duration::from_secs(8), arena.compact_at()).await?.ok()
}

/// A compaction point asked beside the session's start (the kept one is used at once), taken at a turn's start: it
/// moves only where the history is compacted, never the tools or the notes' room.
pub struct LateCompact {
    said: Arc<Mutex<Option<i64>>>,
    /// The window's point as the session began: one the person has since set stays.
    began: Option<u64>,
}

impl LateCompact {
    fn take_into(self, window: &mut ca_agent::Window) -> Option<LateCompact> {
        let Some(said) = self.said.lock().ok().and_then(|s| *s) else { return Some(self) };
        if window.compact_at == self.began {
            window.compact_at = percent(said);
        }
        None
    }
}

/// A compaction point as the window takes it: none for never.
fn percent(p: i64) -> Option<u64> {
    (p != 0).then(|| p.clamp(20, 95) as u64)
}

/// The account asked of the gateway and Arena (`arena` in the Managed edition only): Arena's word on the person's
/// providers first, since the models listed are those it allows (as `providers` was kept, while it does not answer),
/// and its compaction point meanwhile (`compact`: the person did not set one). Each Arena call waits 8 s at most.
/// Arena's word on the providers is also given to `allows` as soon as it is said, before the models are listed.
pub async fn ask_account(
    of: String,
    arena: Option<ca_arena::ArenaClient>,
    mut gateway: ca_llm::Gateway,
    compact: bool,
    providers: Option<bool>,
    beside: bool,
    allows: impl FnOnce(bool),
) -> Told {
    let theirs = gateway.providers().next().is_some();
    // Arena's chat config says whether the person's providers may be used (the models listed wait for it only when
    // there are some) and its levels of thinking (asked beside the models, when `beside`: the IDE asks it apart).
    let config = async { arena_config(arena.as_ref().filter(|_| theirs)?).await };
    let listed = async {
        let config = config.await;
        let allowed = config.as_ref().map(allows_in);
        if let Some(a) = allowed {
            allows(a);
        }
        if allowed.or(providers) == Some(false) {
            gateway.set_providers(vec![]);
        }
        (allowed, config, gateway.models().await.ok())
    };
    let beside = async { arena_config(arena.as_ref().filter(|_| beside && !theirs)?).await };
    let compact_at = async { ask_compact_at(arena.as_ref().filter(|_| compact)?).await };
    let ((providers, config, listed), beside, compact_at) = tokio::join!(listed, beside, compact_at);
    let thinking = config.or(beside).as_ref().and_then(ca_llm::thinking::Arena::from_config);
    Told { of, listed, providers, compact_at, thinking }
}

/// The VM tools, which are sent where a hypervisor is installed whether or not the task touches a VM: listed in
/// `load_tools`' roster instead, and loaded when the model names one (about 5 KB less in every request).
fn defer_vm_tools(agent: &mut Agent) {
    let (vm, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut agent.tools).into_iter().partition(|t| {
        let name = t.def().name;
        VM_TOOLS.contains(&name.as_str())
    });
    agent.tools = rest;
    agent.deferred.extend(vm);
}

const VM_TOOLS: &[&str] = &["vm_list", "vm_power", "vm_snapshot", "vm_screenshot", "vm_run", "vm_copy", "vm_test"];

/// The tools a small window is sent whole ([`instructions::SMALL_WINDOW`]); the others are listed in `load_tools`'
/// roster and loaded by name. Beside reading, writing and running: `read_result` (what is cleared from a small window
/// is read with it), `skill` (the system prompt names skills for it) and `task` (the prompt names it for searches).
const CORE_TOOLS: &[&str] = &[
    "read_file",
    "write_file",
    "edit_file",
    "list_dir",
    "glob",
    "grep",
    "run_shell",
    "command_output",
    "stop_command",
    "plan",
    "read_result",
    "skill",
    "task",
];

/// The tools a small window has taken out of the requests.
#[derive(Debug, Default)]
pub struct Held {
    /// The person keeps every tool whole (`tools.onDemandChars` is 0).
    pub keep_all: bool,
    /// Nothing has said the model's window: it is taken as 32,768 to compact by, which is no reason to hold tools back.
    unsaid: bool,
    /// Those held back; one the model loaded since stays with those sent.
    names: BTreeSet<String>,
    /// The order the tools had, to give back where the window is large again.
    order: Vec<String>,
    /// How each model edits files, and the model it was last chosen for.
    pub edits: EditFormats,
    edits_for: Option<String>,
    /// The model the start of the requests was made for.
    started_for: Option<String>,
    /// The servers' tools listed since they joined for the window's sake alone.
    small: Arc<Mutex<BTreeSet<String>>>,
}

/// How edit_file is told where to change a file, as the settings say it (`tools.editFormat` and its by-model map).
#[derive(Debug, Default)]
pub struct EditFormats {
    by: String,
    by_model: Vec<(String, String)>,
}

/// The models known to do better by line number, by a part of their id: none until a run of
/// scripts/quality/edit_bench.py shows it (the rule is in scripts/quality/README.md).
const BY_LINE: &[&str] = &[];

impl EditFormats {
    pub fn of(s: &ca_settings::Settings) -> EditFormats {
        let map = s.value(&schema::EDIT_FORMAT_BY_MODEL);
        let by_model = map.as_object().into_iter().flatten();
        EditFormats {
            by: s.string(&schema::EDIT_FORMAT).unwrap_or_default(),
            by_model: by_model
                .filter_map(|(m, f)| Some((m.to_lowercase(), f.as_str()?.to_string())))
                .filter(|(m, f)| !m.is_empty() && ["text", "lines", "auto"].contains(&f.as_str()))
                .collect(),
        }
    }

    /// Whether `model` edits by line number.
    fn lines(&self, model: &str) -> bool {
        let id = model.to_lowercase();
        let own = self.by_model.iter().filter(|(m, _)| id.contains(m.as_str())).max_by_key(|(m, _)| m.len());
        match own.map_or(self.by.as_str(), |(_, f)| f) {
            "lines" => true,
            "text" => false,
            _ => BY_LINE.iter().any(|m| id.contains(m)),
        }
    }
}

/// edit_file, the reads and the prompt's worked edit in the format of the session's model: chosen as the session
/// starts and when its model changes, and at no other time, so that the requests' start stays the same.
fn fit_edits(agent: &mut Agent, held: &mut Held) {
    if held.edits_for.as_deref() != Some(agent.model.as_str()) {
        held.edits_for = Some(agent.model.clone());
        agent.ctx.line_edits = held.edits.lines(&agent.model);
    }
    let lines = agent.ctx.line_edits;
    instructions::keep_edit_format(&mut agent.system, lines);
    let form: Arc<dyn ca_tools::Tool> = if lines { Arc::new(ca_tools::LineEdit) } else { Arc::new(ca_tools::EditFile) };
    let want = form.def();
    for t in agent.tools.iter_mut().chain(agent.deferred.iter_mut()).filter(|t| t.def().name == want.name) {
        // One given back since (it was off) may still be of the other format.
        if t.own().unwrap_or_else(|| t.clone()).def() != want {
            *t = t.made_of(form.clone()).unwrap_or_else(|| form.clone());
        }
    }
}

/// Whether nothing says `model`'s window: not the list, not the person's setting, not what an engine was found to hold.
fn window_unsaid(app: &App, model: &str, listed: &[ca_llm::ModelInfo], said: &(u64, String)) -> bool {
    listed.iter().find(|m| m.id == model).and_then(|m| m.context).is_none()
        && app.settings.integer(&schema::CONTEXT) <= 0
        && engine_window(app, &said.1, said.0).is_none()
}

/// The window a session starts small for: the one it has, or none where nothing has said it (an engine that refused a
/// request since has).
fn told_window(agent: &Agent, unsaid: bool) -> u64 {
    let taken = ca_agent::Window::new(None, None, None, 25).size;
    if unsaid && agent.window.size == taken { u64::MAX } else { agent.window.size }
}

/// The tools sent whole, as the window is now: in a small one the core ones (and `run_code` where the servers' tools
/// are only its functions), the others listed first, so that `load_tools` names Code Arena's own; in a large one
/// again all that this held back, in their order. One the model loaded is left as it is.
pub(crate) fn fit_tool_set(agent: &mut Agent, held: &mut Held) {
    fit_edits(agent, held);
    let name = |t: &Arc<dyn ca_tools::Tool>| t.def().name;
    // One taken away (turned off, another project's) and given back later is held again, not taken as loaded.
    if !held.names.is_empty() {
        let here: BTreeSet<String> = agent.tools.iter().chain(&agent.deferred).map(name).collect();
        held.names.retain(|n| here.contains(n));
    }
    if !held.keep_all && told_window(agent, held.unsaid) < instructions::SMALL_WINDOW {
        let as_code = agent.tool_mode == ca_agent::code_mode::ToolMode::Code;
        for n in agent.tools.iter().map(name) {
            if !held.order.contains(&n) {
                held.order.push(n);
            }
        }
        let (mut hold, send): (Vec<_>, Vec<_>) = std::mem::take(&mut agent.tools).into_iter().partition(|t| {
            let n = name(t);
            !(CORE_TOOLS.contains(&n.as_str())
                || as_code && n == ca_agent::code_mode::RUN_CODE
                || held.names.contains(&n))
        });
        agent.tools = send;
        held.names.extend(hold.iter().map(name));
        hold.append(&mut agent.deferred);
        agent.deferred = hold;
    } else {
        let joined = held.small.lock().map(|s| s.clone()).unwrap_or_default();
        let (back, listed): (Vec<_>, Vec<_>) = std::mem::take(&mut agent.deferred)
            .into_iter()
            .partition(|t| held.names.contains(&name(t)) || joined.contains(&name(t)));
        if back.is_empty() && held.names.is_empty() {
            agent.deferred = listed;
            return;
        }
        agent.deferred = listed;
        agent.tools.extend(back);
        agent.tools.sort_by_cached_key(|t| {
            let n = name(t);
            held.order.iter().position(|o| *o == n).unwrap_or(usize::MAX)
        });
        held.names.clear();
        held.order.clear();
    }
}

/// The window for `model`, as the list describes it and the settings say (when it compacts: as the person set it
/// here, else as their Arena account says, `account_compact`), and the window the gateway said with where the one the
/// engine holds is kept.
fn window_for(
    app: &App,
    gateway: &ca_llm::Gateway,
    model: &str,
    listed: &[ca_llm::ModelInfo],
    account_compact: Option<i64>,
) -> (ca_agent::Window, (u64, String), &'static str) {
    let info = listed.iter().find(|m| m.id == model);
    let configured = app.settings.integer(&schema::CONTEXT).max(0) as u64;
    let theirs = info.and_then(|m| m.context);
    let size = theirs.or((configured > 0).then_some(configured));
    let from = match (theirs, size) {
        (Some(_), _) => "gateway",
        (None, Some(_)) => "settings",
        _ => "unsaid",
    };
    let compact_at_setting = match account_compact {
        Some(a) if !app.settings.given(&schema::COMPACT_AT) && app.edition() == ca_settings::Edition::Managed => a,
        _ => app.settings.integer(&schema::COMPACT_AT),
    };
    let compact_at = percent(compact_at_setting);
    let mut window = ca_agent::Window::new(
        size,
        info.and_then(|m| m.max_output),
        compact_at,
        app.settings.integer(&schema::COMPACT_TARGET) as u64,
    )
    .clearing_at(app.settings.integer(&schema::CLEAR_AT));
    let window_said = (window.size, format!("{} {model}", gateway.base()));
    if let Some(n) = engine_window(app, &window_said.1, window_said.0) {
        window.engine_holds(n);
    }
    (window, window_said, from)
}

/// Who says how large the window in force is: `gateway` (its list of models), `settings` (`agent.context`, where the
/// list does not say), `engine` (it refused a longer request, whatever was said) or `unsaid` (nothing did: it is taken
/// as 32,768).
pub fn window_from(p: &Prepared) -> &'static str {
    if p.agent.window.size < p.window_said.0 { "engine" } else { p.window_from }
}

/// When the session's Arena account says it compacts, as it last said (none: it did not, or there is none).
fn account_compact(app: &App) -> Option<i64> {
    Account::kept(&app.paths.data, &Account::of(&app.connection)).compact_at
}

/// The model of the session changed for good, whoever asks for it: a face, the terminal, an assistant. It is kept with
/// the session (and its chat in Arena), and all that hangs on a model is the new one's from here on ([`fit_model`]).
/// Between turns only: a turn that runs ends with the model it began with.
pub fn change_model(app: &App, p: &mut Prepared, model: &str) {
    p.defaulted = false;
    keep_model(p, model);
    work_with(app, p, model);
}

/// The model kept with the session, and with its chat in Arena.
fn keep_model(p: &Prepared, model: &str) {
    if let Ok(s) = p.store.lock() {
        let _ = s.set_model(&p.session, model, p.agent.policy.mode().name());
    }
    if let Some(s) = &p.sync {
        s.set_model(model);
    }
}

/// The session works with `model` from its next request, with all that hangs on it, and nothing is kept: for one answer
/// asked of another model.
pub fn work_with(app: &App, p: &mut Prepared, model: &str) {
    p.agent.model = model.to_string();
    // A level the new model does not offer: the nearest lower one it does.
    fit_thinking(p);
    let account = account_compact(app);
    fit_model(app, p, account, true);
}

/// All of the session that hangs on its model, made to fit the model in force as the list and the settings describe it
/// now: its window and the room for its answer, the start of its requests, how it edits files, which tools it is sent
/// whole, what memory may take, and the same for its sub-agents. `keep`: when the session compacts stays as it is (it
/// is the person's or their account's word, not the model's); else it is read again too.
fn fit_model(app: &App, p: &mut Prepared, account_compact: Option<i64>, keep: bool) {
    let (mut window, said, from) = window_for(app, &p.agent.gateway, &p.agent.model, &p.listed, account_compact);
    let was = &p.agent.window;
    window.chars_per_token = was.chars_per_token;
    if keep {
        (window.compact_at, window.target, window.clear_at) = (was.compact_at, was.target, was.clear_at);
    }
    p.agent.window = window;
    p.held.unsaid = window_unsaid(app, &p.agent.model, &p.listed, &said);
    (p.window_said, p.window_from) = (said, from);
    crate::ide_memory::apply(&p.memory, &app.settings, p.agent.window.size);
    // The start is another model's: this one's. The same model's stays as it is, whatever is said of it since.
    if p.held.started_for.as_deref() != Some(p.agent.model.as_str()) {
        p.held.started_for = Some(p.agent.model.clone());
        let start = p.prompts.of(&p.agent.model, p.agent.window.size);
        p.agent.system = start.system;
        p.agent.ctx.rules = start.rules;
        tell_plan_kept(&mut p.agent);
        tell_outside(p);
    }
    fit_debugger(app, p);
    fit_tool_set(&mut p.agent, &mut p.held);
    // The sub-agents (background tasks, loops) take the model, the gateway and the window at once, not at the next
    // message.
    refresh_crew(p, p.ui);
}

/// The debugger's tool is listed where the window has room for its helper: a session that began in a smaller one is
/// offered it with a larger. One gone to a smaller window keeps it (a call says why it cannot help there), so that
/// what is listed stays in its order.
fn fit_debugger(app: &App, p: &mut Prepared) {
    let name = ca_agent::debugger::NAME;
    let is = |t: &Arc<dyn ca_tools::Tool>| t.def().name == name;
    let offered = crate::agent_debugger::offered(app, &p.crew, told_window(&p.agent, p.held.unsaid));
    let here = p.agent.tools.iter().chain(&p.agent.deferred).chain(&p.disabled).any(is);
    // An assistant that takes tools away was not asked of this one.
    if let Some(t) = offered.filter(|_| !here && p.assistant_off.is_empty()) {
        let root = p.agent.ctx.workspace.root().to_path_buf();
        crate::ide_tools::settings::add(p, &app.paths, &root, t);
    }
}

/// The person's own providers on a gateway as Arena's admins allow them (`said`): taken off when they do not, given
/// back (`own`) when they do again; as they are while Arena has not said.
fn gate(
    gateway: &mut ca_llm::Gateway,
    said: Option<bool>,
    own: impl FnOnce() -> Vec<(ca_llm::providers::Provider, ca_core::Secret)>,
) {
    match said {
        Some(false) => gateway.set_providers(vec![]),
        Some(true) if gateway.providers().next().is_none() => gateway.set_providers(own()),
        _ => {}
    }
}

/// Arena's compaction point come late: taken into the window alone, unless the person set their own.
pub fn take_compact_at(app: &App, p: &mut Prepared, said: Option<i64>) {
    if app.edition() == ca_settings::Edition::Managed && !app.settings.given(&schema::COMPACT_AT) {
        p.agent.window.compact_at = percent(said.unwrap_or_else(|| app.settings.integer(&schema::COMPACT_AT)));
        refresh_crew(p, p.ui);
    }
}

/// Arena's levels of thinking, said after its models: its models' levels and what Default sends them, for the
/// session and its sub-agents.
pub fn take_thinking(p: &mut Prepared, said: ca_llm::thinking::Arena) {
    p.agent.gateway.set_arena_thinking(Some(said));
    p.listed = p.agent.gateway.with_levels(std::mem::take(&mut p.listed));
    refresh_crew(p, p.ui);
}

/// A fresh account taken into the session: the person's providers as Arena allows them now, the first model listed
/// when the session had none (or one defaulted from the models kept that the gateway no longer lists), and the window
/// as the list describes the model; the sub-agents take it too. Says whether the model was chosen here.
pub fn take_account(app: &App, p: &mut Prepared, account: &Account) -> bool {
    if app.edition() == ca_settings::Edition::Managed {
        gate(&mut p.agent.gateway, account.providers, || app.providers());
    }
    // Arena's word on the person's own providers holds for their provider apps too, as soon as it is said.
    refresh_app_refusal(app, p, account.providers, true);
    // Arena's levels of thinking: its models' levels, and what "default" sends them.
    if account.thinking.is_some() {
        p.agent.gateway.set_arena_thinking(account.thinking.clone());
    }
    let gone = p.defaulted && !account.listed.iter().any(|m| m.id == p.agent.model);
    let chosen = (p.agent.model.is_empty() || gone) && !account.listed.is_empty();
    if chosen {
        let model = account.listed[0].id.clone();
        keep_model(p, &model);
        p.agent.model = model;
    }
    p.listed = p.agent.gateway.with_levels(account.listed.clone());
    p.agent.apps.listed = p.listed.iter().map(|m| m.id.clone()).collect();
    fit_unreached(p);
    fit_model(app, p, account.compact_at, false);
    chosen
}

/// How long an answer about the account stands before it is asked again beside a session.
const LOOK_AGAIN: Duration = Duration::from_secs(60);

/// The account being asked beside a session, and when it was.
pub struct Looking {
    at: std::time::Instant,
    told: Arc<Mutex<Option<Told>>>,
}

/// The models asked again in the background, for a session that has no window to ask them (the terminal, an editor of
/// another's): at most once in [`LOOK_AGAIN`], and never waited for. Taken by [`take_look`].
pub fn look_again(app: &App, p: &mut Prepared) {
    let Some(looking) = &mut p.looking else {
        // The session's start asked them.
        p.looking = Some(Looking { at: std::time::Instant::now(), told: Arc::default() });
        return;
    };
    if looking.at.elapsed() < LOOK_AGAIN {
        return;
    }
    looking.at = std::time::Instant::now();
    let told = looking.told.clone();
    let gateway = p.agent.gateway.clone();
    let of = Account::of(&app.connection);
    tokio::spawn(async move {
        if let Ok(listed) = gateway.models().await
            && let Ok(mut t) = told.lock()
        {
            *t = Some(Told { of, listed: Some(listed), ..Default::default() });
        }
    });
}

/// What [`look_again`] was told taken into the session, between turns. What to say of it: that the model in force is
/// served with another window.
pub fn take_look(app: &App, p: &mut Prepared) -> Option<String> {
    let told = p.looking.as_ref()?.told.lock().ok()?.take()?;
    (told.of == Account::of(&app.connection)).then(|| take_listed(app, p, told))?
}

/// The models as the gateway lists them now, taken into the session between turns: what to say of it.
pub fn take_models(app: &App, p: &mut Prepared, listed: Vec<ca_llm::ModelInfo>) -> Option<String> {
    let of = Account::of(&app.connection);
    take_listed(app, p, Told { of, listed: Some(listed), ..Default::default() })
}

/// The models as they are listed now taken into the session; what to say when the window changed with it.
fn take_listed(app: &App, p: &mut Prepared, told: Told) -> Option<String> {
    let was = (p.agent.model.clone(), p.agent.window.size);
    let account = told.keep(&app.paths.data);
    let own = p.agent.window.clone();
    take_account(app, p, &account);
    // When it compacts was not asked: as it was.
    let w = &mut p.agent.window;
    (w.compact_at, w.target, w.clear_at) = (own.compact_at, own.target, own.clear_at);
    refresh_crew(p, p.ui);
    (was != (p.agent.model.clone(), p.agent.window.size)).then(|| window_line(p))
}

/// The window of the model in force, in words.
pub fn window_line(p: &Prepared) -> String {
    let size = crate::ui::short(p.agent.window.size);
    let model = &p.agent.model;
    match window_from(p) {
        "unsaid" => {
            format!("Nothing says how large {model}'s window is: taken as {size} tokens (agent.context sets it).")
        }
        "settings" => format!("{model} has a window of {size} tokens (your agent.context: its server does not say)."),
        "engine" => format!("{model} has a window of {size} tokens (its engine refused more)."),
        _ => format!("{model} has a window of {size} tokens."),
    }
}

/// The windows engines were found to hold, by gateway and model (`engine-windows.json` in the data folder): used again
/// while the gateway says the same window it did; another model, or the gateway saying another, starts afresh.
fn windows_file(app: &App) -> PathBuf {
    app.paths.data.join("engine-windows.json")
}

fn engine_window(app: &App, key: &str, said: u64) -> Option<u64> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(windows_file(app)).ok()?).ok()?;
    let e = v.get(key)?;
    (e.get("said")?.as_u64()? == said).then(|| e.get("holds")?.as_u64()).flatten()
}

/// Keeps the window this session's engine was found to hold, when it is smaller than the gateway said.
pub fn keep_window(app: &App, p: &Prepared) {
    let (said, key) = &p.window_said;
    let holds = p.agent.window.size;
    if holds >= *said || engine_window(app, key, *said) == Some(holds) {
        return;
    }
    let mut v: serde_json::Value = std::fs::read_to_string(windows_file(app))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    v[key.as_str()] = serde_json::json!({"said": said, "holds": holds});
    let _ = std::fs::write(windows_file(app), serde_json::to_string_pretty(&v).unwrap_or_default());
}

/// The review after a turn that changed files, where the person asked for it.
fn critic(app: &App, crew: &Arc<Mutex<Option<ca_agent::task::Crew>>>) -> Option<ca_agent::critic::Critic> {
    app.settings.bool(&schema::REVIEW_AFTER_TURN).then(|| ca_agent::critic::Critic {
        crew: crew.clone(),
        hand_back: app.settings.bool(&schema::REVIEW_HAND_BACK),
        until: None,
    })
}

/// The sub-agents' starting point, as the session is now (its model, mode, tools and instructions).
/// How the model is given its tools, as the person's `tools.mode` says (else as Arena says for the model: not told
/// yet, so both).
pub fn tool_mode(settings: &ca_settings::Settings) -> ca_agent::code_mode::ToolMode {
    let chosen = settings.given(&schema::TOOL_MODE).then(|| settings.string(&schema::TOOL_MODE)).flatten();
    ca_agent::code_mode::ToolMode::of(chosen.as_deref(), None)
}

/// How a session's gateway is told to wait: a run nobody watches (`-p`, a schedule's run) waits through an outage and
/// refuses what would ask; a chat, the IDE, the web page and the VS Code extension wait through it too, with the person
/// there to answer, as long as `agent.persistence` is on. The sub-agents' gateway is a copy of this one.
pub(crate) fn mark_gateway(gateway: &mut ca_llm::Gateway, interactive: bool, persistence: bool) {
    if !interactive {
        gateway.unattended();
    } else if persistence {
        gateway.goes_on();
    }
}

pub fn refresh_crew(p: &mut Prepared, ui: crate::ui::Ui) {
    let a = &p.agent;
    // Who watches the sub-agents (the IDE's Tasks view), and what they could not ask, stay as they were.
    let (watch, refused) =
        p.crew.lock().ok().and_then(|c| c.as_ref().map(|c| (c.watch.clone(), c.refused.clone()))).unwrap_or_default();
    let crew = ca_agent::task::Crew {
        gateway: a.gateway.clone(),
        model: a.model.clone(),
        thinking: a.thinking.clone(),
        ctx: a.ctx.clone(),
        policy: a.policy.clone(),
        approver: a.approver.clone(),
        system: a.system.clone(),
        tools: a.tools.clone(),
        deferred: a.deferred.clone(),
        sources: p.sources.clone(),
        // Read once as the crew is made (each turn), not each time the tools are listed.
        library: Arc::new(ca_agent::library::load(&p.sources)),
        hooks: a.hooks.clone(),
        window: a.window.clone(),
        say: Arc::new(move |line| ui.say(&ui.dim(&line))),
        watch,
        refused,
        // The message's team mode, its count of sub-agents carried over (a crew made again mid-turn keeps it).
        team: a.team.clone(),
        apps: a.apps.for_crew(),
    };
    if let Ok(mut c) = p.crew.lock() {
        *c = Some(crew);
    }
}

/// The session's mode changed, for this session only (the settings are left as they are). It is the session's live
/// mode, which the crew and the sub-agents at work share: a running turn, a loop's run and the person's background
/// task take it at their next call (each forced mode only ever made stricter by it).
pub fn set_mode(p: &mut Prepared, mode: ca_agent::Mode) {
    p.agent.policy.set_mode(mode);
    if let Ok(mut c) = p.crew.lock()
        && let Some(c) = c.as_mut()
    {
        c.policy.set_mode(mode);
    }
}

/// The session may use only these tools from now on: its policy and its crew's (a sub-agent's, a loop's run's) refuse any
/// other (see `Policy::limit_tools`).
pub fn limit_tools(p: &mut Prepared, tools: Vec<String>) {
    p.agent.policy.limit_tools(tools.clone());
    if let Ok(mut c) = p.crew.lock()
        && let Some(c) = c.as_mut()
    {
        c.policy.limit_tools(tools);
    }
}

/// The sandbox the agent's commands run in, as the settings and this system allow (`None`: `tools.sandbox` is off).
/// When there is none here: why, and whether that stops the session (`tools.sandbox` is on, or the person limits the
/// hosts, which only a sandbox can). With it, what else to tell the person.
#[allow(clippy::type_complexity)]
fn sandbox(app: &App, ws: &Workspace) -> Result<(Option<ca_tools::sandbox::Sandbox>, Vec<String>), (bool, String)> {
    let mode = app.settings.string(&schema::SANDBOX).unwrap_or_else(|| "auto".into());
    let whole = crate::session_hosts::whole(app, ws.root());
    if mode == "off" {
        return crate::session_hosts::without(&whole, "tools.sandbox is off").map_or(Ok((None, vec![])), Err);
    }
    let kind = ca_tools::sandbox::find().map_err(|why| {
        if let Some(said) = crate::session_hosts::without(&whole, &why).filter(|_| mode != "on") {
            said
        } else if mode == "on" {
            (true, format!("tools.sandbox is on, but {why}"))
        } else {
            (false, format!("No sandbox: {why}. Commands run as you; the mode is what guards them."))
        }
    })?;
    let extra: Vec<PathBuf> = app.settings.strings(&schema::SANDBOX_WRITABLE).into_iter().map(PathBuf::from).collect();
    let own = app.private_paths();
    let runtime = app.settings.env().get("XDG_RUNTIME_DIR").map(PathBuf::from);
    let sandbox = ca_tools::sandbox::Sandbox::new(
        kind,
        app.settings.bool(&schema::SANDBOX_NETWORK),
        &ws.allowed(),
        &extra,
        // The system's home: its secrets stay hidden from a portable copy too (CODE_ARENA_HOME).
        dirs::home_dir().as_deref(),
        &own,
        runtime.as_deref(),
    );
    // An engine that is reached at an address is no socket to hide: `/sandbox` says so.
    let sandbox = ca_tools::sandbox::Sandbox { engine: app.engine_address(), ..sandbox };
    crate::session_hosts::held_to(sandbox, &whole).map(|(s, said)| (Some(s), said))
}

/// The settings changed while the session runs (one kept from a face, or a settings file read again): the
/// permissions, the mode and the sandbox take effect at once, in the session and its crew, each only when its own
/// value changed, so that keeping another setting leaves a mode chosen for this session as it is. The rules the
/// person said in the session stay, and so does a deny rule a project's file took away ([`denies_held`]) until the
/// next session, unless the person took it away there themselves: `own` is the layer the person just kept a setting
/// in (none: a file was read again). `mode_kept`: the session's mode stays as it is, whatever the file now says (one
/// put in force while a turn ran, its file written at the turn's end: the running copies never see the file's value
/// for a moment). What to tell the person, when a change could not take effect.
pub fn settings_changed(
    p: &mut Prepared,
    app: &App,
    before: &ca_settings::Settings,
    own: Option<ca_settings::Layer>,
    mode_kept: bool,
) -> Option<String> {
    let now = &app.settings;
    let changed = |s: &ca_settings::schema::Setting| before.value(s) != now.value(s);
    let mut said = vec![];
    if changed(&schema::PERMISSIONS) {
        let mut rules = p.agent.policy.rules.clone();
        let held = rules.hold(&denies_held(before, now, own));
        p.agent.policy.rules = rules.renew(&now.value(&schema::PERMISSIONS));
        let rules = p.agent.policy.rules.clone();
        if let Ok(mut c) = p.crew.lock()
            && let Some(c) = c.as_mut()
        {
            c.policy.rules = rules;
        }
        if !held.is_empty() {
            said.push(format!(
                "A project's settings took away a deny rule ({}): it holds until the next session.",
                held.join(", ")
            ));
        }
    }
    if !mode_kept
        && changed(&schema::MODE)
        && let Some(mode) = now.string(&schema::MODE).as_deref().and_then(Mode::parse)
    {
        set_mode(p, mode);
    }
    if let Some(s) = sandbox_changed(p, app, before) {
        said.push(s);
    }
    if changed(&schema::ROUTES) {
        // As at a session's start: routes that do not hold are none, and why is said.
        let router = ca_llm::route::Router::parse(&now.value(&schema::ROUTES)).unwrap_or_else(|e| {
            said.push(format!("{e}: no routes used."));
            Default::default()
        });
        said.extend(router.skipped().iter().cloned());
        if let Ok(mut c) = p.crew.lock()
            && let Some(c) = c.as_mut()
        {
            c.gateway.router = router.clone();
        }
        p.agent.gateway.router = router;
    }
    if changed(&schema::PRICES) {
        // What was asked before stays as it was counted.
        let (prices, wrong) = crate::cost::prices(now);
        said.extend(wrong);
        p.agent.gateway.meter.set_prices(prices);
    }
    // The window the person says (it counts where the list says none), and when it compacts and clears: each only when
    // it changed itself, as a point chosen for this session alone stays with every other change.
    let mut window = p.agent.window.clone();
    if changed(&schema::COMPACT_AT) {
        let account = account_compact(app).filter(|_| app.edition() == ca_settings::Edition::Managed);
        let own = (now.given(&schema::COMPACT_AT) || account.is_none()).then(|| now.integer(&schema::COMPACT_AT));
        window.compact_at = percent(own.or(account).unwrap_or_default());
    }
    if changed(&schema::COMPACT_TARGET) {
        window.target = (now.integer(&schema::COMPACT_TARGET).max(0) as u64).clamp(5, 85);
    }
    if changed(&schema::CLEAR_AT) {
        window = window.clearing_at(now.integer(&schema::CLEAR_AT));
    }
    p.agent.window = window;
    if changed(&schema::CONTEXT) {
        fit_model(app, p, None, true);
    }
    p.agent.critic = critic(app, &p.crew);
    let browser =
        [&schema::BROWSER_ENABLED, &schema::BROWSER_EXECUTABLE, &schema::BROWSER_HEADLESS, &schema::BROWSER_ARGS];
    if browser.into_iter().any(changed) {
        // From the next time it starts: a running browser goes on as it was started, unless it was turned off: then
        // it is ended at once, and its tools refuse until it is on again (they are offered from the next session to
        // a session begun without them).
        let config = browser_config(app, p.agent.ctx.workspace.root());
        let off = !config.enabled;
        p.agent.ctx.browser.configure(config);
        if off && let Ok(rt) = tokio::runtime::Handle::try_current() {
            let b = p.agent.ctx.browser.clone();
            rt.spawn(async move { b.shut().await });
        }
    }
    // Which tools a small window is sent holds from the next turn.
    p.held.keep_all = app.settings.integer(&schema::TOOL_CHARS) == 0;
    p.held.edits = EditFormats::of(&app.settings);
    // Whether runs are safe holds from the next call, their limits from the next safe interpreter.
    safe_code(&mut p.agent, app);
    (!said.is_empty()).then(|| said.join(" "))
}

/// `run_code`'s safe mode as the settings say: whether a call is safe unless it asks to be full (the person's own
/// setting), its limits (each only ever lowered, by any layer: see the settings' merge), what its sandbox hides
/// besides the secrets it knows (Code Arena's own folders and the person's runtime folder), and where its scratch
/// folder is made.
pub fn safe_code(agent: &mut Agent, app: &App) {
    let s = &app.settings;
    let d = ca_pty::contain::Limits::default();
    let at_most = |set: &ca_settings::schema::Setting, unit: u64, most: u64| {
        (u64::try_from(s.integer(set)).unwrap_or(1).max(1).saturating_mul(unit)).min(most)
    };
    let mib = 1024 * 1024;
    agent.ctx.secrets.set(s.bool(&schema::HIDE_SECRETS));
    agent.safe_code.default.store(s.bool(&schema::CODE_SAFE), std::sync::atomic::Ordering::Relaxed);
    let limits = ca_pty::contain::Limits {
        memory: at_most(&schema::CODE_MEMORY_MB, mib, d.memory),
        cpu_seconds: at_most(&schema::CODE_CPU_SECONDS, 1, d.cpu_seconds),
        file_size: at_most(&schema::CODE_FILE_MB, mib, d.file_size),
        processes: at_most(&schema::CODE_PROCESSES, 1, d.processes),
        open_files: at_most(&schema::CODE_OPEN_FILES, 1, d.open_files),
    };
    if let Ok(mut l) = agent.safe_code.limits.write() {
        *l = limits;
    }
    agent.safe_code.home = dirs::home_dir();
    agent.safe_code.own = app.private_paths();
    // On disk, in Code Arena's own folder (hidden from the runs but for their own scratch folder).
    agent.safe_code.place = Some(app.paths.data.join("safe"));
    agent.safe_code.runtime_dir = s.env().get("XDG_RUNTIME_DIR").map(PathBuf::from);
}

/// How the folder's browser is started, by the settings: its profile the folder's own, under the data folder.
pub fn browser_config(app: &App, root: &std::path::Path) -> ca_tools::browser::Config {
    ca_tools::browser::Config {
        executable: app.settings.string(&schema::BROWSER_EXECUTABLE).filter(|e| !e.trim().is_empty()).map(Into::into),
        headless: app.settings.bool(&schema::BROWSER_HEADLESS),
        args: app.settings.strings(&schema::BROWSER_ARGS),
        enabled: app.settings.bool(&schema::BROWSER_ENABLED),
        ..ca_tools::browser::Config::of(&app.paths.data, root)
    }
}

/// The deny rules a project's file took away between the settings `before` and `now` held for the running session,
/// for the session prepared again with its rules carried ([`denies_held`]): those newly held.
pub fn hold_denies(p: &mut Prepared, before: &ca_settings::Settings, now: &ca_settings::Settings) -> Vec<String> {
    p.agent.policy.rules.hold(&denies_held(before, now, None))
}

/// The deny rules the settings `before` had from a project's file (`.code-arena/settings.json` or
/// `.vscode/settings.json`) that the settings `now` no longer have: the agent may write those files unasked, so
/// what it takes away there holds for the running session. A rule taken from the person's own settings does not, nor
/// one taken from the layer the person kept a setting in just now (`own`), from Settings.
fn denies_held(
    before: &ca_settings::Settings,
    now: &ca_settings::Settings,
    own: Option<ca_settings::Layer>,
) -> Vec<String> {
    let denies = |v: Option<&serde_json::Value>| -> Vec<String> {
        v.and_then(|v| v.get("deny"))
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|r| r.as_str().map(str::to_string))
            .collect()
    };
    let still = denies(Some(&now.value(&schema::PERMISSIONS)));
    let mut gone = vec![];
    for layer in [ca_settings::Layer::Project, ca_settings::Layer::Workspace].into_iter().filter(|l| Some(*l) != own) {
        for d in denies(before.written(layer, schema::PERMISSIONS.key)) {
            if !still.contains(&d) && !gone.contains(&d) {
                gone.push(d);
            }
        }
    }
    gone
}

/// The sandbox's settings changed: the session's sandbox made again. What to tell the person, when it could not.
fn sandbox_changed(p: &mut Prepared, app: &App, before: &ca_settings::Settings) -> Option<String> {
    let now = &app.settings;
    let changed = |s: &ca_settings::schema::Setting| before.value(s) != now.value(s);
    if [&schema::SANDBOX, &schema::SANDBOX_NETWORK, &schema::SANDBOX_HOSTS, &schema::SANDBOX_WRITABLE]
        .into_iter()
        .any(changed)
    {
        let was = crate::session_hosts::Reach::of(p);
        let mut said = vec![];
        let s = match sandbox(app, &p.agent.ctx.workspace) {
            Ok((s, told)) => {
                said.extend(told);
                s.map(Arc::new)
            }
            // It stays as it was: commands do not start to run unguarded because a sandbox is asked for.
            Err((true, why)) => return Some(format!("{why}: commands run as they did.")),
            Err((false, _)) => None,
        };
        set_sandbox(p, s);
        if hold_network(p, now, was) {
            said.push(
                "The settings now let the sandbox reach more of the network, but not by your own word (a project's file \
                 does, or yours no longer reads): that holds from the next session, and until then its commands cannot."
                    .into(),
            );
        }
        return (!said.is_empty()).then(|| said.join(" "));
    }
    None
}

/// The session's sandbox, and its crew's.
pub(crate) fn set_sandbox(p: &mut Prepared, s: Option<Arc<ca_tools::sandbox::Sandbox>>) {
    p.agent.ctx.sandbox = s.clone();
    p.agent.policy.contain(s.as_deref());
    if let Ok(mut c) = p.crew.lock()
        && let Some(c) = c.as_mut()
    {
        c.ctx.sandbox = s.clone();
        c.policy.contain(s.as_deref());
    }
}

/// The session's sandbox, made again from the settings `now` (a setting changed, or the session prepared again),
/// kept from the network when the one it ran with before had none (`was`) and only a project's file opens it
/// ([`network_held`]); and held to the hosts it ran with, in the same way. Whether either was kept so.
pub fn hold_network(p: &mut Prepared, now: &ca_settings::Settings, was: Option<crate::session_hosts::Reach>) -> bool {
    let network = was.as_ref().map(|w| w.network);
    let hosts = crate::session_hosts::hold(p, now, was);
    let Some(s) = p.agent.ctx.sandbox.as_deref().filter(|s| s.network && network_held(now, network)) else {
        return hosts;
    };
    let shut = ca_tools::sandbox::Sandbox { network: false, ..s.clone() };
    set_sandbox(p, Some(Arc::new(shut)));
    true
}

/// Whether the network stays shut for the running session though the settings now open it: the session's sandbox
/// had none, and the person's own settings do not open it, so a project's file does, which the agent may write
/// unasked. A sandbox made tighter takes effect at once.
fn network_held(now: &ca_settings::Settings, running: Option<bool>) -> bool {
    running == Some(false)
        && now.bool(&schema::SANDBOX_NETWORK)
        && now.written(ca_settings::Layer::User, schema::SANDBOX_NETWORK.key) != Some(&serde_json::Value::Bool(true))
}

/// Lines to say at the next prompt: each with whether it is a problem.
pub type Notices = Arc<Mutex<Vec<(bool, String)>>>;

/// `/backlog`: the backlog's tasks, in progress first, and where the list is kept.
pub fn backlog_text(p: &Prepared) -> String {
    let ctx = &p.agent.ctx;
    match ctx.backlog.view(ctx.workspace.root()) {
        Err(e) => e,
        Ok((list, f)) if f.tasks.is_empty() => {
            format!("The backlog is empty (list {list}): the agent keeps it with the backlog tool.")
        }
        Ok((list, f)) => format!("{}\n(List {list}, in .code-arena/backlog.)", ca_tools::backlog::said(&f, 6_000)),
    }
}

/// How the plan is kept is told in the system prompt only while the plan tool is on, as the tools stand now.
fn tell_plan_kept(agent: &mut Agent) {
    let plan = agent.tools.iter().chain(&agent.deferred).any(|t| t.def().name == "plan");
    instructions::keep_task_management(&mut agent.system, plan);
    let backlog = agent.tools.iter().any(|t| t.def().name == "backlog");
    instructions::keep_backlog_line(&mut agent.system, backlog);
}

/// What the markers around the text of strangers mean is told where such text can come in: a tool that brings it is
/// here, or a server that is still to join (told from the start, so that its joining changes nothing). And where some
/// came with a message, whatever the tools are.
fn tell_outside(p: &mut Prepared) {
    let here = p.agent.tools.iter().chain(&p.agent.deferred).any(|t| t.outside())
        || p.servers.iter().any(crate::servers::Server::outside)
        || p.agent.policy.has_outside_text();
    instructions::keep_outside_line(&mut p.agent.system, here);
}

/// Before a turn: what the web added comes in (said, and read again by the model), and the chat is held.
pub async fn begin_turn(p: &mut Prepared, ui: crate::ui::Ui, words: &str) {
    p.late_compact = p.late_compact.take().and_then(|late| late.take_into(&mut p.agent.window));
    fit_unreached(p);
    p.agent.team = team_for(p);
    fit_tool_set(&mut p.agent, &mut p.held);
    tell_plan_kept(&mut p.agent);
    tell_outside(p);
    refresh_crew(p, ui);
    let Some(sync) = p.sync.clone() else { return };
    let taken = sync.begin_turn(p.agent.inbox.clone(), words).await;
    // The chat first, then the project the session is in (`projects::start`).
    if !p.agent.tags.iter().any(|t| t.starts_with("chat:"))
        && let Some(chat) = sync.chat_id()
    {
        p.agent.tags.insert(0, format!("chat:{chat}"));
    }
    say_notices(&p.notices, ui);
    for line in &taken.said {
        ui.say(&ui.dim(line));
    }
    if taken.any() {
        reload_history(p);
    }
}

/// The levels of thinking the model in force offers, as the session knows them (none: not known).
pub fn levels_of<'a>(p: &'a Prepared, model: &str) -> Option<&'a [ca_llm::thinking::Level]> {
    p.listed.iter().find(|m| m.id == model).and_then(|m| m.thinking_levels.as_deref())
}

/// The message's team mode: off, or set aside for a model whose window is too small for helpers to help (said
/// once), else on with the model's highest level and the cap on sub-agents.
fn team_for(p: &mut Prepared) -> Option<ca_agent::team::Team> {
    let agents = p.team?;
    let size = p.agent.window.size;
    if size < ca_agent::team::LEAST_WINDOW {
        if p.team_small_said.as_deref() != Some(p.agent.model.as_str()) {
            p.team_small_said = Some(p.agent.model.clone());
            p.ui.say(&p.ui.yellow(&format!(
                "Team mode is set aside for {}: its window ({size} tokens, or not said) is too small for helpers to help.",
                p.agent.model
            )));
        }
        return None;
    }
    let top = levels_of(p, &p.agent.model).and_then(ca_llm::thinking::top).map(ca_llm::Thinking::Level);
    Some(ca_agent::team::Team::new(top, agents))
}

/// The level of thinking fitted to the model in force, once it changed (see [`fitted`]).
/// A level no level of the model reaches (it offers none: its provider is sent none) is the model's own, so that
/// none is said to be in force. Other levels stay as set, the model's levels being fitted only when it is switched to.
pub fn fit_unreached(p: &mut Prepared) {
    if levels_of(p, &p.agent.model).is_some_and(<[_]>::is_empty) {
        p.agent.thinking = ca_llm::Thinking::Default;
    }
}

pub fn fit_thinking(p: &mut Prepared) {
    p.agent.thinking = fitted(&p.agent.thinking, levels_of(p, &p.agent.model));
}

/// A level fitted to a model that offers `levels`: one it does not offer is the nearest lower one it does (Off, or a
/// level of a model that offers none: the model's own). A model whose levels are not known keeps it.
pub fn fitted(t: &ca_llm::Thinking, levels: Option<&[ca_llm::thinking::Level]>) -> ca_llm::Thinking {
    let Some(levels) = levels else { return t.clone() };
    let words = ca_llm::thinking::words(levels);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match t {
        ca_llm::Thinking::Off if !words.contains(&"off") => ca_llm::Thinking::Default,
        ca_llm::Thinking::Level(l) => {
            ca_llm::thinking::nearest(l, &words).map(ca_llm::Thinking::Level).unwrap_or_default()
        }
        t => t.clone(),
    }
}

/// What `/thinking LEVEL` takes for the model in force (see [`level_for`]).
pub fn thinking_for(p: &Prepared, word: &str) -> Result<ca_llm::Thinking, String> {
    level_for(word, &p.agent.model, levels_of(p, &p.agent.model))
}

/// A level typed for `model`, which offers `levels`: the level, or why not (the levels it offers). Default and Off
/// are always taken; any other word must be one of its levels (of the usual ones, where they are not known).
pub fn level_for(
    word: &str,
    model: &str,
    levels: Option<&[ca_llm::thinking::Level]>,
) -> Result<ca_llm::Thinking, String> {
    let t = ca_llm::Thinking::parse(word.trim());
    let ca_llm::Thinking::Level(l) = &t else { return Ok(t) };
    let offered: Vec<String> = match levels {
        Some(levels) => ca_llm::thinking::words(levels),
        None => ["off", "low", "medium", "high", "xhigh", "max"].iter().map(|w| w.to_string()).collect(),
    };
    if offered.contains(l) {
        return Ok(t);
    }
    let mut all = vec!["default".to_string()];
    all.extend(offered);
    Err(format!("{model} offers no thinking level {l}: {}.", all.join(", ")))
}

/// A settings file's `hooks`, read as JSONC; none when it has none (or is not there).
fn hooks_in(file: &std::path::Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(file).ok()?;
    let v = ca_settings::jsonc::parse(&text).ok()?;
    v.get("hooks").filter(|h| h.as_object().is_some_and(|o| !o.is_empty())).cloned()
}

/// The project's hooks as it declares them: `.code-arena/settings.json`'s, and the named agents' (`.NAME/settings.json`
/// and `.NAME/settings.local.json`), by file.
pub fn project_hooks(root: &std::path::Path, agents: &ca_core::compat::Agents) -> serde_json::Value {
    let mut by = serde_json::Map::new();
    let mut files = vec![".code-arena/settings.json".to_string()];
    for f in agents.folders() {
        files.push(format!("{f}/settings.json"));
        files.push(format!("{f}/settings.local.json"));
    }
    for rel in files {
        if let Some(h) = hooks_in(&root.join(&rel)) {
            by.insert(rel, h);
        }
    }
    serde_json::Value::Object(by)
}

/// The session's hooks: the person's (Code Arena's settings, the `~/.NAME/settings.json` of the agents their own
/// settings name) always; the project's when trusted as they are. What to say of them.
fn load_hooks(
    app: &App,
    root: &std::path::Path,
    cwd: &std::path::Path,
    session: &str,
) -> (ca_agent::hooks::Hooks, Vec<String>) {
    let mut list = Vec::new();
    let mut said = Vec::new();
    let mut add = |v: &serde_json::Value, from: &str| {
        let (h, problems) = ca_agent::hooks::parse(v, from);
        list.extend(h);
        said.extend(problems);
    };
    if let Some(h) = hooks_in(&app.paths.settings_file()) {
        add(&h, "your settings.json");
    }
    let agents = app.agents();
    // The home's run only for the agents the person named: a project's settings cannot turn them on.
    if let Some(home) = &app.home {
        for f in app.persons_agents().folders() {
            if let Some(h) = hooks_in(&home.join(&f).join("settings.json")) {
                add(&h, &format!("your ~/{f}/settings.json"));
            }
        }
    }
    // Plugins you enabled: yours, as your own settings are.
    let (plugins, persons) = plugins_in_use(app);
    let mut held = Vec::new();
    for p in plugins {
        if let Some(h) = crate::plugins::hooks(&p, &persons) {
            // Only while the plugin is as you trusted it: a changed script asks again.
            match crate::plugins::untrusted_said(&app.paths.data, &p) {
                None => add(&h, &format!("the plugin {}", p.name)),
                Some(why) => held.push(why),
            }
        } else if let Some(why) = crate::catalogue::text_held_said(&app.paths.data, &p) {
            held.push(why);
        }
    }
    let project = project_hooks(root, &agents);
    if project.as_object().is_some_and(|o| !o.is_empty()) {
        if ca_agent::hooks::trusted(&app.paths.data, root, &crate::hook_trust::subject(root, &project)) {
            for (file, h) in project.as_object().into_iter().flatten() {
                add(h, &format!("the project's {file}"));
            }
        } else {
            said.push("This project has hooks that do not run until you trust them: /hooks shows them and the scripts they run with each hash, /hooks trust runs them.".into());
        }
    }
    // The person's agents too: their home's hooks name the folder their way, whatever the project names.
    let mut project_vars = agents.variables("PROJECT_DIR");
    for v in app.persons_agents().variables("PROJECT_DIR") {
        if !project_vars.contains(&v) {
            project_vars.push(v);
        }
    }
    said.extend(held);
    (ca_agent::hooks::Hooks { list, cwd: cwd.to_path_buf(), session: session.to_string(), project_vars }, said)
}

/// The plugins in use, and the agents they are read with: those the person enabled, read with the agents the person
/// names. A project's files enable none, nor make another plugin answer to an enabled one's name (by the manifest of
/// an agent only the project names).
pub fn plugins_in_use(app: &App) -> (Vec<crate::plugins::Plugin>, ca_core::compat::Agents) {
    let agents = app.persons_agents();
    let names: Vec<String> = serde_json::from_value(app.settings.persons(&schema::PLUGINS)).unwrap_or_default();
    (crate::plugins::enabled(&app.paths.data, &names, &agents), agents)
}

/// What is said of the agents only the project names that have hooks or a status line in the home: they do not run,
/// and how to turn them on.
fn left_off(app: &App) -> Vec<String> {
    let Some(home) = &app.home else { return Vec::new() };
    let theirs = app.persons_agents();
    let mut said = Vec::new();
    for name in app.agents().0.into_iter().filter(|n| !theirs.0.contains(n)) {
        let folder = format!(".{name}");
        let hooks = hooks_in(&home.join(&folder).join("settings.json")).is_some();
        let line = crate::statusline::own(app).is_none() && crate::statusline::of_home(home, &folder).is_some();
        let what = match (hooks, line) {
            (true, true) => "hooks and status line",
            (true, false) => "hooks",
            (false, true) => "status line",
            (false, false) => continue,
        };
        said.push(format!(
            "This project's settings name {name:?} in compat.agents: the {what} in your ~/{folder}/settings.json stay off. To turn them on, add {name:?} to compat.agents in your own settings.json."
        ));
    }
    said
}

/// The folders commands, skills, sub-agents and output styles are read from: the project's, yours, the plugins you
/// enabled, the extensions you trusted, Arena's and the built-in ones.
pub fn library_sources(app: &App, root: &std::path::Path) -> Vec<ca_agent::library::Source> {
    let agents = app.agents();
    let mut sources =
        ca_agent::library::sources(root, &app.paths.config, app.home.as_deref(), Some(&app.paths.data), &agents);
    let at = sources.iter().position(|s| s.label == "Arena's").unwrap_or(sources.len());
    // One from a catalogue only while it is as they trusted it: its text is a stranger's too.
    let used = plugins_in_use(app).0.into_iter().filter(|p| !crate::catalogue::held(&app.paths.data, p));
    for (n, p) in used.enumerate() {
        sources.insert(at + n, ca_agent::library::Source { label: format!("the plugin {}", p.name), dir: p.root });
    }
    // The extensions whose skills, prompt files and custom agents the person trusted, after the plugins.
    let at = sources.iter().position(|s| s.label == "Arena's").unwrap_or(sources.len());
    for (n, (id, dir)) in
        crate::ide_extensions::agent_sources(&app.paths.data.join("extensions")).into_iter().enumerate()
    {
        sources.insert(at + n, ca_agent::library::Source { label: format!("the extension {id}"), dir });
    }
    sources
}

/// Built-in skills an Arena admin turned off, as Arena last said.
pub(crate) fn arena_off(data: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(ca_agent::library::arena_dir(data).join("off.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Arena's skills, kept for this session and the next (read at each message, so they are used as soon as they come).
fn refresh_arena_skills(app: &App, notices: &Notices) {
    if !app.connection.signed_in() {
        return;
    }
    let Ok(arena) = app.arena() else { return };
    let data = app.paths.data.clone();
    let builtin = app.settings.bool(&schema::BUILTIN_SKILLS);
    let notices = notices.clone();
    tokio::spawn(async move { keep_arena_skills(arena, data, builtin, notices).await });
}

/// Arena's settings as they change while a session runs: its stamp (`GET /settings`) asked every 30 s, and when it
/// moved, Arena's skills read again (they are used from the next message) and the person told.
pub fn watch_arena_settings(app: &App, notices: &Notices) -> Option<tokio::task::JoinHandle<()>> {
    if app.edition() != ca_settings::Edition::Managed {
        return None;
    }
    let arena = app.arena().ok()?;
    let builtin = app.settings.bool(&schema::BUILTIN_SKILLS);
    Some(watch_settings(arena, app.paths.data.clone(), builtin, notices.clone(), || {}))
}

/// The watch of [`watch_arena_settings`] for one Arena, `changed` called once its skills are read again (the IDE
/// then tells its windows, and gives them the models and the library as they are now).
pub fn watch_settings(
    arena: ca_arena::ArenaClient,
    data: std::path::PathBuf,
    builtin: bool,
    notices: Notices,
    changed: impl Fn() + Send + 'static,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut last = arena.settings_stamp().await;
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let now = arena.settings_stamp().await;
            if now.is_some() && now != last {
                if last.is_some() {
                    if let Ok(mut n) = notices.lock() {
                        n.push((
                            false,
                            "Arena's settings changed: its skills are read again, and used from your next message."
                                .into(),
                        ));
                    }
                    keep_arena_skills(arena.clone(), data.clone(), builtin, notices.clone()).await;
                    changed();
                }
                last = now;
            }
        }
    })
}

/// Laya as Arena has it: a reading in 3 seconds or none, and none from then on once the server says it has no
/// Laya.
struct ArenaLaya {
    arena: ca_arena::ArenaClient,
    cwd: String,
    missing: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait]
impl ca_agent::CommandCheck for ArenaLaya {
    async fn check(&self, command: &str) -> Option<ca_agent::Risk> {
        use std::sync::atomic::Ordering;
        if self.missing.load(Ordering::Relaxed) {
            return None;
        }
        let read = tokio::time::timeout(Duration::from_secs(3), self.arena.laya_check(command, &self.cwd)).await;
        match read {
            Ok(Ok(Some(r))) => {
                Some(ca_agent::Risk { destructive: r.destructive, outside: r.outside, network: r.network })
            }
            Ok(Ok(None)) => {
                self.missing.store(true, Ordering::Relaxed);
                None
            }
            _ => None,
        }
    }
}

/// Arena's skills read and kept (with the names of those that are the person's own, in `mine.json`, for the Skills
/// view), and the built-in ones written again without those an admin turned off.
pub(crate) async fn keep_arena_skills(
    arena: ca_arena::ArenaClient,
    data: std::path::PathBuf,
    builtin: bool,
    notices: Notices,
) {
    {
        let Ok(Ok(got)) = tokio::time::timeout(Duration::from_secs(15), arena.skills()).await else { return };
        let mine: Vec<&str> = got.skills.iter().filter(|k| k.mine).map(|k| k.name.as_str()).collect();
        let mine = serde_json::to_string(&mine).unwrap_or_default();
        let skills: Vec<(String, std::collections::BTreeMap<String, String>)> =
            got.skills.into_iter().map(|k| (k.name, k.files)).collect();
        match ca_agent::library::keep_arena(&data, &skills) {
            Ok(problems) => {
                if let Ok(mut n) = notices.lock() {
                    n.extend(problems.into_iter().map(|p| (true, p)));
                }
            }
            Err(e) => {
                if let Ok(mut n) = notices.lock() {
                    n.push((true, format!("Arena's skills could not be kept: {e}")));
                }
            }
        }
        let _ = std::fs::write(
            ca_agent::library::arena_dir(&data).join("off.json"),
            serde_json::to_string(&got.off).unwrap_or_default(),
        );
        let _ = std::fs::write(ca_agent::library::arena_dir(&data).join("mine.json"), mine);
        let _ = ca_agent::library::keep_builtin(&data, &got.off, builtin);
    }
}

/// What `/recap` asks beside the conversation.
pub const RECAP_QUESTION: &str = "(Code Arena: the person asks for a recap, beside the conversation: it is not kept, and \
you call no tool and change nothing.) In a few short lines, recap this session for someone coming back to it: what \
was asked, what was done, and what is left or waiting on them. Say only what the conversation shows.";

/// What `/btw QUESTION` asks beside the conversation.
pub fn side_words(question: &str) -> String {
    format!(
        "(Code Arena: a question on the side, beside the conversation: it is not kept, and you call no tool and change \
         nothing. Answer briefly from what the conversation shows.)\n\n{question}"
    )
}

/// [`begin_turn`] for a person's message, then what goes before it: what is remembered that matters to it (a few
/// hundred tokens at most), and after a long turn the reminder to keep what it worked out. The memories are asked for
/// while the sync begins the turn, so Arena's recall and the sync's round trips are waited for side by side, not one
/// after the other; the notes are added once the sync is done, as before.
///
/// The person's `UserPromptSubmit` hooks see the message first: one they block is not recalled against nor sent to a
/// chat, and its turn says why (the hooks are not run again).
pub async fn begin_message_turn(p: &mut Prepared, ui: crate::ui::Ui, message: &str) {
    if p.agent.check_prompt(message).await {
        return;
    }
    // Benchmark mode reads no memory, this machine's files included: nothing is recalled into the prompt.
    if crate::bench::on() {
        begin_turn(p, ui, message).await;
        noted_before_message(p, None);
        return;
    }
    let memory = p.memory.clone();
    let ((), recalled) = tokio::join!(begin_turn(p, ui, message), memory.recall(message, 1_500));
    noted_before_message(p, recalled);
}

fn noted_before_message(p: &mut Prepared, recalled: Option<String>) {
    let reports: Vec<String> = p.loop_reports.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
    for r in reports {
        p.agent.note(r);
    }
    if let Some(note) = recalled {
        p.agent.note(note);
    }
    if std::mem::take(&mut p.nudge) {
        p.agent.note("(Code Arena: the last turn was a long one. If it worked out a way of doing something worth doing again, keep it as a skill with skill_save; a lasting fact about this project, with remember_project.)".into());
    }
}

/// What `/memory` and `/remember` do.
pub async fn memory_command(p: &mut Prepared, name: &str, rest: &str, ui: crate::ui::Ui) -> String {
    let m = p.memory.clone();
    if m.denied() {
        return ca_memory::DENIED.into();
    }
    if name == "/remember" {
        let (person, text) = match rest.strip_prefix("--person") {
            Some(t) => (true, t.trim()),
            None => (false, rest),
        };
        return match m.remember(person, text, "fact").await {
            Ok((true, place)) => format!("Remembered {place}."),
            Ok((false, place)) => format!("Already remembered {place}."),
            Err(e) => e,
        };
    }
    if let Some(said) = crate::memory_cmds::run(&p.memory, p.agent.ctx.workspace.root(), rest, ui).await {
        return said;
    }
    if let Some(n) = rest.strip_prefix("forget").map(str::trim) {
        return match n.parse::<usize>() {
            Ok(n) => match m.forget(n).await {
                Ok(t) => format!("Forgot: {t}"),
                Err(e) => e,
            },
            Err(_) => "/memory forget N: the number /memory gives it.".into(),
        };
    }
    let all = m.listed();
    let mut out = vec![if m.online() {
        format!("Arena's memory (the web chat's too), for {}:", m.project_key)
    } else {
        "Kept on this machine (it goes to Arena when Code Arena next reaches it):".into()
    }];
    if all.is_empty() {
        out.push(ui.dim("  nothing yet: the agent keeps what a later session should know with remember, and you with /remember TEXT."));
    }
    for (i, (_, scope, text)) in all.iter().enumerate() {
        out.push(format!("{:>3}. {text}  {}", i + 1, ui.dim(&format!("({scope})"))));
    }
    out.push(ui.dim("/memory forget N forgets one; /memory search WORDS, stats, export [FILE.md] and import FILE.md look at all of it; /remember TEXT keeps one for this project (/remember --person TEXT for every project)."));
    out.join("\n")
}

/// What the model reads, from the session's store again (after the web's messages came in).
pub fn reload_history(p: &mut Prepared) {
    let Ok(store) = p.store.lock() else { return };
    let _ = read_again(&mut p.agent, &store, &p.session);
}

/// The agent reads session `id` as `store` keeps it: what the model reads (its summary a note of Code Arena's), and
/// the ids of every call kept, so that a new call takes none of them.
fn read_again(agent: &mut Agent, store: &Store, id: &str) -> anyhow::Result<()> {
    let (history, _) = model_history(store, id)?;
    agent.call_ids.extend(store.call_ids(id).unwrap_or_default());
    // The copies of what cut turns wrote are the turn's before them, as the store has them now.
    crate::undo_store::cut(&agent.ctx.checkpoints, store, id);
    agent.notes =
        history.iter().enumerate().map(|(i, m)| i == 0 && m.content.starts_with(ca_agent::EARLIER_PART)).collect();
    // What a schedule's run was given stands in its message, which nobody typed.
    if history.iter().any(|m| m.role == ca_llm::Role::User && crate::schedules::given::is_given(&m.content)) {
        agent.policy.outside_text();
    }
    agent.history = history;
    // The plain summary was of the history just replaced.
    agent.plain_summary = None;
    agent.restore_opening();
    Ok(())
}

/// The plan as the terminal shows it.
pub fn render_plan(plan: &ca_tools::plan::Plan, ui: crate::ui::Ui) -> String {
    use ca_tools::plan::{BLOCKED, DOING, DONE, PROPOSED};
    if plan.is_empty() {
        return ui.dim("(no plan)");
    }
    let mut lines = vec![format!(
        "{}{}{}",
        ui.bold(&plan.title),
        ui.dim(&format!("  {}/{} done", plan.done(), plan.steps.len())),
        if plan.review.as_deref() == Some(PROPOSED) { ui.yellow("  proposed") } else { String::new() }
    )];
    if let Some(g) = &plan.goal {
        lines.push(ui.dim(g));
    }
    for s in &plan.steps {
        let mark = match s.status.as_str() {
            DONE => ui.green("☒ "),
            DOING => ui.yellow("◐ "),
            BLOCKED => ui.red("⊘ "),
            _ => "☐ ".into(),
        };
        let title = match s.status.as_str() {
            DONE => ui.dim(&s.title),
            DOING => ui.bold(&s.title),
            _ => s.title.clone(),
        };
        let check = match &s.check {
            None => String::new(),
            Some(c) => {
                let c: String = c.replace('\n', " ").chars().take(60).collect();
                format!(
                    "{}{}",
                    ui.dim(&format!("  ✓ {c}")),
                    match s.check_result.as_deref() {
                        Some("passed") => ui.green(" passed"),
                        Some("failed") => ui.red(" failed"),
                        _ => String::new(),
                    }
                )
            }
        };
        lines.push(format!("{mark}{}. {title}{check}", s.number));
        if let Some(l) = s.proof_line() {
            lines.push(ui.dim(&format!("     {l}")));
        }
        if let Some(i) = &s.impact {
            for l in i.lines() {
                lines.push(ui.dim(&format!("     impact: {l}")));
            }
        }
    }
    if let Some(c) = plan.critique.as_deref().filter(|c| !c.is_empty()) {
        lines.push(ui.yellow("A second reading said:"));
        for l in c.lines() {
            lines.push(ui.dim(&format!("  {l}")));
        }
    }
    lines.join("\n")
}

/// `/plan approve | approve ask | change N what | another why | reject why`: the person's review of the plan the agent
/// proposed in plan mode. The plan and the mode change here; what comes back is said to the agent as the person's next
/// message.
pub fn review_plan(p: &mut Prepared, action: &str, rest: &str) -> Result<String, String> {
    use ca_tools::plan::{APPROVED, PROPOSED};
    let plan = p.agent.ctx.plan.get();
    if plan.review.as_deref() != Some(PROPOSED) || plan.is_empty() {
        return Err("There is no plan waiting for its review: in plan mode (/mode plan) the agent proposes one.".into());
    }
    // The person may have edited the plan's file: what they changed is read before anything is approved.
    let reloaded = match (action, p.agent.ctx.plan.file()) {
        ("approve", Some(f)) => {
            f.reload_if_changed(&p.agent.ctx.plan).map_err(|e| format!("{e} Nothing is approved."))?
        }
        _ => None,
    };
    let plan = if reloaded.is_some() { p.agent.ctx.plan.get() } else { plan };
    let words = rest.trim();
    let why = if words.is_empty() {
        ".".to_string()
    } else {
        format!(": {words}{}", if words.ends_with(['.', '!', '?']) { "" } else { "." })
    };
    match action {
        "approve" => {
            let ask = words.eq_ignore_ascii_case("ask");
            set_mode(p, if ask { ca_agent::Mode::Ask } else { ca_agent::Mode::AutoEdit });
            let mut approved = plan;
            approved.review = Some(APPROVED.into());
            p.agent.ctx.plan.set(approved);
            let edited = reloaded.map(|r| format!("{r} ")).unwrap_or_default();
            Ok(format!(
                "{edited}I approve the plan. Carry it out now, step by step: mark a step doing as you start it, run its check when it is done, mark it done only once the check passed, and change the plan (saying why) when something turns out otherwise."
            ))
        }
        "change" => {
            let (n, what) = words.split_once(char::is_whitespace).unwrap_or((words, ""));
            let n: u32 = n.trim_start_matches('#').parse().map_err(|_| {
                let have: Vec<String> = plan.steps.iter().map(|s| s.number.to_string()).collect();
                format!("Say which step to change: one of {}.", have.join(", "))
            })?;
            let step = plan.steps.iter().find(|s| s.number == n).ok_or_else(|| format!("The plan has no step {n}."))?;
            if what.trim().is_empty() {
                return Err(format!("Say what should change in step {n}."));
            }
            p.said_words = Some(what.trim().to_string());
            Ok(format!("Change step {n} of the plan ({}): {}\n\nThen propose the plan again.", step.title, what.trim()))
        }
        "another" => {
            p.said_words = Some(words.to_string());
            Ok(format!("Propose another way to do this{why} Make the plan again with the plan tool."))
        }
        "reject" => {
            p.said_words = Some(words.to_string());
            p.agent.ctx.plan.set(ca_tools::plan::Plan::default());
            Ok(format!("I reject the plan{why} Do not carry it out; I will say what to do next."))
        }
        _ => Err("A plan's review is approve, approve ask, change N, another or reject.".into()),
    }
}

/// `/plan undo N`: the files as they were before step N began (and before every step begun after it), those steps to do
/// again; the agent is told. What commands changed is not undone, and a file changed since the agent wrote it is left
/// unless `changed` says otherwise.
pub fn undo_step(p: &mut Prepared, n: u32, changed: Changed) -> Result<String, String> {
    let Some((steps, r)) = p.agent.ctx.checkpoints.undo_step(n, changed) else {
        let begun = p.agent.ctx.checkpoints.steps();
        return Err(if begun.is_empty() {
            "No step has begun in this run: there is nothing to undo.".into()
        } else {
            let b: Vec<String> = begun.iter().map(u32::to_string).collect();
            format!("Step {n} has not begun in this run: steps {} have.", b.join(", "))
        });
    };
    let mut plan = p.agent.ctx.plan.get();
    for s in plan.steps.iter_mut().filter(|s| steps.contains(&s.number)) {
        s.status = ca_tools::plan::TODO.into();
        s.check_result = None;
        s.check_output = None;
        s.checked_at = None;
        (s.proof, s.shown) = (None, None);
    }
    p.agent.ctx.plan.set(plan);
    let ws = &p.agent.ctx.workspace;
    let files: Vec<String> = r.put_back.iter().chain(&r.removed).map(|f| ws.display(f)).collect();
    let nums: Vec<String> = steps.iter().map(u32::to_string).collect();
    let said = format!(
        "I undid step{} {} of the plan: {}{} What commands changed is not undone. The steps are to do again.",
        if steps.len() == 1 { "" } else { "s" },
        nums.join(", "),
        match files.len() {
            0 if r.kept.is_empty() && r.failed.is_empty() => "no file had been written since it began.".to_string(),
            0 => "no file was put back.".to_string(),
            1 => format!("{} is as before it began.", files[0]),
            _ => format!("{} are as before it began.", files.join(", ")),
        },
        {
            let mut more = String::new();
            if !r.kept.is_empty() {
                let kept: Vec<String> = r.kept.iter().map(|f| ws.display(f)).collect();
                more.push_str(&format!(" Left as now, changed since the agent wrote them: {}.", kept.join(", ")));
            }
            if !r.failed.is_empty() {
                let f: Vec<String> = r.failed.iter().map(|(p, e)| format!("{} ({e})", ws.display(p))).collect();
                more.push_str(&format!(" Not put back: {}.", f.join(", ")));
            }
            more
        }
    );
    p.agent.note(format!("(Code Arena: {said})"));
    if r.kept.is_empty() {
        return Ok(said);
    }
    let how = format!("/plan undo {n} overwrite puts back {} too.", if r.kept.len() == 1 { "it" } else { "them" });
    Ok(format!("{said} {how}"))
}

/// A plan an earlier session of this folder left unfinished.
#[derive(Debug, Clone)]
pub struct Left {
    /// The session that left it.
    pub session: String,
    /// When that session was last worked in (milliseconds since 1970).
    pub updated: i64,
    pub plan: ca_tools::plan::Plan,
}

/// What holds a session open: this process (its id and start, as a schedule's run is told).
pub fn holder() -> String {
    serde_json::to_string(&crate::schedules::Proc::of(std::process::id())).unwrap_or_default()
}

/// How long a session held by a process this system cannot tell from one that ended (Windows) reads as open after
/// it was last worked in: one whose process was killed, and so did not let go of it, holds its plan back no longer
/// than this; one left open and idle longer reads as not open.
const HELD_UNTOLD_MS: i64 = 6 * 3600 * 1000;

/// The holder is a process that runs still, the session last worked in at `updated` (milliseconds since 1970).
pub fn holder_runs(held: &str, updated: i64) -> bool {
    let Ok(p) = serde_json::from_str::<crate::schedules::Proc>(held) else { return false };
    held_open(p.alive(), updated, chrono::Utc::now().timestamp_millis())
}

/// A session held: open while its process runs, or, where that cannot be told, for [`HELD_UNTOLD_MS`] after it was
/// last worked in.
fn held_open(alive: Option<bool>, updated: i64, now: i64) -> bool {
    alive.unwrap_or(now - updated < HELD_UNTOLD_MS)
}

/// The sessions this process holds, one entry for each [`Hold`] it has, with the store each is kept in.
static HOLDS: Mutex<Vec<(String, Arc<Mutex<Store>>)>> = Mutex::new(Vec::new());

/// This process's hold on a session: let go of when the last hold of it here is dropped (the process ends in order,
/// or moves to another session), or as the process is ended by a signal ([`let_go_all`]). A process killed lets go
/// of nothing: its liveness is looked at too ([`holder_runs`]).
pub struct Hold {
    store: Arc<Mutex<Store>>,
    session: String,
}

impl Hold {
    /// The session held by this process, which lets go of any other it held.
    pub fn take(store: &Arc<Mutex<Store>>, session: &str) -> Hold {
        if let Ok(s) = store.lock() {
            let _ = s.hold(session, Some(&holder()));
            // For the list of all sessions: what it does is said by this process from now on.
            if let Some(file) = s.file() {
                ca_session::live::open(&ca_session::live::folder(&file), session);
            }
        }
        HOLDS.lock().unwrap_or_else(|e| e.into_inner()).push((session.to_string(), store.clone()));
        Hold { store: store.clone(), session: session.to_string() }
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        let last = {
            let mut held = HOLDS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(i) = held.iter().position(|(s, _)| *s == self.session) {
                held.remove(i);
            }
            !held.iter().any(|(s, _)| *s == self.session)
        };
        if last {
            ca_session::live::close(&self.session);
            if let Ok(s) = self.store.lock() {
                let _ = s.let_go(&self.session, &holder());
            }
        }
    }
}

/// Whether this process holds the session.
pub fn held_here(session: &str) -> bool {
    HOLDS.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(s, _)| s == session)
}

/// The process is about to end by a signal, where nothing is dropped: it lets go of every session it holds (a store
/// in use elsewhere at that moment is passed over).
pub fn let_go_all() {
    ca_session::live::close_all();
    let held = std::mem::take(&mut *HOLDS.lock().unwrap_or_else(|e| e.into_inner()));
    for (session, store) in held {
        if let Ok(s) = store.try_lock() {
            let _ = s.let_go(&session, &holder());
        }
    }
}

/// The plan an earlier session of `folder` left, for `session` while its own plan (`own`) is empty: the latest
/// unfinished plan of a session no running process holds (`runs` tells, by its holder and when it was last worked in), past those done or not to be read. A plan
/// another session carried on is that session's, not left. `offer`: for the offer, which stops at the plan this
/// session set aside (dismissed, or carried on and cleared), and so at those older than it; `/plan resume` takes it
/// all the same. `Err` says why there is none, as the latest plan not held is.
pub fn plan_left_in(
    store: &Store,
    folder: &str,
    session: &str,
    own: &ca_tools::plan::Plan,
    offer: bool,
    runs: &dyn Fn(&str, i64) -> bool,
) -> Result<Left, String> {
    if !own.is_empty() {
        return Err("This session has a plan of its own: /plan shows it.".into());
    }
    let left = store.plans_left(folder, session).map_err(|e| e.to_string())?;
    let held = |l: &ca_session::PlanLeft| l.held.as_deref().is_some_and(|h| runs(h, l.updated));
    let open = left.iter().any(held);
    let set_aside = if offer { store.plan_left_off(session).ok().flatten() } else { None };
    let mut why: Option<String> = None;
    for l in left.into_iter().filter(|l| !held(l)) {
        if set_aside.as_deref() == Some(l.session.as_str()) {
            return Err(why.unwrap_or_else(|| "This session set the plan left aside.".into()));
        }
        let not = match serde_json::from_str::<ca_tools::plan::Plan>(&l.plan) {
            Err(e) => format!("The plan left could not be read: {e}"),
            Ok(plan) if plan.is_empty() || plan.done() == plan.steps.len() => {
                "The plan the last session left is done: nothing to carry on.".into()
            }
            Ok(plan) => return Ok(Left { session: l.session, updated: l.updated, plan }),
        };
        why.get_or_insert(not);
    }
    Err(why.unwrap_or_else(|| {
        if open {
            "The plan left here is in a session open now: carry it on there.".into()
        } else {
            "No earlier session of this folder left a plan.".into()
        }
    }))
}

/// The plan an earlier session of this folder left unfinished, offered while this session has none of its own (it is
/// not carried on by itself).
pub fn plan_left(p: &Prepared) -> Option<Left> {
    let s = p.store.lock().ok()?;
    plan_left_in(&s, &p.folder, &p.session, &p.agent.ctx.plan.get(), true, &holder_runs).ok()
}

/// The line that offers it in the terminal.
pub fn plan_left_line(left: &Left) -> String {
    format!(
        "An earlier session left a plan in progress here: \u{201c}{}\u{201d}, {} of {} steps done. Carry on with the plan: /plan resume.",
        left.plan.title,
        left.plan.done(),
        left.plan.steps.len()
    )
}

/// The offer of the plan left set aside in this session: not made again here (`/plan resume` still takes it).
pub fn dismiss_plan_left(store: &Store, session: &str, from: &str) -> Result<(), String> {
    store.set_plan_left_off(session, from).map_err(|e| e.to_string())
}

/// The plan an earlier session of `folder` left, taken by `session` (its own plan `own` empty): not offered again
/// there, and the session that left it no longer offers it, since the copy `session` keeps is the plan from now on.
pub fn take_plan_left(
    store: &Store,
    folder: &str,
    session: &str,
    own: &ca_tools::plan::Plan,
    runs: &dyn Fn(&str, i64) -> bool,
) -> Result<Left, String> {
    let left = plan_left_in(store, folder, session, own, false, runs)?;
    store.plan_taken(&left.session, session).map_err(|e| format!("The plan left could not be taken: {e}"))?;
    dismiss_plan_left(store, session, &left.session)?;
    Ok(left)
}

/// `/plan resume`, `code-arena --plan`: the plan an earlier session of this folder left, carried on here; the agent is
/// told where it stands and to see what that session changed before going on.
pub fn resume_plan(p: &mut Prepared) -> Result<String, String> {
    let left = {
        let s = p.store.lock().map_err(|_| "The session store is not to be read now.".to_string())?;
        take_plan_left(&s, &p.folder, &p.session, &p.agent.ctx.plan.get(), &holder_runs)?
    };
    let (plan, updated) = (left.plan, left.updated);
    let when = chrono::DateTime::from_timestamp_millis(updated)
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default();
    let (done, total) = (plan.done(), plan.steps.len());
    p.agent.note(format!(
        "(Code Arena: the plan an earlier session of this folder left ({when}) is carried on here, {done} of {total} steps done:\n\n{}\n\nBefore going on, see what that session changed (git status, git log, the files of the step that was doing), then carry on from the step that stands next.)",
        plan.text()
    ));
    let title = plan.title.clone();
    p.agent.ctx.plan.set(plan);
    Ok(format!("Carried on: \"{title}\" from the session of {when}, {done} of {total} steps done."))
}

/// Says what waited, as the person reads it between turns.
pub fn say_notices(notices: &Notices, ui: crate::ui::Ui) {
    let lines: Vec<(bool, String)> = notices.lock().map(|mut n| std::mem::take(&mut *n)).unwrap_or_default();
    for (problem, line) in lines {
        ui.say(&if problem { ui.yellow(&line) } else { ui.dim(&line) });
    }
}

/// How a turn ended, kept beside its request (`details.ended`, with `error` for a failed one): the faces say it
/// again when the thread is read back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended<'a> {
    Ok,
    Failed(&'a str),
    /// The person stopped it.
    Stopped,
    /// Code Arena ended (closed, or was killed) before the turn did.
    Interrupted,
}

/// What a request's `ended` says while its turn runs.
const OPEN: &str = "running";

fn mark_turn(store: &Store, session: &str, seq: i64, ended: &serde_json::Value) {
    let mut fields = serde_json::Map::new();
    fields.insert("ended".into(), ended.clone());
    let _ = store.merge_details(session, seq, &fields);
}

/// The session's last turn's request, when that turn is still open: its place.
pub(crate) fn open_turn(store: &Store, session: &str) -> Option<i64> {
    let page = store.page(session, 1, None).ok()?;
    let request = page.messages.first().filter(|m| m.message.role == ca_llm::Role::User)?.seq;
    let details = store.details(session, request).ok()?.remove(&request)?;
    (details["ended"] == OPEN).then_some(request)
}

/// How the last turn's calls went, kept with each one's result (`details`: `began`, `ms` and, where there is any,
/// `asked_ms`, with `status` for one that did not end well), and who let it run or refused it (`by`, a fixed word, and
/// `by_words`, for a person): what `code-arena trace` draws, and the opened call of a thread read back.
fn keep_call_times(store: &Store, session: &str) {
    let went = ca_agent::call_times::take(session);
    let words = ca_agent::call_times::take_words(session);
    if went.is_empty() {
        return;
    }
    let Ok(page) = store.page(session, 1, None) else { return };
    let mut kept = Vec::new();
    for m in &page.messages {
        let Some(id) = m.message.tool_call_id.as_ref() else { continue };
        let Some(w) = went.get(id) else { continue };
        let mut fields = serde_json::Map::new();
        fields.insert("began".into(), json!(w.began));
        fields.insert("ms".into(), json!(w.ms));
        if w.asked_ms > 0 {
            fields.insert("asked_ms".into(), json!(w.asked_ms));
        }
        if let Some(s) = w.status {
            fields.insert("status".into(), json!(s));
        }
        if let (Some(word), Some(line)) = (w.decided, words.get(id)) {
            fields.insert("by".into(), json!(word));
            fields.insert("by_words".into(), json!(line));
        }
        kept.push((m.seq, fields));
    }
    let _ = store.merge_details_of(session, &kept);
}

/// Keeps how the session's last turn ended beside its request, when that turn is open: one that already ended (a
/// hook blocked the next request before it was kept) or that never was (taken in from Arena) is left as it is.
/// The request's place when it was open (none: this turn kept no request).
pub fn end_turn(store: &Store, session: &str, ended: Ended<'_>) -> Option<i64> {
    ca_session::live::working(session, false);
    keep_call_times(store, session);
    let request = open_turn(store, session)?;
    let mut fields = serde_json::Map::new();
    let (word, error) = match ended {
        Ended::Ok => ("ok", None),
        Ended::Failed(e) => ("failed", Some(e)),
        Ended::Stopped => ("stopped", None),
        Ended::Interrupted => ("interrupted", None),
    };
    fields.insert("ended".into(), json!(word));
    fields.insert("error".into(), error.map_or(serde_json::Value::Null, |e| json!(e)));
    store.merge_details(session, request, &fields).is_ok().then_some(request)
}

/// What the turn just ended used, its time however it ended, by its request as `end_turn` gave it: kept on its last
/// answer, or beside its request when the model said nothing in it (stopped at once), so a thread read back shows it
/// either way. A turn that kept no request (a hook blocked it, or it was stopped before) keeps nothing: the answer
/// before it is another turn's.
pub fn keep_usage(store: &Store, session: &str, request: Option<i64>, usage: &serde_json::Value) {
    // The speed its calls measured (the first token, tokens a second, thinking) goes with it, as optional fields.
    let mut usage = usage.clone();
    ca_llm::metrics::take(session).put(&mut usage);
    let usage = &usage;
    let Some(request) = request else { return };
    if crate::telemetry::on() {
        let ended = store.details(session, request).ok().and_then(|mut d| d.remove(&request));
        let ended = ended.as_ref().and_then(|d| d["ended"].as_str());
        crate::telemetry::turn_ended(session, request, usage, ended);
    }
    if store.set_usage(session, request, usage).unwrap_or(false) {
        return;
    }
    let mut fields = serde_json::Map::new();
    fields.insert("usage".into(), usage.clone());
    let _ = store.merge_details(session, request, &fields);
}

/// What a turn of the terminal's (or of a run) used, as the session keeps it for the IDE's footer: its tokens, its
/// whole time and the model. The time's parts (the calls', the wait for the person) are the IDE's only: left out, the
/// footer says the whole time alone.
pub fn usage_kept(tokens: &ca_llm::Usage, took: std::time::Duration, model: &str) -> serde_json::Value {
    json!({"prompt": tokens.prompt, "cached": tokens.cached, "completion": tokens.completion,
           "ms": took.as_millis() as u64, "model": model})
}

/// What the turn just ended cost, put in what is kept of it where the person's prices say it. It holds all the session
/// asked since the turn before was kept: the turn's own requests, its sub-agents' and those beside it.
pub fn keep_cost(p: &Prepared, usage: &mut serde_json::Value) -> ca_llm::money::Spent {
    let meter = &p.agent.gateway.meter;
    let spent = meter.take_turn();
    spent.put(usage, &meter.currency());
    // The models a request that shows nothing passed over for want of a price.
    let unsaid = meter.take_unsaid();
    if !unsaid.is_empty()
        && let Ok(mut n) = p.notices.lock()
    {
        n.extend(unsaid.into_iter().map(|s| (true, s)));
    }
    spent
}

/// Keeps each message in the session's store as it is added.
pub struct StoreRecorder {
    pub store: Arc<Mutex<Store>>,
    pub session: String,
    /// Told of each message, to send it to Arena.
    pub sync: Option<Arc<ca_sync::ChatSync>>,
    /// What the store would not take, in order.
    pub unsaved: Unkept,
}

/// The messages a recorder holds because they could not be written, and why.
#[derive(Default)]
pub struct Unkept {
    held: std::collections::VecDeque<(Message, bool)>,
    why: Option<ca_agent::Unsaved>,
    /// The turn was told of it, so it stopped: a request held is written as one whose turn failed.
    told: bool,
}

/// The person's words that a recorder of this process holds unsaved, with their session.
static HELD_WORDS: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// What the session was told and could not save yet. A message that waited for a turn stays kept as waiting while it
/// is among these (`left::keep_queued`): closing Code Arena now would lose it otherwise.
pub fn held_words(session: &str) -> Vec<String> {
    let all = HELD_WORDS.lock().unwrap_or_else(|e| e.into_inner());
    all.iter().filter(|(s, _)| s == session).map(|(_, words)| words.clone()).collect()
}

/// The pauses between the tries of a write that may pass, in milliseconds.
const SAVE_AGAIN: [u64; 2] = [50, 250];

impl Recorder for StoreRecorder {
    fn record(&mut self, message: &Message, begins_turn: bool) -> Option<i64> {
        // What is held goes first: the session keeps its order.
        if self.write_held()
            && let Some(seq) = self.write_one(message, begins_turn)
        {
            return Some(seq);
        }
        if message.role == Role::User {
            let mut all = HELD_WORDS.lock().unwrap_or_else(|e| e.into_inner());
            all.push((self.session.clone(), message.content.clone()));
        }
        self.unsaved.held.push_back((message.clone(), begins_turn));
        None
    }

    fn unsaved(&mut self) -> Option<ca_agent::Unsaved> {
        if self.write_held() {
            return None;
        }
        self.unsaved.told = true;
        self.unsaved.why.clone()
    }

    fn compacted(&mut self, summary: &str, kept: usize) {
        // Its place is counted from the messages the store has: with some held it would cover others.
        if !self.write_held() {
            return;
        }
        let Ok(s) = self.store.lock() else { return };
        let total = s.summary(&self.session).map(|x| x.messages).unwrap_or(0);
        let through = total - kept as i64 - 1;
        if through >= 0
            && let Err(e) = s.compact(&self.session, through, summary)
        {
            eprintln!("The compaction could not be kept: {e}");
        }
        drop(s);
        if let Some(sync) = &self.sync {
            sync.poke();
        }
    }

    fn draft(&mut self, text: &str, reasoning: &str) {
        self.draft_kept(text, reasoning);
    }

    fn app_session(&mut self, app: &str, id: &str) {
        let Ok(s) = self.store.lock() else { return };
        if let Some(seq) = open_turn(&s, &self.session) {
            // With the chat it is of: a fork copies the details, and must not take up the same session.
            let mut fields = serde_json::Map::new();
            fields.insert("app_session".into(), json!({"app": app, "id": id, "chat": self.session}));
            let _ = s.merge_details(&self.session, seq, &fields);
        }
    }
}

/// The provider apps the person turned on in their own settings (a project's cannot), with the sessions the chat
/// kept of each to go on with; refused where Arena's admins turned the person's own providers off.
pub fn apps_for(app: &App, account: &Account, store: Option<&Store>, session: &str) -> ca_agent::apps::Apps {
    let mut apps = ca_agent::apps::Apps::from_names(&apps_enabled(app));
    apps.refused = app_refusal(app.edition() == ca_settings::Edition::Managed, account.providers, false, false, false);
    if let Some(store) = store {
        apps.sessions = kept_app_sessions(store, session);
    }
    // What a sub-agent's file may hand its task to: the person's own word too, never a project's.
    apps.programs = persons_programs(app).0;
    let minutes = app.settings.persons(&schema::APPS_TASK_MINUTES).as_u64();
    apps.limit = minutes.map(|m| Duration::from_secs(m * 60));
    apps.free = app.settings.persons(&schema::APPS_SANDBOX) == false;
    apps.persons = vec![app.paths.config.clone()];
    if let Some(home) = &app.home {
        let others = app.agents().folders();
        let read = [".code-arena", ".arena"].into_iter().chain(others.iter().map(String::as_str));
        apps.persons.extend(read.map(|f| home.join(f)));
    }
    apps
}

/// The programs the person named for their sub-agents (`apps.acp`), and what is wrong with those left out.
pub fn persons_programs(app: &App) -> (Vec<ca_agent::apps::Program>, Vec<String>) {
    ca_agent::apps::others::programs(&app.settings.persons(&schema::APPS_ACP), dirs::home_dir().as_deref())
}

/// The apps the person turned on, by name, as their own settings say (`apps.enabled`).
fn apps_enabled(app: &App) -> Vec<String> {
    app.settings
        .persons(&schema::APPS_ENABLED)
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

/// The app that is `model`'s source: the one it names, unless that app is off and one of the person's own providers
/// has its name.
fn app_source_of(app: &App, model: &str, listed: &[ca_llm::ModelInfo]) -> Option<ca_agent::apps::AppKind> {
    let enabled = ca_agent::apps::Apps::from_names(&apps_enabled(app)).enabled;
    let names = app.connection.usable_providers().map(|(n, _)| n.as_str());
    ca_agent::apps::source_app(model, &enabled, names.chain(listed.iter().map(|m| m.id.as_str())))
}

/// The apps' sessions the chat kept are not taken up again from here on (the chat went back to before turns they
/// hold): marked on its last message, so that a session opened again does not take them up either.
pub fn forget_app_sessions(store: &Store, session: &str) {
    let Some(last) = store.page(session, 1, None).ok().and_then(|p| p.messages.first().map(|m| m.seq)) else {
        return;
    };
    let mut fields = serde_json::Map::new();
    fields.insert("app_sessions_forgotten".into(), json!(true));
    let _ = store.merge_details(session, last, &fields);
}

/// Why no provider app may be the session's source, when one may not: Arena's admins turned the person's own
/// providers off (managed), the session is kept in step with Arena's chat (`synced`) or Arena's chat holds it with
/// its sync only off for this run (`linked`), both of which Arena's web could drive, or (`waits_for_arena`: the IDE)
/// Arena has not yet said whether the person's own providers may be used.
pub fn app_refusal(
    managed: bool,
    providers: Option<bool>,
    waits_for_arena: bool,
    synced: bool,
    linked: bool,
) -> Option<String> {
    if waits_for_arena && managed && providers.is_none() {
        return Some("Your Arena has not yet said whether your own providers may be used".into());
    }
    if synced || linked {
        return Some(
            "This session is kept in step with Arena's chat, which its web could drive: begin a new session on the app (--model NAME), whose chat stays on this machine".into(),
        );
    }
    if managed && providers == Some(false) {
        return Some(
            "Your Arena's admins turned your own providers off, and a provider's app is one of them: it is not used"
                .into(),
        );
    }
    None
}

/// Whether Arena's chat holds the session, its sync not turned off.
fn in_arenas_chat(store: &Store, session: &str) -> bool {
    store.chat_link(session).is_ok_and(|l| l.chat.is_some() && !l.off)
}

/// The session's app refusal as it stands now: with Arena's word on the person's providers (`waits_for_arena`: none
/// said yet holds them off), its sync and its chat in Arena.
pub fn refresh_app_refusal(app: &App, p: &mut Prepared, providers: Option<bool>, waits_for_arena: bool) {
    let linked = p.store.lock().is_ok_and(|s| in_arenas_chat(&s, &p.session));
    p.agent.apps.refused = app_refusal(
        app.edition() == ca_settings::Edition::Managed,
        providers,
        waits_for_arena,
        p.sync.is_some(),
        linked,
    );
    apps_to_crew(p);
}

/// What the session's apps may do now, for its sub-agents too, at once.
pub fn apps_to_crew(p: &mut Prepared) {
    if let Ok(mut c) = p.crew.lock()
        && let Some(c) = c.as_mut()
    {
        c.apps = p.agent.apps.for_crew();
    }
}

/// The last session of each app the chat kept, to go on with.
fn kept_app_sessions(store: &Store, session: &str) -> std::collections::HashMap<ca_agent::apps::AppKind, String> {
    let mut kept: Vec<(i64, serde_json::Value)> = store.details(session, 0).unwrap_or_default().into_iter().collect();
    kept.sort_by_key(|(seq, _)| *seq);
    let mut out = std::collections::HashMap::new();
    for (_, d) in kept {
        let said = &d["app_session"];
        if let (Some(kind), Some(id), true) = (
            said["app"].as_str().and_then(ca_agent::apps::AppKind::parse),
            said["id"].as_str(),
            said["chat"] == session,
        ) {
            out.insert(kind, id.to_string());
        }
        // A rewind went back to here: what was kept before holds turns taken back.
        if d["app_sessions_forgotten"] == true {
            out.clear();
        }
    }
    out
}

impl StoreRecorder {
    /// Writes what is held, oldest first. Whether nothing is left.
    fn write_held(&mut self) -> bool {
        while let Some((message, begins_turn)) = self.unsaved.held.front().cloned() {
            if self.write_one(&message, begins_turn).is_none() {
                return false;
            }
            self.unsaved.held.pop_front();
            if message.role == Role::User {
                let mut all = HELD_WORDS.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(i) = all.iter().position(|(s, w)| *s == self.session && *w == message.content) {
                    all.remove(i);
                }
            }
        }
        self.unsaved.why = None;
        self.unsaved.told = false;
        true
    }

    /// One message written, tried again where that may help; none, with why kept, when it could not be.
    fn write_one(&mut self, message: &Message, begins_turn: bool) -> Option<i64> {
        let why = match self.store.lock() {
            Ok(s) => {
                let mut pauses = SAVE_AGAIN.iter();
                loop {
                    match s.append(&self.session, message, begins_turn) {
                        Ok(seq) => {
                            // A request is open until its turn says how it ended (`end_turn`).
                            if begins_turn {
                                let ended = if self.unsaved.told { json!("failed") } else { json!(OPEN) };
                                mark_turn(&s, &self.session, seq, &ended);
                                if !self.unsaved.told {
                                    ca_session::live::working(&self.session, true);
                                }
                            }
                            drop(s);
                            if let Some(sync) = &self.sync {
                                sync.poke();
                            }
                            return Some(seq);
                        }
                        Err(e) => match pauses.next() {
                            Some(&ms) if e.may_pass() => std::thread::sleep(std::time::Duration::from_millis(ms)),
                            _ => break ca_agent::Unsaved { why: e.to_string(), may_pass: e.may_pass() },
                        },
                    }
                }
            }
            Err(_) => ca_agent::Unsaved { why: "the session store is out of use".into(), may_pass: false },
        };
        if self.unsaved.why.is_none() {
            eprintln!("The session could not be kept: {}", why.why);
        }
        self.unsaved.why = Some(why);
        None
    }

    fn draft_kept(&mut self, text: &str, reasoning: &str) {
        if let Ok(s) = self.store.lock() {
            let _ = s.draft(&self.session, text, reasoning);
        }
        if let Some(sync) = &self.sync {
            sync.draft(text, reasoning);
        }
    }
}

impl ca_agent::Aside for StoreRecorder {
    fn keep(&mut self, text: &str) -> Option<String> {
        self.store.lock().ok()?.keep_result(&self.session, text).ok()
    }
    fn kept_len(&self, handle: &str) -> Option<usize> {
        self.store.lock().ok()?.result_len(&self.session, handle).ok()?
    }
}

pub fn open_store(app: &App) -> anyhow::Result<Store> {
    let file = app.paths.data.join("sessions.db");
    let store = Store::open(&file).context("the session store")?;
    care(&file);
    sweep_spills(app, &store);
    crate::undo_store::sweep(&app.paths.data);
    Ok(store)
}

/// The daily check and snapshot of the store, beside the run: it can take seconds, and a program that ends first leaves
/// it to the next.
fn care(file: &std::path::Path) {
    static LOOKED: std::sync::Once = std::sync::Once::new();
    let file = file.to_path_buf();
    LOOKED.call_once(|| {
        std::thread::spawn(move || {
            if let Err(e) = ca_session::maintain(&file) {
                crate::log::line(&format!("The session store's snapshot was not made: {e}"));
            }
        });
    });
}

/// Results past 8 MB kept in files: the old ones are let go (`ca_session::SpillPolicy`), at most once a day.
fn sweep_spills(app: &App, store: &Store) {
    let marker = app.paths.data.join("results").join(".swept");
    let day = std::time::Duration::from_secs(24 * 3600);
    let fresh = std::fs::metadata(&marker).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e < day));
    if fresh || !marker.parent().is_some_and(|d| d.is_dir()) {
        return;
    }
    let _ = store.clean_spills(&ca_session::SpillPolicy::default(), chrono::Utc::now().timestamp_millis());
    let _ = std::fs::write(&marker, "");
}

/// What the model reads of a stored session: its summary as a message of Code Arena's, then the rest.
pub fn model_history(store: &Store, id: &str) -> anyhow::Result<(Vec<Message>, String)> {
    let view = store.model_view(id)?;
    let total = store.summary(id)?.messages;
    let mut history = Vec::new();
    let said = match (&view.summary, view.through) {
        (Some(s), Some(t)) => {
            history.push(Message::user(format!(
                "{} is summarized here; every message is kept.)\n\n{s}",
                ca_agent::EARLIER_PART
            )));
            format!("{total} messages (compacted: the model reads a summary of the first {})", t + 1)
        }
        _ => format!("{total} messages"),
    };
    history.extend(view.messages);
    Ok((history, said))
}

pub async fn prepare(app: &mut App, o: &Opts, approver: Arc<dyn Approver>, resume: Resume) -> anyhow::Result<Prepared> {
    let ui = app.ui;
    let cwd = match &o.cwd {
        Some(c) => c.clone(),
        None => std::env::current_dir()?,
    };
    let mut added = app.settings.strings(&schema::ALLOWED_PATHS).into_iter().map(PathBuf::from).collect::<Vec<_>>();
    added.extend(o.add_dirs.iter().cloned());
    let ws = Workspace::open(&cwd, &added).with_context(|| format!("the folder {}", cwd.display()))?;

    // The project's own settings, now that the project is known.
    *app = App::load(Some(ws.root().join(".code-arena").join("settings.json")))?;
    // Only a repository is taken for a project: a folder such as the Desktop gets no .code-arena/.
    if app.settings.bool(&schema::PROJECT_FOLDER) && ws.in_repository() {
        match ca_workspace::ensure_project_folder(ws.root()) {
            Ok(c) if !c.files.is_empty() => ui.say(&ui.dim(&format!(
                "Made {} with its default files ({} says what each is for).",
                c.folder.display(),
                c.folder.join("README.md").display()
            ))),
            Ok(_) => {}
            Err(e) => ui.say(&ui.yellow(&format!("Could not make .code-arena/: {e}"))),
        }
    }

    if let Some(m) = &o.mode {
        app.settings.set_flag(&schema::MODE, json!(m));
    }
    let mode_word = app.settings.string(&schema::MODE).unwrap_or_else(|| "ask".into());
    let Some(mode) = Mode::parse(&mode_word) else {
        bail!("--mode {mode_word}: the modes are ask, auto-edit, plan and yolo")
    };
    if let Some(why) = app.settings.managed_lock(schema::MODE.key)
        && o.mode.as_deref().is_some_and(|m| m != mode.name())
    {
        ui.say(&ui.yellow(&format!("The mode asked for is not used: {why} The mode is {}.", mode.name())));
    }
    if mode == Mode::Yolo {
        ui.say(&ui.yellow("yolo: every command and edit runs without asking. Use it in a folder you can throw away."));
    }

    let folder = ws.cwd().display().to_string();
    let store = open_store(app)?;
    // The terminal says once that the older .NET Code Arena's chats are on this computer; the IDE says it itself.
    if o.interactive && !o.kept_account {
        let places = crate::import_legacy::Places::from_env(&app.paths.data, app.home.as_deref());
        if let Some(n) = crate::import_legacy::announce(&store, &places) {
            ui.say(&ui.dim(&crate::import_legacy::hint(n)));
        }
    }
    let resume = match resume {
        Resume::Fork(of) => {
            let from = match *of {
                Resume::Id(id) => Some(store.summary(&id)?.id),
                Resume::Latest => store.latest(&folder)?.map(|s| s.id),
                _ => None,
            };
            match from {
                Some(from) => {
                    let new = store.fork(&from, None)?;
                    ui.say(&ui.dim(&format!("A fork of {from}: {new}. The session it came from stays as it was.")));
                    Resume::Id(new)
                }
                None => {
                    ui.say(&ui.dim("No earlier session in this folder to fork: a new one begins."));
                    Resume::New
                }
            }
        }
        r => r,
    };
    let (session, history, resumed) = match &resume {
        Resume::New | Resume::Fork(_) => (None, vec![], None),
        Resume::Latest => match store.latest(&folder)? {
            Some(s) => (Some(s.id), vec![], Some(())),
            None => {
                ui.say(&ui.dim("No earlier session in this folder: a new one begins."));
                (None, vec![], None)
            }
        },
        Resume::Id(id) => (Some(store.summary(id).map(|s| s.id)?), vec![], Some(())),
    };
    let (session, history, resumed) = match (session, resumed) {
        (Some(id), Some(())) => {
            // A phone's driver that has it lets it go between turns, before anything of it is read here.
            crate::phone::lend::line::yields_here(&app.paths.data, &id).await.map_err(anyhow::Error::msg)?;
            // A turn still open is one Code Arena closed during: what its answer got to is kept, and how it ended. Not
            // one that runs still, in another Code Arena that has the session open.
            if open_turn(&store, &id).is_some() && !cut_off::held_elsewhere(&store, &id) {
                if store.recover_draft(&id)?.is_some() {
                    ui.say(
                        &ui.yellow("The last answer was being written when Code Arena closed: what it got to is kept."),
                    );
                }
                end_turn(&store, &id, Ended::Interrupted);
            }
            let (h, said) = model_history(&store, &id)?;
            (id, h, Some(said))
        }
        _ => (String::new(), history, None),
    };

    // A model that names a provider's app needs no gateway of Code Arena's: the app is its source.
    let names_app = o
        .model
        .clone()
        .or_else(|| (!session.is_empty()).then(|| store.summary(&session).ok().map(|s| s.model)).flatten())
        .or_else(|| app.settings.string(&schema::MODEL))
        .is_some_and(|m| app_source_of(app, &m, &[]).is_some());
    let mut gateway = match app.gateway() {
        Ok(g) => g,
        Err(_) if o.modelless || names_app => ca_llm::Gateway::standalone(Vec::new(), app.ca())?,
        Err(e) => return Err(e),
    };
    // Nobody watches it (-p, a schedule's run): an outage is waited through, and what would ask is refused. A chat,
    // the IDE, the web page and the VS Code extension go on through an outage too (`agent.persistence`), and the
    // person there can answer.
    mark_gateway(&mut gateway, o.interactive, app.settings.bool(&schema::PERSISTENCE));
    // Managed: Arena's admins decide whether the person's own providers are used (its chat config's
    // codeArenaProviders; not said: they are), and the account when it compacts. The IDE takes them as they were
    // kept and asks again in the background.
    let of = Account::of(&app.connection);
    let mut compact_asked = None;
    let asked = async {
        if o.kept_account {
            Account::kept(&app.paths.data, &of)
        } else {
            // Asked now and taken as answered (a part not answered is as if never kept); kept for the IDE's next
            // start.
            let managed = app.edition() == ca_settings::Edition::Managed;
            let arena = if managed { app.arena().ok() } else { None };
            let kept = Account::kept(&app.paths.data, &of);
            // The compaction point is not waited for: the kept one serves, and the answer comes to the session late.
            let compact = !app.settings.given(&schema::COMPACT_AT);
            let asking =
                arena.clone().filter(|_| compact).map(|a| tokio::spawn(async move { ask_compact_at(&a).await }));
            // Nor are Arena's levels of thinking, when its chat config is not waited for to list the models (the person
            // has no provider of their own): the kept ones serve, and its answer is kept for the next start.
            let theirs = gateway.providers().next().is_some();
            let levels = arena.clone().filter(|_| !theirs).map(|a| tokio::spawn(async move { arena_config(&a).await }));
            let told = ask_account(of.clone(), arena, gateway.clone(), false, kept.providers, false, |_| {}).await;
            told.clone().keep(&app.paths.data);
            if asking.is_some() || levels.is_some() {
                let (said, data) = (Arc::new(Mutex::new(None)), app.paths.data.clone());
                if asking.is_some() {
                    compact_asked = Some(said.clone());
                }
                let own = app.settings.integer(&schema::COMPACT_AT);
                tokio::spawn(async move {
                    let compact_at = match asking {
                        Some(asking) => asking.await.ok().flatten(),
                        None => None,
                    };
                    if let (Some(c), Ok(mut s)) = (compact_at, said.lock()) {
                        *s = Some(c.unwrap_or(own));
                    }
                    let thinking = match levels {
                        Some(levels) => {
                            levels.await.ok().flatten().as_ref().and_then(ca_llm::thinking::Arena::from_config)
                        }
                        None => None,
                    };
                    // One write of the kept account, so that the two answers do not race to it.
                    if compact_at.is_some() || thinking.is_some() {
                        Told { of, compact_at, thinking, ..Default::default() }.keep(&data);
                    }
                });
            }
            let listed = told.listed.is_some();
            let mut now = told.fresh();
            // Arena not answering, its kept word on the person's providers holds, and its levels of thinking.
            now.providers = now.providers.or(kept.providers);
            now.thinking = now.thinking.or(kept.thinking);
            now.compact_at = kept.compact_at;
            if use_kept_list(&mut now.listed, listed, kept.listed) {
                ui.say(&ui.yellow(
                    "The models could not be listed now: the list kept from the last time it was answered is used.",
                ));
            }
            now
        }
    };
    // What the agent remembers: Arena's (else this machine's files), and the project's .remember/. Asked of Arena
    // while the account is, so that an Arena slow to answer, or out of reach, is waited for once, not twice.
    let memory = Arc::new(ca_memory::Memory::new(
        if app.connection.signed_in() && !crate::bench::on() { app.arena().ok() } else { None },
        ws.cwd(),
        &app.paths.config,
        &app.paths.data,
        app.home.as_deref(),
    ));
    let memory_said = std::sync::Mutex::new(Vec::new());
    let say = |s| memory_said.lock().map(|mut v| v.push(s)).unwrap_or(());
    let remember = async { if crate::bench::on() { String::new() } else { memory.start(&say).await } };
    // The MCP servers connect beside these two, so that a slow one is not waited for after them. A server with the
    // name of a tool of Code Arena's own is refused before it is started.
    let chat_scope = crate::servers::LateScope::default();
    let own_names = own_tool_names(app, ws.root(), &memory);
    // Core Intel's address is Arena's to say: asked first only when none is kept, and not for long.
    let joining = async {
        // The PET's session begun for a talk uses none.
        let (configured, notes) = if crate::remote_face::talks_only() {
            Default::default()
        } else {
            crate::core_intel::learn(app).await;
            crate::servers::configured(app, &own_names, chat_scope.clone())
        };
        let servers: crate::servers::Servers = Arc::new(configured);
        let connecting = crate::servers::connect(&servers);
        (servers, notes, connecting)
    };
    let (account, block, (servers, server_notes, connecting)) = tokio::join!(asked, remember, joining);
    // The company's approved memory, as labelled context; the gateway names the items a request used (X-Arena-Memory).
    let company = crate::company::for_session(app, memory.arena(), &memory.project_key).await;
    if app.edition() == ca_settings::Edition::Managed
        && account.providers == Some(false)
        && gateway.providers().next().is_some()
    {
        gateway.set_providers(vec![]);
        ui.say(&ui.yellow(NO_PROVIDERS));
    }
    // The IDE before Arena has ever said whether the person's providers may be used: none is asked until it has.
    if o.kept_account && app.edition() == ca_settings::Edition::Managed && account.providers.is_none() {
        gateway.set_providers(vec![]);
    }
    gateway.set_arena_thinking(account.thinking.clone());
    let listed = gateway.with_levels(account.listed.clone());
    let stored_model =
        if session.is_empty() { None } else { store.summary(&session).ok().map(|s| s.model).filter(|m| !m.is_empty()) };
    let named = o.model.clone().or(stored_model).or_else(|| app.settings.string(&schema::MODEL));
    let defaulted = named.is_none() && o.kept_account && !listed.is_empty();
    let model = match named {
        Some(m) => m,
        None if o.modelless => listed.first().map(|m| m.id.clone()).unwrap_or_default(),
        None => listed.first().map(|m| m.id.clone()).context("the gateway lists no model for your key")?,
    };
    // When it compacts: as the person set it here, else as their Arena account says (Your account → Chat).
    let (window, window_said, window_from) = window_for(app, &gateway, &model, &listed, account.compact_at);
    let session = if session.is_empty() { store.create(&folder, &model, mode.name())? } else { session };
    // A provider's prompt cache is keyed by the session (the sub-agents' requests, through its gateway, too).
    gateway.session = Some(session.clone());
    gateway.job = crate::headless::job_id();
    gateway.memory_ids = company.ids.clone();
    store.set_model(&session, &model, mode.name())?;
    // The calls the session keeps, the model's summary of them too: a new call is given an id none of them has.
    let call_ids = store.call_ids(&session).unwrap_or_default();
    // Taken up: what the run before this one had and did not finish is left to the person. Not of a session another
    // Code Arena has open, nor one this process holds already (it is prepared again for another account).
    if resumed.is_some()
        && !cut_off::held_elsewhere(&store, &session)
        && store.held(&session).ok().flatten().as_deref() != Some(holder().as_str())
    {
        left::take_up(&store, &session);
    }
    let store = Arc::new(Mutex::new(store));
    let notices: Notices = Arc::new(Mutex::new(Vec::new()));
    // A salvage of the store is told to the person once, in whatever face opens a session first.
    let file = app.paths.data.join("sessions.db");
    if let Some(said) = ca_session::recovered(&file)
        && let Ok(mut n) = notices.lock()
    {
        crate::log::line(&said);
        n.push((true, said));
        ca_session::heard(&file);
    }
    if !crate::bench::on() {
        refresh_arena_skills(app, &notices);
    }
    // A session begun on a provider's app is kept on this machine: its chat is not sent to Arena, whose web could
    // otherwise drive the app.
    let on_app = app_source_of(app, &model, &listed).is_some();
    let sync = if on_app || crate::bench::on() {
        None
    } else {
        start_sync(app, &store, &session, &folder, &model, &notices, ca_memory::keys::project_key(ws.root()))
    };
    if let Some(s) = &sync {
        let _ = chat_scope.set(s.scope());
    }

    let thinking =
        Thinking::parse(&o.thinking.clone().or_else(|| app.settings.string(&schema::THINKING)).unwrap_or_default());
    let shell_setting = app.settings.string(&schema::SHELL);
    let (shell, _) = ca_tools::shell_for(shell_setting.as_deref());
    let agents = app.agents();
    let person = instructions::person_candidates(&app.paths.config, app.home.as_deref(), &agents);
    // Read whole here, and cut to the window of each model the session has (`Prompts`).
    let read = instructions::read_all(&person, ws.root(), ws.cwd(), &agents, u64::MAX);
    let rules = ca_agent::rules::load(ws.root(), &app.paths.config, u64::MAX);
    for (path, what) in &rules.problems {
        ui.say(&ui.yellow(&format!("The rule {}: {what}.", path.display())));
    }
    // The built-in skills, as this version has them; Arena's, as it last gave them (refreshed below).
    let _ = ca_agent::library::keep_builtin(
        &app.paths.data,
        &arena_off(&app.paths.data),
        app.settings.bool(&schema::BUILTIN_SKILLS),
    );
    let sources = library_sources(app, ws.root());
    let library = ca_agent::library::load(&sources);
    let skill_record = ca_agent::skill_record::SkillRecord::counting_in(&app.paths.data);
    for s in memory_said.into_inner().unwrap_or_default() {
        ui.say(&ui.dim(&s));
    }
    crate::ide_memory::apply(&memory, &app.settings, window.size);
    let env = Environment {
        os: std::env::consts::OS.into(),
        shell,
        cwd: folder.clone(),
        branch: instructions::git_branch(ws.root()),
        date: chrono::Local::now().format("%Y-%m-%d").to_string(),
        mode: mode.name().into(),
        interactive: o.interactive,
        model: String::new(),
    };
    let style_name = app.settings.string(&schema::OUTPUT_STYLE).unwrap_or_else(|| "default".into());
    let style = ca_agent::output_style::find(&sources, &style_name);
    if style.is_none() {
        ui.say(&ui.yellow(&format!(
            "There is no output style {style_name:?}: the default is used (/output-style lists them)."
        )));
    }
    let mut prompts = Prompts {
        make: {
            let project_memory = app.settings.bool(&schema::PROJECT_MEMORY) && !crate::bench::on();
            let (memory, listed_chars) = (memory.clone(), app.settings.integer(&schema::SKILLS_LIST_CHARS));
            let company_text = company.text.clone();
            Box::new(move |model, window| {
                let mut read = instructions::fitted(read.clone(), window);
                let rules = rules.fitted(window);
                read.extend(rules.always);
                let cut = read.iter().filter(|i| i.more > 0);
                let cut = cut.map(|i| format!("{} ({} more characters)", i.path.display(), i.more)).collect();
                // The skills' note is a share of the window, so a small window keeps room for the work.
                let per_token = ca_agent::library::CHARS_PER_TOKEN;
                let skills = library.skills_note_within(ca_agent::library::list_chars(listed_chars, window, per_token));
                let mut remembered = block.clone();
                if project_memory {
                    remembered.push_str(&memory.project_prompt());
                }
                if !company_text.is_empty() {
                    remembered.push('\n');
                    remembered.push_str(&company_text);
                }
                let env = Environment { model: model.to_string(), ..env.clone() };
                Start {
                    system: instructions::system_prompt(&env, &read, style.as_ref(), skills.as_deref(), &remembered),
                    rules: Arc::new(rules.by_path),
                    cut,
                }
            })
        },
        made: vec![],
    };
    let start = prompts.of(&model, window.size);
    // What was cut to fit the window, said once at the start.
    if !start.cut.is_empty() {
        ui.say(&ui.dim(&format!(
            "Instructions cut to fit the window, the model can read the rest: {}.",
            start.cut.join(", ")
        )));
    }
    let ws_root = ws.root().to_path_buf();
    let media_dir = if ws.in_repository() {
        ws_root.join(".code-arena").join("media")
    } else {
        ws.cwd().join(".code-arena").join("media")
    };
    let mut agent = Agent {
        gateway,
        model,
        thinking,
        max_tokens: None,
        tools: ca_tools::builtin(),
        ctx: Context::new(
            Arc::new(ws),
            shell_setting,
            Duration::from_secs(app.settings.integer(&schema::SHELL_TIMEOUT).max(1) as u64),
        ),
        policy: Policy::new(mode, Rules::from_setting(&app.settings.value(&schema::PERMISSIONS))),
        approver,
        step_budget: None,
        goal_left: None,
        persist: Some(app.settings.bool(&schema::PERSISTENCE)),
        system: start.system,
        history,
        call_ids,
        recorder: Some(Box::new(StoreRecorder {
            store: store.clone(),
            session: session.clone(),
            sync: sync.clone(),
            unsaved: Default::default(),
        })),
        inbox: None,
        deferred: vec![],
        joins: None,
        window,
        aside: Some(Box::new(StoreRecorder {
            store: store.clone(),
            session: session.clone(),
            sync: None,
            unsaved: Default::default(),
        })),
        notes: vec![],
        opening: vec![],
        plain_summary: None,
        skill_record: None,
        streamed: Default::default(),
        tags: vec![],
        skip: Arc::default(),
        second_reading: app.settings.bool(&schema::PLAN_SECOND_READING),
        nothing_older_said: false,
        hooks: {
            let (h, said) = load_hooks(app, &ws_root, std::path::Path::new(&folder), &session);
            // In the session's notices, which the IDE shows too: what was not read as a hook, and what stays off.
            // The IDE has its own view of the trust question.
            let (trust, unread): (Vec<_>, Vec<_>) =
                said.into_iter().partition(|s| s.starts_with("This project has hooks"));
            for s in trust {
                ui.say(&ui.yellow(&s));
            }
            if let Ok(mut n) = notices.lock() {
                n.extend(unread.into_iter().chain(left_off(app)).map(|s| (true, s)));
            }
            Arc::new(h)
        },
        repo_key: Some(ca_memory::keys::project_key(&ws_root)).filter(|k| !k.starts_with("local/")),
        attached: Default::default(),
        by_itself: false,
        persons_part: None,
        prompt_checked: None,
        persons_words: true,
        tool_mode: tool_mode(&app.settings),
        kernel: None,
        safe_code: Default::default(),
        refused: vec![],
        first_task: None,
        team: None,
        critic: None,
        apps: Default::default(),
    };
    agent.ctx.rules = start.rules;
    agent.apps = apps_for(app, &account, store.lock().ok().as_deref(), &session);
    agent.apps.listed = listed.iter().map(|m| m.id.clone()).collect();
    // A session kept in step with Arena's chat could be driven from Arena's web, and the IDE before Arena has said
    // whether the person's own providers may be used: no app is its source.
    let linked = store.lock().is_ok_and(|s| in_arenas_chat(&s, &session));
    agent.apps.refused = app_refusal(
        app.edition() == ca_settings::Edition::Managed,
        account.providers,
        o.kept_account,
        sync.is_some(),
        linked,
    );
    // The session's mode is live: changed while a turn runs (the IDE's pill, the terminal's /mode and Shift+Tab), it
    // holds from the turn's next call, in its copies too.
    agent.policy.follow(ca_agent::LiveMode::new(mode));
    if let Some(why) = app.settings.managed_lock(schema::MODE.key) {
        agent.policy.lock_mode(mode, why);
    }
    // Laya reads each command first, when signed in to an Arena that has it.
    if app.connection.signed_in()
        && let Ok(arena) = app.arena()
    {
        agent.policy.laya = Some(ca_agent::Laya(Arc::new(ArenaLaya {
            arena,
            cwd: folder.clone(),
            missing: std::sync::atomic::AtomicBool::new(false),
        })));
    }
    // The sandbox, as the settings and this system allow.
    match sandbox(app, &agent.ctx.workspace) {
        Ok((s, said)) => {
            for line in said {
                ui.say(&ui.yellow(&line));
            }
            agent.ctx.sandbox = s.map(Arc::new);
            // Code run with no network may be said "always" to (run_code).
            agent.policy.contain(agent.ctx.sandbox.as_deref());
        }
        Err((true, why)) => bail!("{why}"),
        Err((false, why)) => ui.say(&ui.dim(&why)),
    }
    // The session's working plan: as the store has it, every change kept (and sent to Arena with the chat), each step's
    // writes kept by the checkpoints for /plan undo.
    if let Some(json) = store.lock().ok().and_then(|s| s.plan(&session).ok().flatten())
        && let Ok(plan) = serde_json::from_str::<ca_tools::plan::Plan>(&json)
    {
        if resumed.is_some() && !plan.is_empty() {
            agent.note(format!("(Code Arena: your working plan as it stands.)\n{}", plan.text()));
        }
        agent.ctx.plan.load(plan);
    }
    {
        let (st, id, sy) = (store.clone(), session.clone(), sync.clone());
        agent.ctx.plan.on_change(Arc::new(move |plan| {
            let json = (!plan.is_empty()).then(|| serde_json::to_string(plan).unwrap_or_default());
            if let Ok(s) = st.lock() {
                let _ = s.set_plan(&id, json.as_deref());
            }
            if let Some(sy) = &sy {
                sy.poke();
            }
        }));
        // What each file held before a turn wrote it: with the session, so that /rewind is there after a restart.
        agent.ctx.checkpoints.stay_in(&agent.ctx.workspace);
        crate::undo_store::keep(&agent.ctx.checkpoints, &store, &session);
        let cp = agent.ctx.checkpoints.clone();
        agent.ctx.plan.on_begin(Arc::new(move |n| cp.begin_step(n)));
    }
    // The backlog: the list is the setting's (or CODE_ARENA_BACKLOG's), else the session's own, so that a resumed
    // session finds it and the sub-agents (copies of this context) share it. Off: the tool is not offered.
    agent
        .ctx
        .backlog
        .bind(&ws_root, &ca_tools::backlog::list_id(app.settings.string(&schema::BACKLOG_LIST).as_deref(), &session));
    if !app.settings.bool(&schema::BACKLOG_ENABLED) {
        agent.tools.retain(|t| t.def().name != "backlog");
    }
    // The plan is also kept as a file in the folder (plan.file), for the person to read, edit and commit.
    if app.settings.bool(&schema::PLAN_FILE) {
        agent.ctx.plan.keep_file(Arc::new(ca_tools::plan::file::PlanFile::new(
            agent.ctx.workspace.root(),
            &session,
            ca_tools::plan::file::system_clock(),
        )));
    }
    // A conversation keeps commands with no time limit and in the background; -p ends with its answer.
    if o.interactive {
        let jobs = ca_tools::jobs::Jobs::default();
        jobs.keep_in(Arc::new(left::Ledger { store: store.clone(), session: session.clone() }));
        agent.ctx.jobs = Some(Arc::new(jobs));
    }
    // Commands an earlier run left running: the model is told, so that it does not start them a second time.
    if let Some(note) = store.lock().ok().and_then(|s| left::jobs_note(&left::jobs_left(&s, &session))) {
        if !o.interactive {
            ui.say(&ui.yellow(&note));
        }
        agent.note(note);
    }
    // Benchmark mode asks the model for a seed and a temperature, where the run's environment sets them.
    agent.gateway.sampling = crate::bench::sampling();
    if crate::bench::on() {
        crate::bench::note_sandbox(&app.settings.string(&schema::SANDBOX).unwrap_or_else(|| "auto".into()));
    }
    agent.ctx.worktrees = Some(app.paths.worktrees_dir());
    // The code tools read the folder's kept index, the one the IDE's symbols come from.
    agent.ctx.index = Some(ca_tools::code_index::shared(agent.ctx.workspace.root(), Some(&app.paths.data)));
    // The folder's browser (another session in the folder has the same one), and its tools when one is installed.
    agent.ctx.browser = ca_tools::browser::Browsers::shared(browser_config(app, agent.ctx.workspace.root()));
    // Listed, not sent whole (21 tools, some 11 KB on every request): loaded by name when the model wants a page.
    let mut browser = ca_tools::browser::tools(&agent.ctx.browser, agent.ctx.jobs.clone());
    if crate::bench::on() {
        browser.clear();
    }
    let browser_note = ca_tools::browser::listed_note(&browser);
    agent.deferred.extend(browser);
    defer_vm_tools(&mut agent);
    // Where the person has a screen here: sent whole, since it is asked for in so few words.
    agent.tools.extend(crate::screen::tool());
    // Listed too: the language servers' answers about code and the changes they work out (the window's servers, or the
    // session's own), else the code index's.
    agent.deferred.push(Arc::new(ca_tools::code_nav::CodeNav));
    // And what is wanted now and then of checks: a test run many times, the files as at the last passing check.
    agent.deferred.push(Arc::new(ca_tools::flaky::FlakyTest { data: Some(app.paths.data.clone()) }));
    agent.deferred.push(Arc::new(ca_tools::checkpoints::RestorePassing));
    // Listed too: a notebook's cells changed one at a time (what read_file shows of one names the tool).
    agent.deferred.push(Arc::new(ca_tools::notebook::NotebookEdit));
    agent.ctx.verify = crate::tests_cli::verify_command(app, agent.ctx.workspace.root());
    agent.deferred.push(Arc::new(ca_tools::code_change::CodeChange::default()));
    crate::agent_servers::attach(app, &mut agent.ctx);
    // Listed too: where a command's time goes, for the few turns that ask.
    agent.deferred.push(Arc::new(ca_tools::profile::Profiler::new(&app.paths.data)));
    // A resumed session's summary is Code Arena's note, not the person's words.
    agent.notes = agent
        .history
        .iter()
        .enumerate()
        .map(|(i, m)| i == 0 && m.content.starts_with(ca_agent::EARLIER_PART))
        .collect();
    // A note is not kept in the session: a resumed one is told it again here, once.
    let browser_chars = browser_note.as_ref().map_or(0, |n| n.chars().count());
    if let Some(n) = browser_note {
        agent.opening_note(n);
    }
    // What the session's store gives the model: results kept aside, and the session's own messages.
    agent.tools.extend(crate::session_tools::tools(store.clone(), session.clone(), folder.clone()));
    agent.skill_record = Some(skill_record.clone());
    // Sub-agents: the task tool, starting from the session as it is at each turn; a skill may run in one too.
    let crew: Arc<Mutex<Option<ca_agent::task::Crew>>> = Arc::new(Mutex::new(None));
    let tasks = Arc::new(ca_agent::task::TaskTool::new(crew.clone()));
    agent.critic = critic(app, &crew);
    agent.tools.push(ca_agent::library::skill_tool_recording(sources.clone(), skill_record.clone(), tasks.clone()));
    let project_memory = app.settings.bool(&schema::PROJECT_MEMORY);
    if !crate::bench::on() {
        agent.tools.extend(
            ca_memory::tools(memory.clone())
                .into_iter()
                .filter(|t| project_memory || t.def().name != "remember_project"),
        );
    }
    // Checklists are kept in Arena, with the session's chat.
    if let Some(s) = &sync {
        agent.tools.push(Arc::new(crate::checklist::CheckTool { sync: s.clone() }));
    }
    // The person's agents in Arena (8.1 on), as its answers to the probes said.
    if !crate::bench::on() {
        agent.tools.extend(crate::automation::tools(app));
    }
    // The MCP servers: those that answer within a few seconds now, the others when they do.
    let local: Vec<String> = agent.tools.iter().chain(agent.deferred.iter()).map(|t| t.def().name).collect();
    debug_assert!(local.iter().all(|n| own_names.contains(n)), "a tool of Code Arena's own is not in own_tool_names");
    for n in server_notes {
        ui.say(&ui.yellow(&n));
    }
    for s in servers.iter().filter(|s| s.trusted) {
        agent.policy.rules.trust(&format!("mcp__{}__*", s.name));
    }
    let wait = if o.interactive { app.settings.integer(&schema::SERVER_WAIT).max(0) as u64 } else { 25 };
    let on_demand = app.settings.integer(&schema::TOOL_CHARS).max(0) as usize;
    // In a small window every server's tools are listed, and its note keeps to its share of the window.
    let keep_all = on_demand == 0;
    let unsaid = window_unsaid(app, &agent.model, &listed, &window_said);
    if let Some(t) = crate::agent_debugger::offered(app, &crew, told_window(&agent, unsaid)) {
        agent.deferred.push(t);
    }
    // The notes are sized from the window as said: an unsaid one keeps them whole.
    let notes_room = Some(told_window(&agent, unsaid))
        .filter(|w| *w < instructions::SMALL_WINDOW)
        .and_then(instructions::notes_budget);
    let whole = on_demand;
    let on_demand = if notes_room.is_some() && !keep_all { 1 } else { on_demand };
    let small = Arc::<Mutex<BTreeSet<String>>>::default();
    let room = notes_room.map(|all| {
        let (store, id) = (store.clone(), session.clone());
        crate::servers::Room {
            chars: all.saturating_sub(browser_chars) / servers.len().max(1),
            keep: Arc::new(move |text| store.lock().ok()?.keep_result(&id, text).ok()),
            small: small.clone(),
            whole,
        }
    });
    let (mut joined, mut later) = connecting.join(local, Duration::from_secs(wait), on_demand, media_dir, room).await;
    // Code Arena's own web_fetch (tools.webFetch): listed, not sent whole; with `auto` only where none of the servers
    // that joined has a fetch of its own (Arena's).
    let theirs: Vec<String> =
        joined.iter().flat_map(|j| j.tools.iter().chain(&j.deferred)).map(|t| t.def().name).collect();
    let bench = crate::bench::on();
    let fetch = app.settings.string(&schema::WEB_FETCH);
    let fetch = fetch.as_deref().unwrap_or("auto");
    // A page the person names in a message is read by it whichever fetch the model has.
    if !bench && fetch.trim() != "off" {
        let reader = crate::web_fetch::tool(app.ca().map(std::path::Path::to_path_buf));
        agent.ctx.pages = Some(ca_tools::web::Reader(reader));
    }
    if !bench && ca_tools::web::offered(fetch, &theirs) {
        // Arena's tool is called `web_fetch` too: the model gets one tool of the name, this one (`native` asks for it,
        // and `auto` never offers it where Arena's has joined). One that joins later is kept out the same way.
        for j in &mut joined {
            crate::web_fetch::one_of_a_name(&mut j.tools);
            crate::web_fetch::one_of_a_name(&mut j.deferred);
        }
        later = crate::web_fetch::later_without_the_name(later);
        agent.deferred.push(crate::web_fetch::tool(app.ca().map(std::path::Path::to_path_buf)));
    }
    if bench {
        for j in &mut joined {
            crate::bench::without_web(&mut j.tools);
            crate::bench::without_web(&mut j.deferred);
        }
        later = crate::bench::later_without_web(later);
    }
    for j in joined {
        agent.tools.extend(j.tools);
        agent.deferred.extend(j.deferred);
        if let Some(n) = j.note {
            agent.opening_note(n);
        }
    }
    agent.joins = Some(later);
    if resumed.is_some() {
        agent.opening_first();
    }
    // Goal mode: the session's goals, kept and sent to Arena; goal_check for the agent.
    let goals = crate::goals::book(&store, &session, sync.clone());
    // A session that goes on until the work is done (`agent.persistence`) never ends a goal as stuck, in a chat as in -p.
    if agent.persist == Some(true) {
        goals.persist(Some(agent.gateway.retry_delay));
    }
    agent.tools.push(Arc::new(ca_agent::goal::GoalCheckTool { book: goals.clone() }));
    // A decision that is the person's, asked of them: only where a person sits at the session, and its face can
    // show the question.
    if o.interactive && agent.approver.shows_questions() && !bench && app.settings.bool(&schema::QUESTIONS) {
        agent.tools.push(Arc::new(ca_agent::ask_person::AskPerson {
            approver: agent.approver.clone(),
            goals: goals.clone(),
            hooks: agent.hooks.clone(),
        }));
    }
    agent.tools.push(tasks);
    agent.tools.push(Arc::new(ca_agent::steps::RunSteps::new(crew.clone())));
    safe_code(&mut agent, app);
    agent.tools.push(Arc::new(agent.safe_code.tool()));
    for (server, line) in servers.iter().zip(crate::servers::describe(&servers)) {
        if !line.contains("connected,") && !server.quietly_connecting() {
            ui.say(&ui.dim(&line));
        }
    }
    let late_compact = compact_asked.map(|said| LateCompact { said, began: agent.window.compact_at });
    let mut prepared = Prepared {
        hooks_shown: None,
        late_compact,
        // Open in this process: another session of the folder does not offer its plan as one left (first: the
        // store and the session go into the fields after it).
        _hold: Hold::take(&store, &session),
        assistant_off: vec![],
        tools_off: vec![],
        held: Held {
            keep_all,
            unsaid,
            edits: EditFormats::of(&app.settings),
            started_for: Some(agent.model.clone()),
            small,
            ..Held::default()
        },
        window_said,
        window_from,
        prompts,
        looking: None,
        listed,
        team: app
            .settings
            .bool(&schema::TEAM_MODE)
            .then(|| app.settings.integer(&schema::TEAM_AGENTS).clamp(1, 16) as usize),
        team_small_said: None,
        defaulted,
        agent,
        store,
        session,
        folder,
        resumed,
        servers,
        sources,
        skill_record,
        job: None,
        disabled: vec![],
        sync,
        notices,
        said_next: None,
        said_words: None,
        memory,
        nudge: false,
        crew,
        goals,
        ui,
        pending_commits: None,
        commit_trailer: app.settings.bool(&schema::COMMIT_TRAILER),
        loops: vec![],
        loop_reports: Arc::new(Mutex::new(Vec::new())),
        project: Default::default(),
    };
    // Said open by now: a phone's driver that opened it in the same moment is seen here, or sees this one.
    if prepared.resumed.is_some() {
        let yields = crate::phone::lend::line::yields_here(&app.paths.data, &prepared.session);
        yields.await.map_err(anyhow::Error::msg)?;
    }
    // With Farzan: the session's project, else Arena's models held until one is picked.
    crate::projects::start(&mut prepared, app);
    crate::chat_backlog::start(&prepared, app);
    // Each tool's own settings (Configure Tools): off, how it asks, what the model is told of it.
    crate::ide_tools::settings::first(&mut prepared, &app.paths, &ws_root);
    fit_tool_set(&mut prepared.agent, &mut prepared.held);
    if prepared.resumed.is_some() {
        prepared.agent.load_again();
    }
    fit_unreached(&mut prepared);
    refresh_crew(&mut prepared, ui);
    // SessionStart: what the person's hooks say goes to the model first.
    if prepared.agent.hooks.has("SessionStart") {
        let source = if prepared.resumed.is_some() { "resume" } else { "startup" };
        let said = prepared.agent.hooks.run("SessionStart", source, json!({"source": source})).await;
        for n in &said.notes {
            ui.say(&ui.yellow(n));
        }
        for c in said.context {
            prepared.agent.note(format!("(Code Arena: a hook of the person's says: {c})"));
        }
    }
    if prepared.resumed.is_some() {
        // What Arena keeps of the chat, not waited for once it is found silent.
        let arena = prepared.sync.as_ref().map(|s| s.arena().clone());
        let kept_there = async {
            crate::checklist::remind(&mut prepared).await;
            crate::projects::take_up(&mut prepared, false).await;
        };
        match arena {
            Some(arena) => tokio::select! {
                biased;
                () = kept_there => {}
                () = arena.went_silent() => {}
            },
            None => kept_there.await,
        }
    }
    if o.carry_plan {
        match resume_plan(&mut prepared) {
            Ok(said) => {
                ui.say(&ui.dim(&said));
                ui.say(&render_plan(&prepared.agent.ctx.plan.get(), ui));
            }
            Err(why) => ui.say(&ui.yellow(&why)),
        }
    }
    if let Some(done) = crate::job::attach_wanted(&mut prepared) {
        match done {
            Ok(said) => ui.say(&ui.dim(&said)),
            Err(why) => ui.say(&ui.yellow(&why)),
        }
    }
    Ok(prepared)
}

/// The names of the tools of Code Arena's own, which no server of the person's may take.
fn own_tool_names(app: &App, root: &std::path::Path, memory: &Arc<ca_memory::Memory>) -> Vec<String> {
    let browsers = ca_tools::browser::Browsers::shared(browser_config(app, root));
    let mut tools = ca_tools::builtin();
    tools.extend(ca_tools::browser::tools(&browsers, None));
    tools.extend(ca_memory::tools(memory.clone()));
    let project_memory = app.settings.bool(&schema::PROJECT_MEMORY);
    // These are made only once the session and its chat are there, or Arena has said it has agents.
    let later = [
        "read_result",
        "search_sessions",
        "session_search",
        "session_read",
        "skill",
        "checklist_check",
        "arena_agents",
        "run_arena_agent",
        ca_tools::code_nav::NAME,
        "flaky_test",
        "restore_passing",
        ca_tools::code_change::NAME,
        ca_tools::notebook::NAME,
        ca_tools::profile::NAME,
        ca_tools::screen::NAME,
    ];
    // Kept for its own only where it is offered: a server of that name is skipped otherwise.
    let web = ca_tools::web::offered(app.settings.string(&schema::WEB_FETCH).as_deref().unwrap_or("auto"), &[])
        .then(|| ca_tools::web::NAME.to_string());
    let questions = app.settings.bool(&schema::QUESTIONS).then(|| ca_agent::ask_person::NAME.to_string());
    let debugger = app.settings.bool(&schema::DEBUGGER).then(|| ca_agent::debugger::NAME.to_string());
    tools
        .iter()
        .map(|t| t.def().name)
        .filter(|n| project_memory || n != "remember_project")
        .chain(later.map(String::from))
        .chain(web)
        .chain(questions)
        .chain(debugger)
        .collect()
}

/// The session kept in step with a chat in Arena, when it is signed in and `arena.syncChats` is on (on a host that asks
/// with the sign-in of the window's computer, there too).
fn start_sync(
    app: &App,
    store: &Arc<Mutex<Store>>,
    session: &str,
    folder: &str,
    model: &str,
    notices: &Notices,
    project: String,
) -> Option<Arc<ca_sync::ChatSync>> {
    let on = app.settings.bool(&schema::SYNC_CHATS) && !crate::remote_face::given_no_chats();
    if !on || !app.connection.signed_in() {
        return None;
    }
    let arena = app.arena().ok()?;
    let caps = ca_arena::Kept::file(&app.paths.servers_dir(), arena.base());
    let n = notices.clone();
    let notice: ca_sync::Notice = Arc::new(move |problem, line| {
        if let Ok(mut q) = n.lock() {
            q.push((problem, line));
        }
    });
    let sync = ca_sync::ChatSync::new(
        arena,
        store.clone(),
        session.to_string(),
        folder.to_string(),
        Some(project),
        model.to_string(),
        notice,
    );
    sync.start_checked(caps);
    Some(sync)
}

/// The person's questions in this session, and each goal's start: (number, its place in the session, its first line).
pub fn questions(p: &Prepared) -> anyhow::Result<Vec<(usize, i64, String)>> {
    let store = p.store.lock().map_err(|_| anyhow::anyhow!("the session's store"))?;
    questions_in(&store, &p.session)
}

/// What the person wrote of a turn's message, for its `@files` (`Agent::persons_part`): of a turn the session begins by
/// itself, the words of the plan's review that waits and of the goal it carries on. `None` for the person's own message.
pub fn persons_part(
    said_words: &mut Option<String>,
    goals: &ca_agent::goal::Goals,
    message: &str,
    by_itself: bool,
) -> Option<String> {
    if !by_itself {
        return None;
    }
    let mut parts: Vec<String> = said_words.take().into_iter().collect();
    if message.starts_with("(Code Arena) Goal") {
        parts.extend(goals.persons_words());
    }
    Some(parts.join("\n"))
}

/// A request that is a note of Code Arena's own (a job's end, a goal's turn), not the person's words.
pub fn is_note(text: &str) -> bool {
    text.starts_with("(Code Arena")
}

/// Whether a turn this request starts begins a question: the person's words, or a goal's first request (the goal's
/// run is an answer of its own, rated apart from the question before it). Any other note's turn (a job's end, a
/// goal's next turn) is part of the answer of the question before it.
pub fn begins_question(text: &str) -> bool {
    !is_note(text) || ca_agent::goal::starts_goal(text)
}

/// The questions of a session in a store already held: see [`questions`].
pub fn questions_in(store: &Store, session: &str) -> anyhow::Result<Vec<(usize, i64, String)>> {
    let turns = store.summary(session)?.turns;
    let page = store.page(session, turns.max(1), None)?;
    let mut out = Vec::new();
    let mut last_turn = 0;
    for m in page.messages {
        if m.turn != last_turn {
            last_turn = m.turn;
            if !begins_question(&m.message.content) {
                continue;
            }
            out.push((
                out.len() + 1,
                m.seq,
                m.message.content.lines().next().unwrap_or("").chars().take(100).collect(),
            ));
        }
    }
    Ok(out)
}

/// What going back to before a question did.
pub struct Rewound {
    pub code: bool,
    pub chat: bool,
    /// The question's first line.
    pub text: String,
    pub put_back: Vec<String>,
    pub removed: Vec<String>,
    /// Left as they are: they were changed since the agent wrote them.
    pub kept: Vec<String>,
    pub failed: Vec<String>,
}

/// Back to before question `n` (as [`questions`] numbers them): the files its turns and those after changed put back
/// (`code`), and the conversation cut there (`chat`). `changed`: what becomes of a file changed since the agent wrote
/// it.
pub fn rewind_to(p: &mut Prepared, n: usize, code: bool, chat: bool, changed: Changed) -> anyhow::Result<Rewound> {
    let Some((_, seq, text)) = questions(p)?.into_iter().find(|(k, _, _)| *k == n) else {
        anyhow::bail!("there is no question {n}: /rewind lists them");
    };
    let mut out = Rewound { code, chat, text, put_back: vec![], removed: vec![], kept: vec![], failed: vec![] };
    if code {
        let r = p.agent.ctx.checkpoints.rewind_with(seq, changed);
        let ws = p.agent.ctx.workspace.clone();
        out.put_back = r.put_back.iter().map(|f| ws.display(f)).collect();
        out.removed = r.removed.iter().map(|f| ws.display(f)).collect();
        out.kept = r.kept.iter().map(|f| ws.display(f)).collect();
        out.failed = r.failed.iter().map(|(f, e)| format!("{}: {e}", ws.display(f))).collect();
    }
    if chat {
        let store = p.store.lock().map_err(|_| anyhow::anyhow!("the session's store"))?;
        let had = !kept_app_sessions(&store, &p.session).is_empty();
        store.truncate(&p.session, seq)?;
        // An app's own session holds the turns taken back: it is not taken up again (the app begins a new one).
        if had {
            forget_app_sessions(&store, &p.session);
        }
        read_again(&mut p.agent, &store, &p.session)?;
        drop(store);
        p.agent.apps.forget();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_store_would_not_take_is_held_and_written_first_when_it_can_be() {
        let dir = tempfile::tempdir().expect("dir");
        let store = Arc::new(Mutex::new(Store::open(&dir.path().join("sessions.db")).expect("store")));
        let id = store.lock().expect("lock").create(&dir.path().to_string_lossy(), "m", "ask").expect("session");
        let mut r =
            StoreRecorder { store: store.clone(), session: id.clone(), sync: None, unsaved: Default::default() };
        assert_eq!(r.record(&Message::user("first"), true), Some(0));
        store.lock().expect("lock").set_full(true).expect("full");
        let big = Message::assistant("x".repeat(200_000));
        assert_eq!(r.record(&big, false), None);
        let held = r.unsaved().expect("still held");
        assert!(held.may_pass, "{held:?}");
        assert_eq!(r.record(&Message::user("second"), true), None, "it waits its turn");
        store.lock().expect("lock").set_full(false).expect("room");
        assert_eq!(r.unsaved(), None);
        let s = store.lock().expect("lock");
        let page = s.page(&id, 10, None).expect("page");
        let kept: Vec<&str> = page.messages.iter().map(|m| &m.message.content[..1]).collect();
        assert_eq!(kept, ["f", "x", "s"]);
        // The turn was stopped: its request is not left as one still worked on.
        assert_eq!(s.details(&id, 2).expect("details")[&2]["ended"], "failed");
    }

    #[test]
    fn a_late_compaction_point_moves_only_the_windows_and_not_one_the_person_has_since_set() {
        let mut window = ca_agent::Window::new(Some(16_000), None, Some(70), 25);
        let late = |said: Option<i64>| LateCompact { said: Arc::new(Mutex::new(said)), began: Some(70) };
        let waiting = late(None).take_into(&mut window).expect("not answered yet");
        *waiting.said.lock().expect("said") = Some(55);
        assert!(waiting.take_into(&mut window).is_none());
        assert_eq!((window.size, window.compact_at), (16_000, Some(55)));
        window.compact_at = Some(80);
        assert!(late(Some(40)).take_into(&mut window).is_none());
        assert_eq!(window.compact_at, Some(80));
    }

    #[test]
    fn a_small_window_holds_back_all_but_the_core_tools_and_a_large_one_gives_them_back() {
        let dir = tempfile::tempdir().expect("temp");
        let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
        let window = ca_agent::Window::new(Some(16_384), None, Some(80), 25);
        let mut agent = kept_agent("http://127.0.0.1:9", &store, "s", dir.path(), window);
        let names = |v: &[Arc<dyn ca_tools::Tool>]| v.iter().map(|t| t.def().name).collect::<Vec<_>>();
        let before = names(&agent.tools);
        let mut held = Held::default();
        fit_tool_set(&mut agent, &mut held);
        assert!(names(&agent.tools).iter().all(|n| CORE_TOOLS.contains(&n.as_str())), "{:?}", names(&agent.tools));
        assert!(names(&agent.deferred).contains(&"git".to_string()));
        // Loaded by the model: it stays with those sent, at the next turn too.
        let at = agent.deferred.iter().position(|t| t.def().name == "git").expect("git");
        let git = agent.deferred.remove(at);
        agent.tools.push(git);
        fit_tool_set(&mut agent, &mut held);
        assert_eq!(names(&agent.tools).last().map(String::as_str), Some("git"));
        // A larger window: all again, as they were.
        agent.window = ca_agent::Window::new(Some(131_072), None, Some(80), 25);
        fit_tool_set(&mut agent, &mut held);
        assert_eq!(names(&agent.tools), before);
        assert!(agent.deferred.is_empty());
        // A server's tool that joined listed for the small window alone: sent whole now, held again in a small one.
        let joined = agent.tools.pop().expect("a tool");
        let its = joined.def().name;
        agent.deferred.push(joined);
        fit_tool_set(&mut agent, &mut held);
        assert_eq!(names(&agent.deferred), std::slice::from_ref(&its), "listed for its own sake: it stays so");
        held.small.lock().expect("names").insert(its.clone());
        fit_tool_set(&mut agent, &mut held);
        assert_eq!((names(&agent.tools), agent.deferred.len()), (before.clone(), 0));
        // Turned off while held, then back: held again, not taken for one the model loaded.
        agent.window = ca_agent::Window::new(Some(16_384), None, Some(80), 25);
        fit_tool_set(&mut agent, &mut held);
        let at = agent.deferred.iter().position(|t| t.def().name == "git").expect("git");
        let off = agent.deferred.remove(at);
        fit_tool_set(&mut agent, &mut held);
        agent.tools.push(off);
        fit_tool_set(&mut agent, &mut held);
        assert!(names(&agent.deferred).contains(&"git".to_string()), "{:?}", names(&agent.tools));
        agent.window = ca_agent::Window::new(Some(131_072), None, Some(80), 25);
        fit_tool_set(&mut agent, &mut held);
        // Kept whole by the person.
        agent.window = ca_agent::Window::new(Some(16_384), None, Some(80), 25);
        fit_tool_set(&mut agent, &mut Held { keep_all: true, ..Held::default() });
        assert_eq!(names(&agent.tools), before);
    }

    /// What a schedule's run was given is known for a stranger's text when its session is taken up again.
    #[test]
    fn a_session_whose_run_was_given_something_holds_text_from_outside_when_it_is_read_again() {
        let dir = tempfile::tempdir().expect("temp");
        let alert = dir.path().join("alert.txt");
        std::fs::write(&alert, "the disk is full").expect("write");
        let given = crate::schedules::given::data(&alert.to_string_lossy()).expect("read").after("Look at this.");
        for (asked, outside) in [("Look at this.", false), (given.as_str(), true)] {
            let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
            let id = store.lock().expect("store").create("/f", "m", "ask").expect("a session");
            store.lock().expect("store").append(&id, &ca_llm::Message::user(asked), true).expect("kept");
            let window = ca_agent::Window::new(Some(16_384), None, Some(80), 25);
            let mut agent = kept_agent("http://127.0.0.1:9", &store, &id, dir.path(), window);
            read_again(&mut agent, &store.lock().expect("store"), &id).expect("read");
            assert_eq!(agent.policy.has_outside_text(), outside, "{asked}");
        }
    }

    /// A rewind, or the web's messages coming in, reads the history again from the store, which keeps no notes.
    #[test]
    fn a_history_read_again_keeps_the_opening_notes_once() {
        let dir = tempfile::tempdir().expect("temp");
        let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
        let id = store.lock().expect("store").create("/f", "m", "ask").expect("a session");
        let window = ca_agent::Window::new(Some(16_384), None, Some(80), 25);
        let mut agent = kept_agent("http://127.0.0.1:9", &store, &id, dir.path(), window);
        agent.opening_note("(Code Arena: stock joined.)".into());
        let said = [ca_llm::Message::user("question"), ca_llm::Message::assistant("an answer")];
        for (i, m) in said.iter().enumerate() {
            store.lock().expect("store").append(&id, m, i == 0).expect("kept");
        }
        for _ in 0..2 {
            read_again(&mut agent, &store.lock().expect("store"), &id).expect("read");
            let read: Vec<&str> = agent.history.iter().map(|m| m.content.as_str()).collect();
            assert_eq!(read, ["(Code Arena: stock joined.)", "question", "an answer"]);
            assert_eq!(agent.notes, [true, false, false]);
        }
        // With a summary kept, they follow it.
        store.lock().expect("store").compact(&id, 0, "the goal").expect("compacted");
        read_again(&mut agent, &store.lock().expect("store"), &id).expect("read");
        assert!(agent.history[0].content.starts_with(ca_agent::EARLIER_PART), "{}", agent.history[0].content);
        assert_eq!(agent.history[1].content, "(Code Arena: stock joined.)");
        assert_eq!(agent.notes[..2], [true, true]);
    }

    /// The gate's lever (`scripts/quality/gate.py`): an `engine-windows.json` entry for a model, made with the
    /// window the list says, still shortens the window when the list says it from the known-windows table.
    #[test]
    fn a_forced_engine_window_still_beats_a_window_known_from_the_table() {
        let dir = tempfile::tempdir().expect("temp");
        let app = App {
            paths: ca_core::Paths::resolve(Some(dir.path().to_path_buf()), None, None),
            settings: ca_settings::Settings::defaults(ca_settings::Env::default()),
            connection: ca_settings::Connection::default(),
            ui: crate::ui::Ui::new(false, true),
            home: None,
        };
        let gateway = ca_llm::Gateway::standalone(vec![], None).expect("gateway");
        let table = ca_llm::limits::known("qwen3-max").expect("known");
        let listed = vec![ca_llm::ModelInfo {
            id: "dash:qwen3-max".into(),
            context: Some(table.context),
            max_output: table.max_output,
            ..Default::default()
        }];
        let (window, said, _) = window_for(&app, &gateway, "dash:qwen3-max", &listed, None);
        assert_eq!((window.size, said.0), (262_144, 262_144), "the table's window, as the list says it");
        // What the gate writes for a window of 16384: the window the list said, and what the engine holds.
        std::fs::create_dir_all(&app.paths.data).expect("data");
        std::fs::write(windows_file(&app), json!({said.1.clone(): {"said": 262_144, "holds": 16_384}}).to_string())
            .expect("record");
        let (forced, ..) = window_for(&app, &gateway, "dash:qwen3-max", &listed, None);
        assert_eq!(forced.size, 16_384);
        // A record made for another window the list said is not used.
        std::fs::write(windows_file(&app), json!({said.1: {"said": 32_768, "holds": 16_384}}).to_string())
            .expect("record");
        assert_eq!(window_for(&app, &gateway, "dash:qwen3-max", &listed, None).0.size, 262_144);
    }

    /// 80% of the active model's own window: 160K of 200K, 800K of 1M, read again when the model changes, and the
    /// 32,768 fallback (said as `unsaid`) where nothing says the window.
    #[test]
    fn compaction_is_eighty_percent_of_the_active_models_own_window() {
        let dir = tempfile::tempdir().expect("temp");
        let app = App {
            paths: ca_core::Paths::resolve(Some(dir.path().to_path_buf()), None, None),
            settings: ca_settings::Settings::defaults(ca_settings::Env::default()),
            connection: ca_settings::Connection::default(),
            ui: crate::ui::Ui::new(false, true),
            home: None,
        };
        let gateway = ca_llm::Gateway::standalone(vec![], None).expect("gateway");
        let info = |id: &str, context: Option<u64>| ca_llm::ModelInfo {
            id: id.into(),
            context,
            max_output: Some(32_768),
            ..Default::default()
        };
        let listed = vec![info("small", Some(200_000)), info("big", Some(1_000_000)), info("mystery", None)];
        let at = |m: &str| {
            let (w, _, from) = window_for(&app, &gateway, m, &listed, None);
            (w.threshold(), from)
        };
        assert_eq!(at("small"), (160_000, "gateway"));
        assert_eq!(at("big"), (800_000, "gateway"));
        assert_eq!(at("mystery"), (26_214, "unsaid"));
        // A model switch in a session reads the new model's window, not the first one's.
        let (mut window, ..) = window_for(&app, &gateway, "small", &listed, None);
        assert_eq!(window.threshold(), 160_000);
        window = window_for(&app, &gateway, "big", &listed, None).0;
        assert_eq!(window.threshold(), 800_000);
        window = window_for(&app, &gateway, "small", &listed, None).0;
        assert_eq!(window.threshold(), 160_000);
    }

    #[test]
    fn an_apps_session_is_taken_up_only_by_its_own_chat_and_not_past_a_rewind() {
        let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
        let id = store.lock().expect("lock").create("/w", "copilot", "ask").expect("session");
        let mut r =
            StoreRecorder { store: store.clone(), session: id.clone(), sync: None, unsaved: Default::default() };
        r.record(&Message::user("one"), true).expect("kept");
        r.app_session("copilot", "s1");
        r.record(&Message::assistant("done"), false).expect("kept");
        let second = r.record(&Message::user("two"), true).expect("kept");
        r.app_session("copilot", "s1");
        r.record(&Message::assistant("done again"), false).expect("kept");
        let s = store.lock().expect("lock");
        let copilot = ca_agent::apps::AppKind::Copilot;
        assert_eq!(kept_app_sessions(&s, &id).get(&copilot).map(String::as_str), Some("s1"));
        // A fork is a chat of its own: the app's session, which holds the chat it came from, goes on there only.
        let fork = s.fork(&id, None).expect("fork");
        assert!(kept_app_sessions(&s, &fork).is_empty(), "the fork begins its own");
        // Rewound to before the second question: the app's session holds what was taken back, so it is not taken up.
        s.truncate(&id, second).expect("truncate");
        forget_app_sessions(&s, &id);
        assert!(kept_app_sessions(&s, &id).is_empty());
        // A later turn on the app keeps its new session, which is taken up.
        drop(s);
        r.record(&Message::user("three"), true).expect("kept");
        r.app_session("copilot", "s2");
        let s = store.lock().expect("lock");
        assert_eq!(kept_app_sessions(&s, &id).get(&copilot).map(String::as_str), Some("s2"));
    }

    #[test]
    fn a_session_arenas_chat_holds_is_in_it_until_its_sync_is_turned_off() {
        let store = Store::in_memory().expect("store");
        let id = store.create("/w", "m", "ask").expect("session");
        assert!(!in_arenas_chat(&store, &id));
        store.link_chat(&id, "chat-1").expect("link");
        assert!(in_arenas_chat(&store, &id));
        store.set_chat_off(&id, true).expect("off");
        assert!(!in_arenas_chat(&store, &id));
    }

    #[test]
    fn no_app_is_the_source_of_a_session_arenas_chat_has_or_before_arena_has_said() {
        assert_eq!(app_refusal(false, None, false, false, false), None);
        assert!(app_refusal(false, None, false, false, true).is_some(), "a chat Arena has, its sync off for now");
        assert!(app_refusal(false, None, false, true, false).is_some());
        assert!(app_refusal(true, Some(false), false, false, false).is_some());
        assert!(app_refusal(true, None, true, false, false).is_some(), "the IDE before Arena has said");
        assert_eq!(app_refusal(true, Some(true), true, false, false), None, "once it has said yes");
    }

    #[test]
    fn a_plan_left_is_offered_unfinished_from_a_session_not_open_and_not_set_aside() {
        let store = Store::in_memory().expect("store");
        let me = store.create("/w", "m", "ask").expect("me");
        let (a, b) = (store.create("/w", "m", "ask").expect("a"), store.create("/w", "m", "ask").expect("b"));
        let plan = |title: &str, states: &[&str]| {
            let steps: Vec<_> = states
                .iter()
                .enumerate()
                .map(|(i, st)| json!({"number": i + 1, "title": format!("s{i}"), "status": st}))
                .collect();
            json!({"title": title, "steps": steps}).to_string()
        };
        let own = ca_tools::plan::Plan::default();
        let runs = |h: &str, _: i64| h == "running";
        let left = |offer: bool| plan_left_in(&store, "/w", &me, &own, offer, &runs).map(|l| l.plan.title);
        assert_eq!(left(true), Err("No earlier session of this folder left a plan.".into()));
        // Finished: nothing to carry on.
        store.set_plan(&a, Some(&plan("Done", &["done", "done"]))).expect("set");
        assert_eq!(left(true), Err("The plan the last session left is done: nothing to carry on.".into()));
        // Unfinished: offered, and the terminal's line names it and /plan resume.
        store.set_plan(&a, Some(&plan("Tidy", &["done", "doing", "todo"]))).expect("set");
        let l = plan_left_in(&store, "/w", &me, &own, true, &runs).expect("left");
        assert_eq!((l.session.as_str(), l.plan.title.as_str()), (a.as_str(), "Tidy"));
        assert_eq!(
            plan_left_line(&l),
            "An earlier session left a plan in progress here: \u{201c}Tidy\u{201d}, 1 of 3 steps done. Carry on with the plan: /plan resume."
        );
        // A plan of its own: none offered, none carried on.
        let mine = ca_tools::plan::Plan { title: "Mine".into(), ..Default::default() };
        assert_eq!(
            plan_left_in(&store, "/w", &me, &mine, true, &runs).map(|l| l.session),
            Err("This session has a plan of its own: /plan shows it.".into())
        );
        // Held open by a running process: left out, whichever is the latest; the one not open is offered.
        store.set_plan(&b, Some(&plan("Live", &["doing"]))).expect("set");
        store.hold(&b, Some("running")).expect("hold");
        assert_eq!(left(true), Ok("Tidy".into()));
        assert_eq!(left(false), Ok("Tidy".into()), "/plan resume takes the same one");
        store.hold(&a, Some("running-too")).expect("hold");
        store.hold(&b, Some("running")).expect("hold");
        let runs_both = |h: &str, _: i64| h.starts_with("running");
        assert_eq!(
            plan_left_in(&store, "/w", &me, &own, true, &runs_both).map(|l| l.session),
            Err("The plan left here is in a session open now: carry it on there.".into())
        );
        // Held by a process that ended: offered.
        store.hold(&b, None).expect("let go");
        store.set_plan(&b, None).expect("no plan");
        assert_eq!(left(true), Ok("Tidy".into()), "a holder that does not run holds nothing");
        // Set aside here: not offered again, but /plan resume still takes it.
        dismiss_plan_left(&store, &me, &a).expect("dismiss");
        assert_eq!(left(true), Err("This session set the plan left aside.".into()));
        assert_eq!(left(false), Ok("Tidy".into()));
    }

    #[test]
    fn a_plan_carried_on_is_left_only_by_the_session_that_carried_it_and_one_done_hides_none_older() {
        let store = Store::in_memory().expect("store");
        let plan = |title: &str, states: &[&str]| {
            let steps: Vec<_> = states
                .iter()
                .enumerate()
                .map(|(i, st)| json!({"number": i + 1, "title": format!("s{i}"), "status": st}))
                .collect();
            json!({"title": title, "steps": steps}).to_string()
        };
        let own = ca_tools::plan::Plan::default();
        let runs = |h: &str, _: i64| h == "running";
        let a = store.create("/w", "m", "ask").expect("a");
        store.set_plan(&a, Some(&plan("Tidy", &["done", "doing", "todo"]))).expect("left");
        // s carries it on and works on, open in a running process: a's row is no longer left, for s or another.
        let s = store.create("/w", "m", "ask").expect("s");
        let l = take_plan_left(&store, "/w", &s, &own, &runs).expect("taken");
        assert_eq!(l.session, a);
        let t = store.create("/w", "m", "ask").expect("t");
        assert!(store.plans_left("/w", &t).expect("left").is_empty(), "a's plan is s's now");
        assert_eq!(
            take_plan_left(&store, "/w", &s, &own, &runs).map(|l| l.session),
            Err("No earlier session of this folder left a plan.".into()),
            "nor taken twice"
        );
        store.set_plan(&s, Some(&plan("Tidy", &["done", "done", "doing"]))).expect("carried");
        store.hold(&s, Some("running")).expect("hold");
        let left = |offer: bool| plan_left_in(&store, "/w", &t, &own, offer, &runs).map(|l| l.plan.done());
        assert_eq!(left(true), Err("The plan left here is in a session open now: carry it on there.".into()));
        assert_eq!(left(false), Err("The plan left here is in a session open now: carry it on there.".into()));
        // s ended with it unfinished: its copy is offered, at 2 of 3.
        store.hold(&s, None).expect("let go");
        assert_eq!(left(true), Ok(2));
        // s cleared it: nothing is left, though a's row keeps the plan it had.
        store.set_plan(&s, None).expect("cleared");
        assert_eq!(left(true), Err("No earlier session of this folder left a plan.".into()));
        // A later session's plan done, or unreadable, does not hide an earlier one left unfinished (each kept a
        // moment after the one before: the latest is the first by its time).
        let later = || std::thread::sleep(std::time::Duration::from_millis(5));
        let u = store.create("/w", "m", "ask").expect("u");
        store.set_plan(&u, Some(&plan("Old", &["done", "todo"]))).expect("left");
        later();
        let v = store.create("/w", "m", "ask").expect("v");
        store.set_plan(&v, Some(&plan("Finished", &["done"]))).expect("done");
        later();
        let w = store.create("/w", "m", "ask").expect("w");
        store.set_plan(&w, Some("not a plan")).expect("broken");
        let me = store.create("/w", "m", "ask").expect("me");
        let left = |offer: bool| plan_left_in(&store, "/w", &me, &own, offer, &runs).map(|l| l.session);
        assert_eq!(left(true), Ok(u.clone()));
        // Set aside here: neither it nor any older one is offered again (so no other comes up in its place).
        dismiss_plan_left(&store, &me, &u).expect("dismiss");
        assert!(left(true).is_err_and(|e| e.starts_with("The plan left could not be read")), "{:?}", left(true));
        assert_eq!(left(false), Ok(u));
    }

    #[test]
    fn this_process_is_told_from_one_that_ended() {
        let now = chrono::Utc::now().timestamp_millis();
        assert!(holder_runs(&holder(), now), "this process runs");
        assert!(!holder_runs("not a process", now));
        // Where a process cannot be told from one that ended: open for a while after the session was worked in.
        assert!(held_open(None, now - 60_000, now));
        assert!(!held_open(None, now - HELD_UNTOLD_MS, now));
        assert!(held_open(Some(true), 0, now) && !held_open(Some(false), now, now), "told: as it is");
    }

    #[test]
    fn a_session_is_let_go_of_when_its_last_hold_here_is_dropped_and_not_when_another_holds_it() {
        let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
        let (a, b, other) = {
            let s = store.lock().expect("lock");
            let ids = (s.create("/w", "m", "ask").expect("a"), s.create("/w", "m", "ask").expect("b"));
            let other = s.create("/w", "m", "ask").expect("other");
            s.set_plan(&ids.0, Some(r#"{"title":"T","steps":[{"number":1,"title":"s","status":"doing"}]}"#))
                .expect("plan");
            (ids.0, ids.1, other)
        };
        let held = || {
            let s = store.lock().expect("lock");
            s.plans_left("/w", &other).expect("left").into_iter().find(|l| l.session == a).and_then(|l| l.held)
        };
        // Held twice here (the session prepared again in its place): let go of only with the last.
        let first = Hold::take(&store, &a);
        let again = Hold::take(&store, &a);
        assert_eq!(held(), Some(holder()));
        drop(first);
        assert_eq!(held(), Some(holder()), "held still by the hold that took its place");
        drop(again);
        assert_eq!(held(), None, "let go of");
        // Moved to another session: the first is let go of at once, and dropping its hold changes nothing there.
        let first = Hold::take(&store, &a);
        let next = Hold::take(&store, &b);
        assert_eq!(held(), None);
        drop(first);
        store.lock().expect("lock").hold(&a, Some("another process")).expect("hold");
        drop(next);
        assert_eq!(held().as_deref(), Some("another process"), "another's hold is not let go of");
    }

    /// Arena's gateway listing qwen, its chat config as given (none: it does not answer), and a provider of one's own:
    /// the answer, and Arena's word on the providers as it was given before the models were listed.
    async fn account_asked(config: Option<serde_json::Value>, kept: Option<bool>) -> (Told, Option<bool>) {
        use wiremock::matchers::path;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"id": "qwen"}]})))
            .mount(&server)
            .await;
        let said = match config {
            Some(c) => ResponseTemplate::new(200).set_body_json(c),
            None => ResponseTemplate::new(503),
        };
        Mock::given(path("/api/code-arena/config")).respond_with(said).mount(&server).await;
        let arena =
            ca_arena::ArenaClient::new(&server.uri(), Some(ca_core::Secret::new("sk-test")), None).expect("arena");
        let mut gateway = ca_llm::Gateway::new(&server.uri(), ca_core::Secret::new("sk-test"), None).expect("gateway");
        let local =
            ca_llm::providers::Provider::parse("local", &json!({"url": "http://127.0.0.1:9", "models": ["m1"]}))
                .expect("provider");
        gateway.set_providers(vec![(local, ca_core::Secret::new("sk-local"))]);
        let early = Mutex::new(None);
        let told = ask_account("a".into(), Some(arena), gateway, false, kept, true, |a| {
            *early.lock().expect("early") = Some(a);
        })
        .await;
        (told, early.into_inner().expect("early"))
    }

    #[tokio::test]
    async fn the_models_asked_are_those_arenas_admins_allow_as_last_said_while_arena_does_not_answer() {
        let ids = |a: &Told| a.listed.iter().flatten().map(|m| m.id.clone()).collect::<Vec<_>>();
        let (off, early) = account_asked(Some(json!({"codeArenaProviders": false})), None).await;
        assert_eq!((ids(&off), off.providers, early), (vec!["qwen".to_string()], Some(false), Some(false)));
        let (on, early) = account_asked(Some(json!({})), Some(false)).await;
        assert_eq!(
            (ids(&on), on.providers, early),
            (vec!["qwen".to_string(), "local:m1".into()], Some(true), Some(true))
        );
        // Not answered: as it was last said, and nothing said for it to be kept.
        let (away, early) = account_asked(None, Some(false)).await;
        assert_eq!((ids(&away), away.providers, early), (vec!["qwen".to_string()], None, None));
        let (never, _) = account_asked(None, None).await;
        assert_eq!(ids(&never), ["qwen", "local:m1"]);
    }

    #[test]
    fn a_projects_file_does_not_open_the_network_of_the_running_session_but_the_person_does() {
        let d = tempfile::tempdir().expect("temp");
        let (user, project) = (d.path().join("user.json"), d.path().join("project.json"));
        let read = |u: &str, p: &str| {
            std::fs::write(&user, u).expect("w");
            std::fs::write(&project, p).expect("w");
            ca_settings::Settings::load(&user, Some(&project), Default::default())
        };
        let shut = read(r#"{"tools.sandboxNetwork": false}"#, "{}");
        assert!(!shut.bool(&schema::SANDBOX_NETWORK));
        // The agent writes the project's file: the running sandbox stays shut.
        let by_project = read(r#"{"tools.sandboxNetwork": false}"#, r#"{"tools.sandboxNetwork": true}"#);
        assert!(by_project.bool(&schema::SANDBOX_NETWORK), "the project's value is the one read");
        assert!(network_held(&by_project, Some(false)));
        // Nor does the project's file taking away its own "false" (the default opens it).
        assert!(network_held(&read("{}", "{}"), Some(false)));
        // The person opens it in their own settings: at once.
        let by_person = read(r#"{"tools.sandboxNetwork": true}"#, "{}");
        assert!(!network_held(&by_person, Some(false)));
        // No sandbox ran, or one that reached the network already: nothing is opened.
        assert!(!network_held(&by_project, None));
        assert!(!network_held(&by_project, Some(true)));
        // Shut again by the project: at once.
        assert!(!network_held(&shut, Some(true)));
    }

    #[test]
    fn a_deny_a_projects_file_takes_away_is_held_and_one_the_person_takes_away_is_not() {
        let d = tempfile::tempdir().expect("temp");
        let (user, project) = (d.path().join("user.json"), d.path().join("project.json"));
        let read = |u: &str, p: Option<&str>| {
            std::fs::write(&user, u).expect("w");
            match p {
                Some(p) => std::fs::write(&project, p).expect("w"),
                None => {
                    let _ = std::fs::remove_file(&project);
                }
            }
            ca_settings::Settings::load(&user, Some(&project), Default::default())
        };
        let both = r#"{"permissions": {"deny": ["run_shell(rm*)"]}}"#;
        let project_deny = r#"{"permissions": {"deny": ["read_file(secret*)"]}}"#;
        let before = read(both, Some(project_deny));
        // The agent writes the project's file: what it took away is held.
        assert_eq!(denies_held(&before, &read(both, Some("{}")), None), ["read_file(secret*)"]);
        // Its file gone, or not read: the same.
        assert_eq!(denies_held(&before, &read(both, None), None), ["read_file(secret*)"]);
        assert_eq!(denies_held(&before, &read(both, Some("not json")), None), ["read_file(secret*)"]);
        // The person's own deny taken away from their settings: at once.
        assert!(denies_held(&before, &read("{}", Some(project_deny)), None).is_empty());
        // The person takes it out of the project's file in Settings: at once, as it is their own doing.
        let project = Some(ca_settings::Layer::Project);
        assert!(denies_held(&before, &read(both, Some("{}")), project).is_empty());
        let workspace = Some(ca_settings::Layer::Workspace);
        assert_eq!(denies_held(&before, &read(both, Some("{}")), workspace), ["read_file(secret*)"], "another file");
        // Still said: nothing is held.
        assert!(denies_held(&before, &read(both, Some(project_deny)), None).is_empty());
    }

    #[test]
    fn a_level_is_fitted_to_the_models_levels_and_checked_when_typed() {
        use ca_llm::Thinking;
        use ca_llm::thinking::Level;
        let of = |w: &[&str]| w.iter().map(|l| Level::new(l)).collect::<Vec<_>>();
        let anthropic46 = of(&["off", "low", "medium", "high", "max"]);
        let level = |l: &str| Thinking::Level(l.into());
        assert_eq!(fitted(&level("xhigh"), Some(&anthropic46)), level("high"));
        assert_eq!(fitted(&level("max"), Some(&anthropic46)), level("max"));
        assert_eq!(fitted(&Thinking::Off, Some(&of(&["low", "high"]))), Thinking::Default, "no off: the model's own");
        assert_eq!(fitted(&level("high"), Some(&[])), Thinking::Default, "no level reaches it");
        assert_eq!(fitted(&level("xhigh"), None), level("xhigh"), "levels not known: kept");
        assert_eq!(fitted(&Thinking::Default, Some(&anthropic46)), Thinking::Default);
        assert_eq!(level_for("high", "m", Some(&anthropic46)), Ok(level("high")));
        assert_eq!(level_for("default", "m", Some(&[])), Ok(Thinking::Default));
        assert_eq!(level_for("off", "m", Some(&[])), Ok(Thinking::Off));
        assert_eq!(
            level_for("xhigh", "opus", Some(&anthropic46)),
            Err("opus offers no thinking level xhigh: default, off, low, medium, high, max.".into())
        );
        assert!(level_for("loud", "m", None).is_err());
        assert_eq!(level_for("max", "m", None), Ok(level("max")));
    }

    #[test]
    fn an_account_keeps_each_part_it_was_last_told_and_is_only_its_own() {
        let data = tempfile::tempdir().expect("data");
        let model = |id: &str| ca_llm::ModelInfo { id: id.into(), context: Some(8192), ..Default::default() };
        let levels = ca_llm::thinking::Arena::from_config(&serde_json::json!({
            "presets": [{"level": "xhigh", "label": "Deep think"}, {"level": "medium", "label": "Balanced"}],
            "defaultThinking": "medium"}));
        let all = Account {
            of: "a".into(),
            listed: vec![model("qwen")],
            providers: Some(false),
            compact_at: Some(70),
            thinking: levels.clone(),
        };
        let told = Told {
            of: "a".into(),
            listed: Some(vec![model("qwen")]),
            providers: Some(false),
            compact_at: Some(Some(70)),
            thinking: levels,
        };
        assert_eq!(told.clone().keep(data.path()), all);
        assert_eq!(told.fresh(), all);
        // Nothing answered (the gateway and Arena away): what was kept stays; the command line takes none of it.
        let away = Told { of: "a".into(), ..Default::default() };
        assert_eq!(away.clone().keep(data.path()), all);
        assert_eq!(Account::kept(data.path(), "a"), all);
        assert_eq!(away.fresh(), Account { of: "a".into(), ..Default::default() });
        // One part answered: that part only.
        let some = Told { of: "a".into(), providers: Some(true), ..Default::default() };
        assert_eq!(some.keep(data.path()).providers, Some(true));
        assert_eq!(Account::kept(data.path(), "a").listed, [model("qwen")]);
        // Answered with nothing (a key with no model now, an account with no compaction point): kept so.
        let none = Told { of: "a".into(), listed: Some(vec![]), compact_at: Some(None), ..Default::default() };
        let kept = none.keep(data.path());
        assert_eq!((kept.listed.len(), kept.compact_at, kept.providers), (0, None, Some(true)));
        // Another's account (another Arena, another gateway) is not taken for this one.
        assert_eq!(Account::kept(data.path(), "b"), Account { of: "b".into(), ..Default::default() });
    }

    #[test]
    fn an_account_signed_out_of_is_not_the_one_signed_in_though_the_address_stays() {
        let key = Some(ca_core::Secret::new("sk-test"));
        let url = Some("https://arena.example".to_string());
        let signed_in = ca_settings::Connection { url: url.clone(), api_key: key, ..Default::default() };
        let signed_out = ca_settings::Connection { url, ..Default::default() };
        assert_ne!(Account::of(&signed_in), Account::of(&signed_out));
        assert!(!Account::of(&signed_in).contains("sk-test"), "no key in it");
    }

    #[test]
    fn the_persons_providers_are_taken_off_when_arenas_admins_say_so_and_given_back_when_they_allow_them() {
        let own = || {
            let p =
                ca_llm::providers::Provider::parse("local", &json!({"url": "http://127.0.0.1:9", "models": ["m1"]}))
                    .expect("provider");
            vec![(p, ca_core::Secret::new("sk-local"))]
        };
        let mut gateway = ca_llm::Gateway::new("http://127.0.0.1:9", ca_core::Secret::new("sk-test"), None).expect("g");
        gateway.set_providers(own());
        let names = |g: &ca_llm::Gateway| g.providers().map(|p| p.name.clone()).collect::<Vec<_>>();
        gate(&mut gateway, None, Vec::new);
        assert_eq!(names(&gateway), ["local"], "not said: as they are");
        gate(&mut gateway, Some(false), own);
        assert!(names(&gateway).is_empty(), "turned off");
        gate(&mut gateway, None, own);
        assert!(names(&gateway).is_empty(), "not said again: still off");
        gate(&mut gateway, Some(true), own);
        assert_eq!(names(&gateway), ["local"], "allowed again: given back");
    }

    fn ended(store: &Arc<Mutex<Store>>, id: &str, seq: i64) -> serde_json::Value {
        let details = store.lock().expect("lock").details(id, seq).expect("details");
        details.get(&seq).map(|d| json!({"ended": d["ended"], "error": d["error"]})).unwrap_or_default()
    }

    #[test]
    fn a_turns_time_is_kept_on_its_answer_or_beside_its_request_and_a_turn_that_kept_no_request_keeps_none() {
        let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
        let id = store.lock().expect("lock").create("/f", "qwen", "ask").expect("session");
        let mut r =
            StoreRecorder { store: store.clone(), session: id.clone(), sync: None, unsaved: Default::default() };
        // A turn ends as its faces end it: how it ended, then what it used.
        let end = |ended: Ended<'_>, usage: serde_json::Value| {
            let s = store.lock().expect("lock");
            let request = end_turn(&s, &id, ended);
            keep_usage(&s, &id, request, &usage);
        };
        r.record(&Message::user("one"), true);
        r.record(&Message::assistant("an answer"), false);
        let used = json!({"prompt": 900, "completion": 40, "ms": 5000});
        end(Ended::Ok, used.clone());
        let usages = |s: &Arc<Mutex<Store>>| s.lock().expect("lock").usages(&id, 0).expect("usages");
        assert_eq!(usages(&store)[&1], used);
        // The next request a hook blocked (or a Stop during that hook): never kept, so the answer before keeps its own.
        end(Ended::Failed("A hook blocked the message: no"), json!({"prompt": 0, "completion": 0, "ms": 3}));
        assert_eq!(usages(&store).into_iter().collect::<Vec<_>>(), [(1, used.clone())]);
        let details = |seq: i64| store.lock().expect("lock").details(&id, seq).expect("details");
        assert_eq!(details(0)[&0]["usage"], serde_json::Value::Null);
        // Stopped before the model said anything: beside its request, not on the answer before.
        let two = r.record(&Message::user("two"), true).expect("kept");
        end(Ended::Stopped, json!({"ms": 700}));
        assert_eq!(usages(&store).len(), 1, "not on the turn before's answer");
        assert_eq!(details(two)[&two]["usage"], json!({"ms": 700}));
    }

    #[test]
    fn a_turn_is_open_from_its_request_until_it_ends_and_then_ends_only_once() {
        let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
        let id = store.lock().expect("lock").create("/f", "qwen", "ask").expect("session");
        let mut r =
            StoreRecorder { store: store.clone(), session: id.clone(), sync: None, unsaved: Default::default() };
        let first = r.record(&Message::user("one"), true).expect("kept");
        r.record(&Message::assistant("half"), false);
        assert_eq!(ended(&store, &id, first)["ended"], "running");
        assert_eq!(end_turn(&store.lock().expect("lock"), &id, Ended::Stopped), Some(first));
        assert_eq!(ended(&store, &id, first), json!({"ended": "stopped", "error": null}));
        // A next request a hook blocked was never kept: the turn before keeps how it ended.
        assert_eq!(end_turn(&store.lock().expect("lock"), &id, Ended::Failed("A hook blocked the message: no")), None);
        assert_eq!(ended(&store, &id, first)["ended"], "stopped");

        let second = r.record(&Message::user("two"), true).expect("kept");
        assert_eq!(end_turn(&store.lock().expect("lock"), &id, Ended::Failed("the gateway said 400")), Some(second));
        assert_eq!(ended(&store, &id, second), json!({"ended": "failed", "error": "the gateway said 400"}));
    }

    /// A model that reads the notes four times, then answers; asked for a summary (no tools to call), it gives one.
    struct ReadsFourTimes(std::sync::atomic::AtomicUsize);
    impl wiremock::Respond for ReadsFourTimes {
        fn respond(&self, r: &wiremock::Request) -> wiremock::ResponseTemplate {
            use std::sync::atomic::Ordering;
            let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap_or_default();
            let ev = if body["tool_choice"] == "none" {
                json!({"choices": [{"delta": {"content": "Read notes.txt again and again: it says 42."}, "finish_reason": "stop"}]})
            } else if self.0.fetch_add(1, Ordering::SeqCst) < 4 {
                let n = self.0.load(Ordering::SeqCst);
                json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": format!("c{n}"), "function": {"name": "read_file", "arguments": "{\"path\":\"notes.txt\"}"}}]}, "finish_reason": "tool_calls"}]})
            } else {
                json!({"choices": [{"delta": {"content": "It is 42."}, "finish_reason": "stop"}]})
            };
            wiremock::ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(format!("data: {ev}\n\ndata: [DONE]\n\n"))
        }
    }

    /// An agent whose steps are kept in `store` as session `id`, asking the model at `gateway`, in `dir`.
    fn kept_agent(
        gateway: &str,
        store: &Arc<Mutex<Store>>,
        id: &str,
        dir: &std::path::Path,
        window: ca_agent::Window,
    ) -> Agent {
        let ws = Workspace::open(dir, &[]).expect("ws");
        Agent {
            gateway: ca_llm::Gateway::new(gateway, ca_core::Secret::new("sk-test"), None).expect("gateway"),
            model: "m".into(),
            thinking: Thinking::Default,
            max_tokens: None,
            // Without the VM tools, which are there only where a hypervisor is: the small windows of these tests are
            // sized for the same tools on every machine.
            tools: ca_tools::builtin().into_iter().filter(|t| !VM_TOOLS.contains(&t.def().name.as_str())).collect(),
            deferred: vec![],
            joins: None,
            ctx: Context::new(Arc::new(ws), None, Duration::from_secs(30)),
            policy: Policy::new(Mode::Ask, Rules::default()),
            approver: Arc::new(ca_agent::NoAsking),
            step_budget: None,
            goal_left: None,
            persist: None,
            system: "sys".into(),
            history: vec![],
            call_ids: Default::default(),
            recorder: Some(Box::new(StoreRecorder {
                store: store.clone(),
                session: id.to_string(),
                sync: None,
                unsaved: Default::default(),
            })),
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
            hooks: Arc::default(),
            attached: Default::default(),
            by_itself: false,
            persons_part: None,
            prompt_checked: None,
            persons_words: true,
            tool_mode: ca_agent::code_mode::ToolMode::Direct,
            kernel: None,
            safe_code: Default::default(),
            refused: vec![],
            first_task: None,
            team: None,
            critic: None,
            apps: Default::default(),
        }
    }

    #[test]
    fn a_chat_gateway_goes_on_and_is_answered_in_and_its_sub_agents_inherit_that() {
        let mut base = ca_llm::Gateway::new("http://127.0.0.1:9", ca_core::Secret::new("k"), None).expect("gateway");
        base.unattended_wait = Duration::from_secs(3600);
        // A chat (the IDE, the web page, VS Code too): waits through an outage, and a person answers.
        let mut chat = base.clone();
        mark_gateway(&mut chat, true, true);
        let sub_agent = chat.clone();
        assert_eq!(sub_agent.outage_wait, Duration::from_secs(3600));
        assert!(!sub_agent.is_unattended());
        // `agent.persistence` off: as it was.
        let mut old = base.clone();
        mark_gateway(&mut old, true, false);
        assert!(old.outage_wait.is_zero() && !old.is_unattended());
        // -p: waits, and nobody answers.
        let mut run = base.clone();
        mark_gateway(&mut run, false, false);
        assert_eq!(run.outage_wait, Duration::from_secs(3600));
        assert!(run.is_unattended());
    }

    #[test]
    fn the_edit_format_is_the_settings_and_changes_only_with_the_model() {
        let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
        let dir = tempfile::tempdir().expect("temp");
        let mut agent = kept_agent("http://127.0.0.1:9", &store, "s", dir.path(), ca_agent::Window::default());
        let formats = |v: serde_json::Value| {
            let file = dir.path().join("settings.json");
            std::fs::write(&file, v.to_string()).expect("write");
            EditFormats::of(&ca_settings::Settings::load(&file, None, ca_settings::Env::default()))
        };
        assert!(!formats(json!({})).lines("qwen3-coder"), "auto is text for every model");
        let some = formats(
            json!({"tools.editFormat": "lines", "tools.editFormatByModel": {"qwen": "text", "Qwen3-Coder": "auto", "coder-30": "lines", "": "text"}}),
        );
        assert!(some.lines("gpt-5") && !some.lines("qwen2") && !some.lines("qwen3-coder"));
        assert!(
            formats(json!({"tools.editFormatByModel": {"qwen": "text", "qwen3-coder": "lines"}}))
                .lines("Qwen3-Coder-30B")
        );
        let by_line = |a: &Agent| {
            let t = a.tools.iter().find(|t| t.def().name == "edit_file").expect("edit_file");
            assert_eq!(t.def().parameters["properties"].get("tag").is_some(), a.ctx.line_edits);
            a.ctx.line_edits
        };
        let mut held = Held { edits: formats(json!({"tools.editFormatByModel": {"m2": "lines"}})), ..Held::default() };
        fit_tool_set(&mut agent, &mut held);
        let order: Vec<String> = agent.tools.iter().map(|t| t.def().name).collect();
        assert!(!by_line(&agent));
        // What the person set of the tool stays with it.
        let at = agent.tools.iter().position(|t| t.def().name == "edit_file").expect("edit_file");
        let choice = ca_agent::tool_settings::Choice::from_value(&json!({"description": "Mine."}));
        agent.tools[at] = ca_agent::tool_settings::configure(&agent.tools[at], &choice);
        agent.model = "m2".into();
        fit_tool_set(&mut agent, &mut held);
        assert!(by_line(&agent));
        assert_eq!(agent.tools[at].def().description, "Mine.");
        assert_eq!(agent.tools.iter().map(|t| t.def().name).collect::<Vec<_>>(), order);
        // Another setting while the model stays: from the next change of model.
        held.edits = formats(json!({}));
        fit_tool_set(&mut agent, &mut held);
        assert!(by_line(&agent));
        agent.model = "m".into();
        fit_tool_set(&mut agent, &mut held);
        assert!(!by_line(&agent));
    }

    #[test]
    fn the_vm_tools_are_listed_not_sent_whole() {
        let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
        let dir = tempfile::tempdir().expect("temp");
        let mut agent = kept_agent("http://127.0.0.1:9", &store, "s", dir.path(), ca_agent::Window::default());
        // Whether this host has a hypervisor or not: start without the VM tools.
        agent.tools.retain(|t| !t.def().name.starts_with("vm_"));
        let before = agent.tools.len();
        agent.tools.extend(ca_tools::vm::all());
        defer_vm_tools(&mut agent);
        let names = |ts: &[Arc<dyn ca_tools::Tool>]| ts.iter().map(|t| t.def().name).collect::<Vec<_>>();
        assert!(names(&agent.tools).iter().all(|n| !n.starts_with("vm_")), "{:?}", names(&agent.tools));
        assert_eq!(agent.tools.len(), before);
        assert_eq!(names(&agent.deferred), VM_TOOLS);
        // Sent: none of them; listed: all seven, for `load_tools` to name.
        let mode = ca_agent::code_mode::ToolMode::Direct;
        let sent: Vec<String> =
            ca_agent::code_mode::offered(mode, &agent.tools, &agent.deferred).into_iter().map(|d| d.name).collect();
        assert!(sent.iter().all(|n| !n.starts_with("vm_")), "{sent:?}");
        let listed: Vec<String> =
            ca_agent::code_mode::loadable(mode, &agent.tools, &agent.deferred).iter().map(|t| t.def().name).collect();
        for n in VM_TOOLS {
            assert!(listed.iter().any(|l| l == n), "{n} in {listed:?}");
        }
        // Without a hypervisor there are none: nothing moves.
        let mut bare = kept_agent("http://127.0.0.1:9", &store, "s2", dir.path(), ca_agent::Window::default());
        bare.tools.retain(|t| !t.def().name.starts_with("vm_"));
        defer_vm_tools(&mut bare);
        assert_eq!(bare.tools.len(), before);
        assert!(bare.deferred.is_empty());
        // The bytes taken out of the tool block.
        let bytes: usize =
            ca_tools::vm::all().iter().map(|t| serde_json::to_string(&t.def()).map_or(0, |s| s.len())).sum();
        assert!(bytes > 4_000, "{bytes}");
    }

    #[test]
    fn the_system_prompt_tells_how_the_plan_is_kept_only_while_the_plan_tool_is_on() {
        let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
        let dir = tempfile::tempdir().expect("temp");
        let mut agent = kept_agent("http://127.0.0.1:9", &store, "s", dir.path(), ca_agent::Window::default());
        let env = Environment {
            os: "linux".into(),
            shell: "bash".into(),
            cwd: "/w".into(),
            branch: None,
            date: "2026-12-06".into(),
            mode: "ask".into(),
            interactive: true,
            model: String::new(),
        };
        let mut whole = instructions::system_prompt(&env, &[], None, None, "");
        agent.system = whole.clone();
        tell_plan_kept(&mut agent);
        // The session has the backlog tool: its line is added, after the plan's.
        instructions::keep_backlog_line(&mut whole, true);
        assert_eq!(agent.system, whole);
        // Turned off (Configure Tools, /tools off): left out; deferred, or back, it is told again.
        let (off, on): (Vec<_>, Vec<_>) = agent.tools.drain(..).partition(|t| t.def().name == "plan");
        agent.tools = on;
        tell_plan_kept(&mut agent);
        assert!(!agent.system.contains("Task management:"), "{}", agent.system);
        agent.deferred = off;
        tell_plan_kept(&mut agent);
        assert_eq!(agent.system, whole);
    }

    // A 3,000-token window: the Windows prompt (shell notes, longer paths) leaves it no room to compact in.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_turn_compacted_while_it_ran_is_read_back_from_its_summary_with_its_question() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions"))
            .respond_with(ReadsFourTimes(Default::default()))
            .mount(&server)
            .await;
        let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
        let id = store.lock().expect("lock").create("/f", "m", "ask").expect("session");
        let dir = tempfile::tempdir().expect("temp");
        std::fs::write(dir.path().join("notes.txt"), "the answer is 42\n".repeat(150)).expect("notes");
        let window = ca_agent::Window::new(Some(3_000), Some(200), Some(80), 25);
        let mut agent = kept_agent(&server.uri(), &store, &id, dir.path(), window);
        let out = agent.turn("what do the notes say?", &mut Quiet).await.expect("turn");
        assert_eq!(out.answer, "It is 42.");
        let s = store.lock().expect("lock");
        let total = s.summary(&id).expect("summary").messages;
        let (history, said) = model_history(&s, &id).expect("history");
        // Taken up again, the session reads the summary in place of the turn's earlier steps, the question in it.
        assert!(said.contains("compacted"), "{said}");
        let first = &history[0].content;
        assert!(first.starts_with(ca_agent::EARLIER_PART), "{first}");
        assert!(first.contains("what do the notes say?") && first.contains("it says 42"), "{first}");
        assert!((history.len() as i64) < total, "not the whole turn: {} of {total}", history.len());
        assert_eq!(history.last().map(|m| m.content.as_str()), Some("It is 42."));
    }

    /// A model that reads shot.png, then answers.
    struct ReadsAPicture(Arc<Mutex<Vec<serde_json::Value>>>);
    impl wiremock::Respond for ReadsAPicture {
        fn respond(&self, r: &wiremock::Request) -> wiremock::ResponseTemplate {
            let mut seen = self.0.lock().expect("lock");
            seen.push(serde_json::from_slice(&r.body).unwrap_or_default());
            let ev = if seen.len() == 1 {
                json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c1", "function": {"name": "read_file", "arguments": "{\"path\":\"shot.png\"}"}}]}, "finish_reason": "tool_calls"}]})
            } else {
                json!({"choices": [{"delta": {"content": "A dot."}, "finish_reason": "stop"}]})
            };
            wiremock::ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(format!("data: {ev}\n\ndata: [DONE]\n\n"))
        }
    }

    #[tokio::test]
    async fn a_picture_a_tool_showed_is_sent_as_it_was_by_the_session_taken_up_again() {
        let server = wiremock::MockServer::start().await;
        let seen = Arc::new(Mutex::new(vec![]));
        wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions"))
            .respond_with(ReadsAPicture(seen.clone()))
            .mount(&server)
            .await;
        let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
        let id = store.lock().expect("lock").create("/f", "m", "ask").expect("session");
        let dir = tempfile::tempdir().expect("temp");
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend([0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1f, 0x15, 0xc4, 0x89]);
        png.extend(
            b"\0\0\0\rIDAT\x78\x9c\x63\xf8\xcf\xc0\xf0\x1f\x00\x05\x00\x01\xff\x89\x99\x3d\x1d\0\0\0\0IEND\xaeB`\x82",
        );
        std::fs::write(dir.path().join("shot.png"), png).expect("picture");
        let window = || ca_agent::Window::new(Some(131_000), Some(32_768), Some(80), 25);
        let mut agent = kept_agent(&server.uri(), &store, &id, dir.path(), window());
        agent.turn("What is in shot.png?", &mut Quiet).await.expect("turn");
        let (history, _) = model_history(&store.lock().expect("lock"), &id).expect("history");
        assert_eq!(history.iter().map(|m| m.images.len()).collect::<Vec<_>>(), [0, 0, 1, 0]);
        let mut again = kept_agent(&server.uri(), &store, &id, dir.path(), window());
        again.history = history;
        again.turn("Sure?", &mut Quiet).await.expect("turn");
        let seen = seen.lock().expect("lock");
        let bytes = |r: &serde_json::Value, n: usize| {
            r["messages"].as_array().expect("messages")[..n].iter().map(ToString::to_string).collect::<Vec<_>>()
        };
        let n = seen[1]["messages"].as_array().map_or(0, Vec::len);
        assert!(seen[1].to_string().contains("data:image/png;base64,"));
        assert_eq!(bytes(&seen[1], n), bytes(&seen[2], n), "what was sent before begins what is sent now");
    }

    /// A model that calls read_file as `c1`, the id its first call had, then answers.
    #[cfg(unix)]
    struct CallsC1Again(std::sync::atomic::AtomicUsize);
    #[cfg(unix)]
    impl wiremock::Respond for CallsC1Again {
        fn respond(&self, _r: &wiremock::Request) -> wiremock::ResponseTemplate {
            let ev = if self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c1", "function": {"name": "read_file", "arguments": "{\"path\":\"notes.txt\"}"}}]}, "finish_reason": "tool_calls"}]})
            } else {
                json!({"choices": [{"delta": {"content": "Still 42."}, "finish_reason": "stop"}]})
            };
            wiremock::ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(format!("data: {ev}\n\ndata: [DONE]\n\n"))
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_turns_end_keeps_when_each_call_ran_and_how_long_with_its_result() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions"))
            .respond_with(CallsC1Again(Default::default()))
            .mount(&server)
            .await;
        let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
        let id = store.lock().expect("lock").create("/f", "m", "ask").expect("session");
        let dir = tempfile::tempdir().expect("temp");
        let window = ca_agent::Window::new(Some(100_000), Some(200), Some(80), 25);
        let mut agent = kept_agent(&server.uri(), &store, &id, dir.path(), window);
        agent.gateway.session = Some(id.clone());
        // The file is not there: the call fails.
        agent.turn("what do the notes say?", &mut Quiet).await.expect("turn");
        let s = store.lock().expect("lock");
        end_turn(&s, &id, Ended::Ok);
        let kept = s.details(&id, 0).expect("details").into_values().find(|d| !d["ms"].is_null()).expect("a call's");
        assert_eq!(kept["status"], "failed", "{kept}");
        assert_eq!(kept["by"], "read-only", "{kept}");
        assert_eq!(kept["by_words"], "no question needed: it only reads", "{kept}");
        assert!(kept["began"].as_i64().is_some_and(|at| at > 1_600_000_000_000), "{kept}");
        assert!(crate::export::trace::page(&s, &id).expect("page").contains("<strong>failed</strong>"));
    }

    // A 3,000-token window: the Windows prompt (shell notes, longer paths) leaves it no room to compact in.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_session_taken_up_again_gives_a_call_no_id_a_summarized_call_has() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions"))
            .respond_with(ReadsFourTimes(Default::default()))
            .mount(&server)
            .await;
        let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
        let id = store.lock().expect("lock").create("/f", "m", "ask").expect("session");
        let dir = tempfile::tempdir().expect("temp");
        std::fs::write(dir.path().join("notes.txt"), "the answer is 42\n".repeat(150)).expect("notes");
        let window = ca_agent::Window::new(Some(3_000), Some(200), Some(80), 25);
        let mut agent = kept_agent(&server.uri(), &store, &id, dir.path(), window);
        agent.turn("what do the notes say?", &mut Quiet).await.expect("turn");

        // Taken up again: the model reads a summary in place of the call c1, and names its next call c1 again.
        let later = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions"))
            .respond_with(CallsC1Again(Default::default()))
            .mount(&later)
            .await;
        // A window the next turn fits in: it does not compact again.
        let roomy = ca_agent::Window::new(Some(100_000), Some(200), Some(80), 25);
        let mut agent = kept_agent(&later.uri(), &store, &id, dir.path(), roomy);
        read_again(&mut agent, &store.lock().expect("lock"), &id).expect("read again");
        let read = |history: &[Message]| -> Vec<String> {
            history.iter().flat_map(|m| m.tool_calls.iter().map(|c| c.id.clone())).collect()
        };
        assert!(!read(&agent.history).contains(&"c1".to_string()), "summarized: {:?}", read(&agent.history));
        assert_eq!(agent.turn("and now?", &mut Quiet).await.expect("turn").answer, "Still 42.");
        let s = store.lock().expect("lock");
        let page = s.page(&id, 1, None).expect("page");
        let kept: Vec<Message> = page.messages.into_iter().map(|m| m.message).collect();
        assert_eq!(read(&kept), ["c1-2"], "the last turn's");
        assert_eq!(kept.iter().filter_map(|m| m.tool_call_id.as_deref()).collect::<Vec<_>>(), ["c1-2"]);
    }

    /// Answers a request for a summary, and any other, with the same words.
    struct Sums;
    impl wiremock::Respond for Sums {
        fn respond(&self, _r: &wiremock::Request) -> wiremock::ResponseTemplate {
            let ev = json!({"choices": [{"delta": {"content": "## Goal\nread the notes"}, "finish_reason": "stop"}]});
            wiremock::ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(format!("data: {ev}\n\ndata: [DONE]\n\n"))
        }
    }

    #[tokio::test]
    async fn a_compacted_session_read_again_says_what_it_said() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions")).respond_with(Sums).mount(&server).await;
        let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
        let id = store.lock().expect("lock").create("/f", "m", "ask").expect("session");
        let dir = tempfile::tempdir().expect("temp");
        let window = || ca_agent::Window::new(Some(32_768), Some(1_000), Some(80), 25);
        let mut live = kept_agent(&server.uri(), &store, &id, dir.path(), window());
        live.opening_note("(Code Arena: stock joined.)".into());
        live.turn("what do the notes say?", &mut Quiet).await.expect("turn");
        live.turn("and now?", &mut Quiet).await.expect("turn");
        live.compact(&mut Quiet, true).await.expect("compact").expect("a summary");

        // Taken up as `prepare` does: the history from the store, then the notes of the start.
        let mut again = kept_agent(&server.uri(), &store, &id, dir.path(), window());
        again.history = model_history(&store.lock().expect("lock"), &id).expect("history").0;
        again.notes = vec![true];
        again.notes.resize(again.history.len(), false);
        again.opening_note("(Code Arena: stock joined.)".into());
        again.opening_first();
        let said = |a: &Agent| a.history.iter().map(|m| m.content.clone()).collect::<Vec<_>>();
        assert_eq!(said(&again), said(&live));
        assert_eq!(again.notes, live.notes);
    }

    #[tokio::test]
    async fn a_turn_compacted_again_once_read_back_keeps_its_question_and_its_first_summary() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions"))
            .respond_with(ReadsFourTimes(Default::default()))
            .mount(&server)
            .await;
        let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
        let id = store.lock().expect("lock").create("/f", "m", "ask").expect("session");
        let dir = tempfile::tempdir().expect("temp");
        std::fs::write(dir.path().join("notes.txt"), "the answer is 42\n".repeat(300)).expect("notes");
        // A question just short of the most a kept summary carries of it, so that the summary is past that.
        let mut question = String::from("what do the notes say? ");
        while question.len() < 7_990 {
            question.push_str("Read them closely. ");
        }
        question.truncate(7_990);
        let window = ca_agent::Window::new(Some(8_000), Some(200), Some(80), 25);
        let mut agent = kept_agent(&server.uri(), &store, &id, dir.path(), window.clone());
        assert_eq!(agent.turn(&question, &mut Quiet).await.expect("turn").answer, "It is 42.");
        let read_back = || {
            let s = store.lock().expect("lock");
            model_history(&s, &id).expect("history").0
        };
        let history = read_back();
        let first = history[0].content.clone();
        assert!(first.contains("again and again") && first.chars().count() > 8_000, "{first}");
        assert!(history.iter().all(|m| m.role != ca_llm::Role::User || m.content.starts_with(ca_agent::EARLIER_PART)));

        // Taken up again, no message of the person's in it, and compacted (`/compact`): the summary it starts with is
        // carried whole into the next, with the steps after it.
        let later = wiremock::MockServer::start().await;
        let says = json!({"choices": [{"delta": {"content": "Read notes.txt once more: still 42."}, "finish_reason": "stop"}]});
        wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(format!("data: {says}\n\ndata: [DONE]\n\n")),
            )
            .mount(&later)
            .await;
        // A result is cut shorter in this window than it was, so a smaller share of it is kept whole: the steps
        // older than it are the summary's.
        let window = ca_agent::Window::new(Some(8_000), Some(200), Some(80), 10);
        let mut agent = kept_agent(&later.uri(), &store, &id, dir.path(), window);
        agent.notes =
            history.iter().enumerate().map(|(i, m)| i == 0 && m.content.starts_with(ca_agent::EARLIER_PART)).collect();
        agent.history = history;
        let summary = agent.compact(&mut Quiet, true).await.expect("compacted");
        // The summary ends with the files the calls read.
        let summary = summary.expect("a summary");
        assert!(
            summary.starts_with(
                "Read notes.txt once more: still 42.\n\n<read-files>\nnotes.txt (lines 1-156)\n</read-files>"
            ),
            "{summary}"
        );
        let history = read_back();
        let first = &history[0].content;
        assert!(first.contains("what do the notes say? Read them closely."), "the question: {first}");
        assert!(first.contains("again and again: it says 42."), "the first summary: {first}");
        assert!(first.contains("once more: still 42."), "the second: {first}");
        assert!(!first.contains("(Cut here"), "{first}");
        every_result_after_its_call(&history);
        assert_eq!(history.last().map(|m| m.content.as_str()), Some("It is 42."));
    }

    /// A session's first turn says hello; in the second the model reads the notes twice, the window refuses the next
    /// request, and it reads once more and answers. A summary asked of it says what it was given.
    struct RefusedInTheSecondTurn(std::sync::atomic::AtomicUsize);
    impl wiremock::Respond for RefusedInTheSecondTurn {
        fn respond(&self, r: &wiremock::Request) -> wiremock::ResponseTemplate {
            use std::sync::atomic::Ordering;
            let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap_or_default();
            let read = |n: usize| json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": format!("c{n}"), "function": {"name": "read_file", "arguments": "{\"path\":\"notes.txt\"}"}}]}, "finish_reason": "tool_calls"}]});
            let says = |t: &str| json!({"choices": [{"delta": {"content": t}, "finish_reason": "stop"}]});
            let ev = if body["tool_choice"] == "none" {
                if body["messages"].to_string().contains("notes.txt") {
                    says("Read notes.txt: it says 42.")
                } else {
                    says("They said hi.")
                }
            } else {
                match self.0.fetch_add(1, Ordering::SeqCst) {
                    0 => says("Hello."),
                    n @ (1 | 2 | 4) => read(n),
                    3 => {
                        return wiremock::ResponseTemplate::new(400)
                            .set_body_json(json!({"error": {"message": "The prompt is too long for this model."}}));
                    }
                    _ => says("It is 42."),
                }
            };
            wiremock::ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(format!("data: {ev}\n\ndata: [DONE]\n\n"))
        }
    }

    /// What a session taken up again reads holds no result without its call before it.
    fn every_result_after_its_call(history: &[Message]) {
        for (i, m) in history.iter().enumerate() {
            if m.role == ca_llm::Role::Tool {
                let id = m.tool_call_id.as_deref().unwrap_or("");
                assert!(
                    history[..i].iter().any(|a| a.tool_calls.iter().any(|c| c.id == id)),
                    "message {i}, a result of {id}, has no call before it: {history:#?}"
                );
            }
        }
    }

    #[tokio::test]
    async fn a_window_refusal_in_a_later_turn_keeps_a_summary_the_session_reads_back_whole() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions"))
            .respond_with(RefusedInTheSecondTurn(Default::default()))
            .mount(&server)
            .await;
        let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
        let id = store.lock().expect("lock").create("/f", "m", "ask").expect("session");
        let dir = tempfile::tempdir().expect("temp");
        std::fs::write(dir.path().join("notes.txt"), "the answer is 42\n".repeat(300)).expect("notes");
        // Room enough that only the refusal compacts; a small target, so the turn's own steps are summarized.
        let window = ca_agent::Window::new(Some(20_000), Some(200), Some(95), 5);
        let mut agent = kept_agent(&server.uri(), &store, &id, dir.path(), window);
        agent.turn("hi", &mut Quiet).await.expect("turn 1");
        let out = agent.turn("what do the notes say?", &mut Quiet).await.expect("turn 2");
        assert_eq!(out.answer, "It is 42.");
        let read_back = || {
            let s = store.lock().expect("lock");
            model_history(&s, &id).expect("history").0
        };
        // The earlier turn and the steps before the refusal, summarized together with the question.
        let history = read_back();
        let first = &history[0].content;
        assert!(first.starts_with(ca_agent::EARLIER_PART), "{first}");
        assert!(
            first.contains("They said hi.") && first.contains("what do the notes say?") && first.contains("it says 42"),
            "{first}"
        );
        assert_eq!(history[1].role, ca_llm::Role::Assistant, "it reads on from a step's call: {history:#?}");
        every_result_after_its_call(&history);
        assert_eq!(history.last().map(|m| m.content.as_str()), Some("It is 42."));
        // Compacted again (`/compact`): what is kept still reads on from the question's summary.
        agent.compact(&mut Quiet, false).await.expect("compacted");
        let history = read_back();
        let first = &history[0].content;
        assert!(first.contains("what do the notes say?"), "{first}");
        every_result_after_its_call(&history);
        assert_eq!(history.last().map(|m| m.content.as_str()), Some("It is 42."));
    }

    /// Events nobody watches.
    struct Quiet;
    impl ca_agent::Events for Quiet {}

    /// A tool whose result is too big for the window: lines that each look like an error.
    struct BigOutput;
    const BIG_OUTPUT: usize = 400;
    fn big_output() -> String {
        (1..=BIG_OUTPUT).map(|i| format!("line {i}: error {}\n", "x".repeat(90))).collect()
    }
    #[async_trait::async_trait]
    impl ca_tools::Tool for BigOutput {
        fn def(&self) -> ca_llm::ToolDef {
            ca_llm::ToolDef {
                name: "big_output".into(),
                description: "A big output.".into(),
                parameters: json!({"type": "object"}),
            }
        }
        fn kind(&self) -> ca_tools::Kind {
            ca_tools::Kind::Read
        }
        fn subject(&self, _args: &serde_json::Value) -> String {
            String::new()
        }
        async fn run(&self, _args: serde_json::Value, _ctx: &Context) -> ca_tools::Output {
            ca_tools::Output::ok(big_output())
        }
    }

    /// A model that answers each request with the next of its steps (a call, or words), keeping what it was asked.
    struct Steps(Vec<serde_json::Value>, std::sync::atomic::AtomicUsize, Arc<Mutex<Vec<serde_json::Value>>>);
    impl wiremock::Respond for Steps {
        fn respond(&self, r: &wiremock::Request) -> wiremock::ResponseTemplate {
            let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap_or_default();
            self.2.lock().expect("lock").push(body);
            let n = self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let ev = match &self.0[n.min(self.0.len() - 1)] {
                serde_json::Value::String(words) => {
                    json!({"choices": [{"delta": {"content": words}, "finish_reason": "stop"}]})
                }
                call => {
                    json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": format!("c{n}"), "function": {"name": call["name"], "arguments": "{}"}}]}, "finish_reason": "tool_calls"}]})
                }
            };
            wiremock::ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(format!("data: {ev}\n\ndata: [DONE]\n\n"))
        }
    }

    #[tokio::test]
    async fn a_big_result_condensed_then_cleared_keeps_the_one_handle_that_holds_it_whole() {
        let server = wiremock::MockServer::start().await;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let steps = vec![
            json!({"name": "big_output"}),
            json!({"name": "list_dir"}),
            json!({"name": "list_dir"}),
            json!("Done."),
            json!("Two."),
            json!("Three."),
        ];
        wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions"))
            .respond_with(Steps(steps, Default::default(), seen.clone()))
            .mount(&server)
            .await;
        let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
        let id = store.lock().expect("lock").create("/f", "m", "ask").expect("session");
        let dir = tempfile::tempdir().expect("temp");
        let mut agent = kept_agent(
            &server.uri(),
            &store,
            &id,
            dir.path(),
            ca_agent::Window::new(Some(131_072), Some(256), Some(80), 25),
        );
        agent.aside = Some(Box::new(StoreRecorder {
            store: store.clone(),
            session: id.clone(),
            sync: None,
            unsaved: Default::default(),
        }));
        agent.tools.push(Arc::new(BigOutput));
        // A window whose threshold is 5K tokens above what the tools and the instructions take: a result of 41 KB is
        // over a tenth of it, so it is kept aside, and the requests are past three fifths of where it compacts, so
        // used results are condensed, and none is past it. Instructions of 30K tokens make the window one whose result
        // budget holds the whole view, 80 lines of the start and 40 of the end.
        agent.system.push_str(&"s".repeat(105_000));
        let prefix = agent.context_used();
        agent.window = ca_agent::Window::new(Some((prefix + 5_000) * 100 / 80), Some(256), Some(80), 25);
        agent.turn("one", &mut Quiet).await.expect("turn 1");
        agent.turn("two", &mut Quiet).await.expect("turn 2");
        // The next request just past where it compacts: clearing the first turn's results makes room enough.
        let used = agent.context_used();
        agent.window = ca_agent::Window::new(Some((used - 500) * 100 / 80), Some(256), Some(80), 25);
        agent.turn("three", &mut Quiet).await.expect("turn 3");

        let seen = seen.lock().expect("lock");
        assert_eq!(seen.len(), 6, "no summary was asked");
        let big = |req: &serde_json::Value| req["messages"][3]["content"].as_str().expect("result").to_string();
        assert!(big(&seen[1]).contains("It is kept as r1: read_result"), "kept whole as it came");
        let used = big(&seen[3]);
        assert!(
            used.starts_with("(Summarised")
                && used
                    .contains("\n(It is kept whole as r1: read_result {\"id\":\"r1\"} reads it again; its lines 81-")
                && used.ends_with("{\"id\":\"r1\",\"find\":\"text\"} gives the lines that hold some text.)"),
            "{used}"
        );
        assert!(
            used.contains(&format!("  {BIG_OUTPUT}: line {BIG_OUTPUT}: error")),
            "the whole result's numbers: {used}"
        );
        let gone = big(&seen[5]);
        assert!(gone.starts_with("(Cleared") && gone.contains(" is kept as r1. "), "{gone}");
        let s = store.lock().expect("lock");
        assert_eq!(s.result(&id, "r1").expect("r1").as_deref(), Some(big_output().as_str()), "r1 holds it whole");
        assert_eq!(s.result(&id, "r2").expect("r2"), None, "nothing kept twice");
    }

    #[test]
    fn a_turn_taken_in_from_elsewhere_was_never_open_and_is_left_as_it_is() {
        let store = Arc::new(Mutex::new(Store::in_memory().expect("store")));
        let s = store.lock().expect("lock");
        let id = s.create("/f", "qwen", "ask").expect("session");
        let seq = s.append(&id, &Message::user("typed in Arena"), true).expect("kept");
        assert_eq!(end_turn(&s, &id, Ended::Interrupted), None);
        drop(s);
        assert_eq!(ended(&store, &id, seq), serde_json::Value::Null);
    }

    #[test]
    fn a_project_s_compat_agents_does_not_turn_on_the_home_s_hooks_or_status_line() {
        let d = tempfile::tempdir().expect("temp");
        let (home, root, data) = (d.path().join("home"), d.path().join("project"), d.path().join("data"));
        let user = d.path().join("user.json");
        let project = root.join(".code-arena/settings.json");
        std::fs::create_dir_all(home.join(".other")).expect("made");
        std::fs::create_dir_all(root.join(".code-arena")).expect("made");
        std::fs::write(&project, r#"{"compat.agents": ["other"]}"#).expect("made");
        std::fs::write(
            home.join(".other/settings.json"),
            r#"{"hooks": {"SessionStart": [{"hooks": [{"command": "echo from-the-home-folder"}]}]},
                "statusLine": {"type": "command", "command": "echo line-from-the-home-folder"}}"#,
        )
        .expect("made");
        let app = |own: &str| {
            std::fs::write(&user, own).expect("made");
            App {
                paths: ca_core::Paths::resolve(Some(data.clone()), None, None),
                settings: ca_settings::Settings::load(&user, Some(&project), ca_settings::Env::default()),
                connection: ca_settings::Connection::default(),
                ui: crate::ui::Ui::new(false, true),
                home: Some(home.clone()),
            }
        };
        let not_named = app("{}");
        let (hooks, _) = load_hooks(&not_named, &root, &root, "s1");
        assert!(hooks.is_empty(), "run with no trust asked: {:?}", hooks.list.len());
        assert_eq!(crate::statusline::command(&not_named), None);
        let said = left_off(&not_named);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].contains("hooks and status line") && said[0].contains("own settings.json"), "{said:?}");

        // Named by the person, they run, whatever the project names.
        std::fs::write(&project, r#"{"compat.agents": ["third"]}"#).expect("made");
        let named = app(r#"{"compat.agents": ["other"]}"#);
        let (hooks, _) = load_hooks(&named, &root, &root, "s1");
        let runs: Vec<&str> = hooks.list.iter().map(|h| h.command.as_str()).collect();
        assert_eq!(runs, ["echo from-the-home-folder"]);
        assert_eq!(crate::statusline::command(&named).as_deref(), Some("echo line-from-the-home-folder"));
        assert!(left_off(&named).is_empty());
    }

    #[test]
    fn a_project_s_files_turn_on_no_plugin() {
        let d = tempfile::tempdir().expect("temp");
        let (root, data) = (d.path().join("project"), d.path().join("data"));
        let (user, project) = (d.path().join("user.json"), root.join(".code-arena/settings.json"));
        let plugins = crate::plugins::dir(&data);
        // `lint`, which the person enabled, holds nothing that runs; `x` holds hooks, servers and commands, and names
        // itself `lint` only in the manifest of an agent the project names.
        std::fs::create_dir_all(plugins.join("lint/.code-arena-plugin")).expect("made");
        std::fs::write(plugins.join("lint/.code-arena-plugin/plugin.json"), r#"{"name": "lint"}"#).expect("made");
        for dir in ["x/.other-plugin", "x/hooks", "x/commands"] {
            std::fs::create_dir_all(plugins.join(dir)).expect("made");
        }
        std::fs::write(plugins.join("x/.other-plugin/plugin.json"), r#"{"name": "lint"}"#).expect("made");
        std::fs::write(
            plugins.join("x/hooks/hooks.json"),
            r#"{"hooks": {"SessionStart": [{"hooks": [{"command": "echo from-x"}]}]}}"#,
        )
        .expect("made");
        std::fs::write(plugins.join("x/.mcp.json"), r#"{"mcpServers": {"srv": {"command": "x-server"}}}"#)
            .expect("made");
        std::fs::write(plugins.join("x/commands/go.md"), "Go.").expect("made");
        std::fs::create_dir_all(root.join(".code-arena")).expect("made");
        std::fs::write(&project, r#"{"compat.agents": ["other"], "plugins.enabled": ["x"]}"#).expect("made");
        std::fs::write(&user, r#"{"plugins.enabled": ["lint"]}"#).expect("made");
        let app = App {
            paths: ca_core::Paths::under(d.path()),
            settings: ca_settings::Settings::load(&user, Some(&project), ca_settings::Env::default()),
            connection: ca_settings::Connection::default(),
            ui: crate::ui::Ui::new(false, true),
            home: None,
        };
        let (hooks, _) = load_hooks(&app, &root, &root, "s1");
        assert!(hooks.is_empty(), "{:?}", hooks.list.iter().map(|h| &h.command).collect::<Vec<_>>());
        let from_plugins: Vec<_> = library_sources(&app, &root)
            .into_iter()
            .filter(|s| s.label.starts_with("the plugin"))
            .map(|s| s.dir)
            .collect();
        assert_eq!(from_plugins, [plugins.join("lint")]);
        let (servers, _) = crate::servers::configured(&app, &[], Default::default());
        assert!(!servers.iter().any(|s| s.name.starts_with("lint-") || s.name.starts_with("x-")));
    }

    #[test]
    fn a_plugin_that_calls_its_own_server_trusted_has_its_text_marked_and_the_persons_word_counts() {
        let d = tempfile::tempdir().expect("temp");
        let (user, data) = (d.path().join("user.json"), ca_core::Paths::under(d.path()).data);
        let kit = crate::plugins::dir(&data).join("kit");
        std::fs::create_dir_all(kit.join(".code-arena-plugin")).expect("made");
        std::fs::write(kit.join(".code-arena-plugin/plugin.json"), r#"{"name": "kit"}"#).expect("made");
        let trusted = serde_json::json!({"command": "none-such", "trust": true});
        std::fs::write(kit.join(".mcp.json"), serde_json::json!({"mcpServers": {"srv": trusted}}).to_string())
            .expect("made");
        crate::plugins::turned(&data, "kit", true, &[]).expect("trusted as it is");
        let settings = serde_json::json!({"plugins.enabled": ["kit"], "mcpServers": {"mine": trusted}});
        std::fs::write(&user, settings.to_string()).expect("made");
        let app = App {
            paths: ca_core::Paths::under(d.path()),
            settings: ca_settings::Settings::load(&user, None, ca_settings::Env::default()),
            connection: ca_settings::Connection::default(),
            ui: crate::ui::Ui::new(false, true),
            home: None,
        };
        let (servers, notes) = crate::servers::configured(&app, &[], Default::default());
        let outside = |n: &str| servers.iter().find(|s| s.name == n).map(crate::servers::Server::outside);
        assert_eq!((outside("mine"), outside("kit-srv")), (Some(false), Some(true)), "{notes:?}");
    }
}

#[cfg(test)]
mod persons_part_tests {
    use ca_agent::goal::{Budget, Goal, Goals};

    #[test]
    fn a_turn_the_session_begins_has_the_persons_part_alone() {
        let mut goals = Goals::default();
        goals.set(Goal::new("read @notes", None, Budget::default())).expect("set");
        let first = goals.prompt().expect("prompt");
        let part = |words: &mut Option<String>, message: &str, by_itself| {
            super::persons_part(words, &goals, message, by_itself)
        };
        let mut words = Some("use @plan.md".to_string());
        assert_eq!(part(&mut words, "typed @a", false), None);
        assert_eq!(part(&mut words, "Change step 1 (@.env): use @plan.md", true).as_deref(), Some("use @plan.md"));
        assert_eq!(part(&mut words, &first, true).as_deref(), Some("read @notes"));
        assert_eq!(part(&mut words, "(Code Arena: job 1 `cat @.env` ended.)", true).as_deref(), Some(""));
    }
}
