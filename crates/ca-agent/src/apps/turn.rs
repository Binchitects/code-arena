//! A turn whose model is an app: the person's words go to the app, what it says and does is shown as the chat's
//! events, each of its asks is decided by the session's mode, kept rules, Laya and the person, and the chat keeps a
//! plain-text copy of the turn (the person's words, the app's answer) with the app's session to go on.
//!
//! A sub-agent's task given to such a program ([`crate::task`]) is heard by the same loop, held closer ([`Strict`]).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ca_llm::Message;
use ca_tools::Output;

use super::{AppError, AppKind, Got, Source, TurnSettings, app_model};
use crate::policy::Mode;
use crate::policy::why::{Decided, Ground};
use crate::turn::{Call, Events, TurnError, TurnOutcome};

/// The session's mode as it changes, watched since before the turn began.
type Modes = Option<tokio::sync::watch::Receiver<Mode>>;

/// The most a program may say in one task, in bytes: past it, it is ended.
const MOST_SAID: usize = 16 * 1024 * 1024;

/// What a sub-agent's program is held to beyond what a chat's app is, and what was seen of it.
pub(crate) struct Strict {
    /// How long it may still work; the time a question waits for the person is not counted.
    pub left: Duration,
    /// The most it may say, in bytes.
    pub most: usize,
    said: usize,
    /// It was ended at the limit of its time.
    pub late: bool,
    /// Commands and changes it reported without having asked, in the order they came.
    pub unasked: Vec<(String, String)>,
    /// The files whose change it asked about and was allowed, and those it was refused: where each really was when it
    /// asked, so that a link put in its place later does not carry the answer to another file.
    pub allowed: HashSet<PathBuf>,
    pub denied: HashSet<PathBuf>,
    /// Files outside its folder that it said it changed.
    pub outside: BTreeSet<PathBuf>,
    /// The question being asked is about a call it did not say in a form that can be judged: who asks says so.
    pub unclear: Arc<AtomicBool>,
}

impl Strict {
    pub fn new(limit: Duration) -> Strict {
        Strict {
            left: limit,
            most: MOST_SAID,
            said: 0,
            late: false,
            unasked: vec![],
            allowed: HashSet::new(),
            denied: HashSet::new(),
            outside: BTreeSet::new(),
            unclear: Arc::default(),
        }
    }

    /// `work`, for as long as is left: `None` when it was not done by then.
    pub async fn within<T>(&mut self, work: impl std::future::Future<Output = T>) -> Option<T> {
        let began = tokio::time::Instant::now();
        let done = tokio::time::timeout(self.left, work).await.ok();
        self.left = self.left.saturating_sub(began.elapsed());
        self.late |= done.is_none();
        done
    }

    /// What it said, counted: whether that is more than it may say.
    fn too_much(&mut self, got: &Got) -> bool {
        // Each path is looked up on the disk, which weighs more than its letters.
        const PATH: usize = 256;
        self.said += 64
            + match got {
                Got::Text(t) | Got::Thinking(t) | Got::Notice(t) => t.len(),
                Got::ToolEnd { text, wrote, .. } => {
                    text.len() + wrote.iter().map(|w| w.as_os_str().len() + PATH).sum::<usize>()
                }
                Got::ToolStart(t) | Got::Ask { tool: t, .. } => {
                    let paths: usize = t.paths.iter().map(|p| p.len() + PATH).sum();
                    t.subject.len() + t.arguments.to_string().len() + paths
                }
                _ => 0,
            };
        self.said > self.most
    }

    /// Whether the mode by itself lets a call of this kind run for the session's own agent: a rule or an "always" the
    /// person gave that agent is not given to another program.
    pub fn mode_answers(mode: Mode, kind: ca_tools::Kind) -> bool {
        match kind {
            ca_tools::Kind::Read => true,
            ca_tools::Kind::Edit => matches!(mode, Mode::AutoEdit | Mode::Yolo),
            _ => mode == Mode::Yolo,
        }
    }
}

/// What came of a turn as it was heard: how it went, its words, and why it ended.
pub(crate) type Heard = (TurnOutcome, String, Result<String, AppError>);

