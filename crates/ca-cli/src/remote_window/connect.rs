//! A host connected to, by one line (`remote::line`): signed in, looked at, this version's build put there when the person
//! says so, its folder chosen; and the messages of the window that go with it. A window on a host does this for its own
//! host (`up`); any window does it for another one it was asked to connect to ([`elsewhere`]).

use std::sync::atomic::AtomicBool;

use super::*;
use crate::remote::ask::Asker;
use crate::remote::build::{self, Build};
use crate::remote::known;
use crate::remote::line::{Heard as Said, Line, is_windows};

/// What the person says to a connect that is under way.
pub(super) enum Word {
    /// Yes, put the build there.
    Install,
    /// List this folder (`remote_folders`), or make it first (`remote_folder_new`).
    Folders { m: Value, new: bool },
    /// The session begins in this folder.
    Start(String),
    /// The chooser is closed, or all of it is cancelled.
    Cancel,
}

/// The person's side of one connect, for as long as it lasts.
pub(super) struct Talk {
    ctx: Arc<Ctx>,
    host: String,
    to: mpsc::UnboundedSender<Word>,
    words: mpsc::UnboundedReceiver<Word>,
}

impl Talk {
    /// From now on what is said to `host`'s connect is said to this one.
    pub(super) fn on(ctx: &Arc<Ctx>, host: &str) -> Talk {
        let (to, words) = mpsc::unbounded_channel();
        // One before it hears its end.
        lock(&ctx.talks).insert(host.to_string(), to.clone());
        Talk { ctx: ctx.clone(), host: host.to_string(), to, words }
    }

    async fn next(&mut self) -> Word {
        self.words.recv().await.unwrap_or(Word::Cancel)
    }

    fn cancelled(&self) -> Failed {
        Failed::new(Why::Cancelled, format!("Connecting to {} was cancelled.", self.host))
    }

    /// `f`, unless the person cancels before it is done (which ends it where it is).
    pub(super) async fn unless_cancelled<T>(
        &mut self,
        f: impl Future<Output = Result<T, Failed>>,
    ) -> Result<T, Failed> {
        tokio::pin!(f);
        loop {
            tokio::select! {
                biased;
                word = self.next() => if let Word::Cancel = word {
                    return Err(self.cancelled());
                },
                got = &mut f => return got,
            }
        }
    }
}

impl Drop for Talk {
    fn drop(&mut self) {
        let mut talks = lock(&self.ctx.talks);
        if talks.get(&self.host).is_some_and(|t| t.same_channel(&self.to)) {
            talks.remove(&self.host);
        }
    }
}

impl Ctx {
    /// `word` said to the connect to `host` that is under way: false when there is none.
    pub(super) fn tell(&self, host: &str, word: Word) -> bool {
        lock(&self.talks).get(host).is_some_and(|t| t.send(word).is_ok())
    }

    pub(super) fn asker(&self, t: &Target, to_ui: &broadcast::Sender<String>) -> Arc<Asker> {
        let (ssh, data, program) = (self.ssh.clone(), self.data.clone(), self.program.clone());
        Arc::new(Asker::new(ssh, t.clone(), data, program, to_ui.clone(), self.asks.clone()))
    }
}

/// The `remote_*` messages every window has: true when `m` is one of them (answered off the window's way).
/// `this`: the host this window is on.
pub(super) fn hosts(ctx: &Arc<Ctx>, to_ui: &broadcast::Sender<String>, m: &Value, this: Option<&Arc<Link>>) -> bool {
    let kind = m["type"].as_str().unwrap_or("");
    if !kind.starts_with("remote_") {
        return false;
    }
    let typed = m["host"].as_str().unwrap_or("").to_string();
    let host = Target::parse(&typed).map(|t| t.label()).unwrap_or_else(|_| typed.clone());
    let this = this.filter(|l| l.target.label() == host);
    match kind {
        "remote_hosts" => {
            let hosts = ctx.home.as_deref().map(crate::remote::config_hosts).unwrap_or_default();
            let recent = recent(&ctx.data);
            let known = known::each(&ctx.data);
            let of = |h: &String| known.get(h).map(|k| (h.clone(), k));
            let folders: Vec<Value> = recent
                .iter()
                .filter_map(of)
                .flat_map(|(h, k)| k.folders.iter().map(move |f| json!({"host": h, "folder": f})))
                .collect();
            let failed: Vec<Value> =
                known.iter().filter_map(|(h, k)| Some(json!({"host": h, "error": k.failed.as_ref()?}))).collect();
            say(
                to_ui,
                json!({"type": "remote_hosts", "hosts": hosts, "recent": recent, "folders": folders, "failed": failed}),
            );
        }
        "remote_connect" | "remote_install" => {
            let install = kind == "remote_install";
            match this {
                Some(link) => {
                    if install {
                        link.install.store(true, Ordering::SeqCst);
                    }
                    if lock(&link.wire).writer.is_some() {
                        let home = lock(&link.home).clone().unwrap_or_default();
                        say(to_ui, json!({"type": "remote_connect", "host": host, "status": "ready", "home": home}));
                    } else if !(install && ctx.tell(&host, Word::Install)) {
                        link.wake.notify_waiters();
                    }
                }
                None if install && ctx.tell(&host, Word::Install) => {}
                // (One under way would be left with nobody to cancel it.)
                None => {
                    ctx.tell(&host, Word::Cancel);
                    drop(tokio::spawn(elsewhere(ctx.clone(), to_ui.clone(), typed, install)));
                }
            }
        }
        "remote_folders" | "remote_folder_new" => {
            let new = kind == "remote_folder_new";
            if ctx.tell(&host, Word::Folders { m: m.clone(), new }) || this.is_some_and(|l| !new && asked_there(l, m)) {
                return true;
            }
            say(
                to_ui,
                json!({"type": "remote_folders", "host": host, "path": m["path"], "key": m["key"], "entries": [],
                       "error": format!("{host} is not connected.")}),
            );
        }
        // The folder's chooser closed: that of a window on the host itself stays, as the window has nothing else yet.
        "remote_folders_done" => {
            if this.is_none() {
                ctx.tell(&host, Word::Cancel);
            }
        }
        "remote_cancel" => drop(ctx.tell(&host, Word::Cancel)),
        "remote_start" => {
            let folder = m["folder"].as_str().unwrap_or("").to_string();
            if this.is_some() {
                ctx.tell(&host, Word::Start(folder));
            }
        }
        "remote_open" => {
            if this.is_none() {
                ctx.tell(&host, Word::Cancel);
            }
            say(to_ui, opened(ctx, &typed, m));
        }
        "remote_log" => {
            let to_ui = to_ui.clone();
            tokio::task::spawn_blocking(move || {
                let opened = match crate::log::path().filter(|p| p.is_file()) {
                    Some(log) => crate::ide_media::system_open(&log),
                    None => Err("nothing was written to it yet".into()),
                };
                if let Err(e) = opened {
                    let text = format!("The log could not be opened: {}.", e.trim_end_matches('.'));
                    say(&to_ui, json!({"type": "notice", "text": text, "toast": true}));
                }
            });
        }
        // This window's own (`remote_reconnect`, `remote_forward`): a local window has no link.
        _ => return false,
    }
    true
}

