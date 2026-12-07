//! A notebook's kernel: one Python for each notebook, its cells run and their output as it comes.
//!
//! As Jupyter keeps one, a notebook's kernel keeps its variables and imports from cell to cell. It is the folder's
//! virtual environment when it has one (`.venv`, `venv` or `env`, in the notebook's folder or the folder open, as
//! `run_code` finds it), else `python3`, started in the notebook's folder at its first cell with `MPLBACKEND=Agg`
//! (matplotlib's figures come as PNG pictures). The program it runs is `assets/kernel.py`. Kernels run only in a
//! trusted folder, as the person's own programs (unsandboxed, as the terminal is, without the driver's keys), at
//! most [`MOST_KERNELS`] at once, and end with the driver, when the folder's trust is taken back, or when another
//! folder is opened.
//!
//! - `nb_kernel{path}` [T] is answered with `nb_kernel{path, python, name, running, busy, count, trusted}`: the
//!   Python it runs (or would), what the notebook's toolbar calls it (`.venv (Python 3.12.3)`), whether it runs,
//!   runs a cell, and the last cell's count. The same is sent whenever that changes (a kernel started, a cell begun
//!   or ended, a kernel stopped).
//! - `nb_execute{path, run, code}` [T] runs a cell's code in the notebook's kernel (started first when it has
//!   none). `run` is the face's own id for it, echoed in every reply about it: `nb_start{path, run, count}` when
//!   the kernel begins it, `nb_output{path, run, output}` for each output (nbformat's: a stream's text comes in
//!   pieces, to be joined to the stream before it of the same name, as Jupyter's frontends do), and
//!   `nb_done{path, run, ok, count, error?, kind?}` when it ended. A cell asked to run in a folder that is not
//!   trusted is refused with `nb_done{…, ok: false, kind: "not_trusted", error}` and nothing else; one that cannot
//!   start (no Python, too many kernels, too much code) gets `nb_start`, its reason as stderr, and `nb_done` with
//!   `error`. A kernel that ends (it was restarted, or it stopped by itself) ends every run it had: the one running
//!   with the reason as stderr. A cell's text outputs are kept up to [`MOST_TEXT`] and its pictures up to
//!   [`MOST_PICTURES`], and what was left out is said.
//! - `nb_interrupt{path}` [T]: the cell running gets a KeyboardInterrupt (SIGINT); where there are no signals the
//!   kernel is restarted instead.
//! - `nb_restart{path}` [T]: the kernel ends, its variables with it; the next cell starts a new one.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::broadcast;

use crate::ide_ext::{Area, Rule, Shared, kind, send};

/// The most kernels at once (one for each notebook).
pub const MOST_KERNELS: usize = 10;
/// The most of a cell's text output kept (the rest is cut, and said so), and of its pictures and other displays.
pub const MOST_TEXT: usize = 2 * 1024 * 1024;
pub const MOST_PICTURES: usize = 20 * 1024 * 1024;
/// The most code a cell may send.
pub const MOST_CODE: usize = 1024 * 1024;
/// How often what a cell printed is sent on (it is joined in between, so a loop of prints is not a message each).
const FLUSH: Duration = Duration::from_millis(40);

/// The program the kernel runs.
const RUNNER: &str = include_str!("../assets/kernel.py");

