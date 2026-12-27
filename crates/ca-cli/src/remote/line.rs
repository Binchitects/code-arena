//! The one ssh of a window: signed in once, and everything done over it, one thing after another. The host is looked at,
//! a build is put there, its folders are listed, and at last the session's program takes the line over.
//!
//! On the host a small loop of `sh` reads a line, runs it, and says how it ended ([`LOOP`]). The next line is written only
//! after that, so nothing sent can be read by a command it was not for: each command's input is empty but for the two
//! that are meant to read ([`Line::put`], [`Line::begin`]). What the host says has an end too: a line's answer, and what
//! comes on ssh's error output before the session.

use std::collections::VecDeque;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout};
use tokio::sync::Notify;

use super::ask::{End, Kind, Run};
use super::{Failed, Probe, SESSION_MISSED, Ssh, Target, Why, no_console, package_folder, quote, why_not};

/// What is started on the host, in `sh` whatever the login shell is.
const LOOP: &str = r#"sh -c 'echo ca_sh; while read -r l; do eval "$l"; echo "ca_end=$?"; done'"#;

/// The most one line's answer may be, and what comes on the error output before the session.
const MOST_SAID: usize = 1024 * 1024;
const MOST_WORDS: usize = 64 * 1024;
/// The most of one line of the error output that is kept, and how many lines.
const MOST_WORD: usize = 4096;
const LAST: usize = 20;
/// How long the host may take to sign in (the time a question is open is not counted), and to answer a line.
const ANSWER: Duration = Duration::from_secs(60);
/// How long the host may take none of what is sent.
const IDLE: Duration = Duration::from_secs(60);
/// A question open for longer than this may have outlasted the host's patience (`LoginGraceTime`).
const LONG: Duration = Duration::from_secs(20);

/// What is said on ssh's error output: its own words and the host's, the last lines kept.
#[derive(Default)]
pub struct Words {
    said: Mutex<Kept>,
    much: Notify,
}

#[derive(Default)]
struct Kept {
    last: VecDeque<String>,
    bytes: usize,
    /// The session has begun: its words go to the log, however many.
    session: bool,
    over: bool,
}

impl Words {
    fn lock(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.said.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn last(&self) -> String {
        self.lock().last.iter().map(String::as_str).collect::<Vec<_>>().join("\n")
    }

    /// Waits until more was said than may be.
    async fn over(&self) {
        loop {
            let told = self.much.notified();
            if self.lock().over {
                return;
            }
            told.await;
        }
    }

    /// The error output read to its end.
    async fn hear(self: Arc<Self>, mut from: ChildStderr) {
        let mut line: Vec<u8> = Vec::new();
        let mut piece = vec![0u8; 4096];
        loop {
            let n = from.read(&mut piece).await.unwrap_or(0);
            for b in &piece[..n] {
                match b {
                    b'\n' => self.line(&mut line),
                    _ if line.len() < MOST_WORD => line.push(*b),
                    _ => {}
                }
            }
            if n == 0 {
                self.line(&mut line);
                return;
            }
            let mut kept = self.lock();
            kept.bytes += n;
            if !kept.session && kept.bytes > MOST_WORDS {
                kept.over = true;
                self.much.notify_waiters();
                return;
            }
        }
    }

    fn line(&self, line: &mut Vec<u8>) {
        // (They are shown, and kept in the log: with nothing in them that acts there.)
        let text = crate::forge::visible(&String::from_utf8_lossy(line)).trim_end().to_string();
        line.clear();
        if text.is_empty() {
            return;
        }
        crate::log::line(&format!("host: {text}"));
        let mut kept = self.lock();
        kept.last.push_back(text);
        if kept.last.len() > LAST {
            kept.last.pop_front();
        }
    }
}

/// What a line answered: all it said, its errors too, and its end.
#[derive(Debug)]
pub struct Said {
    pub code: i32,
    pub out: String,
}

impl Said {
    /// What it said after `key` (`ca_home=`).
    fn after<'a>(&'a self, key: &str) -> Option<&'a str> {
        self.out.lines().find_map(|l| l.trim().strip_prefix(key))
    }
}

