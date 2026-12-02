//! `code-arena ide --stdio`: the IDE's driver for a window on another computer, which speaks to it over the standard
//! input and output that `ssh` joins to it (`remote.rs` is the window's side). The window's messages come in as
//! JSON, one a line, and the session's go out the same way: the very messages the in-process window speaks.
//!
//! The standard output is the protocol's alone. Before anything runs, the process's own output (fd 1) is moved to a
//! descriptor of its own that no program it starts inherits, and fd 1 is pointed at the standard error: a line a
//! tool, a server, a hook or a library prints goes to stderr, never into the window's messages. The standard input
//! is taken the same way, and fd 0 is the null device, so a program the session starts reads nothing of them.
//!
//! The first line each way is the hello, `{"type": "remote_hello", "protocol": N, "version": V}`: the window and
//! the driver each refuse the other when their protocol or version differ (`remote_refused{error}` and an exit),
//! with words that say which is which. The window's hello may carry `arena{url, key, gateway}`, the Arena key it
//! forwards to this host (an opt-in of the person's, per host): it is used for this run only, in memory, never
//! written down, and kept out of the log. The driver's hello says its home folder (`home`).
//!
//! `--folders` (the window's remote folder picker): no session; `folders{path, files, key}` and
//! `recent_folders{key}` are answered as the session answers them, until the window goes.

use std::io::{BufRead, Write};

use serde_json::{Value, json};

/// The messages' protocol: one more whenever a window and a driver of different numbers could not work together.
pub const PROTOCOL: u64 = 1;
/// The hello's name.
pub const HELLO: &str = "remote_hello";
/// How many lines a side reads before it gives up on the other's hello (a host's login may print some first).
pub const MOST_BEFORE_HELLO: usize = 200;

/// A side's hello: its protocol and version, and what else it says (`home`, `arena`).
pub fn hello(protocol: u64, version: &str, mut extra: Value) -> Value {
    let mut v = json!({"type": HELLO, "protocol": protocol, "version": version});
    if let (Some(o), Some(more)) = (v.as_object_mut(), extra.as_object_mut()) {
        o.append(more);
    }
    v
}

/// Whether `line` is a hello.
pub fn is_hello(line: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    (v["type"] == HELLO).then_some(v)
}

/// The other side's hello checked against ours: why they cannot work together, said for `who` reads it ("window"
/// or "driver") and naming each side.
pub fn check(theirs: &Value, protocol: u64, version: &str, we_are: &str, they_are: &str) -> Result<(), String> {
    let their_protocol = theirs["protocol"].as_u64().unwrap_or(0);
    let their_version = theirs["version"].as_str().unwrap_or("?");
    if their_protocol == protocol && their_version == version {
        return Ok(());
    }
    Err(format!(
        "The {they_are} runs Code Arena {their_version} (protocol {their_protocol}) and the {we_are} Code Arena \
         {version} (protocol {protocol}): they do not work together. Both must be the same version."
    ))
}

/// Reads lines until the other side's hello (lines before it, a host's banner say, are passed over): the hello, or
/// why there is none.
pub fn read_hello(input: &mut impl BufRead) -> Result<Value, String> {
    let mut line = String::new();
    for _ in 0..MOST_BEFORE_HELLO {
        line.clear();
        match input.read_line(&mut line) {
            Ok(0) => return Err("it ended before it said hello".into()),
            Ok(_) => {
                if let Some(v) = is_hello(&line) {
                    return Ok(v);
                }
            }
            Err(e) => return Err(format!("it could not be read: {e}")),
        }
    }
    Err(format!("it said {MOST_BEFORE_HELLO} lines and no hello"))
}

/// One message as a line of the protocol.
pub fn write_line(out: &mut impl Write, text: &str) -> std::io::Result<()> {
    out.write_all(text.as_bytes())?;
    out.write_all(b"\n")
}

/// The window's hello when it forwarded the Arena key: the connection read again (a project's settings, a session
/// taken up) is given it again, for this run alone.
static FORWARDED: std::sync::OnceLock<Value> = std::sync::OnceLock::new();

/// The forwarded key, if any, applied to a connection just read (`App::load`).
pub fn forwarded_key(connection: &mut ca_settings::Connection) {
    if let Some(theirs) = FORWARDED.get() {
        take_key(connection, theirs);
    }
}

