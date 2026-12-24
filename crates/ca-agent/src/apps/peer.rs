//! An app run as a child process and spoken to in JSON lines on its stdin and stdout: JSON-RPC (the Agent Client
//! Protocol, Codex's app-server) or plain lines (Claude Code's stream-json). One task reads what it says, one writes
//! what is sent, one keeps the last lines of its stderr. Its answers go to the request that waits for each; its own
//! requests and notifications (or, in plain lines, every line) are taken in order with [`Peer::next`], so that an ask
//! is answered by the person, never here. It leads its own process group (Unix) or is put in a Job Object (Windows),
//! and is ended whole, with what it started, when the peer is dropped or closed (also after it ended by itself), and
//! by [`kill_all`] on a way out of the program that drops nothing. Its end is heard when it comes, even while a
//! child of its still holds its output open.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot, watch};

use super::AppError;

/// The longest line read, in bytes: an app that says more at once is broken, and is ended (a line passed over could
/// have been an ask or an answer, which the turn would wait for). Never held whole past it.
const LONGEST_LINE: usize = if cfg!(test) { 1024 * 1024 } else { 32 * 1024 * 1024 };
/// The most it may have said that was not taken yet, in bytes: an app that never stops talking while nobody listens
/// (the person is asked something) is ended there, and is never held whole in memory.
const MOST_WAITING: usize = if cfg!(test) { 4 * 1024 * 1024 } else { 64 * 1024 * 1024 };
/// The most a sub-agent's program may say in one task, in bytes, also what no protocol takes and what is kept of its
/// calls and never shown.
pub(crate) const MOST_IN_A_TASK: usize = if cfg!(test) { 8 * 1024 * 1024 } else { 64 * 1024 * 1024 };
/// How long the end of an app and of all it started is waited for at most, once it was ended.
const END_WAIT: Duration = Duration::from_secs(3);
/// Once the app has ended, how long what it said before is still waited for (a child of its may hold its output
/// open, so that its end never comes).
const EXIT_GRACE: Duration = Duration::from_secs(1);

/// The apps this program started and has not ended, by their process ids (their groups'): what [`kill_all`] ends.
static STARTED: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn started() -> std::sync::MutexGuard<'static, Vec<u32>> {
    STARTED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Ends every app this program started and has not ended, with what each started: for a way out of the program
/// that drops nothing (`std::process::exit` on a hang-up, a TERM), which would leave them running in their own
/// process groups (Unix). On Windows the system closes each one's Job Object as the program ends, which ends them.
pub fn kill_all() {
    for pid in started().drain(..) {
        #[cfg(unix)]
        ca_pty::contain::kill_group(pid);
        let _ = pid;
    }
    // A sub-agent's program may have started some that left its group.
    #[cfg(unix)]
    if NUMBER.load(Ordering::SeqCst) > 0 {
        let mark = format!("{MARK}={}.", *PROCESS);
        for _ in 0..20 {
            let left = ca_pty::contain::started_with(&mark);
            if left.is_empty() {
                break;
            }
            left.into_iter().for_each(ca_pty::contain::kill_one);
        }
    }
}

/// The variable a sub-agent's program is started with, and with it all it starts, by which they are found and ended
/// also where they left its process group (Linux).
pub(crate) const MARK: &str = "OUTSIDE_RUN";
static PROCESS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos());
    format!("{}-{:x}", std::process::id(), now.unwrap_or(0))
});
static NUMBER: AtomicUsize = AtomicUsize::new(0);

/// A value of [`MARK`] that no other start has. Each part ends with a point, so that none begins with another.
pub(crate) fn new_mark() -> String {
    format!("{}.{}.", *PROCESS, NUMBER.fetch_add(1, Ordering::SeqCst))
}

/// How many lines of its stderr are kept, and how much of each.
const STDERR_LINES: usize = 50;
const STDERR_LINE: usize = 8 * 1024;

/// How the app speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wire {
    /// JSON-RPC 2.0, one message a line; `header`: each carries `"jsonrpc": "2.0"` (Codex's app-server leaves it out).
    JsonRpc { header: bool },
    /// A JSON value a line, of the app's own shapes.
    Lines,
}

