use super::*;
use crate::remote_face::{PROTOCOL, check, hello};

/// A host at the other end of a window's line: what the window opens, this machine serves. The window's face is told as
/// it is on a link of its own.
pub fn a_host_of(way: &Here) -> Arc<Channels> {
    let theirs = json!({"way": true, "own_login": false});
    way.hello(&theirs);
    let host = Channels::new(End::Host);
    let (mut to_host, mut to_window) = (way.begin(&theirs), host.begin());
    let (at, inner, h) = (to_window.link(), way.0.clone(), host.clone());
    tokio::spawn(async move {
        loop {
            let l = to_host.next().await;
            if let Heard::Opened(what, ch) = h.heard(at, &l).expect("the window keeps the rules") {
                if what["file"].is_string() {
                    tokio::spawn(async move { file::serve(&what, ch).await });
                } else {
                    tokio::spawn(async move { ports::serve(&what["port"], ch).await });
                }
            }
        }
    });
    tokio::spawn(async move {
        loop {
            let l = to_window.next().await;
            Here(inner.clone()).heard(&l).expect("the host keeps the rules");
        }
    });
    host
}

#[test]
fn a_hello_with_and_without_the_new_fields_is_taken_by_both_sides() {
    let version = ca_core::VERSION;
    let window = json!({"holds": true, "way": true, "door": {"tools": false}, "project": "p", "ca": "PEM"});
    let host = json!({"home": "/home/sara", "holds": true, "way": true, "own_login": true});
    for (said, more) in [("window", window), ("host", host)] {
        for more in [more, json!({})] {
            let v = hello(PROTOCOL, version, more);
            assert_eq!(check(&v, PROTOCOL, version, "host", said), Ok(()), "{v}");
            assert_eq!(crate::remote_face::Client::Window.check(&v), Ok(()), "{v}");
        }
    }
    // A window and a host of 2.13 say 2, and so does the editor's extension: the number is not to change for `way`.
    assert_eq!(PROTOCOL, 2);
}

const KEY: &str = "sk-this-computer-s-own";

fn target() -> Target {
    Target::parse("dev@box").expect("a host")
}

/// This computer's sign-in: Arena, with a certificate file and two providers where `whole`.
fn signed_in(dir: &Path, whole: bool) -> Own {
    let mut c = Connection {
        url: Some("https://arena.example".into()),
        api_key: Some(Secret::new(KEY)),
        ..Connection::default()
    };
    if whole {
        let ca = dir.join("company.pem");
        std::fs::write(&ca, "-----BEGIN CERTIFICATE-----\nMADE-UP\n-----END CERTIFICATE-----\n").expect("ca");
        c.ca = Some(ca);
        for (name, url) in
            [("gpu", "http://gpu.inside:8000"), ("quick", "https://dashscope.aliyuncs.com/compatible-mode")]
        {
            let entry = ca_settings::connection::ProviderEntry {
                url: Some(url.into()),
                api_key: Some(Secret::new("sk-a-provider-s")),
                models: vec!["qwen".into()],
                context: Some(32_000),
                ..Default::default()
            };
            c.providers.insert(name.into(), entry);
        }
    }
    let arena = Some(("https://arena.example".to_string(), KEY.to_string(), None));
    with(Own { arena, project: Some("p-1".into()), ..Own::default() }, c)
}

fn with(own: Own, connection: Connection) -> Own {
    let signed = Signed { connection, data: None, client: OnceLock::new() };
    Own { read: Arc::new(Mutex::new(Some((None, Arc::new(signed))))), ..own }
}

fn here(own: Own, data: &Path) -> (Here, broadcast::Receiver<String>) {
    let (to_ui, rx) = broadcast::channel(256);
    (Here::new(own, target(), data.to_path_buf(), to_ui), rx)
}

fn theirs(own_login: bool) -> Value {
    json!({"way": true, "own_login": own_login})
}

async fn told(rx: &mut broadcast::Receiver<String>, is: impl Fn(&Value) -> bool) -> Value {
    loop {
        let l = tokio::time::timeout(Duration::from_secs(20), rx.recv()).await.expect("in time").expect("open");
        let v: Value = serde_json::from_str(&l).expect("json");
        if is(&v) {
            return v;
        }
    }
}

#[test]
fn the_choice_goes_before_send_key_that_before_the_host_s_login_and_that_before_this_computer() {
    use Choice::*;
    for (named, own_login, used) in [(false, false, Here), (false, true, Own), (true, false, Lend), (true, true, Lend)]
    {
        assert_eq!(Choice::used(Option::None, named, own_login), used);
        for chosen in [Here, HereTools, Lend, Own, None] {
            assert_eq!(Choice::used(Some(chosen), named, own_login), chosen, "a choice is kept to");
            assert_eq!(Choice::parse(chosen.word()), Some(chosen));
        }
    }
    let may = [Here, HereTools, Lend, Own, None].map(Choice::may);
    assert_eq!(may, [May::Models, May::Tools, May::Nothing, May::Nothing, May::Nothing]);
    assert_eq!(Choice::parse("everything"), Option::None);
}

