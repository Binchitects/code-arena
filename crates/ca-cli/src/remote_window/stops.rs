//! A Stop that has not reached the host yet, and must: pressed while the link was down, or as the window closed. It is
//! kept in a file of this computer's (`remote-kept/HASH.stop`, its owner's alone: it holds the key the host is shown),
//! and brought there by the window's next link, or, once the window has gone, by a `code-arena sessions --stop SESSION`
//! of its own (started as the window goes, and at the next start of Code Arena), which tries until the host took it or
//! the session's own limit is past.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, BufReader};

use super::{Ended, Said, claim_key, session_line, their_hello};
use crate::remote::{Ssh, Target};
use crate::remote_face::{PROTOCOL, check, hello};

/// How long one try may take, a host that must end the driver before included.
const TRY: Duration = Duration::from_secs(90);
/// The waits between two tries: the first, and the longest.
const PAUSE: (Duration, Duration) = (Duration::from_secs(1), Duration::from_secs(30));

/// A Stop kept, and all that brings it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub host: String,
    pub folder: Option<String>,
    pub session: String,
    pub key: String,
    /// The host's Code Arena, and the version it is of (this computer's may be another by then).
    pub program: String,
    pub version: String,
    /// The turn it was pressed in (its `turn_start`'s `at`).
    pub stop: Option<u64>,
    /// The session is to end too.
    pub end: bool,
    /// Tried no longer than this (milliseconds since 1970).
    pub until: i64,
}

/// The file of a session on a host: this computer's alone, named by neither.
pub(super) fn file(data: &Path, host: &str, session: &str) -> PathBuf {
    use sha2::Digest;
    let host = Target::parse(host).map(|t| claim_key(&t, None).display().to_string()).unwrap_or_default();
    let name: String = sha2::Sha256::digest(format!("{host}\n{session}")).iter().map(|b| format!("{b:02x}")).collect();
    data.join("remote-kept").join(format!("{name}.stop"))
}

/// Kept, in place of one before.
pub fn keep(data: &Path, k: &Kept) {
    let to = file(data, &k.host, &k.session);
    let new = to.with_extension(format!("{}.new", std::process::id()));
    let wrote = to.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| {
        crate::remote::write_private(&new, serde_json::to_string(k).unwrap_or_default().as_bytes())?;
        std::fs::rename(&new, &to)
    });
    if let Err(e) = wrote {
        crate::log::line(&format!("the Stop for {} could not be kept: {e}", k.host));
    }
}

/// It reached the host, or there is nothing left for it to stop.
pub fn done(data: &Path, host: &str, session: &str) {
    let _ = std::fs::remove_file(file(data, host, session));
}

fn read(file: &Path) -> Option<Kept> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/// Those kept that may still be brought, with their files; one out of date is taken away.
fn all(data: &Path) -> Vec<(PathBuf, Kept)> {
    let files = std::fs::read_dir(data.join("remote-kept")).into_iter().flatten().flatten().map(|e| e.path());
    let mut out = Vec::new();
    for f in files.filter(|f| f.extension().is_some_and(|x| x == "stop")) {
        match read(&f).filter(|k| now() < k.until) {
            Some(k) => out.push((f, k)),
            None => drop(std::fs::remove_file(&f)),
        }
    }
    out
}

pub(super) fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// The one kept for `session`.
pub fn find(data: &Path, session: &str) -> Option<(PathBuf, Kept)> {
    all(data).into_iter().find(|(_, k)| k.session == session)
}

/// The Stop kept for `session` brought by a process of its own, which lives on when this one ends.
pub fn bring(exe: &Path, data: &Path, session: &str) {
    if find(data, session).is_none() {
        return;
    }
    let mut c = std::process::Command::new(exe);
    c.args(["sessions", "--stop", session]);
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    crate::schedules::own_group(&mut c);
    // CREATE_NO_WINDOW: a console of its own that is never shown.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000);
    match c.spawn() {
        // Waited for, so that it is not left behind as a process that ended.
        Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
        Err(e) => crate::log::line(&format!("a Stop for the host could not be brought there: {e}")),
    }
}

/// Those an earlier window left, brought now.
pub fn bring_left(exe: &Path, data: &Path) {
    for (_, k) in all(data) {
        bring(exe, data, &k.session);
    }
}

/// The Stop kept in the file `of` brought to its host over a connection of its own: tried until the host took it, a
/// window's link did it instead, or its time is past. What came of it.
pub async fn deliver(ssh: &Ssh, (of, kept): (PathBuf, Kept)) -> Result<String, String> {
    // One process brings it.
    let one = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(of.with_extension("bringing"));
    let one = one.map_err(|e| format!("{}: {e}", of.display()))?;
    if matches!(one.try_lock(), Err(std::fs::TryLockError::WouldBlock)) {
        return Ok(format!("The Stop is being brought to {} already.", kept.host));
    }
    let mut pause = PAUSE.0;
    let mut told = false;
    let came = loop {
        // As it is now: a window that took the session up again has taken it away, and one may have changed it.
        let Some(k) = read(&of) else { break Ok(format!("The Stop has reached {}.", kept.host)) };
        if now() >= k.until {
            break Err(format!("{} could not be reached in time: its session has ended by itself.", k.host));
        }
        let why = match tokio::time::timeout(TRY, once(ssh, &k)).await {
            Ok(Ok(true)) => break Ok(format!("The Stop has reached {}.", k.host)),
            Ok(Ok(false)) => break Ok(format!("Nothing was left to stop on {}.", k.host)),
            Ok(Err(e)) => e,
            Err(_) => format!("{} did not answer.", k.host),
        };
        crate::log::line(&format!("a Stop for the host: {why}"));
        if !std::mem::replace(&mut told, true) {
            eprintln!("{} It is tried again until the host takes it.", crate::forge::visible(&why));
        }
        tokio::time::sleep(pause).await;
        pause = (pause * 2).min(PAUSE.1);
    };
    let _ = std::fs::remove_file(&of);
    let _ = std::fs::remove_file(of.with_extension("bringing"));
    came
}

/// One try: whether the host took it (false: nothing is left there to stop), or why it is not known.
async fn once(ssh: &Ssh, k: &Kept) -> Result<bool, String> {
    let t = Target::parse(&k.host)?;
    let words = ["--resume".to_string(), k.session.clone()];
    let mut child = ssh
        .session(&t, &k.program, k.folder.as_deref(), &words, false)
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| ssh.not_started(&e).text)?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err("ssh gave no input or output.".into());
    };
    let mut lines = tokio::io::AsyncBufReadExt::lines(BufReader::new(stdout));
    let theirs = their_hello(&mut lines).await.map_err(|e| format!("{} could not be reached: {e}.", k.host))?;
    check(&theirs, PROTOCOL, &k.version, "Stop", "host")?;
    if theirs["holds"] != true {
        return Err(format!("On {} no session goes on without its window now.", k.host));
    }
    let attach = json!({"key": k.key, "stop": k.stop, "end": k.end, "only": true});
    let ours = hello(PROTOCOL, &k.version, json!({"holds": true, "attach": attach}));
    let sent = stdin.write_all(format!("{ours}\n").as_bytes()).await;
    sent.map_err(|e| e.to_string())?;
    stdin.flush().await.map_err(|e| e.to_string())?;
    let said: Value = session_line(&mut lines, &Said::new(), TRY).await.map_err(|e| match e {
        Ended::Refused(e) => e,
        Ended::Gone => format!("The link to {} dropped.", k.host),
    })?;
    said["stopped"].as_bool().ok_or_else(|| format!("The session on {} did not answer.", k.host))
}
