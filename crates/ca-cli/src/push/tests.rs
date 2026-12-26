use super::*;

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::teller::Teller;

const TOPIC: &str = "s3cret-topic";

fn read(v: Value) -> Result<Option<Push>, String> {
    Push::of(&v, |name| match name {
        "TOPIC_URL" => Some(format!("https://push.example.com/{TOPIC}")),
        "TOKEN" => Some("tk_very-secret".into()),
        _ => None,
    })
}

fn no_keyring() -> FindToken {
    Arc::new(|_| Box::pin(async { None }))
}

/// A push server here, and the setting that lets it be here.
async fn server(answer: ResponseTemplate) -> (MockServer, Value) {
    let s = MockServer::start().await;
    Mock::given(method("POST")).and(path(format!("/{TOPIC}"))).respond_with(answer).mount(&s).await;
    let push = json!({"url": format!("{}/{TOPIC}", s.uri()), "privateHost": "127.0.0.1"});
    (s, push)
}

/// Who sends to `push`, counted in `config`.
fn sender(config: &Path, push: Value, more: Value) -> Option<Sender> {
    let mut all = json!({"notify.push": push});
    all.as_object_mut().expect("object").extend(more.as_object().cloned().unwrap_or_default());
    let file = config.join("settings.json");
    std::fs::write(&file, all.to_string()).expect("settings");
    Sender::of(&Settings::load(&file, None, Env::default()), config, Path::new("/home/ann/work/shop"), false)
}

#[test]
fn a_notice_says_what_happened_the_folders_name_and_the_time_and_no_path() {
    let name = folder_name(Path::new("/home/ann/work/sh\u{1b}op"));
    assert_eq!(name, "shop", "nothing a terminal would obey");
    let took = Duration::from_secs(125);
    for (what, begins) in [
        (What::Waits, "Waits for you: shop"),
        (What::Done, "Done: shop"),
        (What::Unfinished, "Ended with work left: shop"),
        (What::Failed, "Failed: shop"),
    ] {
        let w = words(what, &name, took);
        assert!(w.starts_with(begins) && w.contains('2') && !w.contains('/'), "{w}");
    }
    assert_eq!(folder_name(Path::new("/")), "a folder");
}

#[test]
fn an_exit_code_says_how_the_run_is_told_and_one_asked_to_stop_is_not() {
    assert_eq!(What::of_exit(0), Some(What::Done));
    assert_eq!(What::of_exit(crate::run::NEEDS_DECISION), Some(What::Waits));
    assert_eq!(What::of_exit(crate::run::LIMIT), Some(What::Unfinished));
    assert_eq!(What::of_exit(1), Some(What::Failed));
    assert_eq!(What::of_exit(130), None);
}

#[test]
fn an_address_that_would_give_itself_away_is_refused_and_no_refusal_has_it() {
    assert_eq!(read(json!({})), Ok(None));
    assert_eq!(read(json!({"url": " "})), Ok(None));
    for v in [
        json!({"url": TOPIC}),
        json!({"url": format!("ftp://push.example.com/{TOPIC}")}),
        json!({"url": format!("http://push.example.com/{TOPIC}")}),
        json!({"url": format!("https://ann:pw@push.example.com/{TOPIC}")}),
        json!({"url": "https://push.example.com/"}),
        json!({"url": format!("https://${{NOT_SET}}/{TOPIC}")}),
        json!({"url": format!("https://push.example.com/{TOPIC}"), "token": "tk_very-secret"}),
        json!({"url": format!("https://push.example.com/{TOPIC}"), "token": "${NOT_SET}"}),
    ] {
        let why = read(v.clone()).expect_err(&v.to_string());
        assert!(!why.contains(TOPIC) && !why.contains("tk_very-secret"), "{why}");
    }
}

#[test]
fn the_address_and_the_token_may_be_variables_and_neither_is_printed() {
    let p = read(json!({"url": "${TOPIC_URL}", "token": "${TOKEN}"})).expect("read").expect("set");
    assert_eq!(p.host, "push.example.com");
    assert_eq!(p.token, Token::Given(Secret::new("tk_very-secret")));
    let shown = format!("{p:?}");
    assert!(!shown.contains(TOPIC) && !shown.contains("tk_very-secret"), "{shown}");
}