/// What the app said, other than an answer to a request of ours.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    /// It asks something of us: answered with [`Peer::respond`] or [`Peer::respond_error`].
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Notice {
        method: String,
        params: Value,
    },
    /// A line, in plain lines.
    Line(Value),
    /// A line that is not JSON, or JSON that is no message: passed over by the protocols, kept for what it says.
    Unreadable(String),
}

type Waiting = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, Value>>>>>;

pub struct Peer {
    name: String,
    wire: Wire,
    out: Option<mpsc::UnboundedSender<Vec<u8>>>,
    waiting: Waiting,
    incoming: mpsc::UnboundedReceiver<(usize, Incoming)>,
    /// How many bytes of what it said wait to be taken.
    untaken: Arc<AtomicUsize>,
    next_id: u64,
    ended: Arc<AtomicBool>,
    stderr: Arc<Mutex<VecDeque<String>>>,
    stderr_done: Option<watch::Receiver<bool>>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    /// Its process (none: over streams, or ended already): its group is ended by this id, once, here or as it ends
    /// by itself (with what it left running), and the id is not kept after, so that one reused is never signalled.
    pid: Arc<Mutex<Option<u32>>>,
    /// The id its group had, only ever asked whether anything of it still runs, never signalled by.
    #[cfg(unix)]
    group: Option<u32>,
    /// Becomes true when nothing holds its output any more, or it is no longer read.
    heard: watch::Receiver<bool>,
    /// Becomes true when the process has ended.
    exited: Option<watch::Receiver<bool>>,
    /// Tells the task that waits for the process to end it.
    end_it: Option<Arc<tokio::sync::Notify>>,
    /// It ended, and what it said before was waited for: nothing more comes.
    past_end: bool,
    /// The variable all it starts has, where it is a sub-agent's ([`MARK`]).
    mark: Option<String>,
    /// Told that something of it still runs though it was ended.
    left: Arc<AtomicBool>,
    #[cfg(windows)]
    job: Option<ca_pty::contain::Job>,
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.kill();
        for t in &self.tasks {
            t.abort();
        }
    }
}

/// What a line is, in JSON-RPC: an answer (to the request it names), or what the app says of its own.
enum Classed {
    Answer(u64, Result<Value, Value>),
    Said(Incoming),
}

fn classify(v: Value) -> Classed {
    let method = v.get("method").and_then(Value::as_str).map(str::to_string);
    match (v.get("id"), method) {
        (Some(id), Some(method)) if !id.is_null() => Classed::Said(Incoming::Request {
            id: id.clone(),
            method,
            params: v.get("params").cloned().unwrap_or(Value::Null),
        }),
        (None, Some(method)) => {
            Classed::Said(Incoming::Notice { method, params: v.get("params").cloned().unwrap_or(Value::Null) })
        }
        (Some(id), None) => match (id.as_u64(), v.get("result"), v.get("error")) {
            (Some(n), Some(r), _) => Classed::Answer(n, Ok(r.clone())),
            (Some(n), None, Some(e)) => Classed::Answer(n, Err(e.clone())),
            _ => Classed::Said(Incoming::Unreadable(v.to_string())),
        },
        _ => Classed::Said(Incoming::Unreadable(v.to_string())),
    }
}

impl Peer {
    /// Starts the app of `launch` in `cwd` with only the variables it holds (the caller scrubbed them), in its sandbox
    /// where it has one.
    pub fn launch(
        name: &str,
        launch: &super::Launch,
        args: &[String],
        cwd: &Path,
        wire: Wire,
    ) -> Result<Peer, AppError> {
        let (program, args) = launch.command(args, cwd);
        let peer = Peer::start_as(name, &program, &args, cwd, &launch.env, wire, launch.held.as_ref(), &launch.left)?;
        if let (Some(pid), Ok(mut g)) = (peer.pid(), launch.groups.lock()) {
            g.push(pid);
        }
        Ok(peer)
    }

    /// Starts `program` in `cwd` with only the variables `env` holds.
    pub fn start(
        name: &str,
        program: &Path,
        args: &[String],
        cwd: &Path,
        env: &[(String, String)],
        wire: Wire,
    ) -> Result<Peer, AppError> {
        Peer::start_as(name, program, args, cwd, env, wire, None, &Arc::default())
    }

