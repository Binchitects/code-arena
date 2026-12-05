//! A server run as a child process, speaking MCP as JSON lines on its stdin and stdout. Its stderr is kept (the
//! last lines) for when it fails. One task reads what it says (answers, progress for the call it names, its own
//! requests, which are answered), one writes what is sent to it, so neither waits on the other.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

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
    hub: Arc<Hub>,
    _child: Option<tokio::process::Child>,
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
        let stdin = child.stdin.take().ok_or_else(|| McpError::Spawn(spec.name.clone(), "no stdin".into()))?;
        let stdout = child.stdout.take().ok_or_else(|| McpError::Spawn(spec.name.clone(), "no stdout".into()))?;
        let stderr_pipe = child.stderr.take();
        let mut t = Self::over(&spec.name, stdout, stdin);
        if let Some(pipe) = stderr_pipe {
            let kept = t.stderr.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(pipe).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if let Ok(mut k) = kept.lock() {
                        if k.len() >= 50 {
                            k.pop_front();
                        }
                        k.push_back(line);
                    }
                }
            });
        }
        t._child = Some(child);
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
        tokio::spawn(async move {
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
        tokio::spawn(async move {
            let mut lines = BufReader::new(reader).lines();
            while let Ok(Some(text)) = lines.next_line().await {
                let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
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
            }
            // The server ended: every call still waiting hears it, and every one after it.
            end(&e, &w);
        });
        Self {
            name: name.to_string(),
            out,
            waiting,
            ended,
            stderr: Arc::new(Mutex::new(VecDeque::new())),
            hub,
            _child: None,
        }
    }

    fn write(&self, message: &Value) -> Result<(), McpError> {
        if self.ended.load(Ordering::SeqCst) {
            return Err(self.ended());
        }
        self.out.send(line(message)).map_err(|_| self.ended())
    }

    fn ended(&self) -> McpError {
        let tail: Vec<String> =
            self.stderr.lock().map(|k| k.iter().rev().take(5).rev().cloned().collect()).unwrap_or_default();
        if tail.is_empty() {
            McpError::Ended(self.name.clone())
        } else {
            McpError::Ended(format!("{} ({})", self.name, tail.join(" / ")))
        }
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
        // Checked once waiting: a server that ended before is said now, one that ends after lets this call go.
        if let Err(e) = self.write(message) {
            if let Ok(mut m) = self.waiting.lock() {
                m.remove(&id);
            }
            return Err(e);
        }
        loop {
            // Progress first: a report sent before the answer is taken before it.
            tokio::select! {
                biased;
                Some(r) = prx.recv() => progress(&r),
                answer = &mut rx => {
                    return match answer {
                        Ok(a) => a.map_err(|error| McpError::Rpc { url: self.name.clone(), error: Box::new(error) }),
                        Err(_) => Err(self.ended()),
                    };
                }
                _ = tokio::time::sleep(idle) => {
                    if let Ok(mut m) = self.waiting.lock() {
                        m.remove(&id);
                    }
                    return Err(McpError::Timeout(idle.as_secs()));
                }
            }
        }
    }

    async fn notify(&mut self, message: &Value) -> Result<(), McpError> {
        self.write(message)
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
}

#[cfg(test)]
mod tests;