/// The Arena key a window forwarded: applied to this run's connection, in memory, and kept out of the log.
pub fn take_key(connection: &mut ca_settings::Connection, theirs: &Value) {
    let a = &theirs["arena"];
    let Some(key) = a["key"].as_str().filter(|k| !k.is_empty()) else { return };
    crate::log::hide(key);
    connection.api_key = Some(ca_core::Secret::new(key));
    if let Some(url) = a["url"].as_str().filter(|u| !u.is_empty()) {
        connection.url = Some(url.trim_end_matches('/').to_string());
    }
    if let Some(g) = a["gateway"].as_str().filter(|g| !g.is_empty()) {
        connection.gateway = Some(g.to_string());
    }
}

/// The protocol's input and output, taken from the process (see the module's words): what is read and written
/// from now on, while fd 0 is the null device and fd 1 the standard error.
#[cfg(unix)]
fn take_stdio() -> std::io::Result<(std::fs::File, std::fs::File)> {
    use std::os::fd::AsFd;
    // `try_clone_to_owned` duplicates with close-on-exec: no program started from here has them.
    let input = std::io::stdin().as_fd().try_clone_to_owned()?;
    let output = std::io::stdout().as_fd().try_clone_to_owned()?;
    let null = std::fs::File::open("/dev/null")?;
    nix::unistd::dup2_stdin(null.as_fd()).map_err(std::io::Error::from)?;
    nix::unistd::dup2_stdout(std::io::stderr().as_fd()).map_err(std::io::Error::from)?;
    Ok((std::fs::File::from(input), std::fs::File::from(output)))
}

/// Elsewhere (a Windows host): the process's own input and output, with what a program it starts writes left to it.
#[cfg(not(unix))]
fn take_stdio() -> std::io::Result<(Box<dyn std::io::Read + Send>, Box<dyn Write + Send>)> {
    Ok((Box::new(std::io::stdin()), Box::new(std::io::stdout())))
}

/// The window's lines become its messages to the driver (as the in-process window's face, 0); its end, or one
/// that cannot be read, is `quit`.
pub fn lines_in(input: impl BufRead, to_driver: tokio::sync::mpsc::UnboundedSender<(u64, Value)>) {
    for line in input.lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(&line) {
            Ok(v) if v.is_object() => {
                if to_driver.send((0, v)).is_err() {
                    return;
                }
            }
            _ => crate::log::line("the window sent a line that is not a message: passed over"),
        }
    }
    let _ = to_driver.send((0, json!({"type": "quit"})));
}

/// The session's messages (those for this face) become lines, flushed whenever none waits; a message the line
/// fell behind on is `behind` (the window asks for the state again). A write that fails (the link went) is `quit`.
pub fn lines_out(
    mut from_driver: tokio::sync::broadcast::Receiver<String>,
    out: impl Write,
    to_driver: tokio::sync::mpsc::UnboundedSender<(u64, Value)>,
) {
    use tokio::sync::broadcast::error::RecvError;
    let mut out = std::io::BufWriter::with_capacity(64 * 1024, out);
    loop {
        let text = match from_driver.blocking_recv() {
            Ok(text) if !ca_server::is_for(&text, 0) => continue,
            Ok(text) => text,
            Err(RecvError::Lagged(_)) => json!({"type": "behind"}).to_string(),
            Err(RecvError::Closed) => break,
        };
        let wrote =
            write_line(&mut out, &text).and_then(|()| if from_driver.is_empty() { out.flush() } else { Ok(()) });
        if wrote.is_err() {
            let _ = to_driver.send((0, json!({"type": "quit"})));
            return;
        }
    }
    let _ = out.flush();
}

/// `--folders`: the window's folder picker answered, with no session, until the window goes.
pub fn folders(input: impl BufRead, mut out: impl Write, data: &std::path::Path, home: Option<&std::path::Path>) {
    for line in input.lines() {
        let Ok(line) = line else { break };
        let Ok(m) = serde_json::from_str::<Value>(&line) else { continue };
        let mut reply = match m["type"].as_str().unwrap_or("") {
            "folders" => crate::ide_chat::mentions::list(m["path"].as_str().unwrap_or(""), m["files"] != false, home),
            "recent_folders" => {
                let items: Vec<Value> = crate::ide_folders::read(data)
                    .into_iter()
                    .filter(|f| std::path::Path::new(f).is_dir())
                    .map(|f| json!({"path": f, "workspace": false}))
                    .collect();
                json!({"type": "recent_folders", "items": items, "home": home.map(|h| h.display().to_string())})
            }
            "quit" => break,
            _ => continue,
        };
        if m["key"].is_string() || m["key"].is_number() {
            reply["key"] = m["key"].clone();
        }
        if write_line(&mut out, &reply.to_string()).and_then(|()| out.flush()).is_err() {
            break;
        }
    }
}