#[test]
fn the_hello_names_what_may_be_asked_and_never_a_key_or_a_provider_s_address() {
    let d = tempfile::tempdir().expect("temp");
    let (h, _rx) = here(signed_in(d.path(), true), d.path());
    let v = h.hello(&theirs(false));
    assert_eq!((&v["way"], &v["project"], &v["door"]["tools"]), (&json!(true), &json!("p-1"), &json!(false)));
    let a = &v["door"]["arena"];
    assert_eq!(a["url"], "https://arena.example");
    assert_eq!(a["gateway"], "https://gateway.arena.example");
    assert_eq!(a["mcp"], "https://arena.example/mcp");
    let quick = json!({"name": "quick", "kind": "openai", "models": ["qwen"], "context": 32_000, "usageOption": true,
                       "cache": "dashscope", "thinking": "none"});
    assert_eq!(v["door"]["providers"][1], quick, "what it is told by its address goes along as a word");
    let text = v.to_string();
    for not in [KEY, "sk-a-provider-s", "MADE-UP", "gpu.inside", "aliyuncs", "company.pem"] {
        assert!(!text.contains(not), "{not} is in {text}");
    }
    // A host of another build says nothing of a way: it hears nothing of it.
    assert_eq!(h.hello(&json!({})), json!({}));
}

#[test]
fn a_person_who_keeps_no_chats_in_arena_has_none_of_a_host_s_there_either() {
    let d = tempfile::tempdir().expect("temp");
    let choose = |word: &str| known::change(d.path(), "dev@box", |k| k.model = Some(word.into())).expect("kept");
    let own = Own { chats_off: true, ..signed_in(d.path(), true) };
    for word in ["here", "here_tools", "lend"] {
        choose(word);
        assert_eq!(here(own.clone(), d.path()).0.hello(&theirs(true))["chats"], false, "{word}");
    }
    // The host's own login is the host's to say; and one who keeps them says nothing.
    choose("own");
    assert_eq!(here(own, d.path()).0.hello(&theirs(true)), json!({"way": true}));
    choose("here");
    assert!(here(signed_in(d.path(), true), d.path()).0.hello(&theirs(false))["chats"].is_null());
}