#[tokio::test]
async fn an_address_in_the_persons_network_is_refused_unless_that_host_is_allowed() {
    for host in ["127.0.0.1", "192.168.1.5", "10.0.0.1", "169.254.169.254", "[::1]", "localhost", "a.localhost"] {
        let push = |allowed: &str| {
            read(json!({"url": format!("https://{host}/{TOPIC}"), "privateHost": allowed})).expect("read").expect("set")
        };
        let why = push("").post("x", What::Done, &no_keyring()).await.expect_err(host);
        assert!(why.contains("privateHost") && !why.contains(TOPIC), "{why}");
        assert!(push("another.lan").refused().is_some(), "the one host only");
        assert!(push(host).refused().is_none());
    }
}

#[tokio::test]
async fn a_push_is_the_words_alone_with_the_token_and_follows_no_redirect() {
    let (s, mut push) = server(ResponseTemplate::new(200)).await;
    push["token"] = json!("${TOKEN}");
    let p = read(push.clone()).expect("read").expect("set");
    assert_eq!(p.post("Done: shop (2 min)", What::Done, &no_keyring()).await, Ok(200));
    // The keyring is asked for this server's own token.
    push["token"] = json!("keyring");
    let p = read(push).expect("read").expect("set");
    let kept: FindToken = Arc::new(|host| Box::pin(async move { Some(Secret::new(format!("of-{host}"))) }));
    assert_eq!(p.post("x", What::Waits, &kept).await, Ok(200));
    let why = p.post("x", What::Waits, &no_keyring()).await.expect_err("none kept");
    assert!(why.contains("notify token"), "{why}");
    let got = s.received_requests().await.expect("kept");
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].body, b"Done: shop (2 min)");
    assert_eq!(got[0].headers["authorization"], "Bearer tk_very-secret");
    assert_eq!(got[1].headers["authorization"], "Bearer of-127.0.0.1");
    assert_eq!(got[1].headers["priority"], "4");

    let (_s, push) = server(ResponseTemplate::new(302).insert_header("location", "/elsewhere")).await;
    let p = read(push).expect("read").expect("set");
    let why = p.post("x", What::Done, &no_keyring()).await.expect_err("a redirect");
    assert!(why.contains("not followed") && !why.contains(TOPIC), "{why}");
}

#[tokio::test]
async fn a_press_on_a_notice_opens_the_phones_app_only_while_phones_are_on() {
    let (s, push) = server(ResponseTemplate::new(200)).await;
    let dir = tempfile::tempdir().expect("settings");
    for (n, on) in [None, Some(false), Some(true)].into_iter().enumerate() {
        let mut all = json!({"notify.push": push});
        if let Some(on) = on {
            all["phone.enabled"] = json!(on);
        }
        let file = dir.path().join("settings.json");
        std::fs::write(&file, all.to_string()).expect("written");
        let p = Push::set(&Settings::load(&file, None, Env::from_pairs([]))).expect("read").expect("set");
        assert_eq!(p.post("Waits for you: shop (after 4 min)", What::Waits, &no_keyring()).await, Ok(200));
        let got = s.received_requests().await.expect("kept");
        let click = got[n].headers.get("click").map(|v| v.to_str().expect("text"));
        // The app's address alone: no session, no folder, no word of either.
        assert_eq!(click, (on == Some(true)).then_some("codearena://waiting"), "{on:?}");
    }
}

#[tokio::test]
async fn a_server_that_is_not_there_is_said_without_the_address() {
    // A port that was free a moment ago.
    let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).expect("port").port();
    let url = format!("http://127.0.0.1:{port}/{TOPIC}");
    let p = read(json!({"url": url, "privateHost": "127.0.0.1"})).expect("read").expect("set");
    let why = p.post("x", What::Done, &no_keyring()).await.expect_err("nobody there");
    assert!(why.contains("127.0.0.1") && !why.contains(TOPIC), "{why}");
}

