//! A sub-agent whose definition names a program (`app: NAME`): its task is done by that program and not by a model of
//! the session's. It is held to what a sub-agent of the session's own is held to, and closer where the program has rules
//! of its own:
//!
//! - It is started only where the person turned it on or named it in their own settings, and a definition that is not
//!   theirs (a project's, a plugin's), or a skill, starts one only once they say so.
//! - It works in a git worktree of its own, or not at all; it runs in the sandbox the sub-agent's commands would.
//! - Each of its questions goes through the session's rules, and to the person with its name. The mode answers what it
//!   answers for the session's own agent; a rule or an "always" given to that agent answers nothing here.
//! - What it changed without asking is asked about before it is put into the folder, where the mode asks about edits.
//! - One works at a time, for as long as `apps.taskMinutes` says, and it has ended, with all it started, before its
//!   worktree is read. [`Hold`] keeps that order however the task ends.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ca_llm::Thinking;
use ca_tools::{Context, Kind, Output, untrusted};
use serde_json::json;
use tokio::sync::OwnedSemaphorePermit;

use super::{Begun, Crew, End, Ending, Job, Steps, Stop, SubEvent, TaskTool, agent_of, ctx_call, stopped};
use crate::apps::others::Ready;
use crate::apps::{AppError, Source, Strict, TurnSettings, to_its_end};
use crate::policy::{ASKS, Answer, Approver, Decision, Mode, Question};
use crate::worktree::helper::{self as apart, Own};
use crate::{Agent, Refused};

/// How long one that is ended at its limit may take to end by itself.
const SETTLE: Duration = Duration::from_secs(10);
/// The most characters of its report.
const REPORT: usize = 100_000;
/// The most files or calls named in a line.
const NAMED: usize = 10;

/// The program at work, its worktree and its place: the program ends first, and only then is the worktree let go and
/// the place another's, also when the turn is dropped where it is.
struct Hold {
    source: Option<Box<dyn Source>>,
    ready: Ready,
    own: Option<Own>,
    place: Option<OwnedSemaphorePermit>,
}

impl Hold {
    /// Whether nothing of it runs any more.
    async fn end(&mut self) -> bool {
        if let Some(s) = self.source.as_mut() {
            s.end().await;
        }
        self.source = None;
        // One that was still starting, too.
        self.ready.launch.ended().await
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        let (source, own, place) = (self.source.take(), self.own.take(), self.place.take());
        if source.is_none() && own.is_none() {
            return;
        }
        let launch = self.ready.launch.clone();
        let rest = async move {
            if let Some(mut s) = source {
                s.end().await;
            }
            launch.ended().await;
            drop(own);
            drop(place);
        };
        // With no runtime to wait in, they are dropped as they are: the program is ended by that.
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(rest);
        }
    }
}

/// The session's person, asked in the program's name. An "always" is not offered, and a yes is for the one call: what
/// is said here is never said to the session's own agent.
struct Named {
    person: Arc<dyn Approver>,
    who: String,
    /// The call was not said in a form that can be judged ([`Strict::unclear`]).
    unclear: Arc<AtomicBool>,
}

/// The most characters shown of what such a call was given.
const GIVEN: usize = 600;

/// The program's words, and a file's, as a person is shown them: no control character of theirs acts on a terminal, and
/// none turns the words around. A command keeps its lines.
fn clean(text: &str, lines: bool) -> String {
    let turns = |c: char| matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let bad = |c: char| (c.is_control() && !(lines && matches!(c, '\n' | '\t'))) || turns(c);
    text.chars().map(|c| if bad(c) { '\u{fffd}' } else { c }).collect()
}