/// What a program on the line ([`Line::begin`]) said, or how it ended.
pub enum Heard {
    Line(String),
    Ended(i32),
}

/// A signed-in ssh, nothing running on it.
pub struct Line {
    t: Target,
    child: Child,
    to: ChildStdin,
    from: From,
    words: Arc<Words>,
    heard: Option<tokio::task::JoinHandle<()>>,
}

/// What the host says, read a line at a time.
struct From {
    out: BufReader<ChildStdout>,
    /// The line being read, as far as it came.
    part: Vec<u8>,
    words: Arc<Words>,
    host: String,
}

impl From {
    fn much(&self) -> Failed {
        Failed::new(Why::Much, format!("{} said too much.", self.host))
    }

    /// The host's next line, `left` bytes at most (taken off it); none when the line has gone. Dropped half way it loses
    /// nothing.
    async fn next(&mut self, left: &mut usize) -> Result<Option<String>, Failed> {
        loop {
            let buf = tokio::select! {
                biased;
                () = self.words.over() => None,
                got = self.out.fill_buf() => Some(got.unwrap_or(&[])),
            };
            let Some(buf) = buf else { return Err(self.much()) };
            let (n, whole) = match buf.iter().position(|b| *b == b'\n') {
                Some(at) => (at + 1, true),
                None => (buf.len(), false),
            };
            if n > *left {
                return Err(self.much());
            }
            let none = n == 0;
            self.part.extend_from_slice(&buf[..n]);
            self.out.consume(n);
            *left -= n;
            if whole || none {
                let line = std::mem::take(&mut self.part);
                if none && line.is_empty() {
                    return Ok(None);
                }
                return Ok(Some(String::from_utf8_lossy(&line).trim_end_matches(['\n', '\r']).to_string()));
            }
        }
    }
}

/// The line once it is the session's program's.
pub struct Session {
    pub child: Child,
    pub to: ChildStdin,
    pub from: BufReader<ChildStdout>,
    pub words: Arc<Words>,
    pub heard: Option<tokio::task::JoinHandle<()>>,
}

/// Why an ssh was ended for its questions, as the person is told.
fn ended(t: &Target, end: &End) -> Failed {
    let host = t.label();
    match end {
        End::Cancelled => Failed::new(Why::Cancelled, format!("Connecting to {host} was cancelled.")),
        End::Unasked(kind) => {
            let what = match kind {
                Kind::Password => format!("{host} asks for your password again."),
                Kind::Passphrase => "Your key's passphrase is asked for again.".into(),
                Kind::Key => format!("ssh asks whether {host} is the right computer."),
                Kind::Host => format!("{host} asks a question of its own again (a password or a code, perhaps)."),
                Kind::Confirm | Kind::Notice => "ssh asks for your yes, or for your security key.".into(),
            };
            Failed::new(Why::Asks, format!("{what} Press Reconnect to answer."))
        }
    }
}

/// `f`, for as long as `most` without the time questions were open, and until ssh is to end for one.
async fn within<T>(t: &Target, run: &Run, most: Duration, f: impl Future<Output = T>) -> Result<T, Failed> {
    let started = Instant::now();
    tokio::pin!(f);
    loop {
        tokio::select! {
            biased;
            end = run.over() => return Err(ended(t, &end)),
            got = &mut f => return Ok(got),
            () = tokio::time::sleep(Duration::from_secs(1)) => {
                if started.elapsed().saturating_sub(run.waited()) > most {
                    return Err(slow(t));
                }
            }
        }
    }
}

fn slow(t: &Target) -> Failed {
    Failed::new(Why::Unreachable, format!("{} did not answer within a minute.", t.label()))
}