const NOT_TRUSTED: &str = "This folder is not trusted: trust it to run the notebook's cells.";
const RESTARTED: &str = "The kernel was restarted.";
const REVOKED: &str = "The folder is no longer trusted: its notebooks' kernels were stopped.";
/// What a kernel is not to see of the driver's environment (as a terminal's shell is not).
const NOT_IN_KERNELS: &[&str] = &["ARENA_API_KEY"];
const ANOTHER_FOLDER: &str = "Another folder was opened: the kernel was stopped.";
const CLOSING: &str = "Code Arena is closing: the kernel was stopped.";

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("nb_kernel", Rule::Turn),
        ("nb_execute", Rule::Turn),
        ("nb_interrupt", Rule::Turn),
        ("nb_restart", Rule::Turn),
    ];

    fn start(sh: &Shared) {
        crate::ide_trust::on_stop(&sh.kept, "ide_notebook", |sh, why| {
            let kernels = sh.kept.of::<Kernels>();
            for k in kernels.take(|_| true) {
                let revoked = why == crate::ide_trust::Why::Revoked;
                k.stop(if revoked { REVOKED } else { CLOSING });
                send(&sh.out, k.info(!revoked));
            }
        });
        let root = sh.workspace.root().to_path_buf();
        let kernels = sh.kept.of::<Kernels>();
        for k in kernels.take(|k| !k.file.starts_with(&root)) {
            k.stop(ANOTHER_FOLDER);
            send(&sh.out, k.info(true));
        }
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        let (sh, m) = (sh.clone(), m.clone());
        match kind(&m) {
            "nb_kernel" => {
                tokio::task::spawn_blocking(move || send(&sh.out, kernel_info(&sh, &m)));
            }
            "nb_execute" => {
                tokio::spawn(async move { execute(&sh, &m).await });
            }
            "nb_interrupt" => {
                if let Some(k) = sh.kept.of::<Kernels>().get(path_of(&m)) {
                    k.interrupt(&sh.kept.of::<Kernels>(), &sh.out);
                }
            }
            "nb_restart" => {
                let kernels = sh.kept.of::<Kernels>();
                let path = path_of(&m).to_string();
                match kernels.take(|k| k.path == path).pop() {
                    Some(k) => {
                        k.stop(RESTARTED);
                        send(&sh.out, k.info(true));
                    }
                    None => {
                        tokio::task::spawn_blocking(move || send(&sh.out, kernel_info(&sh, &m)));
                    }
                }
            }
            _ => return false,
        }
        true
    }
}

fn path_of(m: &Value) -> &str {
    m["path"].as_str().unwrap_or("")
}

/// The file a face names, taken as it reads (`..` taken back), from the folder open when it is not absolute.
fn resolve(root: &Path, given: &str) -> PathBuf {
    let p = Path::new(given);
    let mut file = PathBuf::new();
    for c in (if p.is_absolute() { p.to_path_buf() } else { root.join(p) }).components() {
        match c {
            Component::ParentDir => {
                file.pop();
            }
            Component::CurDir => {}
            c => file.push(c),
        }
    }
    file
}

/// The folder a notebook's kernel starts in: its own, else the folder open.
fn folder_of(file: &Path, root: &Path) -> PathBuf {
    file.parent().filter(|d| d.is_dir()).unwrap_or(root).to_path_buf()
}

/// The Python a notebook's kernel runs: a virtual environment in its folder, else in the folder open, else the
/// system's.
fn python_for(dir: &Path, root: &Path) -> String {
    let own = ca_agent::code_mode::python(dir);
    if Path::new(&own).is_file() { own } else { ca_agent::code_mode::python(root) }
}

/// The virtual environment a Python is in, when it is one's (`<venv>/bin/python`, with its `pyvenv.cfg`).
fn venv_of(python: &str) -> Option<PathBuf> {
    let venv = Path::new(python).parent()?.parent()?;
    venv.join("pyvenv.cfg").is_file().then(|| venv.to_path_buf())
}

/// What the notebook's toolbar calls a kernel: `Python 3.12.3`, or `.venv (Python 3.12.3)` in a virtual
/// environment.
fn name_of(python: &str, version: Option<&str>) -> String {
    let v = version.map(|v| format!("Python {v}")).unwrap_or_else(|| "Python".into());
    match venv_of(python).as_deref().and_then(Path::file_name) {
        Some(env) => format!("{} ({v})", env.to_string_lossy()),
        None => v,
    }
}

/// The version `python --version` says (`3.12.3`), none when it cannot run.
fn version_of(python: &str) -> Option<String> {
    let out = std::process::Command::new(python)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let text = String::from_utf8_lossy(if out.stdout.is_empty() { &out.stderr } else { &out.stdout }).into_owned();
    text.trim().strip_prefix("Python ").map(|v| v.trim().to_string())
}

/// Whether a notebook's cells may run: the folder open is trusted, and so is the notebook's own folder when it is
/// not in it.
fn trusted(sh: &Shared, file: &Path) -> bool {
    let (data, root) = (&sh.paths.data, sh.workspace.root());
    crate::ide_trust::trusted(data, root)
        && (file.starts_with(root) || crate::ide_trust::trusted(data, &folder_of(file, root)))
}