impl crate::Agent {
    /// The turn of `words` (the person's message as the model would read it, `@files` and all), given to the app
    /// the session's model names. The person's message was kept already.
    pub(crate) async fn app_turn(&mut self, words: &str, events: &mut dyn Events) -> Result<TurnOutcome, TurnError> {
        let model = self.model.clone();
        let Some((kind, own_model)) = app_model(&model) else {
            return Err(TurnError::App(format!("{model} names no app")));
        };
        if self.gateway.meter.limited() {
            return Err(TurnError::App(crate::cost::app_refused(kind.product())));
        }
        // What the app does without asking would not be held to the list.
        if let Some(list) = self.policy.tool_limit() {
            return Err(TurnError::App(format!(
                "{} is not used in a run that may use only some tools (its tool list: {}), which cannot hold a program with tools of its own",
                kind.product(),
                list.join(", ")
            )));
        }
        // Watched from before the mode is read for the turn, so that no change is missed while the app starts.
        let mut modes: Modes = self.policy.live().map(|l| l.watch());
        let settings = TurnSettings {
            model: own_model.map(str::to_string),
            thinking: self.thinking.clone(),
            mode: self.policy.mode(),
            cwd: self.ctx.workspace.cwd().to_path_buf(),
        };
        let key = super::live_key(&model, &self.thinking);
        let source = match self.apps.take_live(&key).await {
            Some(s) => s,
            None => {
                // A session of its own, begun now: what the chat said before (on another model, or before a rewind
                // or a fork) is not in it.
                let earlier = self.history.iter().any(|m| m.role == ca_llm::Role::Assistant);
                if earlier && !self.apps.sessions.contains_key(&kind) {
                    events.notice(&format!(
                        "{} begins a session of its own: the chat's earlier turns are not in it",
                        kind.product()
                    ));
                }
                self.apps.start(&model, &self.thinking, &settings.cwd).await.map_err(TurnError::App)?
            }
        };
        // Put back in the session's slot however the turn ends: dropped where it is (the person stopped it), it is
        // told to cancel at once and heard to its end in the background, so its session goes on.
        let mut held = Held {
            slot: self.apps.slot(),
            key: key.clone(),
            source: Some(source),
            finished: false,
            settle: self.apps.settle_wait(),
        };
        let Some(source) = held.source.as_mut() else { return Err(TurnError::App("no app".into())) };
        if let Err(e) = source.begin(words, &settings).await {
            // A model it does not offer leaves it as it was, for the next turn; one that ended is started again.
            if matches!(e, AppError::Ended(_)) || source.gone() {
                held.source = None;
            } else {
                held.finished = true;
            }
            return Err(TurnError::App(e.to_string()));
        }
        let (mut out, answer, ended) =
            self.hear(source.as_mut(), kind.product(), Some(kind), settings.mode, modes.take(), None, events).await;
        match ended {
            Ok(stop) => {
                held.finished = true;
                match stop.as_str() {
                    "max_tokens" | "max_turn_requests" => {
                        events.notice(&format!("{} stopped the turn at its own limit ({stop})", kind.product()))
                    }
                    "refusal" => events.notice(&format!("{} refused to go on with this turn", kind.product())),
                    _ => {}
                }
            }
            // The app ended or broke the protocol: started again at the next turn, with its session where it can.
            // What it said of its answer is kept.
            Err(e) => {
                held.source = None;
                self.keep_cut_answer();
                return Err(TurnError::App(e.to_string()));
            }
        }
        drop(held);
        events.step_end();
        self.streamed = Default::default();
        let _ = self.add(Message::assistant(answer.clone()), false);
        self.saved()?;
        out.answer = answer;
        out.refused = std::mem::take(&mut self.refused);
        log_usage(self, kind, &out);
        Ok(out)
    }

