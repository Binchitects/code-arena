//! ssh's questions told apart, and to whom an answer is given: each way a host, or a program beside ssh, could cheat.

use super::*;
use crate::remote::tests::{Host, host, write_program};

const ASKED: &str = "dev@box's password: ";

fn known(user: &str, host: &str, label: &str) -> Known {
    Known { user: user.into(), host: host.into(), alias: None, label: label.into() }
}

/// An ssh that marks a host's words, on the way to `dev@box` alone.
fn names() -> Names {
    Names { marks: true, hosts: vec![known("dev", "box", "dev@box")], through: false }
}

fn of(text: &str, names: &Names) -> Question {
    question("", text, "dev@box", names)
}

#[test]
fn a_host_s_words_are_the_host_s_however_much_they_look_like_ssh_s() {
    let dir = tempfile::tempdir().expect("dir");
    let key = dir.path().join("id");
    std::fs::write(&key, "a made-up key").expect("key");
    let mine = format!("Enter passphrase for key '{}': ", key.display());
    // What ssh itself asks.
    assert_eq!((of(ASKED, &names()).kind, of(ASKED, &names()).keep), (Kind::Password, true));
    assert_eq!((of(&mine, &names()).kind, of(&mine, &names()).keep), (Kind::Passphrase, true));
    let host_key = "The authenticity of host 'box (10.0.0.9)' can't be established.\nED25519 key fingerprint is \
                    SHA256:abc.\nAre you sure you want to continue connecting (yes/no/[fingerprint])? ";
    let q = of(host_key, &names());
    assert_eq!((q.kind, q.keep, q.title.as_str()), (Kind::Key, false, "Is this really dev@box?"));
    assert!(q.text.contains("SHA256:abc"));
    // The same words from the host: ssh puts its name before them, and nothing after it is ssh's.
    let old = Names { marks: false, ..names() };
    let another = "eve@elsewhere's password: ".to_string();
    let missing = "Enter passphrase for key '/no/such/file': ".to_string();
    let host_s = [
        (format!("(dev@box) {mine}"), names()),
        (format!("(dev@box) {ASKED}"), names()),
        (format!("(dev@box) {host_key}"), names()),
        ("(dev@box) Password: ".into(), names()),
        ("(dev@box) Verification code: ".into(), names()),
        // Not marked, and not what ssh asks for a host on the way, or for a key of this computer.
        (another, names()),
        ("dev@box's password:  ".into(), names()),
        ("Your bank says: dev@box's password: ".into(), names()),
        (missing, names()),
        (mine.replace("': ", "' (again): "), names()),
        ("Password: ".into(), names()),
        ("dev@box's password".into(), names()),
        // An ssh that marks nothing cannot be told from its host.
        (ASKED.into(), old.clone()),
        (mine.clone(), old),
    ];
    for (text, names) in host_s {
        let q = of(&text, &names);
        assert_eq!((q.kind, q.keep), (Kind::Host, false), "{text:?}: {q:?}");
        assert!(q.title.ends_with("asks") && q.title.contains("dev@box"), "{q:?}");
    }
    // The name ssh puts there is taken off the words; one the host writes itself is a part of them.
    assert_eq!(of("(dev@box) Code: ", &names()).text, "Code:");
    assert_eq!(of("(your bank) Code: ", &names()).text, "(your bank) Code:");
}

#[test]
fn what_is_shown_of_a_question_hides_nothing_and_has_an_end() {
    let q = of("(dev@box) Code\u{202e}drowssap\u{1b}[2K\u{7}\n\n\n\n for\u{200b} you: ", &names());
    assert!(!q.text.chars().any(|c| (c.is_control() && c != '\n') || "\u{202e}\u{200b}".contains(c)), "{q:?}");
    assert!(!q.text.contains("\n\n"));
    let long = of(&format!("(dev@box) {}", "x".repeat(10 * 1024)), &names());
    assert_eq!(long.text.chars().count(), MOST_SHOWN + 1);
    let key = of(&format!("{}(yes/no)? ", "x".repeat(10 * 1024)), &names());
    assert_eq!(key.text.chars().count(), MOST_SHOWN_KEY + 1);
    // ssh's own notes have nothing to keep.
    assert_eq!(question("none", ASKED, "dev@box", &names()).kind, Kind::Notice);
    let q = question("confirm", ASKED, "dev@box", &names());
    assert_eq!((q.kind, q.keep), (Kind::Confirm, false));
}