/// The `nb_kernel` reply for a notebook (run off the driver's loop: it may ask the Python its version).
fn kernel_info(sh: &Shared, m: &Value) -> Value {
    let path = path_of(m);
    let kernels = sh.kept.of::<Kernels>();
    if let Some(k) = kernels.get(path) {
        return k.info(true);
    }
    let root = sh.workspace.root();
    let file = resolve(root, path);
    let python = python_for(&folder_of(&file, root), root);
    let version = kernels.version(&python);
    json!({
        "type": "nb_kernel", "path": path, "name": name_of(&python, version.as_deref()), "python": python,
        "running": false, "busy": false, "count": 0, "trusted": trusted(sh, &file),
    })
}

/// A cell run: refused, or sent to the notebook's kernel.
async fn execute(sh: &Shared, m: &Value) {
    let path = path_of(m).to_string();
    let run = m["run"].clone();
    let code = m["code"].as_str().unwrap_or("").to_string();
    let out = &sh.out;
    let root = sh.workspace.root().to_path_buf();
    let file = resolve(&root, &path);
    if !trusted(sh, &file) {
        send(
            out,
            json!({"type": "nb_done", "path": path, "run": run, "ok": false, "count": null, "kind": "not_trusted",
                   "error": NOT_TRUSTED}),
        );
        return;
    }
    let kernels = sh.kept.of::<Kernels>();
    let k = if code.len() > MOST_CODE {
        Err(format!("A cell holds at most {} MB of code.", MOST_CODE / (1024 * 1024)))
    } else {
        match kernels.get(&path) {
            Some(k) => Ok(k),
            None => {
                let python = python_for(&folder_of(&file, &root), &root);
                let version = {
                    let (kernels, python) = (kernels.clone(), python.clone());
                    tokio::task::spawn_blocking(move || kernels.version(&python)).await.ok().flatten()
                };
                launch(out, &kernels, &path, &file, &root, &python, version.as_deref())
            }
        }
    };
    match k {
        Ok(k) => k.submit(out, &run, &code).await,
        Err(e) => {
            send(out, json!({"type": "nb_start", "path": path, "run": run, "count": null}));
            let output = json!({"output_type": "stream", "name": "stderr", "text": format!("{e}\n")});
            send(out, json!({"type": "nb_output", "path": path, "run": run, "output": output}));
            send(out, json!({"type": "nb_done", "path": path, "run": run, "ok": false, "count": null, "error": e}));
        }
    }
}

/// The kernels running, by their notebooks' paths as the faces name them, and the versions of the Pythons asked.
#[derive(Default)]
struct Kernels {
    all: Mutex<HashMap<String, Arc<Kernel>>>,
    versions: Mutex<HashMap<String, Option<String>>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Kernels {
    fn get(&self, path: &str) -> Option<Arc<Kernel>> {
        lock(&self.all).get(path).cloned()
    }

    /// Takes out the kernels that `which` picks.
    fn take(&self, which: impl Fn(&Kernel) -> bool) -> Vec<Arc<Kernel>> {
        let mut all = lock(&self.all);
        let paths: Vec<String> = all.iter().filter(|(_, k)| which(k)).map(|(p, _)| p.clone()).collect();
        paths.iter().filter_map(|p| all.remove(p)).collect()
    }

    /// Forgets a kernel that ended, unless another took its place already.
    fn forget(&self, k: &Arc<Kernel>) {
        let mut all = lock(&self.all);
        if all.get(&k.path).is_some_and(|now| Arc::ptr_eq(now, k)) {
            all.remove(&k.path);
        }
    }

    /// A Python's version, asked once.
    fn version(&self, python: &str) -> Option<String> {
        if let Some(v) = lock(&self.versions).get(python) {
            return v.clone();
        }
        let v = version_of(python);
        lock(&self.versions).insert(python.to_string(), v.clone());
        v
    }
}

/// A notebook's kernel: its Python, and the cells it was sent.
struct Kernel {
    /// The notebook's path as the faces name it, and its file.
    path: String,
    file: PathBuf,
    python: String,
    name: String,
    #[cfg(unix)]
    pid: Option<u32>,
    stdin: tokio::sync::Mutex<ChildStdin>,
    child: Mutex<Option<Child>>,
    now: Mutex<Now>,
}

/// What a kernel is doing.
#[derive(Default)]
struct Now {
    /// The runs sent and not ended, in the order sent.
    waiting: Vec<Value>,
    /// The run it is running, and what it gave that is not sent on yet.
    current: Option<Value>,
    outs: Outs,
    /// The last cell's count.
    count: u64,
    /// Why it ends, when it was stopped.
    ending: Option<String>,
}

/// Starts a notebook's kernel.
fn launch(
    out: &broadcast::Sender<String>,
    kernels: &Arc<Kernels>,
    path: &str,
    file: &Path,
    root: &Path,
    python: &str,
    version: Option<&str>,
) -> Result<Arc<Kernel>, String> {
    if lock(&kernels.all).len() >= MOST_KERNELS {
        return Err(format!(
            "{MOST_KERNELS} notebooks have a kernel already, the most at once: restart the kernel of one you are \
             done with (it stops until its next cell)."
        ));
    }
    let mut cmd = tokio::process::Command::new(python);
    cmd.args(["-u", "-c", RUNNER])
        .current_dir(folder_of(file, root))
        .env("MPLBACKEND", "Agg")
        .env("PYTHONIOENCODING", "utf-8")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        // What its programs write to fd 1 and 2 it reads itself, and says as the cell's.
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    if let Some(venv) = venv_of(python) {
        cmd.env("VIRTUAL_ENV", venv);
    }
    for v in NOT_IN_KERNELS {
        cmd.env_remove(v);
    }
    // Its own process group: a Ctrl+C in the terminal the driver runs in is not the kernel's.
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start {python} ({e}): install Python 3, or make the project's .venv."))?;
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(format!("Could not start {python}: it has no pipes."));
    };
    let k = Arc::new(Kernel {
        path: path.to_string(),
        file: file.to_path_buf(),
        python: python.to_string(),
        name: name_of(python, version),
        #[cfg(unix)]
        pid: child.id(),
        stdin: tokio::sync::Mutex::new(stdin),
        child: Mutex::new(Some(child)),
        now: Mutex::new(Now::default()),
    });
    lock(&kernels.all).insert(path.to_string(), k.clone());
    tokio::spawn(pump(out.clone(), kernels.clone(), k.clone(), stdout));
    Ok(k)
}