    /// Hears a turn begun in `source` to its end, each of its asks decided by the session's rules and the person. `modes`:
    /// the session's mode as it changes, `began_in` the one the turn began in. `kind`: the app whose session the chat
    /// keeps. `strict`: a sub-agent's program, held to that too.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn hear(
        &mut self,
        source: &mut dyn Source,
        product: &str,
        kind: Option<AppKind>,
        began_in: Mode,
        mut modes: Modes,
        mut strict: Option<&mut Strict>,
        events: &mut dyn Events,
    ) -> Heard {
        let mut out = TurnOutcome { steps: 1, ..Default::default() };
        let mut answer = String::new();
        let mut begun: HashSet<String> = HashSet::new();
        // Calls it asked about, whatever was said, each by what it said it does.
        let mut asked: HashMap<String, ca_tools::Kind> = HashMap::new();
        // Calls counted as done without asking.
        let mut counted: HashSet<String> = HashSet::new();
        let mut wrote_all: HashSet<PathBuf> = HashSet::new();
        // Calls refused here: what the app says of them after (failed, cancelled) is not shown as their run.
        let mut denied: HashSet<String> = HashSet::new();
        let mut tools: HashMap<String, super::Tool> = HashMap::new();
        let ended = loop {
            enum Step {
                Got(Result<Got, AppError>),
                Mode(Option<Mode>),
                Late,
            }
            let began = tokio::time::Instant::now();
            let left = strict.as_ref().map(|s| s.left);
            let step = tokio::select! {
                // One that never stops talking is always ready: its time is up all the same.
                biased;
                () = async {}, if left.is_some_and(|l| l.is_zero()) => Step::Late,
                m = async {
                    match modes.as_mut() {
                        Some(rx) => rx.changed().await.ok().map(|()| *rx.borrow_and_update()),
                        None => std::future::pending().await,
                    }
                } => Step::Mode(m),
                () = async {
                    match left {
                        Some(left) => tokio::time::sleep(left).await,
                        None => std::future::pending().await,
                    }
                } => Step::Late,
                g = source.next() => Step::Got(g),
            };
            if let Some(s) = strict.as_deref_mut() {
                s.left = s.left.saturating_sub(began.elapsed());
            }
            let got = match step {
                Step::Late => {
                    if let Some(s) = strict.as_deref_mut() {
                        s.late = true;
                    }
                    break Err(AppError::Ended(format!("{product} was ended at the limit of its time")));
                }
                Step::Mode(None) => {
                    modes = None;
                    continue;
                }
                // The mode made stricter while it works: it began with more leave than the mode now gives (Codex's
                // sandbox, Claude Code's mode are set as the turn begins), so its turn is stopped.
                Step::Mode(Some(now)) => {
                    if stricter(now, began_in) {
                        modes = None;
                        if strict.is_some() {
                            break Err(AppError::Ended(format!(
                                "the mode is now {}, and {product} began with more leave than that: it was ended",
                                now.name()
                            )));
                        }
                        events.notice(&format!(
                            "The mode is now {}: {}'s turn is stopped, since it began with more leave than that",
                            now.name(),
                            product
                        ));
                        source.cancel().await;
                    }
                    continue;
                }
                Step::Got(Ok(g)) => g,
                Step::Got(Err(e)) => break Err(e),
            };
            if let Some(s) = strict.as_deref_mut()
                && s.too_much(&got)
            {
                break Err(AppError::Ended(format!("{product} said more than it may in one task, and was ended")));
            }
            match got {
                Got::Text(t) => {
                    events.text(&t);
                    self.streamed.add(&t, "");
                    answer.push_str(&t);
                }
                Got::Thinking(t) => {
                    events.reasoning(&t);
                    self.streamed.add("", &t);
                }
                Got::Notice(n) => events.notice(&n),
                Got::Session(id) => {
                    // A sub-agent's program begins anew each time: nothing is kept of it.
                    if let Some(kind) = kind {
                        self.apps.sessions.insert(kind, id.clone());
                        if let Some(r) = self.recorder.as_mut() {
                            r.app_session(kind.name(), &id);
                        }
                    }
                }
                Got::ToolStart(tool) => {
                    if denied.contains(&tool.id) {
                        continue;
                    }
                    if begun.insert(tool.id.clone()) {
                        events.tool_start(&call_of(&tool));
                        out.tool_calls += 1;
                    }
                    // Also one shown begun as it asked, where it asked about something else than it now does.
                    if let Some(s) = strict.as_deref_mut()
                        && tool.kind != ca_tools::Kind::Read
                        && asked.get(&tool.id) != Some(&tool.kind)
                        && counted.insert(tool.id.clone())
                    {
                        s.unasked.push((tool.id.clone(), what_it_did(&tool)));
                    }
                    tools.insert(tool.id.clone(), tool);
                }
                Got::ToolEnd { id, text, is_error, wrote } => {
                    if let Some(s) = strict.as_deref_mut() {
                        for w in &wrote {
                            let whole = self.ctx.workspace.cwd().join(w);
                            if self.ctx.workspace.resolve(&whole.to_string_lossy()).is_err() {
                                s.outside.insert(whole);
                            }
                        }
                    }
                    if let (Some(s), Some(tool)) = (strict.as_deref_mut(), tools.get(&id)) {
                        // Refused, and said to have been done all the same.
                        if denied.contains(&id) && !is_error {
                            s.unasked.push((id.clone(), format!("{} (it was refused)", what_it_did(tool))));
                        }
                        if let Some((_, what)) = s.unasked.iter().find(|(i, _)| *i == id) {
                            events.notice(&format!("{product} did this without asking: {what}"));
                        }
                    }
                    // A call refused here ends as the app says it did: already shown as not run.
                    if !begun.contains(&id) || denied.contains(&id) {
                        continue;
                    }
                    let Some(tool) = tools.get(&id) else { continue };
                    let o = Output { text: self.ctx.secrets.hide(text), is_error, wrote: wrote.clone(), whole: None };
                    events.tool_end(&call_of(tool), &o, std::time::Duration::ZERO);
                    for w in wrote {
                        if wrote_all.insert(w.clone()) {
                            out.wrote.push(w);
                        }
                    }
                }
                Got::Ask { ask, mut tool } => {
                    // A path the app gives whole is judged as the session's own tools name it, relative to the
                    // folder; a deny rule written for the whole path holds too.
                    let whole = in_folder(&self.ctx.workspace, &mut tool);
                    let call = call_of(&tool);
                    // What was not read from a field the protocol names, and a path outside the session's folders
                    // (read or changed), asks whatever the mode and the rules say.
                    let outside = tool.paths.iter().any(|p| self.ctx.workspace.resolve(p).is_err());
                    let mut asks = !tool.structured || outside;
                    let mut hooked = None;
                    let mut hook_asks = false;
                    // Where each file is now, before anyone thinks about it: not where a link made meanwhile leads.
                    let places: Vec<PathBuf> = match tool.kind {
                        ca_tools::Kind::Edit if strict.is_some() => {
                            let ws = &self.ctx.workspace;
                            tool.paths.iter().map(|p| ws.resolve(p).unwrap_or_else(|_| ws.cwd().join(p))).collect()
                        }
                        _ => vec![],
                    };
                    if let Some(s) = strict.as_deref_mut() {
                        // Said to have begun before it asked, as some do: it asked.
                        if tools.get(&tool.id).is_none_or(|t| t.kind == tool.kind) {
                            s.unasked.retain(|(id, _)| *id != tool.id);
                            counted.remove(&tool.id);
                        }
                        let mode = self.policy.mode();
                        asks |= !Strict::mode_answers(mode, tool.kind);
                        // A read that asks even the session's own agent: what the person said "always" to, or a rule
                        // of theirs, was said to that one.
                        asks |= mode != Mode::Yolo && self.policy.secret_read(&tool.name, &tool.subject);
                        s.unclear.store(!tool.structured, Ordering::SeqCst);
                        // A hook that guards the agent's calls guards these: it may refuse one or have it asked
                        // about. That it would let one pass, or change it, is of the agent's own calls.
                        let pre = Self::pre_tool(&self.hooks.clone(), &tool.name, &own_arguments(&tool), events).await;
                        hooked = pre.block.map(|why| (Ground::HookBlocked, format!("A hook blocked this call: {why}")));
                        hook_asks = pre.permission.as_deref() == Some("ask");
                        asks |= hook_asks;
                    }
                    asked.insert(tool.id.clone(), tool.kind);
                    let permission = asks.then_some("ask");
                    let refused = whole.and_then(|w| {
                        let ruling = self.policy.rules_on(&tool.name, tool.kind, &w);
                        let ground = ruling.ground.clone();
                        ruling.refusal().map(|why| (ground, why))
                    });
                    let mut allowed = match refused.or(hooked) {
                        Some((ground, why)) => Err(Decided::refused(ground, why)),
                        None => self.judged(tool.kind, &call, permission, events).await.map(|a| a.decided),
                    };
                    // `permission` asks for more than a hook: what else asked is not said to be one.
                    if let Ok(d) | Err(d) = &mut allowed
                        && d.ground == Ground::HookAsks
                        && !hook_asks
                    {
                        d.ground = Ground::AppCall;
                    }
                    if let Some(s) = strict.as_deref_mut() {
                        for whole in places {
                            let (to, from) = match &allowed {
                                Ok(_) => (&mut s.allowed, &mut s.denied),
                                Err(_) => (&mut s.denied, &mut s.allowed),
                            };
                            from.remove(&whole);
                            to.insert(whole);
                        }
                    }
                    let said = source.answer(ask, allowed.is_ok()).await;
                    match allowed {
                        Ok(decided) => {
                            events.tool_decided(&call, &decided);
                            denied.remove(&tool.id);
                            if begun.insert(tool.id.clone()) {
                                events.tool_start(&call);
                                out.tool_calls += 1;
                            }
                        }
                        Err(decided) => {
                            events.tool_decided(&call, &decided);
                            events.tool_not_run(&call, &decided.told(), true);
                            denied.insert(tool.id.clone());
                        }
                    }
                    tools.insert(tool.id.clone(), tool);
                    if let Err(e) = said {
                        break Err(e);
                    }
                }
                Got::Usage(u) => out.usage = u,
                Got::Done(stop) => break Ok(stop),
            }
        };
        (out, answer, ended)
    }
}