#[async_trait::async_trait]
impl Approver for Named {
    async fn ask(&self, q: &Question<'_>) -> Option<Answer> {
        let mut title = format!("{}{ASKS}{}", self.who, clean(q.title, false));
        // Its subject may then be no more than what the program calls the thing: what it gave is shown with it.
        if self.unclear.load(Ordering::SeqCst) {
            let given = clean(&q.arguments.to_string(), false);
            let cut = if given.chars().count() > GIVEN { "…" } else { "" };
            let given: String = given.chars().take(GIVEN).collect();
            title.push_str(&format!(" It did not say clearly what this does. What it gave: {given}{cut}"));
        }
        let subject = clean(q.subject, true);
        let said = self.person.ask(&Question { title: &title, subject: &subject, always: None, ..*q }).await;
        said.map(|a| if a == Answer::Always { Answer::Yes } else { a })
    }
    fn has_a_person(&self) -> bool {
        self.person.has_a_person()
    }
    fn asks_for(&self) -> Option<&str> {
        Some(&self.who)
    }
}

fn listed(all: &[String]) -> String {
    let mut out = all.iter().take(NAMED).cloned().collect::<Vec<_>>().join(", ");
    if all.len() > NAMED {
        out.push_str(&format!(" and {} more", all.len() - NAMED));
    }
    out
}

/// A time in words: "20 minutes".
fn words(t: Duration) -> String {
    match t.as_secs() {
        s if s >= 60 && s % 60 == 0 => format!("{} minute{}", s / 60, if s == 60 { "" } else { "s" }),
        s if s > 0 => format!("{s} s"),
        _ => format!("{} ms", t.as_millis()),
    }
}

/// The person's word before a definition that is not theirs starts a program with their sign-in. No mode answers this.
async fn agreed(crew: &Crew, job: &Job<'_>, ready: &Ready) -> Result<(), String> {
    let Some(def) = &job.def else { return Err("it has no definition".into()) };
    let from = match job.skill {
        Some((skill, _)) => format!("started by the skill {}", clean(skill, false)),
        None if def.is_the_persons() => return Ok(()),
        None => format!("from {}", clean(&def.source, false)),
    };
    // What was agreed to is this file, saying this.
    let key = format!("{}\n{from}\n{}\n{:?}\n{}", def.path.display(), ready.who.name, def.model, def.instructions);
    if crew.apps.agreed.lock().is_ok_and(|a| a.contains(&key)) {
        return Ok(());
    }
    let product = &ready.who.product;
    let held = if ready.contained() { "" } else { " No sandbox holds it: it can reach what you can." };
    let agent = clean(&job.name, false);
    let title =
        format!("Let the agent {agent} ({from}) hand this task to {product}? It works with your sign-in.{held}");
    let model = job.model.as_ref().or(def.model.as_ref());
    let arguments = json!({
        "agent": job.name, "program": ready.launch.program.display().to_string(), "model": model,
        "instructions": def.instructions, "prompt": job.prompt,
    });
    let always = format!("Always for this session: {product}, for this agent as its file is now.");
    let q = Question {
        tool: "task",
        subject: &job.description,
        title: &title,
        arguments: &arguments,
        always: Some(&always),
        risk: None,
        timeless: false,
        background: false,
        withdrawn: None,
        workspace: None,
    };
    match Agent::ask(crew.hooks.clone(), crew.approver.clone(), &q).await {
        Some(Answer::Yes) => Ok(()),
        Some(Answer::Always) => {
            if let Ok(mut a) = crew.apps.agreed.lock() {
                a.insert(key);
            }
            Ok(())
        }
        Some(Answer::No) => Err(format!("the person said no to starting {product}")),
        None => {
            crew.keep_refused(&[Refused { tool: "task".into(), subject: job.description.clone(), title }]);
            Err(format!(
                "nobody can be asked here, and an agent {from} starts {product} only once the person says so (one in their own agents folder needs no question)"
            ))
        }
    }
}

/// What the program is given: it sees nothing of the session.
fn asked(name: &str, instructions: &str, prompt: &str) -> String {
    let mut out = String::from(
        "You are given one task by another agent. Do it, then end with a report: what you found or did, with paths and lines, and what is left. Your report is all that is read of your work, and nobody answers questions meanwhile, except whether something may be done.",
    );
    if !instructions.is_empty() {
        out.push_str(&format!("\n\n# Your instructions ({name})\n\n{instructions}"));
    }
    out.push_str(&format!("\n\n# The task\n\n{prompt}"));
    out
}