impl Kernel {
    /// The `nb_kernel` message for it (`running`: it still runs).
    fn info(&self, running: bool) -> Value {
        let now = lock(&self.now);
        json!({
            "type": "nb_kernel", "path": self.path, "name": self.name, "python": self.python,
            "running": running && now.ending.is_none(), "busy": running && !now.waiting.is_empty(),
            "count": now.count, "trusted": true,
        })
    }

    /// Sends it a cell.
    async fn submit(&self, out: &broadcast::Sender<String>, run: &Value, code: &str) {
        lock(&self.now).waiting.push(run.clone());
        send(out, self.info(true));
        let mut line = json!({"run": run, "code": code}).to_string();
        line.push('\n');
        let mut stdin = self.stdin.lock().await;
        // A kernel that ended takes no more: its pump ends what waited.
        let _ = stdin.write_all(line.as_bytes()).await;
        let _ = stdin.flush().await;
    }

    /// Ends it, and the programs its cells started, saying why to the run it was running.
    fn stop(&self, why: &str) {
        lock(&self.now).ending.get_or_insert_with(|| why.to_string());
        self.signal_all(true);
        if let Some(c) = lock(&self.child).as_mut() {
            let _ = c.start_kill();
        }
    }

    /// A signal to its whole process group (it leads its own), as Jupyter's are sent: a program a cell runs
    /// (`os.system`, `subprocess`) gets it too. `kill`: SIGKILL, else SIGINT.
    #[cfg(unix)]
    fn signal_all(&self, kill: bool) {
        use nix::sys::signal::{Signal, killpg};
        if let Some(pid) = self.pid.and_then(|p| i32::try_from(p).ok()) {
            let _ = killpg(nix::unistd::Pid::from_raw(pid), if kill { Signal::SIGKILL } else { Signal::SIGINT });
        }
    }

    #[cfg(not(unix))]
    fn signal_all(&self, _kill: bool) {}

    /// The cell it runs gets a KeyboardInterrupt (nothing when it runs none).
    fn interrupt(&self, kernels: &Kernels, out: &broadcast::Sender<String>) {
        if lock(&self.now).current.is_none() {
            return;
        }
        #[cfg(unix)]
        self.signal_all(false);
        #[cfg(not(unix))]
        {
            let _ = kernels.take(|k| k.path == self.path);
            self.stop(RESTARTED);
            send(out, self.info(false));
        }
        let _ = (kernels, out);
    }