#[test]
fn each_choice_says_its_own_and_what_is_not_there_is_not_said() {
    let d = tempfile::tempdir().expect("temp");
    let choose = |word: &str| known::change(d.path(), "dev@box", |k| k.model = Some(word.into())).expect("kept");
    let says = |own: &Own, login: bool| {
        let (h, _rx) = here(own.clone(), d.path());
        let v = h.hello(&theirs(login));
        let uses = h.0.lock().uses.map(Choice::word);
        (v, uses)
    };
    let own = signed_in(d.path(), true);
    // The host's own login is used where nobody chose, and nothing of ours is said to it.
    assert_eq!(says(&own, true), (json!({"way": true}), Some("own")));
    choose("lend");
    let (v, uses) = says(&own, true);
    assert_eq!((uses, &v["arena"]["key"], &v["project"]), (Some("lend"), &json!(KEY), &json!("p-1")));
    assert!(v["ca"].as_str().is_some_and(|c| c.contains("MADE-UP")) && v["door"].is_null(), "{v}");
    choose("here_tools");
    assert_eq!(says(&own, true).0["door"]["tools"], true);
    choose("own");
    assert_eq!(says(&own, false), (json!({"way": true}), Some("own")));
    choose("none");
    let (v, uses) = says(&own, true);
    assert_eq!((uses, &v["door"]), (Some("none"), &json!({})), "it is not to ask with its own either");
    // Nothing to lend, and nothing to ask.
    let nobody = with(Own::default(), Connection::default());
    choose("lend");
    assert_eq!(says(&nobody, false), (json!({"way": true}), Some("none")));
    assert_eq!(says(&nobody, true), (json!({"way": true}), Some("own")));
    // A file with a private key in it is not lent, whatever its name.
    let ca = d.path().join("company.pem");
    std::fs::write(&ca, "-----BEGIN PRIVATE KEY-----\nMADE-UP\n").expect("ca");
    assert!(says(&own, false).0["ca"].is_null());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_may_open_nothing_but_a_question_and_only_while_it_is_let() {
    let d = tempfile::tempdir().expect("temp");
    std::fs::write(d.path().join("secret"), "PRIVATE").expect("file");
    let (h, _rx) = here(signed_in(d.path(), false), d.path());
    let host = a_host_of(&h);
    let file = d.path().join("secret").display().to_string();
    for what in [
        json!({"file": file, "most": 1000}),
        json!({"port": 22}),
        json!({"arena": "gateway"}),
        json!({"arena": null, "file": file}),
        json!({}),
        json!([]),
    ] {
        let mut ch = host.open(&what).expect("open");
        let got = tokio::time::timeout(Duration::from_secs(20), ch.rx.next()).await.expect("in time");
        assert!(matches!(&got, channels::Got::Error(w) if w.contains("no such thing")), "{what}: {got:?}");
    }
    let ask = json!({"arena": {"to": "arena", "method": "GET", "path": "/api/auth/me", "headers": []}});
    let mut ch = host.open(&ask).expect("open");
    let channels::Got::Head(head) = ch.rx.next().await else { panic!("answered") };
    assert_eq!(head["status"], 403);
    h.gone();
    assert!(!h.carries());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_choice_in_a_session_that_is_on_is_said_to_the_host_and_kept() {
    let d = tempfile::tempdir().expect("temp");
    let (h, mut rx) = here(signed_in(d.path(), true), d.path());
    h.hello(&theirs(false));
    let mut to_host = h.begin(&theirs(false));
    let first = told(&mut rx, |v| v["type"] == "remote_model").await;
    let state = json!({"type": "remote_model", "host": "dev@box", "choice": null, "uses": "here", "own_login": false,
                       "asked": 0});
    assert_eq!(first, state);
    for (word, field, may) in [("here_tools", "door", May::Tools), ("lend", "arena", May::Nothing)] {
        h.choose(Some(word));
        let line = tokio::time::timeout(Duration::from_secs(20), to_host.next()).await.expect("said");
        // The host looks at a line's start alone.
        assert!(crate::remote_face::begins_as(&line, "way"), "{}", &line[..40]);
        let v: Value = serde_json::from_str(&line).expect("json");
        assert!(v["ch"] == 0 && v["hello"][field].is_object(), "{word}");
        let said = told(&mut rx, |v| v["type"] == "remote_model" && v["choice"] == word).await;
        assert_eq!(said["uses"], word);
        assert!(!said.to_string().contains(KEY));
        assert_eq!(known::of(d.path(), "dev@box").model.as_deref(), Some(word));
        assert_eq!(h.0.exit.may(), may);
    }
    // Asked how it is, and a word nobody knows: said, and nothing changed.
    h.choose(None);
    h.choose(Some("all"));
    for _ in 0..2 {
        assert_eq!(told(&mut rx, |v| v["type"] == "remote_model").await["choice"], "lend");
    }
    // The key is in no file of this computer's that is about the host.
    let kept = std::fs::read_to_string(d.path().join("remote-known.json")).expect("kept");
    assert!(!kept.contains(KEY) && !kept.contains("arena.example"), "{kept}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_on_the_host_is_used_from_then_on_and_a_sign_out_there_asks_nobody() {
    let d = tempfile::tempdir().expect("temp");
    let (h, mut rx) = here(signed_in(d.path(), false), d.path());
    h.hello(&theirs(false));
    let _to_host = h.begin(&theirs(false));
    assert_eq!(h.0.exit.may(), May::Models);
    // Signed out there, with no login of its own: nothing is asked through this computer, and nothing is kept.
    h.heard(r#"{"type":"way","ch":0,"login":false}"#).expect("a word");
    let v = told(&mut rx, |v| v["uses"] == "none").await;
    assert_eq!((h.0.exit.may(), &v["choice"]), (May::Nothing, &Value::Null));
    assert_eq!(known::of(d.path(), "dev@box").model, None);
    h.heard(r#"{"type":"way","ch":0,"login":true}"#).expect("a word");
    let v = told(&mut rx, |v| v["uses"] == "own").await;
    assert_eq!((&v["choice"], &v["own_login"]), (&json!("own"), &json!(true)));
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while known::of(d.path(), "dev@box").model.as_deref() != Some("own") {
        assert!(std::time::Instant::now() < end, "never kept");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // A link of a host that carries nothing more than the session.
    h.hello(&json!({}));
    let _ = h.begin(&json!({}));
    assert!(!h.carries() && h.heard(r#"{"type":"way","ch":2,"open":{"arena":{}}}"#).is_err());
}

#[test]
fn a_certificate_lent_is_kept_once_in_a_file_of_its_owner_s() {
    let d = tempfile::tempdir().expect("temp");
    let one = there::certificate(d.path(), "PEM one").expect("kept");
    assert_eq!(there::certificate(d.path(), "PEM one").expect("kept"), one);
    let two = there::certificate(d.path(), "PEM two").expect("kept");
    assert_ne!(one, two);
    assert_eq!(std::fs::read_to_string(&two).expect("read"), "PEM two");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(&one).expect("there").permissions().mode() & 0o777, 0o600);
    }
}
