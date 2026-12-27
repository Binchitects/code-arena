//! The hosts, asked by any window: which there are, one connected (its program looked for, this computer's build put
//! there when the person says so), its folders listed, and a new window opened on one.

use super::*;

/// The `remote_*` messages every window has: true when `m` is one of them (answered off the window's way).
/// `this`: the host this window is on, whose install connects it again.
pub(super) fn hosts(ctx: &Arc<Ctx>, to_ui: &broadcast::Sender<String>, m: &Value, this: Option<&Arc<Link>>) -> bool {
    let kind = m["type"].as_str().unwrap_or("").to_string();
    if !kind.starts_with("remote_") {
        return false;
    }
    let (ctx, to_ui, m, this) = (ctx.clone(), to_ui.clone(), m.clone(), this.cloned());
    let typed = m["host"].as_str().unwrap_or("").to_string();
    match kind.as_str() {
        "remote_hosts" => {
            let hosts = ctx.home.as_deref().map(crate::remote::config_hosts).unwrap_or_default();
            say(&to_ui, json!({"type": "remote_hosts", "hosts": hosts, "recent": recent(&ctx.data)}));
        }
        "remote_connect" | "remote_install" => {
            tokio::spawn(async move {
                let install = kind == "remote_install";
                let reply = connect(&ctx, &to_ui, &typed, install).await;
                if reply["status"] == "ready"
                    && let Some(link) = this.filter(|l| l.target.label() == reply["host"].as_str().unwrap_or(""))
                {
                    if let Ok(mut p) = link.program.lock() {
                        *p = ctx.ready_of(&link.target.label());
                    }
                    link.wake.notify_waiters();
                }
                say(&to_ui, reply);
            });
        }
        "remote_folders" => folders(&ctx, &to_ui, &typed, &m),
        "remote_folders_done" => {
            if let Ok(t) = Target::parse(&typed)
                && let Ok(mut p) = ctx.pickers.lock()
            {
                p.remove(&t.label());
            }
        }
        "remote_open" => {
            let folder = m["folder"].as_str().unwrap_or("").to_string();
            let session = m["session"].as_str().filter(|s| !s.is_empty()).map(|s| format!("--resume={s}"));
            let reply = match Target::parse(&typed) {
                Ok(t) => {
                    if let Ok(mut p) = ctx.pickers.lock() {
                        p.remove(&t.label());
                    }
                    remember(&ctx.data, &t.label());
                    match std::process::Command::new(&ctx.program)
                        .args(["ide", "--ssh", &t.label(), "-C", &folder])
                        .args(session)
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .spawn()
                    {
                        Ok(mut child) => {
                            // Waited for once it closes, so no ended window is left behind it.
                            std::thread::spawn(move || child.wait());
                            json!({"type": "remote_open", "host": t.label(), "folder": folder})
                        }
                        Err(e) => json!({"type": "remote_open", "host": t.label(), "folder": folder,
                                         "error": format!("A new window could not be opened: {e}")}),
                    }
                }
                Err(e) => json!({"type": "remote_open", "host": typed, "folder": folder, "error": e}),
            };
            say(&to_ui, reply);
        }
        // This window's own (`remote_reconnect`, `remote_forward`): a local window has no link.
        _ => return false,
    }
    true
}

/// A host probed, and its build uploaded when `install` (the person said yes): `remote_connect{host, status}`.
pub(super) async fn connect(ctx: &Ctx, to_ui: &broadcast::Sender<String>, typed: &str, install: bool) -> Value {
    let step = if install { Step::Install } else { Step::Ask };
    match reach(ctx, to_ui, typed, step).await {
        Ok(reply) => reply,
        Err(f) => {
            let host = Target::parse(typed).map(|t| t.label()).unwrap_or_else(|_| typed.to_string());
            json!({"type": "remote_connect", "host": host, "status": "error", "error": f.text})
        }
    }
}

/// Where a connect is: asked, the person said to install, or installed and probed again.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Ask,
    Install,
    Installed,
}

