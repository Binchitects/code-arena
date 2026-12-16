//! An app run as a child process and spoken to in JSON lines on its stdin and stdout: JSON-RPC (the Agent Client
//! Protocol, Codex's app-server) or plain lines (Claude Code's stream-json). One task reads what it says, one writes
//! what is sent, one keeps the last lines of its stderr. Its answers go to the request that waits for each; its own
//! requests and notifications (or, in plain lines, every line) are taken in order with [`Peer::next`], so that an ask
//! is answered by the person, never here. It leads its own process group (Unix) or is put in a Job Object (Windows),
//! and is ended whole, with what it started, when the peer is dropped.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot, watch};

use super::AppError;

/// The longest line read whole, in bytes: past it the line is passed over (an app that says more at once is broken).
const LONGEST_LINE: usize = 32 * 1024 * 1024;
/// How many lines of its stderr are kept.
const STDERR_LINES: usize = 50;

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
    incoming: mpsc::UnboundedReceiver<Incoming>,
    next_id: u64,
    ended: Arc<AtomicBool>,
    stderr: Arc<Mutex<VecDeque<String>>>,
    stderr_done: Option<watch::Receiver<bool>>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    child: Option<tokio::process::Child>,
    #[cfg(windows)]
    job: Option<ca_pty::contain::Job>,
}

impl Drop for Peer {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
        self.kill();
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
    /// Starts `program` in `cwd` with only the variables `env` holds (the caller scrubbed them).
    pub fn start(
        name: &str,
        program: &Path,
        args: &[String],
        cwd: &Path,
        env: &[(String, String)],
        wire: Wire,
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
        #[cfg(windows)]
        let job = child.id().and_then(|pid| {
            let job = ca_pty::contain::Job::kill_on_close().ok()?;
            job.assign(pid).ok()?;
            Some(job)
        });
        let broken = || AppError::Ended(format!("{name} gave no pipes"));
        let stdin = child.stdin.take().ok_or_else(broken)?;
        let stdout = child.stdout.take().ok_or_else(broken)?;
        let stderr = child.stderr.take();
        let mut p = Peer::over(name, stdout, stdin, wire);
        if let Some(pipe) = stderr {
            let kept = p.stderr.clone();
            let (done, heard) = watch::channel(false);
            p.stderr_done = Some(heard);
            p.tasks.push(tokio::spawn(async move {
                each_line(pipe, |line| {
                    if let Ok(mut k) = kept.lock() {
                        if k.len() >= STDERR_LINES {
                            k.pop_front();
                        }
                        k.push_back(String::from_utf8_lossy(&line).trim_end().to_string());
                    }
                })
                .await;
                let _ = done.send(true);
            }));
        }
        p.child = Some(child);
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
        mut writer: impl AsyncWrite + Unpin + Send + 'static,
        wire: Wire,
    ) -> Peer {
        let (out, mut lines_out) = mpsc::unbounded_channel::<Vec<u8>>();
        let (tell, incoming) = mpsc::unbounded_channel();
        let waiting: Waiting = Arc::new(Mutex::new(HashMap::new()));
        let ended = Arc::new(AtomicBool::new(false));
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
        let (w, e) = (waiting.clone(), ended.clone());
        let reader = tokio::spawn(async move {
            each_line(reader, |bytes| {
                let text = String::from_utf8_lossy(&bytes);
                let text = text.trim_end_matches(['\n', '\r']);
                if text.trim().is_empty() {
                    return;
                }
                let said = match serde_json::from_str::<Value>(text) {
                    Err(_) => Incoming::Unreadable(text.to_string()),
                    Ok(v) if wire == Wire::Lines => Incoming::Line(v),
                    Ok(v) => match classify(v) {
                        Classed::Answer(id, answer) => {
                            if let Some(tx) = w.lock().ok().and_then(|mut m| m.remove(&id)) {
                                let _ = tx.send(answer);
                            }
                            return;
                        }
                        Classed::Said(i) => i,
                    },
                };
                let _ = tell.send(said);
            })
            .await;
            e.store(true, Ordering::SeqCst);
            // Every request still waiting hears it ended.
            if let Ok(mut m) = w.lock() {
                m.clear();
            }
        });
        Peer {
            name: name.to_string(),
            wire,
            out: Some(out),
            waiting,
            incoming,
            next_id: 1,
            ended,
            stderr: Arc::default(),
            stderr_done: None,
            tasks: vec![writer, reader],
            child: None,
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
        while self.incoming.try_recv().is_ok() {}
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

    /// What it says next; `None` once it has ended and all it said was taken.
    pub async fn next(&mut self) -> Option<Incoming> {
        self.incoming.recv().await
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

    /// Ends it, with what it started.
    pub fn kill(&mut self) {
        let pid = self.child.as_ref().and_then(tokio::process::Child::id);
        #[cfg(unix)]
        if let Some(pid) = pid {
            ca_pty::contain::kill_group(pid);
        }
        #[cfg(windows)]
        if let Some(job) = &self.job {
            job.kill();
        }
        let _ = pid;
        if let Some(c) = self.child.as_mut() {
            let _ = c.start_kill();
        }
    }

    /// Closes its stdin and gives it `wait` to end by itself; then ends it.
    pub async fn close(&mut self, wait: Duration) {
        self.close_input();
        if let Some(c) = self.child.as_mut() {
            let _ = tokio::time::timeout(wait, c.wait()).await;
        }
        self.kill();
    }

    /// Where it runs (none: over streams).
    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().and_then(tokio::process::Child::id)
    }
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

/// Reads lines until the stream ends or fails; a line past [`LONGEST_LINE`] is passed over.
async fn each_line(reader: impl AsyncRead + Unpin, mut take: impl FnMut(Vec<u8>)) {
    let mut reader = BufReader::new(reader);
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line).await {
            Ok(0) | Err(_) => return,
            Ok(_) if line.len() > LONGEST_LINE => {}
            Ok(_) => take(std::mem::take(&mut line)),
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
    let pid = child.id();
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
    #[cfg(unix)]
    if let Some(pid) = pid {
        ca_pty::contain::kill_group(pid);
    }
    let _ = pid;
    Some(r.unwrap_or((None, String::new())))
}

#[cfg(test)]
mod tests;