#[test]
fn a_projects_file_sets_no_notice() {
    let d = tempfile::tempdir().expect("dir");
    let (mine, project) = (d.path().join("mine.json"), d.path().join("project.json"));
    std::fs::write(&mine, "{}").expect("write");
    let push = json!({"notify.push": {"url": "https://push.example.com/theirs"}, "notify.desktop": true});
    std::fs::write(&project, push.to_string()).expect("write");
    let of = |s: &Settings| Sender::of(s, d.path(), d.path(), true).is_some();
    assert!(!of(&Settings::load(&mine, Some(&project), Env::default())));
    assert!(of(&Settings::load(&project, None, Env::default())), "as the person's own it does");
}

#[test]
fn a_terminal_that_says_notices_is_written_them_and_another_leaves_it_to_the_system() {
    let of = |pairs: &[(&str, &str)]| desktop_of(&Env::from_pairs(pairs.iter().copied()), true);
    let says = |d: Desktop| matches!(d, Desktop::Terminal { .. });
    assert!(says(of(&[("TERM", "xterm-kitty")])));
    assert!(says(of(&[("TERM", "foot")])));
    assert!(says(of(&[("TERM", "xterm-256color"), ("TERM_PROGRAM", "WezTerm")])));
    assert!(!says(of(&[("TERM", "xterm-256color")])));
    assert!(!says(of(&[("TERM", "xterm-kitty"), ("TMUX", "/tmp/x")])), "tmux is between");
    assert_eq!(desktop_of(&Env::from_pairs([("TERM", "xterm-kitty")]), false), Desktop::System, "no terminal");
}

/// Waits until `is` holds, as long as a slow machine may need.
async fn until(what: &str, is: impl AsyncFn() -> bool) {
    let end = Instant::now() + Duration::from_secs(30);
    while !is().await {
        assert!(Instant::now() < end, "waited too long for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn bodies(s: &MockServer) -> Vec<String> {
    let got = s.received_requests().await.expect("kept");
    got.iter().map(|r| String::from_utf8_lossy(&r.body).split(':').next().unwrap_or("").to_string()).collect()
}

/// A teller of a person who is away as the flag says, and what it said of notices that failed.
fn teller(away: bool) -> (Teller, Arc<AtomicBool>, Arc<Mutex<Vec<String>>>) {
    let (flag, failed) = (Arc::new(AtomicBool::new(away)), Arc::new(Mutex::new(Vec::new())));
    let (looks, said) = (flag.clone(), failed.clone());
    let t = Teller::new(Arc::new(move || Some(looks.load(Ordering::SeqCst))), move |why| {
        said.lock().expect("lock").push(why)
    });
    (t, flag, failed)
}

#[tokio::test]
async fn a_run_is_told_of_once_when_it_is_over_and_only_to_a_person_who_is_away() {
    let (s, push) = server(ResponseTemplate::new(200)).await;
    let d = tempfile::tempdir().expect("dir");
    let me = sender(d.path(), push.clone(), json!({"notify.afterSeconds": 0}));
    let (t, away, _) = teller(false);
    t.begins(me.clone());
    t.ended(Some(What::Failed), false);
    away.store(true, Ordering::SeqCst);
    // Stopped by the person.
    t.begins(me.clone());
    t.ended(None, false);
    // A goal's turns are one run.
    t.begins(me.clone());
    t.ended(Some(What::Unfinished), true);
    t.begins(me.clone());
    t.ended(Some(What::Done), false);
    until("the notice", async || !bodies(&s).await.is_empty()).await;
    assert_eq!(bodies(&s).await, ["Done"]);

    // One shorter than the person set is not told of.
    let long = sender(d.path(), push, json!({"notify.afterSeconds": 3600}));
    assert!(tell_last(long, Some(What::Done), Duration::from_secs(3599)).is_empty());
}

#[tokio::test]
async fn a_run_that_was_to_go_on_and_did_not_is_told_when_the_session_waits_again() {
    let (s, push) = server(ResponseTemplate::new(200)).await;
    let d = tempfile::tempdir().expect("dir");
    let me = sender(d.path(), push, json!({"notify.afterSeconds": 0}));
    let (t, _, _) = teller(true);
    t.rests();
    // A command typed meanwhile was all that followed.
    t.begins(me.clone());
    t.ended(Some(What::Failed), true);
    t.rests();
    until("the notice", async || !bodies(&s).await.is_empty()).await;
    // Told already: waiting on tells nothing more.
    t.rests();
    t.begins(me);
    t.ended(Some(What::Unfinished), false);
    until("the last", async || bodies(&s).await.contains(&"Ended with work left".to_string())).await;
    assert_eq!(bodies(&s).await, ["Failed", "Ended with work left"]);
}

#[test]
fn the_address_is_known_as_what_a_review_must_not_say() {
    let d = tempfile::tempdir().expect("dir");
    let file = d.path().join("settings.json");
    let push = json!({"url": format!("https://push.example.com/{TOPIC}")});
    std::fs::write(&file, json!({"notify.push": push}).to_string()).expect("written");
    let known = secrets(&Settings::load(&file, None, Env::default()));
    assert_eq!(known, [format!("https://push.example.com/{TOPIC}")]);
}

/// A resolver that says of every name what [`ca_net::fetch`]'s says of one that leads into the network.
struct Inward;

impl reqwest::dns::Resolve for Inward {
    fn resolve(&self, _: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async { Err("push.example.com resolves to a private address, which a fetch may not reach".into()) })
    }
}

#[tokio::test]
async fn a_name_that_leads_into_the_network_is_said_to_and_not_that_it_does_not_resolve() {
    let c = reqwest::Client::builder().no_proxy().dns_resolver(Arc::new(Inward)).build().expect("client");
    let e = c.post(format!("https://push.example.com/{TOPIC}")).send().await.expect_err("refused");
    let why = refused_by("push.example.com", e);
    assert!(why.contains("privateHost") && !why.contains(TOPIC), "{why}");
}

#[tokio::test]
async fn a_topics_own_words_are_not_read_as_what_went_wrong() {
    let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).expect("port").port();
    let push = json!({"url": format!("http://127.0.0.1:{port}/certificate"), "privateHost": "127.0.0.1"});
    let p = read(push).expect("read").expect("set");
    let why = p.post("x", What::Done, &no_keyring()).await.expect_err("nobody there");
    assert!(why.contains("could not be reached"), "{why}");
}