/// `remote_connect` once the host is `ready` or offered the build (`install`); why not, by its kind.
pub(super) async fn reach(
    ctx: &Ctx,
    to_ui: &broadcast::Sender<String>,
    typed: &str,
    step: Step,
) -> Result<Value, Failed> {
    let t = Target::parse(typed).map_err(|e| Failed::new(Why::Other, e))?;
    let host = t.label();
    let reply = |status: &str, more: Value| {
        let mut v = json!({"type": "remote_connect", "host": host, "status": status});
        if let (Some(o), Value::Object(more)) = (v.as_object_mut(), more) {
            o.extend(more);
        }
        v
    };
    say(to_ui, reply("probing", json!({})));
    let mut probe = ctx.ssh.probe(&t).await?;
    let stale = lock(&ctx.stale)
        .get(&host)
        .filter(|s| probe.program.as_deref() == Some(s.path.as_str()))
        .map(|s| (s.path.clone(), s.mark.clone(), s.protocol, s.after_upload));
    // Another build put there since it was refused (by hand) is taken as it is: its hello says whether it is this one.
    if let Some((_, mark, ..)) = &stale
        && *mark != probe.mark
    {
        lock(&ctx.stale).remove(&host);
    } else if let Some((path, _, protocol, after_upload)) = stale {
        let v = ca_core::VERSION;
        if after_upload {
            return Err(Failed::new(
                Why::NoProgram,
                format!(
                    "The build put on {host} speaks protocol {protocol} and this window protocol {PROTOCOL}: it is \
                     not this window's build. Install this window's build of Code Arena {v} on {host} yourself, as \
                     ~/.code-arena/bin/code-arena-{v}.",
                ),
            ));
        }
        probe.others.push(format!("{path}: Code Arena {v} of protocol {protocol}, another build"));
        probe.program = None;
    }
    let rid = crate::remote::static_rid(&probe.os, &probe.arch);
    let build = rid.and_then(|r| crate::remote::local_build(r, &ctx.builds));
    let none = |text: String| Failed::new(Why::NoProgram, text);
    if probe.program.is_none() && step == Step::Install {
        let Some(build) = build else {
            return Err(none(crate::remote::what_to_install(&t, &probe, &ctx.builds)));
        };
        say(to_ui, reply("uploading", json!({})));
        ctx.ssh.install(&t, &build).await.map_err(|e| Failed::new(Why::Other, e))?;
        // What was put there took the place of the build passed over.
        lock(&ctx.stale).remove(&host);
        lock(&ctx.uploaded).insert(host.clone());
        return Box::pin(reach(ctx, to_ui, typed, Step::Installed)).await;
    }
    let Some(program) = probe.program.clone() else {
        return match build {
            // What was put there does not say it is this version: offered again, it would be put there again.
            Some(_) if step == Step::Installed => Err(none(format!(
                "The build put on {host} does not run there as Code Arena {} (it found {}): install Code Arena {} \
                 on {host} yourself, as ~/.code-arena/bin/code-arena-{}.",
                ca_core::VERSION,
                if probe.others.is_empty() { "nothing".to_string() } else { probe.others.join("; ") },
                ca_core::VERSION,
                ca_core::VERSION,
            ))),
            Some(b) => Ok(reply(
                "install",
                json!({"os": probe.os, "arch": probe.arch, "rid": rid,
                       "size": std::fs::metadata(&b).map(|m| m.len()).unwrap_or(0),
                       "others": probe.others}),
            )),
            None => Err(none(crate::remote::what_to_install(&t, &probe, &ctx.builds))),
        };
    };
    if let Ok(mut r) = ctx.ready.lock() {
        r.insert(host.clone(), program);
    }
    match probe.mark {
        Some(m) => lock(&ctx.marks).insert(host.clone(), m),
        None => lock(&ctx.marks).remove(&host),
    };
    remember(&ctx.data, &host);
    Ok(reply("ready", json!({"home": probe.home})))
}

/// The host's folder picker asked to list a folder: its `--folders` driver started the first time, kept for the next.
fn folders(ctx: &Arc<Ctx>, to_ui: &broadcast::Sender<String>, typed: &str, m: &Value) {
    let host = Target::parse(typed).map(|t| t.label()).unwrap_or_else(|_| typed.to_string());
    let failed = |e: String| {
        say(
            to_ui,
            json!({"type": "remote_folders", "host": host, "path": m["path"], "key": m["key"], "entries": [],
                   "error": e}),
        )
    };
    let Ok(t) = Target::parse(typed) else { return failed("Not a host.".into()) };
    let Some(program) = ctx.ready_of(&host) else { return failed(format!("{host} is not connected.")) };
    let ask = json!({"type": "folders", "path": m["path"], "files": false, "key": m["key"]}).to_string();
    let Ok(mut pickers) = ctx.pickers.lock() else { return };
    if let Some(tx) = pickers.get(&host)
        && tx.send(ask.clone()).is_ok()
    {
        return;
    }
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let _ = tx.send(ask);
    pickers.insert(host.clone(), tx);
    drop(pickers);
    let (ctx, to_ui) = (ctx.clone(), to_ui.clone());
    tokio::spawn(async move {
        let mut c = ctx.ssh.session(&t, &program, None, &[], true);
        let said = match c.spawn() {
            Ok(child) => picker(&ctx, &t, &program, child, &mut rx, &to_ui).await,
            Err(e) => Err(e.to_string()),
        };
        if let Ok(mut p) = ctx.pickers.lock() {
            p.remove(&host);
        }
        if let Err(e) = said {
            say(&to_ui, json!({"type": "remote_folders", "host": host, "entries": [], "error": e}));
        }
    });
}