impl Line {
    /// Signs in. Dropped before its end (or the line after it), it ends ssh, and with it the jump hosts' own.
    pub async fn open(ssh: &Ssh, t: &Target, run: Run) -> Result<Line, Failed> {
        let mut args = ssh.args(SESSION_MISSED);
        // A `LocalForward` of the person's that a window before holds already is no reason to end.
        args.extend(["-o".into(), "ExitOnForwardFailure=no".into()]);
        args.extend(t.args());
        args.push(LOOP.into());
        let mut c = run.command(args);
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        no_console(&mut c);
        let mut child = c.spawn().map_err(|e| ssh.not_started(&e))?;
        let (Some(to), Some(from), Some(err)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else {
            return Err(Failed::new(Why::Other, "ssh gave no input or output."));
        };
        let words = Arc::new(Words::default());
        let heard = Some(tokio::spawn(words.clone().hear(err)));
        let from = From { out: BufReader::new(from), part: Vec::new(), words: words.clone(), host: t.label() };
        let mut line = Line { t: t.clone(), child, to, from, words, heard };
        let mut left = MOST_SAID;
        let signed_in = async {
            // What the login's own files print comes first.
            while let Some(l) = line.from.next(&mut left).await? {
                if l.trim_end().ends_with("ca_sh") {
                    return Ok(true);
                }
            }
            Ok::<bool, Failed>(false)
        };
        if !within(t, &run, ANSWER, signed_in).await?? {
            return Err(line.not_open(ssh, &run).await);
        }
        run.signed_in();
        // ssh's words so far are of the way in (a password refused before the right one): not of what ends it later.
        line.words.lock().last.clear();
        Ok(line)
    }

    /// Why the host's loop never said it is there.
    async fn not_open(mut self, ssh: &Ssh, run: &Run) -> Failed {
        let code = self.code().await;
        let words = self.words.last();
        let (t, host) = (&self.t, self.t.label());
        if code == Some(127) && run.alone() && words.contains(&*ssh.program.to_string_lossy()) {
            return ssh.not_started(&std::io::ErrorKind::NotFound.into());
        }
        let mut f = why_not(t, code, &words);
        // The command that helps names a host for the person to run it with. A host on the way can write ssh's own words
        // there (its greeting comes on the same output): one it could name that is not on this way is not told.
        if f.why == Why::HostKeyChanged
            && let Some(name) = super::changed_name(&words)
            && !run.knows(name).await
        {
            f = why_not(t, code, super::CHANGED);
        }
        if code != Some(255) {
            // Signed in, and no `sh` there: the caller asks what the host is.
            return if code.is_some() { Failed::new(Why::NoShell, f.text) } else { f };
        }
        let refused = matches!(f.why, Why::Auth | Why::SecondFactor | Why::HostKey);
        if refused && !run.called() {
            let version = super::ask::said_by(ssh, &["-V".into()]).await;
            if let Some((major, minor)) = super::ask::version_of(&version).filter(|v| *v < (8, 4)) {
                let text = format!(
                    "This computer's ssh (OpenSSH {major}.{minor}) cannot ask through a window: 8.4 or later is needed. \
                     Or use a key held by ssh-agent."
                );
                return Failed::new(f.why, text);
            }
        }
        let gone = ["closed", "reset", "timed out", "broken pipe", "disconnected"];
        let last = words.lines().next_back().unwrap_or("").to_lowercase();
        if f.why == Why::Unreachable && run.longest() >= LONG && gone.iter().any(|w| last.contains(w)) {
            return Failed::new(Why::Asks, format!("{host} stopped waiting for the answer. Press Reconnect."));
        }
        f
    }

    /// How ssh ended, waited for a moment, its last words read.
    async fn code(&mut self) -> Option<i32> {
        ended_with(&mut self.child, &mut self.heard).await
    }

    /// The line went while something was asked of it.
    async fn gone(&mut self) -> Failed {
        let code = self.code().await;
        let words = self.words.last();
        if words.trim().is_empty() {
            return Failed::new(Why::Unreachable, format!("The link to {} dropped.", self.t.label()));
        }
        why_not(&self.t, code, &words)
    }

    async fn write(&mut self, line: &str) -> Result<(), Failed> {
        // A line's end in it would make two of it, the second read by nobody it was meant for.
        if line.contains(['\n', '\r', '\0']) {
            return Err(Failed::new(Why::Other, "A name with a line break in it is not sent to a host."));
        }
        let sent = async {
            self.to.write_all(line.as_bytes()).await?;
            self.to.write_all(b"\n").await?;
            self.to.flush().await
        };
        if sent.await.is_err() {
            return Err(self.gone().await);
        }
        Ok(())
    }

    /// One line of `sh`, its input empty: all it said, and its end.
    pub async fn say(&mut self, script: &str) -> Result<Said, Failed> {
        self.say_within(script, ANSWER).await
    }

    async fn say_within(&mut self, script: &str, most: Duration) -> Result<Said, Failed> {
        self.write(&format!("{{ {script}; }} </dev/null 2>&1")).await?;
        let mut left = MOST_SAID;
        let answer = async {
            let mut out = String::new();
            while let Some(l) = self.from.next(&mut left).await? {
                match end_of(&l) {
                    Some((before, code)) => return Ok(Some(Said { code, out: out + before })),
                    None => out.push_str(&(l + "\n")),
                }
            }
            Ok::<_, Failed>(None)
        };
        match tokio::time::timeout(most, answer).await {
            Ok(Ok(Some(said))) => Ok(said),
            Ok(Ok(None)) => Err(self.gone().await),
            Ok(Err(f)) => Err(f),
            Err(_) => Err(slow(&self.t)),
        }
    }

    /// What the host has (see [`Probe`]).
    pub async fn probe(&mut self) -> Result<Probe, Failed> {
        let v = ca_core::VERSION;
        let script = format!(
            "echo \"ca_os=$(uname -s)\"; echo \"ca_arch=$(uname -m)\"; echo \"ca_home=$HOME\"; \
             for c in \"$HOME/.code-arena/bin/code-arena-{v}\" \"$HOME/.code-arena/bin/code-arena\" \
             \"$(command -v code-arena 2>/dev/null)\"; do \
             if [ -n \"$c\" ] && [ -f \"$c\" ] && [ -x \"$c\" ]; then \
             printf 'ca_found=%s\\t%s\\t%s\\n' \"$c\" \"$(\"$c\" --version 2>/dev/null | head -n 1)\" \
             \"$(cksum < \"$c\" 2>/dev/null || sha256sum < \"$c\" 2>/dev/null || shasum -a 256 < \"$c\" 2>/dev/null \
             || ls -lLn \"$c\" 2>/dev/null)\"; fi; done"
        );
        let said = self.say(&script).await?;
        Ok(super::probe_of(&said.out))
    }

    /// The build at `build`, whose SHA-256 is `sum`, put on the host as `~/.code-arena/bin/code-arena-VERSION`: its sum
    /// checked there before it is put in place, and its path there. `progress`: the bytes sent so far.
    pub async fn put(&mut self, build: &Path, sum: &str, mut progress: impl FnMut(u64)) -> Result<String, Failed> {
        let other = |e: std::io::Error| Failed::new(Why::Other, format!("{} could not be read: {e}", build.display()));
        let mut file = tokio::fs::File::open(build).await.map_err(other)?;
        let size = file.metadata().await.map_err(other)?.len();
        let v = ca_core::VERSION;
        // A release's package is unpacked there (its one program taken out of its folder); a program is put as it is.
        let place = match package_folder(build) {
            Some(folder) => format!(
                "x=\"$f.x\"; rm -rf \"$x\"; mkdir -p \"$x\" && tar -xzf \"$f\" -C \"$x\" {q} && chmod 755 \"$x\"/{q} && \
                 touch \"$x\"/{q} && mv -f \"$x\"/{q} \"$p\"; r=$?; rm -rf \"$x\" \"$f\"; [ $r = 0 ]",
                q = quote(&format!("{folder}/code-arena"))
            ),
            None => "chmod 755 \"$f\" && mv -f \"$f\" \"$p\"".to_string(),
        };
        // The bytes are read by `head` alone. Where it cannot (a full disk), the rest of them goes nowhere, and never to
        // the loop as lines to run.
        let script = format!(
            "{{ d=\"$HOME/.code-arena/bin\"; p=\"$d/code-arena-{v}\"; f=\"$d/.code-arena-{v}.$$.part\"; \
             if mkdir -p \"$d\" && true > \"$f\"; then echo ca_go; \
             head -c {size} > \"$f\" || {{ rm -f \"$f\"; echo ca_no; exec cat > /dev/null; }}; \
             s=$( (sha256sum \"$f\" 2>/dev/null || shasum -a 256 \"$f\") </dev/null | cut -d ' ' -f 1); \
             if [ \"$s\" = {sum} ]; then if {{ {place}; }} </dev/null; then w=$(\"$p\" --version 2>&1 </dev/null); \
             echo \"ca_runs=$? $w\"; echo \"ca_put=$p\"; fi; \
             else rm -f \"$f\"; echo \"ca_sum=$s\"; fi; fi; }} 2>&1"
        );
        self.write(&script).await?;
        // Nothing is sent before the file is open there: a home that cannot be written says so itself.
        let mut left = MOST_SAID;
        let mut words = String::new();
        loop {
            let next = tokio::time::timeout(ANSWER, self.from.next(&mut left)).await.map_err(|_| slow(&self.t))??;
            let Some(l) = next else { return Err(self.gone().await) };
            if l.trim() == "ca_go" {
                break;
            }
            if end_of(&l).is_some() {
                return Err(self.not_put(&words));
            }
            words.push_str(&(l + "\n"));
        }
        let mut piece = vec![0u8; 64 * 1024];
        let mut sent = 0u64;
        while sent < size {
            let most = piece.len().min(usize::try_from(size - sent).unwrap_or(usize::MAX));
            let n = file.read(&mut piece[..most]).await.map_err(other)?;
            if n == 0 {
                // Shorter than it was a moment ago: the host waits for the rest, so the line ends with this.
                return Err(Failed::new(Why::Other, format!("{} changed while it was sent.", build.display())));
            }
            tokio::select! {
                biased;
                came = self.from.next(&mut left) => match came? {
                    Some(l) => {
                        if l.trim() == "ca_no" {
                            return Err(self.not_put(&words));
                        }
                        words.push_str(&(l + "\n"));
                        // (That piece may have been written in part: only an end comes after such words.)
                        return Err(self.rest(&mut left, words).await);
                    }
                    None => return Err(self.gone().await),
                },
                wrote = tokio::time::timeout(IDLE, self.to.write_all(&piece[..n])) => match wrote {
                    Ok(Ok(())) => {}
                    Ok(Err(_)) => return Err(self.gone().await),
                    Err(_) => return Err(slow(&self.t)),
                },
            }
            sent += n as u64;
            progress(sent);
        }
        if self.to.flush().await.is_err() {
            return Err(self.gone().await);
        }
        let said = loop {
            let next = tokio::time::timeout(ANSWER, self.from.next(&mut left)).await.map_err(|_| slow(&self.t))??;
            let Some(l) = next else { return Err(self.gone().await) };
            if l.trim() == "ca_no" {
                return Err(self.not_put(&words));
            }
            match end_of(&l) {
                Some((before, code)) => break Said { code, out: words + before },
                None => words.push_str(&(l + "\n")),
            }
        };
        let host = self.t.label();
        if let Some(there) = said.after("ca_sum=") {
            return Err(Failed::new(
                Why::Other,
                format!(
                    "The copy on {host} is not the file sent (its SHA-256 is {there}, this one's {sum}): it was taken \
                     away."
                ),
            ));
        }
        let Some(path) = said.after("ca_put=") else { return Err(self.not_put(&said.out)) };
        // 126: the file is there, and may not be run (a folder mounted `noexec`), or is of another system.
        if let Some(words) = said.after("ca_runs=126") {
            return Err(Failed::new(
                Why::NoProgram,
                format!(
                    "The program was put there but may not run in that folder: {host} says {}",
                    shown(words.trim())
                ),
            ));
        }
        Ok(path.to_string())
    }

    /// The last words of a sending that the host broke off.
    async fn rest(&mut self, left: &mut usize, mut words: String) -> Failed {
        let more = async {
            while let Ok(Some(l)) = self.from.next(left).await {
                if l.trim() == "ca_no" || end_of(&l).is_some() {
                    break;
                }
                words.push_str(&(l + "\n"));
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(5), more).await;
        self.not_put(&words)
    }

    /// The host's own words for why the build is not there.
    fn not_put(&self, words: &str) -> Failed {
        let last = words.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("it did not say why");
        let text = format!("The build could not be put on {}: {}", self.t.label(), shown(last));
        Failed::new(Why::NoProgram, text)
    }

    /// A program of the host's started on the line's own input: what it reads is [`Line::send`], what it says and its end
    /// [`Line::heard`]. The line is free again after its end.
    pub async fn begin(&mut self, command: &str) -> Result<(), Failed> {
        self.write(command).await
    }

    /// A message for the program that runs. Should it have ended just now, the loop reads it: nothing in it is anything
    /// to a shell but one odd word.
    pub async fn send(&mut self, m: &Value) -> Result<(), Failed> {
        self.write(&inert(m)).await
    }

    pub async fn heard(&mut self) -> Result<Heard, Failed> {
        let mut left = MOST_SAID.saturating_sub(self.from.part.len());
        match self.from.next(&mut left).await? {
            Some(l) => Ok(match end_of(&l) {
                Some((_, code)) => Heard::Ended(code),
                None => Heard::Line(l),
            }),
            None => Err(self.gone().await),
        }
    }

    /// Waits while nothing is asked of the line: why it went.
    pub async fn idle(&mut self) -> Failed {
        loop {
            match self.heard().await {
                Ok(_) => {}
                Err(f) => return f,
            }
        }
    }

    /// The line given to the session's program for good.
    pub async fn session(mut self, command: &str) -> Result<Session, Failed> {
        self.words.lock().session = true;
        // Where it cannot be started, nothing the window sends is run.
        self.write(&format!("exec {command}; exit 127")).await?;
        Ok(Session { child: self.child, to: self.to, from: self.from.out, words: self.words, heard: self.heard })
    }
}

/// How ssh ended, waited for two seconds at most (stopped then), with its last words read.
pub async fn ended_with(child: &mut Child, heard: &mut Option<tokio::task::JoinHandle<()>>) -> Option<i32> {
    let code = match tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
        Ok(Ok(s)) => s.code(),
        _ => {
            let _ = child.start_kill();
            None
        }
    };
    if let Some(h) = heard.take() {
        let _ = tokio::time::timeout(Duration::from_secs(2), h).await;
    }
    code
}

/// Whether the host is a Windows, asked in a run of its own: there is no `sh` there. Told by a name that is the same in
/// every language of it.
pub async fn is_windows(ssh: &Ssh, t: &Target, run: Run) -> Result<bool, Failed> {
    let mut args = ssh.args(3);
    args.extend(t.args());
    args.push("cmd /c ver".into());
    let mut c = run.command(args);
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    no_console(&mut c);
    let mut child = c.spawn().map_err(|e| ssh.not_started(&e))?;
    let out = child.stdout.take();
    let asked = async {
        let mut said = Vec::new();
        if let Some(out) = out {
            let _ = out.take(4096).read_to_end(&mut said).await;
        }
        (child.wait().await.ok().and_then(|s| s.code()), said)
    };
    let (code, said) = within(t, &run, ANSWER, asked).await?;
    if code != Some(255) {
        run.signed_in();
    }
    Ok(String::from_utf8_lossy(&said).contains("Microsoft Windows"))
}

/// A line of the loop's that says a command ended: what stood before it on the line, and the end.
fn end_of(line: &str) -> Option<(&str, i32)> {
    let (before, code) = line.trim_end().rsplit_once("ca_end=")?;
    Some((before, code.parse().ok()?))
}

/// A host's words in a sentence of ours.
fn shown(words: &str) -> String {
    let words = crate::forge::visible(words);
    match words.char_indices().nth(400) {
        Some((end, _)) => format!("{}…", &words[..end]),
        None => words,
    }
}

/// A message as JSON in which no letter is one a shell acts on inside double quotes (`$`, a backtick), nor outside them
/// between its words.
fn inert(m: &Value) -> String {
    m.to_string().replace('$', "\\u0024").replace('`', "\\u0060").replace('!', "\\u0021")
}

#[cfg(all(test, target_os = "linux"))]
#[path = "line_tests.rs"]
mod tests;