/// `code-arena ide --stdio`: this process's standard input and output taken for the protocol (see the module's
/// words), then [`serve`]d.
pub async fn run(
    app: &mut crate::app::App,
    opts: crate::session::Opts,
    resume: crate::session::Resume,
    folders_only: bool,
) -> anyhow::Result<i32> {
    let (input, output) = take_stdio()?;
    serve(app, opts, resume, folders_only, input, output).await
}

/// The hello said and heard on `input` and `output`, then the folder picker (`folders_only`) or the IDE's session
/// with them as its one face. A session to resume that this host never kept (the link dropped before anything was
/// said in it) is begun anew.
pub async fn serve(
    app: &mut crate::app::App,
    opts: crate::session::Opts,
    resume: crate::session::Resume,
    folders_only: bool,
    input: impl std::io::Read + Send + 'static,
    mut output: impl Write + Send + 'static,
) -> anyhow::Result<i32> {
    let mut input = std::io::BufReader::new(input);
    let home = app.home.clone().or_else(dirs::home_dir);
    let ours = hello(PROTOCOL, ca_core::VERSION, json!({"home": home.as_ref().map(|h| h.display().to_string())}));
    write_line(&mut output, &ours.to_string()).and_then(|()| output.flush())?;
    let theirs = tokio::task::block_in_place(|| read_hello(&mut input))
        .map_err(|e| anyhow::anyhow!("the window's hello: {e}"))?;
    if let Err(e) = check(&theirs, PROTOCOL, ca_core::VERSION, "host", "window") {
        let _ = write_line(&mut output, &json!({"type": "remote_refused", "error": e}).to_string());
        let _ = output.flush();
        eprintln!("{e}");
        return Ok(2);
    }
    if theirs["arena"]["key"].as_str().is_some_and(|k| !k.is_empty()) {
        let _ = FORWARDED.set(theirs.clone());
    }
    take_key(&mut app.connection, &theirs);
    if folders_only {
        let data = app.paths.data.clone();
        tokio::task::block_in_place(|| folders(input, output, &data, home.as_deref()));
        return Ok(0);
    }
    let resume = match resume {
        crate::session::Resume::Id(id) if !kept(app, &id) => crate::session::Resume::New,
        r => r,
    };
    let (to_driver, from_ui) = tokio::sync::mpsc::unbounded_channel();
    let (to_ui, _) = tokio::sync::broadcast::channel::<String>(4096);
    let recv = to_ui.subscribe();
    let quit = to_driver.clone();
    std::thread::spawn(move || lines_in(input, quit));
    let quit = to_driver.clone();
    let (wrote, written) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        lines_out(recv, output, quit);
        let _ = wrote.send(());
    });
    drop(to_driver);
    let args = crate::ide::IdeArgs { opts, resume, face: crate::ide::Face::Native { from_ui, to_ui } };
    let code = crate::ide::run(app, args).await;
    // `bye` and what came before it are written before the process ends (the driver's last senders go with it).
    let _ = tokio::task::block_in_place(|| written.recv_timeout(std::time::Duration::from_secs(2)));
    code
}

