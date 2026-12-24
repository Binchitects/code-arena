//! Loops: a prompt run every so often as a background sub-agent while the session is open (`/loop 30m PROMPT`). A
//! run never overlaps the one before it (it is skipped, and counted); its report reaches the agent with the person's
//! next message, and the person sees a line of it at the prompt. A loop only reads, or with `--edits` edits files too
//! as far as the session's mode allows. Nobody watches a run, so in the terminal what it would ask is refused (its
//! commands, but for those a kept rule or an "always" said in the session covers); in the IDE the question waits on
//! the loop's job row (`ide_jobs`' `job_answer`): yes lets that one call run, no ends that run as failed. Loops end
//! with the session, and a loop that ends takes its run at work with it.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ca_agent::Mode;
use ca_agent::task::Crew;
use ca_tools::{Context, Output, Tool};

use crate::schedules::{interval, interval_words};
use crate::session::{Notices, Prepared, left};

pub struct Loop {
    pub id: u32,
    pub every: u64,
    pub prompt: String,
    pub edits: bool,
    pub runs: Arc<AtomicU32>,
    pub skipped: Arc<AtomicU32>,
    /// How its last run ended: 0 none has, 1 it did its work, 2 it failed.
    pub last: Arc<AtomicU8>,
    /// Its ticker, which also polls the run at work: aborted, it drops that run where it stands.
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Loop {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The loops' reports, waiting for the person's next message.
pub type Reports = Arc<Mutex<Vec<String>>>;

/// Who a run asks, and where the reason comes when the person says no (the run then ends with it).
pub type Asker = (Arc<dyn ca_agent::Approver>, tokio::sync::oneshot::Receiver<String>);

/// Where a loop's runs can be asked (the IDE's: a question waits on the loop's job row); none in the terminal, where
/// nobody can be asked.
#[derive(Clone)]
pub struct Asking {
    /// Who a run of loop N asks, and where the reason comes when the person says no.
    pub ask: Arc<dyn Fn(u32) -> Asker + Send + Sync>,
    /// Told that a run of loop N ended and is counted (its row reads it now).
    pub ran: Arc<dyn Fn(u32) + Send + Sync>,
}

/// The mode a sub-agent works in when nobody is there to answer it (a loop's run, the person's background task): plan
/// when it only reads, and otherwise never past the session's own mode nor past auto-edit, since nobody watches it to
/// be asked about its commands as they come. Plan stays plan, and ask still asks: its edits are refused there in the
/// terminal, and wait on the job's row for a yes in the IDE.
pub fn unattended(session: Mode, edits: bool) -> Mode {
    match (edits, session) {
        (false, _) | (true, Mode::Plan) => Mode::Plan,
        (true, Mode::Ask) => Mode::Ask,
        (true, Mode::AutoEdit | Mode::Yolo) => Mode::AutoEdit,
    }
}

/// Nothing changes in plan mode, so `what` ("a loop", "a task") that may change files does not start there.
pub fn plan_refuses(session: Mode, edits: bool, what: &str) -> Result<(), String> {
    if edits && session == Mode::Plan {
        return Err(format!("Not in plan mode: {what} that may change files starts once the session is out of it."));
    }
    Ok(())
}

/// `/loop`, `/loop EVERY [--edits] PROMPT`, `/loop stop N`; with `asking`, its runs' questions wait to be answered.
pub fn command(rest: &str, p: &mut Prepared, asking: Option<Asking>) -> String {
    let words: Vec<&str> = rest.split_whitespace().collect();
    match words.as_slice() {
        // Those that ended with the session before (`session::left`).
        ["again"] => again(p, asking),
        ["forget"] => {
            if let Ok(s) = p.store.lock() {
                left::forget(&s, &p.session, left::LOOPS);
            }
            "Dropped.".into()
        }
        [] => {
            if p.loops.is_empty() {
                return "No loops. /loop 30m PROMPT runs PROMPT every 30 minutes while this session is open.".into();
            }
            p.loops
                .iter()
                .map(|l| {
                    format!(
                        "{}. every {}{}: {} ({} runs, {} skipped while one ran)",
                        l.id,
                        interval_words(l.every),
                        if l.edits { ", editing" } else { "" },
                        l.prompt,
                        l.runs.load(Ordering::Relaxed),
                        l.skipped.load(Ordering::Relaxed)
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        ["stop", n] => match n.parse::<u32>() {
            Ok(n) if stop(p, n) => format!("Loop {n} stopped."),
            _ => format!("No loop {n}: /loop lists them."),
        },
        [every, rest @ ..] => {
            let Some(secs) = interval(every) else {
                return "/loop 30m PROMPT: how often first (90s, 30m, 2h, 1d).".into();
            };
            if secs < 60 {
                return "A loop runs at most every minute.".into();
            }
            let edits = rest.first() == Some(&"--edits");
            let prompt = rest.iter().skip(usize::from(edits)).copied().collect::<Vec<_>>().join(" ");
            if prompt.is_empty() {
                return "/loop 30m PROMPT: and what it does.".into();
            }
            let asks = asking.is_some();
            let id = match add(p, secs, prompt.clone(), edits, asking) {
                Ok(id) => id,
                Err(e) => return e,
            };
            format!(
                "Loop {id}: every {}, {}: {prompt}. Its first run starts now; /loop stop {id} ends it.",
                interval_words(secs),
                match (edits, asks) {
                    (true, true) =>
                        "editing files as the session's mode allows (what it would ask waits on its job for your answer)",
                    (true, false) =>
                        "editing files as the session's mode allows (its commands are refused unless a kept rule or an \"always\" said in the session covers them)",
                    (false, _) => "reading only",
                }
            )
        }
    }
}

/// A loop added (its first run starts now): its number, or why it may not start in the session's mode. The crew is
/// the session's as it is now (`session::refresh_crew` first), and each run reads it again. Its runs ask through
/// `asking`, or refuse what would ask.
pub fn add(p: &mut Prepared, secs: u64, prompt: String, edits: bool, asking: Option<Asking>) -> Result<u32, String> {
    plan_refuses(p.agent.policy.mode(), edits, "a loop")?;
    let id = p.loops.iter().map(|l| l.id).max().unwrap_or(0) + 1;
    let s = Session {
        crew: p.crew.clone(),
        ctx: p.agent.ctx.clone(),
        reports: p.loop_reports.clone(),
        notices: p.notices.clone(),
        asking,
    };
    p.loops.push(begin(s, id, secs, prompt, edits));
    keep(p);
    Ok(id)
}

/// The loops of the session, kept with it, so that one the program ends with is offered again.
fn keep(p: &Prepared) {
    let all: Vec<left::Loop> =
        p.loops.iter().map(|l| left::Loop { every: l.every, prompt: l.prompt.clone(), edits: l.edits }).collect();
    if let Ok(s) = p.store.lock() {
        left::keep(&s, &p.session, left::LOOPS, &all);
    }
}

/// `/loop again`: the loops left are started. One the session's mode refuses now stays offered.
fn again(p: &mut Prepared, asking: Option<Asking>) -> String {
    let had: Vec<left::Loop> = p.store.lock().map(|s| left::left(&s, &p.session, left::LOOPS)).unwrap_or_default();
    if had.is_empty() {
        return "No loop is left from before.".into();
    }
    let (mut said, mut still) = (Vec::new(), Vec::new());
    for l in had {
        match add(p, l.every.max(60), l.prompt.clone(), l.edits, asking.clone()) {
            Ok(id) => said.push(format!("Loop {id}: every {}: {}.", interval_words(l.every), l.prompt)),
            Err(e) => {
                said.push(e);
                still.push(l);
            }
        }
    }
    if let Ok(s) = p.store.lock() {
        left::keep(&s, &p.session, &format!("{}_left", left::LOOPS), &still);
    }
    said.join("\n")
}

/// Loop `id` stopped; false when there is none of that number.
pub fn stop(p: &mut Prepared, id: u32) -> bool {
    let had = p.loops.len();
    p.loops.retain(|l| l.id != id);
    keep(p);
    p.loops.len() != had
}

/// What a loop's runs work with: the session's crew (read again at each run, so that a run starts from the session's
/// mode as it is then), its context, where the reports go, and who its runs ask.
struct Session {
    crew: Arc<Mutex<Option<Crew>>>,
    ctx: Context,
    reports: Reports,
    notices: Notices,
    asking: Option<Asking>,
}

fn begin(mut s: Session, id: u32, secs: u64, prompt: String, edits: bool) -> Loop {
    // Its runs' work is its own: no Stop or rewind of a turn reaches it.
    s.ctx.owner = ca_tools::Owner::Apart(format!("loop {id}"));
    let (runs, skipped, last) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)), Arc::new(AtomicU8::new(0)));
    let task = start(s, id, secs, prompt.clone(), edits, [runs.clone(), skipped.clone()], last.clone());
    Loop { id, every: secs, prompt, edits, runs, skipped, last, task }
}

/// A run at work: its sub-agent's report, once it ends.
type Run = Pin<Box<dyn Future<Output = Output> + Send>>;

fn start(
    s: Session,
    id: u32,
    secs: u64,
    prompt: String,
    edits: bool,
    [runs, skipped]: [Arc<AtomicU32>; 2],
    last: Arc<AtomicU8>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(secs));
        // The run at work is polled here, not on a task of its own: when the loop is stopped or the session ends, the
        // abort drops it where it stands, so it makes no later edit and sends no report.
        let mut run: Option<Run> = None;
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    if run.is_some() {
                        skipped.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    // Its own crew: nobody watches it, so it reads only, or edits as far as the session's mode
                    // allows now. What would ask waits for the person's answer where they can give one, and is
                    // refused where not (no command a kept rule or an "always" does not cover).
                    let Some(mut own) = s.crew.lock().ok().and_then(|c| c.clone()).map(ca_agent::task::Crew::without_team)
                    else {
                        continue;
                    };
                    let mode = unattended(own.policy.mode(), edits);
                    own.policy.force(mode);
                    own.gateway.goes_on();
                    let denied = match &s.asking {
                        Some(asking) => {
                            let (approver, denied) = (asking.ask)(id);
                            own.approver = approver;
                            Some(denied)
                        }
                        None => {
                            own.gateway.no_one_answers();
                            own.approver = Arc::new(ca_agent::NoAsking);
                            None
                        }
                    };
                    own.say = Arc::new(|_| {});
                    let (prompt, ctx) = (prompt.clone(), s.ctx.clone());
                    run = Some(Box::pin(async move {
                        let t = ca_agent::task::TaskTool::new(Arc::new(Mutex::new(Some(own)))).of_the_persons_words();
                        let work = t.run(serde_json::json!({"description": format!("loop {id}"), "prompt": prompt}), &ctx);
                        let Some(mut denied) = denied else { return work.await };
                        // The person said no to a call it waited on: the run ends there, as failed.
                        tokio::select! {
                            biased;
                            Ok(why) = &mut denied => Output::error(format!("The run ended:\n{why}")),
                            o = work => o,
                        }
                    }));
                }
                Some(o) = async { Some(run.as_mut()?.await) }, if run.is_some() => {
                    run = None;
                    let k = runs.fetch_add(1, Ordering::Relaxed) + 1;
                    last.store(if o.is_error { 2 } else { 1 }, Ordering::Relaxed);
                    let first = o.text.lines().nth(1).unwrap_or("").chars().take(120).collect::<String>();
                    if let Ok(mut q) = s.reports.lock() {
                        q.push(format!("(Code Arena: loop {id}'s run {k} ({prompt}) reports:\n{})", o.text));
                    }
                    if let Ok(mut q) = s.notices.lock() {
                        q.push((o.is_error, format!("Loop {id} ran ({k}): {first}")));
                    }
                    if let Some(asking) = &s.asking {
                        (asking.ran)(id);
                    }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    use ca_llm::{Gateway, Thinking, ToolDef};
    use ca_tools::Kind;
    use serde_json::{Value, json};
    use tokio::sync::{Notify, mpsc};
    use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

    #[test]
    fn an_unattended_sub_agent_goes_neither_past_the_sessions_mode_nor_past_auto_edit() {
        let modes = [Mode::Ask, Mode::AutoEdit, Mode::Plan, Mode::Yolo];
        let reading: Vec<Mode> = modes.iter().map(|m| unattended(*m, false)).collect();
        assert_eq!(reading, [Mode::Plan; 4]);
        let editing: Vec<Mode> = modes.iter().map(|m| unattended(*m, true)).collect();
        assert_eq!(editing, [Mode::Ask, Mode::AutoEdit, Mode::Plan, Mode::AutoEdit]);
        assert_eq!(
            plan_refuses(Mode::Plan, true, "a loop"),
            Err("Not in plan mode: a loop that may change files starts once the session is out of it.".into())
        );
        assert!(plan_refuses(Mode::Plan, false, "a loop").is_ok());
        assert!(plan_refuses(Mode::Ask, true, "a loop").is_ok());
    }

    /// The model: its answers in turn.
    struct Script(Vec<String>, AtomicUsize);

    impl Respond for Script {
        /// Past its last answer it refuses every request, saying so: a run never goes on by itself.
        fn respond(&self, _: &Request) -> ResponseTemplate {
            let i = self.1.fetch_add(1, Ordering::SeqCst);
            match self.0.get(i) {
                Some(body) => {
                    ResponseTemplate::new(200).insert_header("content-type", "text/event-stream").set_body_string(body)
                }
                None => ResponseTemplate::new(400).set_body_json(json!({"error": {"message": format!(
                    "The test's script has no answer for request {} (it has {}).",
                    i + 1,
                    self.0.len()
                )}})),
            }
        }
    }

    fn call(name: &str, args: &str) -> String {
        let e = json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": format!("c-{name}"), "function": {"name": name, "arguments": args}}]}, "finish_reason": "tool_calls"}]});
        format!("data: {e}\n\ndata: [DONE]\n\n")
    }

    /// A read that holds the run until the test lets it go, and says when the run reached it. `_alive` closes its
    /// channel once every crew that has this tool is gone: the run's goes when the run ends or is dropped.
    struct Hold {
        reached: Arc<Notify>,
        go: Arc<Notify>,
        _alive: mpsc::Sender<()>,
    }

    #[async_trait::async_trait]
    impl Tool for Hold {
        fn def(&self) -> ToolDef {
            ToolDef { name: "hold".into(), description: "Waits.".into(), parameters: json!({"type": "object"}) }
        }
        fn kind(&self) -> Kind {
            Kind::Read
        }
        fn subject(&self, _: &Value) -> String {
            String::new()
        }
        async fn run(&self, _: Value, _: &Context) -> Output {
            self.reached.notify_one();
            self.go.notified().await;
            Output::ok("Let go.")
        }
    }

    /// A session in `mode` whose loop run holds, then writes `made.txt`, then reports.
    struct Rig {
        _model: MockServer,
        dir: tempfile::TempDir,
        crew: Arc<Mutex<Option<Crew>>>,
        ctx: Context,
        reports: Reports,
        notices: Notices,
        reached: Arc<Notify>,
        go: Arc<Notify>,
        alive: mpsc::Receiver<()>,
        /// Who its runs ask: none, as in the terminal.
        asking: Option<Asking>,
    }

    async fn rig(mode: Mode) -> Rig {
        rig_with(mode, call("write_file", r#"{"path": "made.txt", "content": "made\n"}"#)).await
    }

    /// A session in `mode` whose loop run holds, then makes the call `then`, then reports.
    async fn rig_with(mode: Mode, then: String) -> Rig {
        let model = MockServer::start().await;
        let answers = vec![
            call("hold", "{}"),
            then,
            format!(
                "data: {}\n\ndata: [DONE]\n\n",
                json!({"choices": [{"delta": {"content": "Done."}, "finish_reason": "stop"}]})
            ),
        ];
        Mock::given(wiremock::matchers::path("/v1/chat/completions"))
            .respond_with(Script(answers, AtomicUsize::new(0)))
            .mount(&model)
            .await;
        let dir = tempfile::tempdir().expect("temp");
        let ws = ca_workspace::Workspace::open(dir.path(), &[]).expect("ws");
        let mut ctx = Context::new(Arc::new(ws), None, Duration::from_secs(30));
        ctx.jobs = Some(Arc::default());
        let (reached, go) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
        let (tx, alive) = mpsc::channel(1);
        let mut tools = ca_tools::builtin();
        tools.push(Arc::new(Hold { reached: reached.clone(), go: go.clone(), _alive: tx }));
        let crew = Crew {
            gateway: Gateway::new(&model.uri(), ca_core::Secret::new("sk-test"), None).expect("gateway"),
            model: "m".into(),
            thinking: Thinking::Default,
            ctx: ctx.clone(),
            policy: ca_agent::policy::Policy::new(mode, ca_agent::Rules::default()),
            approver: Arc::new(ca_agent::NoAsking),
            system: "sys".into(),
            tools,
            deferred: vec![],
            sources: vec![],
            library: Arc::default(),
            hooks: Arc::default(),
            window: ca_agent::Window::default(),
            say: Arc::new(|_| {}),
            watch: None,
            refused: Arc::default(),
            team: None,
            apps: Default::default(),
        };
        Rig {
            _model: model,
            dir,
            crew: Arc::new(Mutex::new(Some(crew))),
            ctx,
            reports: Arc::default(),
            notices: Arc::default(),
            reached,
            go,
            alive,
            asking: None,
        }
    }

    impl Rig {
        /// A loop that may edit, every hour: its first run starts at once.
        fn begin(&self) -> Loop {
            let s = Session {
                crew: self.crew.clone(),
                ctx: self.ctx.clone(),
                reports: self.reports.clone(),
                notices: self.notices.clone(),
                asking: self.asking.clone(),
            };
            begin(s, 1, 3600, "tidy the notes".into(), true)
        }

        /// Its run has reached the hold, and from now on only the run has the crew.
        async fn reached(&mut self) {
            within(self.reached.notified()).await;
            *self.crew.lock().expect("crew") = None;
        }

        /// The run let go, and then gone (ended, or dropped). A run that ends drops its crew in the same poll that
        /// files its report, and these tests run on one thread, so the report is in by the time this returns.
        async fn let_go(&mut self) {
            self.go.notify_one();
            assert_eq!(within(self.alive.recv()).await, None);
        }

        fn made(&self) -> bool {
            self.dir.path().join("made.txt").exists()
        }

        fn told(&self) -> (usize, usize) {
            (self.reports.lock().expect("reports").len(), self.notices.lock().expect("notices").len())
        }
    }

    async fn within<T>(f: impl Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(30), f).await.expect("in time")
    }

    #[tokio::test]
    async fn a_loops_run_edits_only_as_far_as_the_sessions_mode_goes_at_that_run() {
        let mut r = rig(Mode::AutoEdit).await;
        let _l = r.begin();
        r.reached().await;
        r.let_go().await;
        assert!(r.made(), "auto-edit: the run edits");
        assert_eq!(r.told(), (1, 1));
        let mut r = rig(Mode::Plan).await;
        let _l = r.begin();
        r.reached().await;
        r.let_go().await;
        assert!(!r.made(), "plan: the run only reads");
        assert_eq!(r.told(), (1, 1));
        assert!(r.reports.lock().expect("reports")[0].contains("Done."), "{:?}", r.reports);
    }

    #[tokio::test]
    async fn a_loops_run_waits_through_an_outage_that_a_chats_tries_would_not() {
        let mut r = rig(Mode::AutoEdit).await;
        // The session's own gateway, as a chat has it: no wait of its own. Away six times, one more than its tries.
        Mock::given(wiremock::matchers::path("/v1/chat/completions"))
            .respond_with(wiremock::ResponseTemplate::new(503))
            .up_to_n_times(6)
            .with_priority(1)
            .mount(&r._model)
            .await;
        {
            let mut crew = r.crew.lock().expect("crew");
            let gateway = &mut crew.as_mut().expect("crew").gateway;
            gateway.retry_delay = Duration::from_millis(1);
            gateway.unattended_wait = Duration::from_secs(600);
        }
        let _l = r.begin();
        // Its first call is reached only once the gateway answered; a run given up files its report instead.
        within(async {
            tokio::select! {
                () = r.reached.notified() => {}
                () = async {
                    while r.reports.lock().expect("reports").is_empty() {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                } => panic!("the run gave up: {:?}", r.reports),
            }
        })
        .await;
        *r.crew.lock().expect("crew") = None;
        r.let_go().await;
        assert!(r.made(), "it went on to its work");
    }

    #[tokio::test]
    async fn a_loops_run_in_a_yolo_session_is_told_as_working_in_auto_edit() {
        let mut r = rig(Mode::Yolo).await;
        let heard: Arc<Mutex<Vec<Mode>>> = Arc::default();
        let h = heard.clone();
        r.crew.lock().expect("crew").as_mut().expect("crew").watch = Some(Arc::new(move |e| {
            if let ca_agent::task::SubEvent::Started(b) = e {
                h.lock().expect("heard").push(b.policy.mode());
            }
        }));
        // Given an id to be told by (as a plan's step is): what its sub-agent tells is the mode of the run's own policy.
        r.ctx.call = Some("loop-run".into());
        let _l = r.begin();
        r.reached().await;
        r.let_go().await;
        assert_eq!(*heard.lock().expect("heard"), [Mode::AutoEdit]);
    }

    #[tokio::test]
    async fn a_loops_run_is_its_own_work_and_the_sessions_turn_stays_the_turn_at_work() {
        let mut r = rig(Mode::AutoEdit).await;
        let jobs = r.ctx.jobs.clone().expect("jobs");
        // The session's turn at 5 is at work.
        r.ctx.checkpoints.begin(5);
        jobs.begin_turn(5);
        let mine = r.dir.path().join("mine.txt");
        std::fs::write(&mine, "one").expect("w");
        let _l = r.begin();
        r.reached().await;
        r.let_go().await;
        assert!(r.made());
        // The run's sub-agent took nobody's place: Stop still reaches the session's turn, whose writes are its own.
        assert_eq!(jobs.current_turn(), Some(5));
        r.ctx.checkpoints.before_write(&mine, &ca_tools::Owner::Session(Some(5)));
        std::fs::write(&mine, "two").expect("w");
        assert_eq!(r.ctx.checkpoints.preview(0), vec![(mine.clone(), false)]);
        r.ctx.checkpoints.rewind(0);
        assert_eq!(std::fs::read_to_string(&mine).expect("r"), "one");
        assert!(r.made(), "a rewind of the session leaves the loop's edit");
        // The tool keeps a path as the workspace resolves it (/private/var on macOS, \\?\C: on Windows).
        let made = std::fs::canonicalize(r.dir.path()).expect("dir").join("made.txt");
        assert!(r.ctx.checkpoints.original(&made).is_some(), "still one of the changes");
    }

    #[tokio::test]
    async fn a_sub_agent_the_turn_calls_works_for_that_turn() {
        let mut r = rig(Mode::AutoEdit).await;
        let jobs = r.ctx.jobs.clone().expect("jobs");
        r.ctx.checkpoints.begin(5);
        jobs.begin_turn(5);
        // The model's task call, from the session's agent in its turn at 5.
        let mut caller = r.ctx.clone();
        caller.owner = ca_tools::Owner::Session(Some(5));
        let tool = ca_agent::task::TaskTool::new(r.crew.clone());
        let run =
            tokio::spawn(async move { tool.run(json!({"description": "tidy", "prompt": "Tidy."}), &caller).await });
        r.reached().await;
        r.let_go().await;
        assert!(!within(run).await.expect("ran").is_error);
        let made = std::fs::canonicalize(r.dir.path()).expect("dir").join("made.txt");
        assert_eq!(jobs.current_turn(), Some(5), "the sub-agent took no turn of its own");
        assert_eq!(r.ctx.checkpoints.preview(5), vec![(made.clone(), true)], "its edit is the turn's");
        r.ctx.checkpoints.rewind(5);
        assert!(!made.exists(), "rewinding the turn takes its sub-agent's edit back");
    }

    /// An "always" said in the session while a loop's run is at work: its next command runs, where it was refused.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_always_said_in_the_session_holds_at_once_in_a_run_at_work() {
        let touch = call("run_shell", r#"{"command": "touch ran.txt"}"#);
        for said in [false, true] {
            let mut r = rig_with(Mode::AutoEdit, touch.clone()).await;
            // The session's own policy: the crew's is a copy of it, taken before the run began.
            let session = r.crew.lock().expect("crew").as_ref().expect("crew").policy.clone();
            let _l = r.begin();
            r.reached().await;
            if said {
                session.remember("run_shell", Kind::Shell, "touch ran.txt");
            }
            r.let_go().await;
            assert_eq!(r.dir.path().join("ran.txt").exists(), said, "said always: {said}");
        }
    }

    #[tokio::test]
    async fn a_stopped_loop_takes_its_run_at_work_with_it() {
        let mut r = rig(Mode::AutoEdit).await;
        let l = r.begin();
        r.reached().await;
        drop(l);
        // Let go after the stop, a run still at work would edit and report before its crew is gone.
        r.let_go().await;
        assert!(!r.made(), "no edit after the stop");
        assert_eq!(r.told(), (0, 0), "no report after the stop");
    }

    /// Says yes to every question, or no with the reason, as the IDE's job asker does once the person answers; and
    /// keeps what it was asked about.
    struct Says {
        yes: bool,
        denied: Mutex<Option<tokio::sync::oneshot::Sender<String>>>,
        asked: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait::async_trait]
    impl ca_agent::Approver for Says {
        async fn ask(&self, q: &ca_agent::Question<'_>) -> Option<ca_agent::Answer> {
            self.asked.lock().expect("asked").push(q.subject.to_string());
            if self.yes {
                return Some(ca_agent::Answer::Yes);
            }
            if let Some(tx) = self.denied.lock().expect("denied").take() {
                let _ = tx.send(format!("You did not allow it: {}", q.subject));
            }
            // As the IDE's: the run ends at the question.
            std::future::pending::<()>().await;
            Some(ca_agent::Answer::No)
        }
    }

    #[tokio::test]
    async fn a_loops_run_asks_where_someone_can_answer_and_a_no_ends_that_run_as_failed() {
        for yes in [true, false] {
            let mut r = rig(Mode::Ask).await;
            let asked: Arc<Mutex<Vec<String>>> = Arc::default();
            let kept = asked.clone();
            let ran: Arc<Mutex<Vec<u32>>> = Arc::default();
            let told = ran.clone();
            r.asking = Some(Asking {
                ask: Arc::new(move |id| {
                    assert_eq!(id, 1, "asked as its loop");
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    let says = Says { yes, denied: Mutex::new(Some(tx)), asked: kept.clone() };
                    (Arc::new(says) as Arc<dyn ca_agent::Approver>, rx)
                }),
                ran: Arc::new(move |id| told.lock().expect("ran").push(id)),
            });
            let l = r.begin();
            r.reached().await;
            r.let_go().await;
            assert_eq!(*asked.lock().expect("asked"), ["made.txt"], "ask mode: the edit is asked about");
            assert_eq!(r.made(), yes, "the edit lands only when allowed");
            assert_eq!(l.last.load(Ordering::Relaxed), if yes { 1 } else { 2 }, "yes: {yes}");
            assert_eq!(*ran.lock().expect("ran"), [1], "the run's end is told, once it is counted");
            let reports = r.reports.lock().expect("reports");
            if yes {
                assert!(reports[0].contains("Done."), "{reports:?}");
            } else {
                assert!(reports[0].contains("The run ended:\nYou did not allow it: made.txt"), "{reports:?}");
                let notices = r.notices.lock().expect("notices");
                assert_eq!(notices[0], (true, "Loop 1 ran (1): You did not allow it: made.txt".to_string()));
            }
        }
    }
}
