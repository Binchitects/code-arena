//! The one line to a host: what is written to it is read by nothing it was not for, and what the host says has an end.

use super::super::ask::{Asker, Asks};
use super::super::build::checked;
use super::super::tests::{Host, host, host_without, question_program, write_program};
use super::*;

fn target() -> Target {
    Target::parse("dev@box").expect("t")
}

/// The host's ssh with `before` run first, its words the way ssh's own come.
fn saying_first(h: Host, before: &str) -> Host {
    let program = h.dir.path().join("ssh-first");
    let ours = quote(&h.ssh.program.display().to_string());
    write_program(&program, &format!("#!/bin/sh\ncase $1 in -V|-G) ;; *) {before};; esac\nexec {ours} \"$@\"\n"));
    Host { ssh: Ssh { program }, dir: h.dir }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_reads_nothing_of_what_comes_after_it_and_a_login_s_words_are_passed_over() {
    // The login's words end without a line's end.
    let h = saying_first(host(), "echo 'Welcome!'; printf 'motd '");
    let mut line = h.line().await.expect("signed in");
    let said = line.say("cat; read -r x; echo \"[$x]\"; echo wrong >&2; false").await.expect("said");
    assert_eq!((said.code, said.out.as_str()), (1, "[]\nwrong\n"));
    let said = line.say("printf 'no end'").await.expect("said");
    assert_eq!((said.code, said.out.as_str()), (0, "no end"));
    // One of two lines is not sent at all: the second would be read as a command.
    for bad in ["echo a\ntouch \"$HOME/pwned\"", "echo a\rb", "echo a\0b"] {
        assert!(line.say(bad).await.is_err());
    }
    assert_eq!(line.say("ls -A \"$HOME\"").await.expect("said").out, "");
    assert_eq!(h.runs().lines().count(), 1, "one ssh for all of it");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_for_a_program_that_has_just_ended_does_nothing_in_the_shell() {
    let h = host();
    let mut line = h.line().await.expect("signed in");
    let paths = [
        "$(touch \"$HOME/pwned\")",
        "`touch $HOME/pwned`",
        "\"; touch \"$HOME/pwned\"; \"",
        "';touch $HOME/pwned;'",
        "\\\"; touch $HOME/pwned #",
        "&& touch $HOME/pwned",
        "!!\n${HOME}",
    ];
    for path in paths {
        let m = serde_json::json!({"type": "folders", "path": path, "key": 1});
        // What the host reads is the message all the same.
        assert_eq!(serde_json::from_str::<Value>(&inert(&m)).expect("json"), m);
        line.send(&m).await.expect("sent");
        assert!(matches!(line.heard().await, Ok(Heard::Ended(127))), "{path}");
    }
    assert_eq!(line.say("ls -A \"$HOME\"").await.expect("said").out, "");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_that_says_too_much_is_let_go() {
    let h = host();
    let mut line = h.line().await.expect("signed in");
    let f = line.say("yes").await.expect_err("too much");
    assert_eq!((f.why, f.text.as_str()), (Why::Much, "dev@box said too much."));
    // Before it says it is there, on either way it has.
    for flood in ["head -c 3000000 /dev/zero", "head -c 3000000 /dev/zero | tr '\\0' 'a\\n' >&2"] {
        let f = saying_first(host(), flood).line().await.err().expect("too much");
        assert_eq!(f.why, Why::Much, "{flood}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_build_cut_half_way_or_changed_on_the_way_leaves_nothing_there() {
    let v = ca_core::VERSION;
    let h = host();
    let there = h.home().join(".code-arena/bin");
    let build = h.dir.path().join("build");
    // Lines a shell would run, should they ever come to it.
    let lines = "touch \"$HOME/pwned\"\n".repeat(200_000);
    // (It ends when it is asked its version, and not when a shell reads it line after line.)
    let version = format!("#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 'code-arena {v}'; exit 0; }}\n");
    write_program(&build, &(version + &lines));
    let sum = checked(&build).expect("sum");
    let left = |h: &Host| -> Vec<String> {
        let bin = std::fs::read_dir(h.home().join(".code-arena/bin")).into_iter().flatten().flatten();
        bin.map(|e| e.file_name().to_string_lossy().into_owned()).collect()
    };
    let mut line = h.line().await.expect("signed in");
    let f = line.put(&build, &"0".repeat(64), |_| {}).await.expect_err("another file");
    assert!(f.text.contains("is not the file sent") && f.text.contains(&sum), "{}", f.text);
    assert_eq!(left(&h), Vec::<String>::new());
    // The same line goes on, and what is sent well is there, its progress said.
    let mut done = 0;
    line.put(&build, &sum, |d| done = d).await.expect("put");
    assert_eq!(done, std::fs::metadata(&build).expect("build").len());
    assert_eq!(left(&h), [format!("code-arena-{v}")]);
    assert_eq!(
        std::fs::read(there.join(format!("code-arena-{v}"))).expect("there"),
        std::fs::read(&build).expect("here")
    );
    drop(line);
    // The host cannot write it (no `head` there: as on a full disk): the rest of the build is read by nothing.
    let h = host_without(&["head"]);
    let mut line = h.line().await.expect("signed in");
    let f = line.put(&build, &sum, |_| {}).await.expect_err("not put");
    assert_eq!(f.why, Why::NoProgram, "{f}");
    // (The host has time to run what it was sent before the line goes.)
    tokio::time::sleep(Duration::from_millis(700)).await;
    drop(line);
    assert_eq!(left(&h), Vec::<String>::new());
    assert!(!h.home().join("pwned").exists());
    // A home that cannot be written is said in the host's own words, and nothing is sent.
    let h = host();
    std::fs::write(h.home().join(".code-arena"), "a file in its place").expect("file");
    let mut sent = 0;
    let f = h.line().await.expect("signed in").put(&build, &sum, |d| sent = d).await.expect_err("not put");
    assert!(f.text.starts_with("The build could not be put on dev@box: ") && f.waits(), "{f}");
    assert_eq!(sent, 0);
    // The window goes half way through: the host's part is not taken for the build.
    let h = host();
    let mut line = h.line().await.expect("signed in");
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut tx = Some(tx);
    tokio::select! {
        _ = line.put(&build, &sum, |_| if let Some(t) = tx.take() { let _ = t.send(()); }) => {}
        _ = async { rx.await.expect("begun") } => {}
    }
    drop(line);
    tokio::time::sleep(Duration::from_millis(500)).await;
    // (What is left of it there with a real ssh, `ssh_ask.sh` looks at.)
    assert!(!h.home().join(".code-arena/bin").join(format!("code-arena-{v}")).exists());
    assert!(!h.home().join("pwned").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_build_that_may_not_run_where_it_was_put_says_so() {
    let h = host();
    let build = h.dir.path().join("build");
    write_program(&build, "#!/no/such/interpreter\n");
    let sum = checked(&build).expect("sum");
    // `sh` says 127 for a missing interpreter: that is another end than the one of a folder that runs nothing.
    let put = h.line().await.expect("signed in").put(&build, &sum, |_| {}).await;
    assert!(put.is_ok(), "{put:?}");
    write_program(&build, "#!/etc\n");
    let sum = checked(&build).expect("sum");
    let f = h.line().await.expect("signed in").put(&build, &sum, |_| {}).await.expect_err("may not run");
    assert!(f.text.contains("may not run in that folder"), "{f}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_command_for_a_changed_key_names_a_host_on_the_way_and_no_other() {
    let h = host();
    let fails = h.dir.path().join("fails");
    let changed = |name: &str| {
        let text = format!(
            "@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @\nHost key for {name} has changed and you have requested \
             strict checking.\nHost key verification failed.\n"
        );
        std::fs::write(&fails, text).expect("fails");
    };
    changed("box");
    let f = h.line().await.err().expect("changed");
    assert_eq!((f.why, &f.said()["command"]), (Why::HostKeyChanged, &"ssh-keygen -R 'box'".into()));
    // A host before it can write such words itself, and would have the person forget another's key.
    changed("git.example");
    let f = h.line().await.err().expect("changed");
    assert_eq!((f.why, &f.said()["command"]), (Why::HostKeyChanged, &"ssh-keygen -R 'box'".into()));
    assert!(!f.text.contains("git.example"), "{f}");
}

#[tokio::test(flavor = "multi_thread")]
async fn ssh_ends_with_the_line_and_when_the_person_cancels() {
    let h = host();
    let mut line = h.line().await.expect("signed in");
    let pid = line.say("echo $PPID $$").await.expect("said").out;
    let gone = |pid: &str| !Path::new("/proc").join(pid).exists();
    let shell = pid.split_whitespace().last().expect("a pid").to_string();
    assert!(!gone(&shell));
    drop(line);
    for _ in 0..200 {
        if gone(&shell) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(gone(&shell), "nothing of it goes on");
    // A question cancelled.
    h.asks(&["3|made-up-words|dev@box's password: "]);
    let (to_ui, mut rx) = tokio::sync::broadcast::channel(16);
    let asks = Arc::new(Asks::default());
    let data = h.dir.path().join("data");
    let asker = Arc::new(Asker::new(h.ssh.clone(), target(), data, question_program(&h), to_ui, asks.clone()));
    let (ssh, t) = (h.ssh.clone(), target());
    let run = asker.begin(true).expect("run");
    let open = tokio::spawn(async move { Line::open(&ssh, &t, run).await.err() });
    let n = loop {
        let l = tokio::time::timeout(Duration::from_secs(20), rx.recv()).await.expect("in time").expect("open");
        let v: Value = serde_json::from_str(&l).expect("json");
        if v["type"] == "remote_ask" {
            break v["n"].clone();
        }
    };
    let before = h.runs().lines().count();
    asks.answered(&mut serde_json::json!({"type": "remote_answer", "n": n, "cancel": true}));
    let f = open.await.expect("ended").expect("not signed in");
    assert_eq!((f.why, f.waits()), (Why::Cancelled, true));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(h.runs().lines().count(), before, "ssh asks no second time");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_with_no_sh_is_told_from_one_that_let_nobody_in() {
    let h = host();
    let program = h.dir.path().join("windows");
    let script = "#!/bin/sh\nfor last; do :; done\ncase $last in 'cmd /c ver') printf '\\r\\nMicrosoft Windows [Version \
                  10.0.1]\\r\\n' ;; *) echo \"'sh' is not a command.\" >&2; exit 1 ;; esac\n";
    write_program(&program, script);
    let h = Host { ssh: Ssh { program }, dir: h.dir };
    let f = h.line().await.err().expect("no sh");
    assert_eq!(f.why, Why::NoShell, "{f}");
    let (to_ui, _rx) = tokio::sync::broadcast::channel(16);
    let data = h.dir.path().join("data");
    let asker = Asker::new(h.ssh.clone(), target(), data, "/bin/true".into(), to_ui, Arc::default());
    let run = Arc::new(asker).begin(true).expect("run");
    assert_eq!(is_windows(&h.ssh, &target(), run).await, Ok(true));
}