/// A window of its own on the host: on a folder of it, or on none yet, which it asks for itself.
fn opened(ctx: &Ctx, typed: &str, m: &Value) -> Value {
    let folder = m["folder"].as_str().filter(|f| !f.is_empty());
    let mut reply = json!({"type": "remote_open", "host": typed, "folder": m["folder"]});
    let t = match Target::parse(typed) {
        Ok(t) => t,
        Err(e) => {
            reply["error"] = json!(e);
            return reply;
        }
    };
    let label = t.label();
    reply["host"] = json!(label);
    if folder.is_some() {
        remember(&ctx.data, &label);
    }
    let mut c = std::process::Command::new(&ctx.program);
    c.args(["ide", "--ssh", &label]);
    if let Some(f) = folder {
        c.args(["-C", f]);
    }
    if let Some(s) = m["session"].as_str().filter(|s| !s.is_empty()) {
        c.arg(format!("--resume={s}"));
    }
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    match c.spawn() {
        // Waited for once it closes, so no ended window is left behind it.
        Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
        Err(e) => reply["error"] = json!(format!("A new window could not be opened: {e}")),
    }
    reply
}

/// The key a folder of the host's is asked for with over the session itself, and what the window is told then.
const ASKED: &str = "remote_folders:";

/// The host's folders asked of the session that runs there, which knows the message.
fn asked_there(link: &Link, m: &Value) -> bool {
    let key = format!("{ASKED}{}", m["key"]);
    let ask = json!({"type": "folders", "path": m["path"], "files": false, "key": key});
    lock(&link.wire).writer.as_ref().is_some_and(|w| w.send(ask.to_string()).is_ok())
}

/// Whether a line of the session's is its answer to [`asked_there`].
pub(super) fn is_answered_there(line: &str) -> bool {
    begins_as(line, "folders") && line.contains(ASKED)
}

/// That answer as the window's chooser takes it.
pub(super) fn answered_there(link: &Link, line: &str) -> Option<Value> {
    let mut v: Value = serde_json::from_str(line).ok()?;
    let key = serde_json::from_str(v["key"].as_str()?.strip_prefix(ASKED)?).ok()?;
    v["key"] = key;
    Some(listed(v, &link.target.label()))
}

/// A `folders` of the host's as `remote_folders`: names that are no names of one line left out.
fn listed(mut v: Value, host: &str) -> Value {
    v["type"] = json!("remote_folders");
    v["host"] = json!(host);
    if let Some(all) = v["entries"].as_array_mut() {
        all.retain(|e| e["name"].as_str().is_some_and(|n| !n.chars().any(char::is_control)));
    }
    v
}

fn status(to_ui: &broadcast::Sender<String>, host: &str, status: &str, more: Value) {
    let mut v = json!({"type": "remote_connect", "host": host, "status": status});
    if let (Some(o), Value::Object(more)) = (v.as_object_mut(), more) {
        o.extend(more);
    }
    say(to_ui, v);
}

/// Why a connect to a host the window's list names failed, kept for that list until it is connected to. One whose
/// name was only typed is not kept: the list would show every slip of the keys.
pub(super) fn note_failed(ctx: &Ctx, host: &str, f: &Failed) {
    if matches!(f.why, Why::Cancelled | Why::Elsewhere) {
        return;
    }
    let named = |all: Vec<String>| all.iter().any(|h| h == host);
    if named(recent(&ctx.data)) || ctx.home.as_deref().is_some_and(|h| named(crate::remote::config_hosts(h))) {
        let text = f.text.clone();
        keep(&ctx.data, host, move |k| k.failed(&text));
    }
}

/// Why a connect failed, said (`remote_connect{status: "error"}`).
pub(super) fn say_failed(to_ui: &broadcast::Sender<String>, host: &str, f: &Failed) {
    status(to_ui, host, "error", Value::Object(f.said()));
}

/// A host connected to from a window that is not on it: signed in, looked at, its folders listed until the chooser is
/// closed. `install`: the person has said yes to the build before.
pub(super) async fn elsewhere(ctx: Arc<Ctx>, to_ui: broadcast::Sender<String>, typed: String, install: bool) {
    let t = match Target::parse(&typed) {
        Ok(t) => t,
        Err(e) => return say_failed(&to_ui, &typed, &Failed::new(Why::Other, e)),
    };
    let (host, asker) = (t.label(), ctx.asker(&t, &to_ui));
    let mut talk = Talk::on(&ctx, &host);
    let yes = AtomicBool::new(install);
    let done = async {
        let mut line = signed_in(&ctx, &asker, &t, true, &mut talk).await?;
        let program = ready(&ctx, &to_ui, &t, &mut line, &mut talk, &yes).await?;
        choose(&ctx, &to_ui, &t, &program, &mut line, &mut talk).await
    };
    if let Err(f) = done.await
        && f.why != Why::Cancelled
    {
        note_failed(&ctx, &host, &f);
        say_failed(&to_ui, &host, &f);
    }
}

/// The line to a host, signed in. `person`: somebody asked for it, so ssh's questions are shown.
pub(super) async fn signed_in(
    ctx: &Arc<Ctx>,
    asker: &Arc<Asker>,
    t: &Target,
    person: bool,
    talk: &mut Talk,
) -> Result<Line, Failed> {
    let begin = || asker.begin(person).map_err(|e| Failed::new(Why::Other, format!("ssh cannot be asked for: {e}")));
    let run = begin()?;
    let f = match talk.unless_cancelled(Line::open(&ctx.ssh, t, run)).await {
        Err(f) if f.why == Why::NoShell => f,
        done => return done,
    };
    // A host with no `sh`: Windows, most likely. What it is is remembered, so it is asked once.
    let known = known::of(&ctx.data, &t.label()).os;
    if known.as_deref() == Some(WINDOWS) {
        return Err(crate::remote::windows(t));
    }
    let run = begin()?;
    if talk.unless_cancelled(is_windows(&ctx.ssh, t, run)).await? {
        keep(&ctx.data, &t.label(), |k| k.os = Some(WINDOWS.into()));
        return Err(crate::remote::windows(t));
    }
    Err(Failed::new(Why::NoProgram, format!("{} has no sh to start Code Arena with. {}", t.label(), f.text)))
}

