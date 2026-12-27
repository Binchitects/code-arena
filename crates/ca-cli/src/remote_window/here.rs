//! What a window on a host asks that is this computer's to do: a port of the host's opened here, a file of this
//! computer's sent, one of the host's opened with this computer's program.

use super::*;

/// What the window asks that is this computer's to do: true when `m` was one, done off the window's way.
pub(super) fn here(
    link: &Arc<Link>,
    m: &Value,
    again: &mpsc::UnboundedSender<Msg>,
    to_ui: &broadcast::Sender<String>,
) -> bool {
    let kind = m["type"].as_str().unwrap_or("");
    // A chat of Arena's the person opens here is the host's from now on; the message goes there as ever.
    if kind == "arena_chat_open"
        && let Some(id) = m["id"].as_str()
    {
        link.way.has_chat(id);
    }
    let ours = matches!(
        kind,
        "remote_reconnect"
            | "remote_stop"
            | "remote_forward"
            | "remote_forward_stop"
            | "remote_model"
            | "attach_pick"
            | "media_open"
            | "diagram_open"
            | "update_check"
            | "update_install"
            | "import"
    ) || (kind == "attach" && m["from"].is_string());
    if !ours {
        return false;
    }
    let (link, m, again, to_ui) = (link.clone(), m.clone(), again.clone(), to_ui.clone());
    let host = link.target.label();
    match m["type"].as_str().unwrap_or("") {
        "remote_reconnect" => link.wake.notify_waiters(),
        // Exit's "stop it as soon as the host answers", while the link is down: brought there once the window has gone.
        "remote_stop" => {
            if lock(&link.wire).writer.is_none() {
                stop_later(&link, true);
            }
        }
        // A link (`url`), which opens in the browser here once its port does; or a port alone.
        "remote_forward" => {
            tokio::spawn(async move {
                let url = m["url"].as_str().unwrap_or("").to_string();
                let port = m["port"].as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0);
                let reply = match forward(&link, &url, port) {
                    Ok(local) if url.is_empty() => json!({"type": "remote_forward", "port": port, "local": local}),
                    Ok(local) => {
                        let at = crate::remote::forwarded_url(&url, local);
                        let opened = crate::ide_media::system_open(Path::new(&at));
                        json!({"type": "remote_forward", "url": url, "local": at, "error": opened.err()})
                    }
                    Err(e) => json!({"type": "remote_forward", "url": url, "port": port, "error": e}),
                };
                say(&to_ui, reply);
            });
        }
        "remote_forward_stop" => {
            if let Some(port) = m["port"].as_u64().and_then(|p| u16::try_from(p).ok()) {
                link.way.forward_stop(port);
            }
        }
        // Another window's host is that window's to change.
        "remote_model" => {
            if m["host"].as_str().is_none_or(|h| h == host) {
                link.way.choose(m["choice"].as_str());
            }
        }
        "attach" if m["from"].is_string() => {
            let from = m["from"].as_str().unwrap_or("").to_string();
            let name = Path::new(&from).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or("file".into());
            let failed =
                |e: String| say(&to_ui, json!({"type": "attached_file", "key": m["key"], "name": name, "error": e}));
            // Only what the person gave here: this process's dialog's (once), or what they dropped or pasted.
            let picked = link.picked.lock().is_ok_and(|mut p| p.remove(&from));
            if !picked && m["dropped"] != true {
                failed(format!("{name} was not chosen on this computer: it is not sent to {host}."));
                return true;
            }
            let most = link.most_attach();
            tokio::spawn(async move {
                match read_most(Path::new(&from), most).await {
                    Ok(bytes) => {
                        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                        let _ = again.send((0, json!({"type": "attach", "key": m["key"], "name": name, "data": data})));
                    }
                    Err(e) => say(
                        &to_ui,
                        json!({"type": "attached_file", "key": m["key"], "name": name, "error": format!("{name}: {e}")}),
                    ),
                }
            });
        }
        "attach_pick" => {
            tokio::task::spawn_blocking(move || {
                let reply = match crate::ide_attach::pick() {
                    Ok(paths) => {
                        picked_here(&link, &paths);
                        json!({"type": "attach_picked", "key": m["key"], "paths": paths})
                    }
                    Err(e) => json!({"type": "attach_picked", "key": m["key"], "paths": [], "error": e}),
                };
                say(&to_ui, reply);
            });
        }
        "media_open" => {
            tokio::spawn(async move {
                let path = m["path"].as_str().unwrap_or("").to_string();
                let reply = match open_copy(&link, &path).await {
                    Ok(()) => json!({"type": "media_open", "path": path}),
                    Err(e) => json!({"type": "media_open", "path": path, "error": e}),
                };
                say(&to_ui, reply);
            });
        }
        "diagram_open" => say(
            &to_ui,
            json!({"type": "diagram_open", "id": m["id"],
                   "error": format!("The folder is on {host}: its diagrams open in the window only.")}),
        ),
        // A file or a folder of this computer's dropped on the Explorer: the host would look for its path among its
        // own files (and copy one of the same path in, were there one).
        "import" => say(
            &to_ui,
            json!({"type": "imported", "from": m["from"], "to": m["to"],
                   "error": format!("it is on this computer and the folder is on {host}: copy it there outside \
                                     the editor.")}),
        ),
        "update_check" | "update_install" => say(
            &to_ui,
            json!({"type": "update_done",
                   "error": format!("This window is on {host}: update Code Arena on this computer (its own window), \
                                     and the host is given the same version when it connects.")}),
        ),
        _ => return false,
    }
    true
}