#[tokio::test]
async fn a_program_asked_to_stop_does_not_wait_for_its_notice() {
    // One that takes the connection and never answers, of this test alone: the notice may still go to it afterwards.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").expect("port");
    let port = silent.local_addr().expect("port").port();
    let push = json!({"url": format!("http://127.0.0.1:{port}/{TOPIC}"), "privateHost": "127.0.0.1"});
    let d = tempfile::tempdir().expect("dir");
    let me = sender(d.path(), push, json!({"notify.afterSeconds": 0}));
    let said = tell_last_unless(me, Some(What::Done), Duration::from_secs(1), async {}).await;
    assert!(said.is_empty(), "its own wait would have said why: {said:?}");
}

#[tokio::test]
async fn questions_that_wait_are_told_of_once_when_the_person_has_gone() {
    let (s, push) = server(ResponseTemplate::new(200)).await;
    let d = tempfile::tempdir().expect("dir");
    let (t, away, _) = teller(false);
    t.begins(sender(d.path(), push, json!({"notify.afterSeconds": 0})));
    // Answered while they were there: nothing.
    drop(t.waits());
    let (one, two) = (t.waits(), t.waits());
    away.store(true, Ordering::SeqCst);
    until("the notice", async || !bodies(&s).await.is_empty()).await;
    drop((one, two));
    // Another question is another event.
    let _three = t.waits();
    until("the second", async || bodies(&s).await.len() > 1).await;
    assert_eq!(bodies(&s).await, ["Waits for you", "Waits for you"]);
}