/// A Windows host's system, as it is remembered.
const WINDOWS: &str = "Windows";
/// Remembered of a host whose person said yes to a build once: an update of this computer's is sent without a question.
const SENT: &str = "sent";

/// What is remembered of a host changed, off the way: it waits for a file.
pub(super) fn keep(data: &Path, host: &str, change: impl FnOnce(&mut known::Known) + Send + 'static) {
    let (data, host) = (data.to_path_buf(), host.to_string());
    let work = move || {
        if let Err(e) = known::change(&data, &host, change) {
            crate::log::line(&format!("what is known of {host} could not be kept: {e}"));
        }
    };
    match tokio::runtime::Handle::try_current() {
        Ok(rt) => drop(rt.spawn_blocking(work)),
        Err(_) => work(),
    }
}

/// The host looked at over its line, and this computer's build put there when it has none of this version and the person
/// says yes: the program there. `remote_connect` says each step.
pub(super) async fn ready(
    ctx: &Arc<Ctx>,
    to_ui: &broadcast::Sender<String>,
    t: &Target,
    line: &mut Line,
    talk: &mut Talk,
    yes: &AtomicBool,
) -> Result<String, Failed> {
    let host = t.label();
    let v = ca_core::VERSION;
    let none = |text: String| Failed::new(Why::NoProgram, text);
    let mut put = false;
    status(to_ui, &host, "probing", json!({}));
    loop {
        let mut probe = talk.unless_cancelled(line.probe()).await?;
        if ["MINGW", "MSYS", "CYGWIN"].iter().any(|w| probe.os.starts_with(w)) {
            keep(&ctx.data, &host, |k| k.os = Some(WINDOWS.into()));
            return Err(crate::remote::windows(t));
        }
        let another = passed_over(ctx, &host, &mut probe)?;
        if let Some(program) = probe.program {
            lock(&ctx.ready).insert(host.clone(), program.clone());
            match probe.mark {
                Some(m) => lock(&ctx.marks).insert(host.clone(), m),
                None => lock(&ctx.marks).remove(&host),
            };
            remember(&ctx.data, &host);
            let (os, arch) = (probe.os, probe.arch);
            keep(&ctx.data, &host, move |k| {
                (k.os, k.arch, k.failed) = (Some(os), Some(arch), None);
                if put {
                    k.more.insert(SENT.into(), json!(true));
                }
            });
            if put {
                let _ = talk.unless_cancelled(line.say(OLD_ONES)).await?;
            }
            let data = ctx.data.clone();
            tokio::task::spawn_blocking(move || build::forget_older(&data));
            status(to_ui, &host, "ready", json!({"home": probe.home}));
            return Ok(program);
        }
        // What was put there does not say it is this version: offered again, it would be put there again.
        if put {
            return Err(none(format!(
                "The build put on {host} does not run there as Code Arena {v} (it found {}): install Code Arena {v} on \
                 {host} yourself, as ~/.code-arena/bin/code-arena-{v}.",
                if probe.others.is_empty() { "nothing".to_string() } else { probe.others.join("; ") },
            )));
        }
        let nowhere = |why: &str| build::what_to_install(t, &probe, &ctx.builds, why);
        let Some(rid) = build::host_rid(&probe.os, &probe.arch) else { return Err(nowhere("")) };
        let own = crate::ide_update::rid();
        let source = (ctx.source)();
        let places = build::Places {
            data: &ctx.data,
            dirs: &ctx.builds,
            source: &source,
            own: Some((&ctx.program, own.as_str())),
        };
        let found = talk.unless_cancelled(async { Ok(build::find(&places, rid).await) }).await?;
        let found = found.map_err(|why| nowhere(&why))?;
        let before = !another && known::of(&ctx.data, &host).more.get(SENT) == Some(&json!(true));
        if !yes.swap(false, Ordering::SeqCst) && !before {
            let (size, from) = match &found {
                Build::Here(p) => (std::fs::metadata(p).ok().map(|m| m.len()), "here"),
                Build::There { release, size } => {
                    (*size, if release.who() == "GitHub" { "github" } else { release.who() })
                }
            };
            status(
                to_ui,
                &host,
                "install",
                json!({"os": probe.os, "arch": probe.arch, "rid": rid, "size": size, "from": from,
                       "others": probe.others}),
            );
            loop {
                tokio::select! {
                    word = talk.next() => match word {
                        Word::Install => break,
                        Word::Cancel => return Err(talk.cancelled()),
                        _ => {}
                    },
                    gone = line.idle() => return Err(gone),
                }
            }
            yes.store(false, Ordering::SeqCst);
        }
        let build = match found {
            Build::Here(p) => p,
            Build::There { release, size } => {
                let said = |pct: u8| {
                    let done = size.map_or(0, |s| s / 100 * u64::from(pct));
                    status(to_ui, &host, "downloading", json!({"done": done, "size": size}));
                };
                said(0);
                let fetched = build::fetch(&release, &ctx.data, rid, said);
                tokio::select! {
                    got = talk.unless_cancelled(async { fetched.await.map_err(|e| nowhere(&e)) }) => got?,
                    gone = line.idle() => return Err(gone),
                }
            }
        };
        let size = std::fs::metadata(&build).map(|m| m.len()).unwrap_or(0);
        status(to_ui, &host, "uploading", json!({"done": 0, "size": size}));
        let of = build.clone();
        let sum = tokio::task::spawn_blocking(move || build::checked(&of)).await;
        let sum = sum.map_err(|e| e.to_string()).and_then(|s| s).map_err(none)?;
        let mut last = std::time::Instant::now();
        let progress = |done: u64| {
            if done == size || last.elapsed() > Duration::from_millis(100) {
                last = std::time::Instant::now();
                status(to_ui, &host, "uploading", json!({"done": done, "size": size}));
            }
        };
        talk.unless_cancelled(line.put(&build, &sum, progress)).await?;
        // What was put there took the place of the build passed over.
        lock(&ctx.stale).remove(&host);
        lock(&ctx.uploaded).insert(host.clone());
        put = true;
    }
}