    /// What the run it runs gave and is not sent on yet, sent.
    fn flush(&self, out: &broadcast::Sender<String>, now: &mut Now) {
        let Some(run) = now.current.clone() else { return };
        for output in std::mem::take(&mut now.outs.pending) {
            send(out, json!({"type": "nb_output", "path": self.path, "run": run, "output": output}));
        }
    }

    /// One line the kernel said.
    fn said(&self, out: &broadcast::Sender<String>, e: &Value) {
        let mut now = lock(&self.now);
        let run = e["run"].clone();
        match e["type"].as_str().unwrap_or("") {
            "start" => {
                self.flush(out, &mut now);
                now.current = Some(run.clone());
                now.outs = Outs::default();
                now.count = e["count"].as_u64().unwrap_or(now.count + 1);
                send(out, json!({"type": "nb_start", "path": self.path, "run": run, "count": now.count}));
            }
            "stream" if now.current.is_some() => {
                let name = if e["name"] == "stderr" { "stderr" } else { "stdout" };
                now.outs.stream(name, e["text"].as_str().unwrap_or(""));
            }
            "display_data" | "execute_result" | "error" if now.current.is_some() => now.outs.add(e),
            "done" => {
                self.flush(out, &mut now);
                let ok = e["ok"] == true && now.outs.ok;
                now.current = None;
                now.waiting.retain(|r| *r != run);
                send(out, json!({"type": "nb_done", "path": self.path, "run": run, "ok": ok, "count": now.count}));
                drop(now);
                send(out, self.info(true));
            }
            _ => {}
        }
    }
}

/// The kernel's lines, each to its run, and what it gave sent on as it comes; when it ends, its runs end with it.
async fn pump(out: broadcast::Sender<String>, kernels: Arc<Kernels>, k: Arc<Kernel>, stdout: ChildStdout) {
    let mut lines = BufReader::new(stdout).lines();
    let mut tick = tokio::time::interval(FLUSH);
    loop {
        tokio::select! {
            line = lines.next_line() => match line {
                Ok(Some(line)) => {
                    if let Ok(e) = serde_json::from_str::<Value>(&line) {
                        k.said(&out, &e);
                    }
                }
                _ => break,
            },
            _ = tick.tick() => {
                let mut now = lock(&k.now);
                k.flush(&out, &mut now);
            }
        }
    }
    kernels.forget(&k);
    let child = lock(&k.child).take();
    let code = match child {
        Some(mut c) => {
            let _ = c.start_kill();
            c.wait().await.ok().and_then(|s| s.code())
        }
        None => None,
    };
    let mut now = lock(&k.now);
    let why = now.ending.clone().unwrap_or_else(|| match code {
        Some(code) => format!("The kernel ended (exit code {code}): the next cell starts a new one."),
        None => "The kernel ended: the next cell starts a new one.".into(),
    });
    if now.current.is_some() {
        now.outs.cut = false;
        now.outs.stream("stderr", &format!("{why}\n"));
        k.flush(&out, &mut now);
    }
    now.current = None;
    for run in std::mem::take(&mut now.waiting) {
        send(
            &out,
            json!({"type": "nb_done", "path": k.path, "run": run, "ok": false, "count": now.count, "error": why}),
        );
    }
    now.ending.get_or_insert(why);
    drop(now);
    send(&out, k.info(false));
}

/// A run's outputs not sent on yet, and how much it gave.
#[derive(Debug)]
struct Outs {
    pending: Vec<Value>,
    text: usize,
    pictures: usize,
    /// Its text was cut: the rest is left out.
    cut: bool,
    /// No error came.
    ok: bool,
}

impl Default for Outs {
    fn default() -> Outs {
        Outs { pending: Vec::new(), text: 0, pictures: 0, cut: false, ok: true }
    }
}

impl Outs {
    /// Text to a stream: joined to the output before it when that is the same stream, as Jupyter shows it.
    fn stream(&mut self, name: &str, text: &str) {
        if self.cut || text.is_empty() {
            return;
        }
        let mut text = text.to_string();
        if self.text + text.len() > MOST_TEXT {
            let mut keep = MOST_TEXT.saturating_sub(self.text);
            while !text.is_char_boundary(keep) {
                keep -= 1;
            }
            text.truncate(keep);
            text.push_str(&format!("\n(the output was cut at {} MB)\n", MOST_TEXT / (1024 * 1024)));
            self.cut = true;
        }
        self.text += text.len();
        if let Some(last) = self.pending.last_mut()
            && last["output_type"] == "stream"
            && last["name"] == name
        {
            let joined = format!("{}{text}", last["text"].as_str().unwrap_or(""));
            last["text"] = json!(joined);
        } else {
            self.pending.push(json!({"output_type": "stream", "name": name, "text": text}));
        }
    }