async fn picker(
    ctx: &Ctx,
    t: &Target,
    program: &str,
    mut child: tokio::process::Child,
    asks: &mut mpsc::UnboundedReceiver<String>,
    to_ui: &broadcast::Sender<String>,
) -> Result<(), String> {
    let (mut stdin, stdout) = (child.stdin.take().ok_or("no input")?, child.stdout.take().ok_or("no output")?);
    let mut lines = BufReader::new(stdout).lines();
    stdin.write_all(format!("{}\n", ctx.our_hello_plain()).as_bytes()).await.map_err(|e| e.to_string())?;
    let theirs = match their_hello(&mut lines).await {
        Ok(v) => v,
        Err(e) => return Err(why(t, &mut child, e).await),
    };
    check(&theirs, PROTOCOL, ca_core::VERSION, "window", "host")
        .map_err(|e| ctx.refused(&t.label(), program, &theirs, e))?;
    loop {
        tokio::select! {
            ask = asks.recv() => match ask {
                Some(a) => stdin.write_all(format!("{a}\n").as_bytes()).await.map_err(|e| e.to_string())?,
                None => return Ok(()),
            },
            line = lines.next_line() => match line {
                Ok(Some(l)) => {
                    if let Ok(mut v) = serde_json::from_str::<Value>(&l) {
                        v["type"] = json!("remote_folders");
                        v["host"] = json!(t.label());
                        say(to_ui, v);
                    }
                }
                _ => return Err(format!("The link to {} ended.", t.label())),
            },
        }
    }
}

impl Ctx {
    /// A hello with no key: the folder picker needs none.
    fn our_hello_plain(&self) -> Value {
        hello(PROTOCOL, ca_core::VERSION, json!({}))
    }
}

/// Why ssh ended before the hello: its last words.
async fn why(t: &Target, child: &mut tokio::process::Child, e: String) -> String {
    use tokio::io::AsyncReadExt;
    let code = match tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
        Ok(Ok(s)) => s.code(),
        _ => {
            let _ = child.start_kill();
            None
        }
    };
    let mut said = String::new();
    if let Some(mut s) = child.stderr.take() {
        let _ = tokio::time::timeout(Duration::from_secs(2), s.read_to_string(&mut said)).await;
    }
    if said.trim().is_empty() { format!("{}: {e}", t.label()) } else { crate::remote::why_not(t, code, &said).text }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::super::rig::*;
    use super::*;
    use crate::remote::tests::{Host, host, host_without, says_version, write_program};

    #[tokio::test(flavor = "multi_thread")]
    async fn a_host_without_this_version_is_offered_the_build_and_is_ready_once_it_is_uploaded() {
        let h = host();
        let builds = h.dir.path().join("builds");
        let build = builds.join(format!("code-arena-{}-{}", ca_core::VERSION, rid()));
        write_program(&build, &says_version(ca_core::VERSION));
        let data = h.dir.path().join("data");
        let ctx = Ctx::for_test(&data, h.ssh.clone(), vec![builds]);
        let (to_ui, mut rx) = broadcast::channel::<String>(64);
        let asked = connect(&ctx, &to_ui, "dev@box", false).await;
        assert_eq!(asked["status"], "install", "{asked}");
        assert_eq!(asked["rid"], rid());
        assert!(asked["size"].as_u64().is_some_and(|s| s > 0));
        assert_eq!(until(&mut rx, |v| v["type"] == "remote_connect").await["status"], "probing");
        // Nothing is put on the host until the person says yes.
        assert!(!h.home().join(".code-arena").exists());
        let done = connect(&ctx, &to_ui, "dev@box", true).await;
        assert_eq!(done["status"], "ready", "{done}");
        assert_eq!(done["home"], h.home().display().to_string());
        assert_eq!(until(&mut rx, |v| v["status"] == "uploading").await["host"], "dev@box");
        assert!(ctx.ready_of("dev@box").is_some_and(|p| p.ends_with(&format!("code-arena-{}", ca_core::VERSION))));
        assert_eq!(recent(&data), ["dev@box"]);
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
        // The window waits for the person's answer.
        until(&mut rx, link_is("failed")).await;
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
        until(&mut rx, link_is("failed")).await;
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
        until(&mut rx, link_is("failed")).await;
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