    #[allow(clippy::too_many_arguments)]
    fn start_as(
        name: &str,
        program: &Path,
        args: &[String],
        cwd: &Path,
        env: &[(String, String)],
        wire: Wire,
        held: Option<&super::Held>,
        left: &Arc<AtomicBool>,
    ) -> Result<Peer, AppError> {
        let mut cmd = tokio::process::Command::new(program);
        cmd.args(args)
            .current_dir(cwd)
            .env_clear()
            .envs(env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        let mut child = spawn(&mut cmd)
            .map_err(|e| AppError::Ended(format!("{name} could not start ({}): {e}", program.display())))?;
        let pid = child.id();
        if let Some(pid) = pid {
            started().push(pid);
        }
        #[cfg(windows)]
        let job = child.id().and_then(|pid| {
            let job = ca_pty::contain::Job::kill_on_close().ok()?;
            job.assign(pid).ok()?;
            Some(job)
        });
        // What could not be ended whole is not started for a sub-agent (the child is ended as it is dropped).
        #[cfg(windows)]
        if held.is_some() && job.is_none() {
            return Err(AppError::Ended(format!("{name} could not be held so that all it starts ends with it")));
        }
        let broken = || AppError::Ended(format!("{name} gave no pipes"));
        let stdin = child.stdin.take().ok_or_else(broken)?;
        let stdout = child.stdout.take().ok_or_else(broken)?;
        let stderr = child.stderr.take();
        let mut p = Peer::over_at_most(name, stdout, stdin, wire, held.map(|h| h.most));
        p.mark = held.map(|h| h.mark.clone());
        p.left = left.clone();
        if let Some(pipe) = stderr {
            let kept = p.stderr.clone();
            let (done, heard) = watch::channel(false);
            p.stderr_done = Some(heard);
            p.tasks.push(tokio::spawn(async move {
                each_line(pipe, true, |mut line| {
                    line.truncate(STDERR_LINE);
                    if let Ok(mut k) = kept.lock() {
                        if k.len() >= STDERR_LINES {
                            k.pop_front();
                        }
                        k.push_back(String::from_utf8_lossy(&line).trim_end().to_string());
                    }
                    true
                })
                .await;
                let _ = done.send(true);
            }));
        }
        // Its end, heard when it comes: the turn does not wait for the end of its output, which a child of its may
        // hold open. A request still waiting is let go once what it said before has been read.
        let (gone, exited) = watch::channel(false);
        let end_it = Arc::new(tokio::sync::Notify::new());
        *p.pid.lock().unwrap_or_else(|e| e.into_inner()) = pid;
        #[cfg(unix)]
        {
            p.group = pid;
        }
        let (told, ended, waiting, held) = (end_it.clone(), p.ended.clone(), p.waiting.clone(), p.pid.clone());
        p.tasks.push(tokio::spawn(async move {
            tokio::select! {
                _ = child.wait() => {}
                _ = told.notified() => {
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                }
            }
            end_group(&held);
            ended.store(true, Ordering::SeqCst);
            let _ = gone.send(true);
            tokio::time::sleep(EXIT_GRACE).await;
            if let Ok(mut m) = waiting.lock() {
                m.clear();
            }
        }));
        p.exited = Some(exited);
        p.end_it = Some(end_it);
        #[cfg(windows)]
        {
            p.job = job;
        }
        Ok(p)
    }

    /// Over any pair of streams (a child's stdout and stdin; a test's own).
    pub fn over(
        name: &str,
        reader: impl AsyncRead + Unpin + Send + 'static,
        writer: impl AsyncWrite + Unpin + Send + 'static,
        wire: Wire,
    ) -> Peer {
        Peer::over_at_most(name, reader, writer, wire, None)
    }

    /// The same, for an app that may say `most` bytes in all: past them it is no longer heard.
    fn over_at_most(
        name: &str,
        reader: impl AsyncRead + Unpin + Send + 'static,
        mut writer: impl AsyncWrite + Unpin + Send + 'static,
        wire: Wire,
        most: Option<usize>,
    ) -> Peer {
        let (out, mut lines_out) = mpsc::unbounded_channel::<Vec<u8>>();
        let (tell, incoming) = mpsc::unbounded_channel();
        let waiting: Waiting = Arc::new(Mutex::new(HashMap::new()));
        let ended = Arc::new(AtomicBool::new(false));
        let stderr: Arc<Mutex<VecDeque<String>>> = Arc::default();
        let e = ended.clone();
        let writer = tokio::spawn(async move {
            while let Some(l) = lines_out.recv().await {
                if writer.write_all(&l).await.is_err() || writer.flush().await.is_err() {
                    e.store(true, Ordering::SeqCst);
                    break;
                }
            }
            // Every sender gone: its stdin is closed, which tells an app reading lines that nothing more comes.
            let _ = writer.shutdown().await;
        });
        let (w, e, kept) = (waiting.clone(), ended.clone(), stderr.clone());
        let untaken = Arc::new(AtomicUsize::new(0));
        let count = untaken.clone();
        let (done, heard) = watch::channel(false);
        let reader = tokio::spawn(async move {
            let mut all = 0usize;
            let end = each_line(reader, false, |bytes| {
                all += bytes.len();
                if most.is_some_and(|m| all > m) {
                    return false;
                }
                let text = String::from_utf8_lossy(&bytes);
                let text = text.trim_end_matches(['\n', '\r']);
                if text.trim().is_empty() {
                    return true;
                }
                let said = match serde_json::from_str::<Value>(text) {
                    Err(_) => Incoming::Unreadable(text.to_string()),
                    Ok(v) if wire == Wire::Lines => Incoming::Line(v),
                    Ok(v) => match classify(v) {
                        Classed::Answer(id, answer) => {
                            if let Some(tx) = w.lock().ok().and_then(|mut m| m.remove(&id)) {
                                let _ = tx.send(answer);
                            }
                            return true;
                        }
                        Classed::Said(i) => i,
                    },
                };
                let size = bytes.len();
                let before = count.fetch_add(size, Ordering::SeqCst);
                tell.send((size, said)).is_ok() && before + size <= MOST_WAITING
            })
            .await;
            if end == LinesEnd::TooLong
                && let Ok(mut k) = kept.lock()
            {
                k.push_back(format!("it said a line longer than {} MiB, and was ended", LONGEST_LINE >> 20));
            }
            if end == LinesEnd::TooMany
                && let Ok(mut k) = kept.lock()
            {
                k.push_back(match most.filter(|m| all > *m) {
                    Some(m) => format!("it said more than {} MiB in one task, and was ended", m >> 20),
                    None => {
                        format!("it said more than {} MiB that nobody had read yet, and was ended", MOST_WAITING >> 20)
                    }
                });
            }
            e.store(true, Ordering::SeqCst);
            // Every request still waiting hears it ended.
            if let Ok(mut m) = w.lock() {
                m.clear();
            }
            let _ = done.send(true);
        });
        Peer {
            name: name.to_string(),
            wire,
            out: Some(out),
            waiting,
            incoming,
            untaken,
            next_id: 1,
            ended,
            stderr,
            stderr_done: None,
            tasks: vec![writer, reader],
            pid: Arc::default(),
            #[cfg(unix)]
            group: None,
            heard,
            exited: None,
            end_it: None,
            past_end: false,
            mark: None,
            left: Arc::default(),
            #[cfg(windows)]
            job: None,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    fn write(&self, v: &Value) -> Result<(), AppError> {
        let mut l = serde_json::to_vec(v).unwrap_or_default();
        l.push(b'\n');
        match &self.out {
            Some(out) if !self.ended.load(Ordering::SeqCst) && out.send(l).is_ok() => Ok(()),
            _ => Err(self.gone_error()),
        }
    }

    fn header(&self, mut v: Value) -> Value {
        if self.wire == (Wire::JsonRpc { header: true }) {
            v["jsonrpc"] = json!("2.0");
        }
        v
    }

    /// Sends a request; its answer comes to what this gives (an error: the app's `error` object).
    pub fn request(
        &mut self,
        method: &str,
        params: Value,
    ) -> Result<oneshot::Receiver<Result<Value, Value>>, AppError> {
        let id = self.next_id;
        self.next_id += 1;
        let (tx, rx) = oneshot::channel();
        if let Ok(mut m) = self.waiting.lock() {
            m.insert(id, tx);
        }
        let msg = self.header(json!({"id": id, "method": method, "params": params}));
        self.write(&msg)?;
        Ok(rx)
    }

    /// Sends a request and waits `wait` at most for its answer (what the app says meanwhile stays to be taken): the
    /// app's result, or its error object.
    pub async fn call_answer(
        &mut self,
        method: &str,
        params: Value,
        wait: Duration,
    ) -> Result<Result<Value, Value>, AppError> {
        let rx = self.request(method, params)?;
        match tokio::time::timeout(wait, rx).await {
            Err(_) => Err(AppError::Ended(format!("{} did not answer {method} in {} s", self.name, wait.as_secs()))),
            Ok(Err(_)) => Err(self.gone_error_heard().await),
            Ok(Ok(answer)) => Ok(answer),
        }
    }

    /// As [`Peer::call_answer`], an error answer said in the app's words.
    pub async fn call(&mut self, method: &str, params: Value, wait: Duration) -> Result<Value, AppError> {
        match self.call_answer(method, params, wait).await? {
            Ok(v) => Ok(v),
            Err(e) => Err(AppError::Refused(format!("{} refused {method}: {}", self.name, error_words(&e)))),
        }
    }

    /// Passes over all it has said and was not yet taken (a session's past, replayed as it is taken up).
    pub fn drain(&mut self) {
        while let Ok(said) = self.incoming.try_recv() {
            self.taken(Some(said));
        }
    }

    pub fn notify(&self, method: &str, params: Value) -> Result<(), AppError> {
        self.write(&self.header(json!({"method": method, "params": params})))
    }

    pub fn respond(&self, id: &Value, result: Value) -> Result<(), AppError> {
        self.write(&self.header(json!({"id": id, "result": result})))
    }

    pub fn respond_error(&self, id: &Value, code: i64, message: &str) -> Result<(), AppError> {
        self.write(&self.header(json!({"id": id, "error": {"code": code, "message": message}})))
    }

    /// A line of the app's own shape (plain lines).
    pub fn send(&self, v: &Value) -> Result<(), AppError> {
        self.write(v)
    }

    /// Closes its stdin: nothing more is sent.
    pub fn close_input(&mut self) {
        self.out = None;
    }

    /// What it says next; `None` once it has ended and all it said was taken (what it said before its process
    /// ended is waited for a moment at most, since a child of its may hold its output open).
    pub async fn next(&mut self) -> Option<Incoming> {
        let said = self.said_next().await;
        self.taken(said)
    }

    fn taken(&self, said: Option<(usize, Incoming)>) -> Option<Incoming> {
        said.map(|(size, said)| {
            self.untaken.fetch_sub(size, Ordering::SeqCst);
            said
        })
    }

    async fn said_next(&mut self) -> Option<(usize, Incoming)> {
        if self.past_end {
            return self.incoming.try_recv().ok();
        }
        let Some(mut exited) = self.exited.clone() else { return self.incoming.recv().await };
        tokio::select! {
            biased;
            said = self.incoming.recv() => said,
            () = async { drop(exited.wait_for(|e| *e).await) } => match tokio::time::timeout(EXIT_GRACE, self.incoming.recv()).await {
                Ok(said) => said,
                Err(_) => {
                    self.past_end = true;
                    None
                }
            },
        }
    }

    /// Whether it has ended (its stdout closed, or its stdin broke).
    pub fn gone(&self) -> bool {
        self.ended.load(Ordering::SeqCst)
    }

    /// The last lines of its stderr.
    pub fn said(&self) -> Option<String> {
        let tail: Vec<String> = self
            .stderr
            .lock()
            .map(|k| {
                let l: Vec<String> = k.iter().filter(|l| !l.trim().is_empty()).cloned().collect();
                l[l.len().saturating_sub(5)..].to_vec()
            })
            .unwrap_or_default();
        (!tail.is_empty()).then(|| tail.join(" / "))
    }

    fn gone_error(&self) -> AppError {
        match self.said() {
            Some(s) => AppError::Ended(format!("{} ended ({s})", self.name)),
            None => AppError::Ended(format!("{} ended", self.name)),
        }
    }

    /// It ended: said with its stderr's last lines, once they have been read whole.
    pub async fn gone_error_heard(&self) -> AppError {
        if let Some(mut done) = self.stderr_done.clone() {
            let _ = tokio::time::timeout(Duration::from_millis(500), done.wait_for(|d| *d)).await;
        }
        self.gone_error()
    }

    /// Ends it, with what it started: its group, by the id it was started with, also when it already ended by
    /// itself (what it left running in the background is ended with it). Once.
    pub fn kill(&mut self) {
        end_group(&self.pid);
        #[cfg(windows)]
        if let Some(job) = &self.job {
            job.kill();
        }
        if let Some(end) = &self.end_it {
            end.notify_one();
        }
    }

    /// Ends it, with what it started, and comes back once nothing of it runs any more ([`END_WAIT`] at most for each
    /// thing waited for): what it wrote may be read then. What left its process group while no sandbox holds it is
    /// not known here, unless it still holds the app's output open.
    pub async fn end(&mut self) {
        // Where a process does not say what it was started with, those below it are looked up while it still runs.
        #[cfg(unix)]
        let below = match self.pid().filter(|_| self.mark.is_some() && !cfg!(target_os = "linux")) {
            Some(pid) => {
                tokio::task::spawn_blocking(move || ca_pty::contain::descendants(pid)).await.unwrap_or_default()
            }
            None => vec![],
        };
        self.kill();
        #[cfg(unix)]
        below.into_iter().for_each(ca_pty::contain::kill_one);
        #[cfg(windows)]
        if let Some(job) = &self.job {
            let until = tokio::time::Instant::now() + END_WAIT;
            while job.running() != Some(0) {
                if tokio::time::Instant::now() > until {
                    self.left.store(true, Ordering::SeqCst);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        if let Some(mark) = &self.mark
            && !marked_ended(mark).await
        {
            self.left.store(true, Ordering::SeqCst);
        }
        if let Some(mut exited) = self.exited.clone() {
            let _ = tokio::time::timeout(END_WAIT, exited.wait_for(|e| *e)).await;
        }
        // Over streams alone there is no process whose end closes them.
        if self.exited.is_some() {
            let _ = tokio::time::timeout(END_WAIT, self.heard.wait_for(|h| *h)).await;
        }
        #[cfg(unix)]
        if let Some(group) = self.group {
            groups_ended(&[group]).await;
        }
    }

    /// Closes its stdin and gives it `wait` to end by itself; then ends it, with what it started.
    pub async fn close(&mut self, wait: Duration) {
        self.close_input();
        if let Some(mut exited) = self.exited.clone() {
            let _ = tokio::time::timeout(wait, exited.wait_for(|e| *e)).await;
        }
        self.end().await;
    }

    /// Where it runs (none: over streams, or ended here).
    pub fn pid(&self) -> Option<u32> {
        *self.pid.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Ends every process that was started with `mark`, and those they start meanwhile: whether none runs any more, within
/// [`END_WAIT`]. True where the system does not say it (all but Linux).
pub(crate) async fn marked_ended(mark: &str) -> bool {
    #[cfg(target_os = "linux")]
    {
        let until = tokio::time::Instant::now() + END_WAIT;
        loop {
            let mark = mark.to_string();
            let left = tokio::task::spawn_blocking(move || {
                let left = ca_pty::contain::started_with(&mark);
                left.iter().copied().for_each(ca_pty::contain::kill_one);
                left.len()
            });
            if left.await.is_ok_and(|n| n == 0) {
                return true;
            }
            if tokio::time::Instant::now() > until {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = mark;
        true
    }
}

/// Waits until nothing of these process groups runs, [`END_WAIT`] at most: whether nothing does. They were ended
/// before; nothing is signalled here.
pub(crate) async fn groups_ended(groups: &[u32]) -> bool {
    #[cfg(unix)]
    {
        let gone = async {
            while groups.iter().any(|g| ca_pty::contain::group_runs(*g)) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(END_WAIT, gone).await.is_ok()
    }
    #[cfg(not(unix))]
    {
        let _ = groups;
        true
    }
}

/// Ends the process group of `pid` (Unix) and forgets its id, once: whoever comes first, the peer or the task that
/// heard the app end.
fn end_group(pid: &Mutex<Option<u32>>) {
    let Some(pid) = pid.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    #[cfg(unix)]
    ca_pty::contain::kill_group(pid);
    started().retain(|&p| p != pid);
}

/// Starts `cmd`, again a few times while the system says its program is being written ("text file busy": a
/// program just installed or updated, whose file another process forked at that moment still holds).
fn spawn(cmd: &mut tokio::process::Command) -> std::io::Result<tokio::process::Child> {
    let mut tries = 0;
    loop {
        match cmd.spawn() {
            Err(e) if e.raw_os_error() == Some(26) && cfg!(unix) && tries < 20 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(25));
            }
            r => return r,
        }
    }
}

/// An error object's words: its message, else the whole of it.
pub fn error_words(e: &Value) -> String {
    let m = e.get("message").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| e.to_string());
    m.chars().take(500).collect()
}

/// How a stream of lines ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinesEnd {
    Closed,
    /// A line ran past [`LONGEST_LINE`].
    TooLong,
    /// What takes the lines wants no more.
    TooMany,
}

/// Reads lines until the stream ends or fails, never holding more than [`LONGEST_LINE`] of one: a longer line ends
/// the reading, or with `skip_long` is passed over (its stderr's, which is only kept to be said). `take` says whether
/// to read on.
async fn each_line(reader: impl AsyncRead + Unpin, skip_long: bool, mut take: impl FnMut(Vec<u8>) -> bool) -> LinesEnd {
    let mut reader = BufReader::new(reader);
    let mut line = Vec::new();
    let mut skipping = false;
    loop {
        let buf = match reader.fill_buf().await {
            Ok(b) => b,
            Err(_) => return LinesEnd::Closed,
        };
        if buf.is_empty() {
            if !line.is_empty() && !skipping {
                take(std::mem::take(&mut line));
            }
            return LinesEnd::Closed;
        }
        let (n, ends) = match buf.iter().position(|&b| b == b'\n') {
            Some(i) => (i + 1, true),
            None => (buf.len(), false),
        };
        if !skipping {
            if line.len() + n > LONGEST_LINE {
                if !skip_long {
                    return LinesEnd::TooLong;
                }
                skipping = true;
                line.clear();
            } else {
                line.extend_from_slice(&buf[..n]);
            }
        }
        reader.consume(n);
        if ends {
            if !skipping && !take(std::mem::take(&mut line)) {
                return LinesEnd::TooMany;
            }
            skipping = false;
            line.clear();
        }
    }
}

/// Runs `program args` with `env` and no stdin, `wait` at most: its exit code (none: it was killed or did not end
/// in time) and the first `cap` bytes of its stdout. For the probe's `--version` and status questions.
pub async fn run_briefly(
    program: &Path,
    args: &[&str],
    env: &[(String, String)],
    wait: Duration,
    cap: usize,
) -> Option<(Option<i32>, String)> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = spawn(&mut cmd).ok()?;
    let _whole = Brief::of(child.id());
    let mut stdout = child.stdout.take()?;
    let run = async {
        let mut kept = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            use tokio::io::AsyncReadExt;
            match stdout.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) if kept.len() < cap => kept.extend_from_slice(&buf[..n.min(cap - kept.len())]),
                Ok(_) => {}
            }
        }
        let code = child.wait().await.ok().and_then(|s| s.code());
        (code, String::from_utf8_lossy(&kept).into_owned())
    };
    let r = tokio::time::timeout(wait, run).await.ok();
    Some(r.unwrap_or((None, String::new())))
}

/// What [`run_briefly`] started, ended with it whole, also when its asking is dropped.
struct Brief {
    #[cfg(unix)]
    pid: Option<u32>,
    #[cfg(windows)]
    _job: Option<ca_pty::contain::Job>,
}

impl Brief {
    fn of(pid: Option<u32>) -> Brief {
        #[cfg(windows)]
        let _job = pid.and_then(|pid| {
            let job = ca_pty::contain::Job::kill_on_close().ok()?;
            job.assign(pid).ok()?;
            Some(job)
        });
        Brief {
            #[cfg(unix)]
            pid,
            #[cfg(windows)]
            _job,
        }
    }
}

#[cfg(unix)]
impl Drop for Brief {
    fn drop(&mut self) {
        if let Some(pid) = self.pid {
            ca_pty::contain::kill_group(pid);
        }
    }
}

#[cfg(test)]
mod tests;
