//! Commands with no time limit (a full build, a long test suite) and in the background (a dev server, a
//! watcher): each a job with its output kept as it comes (the last 256 KB). A job with no time limit that ends
//! tells the session, which carries on from there in a turn of its own; one in the background runs until stopped.

use std::collections::VecDeque;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;

/// What is kept of a job's output.
const KEPT: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobInfo {
    pub id: u32,
    pub command: String,
    pub background: bool,
    pub running: bool,
    pub exit: Option<i32>,
    /// Whose it is: a turn's (by its question's place in the session), or work's apart (a background task's, by its
    /// name), which a turn's stop leaves alone.
    pub owner: crate::Owner,
    /// It was stopped (by the person, or with its turn), not left to end.
    pub stopped: bool,
    /// When it began and when it ended, in milliseconds since the Unix epoch.
    pub started_ms: u64,
    pub ended_ms: Option<u64>,
}

/// Now, in milliseconds since the Unix epoch.
fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// A job with no time limit ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ended {
    pub id: u32,
    pub command: String,
    pub exit: Option<i32>,
    pub stopped: bool,
    /// The end of its output (8,000 characters at most).
    pub tail: String,
}

/// Where the commands that run are kept, so that the next run of Code Arena knows of those this one left.
pub trait Ledger: Send + Sync {
    /// Those that run now, each by its process: said as one starts or ends.
    fn running(&self, jobs: &[(u32, String)]);
    /// The process of one an earlier run left that runs still with this command.
    fn still_runs(&self, command: &str) -> Option<u32>;
}

/// The running ones, told to the ledger.
fn book(ledger: Option<&Arc<dyn Ledger>>, jobs: &Mutex<Vec<Job>>) {
    let Some(ledger) = ledger else { return };
    let Ok(jobs) = jobs.lock() else { return };
    let running: Vec<(u32, String)> = jobs
        .iter()
        .filter_map(|j| j.info.lock().ok().filter(|i| i.running).and_then(|i| Some((j.pid?, i.command.clone()))))
        .collect();
    ledger.running(&running);
}

struct Job {
    info: Arc<Mutex<JobInfo>>,
    output: Arc<Mutex<VecDeque<u8>>>,
    pid: Option<u32>,
    stopped: Arc<std::sync::atomic::AtomicBool>,
}

/// Reads what a job says into `output` as it comes, until its pipes close.
fn read(
    child: &mut tokio::process::Child,
    output: &Arc<Mutex<VecDeque<u8>>>,
    secrets: &crate::secrets::Secrets,
    stopped: &Arc<std::sync::atomic::AtomicBool>,
) -> Vec<tokio::task::JoinHandle<()>> {
    let mut readers = Vec::new();
    for pipe in [
        child.stdout.take().map(|p| Box::new(p) as Box<dyn tokio::io::AsyncRead + Unpin + Send>),
        child.stderr.take().map(|p| Box::new(p) as Box<dyn tokio::io::AsyncRead + Unpin + Send>),
    ]
    .into_iter()
    .flatten()
    {
        // Hidden before it is kept, so no face and no tool that reads a job's output sees one.
        let (out, mut hide, cut) = (output.clone(), secrets.stream(), stopped.clone());
        readers.push(tokio::spawn(async move {
            let mut pipe = pipe;
            let mut buf = vec![0u8; 8192];
            let keep = |said: Vec<u8>| {
                if let Ok(mut o) = out.lock() {
                    o.extend(said);
                    while o.len() > KEPT {
                        o.pop_front();
                    }
                }
            };
            while let Ok(n) = pipe.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                keep(hide.push(&buf[..n]));
            }
            keep(hide.finish(cut.load(std::sync::atomic::Ordering::SeqCst)));
        }));
    }
    readers
}

/// How a job ended, once it did and what it said is read.
async fn ended(mut child: tokio::process::Child, readers: Vec<tokio::task::JoinHandle<()>>) -> Option<i32> {
    let status = child.wait().await.ok();
    // The readers end when its pipes close: the output is whole then. A program it left running (`cmd &`)
    // may hold them open: then what came within two seconds is what is told.
    let _ = tokio::time::timeout(Duration::from_secs(2), futures_util::future::join_all(readers)).await;
    status.and_then(|s| s.code())
}

