//! A server run as a child process, speaking MCP as JSON lines on its stdin and stdout. Its stderr is kept (the
//! last lines) for when it fails. One task reads what it says (answers, progress for the call it names, its own
//! requests, which are answered), one writes what is sent to it, so neither waits on the other. On Unix it leads its
//! own process group, so what a wrapper (npx, uvx, sh -c) starts ends with it: when the transport is dropped or
//! closed, or by [`kill_all`] on a way out of the program that drops nothing. A call quiet for its whole wait is
//! followed by a ping: a server that answers neither (it no longer reads its stdin, or is stuck) is ended, so the
//! next call starts it again.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot, watch};

use crate::{
    Canceller, Hub, Incoming, McpError, Progress, Report, RpcError, Transport, classify, each, reply, token_id,
};

/// How to start the server: as `mcpServers` gives it (`command`, `args`, `env`, `cwd`).
#[derive(Debug, Clone, Default)]
pub struct StdioSpec {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    /// Variables added (`None` takes one away).
    pub env: Vec<(String, Option<String>)>,
    pub cwd: Option<PathBuf>,
}

/// How long a server quiet for a call's whole wait has to answer a ping (at most the call's wait itself).
const PING_WAIT: Duration = Duration::from_secs(10);

/// The first id of the pings sent to a quiet server: far above the calls' own, and below 2^53, so a server in
/// JavaScript gives it back whole.
const FIRST_PING: u64 = 1 << 40;

/// The servers this program started and has not ended yet, by their process ids (their groups' too): what
/// [`kill_all`] ends.
static STARTED: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn started() -> std::sync::MutexGuard<'static, Vec<u32>> {
    STARTED.lock().unwrap_or_else(|e| e.into_inner())
}

/// A server ended (and reaped, or about to be): no longer [`kill_all`]'s, so its id, once reused, is never signalled.
fn forget(pid: Option<u32>) {
    if let Some(pid) = pid {
        started().retain(|&p| p != pid);
    }
}

/// Ends every stdio server this program started and has not ended, with what each started: for a way out of the
/// program that drops nothing (`std::process::exit`), which would leave them running in their own process groups
/// (Unix). Elsewhere a server shares the program's console, and is ended with it as it was before.
pub fn kill_all() {
    for pid in started().drain(..) {
        kill_group(Some(pid));
    }
}

/// A call waiting: who hears its answer, and its progress.
type Waiting = Arc<Mutex<HashMap<u64, (oneshot::Sender<Result<Value, RpcError>>, mpsc::UnboundedSender<Report>)>>>;

pub struct StdioTransport {
    name: String,
    /// Lines for the writing task.
    out: mpsc::UnboundedSender<Vec<u8>>,
    waiting: Waiting,
    /// The server is gone (its stdout ended, or its stdin broke): nothing sent reaches it any more.
    ended: Arc<AtomicBool>,
    stderr: Arc<Mutex<VecDeque<String>>>,
    /// Becomes true when its stderr has ended (none: it has no stderr kept), so why it ended is read whole.
    stderr_done: Option<watch::Receiver<bool>>,
    /// The id of the next ping.
    pings: AtomicU64,
    hub: Arc<Hub>,
    /// The tasks that write to it, read from it and keep its stderr, the writer first: ended with the transport, so
    /// none holds its pipes open.
    tasks: Vec<tokio::task::JoinHandle<()>>,
    child: Option<tokio::process::Child>,
}

impl Drop for StdioTransport {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
        let pid = self.child.as_ref().and_then(tokio::process::Child::id);
        kill_group(pid);
        forget(pid);
    }
}

/// Ends the process group a server leads, everything it started with it (Unix). Called while the server is held
/// unreaped, or just after it was reaped, so its id is still its group's.
fn kill_group(pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(pid) = pid.and_then(|p| i32::try_from(p).ok()) {
        let _ = nix::sys::signal::killpg(nix::unistd::Pid::from_raw(pid), nix::sys::signal::Signal::SIGKILL);
    }
    #[cfg(not(unix))]
    let _ = pid;
}

/// Reads lines, each as text (bytes that are not UTF-8 replaced), until the stream ends or fails.
async fn each_line(reader: impl AsyncRead + Unpin, mut take: impl FnMut(String)) {
    let mut reader = BufReader::new(reader);
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line).await {
            Ok(0) | Err(_) => return,
            Ok(_) => take(String::from_utf8_lossy(&line).trim_end_matches(['\n', '\r']).to_string()),
        }
    }
}

/// The server is gone: said first, then every call waiting let go (its answer never comes). A call that begins
/// waiting after this sees it said.
fn end(ended: &AtomicBool, waiting: &Waiting) {
    ended.store(true, Ordering::SeqCst);
    if let Ok(mut m) = waiting.lock() {
        m.clear();
    }
}

/// A message as a line.
fn line(message: &Value) -> Vec<u8> {
    let mut l = serde_json::to_vec(message).unwrap_or_default();
    l.push(b'\n');
    l
}