/// Whether this host keeps the session `id`.
fn kept(app: &crate::app::App, id: &str) -> bool {
    crate::session::open_store(app).is_ok_and(|s| s.summary(id).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hello_is_found_after_a_hosts_banner_and_a_mismatch_names_both_sides() {
        let ours = hello(PROTOCOL, "1.2.3", json!({"home": "/home/sara"}));
        assert_eq!(ours["type"], HELLO);
        assert_eq!(ours["home"], "/home/sara");
        let text = format!("Welcome to the host!\n\n{ours}\n{{\"type\":\"state\"}}\n");
        let mut input = std::io::Cursor::new(text.into_bytes());
        let got = read_hello(&mut input).expect("hello");
        assert_eq!(got, ours);
        // What comes after the hello is left to be read.
        let mut rest = String::new();
        input.read_line(&mut rest).expect("rest");
        assert_eq!(rest.trim(), "{\"type\":\"state\"}");

        assert_eq!(check(&got, PROTOCOL, "1.2.3", "window", "host"), Ok(()));
        let e = check(&got, PROTOCOL, "1.2.4", "window", "host").expect_err("versions differ");
        assert_eq!(
            e,
            "The host runs Code Arena 1.2.3 (protocol 1) and the window Code Arena 1.2.4 (protocol 1): they do not \
             work together. Both must be the same version."
        );
        let e = check(&got, PROTOCOL + 1, "1.2.3", "window", "host").expect_err("protocols differ");
        assert!(e.contains("(protocol 1) and the window Code Arena 1.2.3 (protocol 2)"), "{e}");
        assert!(read_hello(&mut std::io::Cursor::new(b"motd\n".to_vec())).is_err());
    }

    #[test]
    fn the_windows_lines_are_its_messages_and_its_end_is_quit() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let text = "{\"type\":\"hello\"}\n\nnot json\n{\"type\":\"send\",\"text\":\"hi\"}\n";
        lines_in(std::io::Cursor::new(text.as_bytes().to_vec()), tx);
        let mut got = Vec::new();
        while let Ok((face, m)) = rx.try_recv() {
            assert_eq!(face, 0);
            got.push(m["type"].as_str().unwrap_or("").to_string());
        }
        assert_eq!(got, ["hello", "send", "quit"]);
    }

    /// A writer the test reads back.
    #[derive(Clone, Default)]
    struct Shared(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl Write for Shared {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("lock").extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_sessions_messages_for_this_face_are_lines_and_a_lag_is_behind() {
        let (to_ui, _) = tokio::sync::broadcast::channel::<String>(2);
        let recv = to_ui.subscribe();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        // Three into a channel of two: the first is lost, and the line says it fell behind.
        to_ui.send(json!({"type": "a"}).to_string()).expect("a");
        to_ui.send(ca_server::to_face(3, json!({"type": "for_another"})).to_string()).expect("b");
        to_ui.send(ca_server::to_face(0, json!({"type": "mine"})).to_string()).expect("c");
        drop(to_ui);
        let out = Shared::default();
        lines_out(recv, out.clone(), tx);
        let text = String::from_utf8(out.0.lock().expect("lock").clone()).expect("utf-8");
        let kinds: Vec<String> = text
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).expect("json")["type"].as_str().unwrap_or("").to_string())
            .collect();
        assert_eq!(kinds, ["behind", "mine"]);
    }

    #[test]
    fn the_folder_picker_lists_folders_and_says_the_key_again() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::create_dir(dir.path().join("app")).expect("app");
        std::fs::write(dir.path().join("note.txt"), "x").expect("file");
        let ask = json!({"type": "folders", "path": "~", "files": false, "key": "remote"}).to_string();
        let input = format!("{ask}\n{{\"type\":\"recent_folders\",\"key\":7}}\n{{\"type\":\"quit\"}}\n{ask}\n");
        let out = Shared::default();
        folders(std::io::Cursor::new(input.into_bytes()), out.clone(), dir.path(), Some(dir.path()));
        let text = String::from_utf8(out.0.lock().expect("lock").clone()).expect("utf-8");
        let replies: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).expect("json")).collect();
        assert_eq!(replies.len(), 2, "nothing is answered after quit: {text}");
        assert_eq!(replies[0]["type"], "folders");
        assert_eq!(replies[0]["key"], "remote");
        assert_eq!(replies[0]["entries"], json!([{"name": "app", "dir": true}]));
        assert_eq!(replies[1]["type"], "recent_folders");
        assert_eq!(replies[1]["key"], 7);
    }

    #[test]
    fn a_forwarded_key_is_this_runs_alone() {
        let mut connection = ca_settings::Connection::default();
        let theirs = hello(
            PROTOCOL,
            ca_core::VERSION,
            json!({"arena": {"url": "https://arena.example/", "key": "sk-forwarded-test", "gateway": "http://g"}}),
        );
        take_key(&mut connection, &theirs);
        assert_eq!(connection.url.as_deref(), Some("https://arena.example"));
        assert_eq!(connection.api_key.as_ref().map(|k| k.expose()), Some("sk-forwarded-test"));
        assert_eq!(connection.gateway.as_deref(), Some("http://g"));
        // A hello without a key leaves the connection as it was.
        let mut none = ca_settings::Connection::default();
        take_key(&mut none, &hello(PROTOCOL, ca_core::VERSION, json!({})));
        assert!(none.api_key.is_none() && none.url.is_none());
    }
}