#[derive(Default)]
pub struct Jobs {
    jobs: Arc<Mutex<Vec<Job>>>,
    ledger: std::sync::OnceLock<Arc<dyn Ledger>>,
    ended: Mutex<Option<mpsc::UnboundedSender<Ended>>>,
    ends: Mutex<Option<mpsc::UnboundedSender<u32>>>,
    current_turn: Mutex<Option<i64>>,
    secrets: Mutex<Arc<crate::secrets::Secrets>>,
}

impl std::fmt::Debug for Jobs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Jobs").finish_non_exhaustive()
    }
}

impl Jobs {
    /// Where ended jobs are told: the session that carries on from them.
    pub fn listen(&self) -> mpsc::UnboundedReceiver<Ended> {
        let (tx, rx) = mpsc::unbounded_channel();
        if let Ok(mut e) = self.ended.lock() {
            *e = Some(tx);
        }
        rx
    }

    /// Where every job's end is told by its id, those in the background too: for what shows the jobs.
    pub fn ends(&self) -> mpsc::UnboundedReceiver<u32> {
        let (tx, rx) = mpsc::unbounded_channel();
        if let Ok(mut e) = self.ends.lock() {
            *e = Some(tx);
        }
        rx
    }

    /// Where the running commands are kept from now on (once).
    pub fn keep_in(&self, ledger: Arc<dyn Ledger>) {
        let _ = self.ledger.set(ledger);
    }

    /// Whether the secrets of what jobs say are hidden, as the session's calls have it: from the next job on.
    pub fn hide_with(&self, secrets: &Arc<crate::secrets::Secrets>) {
        if let Ok(mut s) = self.secrets.lock() {
            *s = secrets.clone();
        }
    }

    /// The session's turn at work now (Stop reaches its jobs), as its own agent began it.
    pub fn current_turn(&self) -> Option<i64> {
        self.current_turn.lock().ok().and_then(|t| *t)
    }

    pub fn begin_turn(&self, seq: i64) {
        if let Ok(mut t) = self.current_turn.lock() {
            *t = Some(seq);
        }
    }

