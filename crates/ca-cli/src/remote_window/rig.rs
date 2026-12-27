//! What the tests of a window on a host share: the host's program played by a script, and what it was told.

use super::*;
use crate::remote::tests::{Host, write_program};

/// A host's Code Arena of the test's: it says `hello_version` in its hello, keeps each run's arguments and the
/// window's hello; its first run drops the link once it has said its state (asked to stop there, as a TERM
/// asks it: `bye`, then the end of its output), the next ones keep the window's lines until `quit`.
pub fn driver(hello_version: &str) -> String {
    driver_saying(hello_version, &[])
}

/// The same, saying `after` (lines of JSON) after its state on each run.
pub fn driver_saying(hello_version: &str, after: &[&str]) -> String {
    let v = ca_core::VERSION;
    // Said as they are: printf's %s reads no backslash of theirs.
    let after: String = after.iter().map(|l| format!("printf '%s\\n' '{l}'\n")).collect();
    format!(
        "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 'code-arena {v}'; exit 0; }}\n\
         echo \"$*\" >> \"$HOME/runs\"\n\
         echo '{{\"type\":\"remote_hello\",\"protocol\":{PROTOCOL},\"version\":\"{hello_version}\",\"home\":\"/h\"}}'\n\
         read -r hello || exit 0\necho \"$hello\" >> \"$HOME/hellos\"\n\
         echo '{{\"type\":\"state\",\"session\":\"s1\",\"folder\":\"/work/app\",\"mode\":\"auto-edit\",\"model\":\"m1\",\"thinking\":\"high\"}}'\n\
         {after}\
         [ \"$(wc -l < \"$HOME/runs\")\" -gt 1 ] || {{ echo '{{\"type\":\"bye\"}}'; exit 0; }}\n\
         while read -r line; do echo \"$line\" >> \"$HOME/got\"; \
         case $line in *'\"type\":\"quit\"'*) echo '{{\"type\":\"bye\"}}'; exit 0 ;; esac; done\n"
    )
}

pub fn installed(h: &Host, text: &str) {
    write_program(&h.home().join(format!(".code-arena/bin/code-arena-{}", ca_core::VERSION)), text);
}

pub fn read(h: &Host, name: &str) -> String {
    std::fs::read_to_string(h.home().join(name)).unwrap_or_default()
}

/// The next message said to the window that `is` is, the others passed over.
pub async fn until(rx: &mut broadcast::Receiver<String>, is: impl Fn(&Value) -> bool) -> Value {
    loop {
        let text = tokio::time::timeout(Duration::from_secs(30), rx.recv()).await.expect("in time").expect("open");
        let v: Value = serde_json::from_str(&text).expect("json");
        if is(&v) {
            return v;
        }
    }
}

pub fn link_is(state: &'static str) -> impl Fn(&Value) -> bool {
    move |v| v["type"] == "remote_link" && v["state"] == state
}

/// Waits for a file of the host's to say what is looked for.
pub fn waited(h: &Host, name: &str, has: &str) -> String {
    let end = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let text = read(h, name);
        if text.contains(has) {
            return text;
        }
        assert!(std::time::Instant::now() < end, "{name} never said {has}: {text}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub fn rid() -> &'static str {
    if std::env::consts::ARCH == "aarch64" { "linux-arm64-static" } else { "linux-x64-static" }
}

/// A driver of this version built before it said `alive` (protocol 1).
pub fn older_build() -> String {
    let older = driver(ca_core::VERSION).replace(&format!("\"protocol\":{PROTOCOL}"), "\"protocol\":1");
    assert_ne!(older, driver(ca_core::VERSION));
    older
}

/// A host's Code Arena whose session is `s1` in `/work/app`, written as `body` says after its state (`$line`: each
/// of the window's lines, kept in `got`).
pub fn driver_doing(body: &str) -> String {
    let v = ca_core::VERSION;
    format!(
        "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 'code-arena {v}'; exit 0; }}\n\
         echo \"$*\" >> \"$HOME/runs\"\n\
         echo '{{\"type\":\"remote_hello\",\"protocol\":{PROTOCOL},\"version\":\"{v}\",\"home\":\"/h\"}}'\n\
         read -r hello || exit 0\n\
         echo '{{\"type\":\"state\",\"session\":\"s1\",\"folder\":\"/work/app\"}}'\n\
         while read -r line; do echo \"$line\" >> \"$HOME/got\"\n{body}\ndone\n"
    )
}

/// Waits for `done`.
pub fn waited_for(done: impl Fn() -> bool, what: &str) {
    let end = std::time::Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(std::time::Instant::now() < end, "never: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Not a test: a window's process without its window, for `scripts/quality/ssh_ask.sh`, which plays the window. The
/// first line of its input says which host (`{host, folder?, session?, program?, choose?}`), each after it is a message of the
/// window's, and each message to the window is a line of its output. It goes as a window does when its input ends.
/// Folders, settings and ssh are what the environment says (`CODE_ARENA_HOME`, `CODE_ARENA_SSH`), so it is run by hand
/// only.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "a window for scripts/quality/ssh_ask.sh, spoken to over its input and output"]
async fn a_window_spoken_to_over_its_input_and_output() {
    use std::io::Write;
    fn next() -> Option<Value> {
        let mut line = String::new();
        let read = std::io::stdin().read_line(&mut line).expect("a line");
        (read > 0).then(|| serde_json::from_str(&line).expect("a message"))
    }
    let first = tokio::task::block_in_place(next).expect("which host");
    let word = |k: &str| first[k].as_str().map(str::to_string);
    let app = crate::app::App::load(None).expect("the settings");
    let mut ctx = Arc::into_inner(Ctx::of(&app)).expect("nobody else's yet");
    if let Some(p) = word("program") {
        ctx.program = p.into();
    }
    let t = Target::parse(&word("host").expect("a host")).expect("a host's name");
    let (to_ui, mut said) = broadcast::channel::<String>(4096);
    let shown = tokio::spawn(async move {
        // The harness has begun a line of its own.
        println!();
        loop {
            match said.recv().await {
                Ok(l) => {
                    let mut out = std::io::stdout().lock();
                    let _ = writeln!(out, "{l}").and_then(|()| out.flush());
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(_) => return,
            }
        }
    });
    let start = Start { choose: first["choose"] == true, ..Start::default() };
    let (send, link, task) = remote(Arc::new(ctx), t, word("folder"), word("session"), start, to_ui, Guards::default());
    let (tx, mut asked) = mpsc::unbounded_channel::<Value>();
    std::thread::spawn(move || std::iter::from_fn(next).try_for_each(|m| tx.send(m)));
    while let Some(m) = asked.recv().await {
        send.send((0, m)).expect("the window's messages are read");
    }
    gone(&link, &send, task).await;
    drop((send, link));
    let _ = tokio::time::timeout(Duration::from_secs(5), shown).await;
}
