//! `-p`: one answer, printed, then out. The answer on stdout, the progress on stderr. It cannot ask, so what would
//! ask is refused unless the mode allows it; such a run ends with [`NEEDS_DECISION`] and lists those calls. Taken
//! up again with `--resume SESSION --allow-once 'TOOL SUBJECT'`, the one call the person allowed runs, once; every
//! other is refused as before, and the mode is the same. A call is matched by its tool and its whole subject (a
//! command, a path, a server tool's arguments as its question showed them), not by all it is asked with: an edit
//! allowed by its path may write what it likes there.

use std::io::{IsTerminal, Read};
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::bail;
use ca_agent::{Answer, Approver, Call, Events, Question};
use ca_tools::Output;
use serde_json::json;

use crate::app::App;
use crate::session::{self, Opts, Resume};
use crate::stream_json::{self, Kind};
use crate::ui::{self, Ui};

/// The exit code of a run that refused a call because it could not ask: the call waits for the person's decision.
/// (1 is an error, 2 a command given wrongly.)
pub const NEEDS_DECISION: i32 = 3;
/// A limit (`--max-turns`, `--max-seconds`, `--max-cost`, a goal's `--cost`) ended the run before the model answered.
pub const LIMIT: i32 = 4;
/// The run ended with work left that it could not carry on (the plan's steps open, an answer cut off again and again,
/// the model repeating itself, a goal stuck): `exit_reason` "unfinished", or "blocked" where the model said what blocks
/// it, and the result says why.
pub const UNFINISHED: i32 = 5;
/// The session could not be saved (a full disk, a store that takes no writes), so the turn stopped: `exit_reason`
/// "unsaved". A run that is kept going waits instead, while the cause is one that may pass.
pub const UNSAVED: i32 = 6;

/// How often a run that is kept going looks whether its session can be saved again.
const SAVE_LOOK: std::time::Duration = std::time::Duration::from_secs(10);

/// What a run that waited for its session is asked to go on with.
const GO_ON: &str = "(Code Arena: the session could not be saved, so the run stopped until it could. Go on with the task where it stood.)";