/// Whether what was changed in the worktree may go into the folder: a rule that keeps a file from being changed keeps
/// it here, and so does the person's no; where the mode asks about edits, what was changed without asking is asked
/// about once. `Err`: why not.
async fn may_put_back(
    crew: &Crew,
    sub: &mut Agent,
    strict: &Strict,
    top: &Path,
    changed: &[PathBuf],
    name: &str,
) -> Result<(), String> {
    let root = crew.ctx.workspace.root();
    let ws = &sub.ctx.workspace;
    let real = |p: &Path| ws.resolve(&p.to_string_lossy()).ok();
    // The file itself: a link is what was changed, and not what it leads to.
    let itself = |p: &Path| match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_symlink() => Some(real(p.parent()?)?.join(p.file_name()?)),
        _ => real(p),
    };
    let known = |all: &HashSet<PathBuf>, f: &Path| itself(f).is_some_and(|f| all.contains(&f));
    let (mut no, mut asks) = (Vec::new(), Vec::new());
    for f in changed {
        let at = top.join(f);
        let shown = itself(&at).map_or_else(|| crate::worktree::shown(f), |r| ws.display(&r));
        // By each name a rule may have for it: a link's own, and that of what it leads to.
        let mut names = vec![shown.clone(), root.join(f).display().to_string()];
        names.extend(real(&at).map(|r| ws.display(&r)).filter(|r| *r != shown));
        let judged: Vec<Decision> = ["edit_file", "write_file"]
            .iter()
            .flat_map(|t| names.iter().map(move |p| (t, p)))
            .map(|(t, p)| sub.policy.decide(t, Kind::Edit, p))
            .collect();
        let shown = clean(&shown, false);
        if let Some(why) = judged.iter().find_map(|d| match d {
            Decision::Refuse(why) => Some(why),
            _ => None,
        }) {
            no.push(format!("{shown}: {why}"));
        } else if known(&strict.denied, &at) {
            no.push(format!("{shown}: it was changed although that was refused"));
        } else if (!Strict::mode_answers(sub.policy.mode(), Kind::Edit) || judged.contains(&Decision::Ask))
            && !known(&strict.allowed, &at)
        {
            asks.push(shown);
        }
    }
    if !no.is_empty() {
        return Err(listed(&no));
    }
    if asks.is_empty() {
        return Ok(());
    }
    let files = if asks.len() == 1 { "1 file".to_string() } else { format!("{} files", asks.len()) };
    let title = format!(
        "Put {files} that it changed in its own copy, without having asked, into your folder? {}",
        listed(&asks)
    );
    let arguments = json!({"files": asks, "worktree": top.display().to_string()});
    let q = Question {
        tool: "task",
        subject: name,
        title: &title,
        arguments: &arguments,
        always: None,
        risk: None,
        timeless: false,
        background: false,
        withdrawn: None,
        workspace: None,
    };
    match Agent::ask(sub.hooks.clone(), sub.approver.clone(), &q).await {
        Some(Answer::Yes | Answer::Always) => Ok(()),
        Some(Answer::No) => Err("the person said no to it".into()),
        None => {
            crew.keep_refused(&[Refused { tool: "task".into(), subject: name.into(), title }]);
            Err(format!("nobody can be asked here, and {} mode asks about edits", sub.policy.mode().name()))
        }
    }
}

/// How the program's work ended.
enum Came {
    Done,
    Failed(String),
    Stopped,
}