    /// Starts `program args…` in `cwd` as a job of its own, kept as `owner`'s.
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        &self,
        command: &str,
        program: &str,
        args: &[String],
        cwd: &Path,
        hidden: &[&str],
        background: bool,
        owner: &crate::Owner,
    ) -> std::io::Result<u32> {
        let made = (program.to_string(), args.to_vec());
        self.start_made(command, move || made.clone(), cwd, hidden, background, owner)
    }

    /// [`Jobs::start`] of what `made` gives, a program and its arguments: asked again, and that started in the job's
    /// place, where its sandbox could not be made for a socket that went just then
    /// ([`never_ran`](crate::sandbox::never_ran); [`STARTS`](crate::sandbox::STARTS) times at most).
    pub fn start_made(
        &self,
        command: &str,
        made: impl Fn() -> (String, Vec<String>) + Send + 'static,
        cwd: &Path,
        hidden: &[&str],
        background: bool,
        owner: &crate::Owner,
    ) -> std::io::Result<u32> {
        if let Some(pid) = self.ledger.get().and_then(|l| l.still_runs(command)) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!(
                    "this command already runs, started before Code Arena was last closed (pid {pid}). It was not \
                     started again: use it, or stop it first (kill -- -{pid})."
                ),
            ));
        }
        let (cwd, hidden) = (cwd.to_path_buf(), hidden.iter().map(|v| v.to_string()).collect::<Vec<_>>());
        let begin = move || {
            let (program, args) = made();
            let mut cmd = tokio::process::Command::new(program);
            cmd.args(&args)
                .current_dir(&cwd)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            for v in &hidden {
                cmd.env_remove(v);
            }
            #[cfg(unix)]
            cmd.process_group(0);
            // Never run as root: what it runs cannot gain root either.
            crate::ordinary(cmd.as_std_mut());
            cmd.spawn().map(|child| (child, args))
        };
        let (mut child, mut args) = begin()?;
        let id = self.jobs.lock().map(|j| j.len() as u32 + 1).unwrap_or(1);
        let info = Arc::new(Mutex::new(JobInfo {
            id,
            command: command.to_string(),
            background,
            running: true,
            exit: None,
            owner: owner.clone(),
            stopped: false,
            started_ms: now_ms(),
            ended_ms: None,
        }));
        let output = Arc::new(Mutex::new(VecDeque::new()));
        let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let pid = child.id();
        let secrets = self.secrets.lock().map(|s| s.clone()).unwrap_or_default();
        let (kept, cut) = (output.clone(), stopped.clone());
        let read = move |child: &mut tokio::process::Child| read(child, &kept, &secrets, &cut);
        let readers = read(&mut child);
        let (i2, o2, s2) = (info.clone(), output.clone(), stopped.clone());
        let tell = self.ended.lock().ok().and_then(|e| e.clone());
        let ends = self.ends.lock().ok().and_then(|e| e.clone());
        let (all, ledger) = (self.jobs.clone(), self.ledger.get().cloned());
        let (listed, listed_rx) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(async move {
            let mut exit = ended(child, readers).await;
            // Not before it is listed, or it would be kept as running after it ended.
            let _ = listed_rx.await;
            // Started again where it never ran, and not without end.
            let mut left = crate::sandbox::STARTS - 1;
            while left > 0
                && !s2.load(std::sync::atomic::Ordering::SeqCst)
                && exit == Some(1)
                && crate::sandbox::never_ran(&args, exit, &tail_of(&o2, KEPT))
                && let Ok((mut child, again)) = begin()
            {
                (left, args) = (left - 1, again);
                if let Ok(mut o) = o2.lock() {
                    o.clear();
                }
                let pid = child.id();
                if let Ok(mut j) = all.lock()
                    && let Some(j) = j.iter_mut().find(|j| Arc::ptr_eq(&j.info, &i2))
                {
                    j.pid = pid;
                }
                // Stopped meanwhile: that reached the one before it.
                if s2.load(std::sync::atomic::Ordering::SeqCst) {
                    kill_group(pid);
                }
                book(ledger.as_ref(), &all);
                let readers = read(&mut child);
                exit = ended(child, readers).await;
            }
            let stopped = s2.load(std::sync::atomic::Ordering::SeqCst);
            let (command, background) = match i2.lock() {
                Ok(mut i) => {
                    i.running = false;
                    i.exit = exit;
                    i.stopped = stopped;
                    i.ended_ms = Some(now_ms());
                    (i.command.clone(), i.background)
                }
                Err(_) => return,
            };
            book(ledger.as_ref(), &all);
            if let Some(tx) = ends {
                let _ = tx.send(id);
            }
            // Its end starts no turn when it ran in the background.
            if !background && let Some(tx) = tell {
                let tail = tail_of(&o2, 8_000);
                let _ = tx.send(Ended { id, command, exit, stopped, tail });
            }
        });
        if let Ok(mut j) = self.jobs.lock() {
            j.push(Job { info, output, pid, stopped });
        }
        book(self.ledger.get(), &self.jobs);
        let _ = listed.send(());
        Ok(id)
    }

    pub fn info(&self, id: u32) -> Option<JobInfo> {
        let jobs = self.jobs.lock().ok()?;
        jobs.iter().find_map(|j| j.info.lock().ok().filter(|i| i.id == id).map(|i| i.clone()))
    }

    pub fn list(&self) -> Vec<JobInfo> {
        self.jobs
            .lock()
            .map(|j| j.iter().filter_map(|x| x.info.lock().ok().map(|i| i.clone())).collect())
            .unwrap_or_default()
    }

    /// The end of a job's output.
    pub fn output(&self, id: u32, chars: usize) -> Option<String> {
        let jobs = self.jobs.lock().ok()?;
        let job = jobs.iter().find(|j| j.info.lock().map(|i| i.id == id).unwrap_or(false))?;
        Some(tail_of(&job.output, chars))
    }

    /// Waits for a job to end (`limit` at most); whether it did.
    pub async fn wait(&self, id: u32, limit: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            match self.info(id) {
                Some(i) if !i.running => return true,
                None => return true,
                _ => {}
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Stops a job and everything it started.
    pub fn stop(&self, id: u32) -> bool {
        let Ok(jobs) = self.jobs.lock() else { return false };
        let Some(job) = jobs.iter().find(|j| j.info.lock().map(|i| i.id == id && i.running).unwrap_or(false)) else {
            return false;
        };
        job.stopped.store(true, std::sync::atomic::Ordering::SeqCst);
        kill_group(job.pid);
        true
    }

    /// Stops the jobs with no time limit that the turn at `seq` started (Ctrl+C or Stop on that turn); those in the
    /// background run on.
    pub fn stop_turn(&self, seq: i64) -> Vec<u32> {
        self.stop_owned(|o| o.turn() == Some(seq))
    }

    /// Stops the jobs with no time limit that the work apart named `name` started (`task ID`: the person stopped
    /// that task); those in the background run on.
    pub fn stop_apart(&self, name: &str) -> Vec<u32> {
        self.stop_owned(|o| matches!(o, crate::Owner::Apart(n) if n == name))
    }

    fn stop_owned(&self, whose: impl Fn(&crate::Owner) -> bool) -> Vec<u32> {
        let ids: Vec<u32> =
            self.list().into_iter().filter(|i| i.running && !i.background && whose(&i.owner)).map(|i| i.id).collect();
        for id in &ids {
            self.stop(*id);
        }
        ids
    }

    /// Stops every job (the session ends).
    pub fn stop_all(&self) {
        for i in self.list() {
            if i.running {
                self.stop(i.id);
            }
        }
    }
}

fn tail_of(out: &Mutex<VecDeque<u8>>, chars: usize) -> String {
    let bytes: Vec<u8> = out.lock().map(|o| o.iter().copied().collect()).unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    let n = text.chars().count();
    if n <= chars { text.into_owned() } else { text.chars().skip(n - chars).collect() }
}

/// Ends the process group `pid` leads.
pub fn kill_group(pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(pid) = pid.and_then(|p| i32::try_from(p).ok()) {
        let _ = nix::sys::signal::killpg(nix::unistd::Pid::from_raw(pid), nix::sys::signal::Signal::SIGKILL);
    }
    #[cfg(windows)]
    if let Some(pid) = pid {
        // The job's tree, as Windows ends one.
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Book(Mutex<Vec<Vec<String>>>);

    impl Ledger for Book {
        fn running(&self, jobs: &[(u32, String)]) {
            self.0.lock().expect("book").push(jobs.iter().map(|j| j.1.clone()).collect());
        }

        fn still_runs(&self, command: &str) -> Option<u32> {
            (command == "serve").then_some(4242)
        }
    }

    #[tokio::test]
    async fn the_running_ones_are_kept_and_one_left_from_before_is_not_started_again() {
        let jobs = Jobs::default();
        let book = Arc::new(Book::default());
        jobs.keep_in(book.clone());
        let d = tempfile::tempdir().expect("temp");
        let args = ["-c".to_string(), "sleep 0.2".to_string()];
        let owner = crate::Owner::default();
        let no = jobs.start("serve", "sh", &args, d.path(), &[], true, &owner).expect_err("it runs already");
        assert!(no.to_string().contains("4242"), "{no}");
        let id = jobs.start("build", "sh", &args, d.path(), &[], true, &owner).expect("started");
        assert!(jobs.wait(id, Duration::from_secs(10)).await);
        for _ in 0..100 {
            if book.0.lock().expect("book").len() > 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(*book.0.lock().expect("book"), [vec!["build".to_string()], vec![]]);
    }

    #[tokio::test]
    async fn a_job_runs_on_and_tells_when_it_ends() {
        let jobs = Jobs::default();
        let mut ended = jobs.listen();
        jobs.begin_turn(7);
        let d = tempfile::tempdir().expect("temp");
        let id = jobs
            .start(
                "echo built",
                "sh",
                &["-c".into(), "echo building; echo built".into()],
                d.path(),
                &[],
                false,
                &crate::Owner::Session(Some(7)),
            )
            .expect("start");
        let e = tokio::time::timeout(Duration::from_secs(10), ended.recv()).await.expect("in time").expect("told");
        assert_eq!((e.id, e.exit, e.stopped), (id, Some(0), false));
        assert_eq!(e.tail, "building\nbuilt\n");
        let info = jobs.info(id).expect("info");
        assert_eq!(info.owner.turn(), Some(7));
        assert!(!info.stopped && info.ended_ms.is_some_and(|e| e >= info.started_ms));
    }

    #[tokio::test]
    async fn a_secret_a_job_says_in_two_pieces_is_hidden_from_its_output_and_its_end() {
        let jobs = Jobs::default();
        let mut ended = jobs.listen();
        let d = tempfile::tempdir().expect("temp");
        let (a, b) = ("ghp_R7tQ2mZx", "9KpL4vNc8WsB1dYf6HgJ3uTa5EoI");
        // The second piece comes once the first was read, with the other pipe's words between them.
        let script = format!(
            "printf 'up {a}'; while [ ! -e go ]; do sleep 0.05; done; echo between >&2; printf '{b}\\n'; echo done"
        );
        let id = jobs
            .start("x", "sh", &["-c".into(), script], d.path(), &[], false, &crate::Owner::default())
            .expect("start");
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while jobs.output(id, 100).as_deref() == Some("") && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(jobs.output(id, 100).as_deref(), Some("up "), "what may be a secret is not shown yet");
        std::fs::write(d.path().join("go"), "").expect("write");
        let e = tokio::time::timeout(Duration::from_secs(10), ended.recv()).await.expect("in time").expect("told");
        assert!(e.tail.contains("[secret hidden: GitHub token]\ndone\n") && e.tail.contains("between\n"), "{}", e.tail);
        assert!(!e.tail.contains("R7tQ2") && !e.tail.contains("5EoI"), "{}", e.tail);
    }

    #[tokio::test]
    async fn stopping_a_turns_jobs_leaves_the_background_ones() {
        let jobs = Jobs::default();
        let mut ended = jobs.listen();
        let mut ends = jobs.ends();
        jobs.begin_turn(3);
        let d = tempfile::tempdir().expect("temp");
        let sleep = |name: &str, background: bool, owner: crate::Owner| {
            jobs.start(name, "sh", &["-c".into(), "sleep 30".into()], d.path(), &[], background, &owner).expect("start")
        };
        let long = sleep("sleep", false, crate::Owner::Session(Some(3)));
        let server = sleep("server", true, crate::Owner::Session(Some(3)));
        // A sub-agent at work for the turn: its job is the turn's. A background task's is its own.
        let helper = sleep("helper", false, crate::Owner::Turn(3));
        let task = sleep("task", false, crate::Owner::Apart("task 1".into()));
        assert_eq!(jobs.stop_turn(3), vec![long, helper]);
        assert!(jobs.info(task).expect("info").running, "a background task's job runs on past the turn's stop");
        assert_eq!(jobs.info(task).expect("info").owner.turn(), None);
        for _ in 0..2 {
            let e = tokio::time::timeout(Duration::from_secs(10), ended.recv()).await.expect("in time").expect("told");
            assert!(e.stopped && [long, helper].contains(&e.id));
        }
        assert!(jobs.info(long).expect("info").stopped);
        let mut stopped = vec![ends.recv().await, ends.recv().await];
        stopped.sort();
        assert_eq!(stopped, vec![Some(long), Some(helper)]);
        // The task stopped: its own job with it, and no other task's.
        assert_eq!(jobs.stop_apart("task 2"), Vec::<u32>::new());
        assert_eq!(jobs.stop_apart("task 1"), vec![task]);
        assert_eq!(tokio::time::timeout(Duration::from_secs(10), ends.recv()).await.expect("in time"), Some(task));
        assert!(jobs.info(server).expect("info").running);
        jobs.stop_all();
        assert!(jobs.wait(server, Duration::from_secs(10)).await);
        // The one in the background tells its end there too, though no turn is started by it.
        assert_eq!(tokio::time::timeout(Duration::from_secs(10), ends.recv()).await.expect("in time"), Some(server));
    }
}