#[test]
fn a_password_is_asked_for_the_host_on_the_way_that_ssh_names() {
    let said = "user dev\nhostname 10.0.0.9\nhostkeyalias Build\nproxyjump sara@gate,ops@inner:2222\nport 22\n";
    let t = Target::parse("build").expect("t");
    let (one, jumps, through) = resolved_of(said, &t);
    let one = one.expect("known");
    assert_eq!((one.host.as_str(), one.alias.as_deref(), one.label.as_str()), ("10.0.0.9", Some("Build"), "build"));
    assert_eq!((jumps, through), (vec!["sara@gate".to_string(), "ops@inner:2222".into()], false));
    assert!(resolved_of("user dev\nhostname x\nproxycommand nc x\n", &t).2);
    let way = Names { marks: true, hosts: vec![known("sara", "gate", "gate"), one], through: false };
    let of = |text: &str| question("", text, "build", &way);
    assert_eq!(of("sara@gate's password: ").title, "Password for gate");
    // (By its alias, in the letters ssh writes it.)
    let q = of("dev@build's password: ");
    assert_eq!((q.kind, q.title.as_str(), q.keep), (Kind::Password, "Password for build", true));
    // The user's name is another's with other letters... of another host.
    assert_eq!(of("dev@gate's password: ").kind, Kind::Host);
    // A host's own words of two on the way are said to be the one's that ssh names.
    assert_eq!(of("(sara@gate) Code: ").title, "gate asks");
    assert_eq!(of("Code: ").title, "build, or a host on the way to it, asks");
    // A key's passphrase is right for each host on the way once.
    let dir = tempfile::tempdir().expect("dir");
    let key = dir.path().join("id");
    std::fs::write(&key, "a made-up key").expect("key");
    assert_eq!(of(&format!("Enter passphrase for key '{}': ", key.display())).times, 2);
    // One password's question for two hosts: which it is cannot be told, so it is not kept.
    let two =
        Names { marks: true, hosts: vec![known("dev", "box", "one"), known("dev", "box", "two")], through: false };
    let q = question("", ASKED, "two", &two);
    assert_eq!((q.title.as_str(), q.keep), ("Password for one or two", false));
}

#[test]
fn the_version_of_an_ssh_is_read_from_its_words() {
    assert_eq!(version_of("OpenSSH_10.2p1 Ubuntu-2, OpenSSL 3.5"), Some((10, 2)));
    assert_eq!(version_of("OpenSSH_for_Windows_8.1p1, LibreSSL 3.0.2"), Some((8, 1)));
    assert_eq!(version_of("OpenSSH_9.9"), Some((9, 9)));
    assert_eq!(version_of("another ssh"), None);
    assert!((8, 5) < PREFIXES && PREFIXES <= (8, 6));
}

/// A window's side, and what its face is told.
struct Side {
    h: Host,
    asker: Arc<Asker>,
    asks: Arc<Asks>,
    rx: broadcast::Receiver<String>,
}

impl Side {
    fn new() -> Side {
        let h = host();
        let data = h.dir.path().join("d");
        std::fs::create_dir_all(&data).expect("data");
        let (to_ui, rx) = broadcast::channel(64);
        let asks = Arc::new(Asks::default());
        let t = Target::parse("dev@box").expect("t");
        let asker = Arc::new(Asker::new(h.ssh.clone(), t, data, "/bin/true".into(), to_ui, asks.clone()));
        Side { h, asker, asks, rx }
    }