impl StdioTransport {
    pub async fn start(spec: StdioSpec) -> Result<Self, McpError> {
        let mut cmd = tokio::process::Command::new(&spec.command);
        cmd.args(&spec.args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        // The person's key stays Code Arena's.
        cmd.env_remove("ARENA_API_KEY");
        for (k, v) in &spec.env {
            match v {
                Some(v) => cmd.env(k, v),
                None => cmd.env_remove(k),
            };
        }
        if let Some(d) = &spec.cwd {
            cmd.current_dir(d);
        }
        let mut child =
            cmd.spawn().map_err(|e| McpError::Spawn(spec.name.clone(), format!("{}: {e}", spec.command)))?;
        if let Some(pid) = child.id() {
            started().push(pid);
        }
        let stdin = child.stdin.take().ok_or_else(|| McpError::Spawn(spec.name.clone(), "no stdin".into()))?;
        let stdout = child.stdout.take().ok_or_else(|| McpError::Spawn(spec.name.clone(), "no stdout".into()))?;
        let stderr_pipe = child.stderr.take();
        let mut t = Self::over(&spec.name, stdout, stdin);
        if let Some(pipe) = stderr_pipe {
            let kept = t.stderr.clone();
            let (done, heard) = watch::channel(false);
            t.stderr_done = Some(heard);
            t.tasks.push(tokio::spawn(async move {
                each_line(pipe, move |line| {
                    if let Ok(mut k) = kept.lock() {
                        if k.len() >= 50 {
                            k.pop_front();
                        }
                        k.push_back(line);
                    }
                })
                .await;
                let _ = done.send(true);
            }));
        }
        t.child = Some(child);
        Ok(t)
    }

    /// JSON lines over any pair of streams (a child's stdout and stdin; a test's own).
    pub fn over(
        name: &str,
        reader: impl AsyncRead + Unpin + Send + 'static,
        mut writer: impl AsyncWrite + Unpin + Send + 'static,
    ) -> Self {
        let (out, mut lines_out) = mpsc::unbounded_channel::<Vec<u8>>();
        let waiting: Waiting = Arc::new(Mutex::new(HashMap::new()));
        let ended = Arc::new(AtomicBool::new(false));
        let (w, e) = (waiting.clone(), ended.clone());
        let writer = tokio::spawn(async move {
            while let Some(l) = lines_out.recv().await {
                if writer.write_all(&l).await.is_err() || writer.flush().await.is_err() {
                    // A pipe that broke: every call waiting hears the server is gone, and every one after it.
                    end(&e, &w);
                    break;
                }
            }
        });
        let hub = Arc::new(Hub::default());
        let (w, e, h, answers) = (waiting.clone(), ended.clone(), hub.clone(), out.clone());
        let reader = tokio::spawn(async move {
            // A line that is not JSON (a log line, bytes that are not UTF-8) is passed over; only the end of its
            // stdout ends the server.
            each_line(reader, |text| {
                let Ok(v) = serde_json::from_str::<Value>(&text) else { return };
                for msg in each(v) {
                    match classify(&msg) {
                        Incoming::Answer(id, answer) => {
                            if let Some((tx, _)) = w.lock().ok().and_then(|mut m| m.remove(&id)) {
                                let _ = tx.send(answer);
                            }
                        }
                        Incoming::Progress(token, report) => {
                            let Ok(m) = w.lock() else { continue };
                            match token.as_ref() {
                                // The call it names; a report that names none starts again every call's wait.
                                Some(t) => {
                                    if let Some((_, p)) = token_id(t).and_then(|id| m.get(&id)) {
                                        let _ = p.send(report);
                                    }
                                }
                                None => {
                                    for (_, p) in m.values() {
                                        let _ = p.send(report.clone());
                                    }
                                }
                            }
                        }
                        Incoming::Request(id, method) => {
                            let _ = answers.send(line(&reply(&id, &method)));
                        }
                        Incoming::ToolsChanged => h.tools_changed(),
                        Incoming::Other => {}
                    }
                }
            })
            .await;
            // The server ended: every call still waiting hears it, and every one after it.
            end(&e, &w);
        });
        Self {
            name: name.to_string(),
            out,
            waiting,
            ended,
            stderr: Arc::new(Mutex::new(VecDeque::new())),
            stderr_done: None,
            pings: AtomicU64::new(FIRST_PING),
            hub,
            tasks: vec![writer, reader],
            child: None,
        }
    }

    /// Queues a message for the server: false when it is gone (nothing sent reaches it any more).
    fn write(&self, message: &Value) -> bool {
        !self.ended.load(Ordering::SeqCst) && self.out.send(line(message)).is_ok()
    }

    /// Waits a moment for its stderr to end, as it does when it ends: its last words are then read whole, not as far
    /// as the task keeping them had got.
    async fn stderr_heard(&self) {
        if let Some(mut done) = self.stderr_done.clone() {
            let _ = tokio::time::timeout(Duration::from_millis(500), done.wait_for(|d| *d)).await;
        }
    }

    /// Whether it answers a ping within `within`: an error is an answer too.
    async fn answers_ping(&self, within: Duration) -> bool {
        let id = self.pings.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        let (ptx, _reports) = mpsc::unbounded_channel();
        if let Ok(mut m) = self.waiting.lock() {
            m.insert(id, (tx, ptx));
        }
        let ping = serde_json::json!({"jsonrpc": "2.0", "id": id, "method": "ping"});
        let answered = self.write(&ping) && matches!(tokio::time::timeout(within, rx).await, Ok(Ok(_)));
        if let Ok(mut m) = self.waiting.lock() {
            m.remove(&id);
        }
        answered
    }

    /// Ends a server that no longer answers: every call waiting lets go, nothing more is sent, and the server ends,
    /// with what it started where it leads a process group (Unix).
    fn stop(&mut self) {
        end(&self.ended, &self.waiting);
        kill_group(self.child.as_ref().and_then(tokio::process::Child::id));
        if let Some(child) = self.child.as_mut() {
            let _ = child.start_kill();
        }
    }

    /// The last lines of its stderr, for why it ended.
    fn said(&self) -> Option<String> {
        let tail: Vec<String> =
            self.stderr.lock().map(|k| k.iter().rev().take(5).rev().cloned().collect()).unwrap_or_default();
        (!tail.is_empty()).then(|| tail.join(" / "))
    }

    /// It had ended before a request was written: the request never reached it.
    fn ended(&self) -> McpError {
        match self.said() {
            Some(said) => McpError::Ended(format!("{} ({said})", self.name)),
            None => McpError::Ended(self.name.clone()),
        }
    }

    /// It ended after a request was written to it: the request may have done its work.
    fn lost(&self) -> McpError {
        let why = match self.said() {
            Some(said) => format!("the server ended ({said})"),
            None => "the server ended".into(),
        };
        McpError::Lost { url: self.name.clone(), why, in_call: true }
    }
}

#[async_trait::async_trait]
impl Transport for StdioTransport {
    async fn request(
        &mut self,
        id: u64,
        message: &Value,
        idle: Duration,
        progress: Progress<'_>,
    ) -> Result<Value, McpError> {
        let (tx, mut rx) = oneshot::channel();
        let (ptx, mut prx) = mpsc::unbounded_channel();
        if let Ok(mut m) = self.waiting.lock() {
            m.insert(id, (tx, ptx));
        }
        // Checked once waiting: a server that ended before is said now (the call never reached it), one that ends
        // after lets this call go (it may have done its work).
        if !self.write(message) {
            if let Ok(mut m) = self.waiting.lock() {
                m.remove(&id);
            }
            self.stderr_heard().await;
            return Err(self.ended());
        }
        loop {
            // Progress first: a report sent before the answer is taken before it.
            tokio::select! {
                biased;
                Some(r) = prx.recv() => progress(&r),
                answer = &mut rx => {
                    return match answer {
                        Ok(a) => a.map_err(|error| McpError::Rpc { url: self.name.clone(), error: Box::new(error) }),
                        Err(_) => {
                            self.stderr_heard().await;
                            Err(self.lost())
                        }
                    };
                }
                _ = tokio::time::sleep(idle) => {
                    if let Ok(mut m) = self.waiting.lock() {
                        m.remove(&id);
                    }
                    if self.answers_ping(idle.min(PING_WAIT)).await {
                        return Err(McpError::Timeout(idle.as_secs()));
                    }
                    // Quiet for the call's whole wait and deaf to a ping: it no longer reads what is sent to it, or
                    // is stuck. It is ended, so the next call starts it again; this one is not sent again.
                    self.stop();
                    return Err(McpError::Stuck { url: self.name.clone(), secs: idle.as_secs(), in_call: true });
                }
            }
        }
    }