/// The host's Code Arena of this version that a window was refused by before is passed over: true then. One put in its
/// place since (by hand) is taken as it is: its hello says whether it is this one.
fn passed_over(ctx: &Ctx, host: &str, probe: &mut crate::remote::Probe) -> Result<bool, Failed> {
    let mut stale = lock(&ctx.stale);
    let Some(s) = stale.get(host).filter(|s| probe.program.as_deref() == Some(s.path.as_str())) else {
        return Ok(false);
    };
    if s.mark != probe.mark {
        stale.remove(host);
        return Ok(false);
    }
    let (v, protocol) = (ca_core::VERSION, s.protocol);
    if s.after_upload {
        return Err(Failed::new(
            Why::NoProgram,
            format!(
                "The build put on {host} speaks protocol {protocol} and this window protocol {PROTOCOL}: it is not this \
                 window's build. Install this window's build of Code Arena {v} on {host} yourself, as \
                 ~/.code-arena/bin/code-arena-{v}."
            ),
        ));
    }
    probe.others.push(format!("{}: Code Arena {v} of protocol {protocol}, another build", s.path));
    probe.program = None;
    Ok(true)
}

/// The host's builds of other versions that nobody runs, put there longer than 30 days ago, taken away. Where it cannot
/// be told what runs, they stay.
const OLD_ONES: &str = concat!(
    "r=$(ls -l /proc/[0-9]*/exe 2>/dev/null); [ -n \"$r\" ] || r=$(ps -axo command= 2>/dev/null); ",
    "[ -z \"$r\" ] || for f in \"$HOME/.code-arena/bin\"/code-arena-[0-9]*; do ",
    "case \"$r\" in *\"$f\"*) continue;; esac; ",
    "[ -f \"$f\" ] && [ -n \"$(find \"$f\" -mtime +30 2>/dev/null)\" ] && rm -f \"$f\"; done"
);

/// The folder chosen, listed over the line as the window asks: by a program of the host's that runs on it meanwhile.
pub(super) async fn choose(
    ctx: &Ctx,
    to_ui: &broadcast::Sender<String>,
    t: &Target,
    program: &str,
    line: &mut Line,
    talk: &mut Talk,
) -> Result<String, Failed> {
    let host = t.label();
    let failed = |m: &Value, e: &str| {
        say(
            to_ui,
            json!({"type": "remote_folders", "host": host, "path": m["path"], "key": m["key"], "entries": [],
                   "error": e}),
        );
    };
    let one_line = |s: &str| !s.chars().any(char::is_control);
    let mut runs = false;
    let mut asked = Value::Null;
    loop {
        let word = if runs {
            tokio::select! {
                biased;
                word = talk.next() => word,
                heard = line.heard() => {
                    match heard? {
                        Said::Line(l) if begins_as(&l, "folders") => {
                            if let Ok(v) = serde_json::from_str::<Value>(&l) {
                                say(to_ui, listed(v, &host));
                            }
                        }
                        Said::Line(_) => {}
                        Said::Ended(code) => {
                            runs = false;
                            failed(&asked, &format!("The list of {host}'s folders ended (exit code {code})."));
                        }
                    }
                    continue;
                }
            }
        } else {
            tokio::select! {
                biased;
                word = talk.next() => word,
                gone = line.idle() => return Err(gone),
            }
        };
        match word {
            Word::Cancel => return Err(talk.cancelled()),
            Word::Install => {}
            Word::Folders { m, new } => {
                let path = m["path"].as_str().unwrap_or("");
                if !one_line(path) {
                    failed(&m, "A name with a line break in it cannot be opened.");
                    continue;
                }
                if new {
                    if std::mem::take(&mut runs) {
                        talk.unless_cancelled(quit(line)).await?;
                    }
                    let made = format!("mkdir {}", crate::remote::quote(path));
                    let said = talk.unless_cancelled(line.say(&made)).await?;
                    if said.code != 0 || !path.starts_with('/') {
                        failed(&m, crate::forge::visible(said.out.trim()).lines().next().unwrap_or("It was not made."));
                        continue;
                    }
                }
                if !runs {
                    talk.unless_cancelled(begin(ctx, t, program, line)).await?;
                    runs = true;
                }
                let ask = json!({"type": "folders", "path": path, "files": false, "key": m["key"]});
                asked = m;
                line.send(&ask).await?;
            }
            Word::Start(folder) => {
                if !one_line(&folder) || folder.is_empty() {
                    failed(&json!({"path": folder}), "That is no folder's name.");
                    continue;
                }
                if runs {
                    talk.unless_cancelled(quit(line)).await?;
                }
                return Ok(folder);
            }
        }
    }
}

/// The host's program that lists folders started on the line, and the hellos said (ours has no key: it needs none).
async fn begin(ctx: &Ctx, t: &Target, program: &str, line: &mut Line) -> Result<(), Failed> {
    line.begin(&crate::remote::folders_words(program)).await?;
    let host = t.label();
    let hello_read = async {
        for _ in 0..crate::remote_face::MOST_BEFORE_HELLO {
            match line.heard().await? {
                Said::Line(l) => {
                    if let Some(v) = is_hello(&l) {
                        return Ok(v);
                    }
                }
                Said::Ended(_) => break,
            }
        }
        Err(Failed::new(Why::Other, format!("The Code Arena on {host} did not list its folders.")))
    };
    let slow = |_| Failed::new(Why::Unreachable, format!("{host} did not answer within a minute."));
    let theirs = tokio::time::timeout(Duration::from_secs(60), hello_read).await.map_err(slow)??;
    if let Err(e) = check(&theirs, PROTOCOL, ca_core::VERSION, "window", "host") {
        return Err(Failed::new(Why::NoProgram, ctx.refused(&host, program, &theirs, e)));
    }
    line.send(&hello(PROTOCOL, ca_core::VERSION, json!({}))).await
}