/// The app's source, held by its turn and put back in the session's slot however the turn ends: ready, or (its
/// turn stopped) ending that turn in the background.
struct Held {
    slot: super::Slot,
    key: String,
    source: Option<Box<dyn super::Source>>,
    finished: bool,
    settle: std::time::Duration,
}

impl Drop for Held {
    fn drop(&mut self) {
        let Some(source) = self.source.take() else { return };
        let key = self.key.clone();
        let parked = if self.finished {
            super::Parked::Ready { key, source }
        } else {
            // With no runtime to hear it end, it is ended here.
            let Some(task) = super::settle(source, self.settle) else { return };
            super::Parked::Settling { key, task }
        };
        if let Ok(mut s) = self.slot.lock() {
            *s = Some(parked);
        }
    }
}

/// Whether `now` gives an app less leave than the mode its turn began in: plan after any other, ask after auto-edit
/// or yolo.
fn stricter(now: Mode, began: Mode) -> bool {
    let rank = |m: Mode| match m {
        Mode::Plan => 0,
        Mode::Ask => 1,
        Mode::AutoEdit => 2,
        Mode::Yolo => 3,
    };
    rank(now) <= 1 && rank(now) < rank(began)
}

/// A file tool's whole path inside the session's working folder, given as the session's own tools name it (relative
/// to the folder): the whole path it had, when it was changed.
fn in_folder(ws: &ca_workspace::Workspace, tool: &mut super::Tool) -> Option<String> {
    if !matches!(tool.name.as_str(), "read_file" | "edit_file" | "write_file")
        || tool.paths.len() != 1
        || tool.paths[0] != tool.subject
        || !std::path::Path::new(&tool.subject).is_absolute()
    {
        return None;
    }
    let real = ws.resolve(&tool.subject).ok()?;
    let cwd = std::fs::canonicalize(ws.cwd()).unwrap_or_else(|_| ws.cwd().to_path_buf());
    let rel = real.strip_prefix(&cwd).or_else(|_| real.strip_prefix(ws.cwd())).ok()?;
    if rel.as_os_str().is_empty() {
        return None;
    }
    let shown = rel.to_string_lossy().replace('\\', "/");
    Some(std::mem::replace(&mut tool.subject, shown))
}