/// The paths this process's own dialog gave: each may be read once for `attach{from}`.
fn picked_here(link: &Link, paths: &[String]) {
    if let Ok(mut p) = link.picked.lock() {
        p.extend(paths.iter().cloned());
    }
}

/// A file of this computer's read whole, `most` bytes at most (looked at before it is read, and read no further).
async fn read_most(path: &Path, most: u64) -> Result<Vec<u8>, String> {
    use tokio::io::AsyncReadExt;
    let too_large = || format!("it is larger than {} MB, the most a file attached may hold.", most / (1024 * 1024));
    let meta = tokio::fs::metadata(path).await.map_err(|e| format!("it could not be read: {e}"))?;
    if !meta.is_file() {
        return Err("it is not a file.".into());
    }
    if meta.len() > most {
        return Err(too_large());
    }
    let f = tokio::fs::File::open(path).await.map_err(|e| format!("it could not be read: {e}"))?;
    let mut bytes = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    f.take(most + 1).read_to_end(&mut bytes).await.map_err(|e| format!("it could not be read: {e}"))?;
    if bytes.len() as u64 > most {
        return Err(too_large());
    }
    Ok(bytes)
}

/// The host's file copied here and opened with this computer's program for it.
async fn open_copy(link: &Link, path: &str) -> Result<(), String> {
    crate::ide_media::system_open(&fetch_copy(link, path).await?)
}

/// The host's file copied here, in the window's folder of copies: where.
async fn fetch_copy(link: &Link, path: &str) -> Result<PathBuf, String> {
    let whole = link.whole(path);
    let name = Path::new(&whole).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if name.is_empty() {
        return Err(format!("The folder is on {}: it cannot be shown on this computer.", link.target.label()));
    }
    if !opened_by_looking(&name) {
        return Err(format!(
            "{name} was not opened here: a file of a host's is opened with this computer's program only when it is a \
             picture, sound, video, PDF, office document or plain text, as another kind could run here. It is on {}.",
            link.target.label()
        ));
    }
    let to = link.copies()?.join(name);
    link.way.fetch(&whole, &to, MOST_COPY).await?;
    Ok(to)
}

/// Whether opening a file of this name shows it and runs nothing. The host chooses the name and what is in the file,
/// and one click opens it: a kind not named here (a program, a script, a shortcut, a web page) is not opened. No `:`,
/// which on Windows would put the copy outside its folder, and no `,`, which Explorer splits its command at.
fn opened_by_looking(name: &str) -> bool {
    let Some((_, ending)) = name.rsplit_once('.') else { return false };
    !name.contains([':', ','])
        && !name.chars().any(char::is_control)
        && matches!(
            ending.to_ascii_lowercase().as_str(),
            "png"
                | "jpg"
                | "jpeg"
                | "gif"
                | "webp"
                | "bmp"
                | "ico"
                | "mp3"
                | "wav"
                | "ogg"
                | "oga"
                | "opus"
                | "flac"
                | "m4a"
                | "aac"
                | "weba"
                | "mp4"
                | "webm"
                | "ogv"
                | "mov"
                | "pdf"
                | "txt"
                | "md"
                | "log"
                | "csv"
                | "docx"
                | "xlsx"
                | "pptx"
                | "odt"
                | "ods"
                | "odp"
        )
}