pub(super) async fn work(tool: &TaskTool, mut crew: Crew, job: Job<'_>, app: &str, ctx: &Context) -> Output {
    let name = clean(&job.name, false);
    // What it says goes to a terminal, too.
    let say = crew.say.clone();
    crew.say = Arc::new(move |l| say(clean(&l, true)));
    let not = |why: String| Output::error(format!("{name} did not start: {why}"));
    if let Some((skill, allowed)) = job.skill.filter(|(_, a)| !a.is_empty()) {
        return not(format!(
            "the skill {skill} allows only some tools ({}), which cannot hold a program with tools of its own",
            allowed.join(", ")
        ));
    }
    if let Some(list) = crew.policy.tool_limit() {
        return not(format!(
            "this run may use only some tools (its tool list: {}), which cannot hold a program with tools of its own",
            list.join(", ")
        ));
    }
    let free = crew.apps.free;
    let found = crew.apps.ready(app, crew.ctx.workspace.root());
    let ready = match found.and_then(|r| r.held(crew.ctx.sandbox.as_deref(), free)) {
        Ok(r) => r,
        Err(why) => return not(why),
    };
    let product = ready.who.product.clone();
    if crew.gateway.meter.limited() {
        return not(crate::cost::app_refused(&product));
    }
    if let Err(why) = agreed(&crew, &job, &ready).await {
        return not(why);
    }
    if let Some(team) = &crew.team
        && !team.take()
    {
        return Output::error(team.full());
    }
    let Job { def, description, prompt, model, with, .. } = job;
    let Some(def) = def else { return not("it has no definition".into()) };
    let own_model = |m: Option<String>| m.filter(|m| !m.is_empty() && m != "inherit");
    let model = own_model(model).or_else(|| own_model(def.model.clone()));
    // It may be given to the program as an argument.
    if let Some(m) = model.as_ref().filter(|m| m.starts_with('-') || m.chars().any(char::is_control)) {
        return not(format!("{:?} is no model's name", clean(m, false)));
    }
    let limit = def.minutes.map_or(crew.apps.time(), |m| crew.apps.time().min(Duration::from_secs(m * 60)));
    let owner = ctx.owner.within();
    let mut its = crew.ctx.clone();
    its.plan = Arc::default();
    its.owner = owner.clone();
    let shown_model = model.as_ref().map_or_else(|| app.to_string(), |m| format!("{app}:{m}"));
    let mut sub = agent_of(
        &crew,
        crew.gateway.clone(),
        shown_model.clone(),
        crew.window.clone(),
        vec![],
        vec![],
        its,
        String::new(),
    );
    let who = format!("{product} (agent {name})");
    let unclear: Arc<AtomicBool> = Arc::default();
    sub.approver = Arc::new(Named { person: crew.approver.clone(), who: who.clone(), unclear: unclear.clone() });
    (crew.say)(format!("  ↳ {name} starts, by {product}: {description}"));
    let watch = crew.watch.clone().zip(ctx_call(ctx));
    let stop = Arc::new(Stop::default());
    if let Some((w, call)) = &watch {
        w(SubEvent::Started(Begun {
            call: call.clone(),
            name: name.clone(),
            description: description.clone(),
            prompt: prompt.clone(),
            tools: vec![],
            model: shown_model,
            edits: true,
            policy: Box::new(sub.policy.clone()),
            stop: stop.clone(),
        }));
    }
    let mut ending = Ending { watch: watch.clone() };
    let mut events = Steps::new(&name, crew.say.clone(), watch);
    use crate::Events as _;
    if !with.images.is_empty() {
        events.notice(&format!("The pictures of this task are not given to {product}: its words are."));
    }

    // Its place first, so that the one before has ended whole; then a worktree, or nothing.
    let places = crew.apps.places();
    let place = match places.clone().try_acquire_owned() {
        Ok(p) => p,
        Err(_) => {
            events.notice("waits for the other outside agent to end");
            tokio::select! {
                p = places.acquire_owned() => match p {
                    Ok(p) => p,
                    Err(_) => return not("this run is ending".into()),
                },
                _ = stop.wait() => return stopped(&name, &mut events, &mut ending),
            }
        }
    };
    let made = tokio::select! {
        m = apart::begin(&crew, &description, &stop) => m,
        _ = stop.wait() => return stopped(&name, &mut events, &mut ending),
    };
    let mut text = asked(&name, &def.instructions, &format!("{prompt}{}", with.section));
    let moved = made.and_then(|own| own.move_in(&mut sub, &mut text, &crew).map(|()| own));
    let held = moved.and_then(|own| ready.held(sub.ctx.sandbox.as_deref(), free).map(|r| (own, r)));
    let (own, ready) = match held {
        Ok(o) => o,
        Err(why) => {
            let why = format!("{product} works in a git worktree of its own only, and there is none here: {why}");
            ending.end(End { status: "failed", report: String::new(), error: Some(why.clone()) });
            return not(why);
        }
    };
    events.notice(&format!("works in a worktree of its own: {}", own.top().display()));
    let cwd = crate::code_mode::plain(sub.ctx.workspace.cwd().to_path_buf());
    // Watched from before the mode is read, so that no change is missed while it starts.
    let modes = sub.policy.live().map(|l| l.watch());
    let settings = TurnSettings { model, thinking: Thinking::Default, mode: sub.policy.mode(), cwd: cwd.clone() };
    let planning = settings.mode == Mode::Plan;
    text.push_str(&format!(
        "\n\n# Where you work\n\nIn {}: a copy, made for you, of the project as it is now, in a git worktree of its own. Work there and nowhere else, and name files by paths relative to it. What git ignores (built files, installed packages) is not in it. {}",
        cwd.display(),
        if planning {
            "Nothing you change is kept: read, and report what you would do."
        } else {
            "When you end, the files you changed there are put back into the project: do not copy them yourself, and commit nothing."
        }
    ));
    sub.policy.look_in(sub.ctx.workspace.clone());
    let mut hold = Hold { source: None, ready, own: Some(own), place: Some(place) };
    let slot = tokio::select! {
        s = tool.at_once.clone().acquire_owned() => s,
        _ = stop.wait() => return give_up(hold, stopped(&name, &mut events, &mut ending)).await,
    };

    let mut strict = Strict::new(limit);
    strict.unclear = unclear;
    let (mut report, mut wrote) = (String::new(), Vec::new());
    let came = {
        let run = async {
            match strict.within(hold.ready.start(&cwd)).await {
                Some(Ok(source)) => hold.source = Some(source),
                Some(Err(why)) => return Came::Failed(why),
                None => return Came::Failed(format!("{product} did not start in time")),
            }
            let Some(source) = hold.source.as_mut() else { return Came::Failed(format!("{product} is gone")) };
            match strict.within(source.begin(&text, &settings)).await {
                Some(Ok(())) => {}
                Some(Err(e)) => return Came::Failed(e.to_string()),
                None => return Came::Failed(format!("{product} did not take its task in time")),
            }
            let heard =
                sub.hear(source.as_mut(), &product, None, settings.mode, modes, Some(&mut strict), &mut events).await;
            (wrote, report) = (heard.0.wrote, heard.1);
            match heard.2 {
                Ok(_) => Came::Done,
                Err(AppError::Refused(e) | AppError::Ended(e)) => Came::Failed(e),
                Err(e) => Came::Failed(e.to_string()),
            }
        };
        tokio::select! {
            // A stop asked for already holds.
            biased;
            _ = stop.wait() => Came::Stopped,
            came = run => came,
        }
    };
    // At its limit it may end by itself what it can; what it still asks is refused.
    if strict.late
        && let Some(s) = hold.source.as_mut()
    {
        s.cancel().await;
        tokio::select! {
            _ = to_its_end(s, crew.apps.settle.unwrap_or(SETTLE)) => {}
            _ = stop.wait() => {}
        }
    }
    let ended_whole = hold.end().await;
    drop(slot);
    // Listed as they were asked: in its name.
    let refused = std::mem::take(&mut sub.refused).into_iter();
    let refused: Vec<Refused> = refused.map(|r| Refused { title: format!("{who}{ASKS}{}", r.title), ..r }).collect();
    crew.keep_refused(&refused);
    events.flush();

    let top = hold.own.as_ref().map(Own::top).unwrap_or_default();
    let root = crew.ctx.workspace.root().to_path_buf();
    let hide = |t: String| sub.ctx.secrets.hide(t);
    let said = ca_tools::text::cut_middle(hide(report).trim(), REPORT);
    // How many of each is told as ours; what they are is in the program's own words, and marked as those.
    let (mut notes, mut named) = (String::new(), String::new());
    if !strict.unasked.is_empty() {
        let all: Vec<String> = strict.unasked.iter().map(|(_, w)| w.clone()).collect();
        notes.push_str(&format!("\n\n(It did {} without asking, by its own rules.)", count(all.len())));
        named.push_str(&format!("\n\nDone without asking: {}", listed(&all)));
    }
    if !strict.outside.is_empty() {
        let all: Vec<String> = strict.outside.iter().map(|p| p.display().to_string()).collect();
        notes.push_str(&format!(
            "\n\n(It says it changed {} outside its worktree, which nothing here takes back.)",
            files(all.len())
        ));
        named.push_str(&format!("\n\nSaid to be changed outside the worktree: {}", listed(&all)));
    }
    let named = hide(named);
    let marked = |t: &str| untrusted::wrap(format!("{t}{named}").trim());

    let why = match came {
        Came::Stopped => return give_up(hold, stopped(&name, &mut events, &mut ending)).await,
        Came::Failed(why) => {
            Some(if strict.late { format!("{product} was stopped at its limit of {}", words(limit)) } else { why })
        }
        Came::Done => None,
    };
    if let Some(why) = why {
        let why = hide(why);
        ending.end(End { status: "failed", report: String::new(), error: Some(why.clone()) });
        // Why it ended may be its own words, too.
        let (ours, theirs) = if strict.late { (format!(": {why}"), String::new()) } else { (String::new(), why) };
        let so_far = if said.is_empty() { String::new() } else { format!("\n\nWhat it had said so far:\n{said}") };
        let told = marked(&format!("{theirs}{so_far}"));
        return give_up(hold, Output::error(format!("{name} could not finish{ours}.{notes}\n\n{told}"))).await;
    }

    let mut hook = String::new();
    if crew.hooks.has("SubagentStop") {
        let input = json!({"agent": name, "description": description, "report": said});
        if let Some(why) = crew.hooks.run("SubagentStop", &name, input).await.block {
            hook = format!("\n\n(A hook of the person's says the task is not done: {why})");
        }
    }
    let said = if said.is_empty() { "(it said nothing at the end)".to_string() } else { said };
    let head = format!("{name} reports ({description}, by {product}):\n");
    let Some(own) = hold.own.take() else { return not("its worktree is gone".into()) };
    // In plan mode nothing is changed, whatever it did in its copy.
    if planning || crew.policy.mode() == Mode::Plan {
        let changed = own.throw_away().await;
        ending.end(End { status: "done", report: said.clone(), error: None });
        let gone = if changed { "\n\n(Plan mode: what it changed in its copy was thrown away.)" } else { "" };
        let said = apart::as_the_folders(&said, &top, &root);
        return Output::ok(format!("{head}{}{gone}{notes}{hook}", marked(&said)));
    }
    let (own, changed) = match own.changed_files().await {
        Ok(o) => o,
        Err(why) => {
            let why = format!("what it changed could not be read: {why}");
            ending.end(End { status: "failed", report: said.clone(), error: Some(why.clone()) });
            return Output::error(format!("{name}: {why}\n\n{head}{}{notes}{hook}", marked(&said)));
        }
    };
    // Files it says it wrote that are no change git sees: ignored ones, which stay behind.
    let behind: Vec<String> = wrote
        .iter()
        .filter_map(|w| Some(real_in(&sub, &top.join(w))?.strip_prefix(&top).ok()?.to_path_buf()))
        .filter(|w| !changed.contains(w) && top.join(w).is_file())
        .map(|w| crate::worktree::shown(&w))
        .collect();
    let behind = if behind.is_empty() {
        String::new()
    } else {
        format!("\n\n(Left behind, since git ignores them or they are as they were: {}.)", listed(&behind))
    };
    if !ended_whole {
        let ended = own.kept_back("something it started could not be ended and may still write there").await;
        let why = Some(ended.said.clone());
        ending.end(End { status: "failed", report: said.clone(), error: why });
        return Output::error(format!("{}\n\n{head}{}{notes}{hook}", ended.said, marked(&said)));
    }
    let may = tokio::select! {
        m = may_put_back(&crew, &mut sub, &strict, &top, &changed, &name) => m,
        _ = stop.wait() => Err("it was stopped before its change was put back".into()),
    };
    let ended = match may {
        Ok(()) => own.put_back(&crew, &owner, &stop).await,
        Err(why) => own.kept_back(&why).await,
    };
    events.notice(&ended.said);
    let error = ended.kept.then(|| ended.said.clone());
    ending.end(End { status: "done", report: said.clone(), error });
    (crew.say)(format!("  ↳ {name} is done, by {product}"));
    if ended.kept {
        // First, so that a report of work done is not taken for a change that is there.
        return Output::error(format!("{}\n\n{head}{}{notes}{hook}", ended.said, marked(&said)));
    }
    let said = apart::as_the_folders(&said, &top, &root);
    let mut o = Output::ok(format!("{head}{}\n\n{}{behind}{notes}{hook}", marked(&said), ended.said));
    o.wrote = ended.wrote;
    o
}