    /// A question asked as the question program of `run` asks it.
    fn ask(&self, run: &Run, text: &str) -> tokio::task::JoinHandle<Option<String>> {
        ask_at(&run.at, text)
    }

    /// The box the window is told to show.
    async fn shown(&mut self) -> Value {
        loop {
            let l =
                tokio::time::timeout(Duration::from_secs(20), self.rx.recv()).await.expect("in time").expect("open");
            let v: Value = serde_json::from_str(&l).expect("json");
            if v["type"] == "remote_ask" {
                return v;
            }
        }
    }

    /// Whether a box was shown since.
    fn any_shown(&mut self) -> bool {
        std::iter::from_fn(|| self.rx.try_recv().ok()).any(|l| l.contains(r#""remote_ask""#))
    }

    fn answer(&self, n: &Value, answer: &str, keep: bool) {
        let mut m = json!({"type": "remote_answer", "n": n, "answer": answer, "keep": keep});
        assert!(self.asks.answered(&mut m));
        assert_eq!(m["answer"], Value::Null, "nothing of it is left in the message");
    }

    /// `text` asked and answered.
    async fn told(&mut self, run: &Run, text: &str, answer: &str, keep: bool) -> (Value, Option<String>) {
        let asked = self.ask(run, text);
        let v = self.shown().await;
        self.answer(&v["n"], answer, keep);
        (v, asked.await.expect("asked"))
    }
}

fn ask_at(at: &str, text: &str) -> tokio::task::JoinHandle<Option<String>> {
    let (at, text) = (at.to_string(), text.to_string());
    tokio::task::spawn_blocking(move || asked(&at, "", &text).map(|a| String::from_utf8(a.to_vec()).expect("text")))
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_goes_to_the_one_ssh_it_was_typed_for_and_to_nothing_after_it_is_signed_in() {
    let mut s = Side::new();
    let run = s.asker.begin(true).expect("run");
    let (token, place) = run.at.split_once(' ').expect("two");
    // Another program at the same place, with a token that is not this run's: not heard, and nothing is shown.
    for wrong in ["0".repeat(token.len()), token[1..].to_string(), String::new(), format!("{token}0")] {
        assert_eq!(ask_at(&format!("{wrong} {place}"), ASKED).await.expect("asked"), None, "{wrong}");
    }
    assert!(!s.any_shown());
    assert!(!run.called());
    let first = s.ask(&run, ASKED);
    let v = s.shown().await;
    assert_eq!((&v["kind"], &v["keep"], &v["again"]), (&json!("password"), &json!(true), &json!(false)));
    assert_eq!(v["title"], "Password for dev@box");
    // A second while the first is open gets no answer, and no box of its own.
    assert_eq!(s.ask(&run, ASKED).await.expect("asked"), None);
    assert!(!s.any_shown());
    s.answer(&v["n"], "made-up-words", false);
    assert_eq!(first.await.expect("asked").as_deref(), Some("made-up-words"));
    assert!(run.called());
    // Signed in: the right token is no use any more, and there is no place to bring it to.
    let at = run.at.clone();
    let file = run.file.clone().expect("a socket");
    assert!(file.exists());
    run.signed_in();
    assert_eq!(ask_at(&at, ASKED).await.expect("asked"), None);
    assert!(!s.any_shown() && !file.exists());
    // One ssh's token is not another's.
    let next = s.asker.begin(true).expect("run");
    let place = next.at.split_once(' ').expect("two").1.to_string();
    let old = at.split_once(' ').expect("two").0;
    assert_eq!(ask_at(&format!("{old} {place}"), ASKED).await.expect("asked"), None);
    assert!(!s.any_shown());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kept_password_is_given_once_to_its_own_question_and_forgotten_when_it_is_refused() {
    let mut s = Side::new();
    let run = s.asker.begin(true).expect("run");
    let (_, got) = s.told(&run, ASKED, "kept-words", true).await;
    assert_eq!(got.as_deref(), Some("kept-words"));
    run.signed_in();
    drop(run);
    // By itself: given with nobody asked, once. Asked again it was refused, and it is not tried a second time.
    let run = s.asker.begin(false).expect("run");
    assert_eq!(s.ask(&run, ASKED).await.expect("asked").as_deref(), Some("kept-words"));
    // Another question gets nothing of it, whoever's it is.
    run.signed_in();
    let run = s.asker.begin(false).expect("run");
    assert_eq!(s.ask(&run, "(dev@box) dev@box's password: ").await.expect("asked"), None);
    assert_eq!(run.over().await, End::Unasked(Kind::Host));
    drop(run);
    let run = s.asker.begin(false).expect("run");
    assert_eq!(s.ask(&run, ASKED).await.expect("asked").as_deref(), Some("kept-words"));
    assert_eq!(s.ask(&run, ASKED).await.expect("asked"), None);
    assert_eq!(run.over().await, End::Unasked(Kind::Password));
    assert!(!s.any_shown(), "nobody asked for this connect");
    drop(run);
    let run = s.asker.begin(false).expect("run");
    assert_eq!(s.ask(&run, ASKED).await.expect("asked"), None, "it is forgotten");
    drop(run);
    // An ssh that was given it and did not sign in, whatever ended it.
    let run = s.asker.begin(true).expect("run");
    s.told(&run, ASKED, "kept-words", true).await;
    run.signed_in();
    drop(run);
    let run = s.asker.begin(false).expect("run");
    assert!(s.ask(&run, ASKED).await.expect("asked").is_some());
    drop(run);
    let run = s.asker.begin(false).expect("run");
    assert_eq!(s.ask(&run, ASKED).await.expect("asked"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_s_own_question_is_never_kept_and_a_wrong_answer_is_not_either() {
    let mut s = Side::new();
    let run = s.asker.begin(true).expect("run");
    // The window says keep, though it was told that it cannot be.
    let (v, got) = s.told(&run, "(dev@box) Code: ", "123456", true).await;
    assert_eq!((&v["kind"], &v["keep"], got.as_deref()), (&json!("host"), &json!(false), Some("123456")));
    // Wrong and then right: the last is what is kept.
    s.told(&run, ASKED, "wrong", true).await;
    let (v, _) = s.told(&run, ASKED, "right", false).await;
    assert_eq!(v["again"], true);
    run.signed_in();
    drop(run);
    let run = s.asker.begin(false).expect("run");
    assert_eq!(s.ask(&run, ASKED).await.expect("asked"), None, "the wrong one was not kept, nor the one not ticked");
    drop(run);
    let run = s.asker.begin(false).expect("run");
    assert_eq!(s.ask(&run, "(dev@box) Code: ").await.expect("asked"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_no_and_a_cancel_end_ssh_and_an_answer_to_no_question_goes_nowhere() {
    let mut s = Side::new();
    // None is open; of no number; of a number that never was.
    for m in [json!({"answer": "x"}), json!({"n": "1", "answer": "x"}), json!({"n": 7, "answer": "x"}), json!({"n": 7})]
    {
        let mut m = m;
        m["type"] = json!("remote_answer");
        assert!(s.asks.answered(&mut m));
        assert!(!m.to_string().contains('x'), "{m}");
    }
    assert!(!s.asks.answered(&mut json!({"type": "send", "text": "x"})));
    let run = s.asker.begin(true).expect("run");
    let asked = s.ask(&run, "box is new (yes/no)? ");
    let v = s.shown().await;
    s.answer(&v["n"], "no", false);
    assert_eq!((asked.await.expect("asked"), run.over().await), (None, End::Cancelled));
    drop(run);
    let run = s.asker.begin(true).expect("run");
    let asked = s.ask(&run, ASKED);
    let v = s.shown().await;
    assert!(s.asks.answered(&mut json!({"type": "remote_answer", "n": v["n"], "cancel": true, "answer": "x"})));
    assert_eq!((asked.await.expect("asked"), run.over().await), (None, End::Cancelled));
    // Once more for the same number, too late.
    s.answer(&v["n"], "late", true);
    drop(run);
    // ssh ends its program: the box goes.
    let run = s.asker.begin(true).expect("run");
    let (token, place) = run.at.split_once(' ').expect("two");
    let mut c = std::os::unix::net::UnixStream::connect(place.strip_prefix("unix:").expect("a socket")).expect("there");
    c.write_all(format!("{token} ask {}\n{ASKED}", ASKED.len()).as_bytes()).expect("asked");
    let v = s.shown().await;
    drop(c);
    loop {
        let l = tokio::time::timeout(Duration::from_secs(20), s.rx.recv()).await.expect("in time").expect("open");
        if serde_json::from_str::<Value>(&l).expect("json") == json!({"type": "remote_ask_done", "n": v["n"]}) {
            break;
        }
    }
    assert!(run.waited() <= Duration::from_secs(20));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_answer_and_a_long_question_have_an_end() {
    let mut s = Side::new();
    let run = s.asker.begin(true).expect("run");
    let asked = s.ask(&run, &format!("(dev@box) {}", "é".repeat(MOST_QUESTION)));
    let v = s.shown().await;
    s.answer(&v["n"], &"x".repeat(2 << 20), false);
    let got = asked.await.expect("asked").unwrap_or_default();
    assert!(got.len() as u64 <= MOST_ANSWER, "{}", got.len());
    // A question said to be longer than one may be, and one that never comes whole.
    let (token, place) = run.at.split_once(' ').expect("two");
    let path = place.strip_prefix("unix:").expect("a socket").to_string();
    for said in [format!("{token} ask {}\n", MOST_QUESTION + 1), "x".repeat(4096), format!("{token} ask x\n")] {
        let mut c = std::os::unix::net::UnixStream::connect(&path).expect("there");
        let _ = c.write_all(said.as_bytes());
        let mut end = Vec::new();
        let _ = c.read_to_end(&mut end);
        assert!(end.is_empty());
    }
    assert!(!s.any_shown());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_place_is_its_owner_s_alone_and_a_port_where_a_socket_has_no_room() {
    use std::os::unix::fs::PermissionsExt;
    let s = Side::new();
    let run = s.asker.begin(true).expect("run");
    let folder = s.h.dir.path().join("d/ask");
    assert_eq!(std::fs::metadata(&folder).expect("dir").permissions().mode() & 0o777, 0o700);
    drop(run);
    assert_eq!(std::fs::read_dir(&folder).expect("dir").count(), 0, "nothing is left there");
    let far = s.h.dir.path().join("x".repeat(100)).join("d");
    std::fs::create_dir_all(&far).expect("far");
    let (listener, at, file) = Listener::new(&far).expect("a port");
    assert!(matches!(listener, Listener::Tcp(_)) && at.starts_with("tcp:") && file.is_none(), "{at}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ssh_that_does_not_mark_its_host_s_words_has_them_all_shown_as_the_host_s() {
    let mut s = Side::new();
    let old = s.h.dir.path().join("old-ssh");
    let ours = crate::remote::quote(&s.h.ssh.program.display().to_string());
    write_program(
        &old,
        &format!("#!/bin/sh\nFAKE_SSH_VERSION=OpenSSH_8.4p1; export FAKE_SSH_VERSION\nexec {ours} \"$@\"\n"),
    );
    let (to_ui, rx) = broadcast::channel(64);
    let t = Target::parse("dev@box").expect("t");
    let data = s.asker.data.clone();
    s.asker = Arc::new(Asker::new(Ssh { program: old }, t, data, "/bin/true".into(), to_ui, s.asks.clone()));
    s.rx = rx;
    let run = s.asker.begin(true).expect("run");
    let (v, _) = s.told(&run, ASKED, "words", true).await;
    assert_eq!((&v["kind"], &v["keep"], &v["title"]), (&json!("host"), &json!(false), &json!("dev@box asks")));
    run.signed_in();
    drop(run);
    let run = s.asker.begin(false).expect("run");
    assert_eq!(s.ask(&run, ASKED).await.expect("asked"), None);
}