    /// A display, a result or an error, as nbformat has it; one past the most kept is left out, and said so.
    fn add(&mut self, e: &Value) {
        let kind = e["type"].as_str().unwrap_or("");
        if kind == "error" {
            self.ok = false;
            self.pending.push(json!({
                "output_type": "error",
                "ename": e["ename"].as_str().unwrap_or("Error"),
                "evalue": e["evalue"].as_str().unwrap_or(""),
                "traceback": e["traceback"].as_array().cloned().unwrap_or_default(),
            }));
            return;
        }
        let data = e["data"].as_object().cloned().unwrap_or_default();
        let size: usize = data.values().map(|v| v.as_str().map_or_else(|| v.to_string().len(), str::len)).sum();
        if self.pictures + size > MOST_PICTURES {
            let most = MOST_PICTURES / (1024 * 1024);
            self.stream("stderr", &format!("(an output was left out: a cell's outputs are kept up to {most} MB)\n"));
            return;
        }
        self.pictures += size;
        let mut output = json!({"output_type": kind, "data": data, "metadata": e["metadata"].as_object().cloned().unwrap_or_default()});
        if kind == "execute_result" {
            output["execution_count"] = e["count"].clone();
        }
        self.pending.push(output);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_join_and_are_cut_at_the_most() {
        let mut o = Outs::default();
        o.stream("stdout", "a");
        o.stream("stdout", "b\n");
        o.stream("stderr", "oops");
        o.stream("stdout", "c");
        assert_eq!(o.pending.len(), 3);
        assert_eq!(o.pending[0]["text"], "ab\n");
        assert_eq!(o.pending[1]["name"], "stderr");
        let mut o = Outs::default();
        o.stream("stdout", &"x".repeat(MOST_TEXT - 1));
        o.stream("stdout", "éé");
        assert!(o.cut);
        let text = o.pending[0]["text"].as_str().expect("text");
        assert!(text.ends_with("(the output was cut at 2 MB)\n"), "{}", &text[text.len() - 40..]);
        o.stream("stdout", "more");
        assert!(!o.pending[0]["text"].as_str().expect("text").ends_with("more"));
    }

    #[test]
    fn displays_results_and_errors_are_nbformat() {
        let mut o = Outs::default();
        o.add(&json!({"type": "execute_result", "count": 3, "data": {"text/plain": "42"}, "metadata": {}}));
        o.add(
            &json!({"type": "error", "ename": "ZeroDivisionError", "evalue": "division by zero", "traceback": ["t"]}),
        );
        assert_eq!(
            o.pending[0],
            json!({"output_type": "execute_result", "execution_count": 3, "data": {"text/plain": "42"}, "metadata": {}})
        );
        assert_eq!(o.pending[1]["output_type"], "error");
        assert!(!o.ok);
        let mut o = Outs { pictures: MOST_PICTURES - 2, ..Outs::default() };
        o.add(&json!({"type": "display_data", "data": {"image/png": "AAAA"}}));
        assert_eq!(o.pending[0]["name"], "stderr");
    }

    #[test]
    fn paths_and_names() {
        let root = Path::new("/w");
        assert_eq!(resolve(root, "a/../b.ipynb"), PathBuf::from("/w/b.ipynb"));
        assert_eq!(resolve(root, "/x/./y.ipynb"), PathBuf::from("/x/y.ipynb"));
        assert_eq!(name_of("python3", Some("3.12.3")), "Python 3.12.3");
        assert_eq!(name_of("python3", None), "Python");
        let dir = tempfile::tempdir().expect("dir");
        let bin = dir.path().join(".venv").join("bin");
        std::fs::create_dir_all(&bin).expect("venv");
        std::fs::write(dir.path().join(".venv").join("pyvenv.cfg"), "").expect("venv");
        let py = bin.join("python").to_string_lossy().into_owned();
        assert_eq!(name_of(&py, Some("3.11.2")), ".venv (Python 3.11.2)");
    }

    fn have_python() -> bool {
        std::process::Command::new("python3").arg("-c").arg("pass").status().is_ok_and(|s| s.success())
    }

    /// The replies about one run, until it is done.
    async fn replies(rx: &mut broadcast::Receiver<String>, run: &str) -> Vec<Value> {
        let mut got = Vec::new();
        loop {
            let line =
                tokio::time::timeout(Duration::from_secs(20), rx.recv()).await.expect("in time").expect("a reply");
            let v: Value = serde_json::from_str(&line).expect("json");
            if v["run"] != run {
                continue;
            }
            let done = v["type"] == "nb_done";
            got.push(v);
            if done {
                return got;
            }
        }
    }

    #[tokio::test]
    async fn cells_run_keep_their_variables_and_are_interrupted() {
        if !have_python() {
            return;
        }
        let dir = tempfile::tempdir().expect("dir");
        let file = dir.path().join("n.ipynb");
        let (out, mut rx) = broadcast::channel(1024);
        let kernels = Arc::new(Kernels::default());
        let k = launch(&out, &kernels, "n.ipynb", &file, dir.path(), "python3", None).expect("started");
        k.submit(&out, &json!("a"), "x = 40\nprint('hi')\nimport os; os.system('echo raw')\nx + 2").await;
        let got = replies(&mut rx, "a").await;
        assert_eq!(got[0]["type"], "nb_start");
        assert_eq!(got[0]["count"], 1);
        let outputs: Vec<&Value> = got.iter().filter(|v| v["type"] == "nb_output").map(|v| &v["output"]).collect();
        let text: String =
            outputs.iter().filter(|o| o["output_type"] == "stream").filter_map(|o| o["text"].as_str()).collect();
        assert!(text.contains("hi\n") && text.contains("raw"), "{text}");
        assert!(outputs.iter().any(|o| o["data"]["text/plain"] == "42"));
        assert_eq!(got.last().expect("done")["ok"], true);

        k.submit(&out, &json!("b"), "1/0").await;
        let got = replies(&mut rx, "b").await;
        assert!(got.iter().any(|v| v["output"]["ename"] == "ZeroDivisionError"));
        assert_eq!(got.last().expect("done")["ok"], false);

        k.submit(&out, &json!("c"), "import time\nprint('waiting')\ntime.sleep(30)").await;
        loop {
            let v: Value = serde_json::from_str(&rx.recv().await.expect("reply")).expect("json");
            if v["type"] == "nb_output" && v["run"] == "c" {
                break;
            }
        }
        k.interrupt(&kernels, &out);
        let got = replies(&mut rx, "c").await;
        if cfg!(not(unix)) {
            // No signal reaches a cell there: an interrupt restarts the kernel.
            assert!(got.iter().any(|v| v["output"]["text"] == "The kernel was restarted.\n"), "{got:?}");
            assert_eq!(got.last().expect("done")["ok"], false);
            assert!(kernels.get("n.ipynb").is_none());
            return;
        }
        let error = got.iter().find(|v| v["output"]["ename"] == "KeyboardInterrupt").expect("interrupted");
        // The kernel's signal handler, where it is raised, is not one of the cell's frames.
        assert!(!error["output"]["traceback"].to_string().contains("<string>"), "{error}");

        // A program the cell runs is stopped with it.
        k.submit(&out, &json!("p"), "import os\nprint('waiting')\nos.system('sleep 30')").await;
        loop {
            let v: Value = serde_json::from_str(&rx.recv().await.expect("reply")).expect("json");
            if v["type"] == "nb_output" && v["run"] == "p" {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        let asked = std::time::Instant::now();
        k.interrupt(&kernels, &out);
        let _ = replies(&mut rx, "p").await;
        assert!(asked.elapsed() < Duration::from_secs(10));

        k.submit(&out, &json!("d"), "x").await;
        let got = replies(&mut rx, "d").await;
        assert!(got.iter().any(|v| v["output"]["data"]["text/plain"] == "40"), "{got:?}");

        k.submit(&out, &json!("e"), "import time\ntime.sleep(30)").await;
        loop {
            let v: Value = serde_json::from_str(&rx.recv().await.expect("reply")).expect("json");
            if v["type"] == "nb_start" && v["run"] == "e" {
                break;
            }
        }
        k.stop(RESTARTED);
        let got = replies(&mut rx, "e").await;
        assert!(got.iter().any(|v| v["output"]["text"] == "The kernel was restarted.\n"), "{got:?}");
        assert_eq!(got.last().expect("done")["ok"], false);
        assert!(kernels.get("n.ipynb").is_none());
    }
}