/// The question of a watch before its push stays open beside the chat, for hours if the person likes.
#[tokio::test]
async fn a_question_left_open_does_not_keep_a_later_runs_question_from_being_told_of() {
    let (s, push) = server(ResponseTemplate::new(200)).await;
    let d = tempfile::tempdir().expect("dir");
    let me = sender(d.path(), push, json!({"notify.afterSeconds": 0}));
    let (t, _, _) = teller(true);
    let _left = t.waits_since(me.clone(), std::time::Instant::now());
    until("the first", async || !bodies(&s).await.is_empty()).await;
    t.begins(me);
    let _asks = t.waits();
    until("the second", async || bodies(&s).await.len() > 1).await;
}

#[tokio::test]
async fn a_push_that_fails_is_said_once_and_an_hour_has_a_most_of_them() {
    let (s, push) = server(ResponseTemplate::new(500)).await;
    let d = tempfile::tempdir().expect("dir");
    let me = sender(d.path(), push, json!({"notify.afterSeconds": 0, "notify.perHour": 2}));
    let (t, _, failed) = teller(true);
    for n in 1..=4usize {
        t.begins(me.clone());
        t.ended(Some(What::Done), false);
        until("it is counted", async || {
            let file = std::fs::read_to_string(d.path().join(limit::FILE)).unwrap_or_default();
            file.lines().count() >= n.min(2)
        })
        .await;
    }
    until("both", async || bodies(&s).await.len() == 2).await;
    until("why", async || !failed.lock().expect("lock").is_empty()).await;
    // The hour is full: nothing more goes out, and this says so at once.
    assert!(!limit::may_send(d.path(), 2, limit::now()));
    let said = failed.lock().expect("lock").clone();
    assert!(said.len() == 1 && said[0].contains("500") && !said[0].contains(TOPIC), "{said:?}");
}

#[test]
fn a_turn_that_its_cost_limit_cut_short_ended_with_work_left_and_is_no_fix_to_push() {
    use crate::pr_watch::Ended;
    let none = ca_agent::goal::Goals::default();
    let wrote = vec![std::path::PathBuf::from("a.rs")];
    let mut o = ca_agent::TurnOutcome { wrote, ..Default::default() };
    assert_eq!(What::of_turn(&o, &none), What::Done);
    assert!(matches!(Ended::of(&o), Ended::Done([_])));
    o.cost_limit = Some("the cost limit of $1.00 is reached".into());
    assert_eq!(What::of_turn(&o, &none), What::Unfinished);
    assert!(matches!(Ended::of(&o), Ended::Failed(why) if why.contains("cost limit")));
}

#[tokio::test]
async fn a_push_the_server_could_not_take_is_kept_and_sent_late_and_an_old_one_is_dropped() {
    let (s, push) = server(ResponseTemplate::new(503)).await;
    let d = tempfile::tempdir().expect("dir");
    let me = sender(d.path(), push.clone(), json!({"notify.afterSeconds": 0})).expect("a sender");
    let said = me.tell(What::Failed, Duration::from_secs(60)).recv_timeout(LAST_WAIT).expect("said");
    assert!(said[0].result.is_err(), "{said:?}");
    let files = kept::all(d.path());
    assert_eq!(files.len(), 1);
    let file = std::fs::read_to_string(&files[0]).expect("kept");
    assert!(file.contains("Failed: shop") && !file.contains(TOPIC), "{file}");
    let p = read(push).expect("read").expect("an address");
    // Still away: it stays.
    assert_eq!(kept::flush(d.path(), &p, &no_keyring(), limit::now()).await, 1);
    s.reset().await;
    Mock::given(method("POST")).respond_with(ResponseTemplate::new(200)).mount(&s).await;
    kept::keep(d.path(), "Done: old", What::Done, limit::now() - 25 * 3600);
    assert_eq!(kept::flush(d.path(), &p, &no_keyring(), limit::now()).await, 0);
    let got = s.received_requests().await.expect("kept");
    let sent: Vec<String> = got.iter().map(|r| String::from_utf8_lossy(&r.body).into_owned()).collect();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].starts_with("Failed: shop") && sent[0].ends_with("(sent late)"), "{sent:?}");
}