/// That program ended, so that the line is free again.
async fn quit(line: &mut Line) -> Result<(), Failed> {
    line.send(&json!({"type": "quit"})).await?;
    let ended = async {
        while let Said::Line(_) = line.heard().await? {}
        Ok(())
    };
    match tokio::time::timeout(Duration::from_secs(20), ended).await {
        Ok(done) => done,
        Err(_) => Err(Failed::new(Why::Unreachable, "The list of the host's folders did not end.")),
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::super::rig::*;
    use super::*;
    use crate::remote::tests::{Host, host, host_without, question_program, says_version, write_program};

    /// The builds folder with `text` as this version's build for this computer's system.
    fn builds(h: &Host, text: &str) -> Vec<PathBuf> {
        let dir = h.dir.path().join("builds");
        write_program(&dir.join(format!("code-arena-{}-{}", ca_core::VERSION, rid())), text);
        vec![dir]
    }

    fn step(status: &'static str) -> impl Fn(&Value) -> bool {
        move |v| v["type"] == "remote_connect" && v["status"] == status
    }

    /// A host's Code Arena that lists its folders too (one of them named as no folder can be shown).
    fn listing() -> String {
        let list = r#"case "$*" in *--folders*)
read -r hello
while read -r line; do echo "$line" >> "$HOME/listed"
case $line in
*'"type":"quit"'*) exit 0 ;;
*'"type":"folders"'*) echo '{"type":"folders","path":"/work","key":"k1","entries":[{"name":"app"},{"name":"a\\u0007b"}]}' ;;
esac; done; exit 0 ;; esac
"#;
        let of = driver(ca_core::VERSION);
        assert_eq!(of.matches("read -r hello ||").count(), 1);
        // (Before it counts a run of the session, and after its own hello.)
        let of = of.replacen("echo \"$*\" >> \"$HOME/runs\"\n", "", 1);
        of.replacen("read -r hello ||", &format!("{list}echo \"$*\" >> \"$HOME/runs\"\nread -r hello ||"), 1)
    }

    /// Everything said to the window until `is`.
    async fn all_until(rx: &mut broadcast::Receiver<String>, is: impl Fn(&Value) -> bool) -> Vec<Value> {
        let mut all = Vec::new();
        loop {
            let v = until(rx, |_| true).await;
            all.push(v.clone());
            if is(&v) {
                return all;
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_host_without_this_version_is_offered_the_build_and_is_ready_once_it_is_uploaded() {
        let h = host();
        let data = h.dir.path().join("data");
        let ctx = Arc::new(Ctx::for_test(&data, h.ssh.clone(), builds(&h, &says_version(ca_core::VERSION))));
        let (to_ui, mut rx) = broadcast::channel::<String>(64);
        let say = |m: Value| assert!(hosts(&ctx, &to_ui, &m, None), "{m}");
        say(json!({"type": "remote_connect", "host": "dev@box"}));
        assert_eq!(until(&mut rx, |v| v["type"] == "remote_connect").await["status"], "probing");
        let asked = until(&mut rx, |v| v["type"] == "remote_connect").await;
        assert_eq!(asked["status"], "install", "{asked}");
        assert_eq!((&asked["rid"], &asked["from"]), (&json!(rid()), &json!("here")));
        assert!(asked["size"].as_u64().is_some_and(|s| s > 0));
        // Nothing is put on the host until the person says yes.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!h.home().join(".code-arena").exists());
        say(json!({"type": "remote_install", "host": "dev@box"}));
        assert_eq!(until(&mut rx, step("uploading")).await["host"], "dev@box");
        let done = until(&mut rx, |v| v["type"] == "remote_connect" && v["status"] != "uploading").await;
        assert_eq!(done["status"], "ready", "{done}");
        assert_eq!(done["home"], h.home().display().to_string());
        assert!(ctx.ready_of("dev@box").is_some_and(|p| p.ends_with(&format!("code-arena-{}", ca_core::VERSION))));
        assert_eq!(recent(&data), ["dev@box"]);
        assert_eq!(h.runs().lines().count(), 1, "one sign-in for all of it: {}", h.runs());
        // Its chooser closed, the line goes; there is nothing to be told.
        say(json!({"type": "remote_folders_done", "host": "dev@box"}));
        waited_for(|| lock(&ctx.talks).is_empty(), "the connect ends");
        assert!(rx.try_recv().is_err());
        // An update of this computer's is not asked about again on that host.
        waited_for(|| known::of(&data, "dev@box").more.get(SENT).is_some(), "the yes is remembered");
        std::fs::remove_dir_all(h.home().join(".code-arena")).expect("gone");
        say(json!({"type": "remote_connect", "host": "dev@box"}));
        let all = all_until(&mut rx, |v| step("ready")(v) || step("error")(v)).await;
        assert!(step("ready")(all.last().expect("one")) && !all.iter().any(step("install")), "{all:?}");
        say(json!({"type": "remote_cancel", "host": "dev@box"}));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_list_says_why_a_host_of_its_own_failed_until_it_is_connected_to() {
        let h = host();
        installed(&h, &says_version(ca_core::VERSION));
        let data = h.dir.path().join("data");
        let ctx = Arc::new(Ctx::for_test(&data, h.ssh.clone(), vec![]));
        let (to_ui, mut rx) = broadcast::channel::<String>(64);
        let say = |m: Value| assert!(hosts(&ctx, &to_ui, &m, None), "{m}");
        remember(&data, "dev@box");
        std::fs::write(h.dir.path().join("down"), "").expect("down");
        // The second is only a name that was typed.
        for name in ["dev@box", "dev@bxo"] {
            say(json!({"type": "remote_connect", "host": name}));
            until(&mut rx, step("error")).await;
        }
        waited_for(|| known::of(&data, "dev@box").failed.is_some(), "the reason is kept");
        say(json!({"type": "remote_hosts"}));
        let list = until(&mut rx, |v| v["type"] == "remote_hosts").await;
        let failed = list["failed"].as_array().expect("a list");
        assert_eq!((failed.len(), &failed[0]["host"]), (1, &json!("dev@box")), "{list}");
        assert!(failed[0]["error"].as_str().is_some_and(|e| e.contains("could not be reached")), "{list}");
        std::fs::remove_file(h.dir.path().join("down")).expect("up");
        say(json!({"type": "remote_connect", "host": "dev@box"}));
        until(&mut rx, step("ready")).await;
        waited_for(|| known::of(&data, "dev@box").failed.is_none(), "it is let go of");
        say(json!({"type": "remote_cancel", "host": "dev@box"}));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_window_with_no_folder_signs_in_once_and_goes_on_from_the_password_to_its_session() {
        let h = host();
        h.asks(&["3|made-up words|dev@box's password: "]);
        let data = h.dir.path().join("data");
        let mut ctx = Ctx::for_test(&data, h.ssh.clone(), builds(&h, &listing()));
        ctx.program = question_program(&h);
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let t = Target::parse("dev@box").expect("t");
        let start = Start { choose: true, ..Start::default() };
        let (send, link, task) = remote(Arc::new(ctx), t, None, None, start, to_ui, Guards::default());
        let say = |m: Value| send.send((0, m)).expect("send");
        // Before there is a link, and of no question that is open: it waits for no host either.
        say(json!({"type": "remote_answer", "n": 99, "answer": "made-up early"}));
        let ask = until(&mut rx, |v| v["type"] == "remote_ask").await;
        assert_eq!((&ask["kind"], &ask["again"], &ask["host"]), (&json!("password"), &json!(false), &json!("dev@box")));
        say(json!({"type": "remote_answer", "n": ask["n"], "answer": "made-up wrong", "keep": true}));
        let ask = until(&mut rx, |v| v["type"] == "remote_ask").await;
        assert_eq!(ask["again"], true);
        say(json!({"type": "remote_answer", "n": ask["n"], "answer": "made-up words", "keep": true}));
        until(&mut rx, step("install")).await;
        say(json!({"type": "remote_install", "host": "dev@box"}));
        until(&mut rx, step("ready")).await;
        say(json!({"type": "remote_folders", "host": "dev@box", "path": "/work", "key": "k1"}));
        let list = until(&mut rx, |v| v["type"] == "remote_folders" && v["key"] == "k1").await;
        assert_eq!((&list["host"], &list["entries"]), (&json!("dev@box"), &json!([{"name": "app"}])));
        // A name of two lines is nowhere to go, and nothing for the host.
        // (And one whose folder above it is not there: `mkdir` cannot make it, whoever runs this. It is not `/work`,
        // which a root makes the first time, and the host's fake answer to its listing is then a `k1` one.)
        let orphan = h.home().join("no such folder/new").display().to_string();
        for (kind, path) in
            [("remote_folders", "/a\nb"), ("remote_folder_new", "/a\nb"), ("remote_folder_new", &orphan)]
        {
            say(json!({"type": kind, "host": "dev@box", "path": path, "key": "k2"}));
            // A list is matched by its key (the chooser's own): a list of the one before may still be on its way.
            let e = until(&mut rx, |v| v["type"] == "remote_folders" && v["key"] == "k2").await;
            assert!(e["error"].is_string(), "{e}");
        }
        let new = h.home().join("it's new");
        say(json!({"type": "remote_folder_new", "host": "dev@box", "path": new.display().to_string(), "key": "k1"}));
        assert!(until(&mut rx, |v| v["type"] == "remote_folders" && v["key"] == "k1").await["error"].is_null());
        assert!(new.is_dir());
        say(json!({"type": "remote_start", "host": "dev@box", "folder": "/work/app"}));
        until(&mut rx, link_is("up")).await;
        assert!(waited(&h, "runs", "ide").starts_with("ide --stdio -C /work/app"));
        assert_eq!(h.runs().lines().count(), 1, "signed in once for all of it: {}", h.runs());
        // The first run of the driver drops its link: the next signs in by itself with what was kept, and asks nobody.
        let all = all_until(&mut rx, |v| link_is("up")(v)).await;
        assert!(all.iter().any(|v| link_is("lost")(v)) && !all.iter().any(|v| v["type"] == "remote_ask"), "{all:?}");
        assert_eq!(h.runs().lines().count(), 2, "{}", h.runs());
        say(json!({"type": "remote_answer", "n": 1, "answer": "made-up late"}));
        say(json!({"type": "remote_unknown", "answer": "made-up other"}));
        say(json!({"type": "send", "text": "hello there"}));
        waited(&h, "got", "hello there");
        waited_for(|| known::of(&data, "dev@box").folders == ["/work/app"], "the folder is remembered");
        // What was typed is nowhere: not on the host, in no argument, log or file here.
        for (what, text) in [("got", read(&h, "got")), ("hellos", read(&h, "hellos")), ("runs", h.runs())] {
            assert!(!text.contains("made-up"), "{what}: {text}");
        }
        assert!(lock(&link.wire).waiting.is_empty());
        let mut files = vec![data.clone()];
        while let Some(at) = files.pop() {
            if at.is_dir() {
                files.extend(std::fs::read_dir(&at).expect("dir").flatten().map(|e| e.path()));
            } else if let Ok(b) = std::fs::read(&at) {
                assert!(!String::from_utf8_lossy(&b).contains("made-up"), "{}", at.display());
            }
        }
        say(json!({"type": "quit"}));
        tokio::time::timeout(Duration::from_secs(30), task).await.expect("the link ends").expect("task");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_link_made_by_itself_shows_no_question_and_waits_for_the_person() {
        let h = host();
        installed(&h, &driver(ca_core::VERSION));
        h.asks(&["3|made-up words|dev@box's password: "]);
        let mut ctx = Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]);
        ctx.program = question_program(&h);
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let t = Target::parse("dev@box").expect("t");
        let (send, _link, task) = remote(Arc::new(ctx), t, None, None, Start::default(), to_ui, Guards::default());
        let say = |m: Value| send.send((0, m)).expect("send");
        let ask = until(&mut rx, |v| v["type"] == "remote_ask").await;
        say(json!({"type": "remote_answer", "n": ask["n"], "answer": "made-up words", "keep": false}));
        until(&mut rx, link_is("up")).await;
        // The link drops: the next is made by itself, and nobody is behind it.
        let all = all_until(&mut rx, |v| link_is("failed")(v)).await;
        assert!(!all.iter().any(|v| v["type"] == "remote_ask"), "{all:?}");
        let failed = all.last().expect("one");
        assert_eq!(failed["why"], "asks", "{failed}");
        assert!(failed["error"].as_str().is_some_and(|e| e.contains("asks for your password again")), "{failed}");
        let tried = h.runs().lines().count();
        assert_eq!(tried, 2);
        // The person is: asked, and cancelled this time.
        say(json!({"type": "remote_reconnect"}));
        until(&mut rx, |v| v["type"] == "remote_ask").await;
        say(json!({"type": "remote_cancel", "host": "dev@box"}));
        let failed = until(&mut rx, link_is("failed")).await;
        assert_eq!(failed["why"], "cancelled", "{failed}");
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(h.runs().lines().count(), tried + 1, "it waits for the person");
        // A window that closes while it is asked ends at once.
        say(json!({"type": "remote_reconnect"}));
        until(&mut rx, |v| v["type"] == "remote_ask").await;
        say(json!({"type": "quit"}));
        tokio::time::timeout(Duration::from_secs(10), task).await.expect("the link ends").expect("task");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_host_s_older_builds_go_when_nobody_runs_them_and_nothing_else_there_does() {
        let h = host();
        let bin = h.home().join(".code-arena/bin");
        let runs = bin.join("code-arena-1.2.0");
        for name in ["code-arena", "code-arena-1.0.0", "code-arena-1.1.0", "code-arena-notes", "mine"] {
            write_program(&bin.join(name), "#!/bin/sh\n");
        }
        std::fs::copy("/bin/sleep", &runs).expect("copy");
        let old = ["code-arena", "code-arena-1.0.0", "code-arena-1.2.0", "code-arena-notes", "mine"];
        for name in old {
            let made = std::process::Command::new("touch").args(["-t", "202001010000"]).arg(bin.join(name)).status();
            assert!(made.expect("touch").success());
        }
        let mut one = std::process::Command::new(&runs).arg("60").spawn().expect("it runs");
        h.line().await.expect("signed in").say(OLD_ONES).await.expect("said");
        let _ = one.kill();
        let _ = one.wait();
        let mut left: Vec<String> =
            std::fs::read_dir(&bin).expect("bin").flatten().map(|e| e.file_name().to_string_lossy().into()).collect();
        left.sort();
        assert_eq!(left, ["code-arena", "code-arena-1.1.0", "code-arena-1.2.0", "code-arena-notes", "mine"]);
    }

    /// A program there may end as ssh does, with ssh's words: they are the host's, and advise nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_signed_in_host_that_speaks_as_ssh_does_is_not_believed() {
        let said = [
            "Host key for git.example has changed and you have requested strict checking.\nHost key verification failed.",
            "Host key for box has changed and you have requested strict checking.\nHost key verification failed.",
            "dev@box: Permission denied (publickey).",
            "dev@box: Permission denied (keyboard-interactive).",
        ];
        for words in said {
            // At its first word, and after its hello.
            for hello in [false, true] {
                let h = host();
                std::fs::write(h.home().join("words"), format!("{words}\n")).expect("words");
                let says = format!(
                    "echo '{{\"type\":\"remote_hello\",\"protocol\":{PROTOCOL},\"version\":\"{}\",\"home\":\"/h\"}}'; read -r l",
                    ca_core::VERSION
                );
                let program = format!(
                    "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 'code-arena {}'; exit 0; }}\n{}\ncat \"$HOME/words\" >&2\nexit 255\n",
                    ca_core::VERSION,
                    if hello { &says } else { ":" }
                );
                installed(&h, &program);
                let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
                let (to_ui, mut rx) = broadcast::channel::<String>(256);
                let t = Target::parse("dev@box").expect("t");
                let (send, _link, task) = remote(ctx, t, None, None, Start::default(), to_ui, Guards::default());
                let over = |v: &Value| link_is("lost")(v) || link_is("failed")(v);
                let v = until(&mut rx, over).await;
                assert_eq!((&v["state"], &v["why"]), (&json!("lost"), &json!("unreachable")), "{v}");
                let e = v["error"].as_str().unwrap_or("");
                assert!(v.get("command").is_none() && !e.contains("ssh-copy-id") && !e.contains("ssh-keygen"), "{v}");
                send.send((0, json!({"type": "quit"}))).expect("quit");
                let _ = tokio::time::timeout(Duration::from_secs(30), task).await;
            }
        }
        // The same over the line before there is a session.
        let h = host();
        let mut line = h.line().await.expect("signed in");
        let f = line.say("exit 255").await.expect_err("gone");
        assert_eq!((f.why, f.more.len()), (Why::Unreachable, 0), "{f}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_host_connected_to_twice_is_asked_about_in_one_box_and_leaves_no_ssh_behind() {
        let h = host();
        h.asks(&["3|made-up words|dev@box's password: "]);
        let mut ctx = Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]);
        ctx.program = question_program(&h);
        let ctx = Arc::new(ctx);
        let (to_ui, mut rx) = broadcast::channel::<String>(64);
        let connect = || assert!(hosts(&ctx, &to_ui, &json!({"type": "remote_connect", "host": "dev@box"}), None));
        connect();
        let first = until(&mut rx, |v| v["type"] == "remote_ask").await["n"].clone();
        connect();
        // (Either may come first.)
        let all = [
            until(&mut rx, |v| v["type"] != "remote_connect").await,
            until(&mut rx, |v| v["type"] != "remote_connect").await,
        ];
        assert!(all.contains(&json!({"type": "remote_ask_done", "n": first})), "{all:?}");
        assert!(all.iter().any(|v| v["type"] == "remote_ask" && v["n"] != first), "{all:?}");
        hosts(&ctx, &to_ui, &json!({"type": "remote_cancel", "host": "dev@box"}), None);
        waited_for(|| lock(&ctx.talks).is_empty() && ctx.asks.none_open(), "both have ended");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_windows_host_is_said_to_be_one_and_asked_only_once_what_it_is() {
        let h = host();
        let log = h.dir.path().join("ssh.log");
        let program = h.dir.path().join("windows");
        let script = format!(
            "#!/bin/sh\nfor last; do :; done\necho \"$last\" >> {}\ncase $last in 'cmd /c ver') echo 'Microsoft Windows \
             [Version 10.0.1]' ;; *) echo \"'sh' is not a command.\" >&2; exit 1 ;; esac\n",
            crate::remote::quote(&log.display().to_string())
        );
        write_program(&program, &script);
        let data = h.dir.path().join("data");
        let ctx = Arc::new(Ctx::for_test(&data, Ssh { program }, vec![]));
        let (to_ui, mut rx) = broadcast::channel::<String>(64);
        for runs in [2, 3] {
            hosts(&ctx, &to_ui, &json!({"type": "remote_connect", "host": "dev@box"}), None);
            let e = until(&mut rx, step("error")).await;
            assert_eq!(
                (&e["why"], &e["error"]),
                (&json!("windows"), &json!("dev@box runs Windows, which cannot be a host yet."))
            );
            assert_eq!(h.runs().lines().count(), runs, "{}", h.runs());
            waited_for(|| known::of(&data, "dev@box").os.as_deref() == Some(WINDOWS), "it is remembered");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_answer_in_a_window_here_never_goes_on_to_its_driver() {
        let h = host();
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
        let (to_driver, mut driver) = mpsc::unbounded_channel::<Msg>();
        let (to_ui, _rx) = broadcast::channel::<String>(16);
        let send = local(ctx, to_driver, to_ui);
        send.send((0, json!({"type": "remote_answer", "n": 1, "answer": "made-up words"}))).expect("send");
        send.send((0, json!({"type": "send", "text": "x"}))).expect("send");
        assert_eq!(driver.recv().await.expect("one").1["type"], "send");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_host_whose_code_arena_went_away_is_probed_again_and_offered_the_build() {
        let h = host();
        installed(&h, &driver(ca_core::VERSION));
        let builds = h.dir.path().join("builds");
        write_program(&builds.join(format!("code-arena-{}-{}", ca_core::VERSION, rid())), &says_version("x"));
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![builds]));
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let (send, _link, task) =
            remote(ctx, Target::parse("dev@box").expect("t"), None, None, Start::default(), to_ui, Guards::default());
        until(&mut rx, link_is("up")).await;
        until(&mut rx, link_is("lost")).await;
        std::fs::remove_file(h.home().join(format!(".code-arena/bin/code-arena-{}", ca_core::VERSION))).expect("gone");
        send.send((0, json!({"type": "remote_reconnect"}))).expect("send");
        let lost = until(&mut rx, link_is("lost")).await;
        assert!(lost["error"].as_str().is_some_and(|e| e.contains("not found")), "{lost}");
        send.send((0, json!({"type": "remote_reconnect"}))).expect("send");
        let asked = until(&mut rx, |v| v["type"] == "remote_connect" && v["status"] == "install").await;
        assert_eq!(asked["host"], "dev@box");
        // The window waits for the person's answer, on the line it has.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(rx.try_recv().is_err());
        send.send((0, json!({"type": "quit"}))).expect("quit");
        task.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_host_with_an_earlier_build_of_this_version_is_refused_and_offered_this_one_in_its_place() {
        offered_in_its_place(host()).await;
        // A host without `cksum` marks it by its SHA-256 all the same.
        offered_in_its_place(host_without(&["cksum"])).await;
    }

    async fn offered_in_its_place(h: Host) {
        installed(&h, &older_build());
        let builds = h.dir.path().join("builds");
        write_program(&builds.join(format!("code-arena-{}-{}", ca_core::VERSION, rid())), &driver(ca_core::VERSION));
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![builds]));
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let (send, _link, task) =
            remote(ctx, Target::parse("dev@box").expect("t"), None, None, Start::default(), to_ui, Guards::default());
        let failed = until(&mut rx, link_is("failed")).await;
        let e = failed["error"].as_str().unwrap_or("");
        assert!(e.contains("(protocol 1) and the window Code Arena"), "{e}");
        assert!(e.ends_with("Both must be the same build. Connect again to put this computer's build there."), "{e}");
        assert_eq!(read(&h, "hellos"), "", "the window said nothing to it");
        // Connected again, the earlier build is passed over: this computer's is offered.
        send.send((0, json!({"type": "remote_reconnect"}))).expect("send");
        let asked = until(&mut rx, |v| v["type"] == "remote_connect" && v["status"] == "install").await;
        assert!(asked["others"].to_string().contains("of protocol 1, another build"), "{asked}");
        send.send((0, json!({"type": "remote_install", "host": "dev@box"}))).expect("send");
        until(&mut rx, link_is("up")).await;
        waited(&h, "hellos", "remote_hello");
        send.send((0, json!({"type": "quit"}))).expect("quit");
        let _ = tokio::time::timeout(Duration::from_secs(30), task).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_build_put_there_that_is_refused_too_is_not_offered_again() {
        let h = host();
        installed(&h, &older_build());
        let builds = h.dir.path().join("builds");
        write_program(&builds.join(format!("code-arena-{}-{}", ca_core::VERSION, rid())), &older_build());
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![builds]));
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let (send, _link, task) =
            remote(ctx, Target::parse("dev@box").expect("t"), None, None, Start::default(), to_ui, Guards::default());
        until(&mut rx, link_is("failed")).await;
        send.send((0, json!({"type": "remote_reconnect"}))).expect("send");
        until(&mut rx, |v| v["type"] == "remote_connect" && v["status"] == "install").await;
        send.send((0, json!({"type": "remote_install", "host": "dev@box"}))).expect("send");
        // What was put there is refused as well: not offered to put there again.
        let failed = until(&mut rx, link_is("failed")).await;
        let e = failed["error"].as_str().unwrap_or("");
        assert!(e.ends_with("Both must be the same build."), "{e}");
        send.send((0, json!({"type": "remote_reconnect"}))).expect("send");
        let failed = until(&mut rx, |v| link_is("failed")(v) || v["status"] == "install").await;
        let e = failed["error"].as_str().unwrap_or("");
        assert!(e.contains("it is not this window's build"), "{failed}");
        // The person puts this window's build there by hand, as they are told: the next Reconnect links.
        installed(&h, &driver(ca_core::VERSION));
        send.send((0, json!({"type": "remote_reconnect"}))).expect("send");
        until(&mut rx, link_is("up")).await;
        waited(&h, "hellos", "remote_hello");
        send.send((0, json!({"type": "quit"}))).expect("quit");
        task.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_build_put_right_by_hand_is_taken_at_the_next_reconnect() {
        let h = host();
        installed(&h, &older_build());
        put_right_by_hand(h).await;
        // A host with no sum at all marks it by its size and time: one put there a while before is told from it.
        let h = host_without(&["cksum", "sha256sum", "shasum"]);
        installed(&h, &older_build());
        let program = h.home().join(format!(".code-arena/bin/code-arena-{}", ca_core::VERSION));
        let made = std::process::Command::new("touch").args(["-t", "202001010000"]).arg(program).status();
        assert!(made.expect("touch").success());
        put_right_by_hand(h).await;
    }

    /// `h` has a build of this version refused at its hello.
    async fn put_right_by_hand(h: Host) {
        // This computer has no build for the host: a build passed over would leave it with none.
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let (send, _link, task) =
            remote(ctx, Target::parse("dev@box").expect("t"), None, None, Start::default(), to_ui, Guards::default());
        until(&mut rx, link_is("failed")).await;
        installed(&h, &driver(ca_core::VERSION));
        send.send((0, json!({"type": "remote_reconnect"}))).expect("send");
        let next = until(&mut rx, |v| link_is("up")(v) || link_is("failed")(v)).await;
        assert_eq!(next["state"], "up", "{next}");
        waited(&h, "hellos", "remote_hello");
        send.send((0, json!({"type": "quit"}))).expect("quit");
        task.abort();
    }
}