/// A call's arguments as the agent's own tool of that name would have them, for the hooks that read them; what has
/// none of the agent's names is given as the program said it.
fn own_arguments(tool: &super::Tool) -> serde_json::Value {
    match tool.name.as_str() {
        "run_shell" => serde_json::json!({"command": tool.subject}),
        "read_file" | "edit_file" | "write_file" => {
            serde_json::json!({"path": tool.paths.first().unwrap_or(&tool.subject)})
        }
        _ => tool.arguments.clone(),
    }
}

/// A call in a few words, for what is said of those nobody was asked about.
fn what_it_did(tool: &super::Tool) -> String {
    format!("{} {}", tool.name, tool.subject.chars().take(200).collect::<String>().replace('\n', " "))
}

fn call_of(tool: &super::Tool) -> Call<'_> {
    Call { id: &tool.id, name: &tool.name, subject: &tool.subject, arguments: &tool.arguments }
}

/// A line in the usage log (`CODE_ARENA_USAGE_LOG`) for the turn: the app's name and what it said it used, never
/// the words. Its cost is the app's own (a plan's, not billed here), so none is said.
fn log_usage(agent: &crate::Agent, kind: super::AppKind, out: &TurnOutcome) {
    let Some(log) = agent.gateway.usage_log.as_ref() else { return };
    let line = serde_json::json!({
        "time": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0),
        "model": agent.model,
        "source": format!("app:{}", kind.name()),
        "purpose": "turn",
        "session": agent.gateway.session,
        "prompt": out.usage.prompt,
        "cached": out.usage.cached,
        "completion": out.usage.completion,
        "tool_calls": out.tool_calls,
    });
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log) {
        let _ = writeln!(f, "{line}");
    }
}