    async fn notify(&mut self, message: &Value) -> Result<(), McpError> {
        if self.write(message) {
            return Ok(());
        }
        self.stderr_heard().await;
        Err(self.ended())
    }

    fn describe(&self) -> String {
        self.name.clone()
    }

    fn canceller(&self) -> Canceller {
        let (waiting, out) = (self.waiting.clone(), self.out.clone());
        Arc::new(move |id, msg| {
            // Its answer, if one still comes, is heard by nobody.
            if let Ok(mut m) = waiting.lock() {
                m.remove(&id);
            }
            let _ = out.send(line(&msg));
        })
    }

    fn hub(&self) -> Arc<Hub> {
        self.hub.clone()
    }

    fn gone(&self) -> bool {
        self.ended.load(Ordering::SeqCst)
    }

    /// Closes its stdin, as the protocol asks, and gives it a moment to end by itself; then ends what is left of it
    /// and of what it started. Cut short, the transport's drop ends them all the same (the server is still held).
    async fn close(&mut self) {
        if let Some(writer) = self.tasks.first() {
            writer.abort();
        }
        let Some(child) = self.child.as_mut() else { return };
        let pid = child.id();
        let _ = tokio::time::timeout(Duration::from_secs(1), child.wait()).await;
        kill_group(pid);
        forget(pid);
    }
}

#[cfg(test)]
mod tests;