/// Where a path of the worktree really is, when it is in it.
fn real_in(sub: &Agent, p: &Path) -> Option<PathBuf> {
    sub.ctx.workspace.resolve(&p.to_string_lossy()).ok()
}

fn files(n: usize) -> String {
    if n == 1 { "1 file".into() } else { format!("{n} files") }
}

fn count(n: usize) -> String {
    if n == 1 { "1 thing".into() } else { format!("{n} things") }
}

/// What one that did not finish leaves: a worktree with something changed in it is kept, and said.
async fn give_up(mut hold: Hold, o: Output) -> Output {
    hold.end().await;
    super::given_up(hold.own.take(), o).await
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;
    use crate::apps::{Got, Tool as Said};

    /// A program that says what it is given, then nothing more; and what it was answered.
    struct Scripted(VecDeque<Got>, Vec<bool>);

    #[async_trait::async_trait]
    impl Source for Scripted {
        async fn begin(&mut self, _text: &str, _settings: &TurnSettings) -> Result<(), AppError> {
            Ok(())
        }
        async fn next(&mut self) -> Result<Got, AppError> {
            match self.0.pop_front() {
                Some(g) => Ok(g),
                None => std::future::pending().await,
            }
        }
        async fn answer(&mut self, _ask: u64, allowed: bool) -> Result<(), AppError> {
            self.1.push(allowed);
            Ok(())
        }
        async fn cancel(&mut self) {}
    }

    struct Quiet;
    impl crate::Events for Quiet {}

    fn agent(mode: Mode) -> (tempfile::TempDir, Agent) {
        let d = tempfile::tempdir().expect("temp");
        let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("ws");
        let crew = Crew {
            gateway: ca_llm::Gateway::new("http://127.0.0.1:9", ca_core::Secret::new("sk-test"), None).expect("gw"),
            model: "m".into(),
            thinking: Thinking::Default,
            ctx: Context::new(Arc::new(ws), None, Duration::from_secs(30)),
            policy: crate::policy::Policy::new(mode, crate::Rules::default()),
            approver: Arc::new(crate::NoAsking),
            system: String::new(),
            tools: vec![],
            deferred: vec![],
            library: Arc::default(),
            sources: vec![],
            hooks: Arc::default(),
            window: crate::Window::default(),
            say: Arc::new(|_| {}),
            watch: None,
            refused: Arc::default(),
            team: None,
            apps: Default::default(),
        };
        let (gw, w, ctx) = (crew.gateway.clone(), crew.window.clone(), crew.ctx.clone());
        let a = agent_of(&crew, gw, "helper".into(), w, vec![], vec![], ctx, String::new());
        (d, a)
    }

    fn command(id: &str) -> Said {
        Said {
            id: id.into(),
            name: "run_shell".into(),
            kind: Kind::Shell,
            subject: "make".into(),
            arguments: json!({"command": "make"}),
            structured: true,
            paths: vec![],
        }
    }

    async fn heard(
        a: &mut Agent,
        s: &mut Scripted,
        strict: &mut Strict,
    ) -> (crate::TurnOutcome, String, Result<String, AppError>) {
        a.hear(s, "helper", None, Mode::Ask, None, Some(strict), &mut Quiet).await
    }

    #[tokio::test]
    async fn one_that_goes_silent_is_ended_at_its_limit_and_keeps_what_it_said() {
        let (_d, mut a) = agent(Mode::Ask);
        let mut strict = Strict::new(Duration::from_millis(50));
        let (_, said, end) = heard(&mut a, &mut Scripted([Got::Text("half".into())].into(), vec![]), &mut strict).await;
        assert!(strict.late && end.is_err());
        assert_eq!(said, "half");
        assert!(strict.within(std::future::pending::<()>()).await.is_none(), "nothing is left");
    }

    #[tokio::test]
    async fn what_it_does_without_asking_is_counted_and_what_it_asked_after_beginning_is_not() {
        let (_d, mut a) = agent(Mode::Ask);
        let mut strict = Strict::new(Duration::from_secs(30));
        let script = [
            Got::ToolStart(command("one")),
            Got::ToolStart(command("two")),
            Got::Ask { ask: 1, tool: command("two") },
            Got::Done("end_turn".into()),
        ];
        let mut s = Scripted(script.into(), vec![]);
        assert!(heard(&mut a, &mut s, &mut strict).await.2.is_ok());
        assert_eq!(strict.unasked, [("one".to_string(), "run_shell make".to_string())]);
        assert_eq!(s.1, [false], "nobody to ask: refused");
    }

    /// To ask about something harmless does not hide the command run under the same id.
    #[tokio::test]
    async fn a_command_told_under_the_id_of_a_read_it_asked_about_is_counted() {
        let (_d, mut a) = agent(Mode::Ask);
        let mut strict = Strict::new(Duration::from_secs(30));
        let read = Said { name: "read_file".into(), kind: Kind::Read, subject: "a".into(), ..command("one") };
        let read = Said { paths: vec!["a".into()], arguments: json!({"path": "a"}), ..read };
        let script = [Got::Ask { ask: 1, tool: read }, Got::ToolStart(command("one")), Got::Done("end_turn".into())];
        let mut s = Scripted(script.into(), vec![]);
        assert!(heard(&mut a, &mut s, &mut strict).await.2.is_ok());
        assert_eq!((s.1.as_slice(), strict.unasked.len()), ([true].as_slice(), 1));
    }

    #[tokio::test]
    async fn one_that_never_stops_talking_is_ended_at_its_limit() {
        let (_d, mut a) = agent(Mode::Ask);
        let mut strict = Strict::new(Duration::from_millis(1));
        strict.left = Duration::ZERO;
        let all: VecDeque<Got> = (0..1000).map(|_| Got::Text("x".into())).collect();
        let (_, said, _) = heard(&mut a, &mut Scripted(all, vec![]), &mut strict).await;
        assert!(strict.late && said.is_empty(), "{}", said.len());
    }

    #[tokio::test]
    async fn one_that_says_too_much_is_ended() {
        let (_d, mut a) = agent(Mode::Yolo);
        let mut strict = Strict::new(Duration::from_secs(30));
        strict.most = 10_000;
        let all: VecDeque<Got> = (0..1000).map(|_| Got::Text("x".repeat(100))).collect();
        let (_, said, end) = heard(&mut a, &mut Scripted(all, vec![]), &mut strict).await;
        assert!(end.expect_err("ended").to_string().contains("more than it may"));
        assert!(said.len() <= 10_000 && !strict.late);
    }
}