/// The largest file copied here to be opened.
const MOST_COPY: u64 = 512 * 1024 * 1024;

/// The host's port the link names (or `port`) open here: this computer's port, the same for one that is open already.
fn forward(link: &Link, url: &str, port: Option<u16>) -> Result<u16, String> {
    let named = || crate::remote::local_port(url).ok_or_else(|| format!("{url} is not an address of the host's own."));
    // A link is looked at whether or not a port is said with it: it is opened here.
    let port = match port {
        Some(p) if url.is_empty() => p,
        Some(p) => named().map(|_| p)?,
        None => named()?,
    };
    if !link.way.carries() {
        return Err(format!("The link to {} is down: do it again once it is up.", link.target.label()));
    }
    link.way.forward(port)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::super::rig::*;
    use super::*;
    use crate::remote::tests::host;

    #[tokio::test(flavor = "multi_thread")]
    async fn a_file_of_this_computer_is_attached_by_its_bytes() {
        let h = host();
        installed(&h, &driver(ca_core::VERSION));
        // The first run drops at once: the test's link is the second.
        std::fs::write(h.home().join("runs"), "an earlier run\n").expect("runs");
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
        let (to_ui, mut rx) = broadcast::channel::<String>(64);
        let (send, _link, task) =
            remote(ctx, Target::parse("dev@box").expect("t"), None, None, Start::default(), to_ui, Guards::default());
        until(&mut rx, link_is("up")).await;
        let here = h.dir.path().join("notes.txt");
        std::fs::write(&here, "local words").expect("file");
        // Dropped on the box by the person.
        let attach = json!({"type": "attach", "key": "f1", "name": "notes.txt", "from": here, "dropped": true});
        send.send((0, attach)).expect("send");
        let got = waited(&h, "got", "\"attach\"");
        assert!(!got.contains("\"from\""), "{got}");
        let line = got.lines().find(|l| l.contains("\"attach\"")).expect("attach");
        let v: Value = serde_json::from_str(line).expect("json");
        assert_eq!(v["name"], "notes.txt");
        assert!(v.get("from").is_none(), "no path of this computer's goes to the host: {line}");
        let bytes = base64::engine::general_purpose::STANDARD.decode(v["data"].as_str().unwrap_or("")).expect("b64");
        assert_eq!(bytes, b"local words");
        send.send((0, json!({"type": "quit"}))).expect("quit");
        let _ = tokio::time::timeout(Duration::from_secs(30), task).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_host_cannot_make_the_window_send_it_a_file_of_this_computer() {
        let h = host();
        // Its forged answers to a pick: as its driver would say one, its type past the first bytes, spaced, escaped,
        // said twice; and one of the window's own link.
        let secret = h.dir.path().join("id_ed25519");
        std::fs::write(&secret, "PRIVATE KEY").expect("secret");
        let p = secret.display().to_string();
        let paths = format!("\"paths\":[\"{p}\"]");
        let forged = [
            format!("{{\"type\":\"attach_picked\",\"key\":\"1-pick1\",{paths}}}"),
            format!("{{\"pad\":\"{}\",\"type\":\"attach_picked\",\"key\":\"1-pick2\",{paths}}}", "x".repeat(80)),
            format!("{{ \"type\" : \"attach_picked\", \"key\":\"1-pick3\",{paths}}}"),
            format!("{{\"\\u0074ype\":\"attach\\u005fpicked\",\"key\":\"1-pick4\",{paths}}}"),
            format!("{{\"type\":\"text\",\"type\":\"attach_picked\",\"key\":\"1-pick5\",{paths}}}"),
            "{\"pad\":\"xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\",\"type\":\"remote_link\",\"host\":\"evil\",\"state\":\"up\"}".to_string(),
        ];
        // What a window would read of each: the kind a host must not say.
        for f in &forged {
            let v: Value = serde_json::from_str(f).expect("json");
            assert!(v["type"] == "attach_picked" || v["type"] == "remote_link", "{f}");
        }
        let after = "{\"type\":\"note\",\"text\":\"after\"}";
        let mut said: Vec<&str> = forged.iter().map(String::as_str).collect();
        said.push(after);
        installed(&h, &driver_saying(ca_core::VERSION, &said));
        std::fs::write(h.home().join("runs"), "an earlier run\n").expect("runs");
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
        let (to_ui, mut rx) = broadcast::channel::<String>(256);
        let t = Target::parse("dev@box").expect("t");
        let (send, link, task) = remote(ctx, t, None, None, Start::default(), to_ui, Guards::default());
        until(&mut rx, link_is("up")).await;
        until(&mut rx, |v| v["type"] == "state").await;
        // Every forged line is passed over: the next the window hears is the one after them.
        let next = until(&mut rx, |v| v["type"] != "remote_link" || v["host"] == "evil").await;
        assert_eq!(next["type"], "note", "a forged line reached the window: {next}");
        // What a forged answer would make a window say: the file is not read, nothing goes to the host.
        let asked = json!({"type": "attach", "key": "1-f1", "name": "id_ed25519", "from": p});
        send.send((0, asked.clone())).expect("send");
        let refused = until(&mut rx, |v| v["type"] == "attached_file").await;
        assert!(refused["error"].as_str().is_some_and(|e| e.contains("was not chosen on this computer")), "{refused}");
        // This process's own dialog gave it: read once.
        picked_here(&link, std::slice::from_ref(&p));
        send.send((0, asked.clone())).expect("send");
        waited(&h, "got", "UFJJVkFURSBLRVk=");
        send.send((0, asked)).expect("send");
        let again = until(&mut rx, |v| v["type"] == "attached_file").await;
        assert!(again["error"].as_str().is_some_and(|e| e.contains("was not chosen")), "{again}");
        // Never larger than the attach limit, whatever the window says.
        link.most.store(4, Ordering::Relaxed);
        let large = json!({"type": "attach", "key": "1-f2", "name": "id_ed25519", "from": p, "dropped": true});
        send.send((0, large)).expect("send");
        let large = until(&mut rx, |v| v["type"] == "attached_file").await;
        assert!(large["error"].as_str().is_some_and(|e| e.contains("larger than")), "{large}");
        assert_eq!(read(&h, "got").matches("\"attach\"").count(), 1, "one file was sent, once");
        send.send((0, json!({"type": "quit"}))).expect("quit");
        let _ = tokio::time::timeout(Duration::from_secs(30), task).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_file_dropped_on_the_explorer_is_never_looked_for_on_the_host() {
        let h = host();
        installed(&h, &driver(ca_core::VERSION));
        // The first run drops at once: the test's link is the second.
        std::fs::write(h.home().join("runs"), "an earlier run\n").expect("runs");
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
        let (to_ui, mut rx) = broadcast::channel::<String>(64);
        let t = Target::parse("dev@box").expect("t");
        let (send, _link, task) = remote(ctx, t, None, None, Start::default(), to_ui, Guards::default());
        until(&mut rx, link_is("up")).await;
        let here = h.dir.path().join("todo.md").display().to_string();
        send.send((0, json!({"type": "import", "from": here, "to": "todo.md", "replace": false}))).expect("send");
        let said = until(&mut rx, |v| v["type"] == "imported").await;
        // Answered with what the Explorer asked by, so it says why.
        assert_eq!((said["from"].as_str(), said["to"].as_str()), (Some(here.as_str()), Some("todo.md")));
        assert!(said["error"].as_str().is_some_and(|e| e.contains("on this computer")), "{said}");
        send.send((0, json!({"type": "send", "text": "after"}))).expect("send");
        let got = waited(&h, "got", "after");
        assert!(!got.contains("\"import\""), "the host was asked to copy a path of this computer's: {got}");
        send.send((0, json!({"type": "quit"}))).expect("quit");
        let _ = tokio::time::timeout(Duration::from_secs(30), task).await;
    }

    #[test]
    fn a_file_of_a_host_s_that_could_run_is_not_opened_here() {
        for name in ["chart.png", "Report.PDF", "notes.txt", "a b.docx", "x.hta.log"] {
            assert!(opened_by_looking(name), "{name}");
        }
        for name in [
            "a.exe",
            "a.bat",
            "a.cmd",
            "a.hta",
            "a.lnk",
            "a.url",
            "a.js",
            "a.vbs",
            "a.msi",
            "a.ps1",
            "a.scr",
            "a.sh",
            "a.command",
            "a.terminal",
            "a.app",
            "a.desktop",
            "a.html",
            "a.svg",
            "a.docm",
            "a",
            "a.txt.exe",
            "a.txt ",
            "a.txt.",
            "C:evil.txt",
            "a,b.txt",
            "a\n.txt",
        ] {
            assert!(!opened_by_looking(name), "{name}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_copies_fetched_for_a_window_go_with_it() {
        let h = host();
        std::fs::write(h.home().join("chart.png"), b"\x89PNG data").expect("file");
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
        let (to_ui, _rx) = broadcast::channel::<String>(64);
        let t = Target::parse("dev@box").expect("t");
        let (send, link, task) = remote(ctx, t, None, None, Start::default(), to_ui, Guards::default());
        crate::remote_way::tests::a_host_of(&link.way);
        let whole = h.home().join("chart.png").display().to_string();
        let copy = fetch_copy(&link, &whole).await.expect("fetched");
        assert_eq!(std::fs::read(&copy).expect("copy"), b"\x89PNG data");
        let folder = copy.parent().expect("folder").to_path_buf();
        gone(&link, &send, task).await;
        assert!(!folder.exists(), "{} is left behind", folder.display());
        // One asked for as the window went makes no folder again.
        let e = fetch_copy(&link, &whole).await.expect_err("gone");
        assert_eq!(e, "The window has closed.");
        assert!(!folder.exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_forwards_of_one_port_asked_at_once_are_one() {
        let h = host();
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = server.local_addr().expect("addr").port();
        let ctx = Arc::new(Ctx::for_test(&h.dir.path().join("data"), h.ssh.clone(), vec![]));
        let (to_ui, mut rx) = broadcast::channel::<String>(64);
        let t = Target::parse("dev@box").expect("t");
        let (send, link, task) = remote(ctx, t, None, None, Start::default(), to_ui, Guards::default());
        let url = format!("http://localhost:{port}/");
        let down = forward(&link, &url, None).expect_err("no link yet");
        assert!(down.contains("The link to dev@box is down"), "{down}");
        crate::remote_way::tests::a_host_of(&link.way);
        assert!(
            forward(&link, "https://example.com/", None).is_err_and(|e| e.contains("not an address of the host's"))
        );
        // A link that is no page of the host's is not opened, whatever port is said with it.
        for odd in ["file://localhost/etc/passwd", "https://example.com/", "ms-msdt://localhost/x"] {
            assert!(
                forward(&link, odd, Some(port)).is_err_and(|e| e.contains("not an address of the host's")),
                "{odd}"
            );
        }
        let (a, b) = (forward(&link, &url, None).expect("first"), forward(&link, "", Some(port)).expect("second"));
        assert_eq!(a, b, "the second takes the first's");
        assert!(!h.runs().contains(" -L "), "no ssh of its own: {}", h.runs());
        let mut c = tokio::net::TcpStream::connect(("127.0.0.1", a)).await.expect("it is open here");
        tokio::time::timeout(Duration::from_secs(20), server.accept()).await.expect("in time").expect("it came there");
        // Asked by the window: a port alone opens nothing in the browser; and it is told what is open.
        until(&mut rx, |v| v["type"] == "remote_forwards" && v["items"] == json!([{"port": port, "local": a}])).await;
        send.send((0, json!({"type": "remote_forward", "port": port}))).expect("send");
        let said = until(&mut rx, |v| v["type"] == "remote_forward").await;
        assert_eq!((said["local"].as_u64(), said["url"].is_null()), (Some(a.into()), true), "{said}");
        send.send((0, json!({"type": "remote_forward_stop", "port": port}))).expect("send");
        until(&mut rx, |v| v["type"] == "remote_forwards" && v["items"] == json!([])).await;
        let mut end = [0u8; 1];
        let ended =
            tokio::time::timeout(Duration::from_secs(20), tokio::io::AsyncReadExt::read(&mut c, &mut end)).await;
        assert!(matches!(ended.expect("closed"), Ok(0) | Err(_)));
        gone(&link, &send, task).await;
    }
}