/// Looks every `pause` until nothing is held unsaved. `false`: the cause will not pass.
async fn saved_again(mut unsaved: impl FnMut() -> Option<ca_agent::Unsaved>, pause: std::time::Duration) -> bool {
    loop {
        match unsaved() {
            None => return true,
            Some(u) if !u.may_pass => return false,
            Some(_) => tokio::time::sleep(pause).await,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OutputFormat {
    Text,
    Json,
    /// One JSON object a line on stdout, as the turn goes: its words, thinking, calls and notices, then the result
    /// (`crate::stream_json`, docs/stream-json.md).
    StreamJson,
}

pub struct RunArgs {
    pub prompt: String,
    pub cwd: Option<PathBuf>,
    pub add_dirs: Vec<PathBuf>,
    pub mode: Option<String>,
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub output: OutputFormat,
    pub resume: Resume,
    pub carry_plan: bool,
    /// `--goal TEXT`: the run works until the goal is met.
    pub goal: Option<String>,
    /// `--allow-once 'TOOL SUBJECT'`: the call a run before this one could not ask about, allowed once.
    pub allow_once: Option<String>,
    /// `--only-tools A,B`: the run may use only these tools (see `Policy::limit_tools`).
    pub only_tools: Option<Vec<String>>,
    /// `--max-turns N`: the run ends after N requests to the model.
    pub max_turns: Option<usize>,
    /// `--max-seconds S`: the run ends after S seconds.
    pub max_seconds: Option<u64>,
    /// A notice when it ends, when one is set (`push`); not where what started it tells of it.
    pub notice: bool,
    /// `--max-cost N`: the run ends once its requests have cost this much (see `crate::cost`).
    pub max_cost: Option<ca_llm::money::Money>,
    /// `--max-tokens`, `--result-file` (see `headless`).
    pub headless: crate::headless::Headless,
    /// A start of a run that is kept going (`--keep-going`): what it keeps for a start after it.
    pub kept: Option<Arc<crate::keep_going::record::Kept>>,
}

/// What a run that cannot ask answers: no, but for the call the person allowed (`--allow-once`), the first time
/// it is asked about. The tool and the whole subject must match (not the rest of its arguments: an edit's content),
/// so a call cut short or another is refused.
struct AllowOnce {
    allowed: Option<(String, String)>,
    used: std::sync::atomic::AtomicBool,
    /// Told before the call runs: it is allowed once over all starts of the run.
    kept: Option<Arc<crate::keep_going::record::Kept>>,
}

impl AllowOnce {
    /// `TOOL SUBJECT`, as `needs_decision` names a call: the tool, a space, the subject.
    fn new(call: Option<&str>) -> anyhow::Result<AllowOnce> {
        let allowed = match call {
            None => None,
            Some(c) => match c.split_once(' ') {
                Some((tool, subject)) if !tool.is_empty() && !subject.is_empty() => {
                    Some((tool.to_string(), subject.to_string()))
                }
                _ => bail!("--allow-once 'TOOL SUBJECT': the call as the run's needs_decision names it"),
            },
        };
        Ok(AllowOnce { allowed, used: Default::default(), kept: None })
    }

    /// What the person is told when the call they allowed was never asked about (the run took another way, or
    /// they named it otherwise than its run did): nothing ran by it.
    fn unused(&self) -> Option<String> {
        let (tool, subject) = self.allowed.as_ref()?;
        (!self.used.load(std::sync::atomic::Ordering::SeqCst)).then(|| {
            format!(
                "The call allowed once was never asked about, so nothing ran by it: {tool} {subject}. It must name the \
                 tool and the whole subject as needs_decision does (--output json has it whole)."
            )
        })
    }
}

#[async_trait::async_trait]
impl Approver for AllowOnce {
    async fn ask(&self, q: &Question<'_>) -> Option<Answer> {
        let (tool, subject) = self.allowed.as_ref()?;
        let it = q.tool == tool && q.subject == subject;
        (it && !self.used.swap(true, std::sync::atomic::Ordering::SeqCst)
            && self.kept.as_ref().is_none_or(|k| k.once_runs()))
        .then_some(Answer::Yes)
    }
    fn has_a_person(&self) -> bool {
        false
    }
}

/// The progress of a turn on stderr; the answer's words on stdout as they come (text output).
pub struct Progress {
    ui: Ui,
    stream: bool,
    pub at_line_start: bool,
    /// Whitespace that began a step's words: held until words follow, so a step that only calls tools prints no
    /// blank lines.
    held: String,
    /// Whether this step printed any words yet.
    spoke: bool,
    /// The model's thinking, shown dimmed before its answer (the chat; not -p).
    pub show_thinking: bool,
    thinking: bool,
    /// The session's plan, shown whole when the plan tool changes it.
    pub plan: Vec<std::sync::Arc<ca_tools::plan::PlanBook>>,
}

impl Progress {
    pub fn new(ui: Ui, stream: bool) -> Self {
        Self {
            ui,
            stream,
            at_line_start: true,
            held: String::new(),
            spoke: false,
            show_thinking: false,
            thinking: false,
            plan: vec![],
        }
    }
}

impl Events for Progress {
    fn reasoning(&mut self, d: &str) {
        if !self.stream || !self.show_thinking || (!self.thinking && d.trim().is_empty()) {
            return;
        }
        self.thinking = true;
        ui::out(&self.ui.dim(d));
        self.at_line_start = d.ends_with('\n');
    }
    fn text(&mut self, d: &str) {
        if !self.stream {
            return;
        }
        if self.thinking && !d.trim().is_empty() {
            // The thinking is over: the answer on a line of its own.
            self.thinking = false;
            ui::out(if self.at_line_start { "\n" } else { "\n\n" });
            self.at_line_start = true;
        }
        if !self.spoke {
            let words = d.trim_start();
            if words.is_empty() {
                self.held.push_str(d);
                return;
            }
            // The step's first words: what came before them was only whitespace.
            self.held.clear();
            self.spoke = true;
            self.write(words);
            return;
        }
        self.write(d);
    }
    fn notice(&mut self, t: &str) {
        self.ui.say(&self.ui.yellow(t));
    }
    fn step_end(&mut self) {
        if self.stream && !self.at_line_start {
            ui::out("\n");
            self.at_line_start = true;
        }
        self.held.clear();
        self.spoke = false;
        self.thinking = false;
    }
    fn tool_end(&mut self, call: &Call<'_>, o: &Output, _took: std::time::Duration) {
        let (name, subject) = (call.name, call.subject);
        // The plan, as it stands after the call.
        if name == "plan" && !o.is_error && !self.plan.is_empty() {
            self.ui.say(&crate::session::render_plan(&self.plan_now(), self.ui));
            return;
        }
        let s: String = subject.lines().next().unwrap_or("").chars().take(100).collect();
        self.ui.say(&format!("{} {name} {}", self.ui.dim("●"), self.ui.dim(&s)));
        // An edit shows its diff (a dozen lines at most); anything else its first line.
        let shown = if matches!(name, "edit_file" | "write_file") && !o.is_error { 13 } else { 1 };
        for (i, l) in ca_tools::untrusted::bare(&o.text).lines().take(shown).enumerate() {
            let l: String = l.chars().take(160).collect();
            let line = if i == 0 { format!("  └ {l}") } else { format!("    {l}") };
            let painted = if o.is_error {
                self.ui.red(&line)
            } else if i > 0 && l.starts_with('+') {
                self.ui.green(&line)
            } else if i > 0 && l.starts_with('-') {
                self.ui.red(&line)
            } else {
                self.ui.dim(&line)
            };
            self.ui.say(&painted);
        }
    }
}

impl Progress {
    fn plan_now(&self) -> ca_tools::plan::Plan {
        self.plan.first().map(|b| b.get()).unwrap_or_default()
    }

    fn write(&mut self, d: &str) {
        ui::out(d);
        self.at_line_start = d.ends_with('\n');
    }
}

pub fn read_prompt(prompt: &str) -> anyhow::Result<String> {
    if prompt != "-" {
        return Ok(prompt.to_string());
    }
    if std::io::stdin().is_terminal() {
        bail!("-p - reads the prompt from a pipe: git diff | code-arena -p -");
    }
    let mut s = String::new();
    std::io::stdin().read_to_string(&mut s)?;
    Ok(s)
}

/// What asks this process to stop (INT, TERM and, but for a run that is kept going, HUP; on Windows Ctrl+C and
/// Ctrl+Break, taken as INT), heard from now on in its place: each one, by its number, as it comes. Listened for on the runtime this is called on.
pub fn stop_signals() -> std::io::Result<tokio::sync::mpsc::UnboundedReceiver<i32>> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    #[cfg(unix)]
    for sig in [nix::sys::signal::Signal::SIGINT, nix::sys::signal::Signal::SIGTERM, nix::sys::signal::Signal::SIGHUP] {
        if sig == nix::sys::signal::Signal::SIGHUP && crate::lost_output::outlived() {
            continue;
        }
        let mut heard = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::from_raw(sig as i32))?;
        let tx = tx.clone();
        tokio::spawn(async move { while heard.recv().await.is_some() && tx.send(sig as i32).is_ok() {} });
    }
    #[cfg(windows)]
    {
        // Ctrl+C's number; Ctrl+Break is taken as it.
        const INT: i32 = 2;
        let (mut c, mut b) = (tokio::signal::windows::ctrl_c()?, tokio::signal::windows::ctrl_break()?);
        let tx2 = tx.clone();
        tokio::spawn(async move { while c.recv().await.is_some() && tx.send(INT).is_ok() {} });
        tokio::spawn(async move { while b.recv().await.is_some() && tx2.send(INT).is_ok() {} });
    }
    Ok(rx)
}

/// A command of this program's own that runs the project's, until it ends or this process is asked to stop: what it
/// started, each in a process group of its own that a terminal's Ctrl+C does not reach, is then stopped with it.
pub async fn until_stopped(work: impl Future<Output = anyhow::Result<i32>>) -> anyhow::Result<i32> {
    let mut signals = stop_signals()?;
    tokio::select! {
        done = work => done,
        Some(sig) = signals.recv() => Ok(128 + sig),
    }
}

/// One run, and a notice of how it ended when it took long enough (`push`): sent after its result is out, and waited
/// for a few seconds at most.
pub async fn run_once(app: &mut App, args: RunArgs) -> anyhow::Result<i32> {
    let began = std::time::Instant::now();
    // Here, so that each start of a run that is kept going says it too.
    ca_session::live::set_face(crate::overview::face::RUN);
    let kept = args.kept.clone();
    let folder = args.cwd.clone().or_else(|| std::env::current_dir().ok()).unwrap_or_default();
    let folder = std::fs::canonicalize(&folder).unwrap_or(folder);
    let sender =
        args.notice.then(|| crate::push::Sender::of(&app.settings, &app.paths.config, &folder, false)).flatten();
    let ui = app.ui;
    let code = stoppable(app, args).await;
    // Written down before the notice is sent, which takes seconds: the run is over, whatever becomes of the program.
    if let Some(k) = &kept {
        k.ended_with(&code).await;
    }
    let what = match (&code, &kept) {
        // Its parent starts it again, and tells of it once when that comes to nothing.
        (Err(_), Some(k)) if k.may_yet() => None,
        (Err(_), _) => Some(crate::push::What::Failed),
        (Ok(c), _) => crate::push::What::of_exit(*c),
    };
    // A run that is kept going is one run, however often it was started.
    let took = began.elapsed() + kept.as_ref().map_or_else(Default::default, |k| k.ran_before());
    // Ctrl+C no longer ends the program by itself once a run listened for it.
    let mut asked = stop_signals().ok();
    let stop = async {
        let stopped = match asked.as_mut() {
            Some(a) => a.recv().await.is_some(),
            None => false,
        };
        if !stopped {
            std::future::pending::<()>().await;
        }
    };
    let said = crate::push::tell_last_unless(sender, what, took, stop).await;
    for s in said.iter().filter(|s| s.result.is_err()) {
        ui.say(&ui.dim(&format!("A notice was not sent to you. {}", s.line())));
    }
    code
}

/// One run. Asked to stop (a schedule's Stop, the IDE that started it ending, Ctrl+C), it is dropped where it is, so
/// that the command it runs, in a process group of its own, is ended with it; and it ends as the signal would have
/// ended it (128 and the signal's number).
async fn stoppable(app: &mut App, args: RunArgs) -> anyhow::Result<i32> {
    let ui = app.ui;
    let mut asked = stop_signals().ok();
    let asked = async {
        match asked.as_mut() {
            Some(a) => a.recv().await,
            None => std::future::pending().await,
        }
    };
    let (output, limit) = (args.output, args.max_seconds);
    let headless = args.headless.clone();
    // The starts before this one had their part of the time.
    let left = limit.map(|s| args.kept.as_ref().map_or(std::time::Duration::from_secs(s), |k| k.time_left(s)));
    let late = async {
        match left {
            Some(left) => tokio::time::sleep(left).await,
            None => std::future::pending().await,
        }
    };
    // The session's meter, for a run ended from outside: what it cost is said then too.
    let meter = std::sync::Mutex::new(None);
    tokio::select! {
        r = run(app, args, &meter) => r,
        Some(sig) = asked => {
            headless.ended_from_outside(&format!("the run was stopped by signal {sig}"), "stopped", None);
            Ok(128 + sig)
        }
        () = late => {
            let said = format!("the run was ended after {} seconds (--max-seconds)", limit.unwrap_or_default());
            headless.ended_from_outside(&said, "max_seconds", limit.map(|s| s * 1000));
            if output == OutputFormat::Text {
                ui.say(&said);
            } else {
                print_result(output, &said, true, None, None, Default::default(), limit.map(|s| s * 1000), &[], "max_seconds", None, None, meter.lock().ok().and_then(|m| m.clone()).as_ref());
            }
            Ok(LIMIT)
        }
    }
}

/// The run's session's meter, once it has one.
type Metered = std::sync::Mutex<Option<ca_llm::money::Meter>>;

async fn run(app: &mut App, args: RunArgs, metered: &Metered) -> anyhow::Result<i32> {
    let entered = std::time::Instant::now();
    let ui = app.ui;
    let prompt = read_prompt(&args.prompt)?;
    if prompt.trim().is_empty() {
        bail!("the prompt is empty");
    }
    let goal = args.goal.as_deref().map(crate::goals::parse).transpose().map_err(anyhow::Error::msg)?;
    let kept_going = args.kept.clone();
    let once = Arc::new(AllowOnce { kept: kept_going.clone(), ..AllowOnce::new(args.allow_once.as_deref())? });
    if once.allowed.is_some() && matches!(args.resume, Resume::New) {
        bail!("--allow-once lets a call of a run taken up again run: give --resume SESSION");
    }
    // The model is told what it may do now, as the person allowed it.
    let allowed = once.allowed.as_ref().map(|(tool, subject)| {
        format!(
            "(Code Arena: the person allows this call once, which an earlier run could not ask about: {tool} {subject})"
        )
    });
    let opts = Opts {
        cwd: args.cwd,
        add_dirs: args.add_dirs,
        mode: args.mode,
        model: args.model,
        thinking: args.thinking,
        interactive: false,
        carry_plan: args.carry_plan,
        modelless: false,
        kept_account: false,
    };
    let resumed = !matches!(args.resume, Resume::New);
    let mut p = session::prepare(app, &opts, once.clone(), args.resume).await?;
    if let Some(k) = &kept_going {
        k.prepared(&p)?;
    }
    // An earlier start of this run died at the task: this one goes on with it, told what was cut off.
    let goes_on = kept_going.as_ref().is_some_and(|k| k.goes_on());
    if let Some(tools) = args.only_tools.clone() {
        session::limit_tools(&mut p, tools);
    }
    // What was not read as a hook, and what stays off: said before the turn, as well as what comes during it.
    crate::session::say_notices(&p.notices, ui);
    let model = p.agent.model.clone();
    let meter = p.agent.gateway.meter.clone();
    if let Ok(mut m) = metered.lock() {
        *m = Some(meter.clone());
    }
    // `/pr` asks before it sends anything, and nobody can answer here: it says what it would do.
    if crate::pull_request::is_ours(&prompt, &p.sources) {
        let place = crate::pull_request::Place {
            dir: p.agent.ctx.workspace.cwd().to_path_buf(),
            data: app.paths.data.clone(),
            root: p.agent.ctx.workspace.root().to_path_buf(),
            forges: app.settings.value(&ca_settings::schema::FORGES),
            path: Default::default(),
            window: false,
            stop: Default::default(),
        };
        let words = prompt.trim_start().trim_start_matches("/pr").to_string();
        let said = tokio::task::spawn_blocking(move || crate::pull_request::unattended(&place, words.trim())).await?;
        match args.output {
            OutputFormat::Text => ui::out(&format!("{said}\n")),
            _ => print_result(
                args.output,
                &said,
                true,
                Some(&p.session),
                None,
                Default::default(),
                None,
                &[],
                "error",
                None,
                None,
                None,
            ),
        }
        // It was not done, which whoever started the run must see.
        return Ok(1);
    }
    // What a schedule was given (an issue, a script's data) is no word of the prompt, nor of a command in it.
    let (prompt, outside) = crate::schedules::given::split(prompt);
    // `-p "/NAME words"`: a command or a skill of the project's or yours.
    // (Read once: a run that goes on asks for no skill a second time.)
    let prompt = if prompt.trim_start().starts_with('/') && !goes_on {
        ca_agent::library::load(&p.sources)
            .slash_recorded(prompt.trim(), &p.skill_record, ca_agent::library::system_clock())
            .unwrap_or(prompt)
    } else {
        prompt
    };
    let prompt = match allowed {
        Some(said) => format!("{said}\n\n{prompt}"),
        None => prompt,
    };
    let prompt = if goes_on { session::cut_off::words(&p).await } else { prompt };
    // A session taken up again with its plan not done: the run begins with what is left of it, restated.
    let prompt = match resumed.then(|| resume_note(&p.agent.ctx.plan.get())).flatten() {
        Some(left) => format!("{prompt}\n\n{left}"),
        None => prompt,
    };
    let prompt = match outside {
        Some(o) => o.enters(&mut p, prompt),
        None => prompt,
    };
    // With Farzan: no run on Arena's models, nothing sent to Arena, until the folder or the session has a project.
    crate::projects::settled(&p).await;
    if let Some(why) = crate::projects::refusal(&p) {
        anyhow::bail!("{why} {}", crate::projects::UNATTENDED);
    }
    // Before anything is asked: a limit that could not be held is no limit.
    let goal = goal.map(|g| crate::cost::for_goal(g, &p)).transpose().map_err(anyhow::Error::msg)?;
    if let Some(limit) = args.max_cost {
        if let Some(why) = crate::cost::refusal(&p) {
            bail!("{why}");
        }
        meter.limit_run(limit);
    }
    if let Some(k) = &kept_going {
        k.meters(&meter);
    }
    // A limit in tokens needs no prices.
    if let Some(limit) = args.headless.max_tokens {
        meter.limit_tokens(limit, 0);
    }
    // The agent of a run whose result is read by a program is given the tool to hand its findings over.
    let findings = args.headless.findings.clone();
    if args.headless.result_file.is_some() {
        p.agent.tools.push(Arc::new(crate::headless::ReportFinding {
            findings: findings.clone(),
            root: PathBuf::from(&p.folder),
        }));
    }
    let mut progress = Progress::new(ui, args.output == OutputFormat::Text);
    progress.plan = vec![p.agent.ctx.plan.clone()];
    crate::ide_memory::apply(&p.memory, &app.settings, p.agent.window.size);
    if args.output == OutputFormat::StreamJson {
        stream_json::say(
            Kind::Start,
            json!({"format": stream_json::FORMAT, "session": p.session, "model": model, "edition": app.edition().name()}),
        );
    }
    // Goal mode: the prompt is the goal (and its check); turns go on until it is met, stops or is out of budget.
    let mut prompt = prompt;
    // A run that goes on until the work is done never ends a goal as stuck (`agent.persistence`).
    if p.agent.persist == Some(true) {
        p.goals.persist(Some(p.agent.gateway.retry_delay));
    }
    // The goal of a run that goes on is the session's still: what its turn cut off had used is put on it, and it is
    // gone on with, or it had ended by then and the run ends as it did.
    let set_before = kept_going.as_ref().filter(|k| k.before().goal_set);
    let mut goal_over = false;
    if let Some(k) = set_before.filter(|_| goal.is_some()) {
        let (b, money) = (k.before(), k.before().spent.money);
        p.goals.change(|g| {
            if let Some(c) = g.current.as_mut().filter(|c| c.status == ca_agent::goal::WORKING) {
                c.steps += b.steps.saturating_sub(b.counted.steps) as u64;
                c.tokens += b.tokens.saturating_sub(b.counted.tokens);
                c.ms += b.ran_ms.saturating_sub(b.counted.ran_ms);
                c.pay((money.less(b.counted.money), b.spent.approx));
            }
        });
        k.between_turns(&p);
        let theirs = p.goals.get().persons_words().unwrap_or_default();
        p.agent.persons_part = Some(if goes_on { theirs } else { format!("{theirs}\n{prompt}") });
        match p.goals.get().prompt() {
            Some(first) => prompt = format!("{first}\n\n{prompt}"),
            None => goal_over = true,
        }
    } else if let Some(g) = goal {
        let said = p.goals.change(|b| b.set(g)).map_err(anyhow::Error::msg)?;
        ui.say(&ui.dim(&said));
        if let Some(first) = p.goals.get().prompt() {
            // A goal taken up from the session brings the agent's check and what it said: their files are not sent.
            p.agent.persons_part = Some(format!("{}\n{prompt}", p.goals.get().persons_words().unwrap_or_default()));
            prompt = format!("{first}\n\n{prompt}");
        }
        if let Some(k) = &kept_going {
            k.goal_is_set();
        }
    }
    // Code Arena's words, not the person's.
    p.agent.by_itself = goes_on;
    // The message as its turn sends it (a goal's check before the words): the prompt hooks see that, once. One that
    // goes on with what was cut off is no message of the person's: they saw theirs.
    if goes_on {
        session::begin_turn(&mut p, ui, &prompt).await;
    } else {
        session::begin_message_turn(&mut p, ui, &prompt).await;
    }
    let mut result;
    // Every turn's calls that could not ask (a goal run has several turns).
    let mut refused: Vec<ca_agent::Refused> = vec![];
    // Requests and tool calls over the run's turns, and whether `--max-turns` ended it.
    let (mut steps, mut tool_calls, mut limited) = (0usize, 0usize, false);
    // Why the last turn ended with work left, when it did.
    let mut unfinished: Option<String> = None;
    // A limit in money ended the last turn.
    let mut cost_ended = false;
    // The last turn as it is kept: what is asked after it (the goal's last check) is put on it too.
    let mut kept = None;
    let mut blocked = false;
    // The run's time, said with what it used.
    let began = std::time::Instant::now();
    // A review after the turn ends in time for the run to end as done, a little before `--max-seconds` ends it.
    if let (Some(c), Some(s)) = (p.agent.critic.as_mut(), args.max_seconds) {
        let before = std::time::Duration::from_millis(kept_going.as_ref().map_or(0, |k| k.before().ran_ms));
        c.until = Some(entered + std::time::Duration::from_secs(s.saturating_sub(5)).saturating_sub(before));
    }
    loop {
        if goal_over {
            let said = p.goals.get().current.and_then(|g| g.outcome).unwrap_or_default();
            result = Ok(ca_agent::TurnOutcome { answer: said, ..Default::default() });
            break;
        }
        let started = std::time::Instant::now();
        // A goal's turn takes no more steps than its budget left. Without --goal the run works on no goal, though the
        // session it takes up may have one worked on: its turn runs until it ends.
        if args.goal.is_some() {
            crate::goals::budget_turn(&mut p);
        } else {
            p.agent.step_budget = kept_going.as_ref().map_or(args.max_turns, |k| k.turns_left());
        }
        let mut lines = stream_json::Lines::default();
        let inner: &mut dyn Events = if args.output == OutputFormat::StreamJson { &mut lines } else { &mut progress };
        let mut events = crate::keep_going::record::Counting { inner, kept: kept_going.as_deref(), used: 0 };
        result = p.agent.turn(&prompt, &mut events).await;
        // A run that is kept going waits for the store, then goes on with the task. Its limit in time and a request to
        // stop end the wait as they end a turn.
        if kept_going.is_some() && matches!(result, Err(ca_agent::TurnError::Unsaved(_))) {
            events.notice(&format!(
                "{} The run is kept going: it waits until the session can be saved.",
                result.as_ref().err().map(ToString::to_string).unwrap_or_default()
            ));
            if saved_again(|| p.agent.unsaved(), SAVE_LOOK).await {
                if let Ok(store) = p.store.lock() {
                    crate::session::end_turn(&store, &p.session, crate::session::Ended::Interrupted);
                }
                prompt = GO_ON.to_string();
                session::begin_turn(&mut p, ui, &prompt).await;
                p.agent.by_itself = true;
                continue;
            }
        }
        crate::session::keep_window(app, &p);
        if let Ok(o) = &result {
            steps += o.steps;
            tool_calls += o.tool_calls;
            limited |= args.max_turns.is_some() && o.budget_spent;
            unfinished = o.unfinished.clone();
            blocked = o.blocked;
            cost_ended = o.cost_limit.is_some();
        }
        let error = result.as_ref().err().map(ToString::to_string).unwrap_or_default();
        let ended = if result.is_ok() { crate::session::Ended::Ok } else { crate::session::Ended::Failed(&error) };
        if let Ok(store) = p.store.lock() {
            // Its time and tokens kept with it, for the IDE's footer when the session is taken up there.
            let request = crate::session::end_turn(&store, &p.session, ended);
            let tokens = result.as_ref().map(|o| o.usage).unwrap_or_default();
            let mut used = crate::session::usage_kept(&tokens, started.elapsed(), &model);
            ca_llm::metrics::take(&p.session).put(&mut used);
            let cost = crate::session::keep_cost(&p, &mut used);
            crate::session::keep_usage(&store, &p.session, request, &used);
            if let Some(k) = kept_going.as_ref().filter(|_| request.is_some()) {
                k.turn_is_kept(&meter);
            }
            kept = Some((request, used, cost));
        }
        // A turn that failed leaves its refusals with the agent; its sub-agents' are the crew's.
        let mut more = match &result {
            Ok(out) => out.refused.clone(),
            Err(_) => std::mem::take(&mut p.agent.refused),
        };
        more.extend(p.crew.lock().ok().and_then(|c| c.as_ref().map(|c| c.take_refused())).unwrap_or_default());
        for r in more {
            if !refused.contains(&r) {
                refused.push(r);
            }
        }
        if args.goal.is_none() {
            break;
        }
        let next =
            crate::goals::after_turn(&mut p, result.as_ref().ok(), started.elapsed(), &|s| ui.say(&ui.yellow(&s)))
                .await;
        if let Some(k) = &kept_going {
            k.between_turns(&p);
        }
        match next {
            // Past the run's own limit no other turn begins; past the goal's, the goal has ended.
            Some(n) if result.is_ok() && !meter.run_is_spent() => {
                session::begin_turn(&mut p, ui, &n).await;
                prompt = n;
                // The goal's next turn, begun by the run itself: it begins with what the plan has open.
                p.agent.by_itself = true;
                p.agent.persons_part = session::persons_part(&mut p.said_words, &p.goals.get(), &prompt, true);
            }
            _ => break,
        }
    }
    let after = meter.take_turn();
    if after != Default::default()
        && let Some((request, mut used, cost)) = kept
        && let Ok(store) = p.store.lock()
    {
        for field in ["cost", "currency", "cost_approx"] {
            used.as_object_mut().map(|o| o.remove(field));
        }
        cost.and(after).put(&mut used, &meter.currency());
        crate::session::keep_usage(&store, &p.session, request, &used);
        if let Some(k) = kept_going.as_ref().filter(|_| request.is_some()) {
            k.turn_is_kept(&meter);
        }
    }
    // A goal met by its check is done, whatever its last turn's words were.
    // A goal met is done, whatever its last turn's words were; one the agent could not carry on (stuck) is not a run
    // that completed. One that used the budget the person set ends as it did (exit 0): the limit was theirs.
    // One stopped where nobody can answer because its turn ended blocked, or with calls that wait for the person,
    // ends blocked or needing a decision, as that turn did.
    if args.goal.is_some() && result.is_ok() {
        let current = p.goals.get().current;
        match current.as_ref().map(|g| g.status.as_str()) {
            Some(ca_agent::goal::MET) => {
                unfinished = None;
                blocked = false;
                cost_ended = false;
            }
            // The turn may have ended well and the money with it, or with the check after it.
            _ if meter.run_is_spent() || current.as_ref().is_some_and(ca_agent::goal::Goal::cost_is_spent) => {
                cost_ended = true;
            }
            Some(ca_agent::goal::STUCK) if unfinished.is_none() => {
                let said = current.and_then(|g| g.outcome).map(|o| o.trim_end_matches('.').to_string());
                unfinished = Some(said.map_or_else(
                    || "stopped because the goal is stuck: the agent did nothing for 3 turns in a row, or did not write down how to check it".into(),
                    |o| format!("stopped because the goal is stuck: {o}"),
                ));
            }
            _ => {}
        }
    }
    let code = match &result {
        Err(ca_agent::TurnError::Unsaved(_)) => UNSAVED,
        Err(_) => 1,
        Ok(_) if limited || cost_ended => LIMIT,
        Ok(_) if !refused.is_empty() => NEEDS_DECISION,
        Ok(_) if unfinished.is_some() => UNFINISHED,
        Ok(_) => 0,
    };
    let reason = match code {
        0 => "completed",
        NEEDS_DECISION => "needs_decision",
        LIMIT if cost_ended && meter.tokens_are_spent() => "max_tokens",
        LIMIT if cost_ended => "max_cost",
        LIMIT => "max_turns",
        UNFINISHED if blocked => "blocked",
        UNFINISHED => "unfinished",
        UNSAVED => "unsaved",
        _ => "error",
    };
    crate::job::ended(&p, reason);
    // Counted over all starts of a run that is kept going (its money is, in the meter).
    let before = kept_going.as_ref().map(|k| k.before().clone()).unwrap_or_default();
    let took = || began.elapsed().as_millis() as u64 + before.ran_ms;
    let make_body = |output: OutputFormat| {
        let (answer, is_error, usage) = match &result {
            Ok(o) => (o.answer.clone(), false, o.usage),
            Err(e) => (e.to_string(), true, Default::default()),
        };
        result_body(
            output,
            &answer,
            is_error,
            Some(&p.session),
            Some(&model),
            usage,
            Some(took()),
            &refused,
            reason,
            Some((steps + before.steps, tool_calls + before.tool_calls)),
            unfinished.as_deref(),
            Some(&meter),
        )
    };
    let mut body = (args.output != OutputFormat::Text).then(|| make_body(args.output));
    if let Some(file) = &args.headless.result_file {
        let mut whole = make_body(OutputFormat::Json);
        whole["duration_ms"] = json!(took());
        whole["max_tokens"] = json!(args.headless.max_tokens);
        whole["tokens_used"] = json!(meter.tokens_used());
        // The whole run, not what the model reads after a compaction (a summary and the tail).
        let said = p.store.lock().ok().and_then(|s| {
            let turns = s.summary(&p.session).ok()?.turns.max(1);
            let page = s.page(&p.session, turns, None).ok()?;
            Some(page.messages.into_iter().map(|m| m.message).collect::<Vec<_>>())
        });
        let found = findings.lock().map(|f| f.clone()).unwrap_or_default();
        if let Err(e) =
            crate::headless::write_result(file, Some(whole), &found, &p.agent.ctx.plan.get(), &said.unwrap_or_default())
        {
            ui.say(&ui.red(&format!("The result file {} could not be written: {e}", file.display())));
        }
    }
    // The work is over. What comes yet takes seconds (Arena, the servers), and a program that dies in them has a run
    // that ended: it is not started again, and its parent says the result where it could not.
    if let Some(k) = &kept_going {
        k.finished(code, body.clone());
    }
    // The turn's messages reach the chat in Arena before the run ends (or are sent with the next session's).
    if let Some(sync) = &p.sync
        && !sync.flush(std::time::Duration::from_secs(10)).await
        && sync.pending() > 0
    {
        ui.say(&ui.dim(&format!(
            "{} message(s) wait to reach the chat in Arena: they go with this session's next run.",
            sync.pending()
        )));
    }
    if let Some(sync) = &p.sync {
        sync.end_turn().await;
    }
    crate::session::say_notices(&p.notices, ui);
    if let Some(said) = once.unused() {
        ui.say(&ui.yellow(&said));
    }
    // The sessions the MCP servers keep are ended (HTTP's DELETE), two seconds at most.
    crate::servers::close(&p.servers, std::time::Duration::from_secs(2)).await;
    match (body.as_mut(), result) {
        (None, Ok(out)) => {
            if !progress.at_line_start {
                ui::out("\n");
            }
            let cost = crate::cost::words(&meter.total(), &meter.currency());
            let cost = cost.map(|c| format!(" · {c}")).unwrap_or_default();
            ui.say(&ui.dim(&format!("{}{cost}", usage_line(&out, began.elapsed()))));
            if let Some(why) = &unfinished {
                ui.say(&ui.yellow(&format!("The task is not done: {why}.")));
            }
            say_refused(ui, &refused, p.agent.policy.mode(), &p.session);
        }
        (None, Err(e)) => {
            ui.say(&ui.red(&e.to_string()));
            say_refused(ui, &refused, p.agent.policy.mode(), &p.session);
        }
        (Some(body), _) => {
            body["duration_ms"] = json!(took());
            print_body(body);
        }
    }
    if let Some(k) = &kept_going {
        k.said_its_result();
    }
    Ok(code)
}

/// What a session taken up again says of its plan's steps not done (none: it has none open).
fn resume_note(plan: &ca_tools::plan::Plan) -> Option<String> {
    let left = ca_agent::keep_plan::left_to_do(plan, None)?;
    Some(format!(
        "(Code Arena: this session's work was not finished before: {left} If the task above goes on with that work, go on with it; if it is about something else, do that and leave the plan.)"
    ))
}

/// The calls a run refused because it could not ask, on stderr, with how to let them run.
fn say_refused(ui: Ui, refused: &[ca_agent::Refused], mode: ca_agent::Mode, session: &str) {
    if refused.is_empty() {
        return;
    }
    ui.say(&ui.yellow(&format!(
        "Waiting for a decision: this run could not ask, so {} call(s) were not run (session {session}):",
        refused.len()
    )));
    let mut cut = false;
    for r in refused {
        let (line, whole) = first_line(&r.subject);
        cut |= !whole;
        ui.say(&format!("  {} {line}", r.tool));
    }
    if cut {
        ui.say(&ui.dim("(… cut short here: --output json has each call whole, as --allow-once must name it)"));
    }
    ui.say(&ui.dim(&refused_hint(mode, session)));
    if refused.iter().any(|r| r.tool == "read_file" && ca_tools::text::holds_secrets(&r.subject)) {
        ui.say(&ui.dim("A file that may hold secrets is read with read_file(PATH) under permissions.allow, or --mode yolo; auto-edit does not read it."));
    }
}

/// A refused call's subject as stderr shows it: its first line, 200 characters at most, marked `…` when cut; and
/// whether that is all of it.
fn first_line(subject: &str) -> (String, bool) {
    let first = subject.lines().next().unwrap_or("");
    let shown: String = first.chars().take(200).collect();
    if shown.len() == subject.len() { (shown, true) } else { (format!("{shown}…"), false) }
}

/// How the person lets refused calls run: one of them, once, in the same mode (`--allow-once`), or more in a wider
/// mode. In yolo mode no other mode would: what asked there (Laya, a hook, a tool set to ask, stopping a command)
/// asks in every mode.
fn refused_hint(mode: ca_agent::Mode, session: &str) -> String {
    let once = format!("--resume {session} --allow-once 'TOOL SUBJECT' lets one of them run, once, in the same mode");
    if mode == ca_agent::Mode::Yolo {
        format!("They ask in every mode: {once}.")
    } else {
        format!("{once}; or run again with --mode auto-edit (edits) or --mode yolo (commands too).")
    }
}

/// The run's result on stdout, as JSON ([`result_body`]).
#[allow(clippy::too_many_arguments)]
pub fn print_result(
    output: OutputFormat,
    result: &str,
    is_error: bool,
    session: Option<&str>,
    model: Option<&str>,
    usage: ca_llm::Usage,
    ms: Option<u64>,
    refused: &[ca_agent::Refused],
    exit_reason: &str,
    counts: Option<(usize, usize)>,
    unfinished: Option<&str>,
    meter: Option<&ca_llm::money::Meter>,
) {
    print_body(&result_body(
        output,
        result,
        is_error,
        session,
        model,
        usage,
        ms,
        refused,
        exit_reason,
        counts,
        unfinished,
        meter,
    ));
}

/// A result's line. Nobody may read it any more (`| head`): that is no crash of a run that has ended.
pub fn print_body(body: &serde_json::Value) {
    stream_json::write(body);
}

/// The run's result as JSON: its answer (or error), its session, what it used and how long it took, and the calls that
/// wait for a decision.
#[allow(clippy::too_many_arguments)]
pub fn result_body(
    output: OutputFormat,
    result: &str,
    is_error: bool,
    session: Option<&str>,
    model: Option<&str>,
    usage: ca_llm::Usage,
    ms: Option<u64>,
    refused: &[ca_agent::Refused],
    exit_reason: &str,
    counts: Option<(usize, usize)>,
    unfinished: Option<&str>,
    meter: Option<&ca_llm::money::Meter>,
) -> serde_json::Value {
    let waiting: Vec<serde_json::Value> =
        refused.iter().map(|r| json!({"tool": r.tool, "subject": r.subject, "title": r.title})).collect();
    let mut body = json!({
        "result": result,
        "is_error": is_error,
        "session": session,
        "model": model,
        "needs_decision": waiting,
        "usage": {"input_tokens": usage.prompt, "cached_tokens": usage.cached, "output_tokens": usage.completion},
        // How long the run took (none: it failed before its session began).
        "duration_ms": ms,
        // Why the run ended: completed, error, needs_decision, max_turns, max_seconds, max_cost, unfinished, blocked or
        // unsaved (exit 0, 1, 3, 4, 4, 4, 5, 5, 6); crashed (exit 1): a run that was kept going died each time
        // (`keep_going`).
        "exit_reason": exit_reason,
        // Requests to the model and tool calls (none: it failed before its session began).
        "steps": counts.map(|c| c.0),
        "tool_calls": counts.map(|c| c.1),
        // What was left when the run ended with work not done: why it stopped.
        "unfinished": unfinished,
    });
    // `cost`, `currency` and `cost_approx`: all the run asked, where every model of it has a price.
    if let Some(m) = meter {
        m.total().put(&mut body, &m.currency());
    }
    if crate::bench::on() {
        body["benchmark"] = crate::bench::record();
    }
    if output == OutputFormat::StreamJson {
        return stream_json::line(Kind::Result, body);
    }
    body
}

/// The result of a run that was kept going and could not say it itself (it died each time), as JSON: what its starts
/// came to together, what they cost by `prices` with it.
pub fn print_end(
    output: OutputFormat,
    said: &str,
    session: Option<&str>,
    carried: &crate::keep_going::record::Carried,
    reason: &str,
    prices: ca_llm::money::Prices,
) {
    let counts = Some((carried.steps, carried.tool_calls));
    let ms = Some(carried.ran_ms);
    let meter = ca_llm::money::Meter::new(prices);
    meter.spent_before(&carried.spent);
    print_result(output, said, true, session, None, Default::default(), ms, &[], reason, counts, None, Some(&meter));
}

/// A run that failed before its session began (not signed in, a missing folder, a bad goal): with JSON output its
/// error is the result object too, with no session, so a script reads one shape.
pub fn print_failure(output: OutputFormat, error: &str) {
    if output != OutputFormat::Text {
        print_result(output, error, true, None, None, Default::default(), None, &[], "error", None, None, None);
    }
}

/// `12 s · 12.4k in (81% cached) · 310 out · 3 requests`: how long the turn took, and what it used.
pub fn usage_line(out: &ca_agent::TurnOutcome, took: std::time::Duration) -> String {
    let u = out.usage;
    let cached = (u.cached * 100).checked_div(u.prompt).map(|p| format!(" ({p}% cached)")).unwrap_or_default();
    let requests = if out.steps == 1 { "request" } else { "requests" };
    format!(
        "{} · {} in{cached} · {} out · {} {requests}",
        took_words(took.as_millis() as u64),
        ui::short(u.prompt),
        ui::short(u.completion),
        out.steps
    )
}

/// How long, as the chat says it everywhere: "12 s", "2 min 5 s" (a part of a second is a second).
pub fn took_words(ms: u64) -> String {
    let s = ms.div_ceil(1000).max(u64::from(ms > 0));
    if s < 60 { format!("{s} s") } else { format!("{} min {} s", s / 60, s % 60) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_run_that_waits_goes_on_only_once_everything_is_saved() {
        let full = || Some(ca_agent::Unsaved { why: "the disk is full".into(), may_pass: true });
        let mut looks = vec![None, full(), full()];
        assert!(saved_again(|| looks.pop().expect("a look too many"), std::time::Duration::ZERO).await);
        assert!(looks.is_empty());
        let gone = || Some(ca_agent::Unsaved { why: "no session".into(), may_pass: false });
        assert!(!saved_again(gone, std::time::Duration::ZERO).await);
    }

    fn asked<'a>(tool: &'a str, subject: &'a str, args: &'a serde_json::Value) -> Question<'a> {
        Question::new(tool, subject, "Allow it?", args)
    }

    #[tokio::test]
    async fn the_call_allowed_once_runs_once_and_only_it() {
        let v = json!({});
        let once = AllowOnce::new(Some("run_shell cargo test --all")).expect("read");
        assert_eq!(once.ask(&asked("run_shell", "cargo test", &v)).await, None, "another command");
        assert_eq!(once.ask(&asked("write_file", "cargo test --all", &v)).await, None, "another tool");
        assert_eq!(once.ask(&asked("run_shell", "cargo test --all\nrm -rf x", &v)).await, None, "more than it");
        assert_eq!(once.ask(&asked("run_shell", "cargo test --all", &v)).await, Some(Answer::Yes));
        assert_eq!(once.ask(&asked("run_shell", "cargo test --all", &v)).await, None, "once only");
        let none = AllowOnce::new(None).expect("read");
        assert_eq!(none.ask(&asked("run_shell", "cargo test --all", &v)).await, None, "-p alone asks nobody");
        assert!(AllowOnce::new(Some("write_file")).is_err());
    }

    #[tokio::test]
    async fn the_person_is_told_when_the_call_they_allowed_was_never_asked_about() {
        let v = json!({});
        let once = AllowOnce::new(Some("run_shell cargo test --all")).expect("read");
        let _ = once.ask(&asked("run_shell", "cargo test", &v)).await;
        let said = once.unused().expect("told");
        assert!(said.contains("never asked about") && said.contains("run_shell cargo test --all"), "{said}");
        assert_eq!(once.ask(&asked("run_shell", "cargo test --all", &v)).await, Some(Answer::Yes));
        assert_eq!(once.unused(), None, "it ran");
        assert_eq!(AllowOnce::new(None).expect("read").unused(), None, "none was allowed");
    }

    #[test]
    fn a_refused_subject_cut_short_on_stderr_says_so() {
        assert_eq!(first_line("cargo test"), ("cargo test".to_string(), true));
        assert_eq!(first_line("echo a\necho b"), ("echo a…".to_string(), false));
        let long = "a".repeat(250);
        assert_eq!(first_line(&long), (format!("{}…", "a".repeat(200)), false));
    }

    #[test]
    fn a_turns_line_says_how_long_it_took_before_what_it_used() {
        let out = ca_agent::TurnOutcome {
            usage: ca_llm::Usage { prompt: 12_400, cached: 10_044, completion: 310, ..Default::default() },
            steps: 3,
            ..Default::default()
        };
        assert_eq!(
            usage_line(&out, std::time::Duration::from_millis(11_200)),
            "12 s · 12.4k in (81% cached) · 310 out · 3 requests"
        );
        assert_eq!(
            (took_words(0), took_words(1), took_words(65_000)),
            ("0 s".into(), "1 s".into(), "1 min 5 s".into())
        );
    }

    #[test]
    fn the_hint_offers_another_mode_only_where_one_would_let_the_call_run() {
        let ask = refused_hint(ca_agent::Mode::Ask, "s1");
        assert!(ask.contains("--mode auto-edit") && ask.contains("--resume s1 --allow-once 'TOOL SUBJECT'"), "{ask}");
        let yolo = refused_hint(ca_agent::Mode::Yolo, "s1");
        assert!(!yolo.contains("--mode"), "{yolo}");
        assert!(yolo.contains("--resume s1 --allow-once 'TOOL SUBJECT'"), "{yolo}");
    }
}

#[cfg(test)]
mod resume_tests {
    use super::*;

    #[test]
    fn a_session_taken_up_with_open_plan_steps_restates_them_and_one_with_none_says_nothing() {
        assert_eq!(resume_note(&ca_tools::plan::Plan::default()), None);
        let plan: ca_tools::plan::Plan = serde_json::from_value(json!({"title": "Three files", "steps": [
            {"number": 1, "title": "Make a.txt", "status": "todo"},
            {"number": 2, "title": "Make b.txt", "status": "todo"}]}))
        .expect("plan");
        let note = resume_note(&plan).expect("open steps");
        assert!(
            note.contains("Make a.txt") && note.contains("Make b.txt") && note.contains("leave the plan"),
            "{note}"
        );
    }
}
