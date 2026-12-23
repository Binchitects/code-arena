//! Signing in to a fake MCP server through a fake authorization server, both on loopback, with a keyring in memory
//! and a browser that is a task: no network, no keyring of the system, no program started.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::json;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use super::*;
use crate::servers::{Server, Spec, State as Stands};

/// A keyring in memory, whose entries hold `most` characters.
struct Memory {
    held: Mutex<BTreeMap<String, String>>,
    most: usize,
    /// It takes nothing (locked, or full).
    shut: std::sync::atomic::AtomicBool,
    /// It shows nothing (locked).
    mute: std::sync::atomic::AtomicBool,
    /// The entries it takes before it is shut.
    left: AtomicUsize,
}

impl Memory {
    fn new(most: usize) -> Arc<Memory> {
        Arc::new(Memory {
            held: Mutex::default(),
            most,
            shut: Default::default(),
            mute: Default::default(),
            left: AtomicUsize::new(usize::MAX),
        })
    }

    fn count(&self) -> usize {
        self.held.lock().expect("held").len()
    }
}

#[async_trait::async_trait]
impl Vault for Memory {
    fn name(&self) -> &str {
        "the test's keyring"
    }
    fn most(&self) -> usize {
        self.most
    }
    async fn read(&self, key: &str) -> Option<String> {
        self.held.lock().expect("held").get(key).filter(|_| !self.mute.load(Ordering::SeqCst)).cloned()
    }
    async fn write(&self, key: &str, _: &str, value: &str) {
        assert!(value.len() <= self.most, "an entry longer than the keyring takes");
        let left = self.left.load(Ordering::SeqCst);
        if left > 0 && !self.shut.load(Ordering::SeqCst) {
            self.left.store(left - 1, Ordering::SeqCst);
            self.held.lock().expect("held").insert(key.into(), value.into());
        }
    }
    async fn remove(&self, key: &str) {
        self.held.lock().expect("held").remove(key);
    }
}

/// What the fakes know and do: one authorization server and the MCP server behind it.
struct World {
    /// The MCP server's address and the authorization server's.
    mcp: String,
    auth: String,
    /// Changes the authorization server's metadata, as a test wants it.
    metadata: Box<dyn Fn(&mut Value) + Send + Sync>,
    /// The PKCE challenge each code was given for.
    codes: Mutex<HashMap<String, String>>,
    /// The tokens the MCP server takes, the last given alone.
    good: Mutex<String>,
    /// The refresh token that is taken, once.
    refresh: Mutex<String>,
    given: AtomicUsize,
    refreshed: AtomicUsize,
    /// How long a token lasts.
    lasts: AtomicUsize,
    /// How the token endpoint answers a refresh, when not as it should.
    refuse: Mutex<Option<ResponseTemplate>>,
    /// The forms and bodies the authorization server was sent, by the path.
    seen: Mutex<Vec<(String, String)>>,
    /// The MCP server's requests that came with no token it takes.
    unsigned: AtomicUsize,
}

impl World {
    fn give(&self) -> Value {
        let n = self.given.fetch_add(1, Ordering::SeqCst);
        let (access, refresh) = (format!("fake-access-{n}"), format!("fake-refresh-{n}"));
        *self.good.lock().expect("good") = access.clone();
        *self.refresh.lock().expect("refresh") = refresh.clone();
        json!({"access_token": access, "refresh_token": refresh, "token_type": "Bearer",
            "expires_in": self.lasts.load(Ordering::SeqCst)})
    }

    fn sent(&self, path: &str) -> Vec<String> {
        self.seen.lock().expect("seen").iter().filter(|(p, _)| p == path).map(|(_, b)| b.clone()).collect()
    }
}

fn form(body: &str) -> HashMap<String, String> {
    url::form_urlencoded::parse(body.as_bytes()).into_owned().collect()
}

struct AuthServer(Arc<World>);

impl Respond for AuthServer {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let w = &self.0;
        let body = String::from_utf8_lossy(&r.body).into_owned();
        let path = r.url.path().to_string();
        w.seen.lock().expect("seen").push((path.clone(), body.clone()));
        let ok = |v: Value| ResponseTemplate::new(200).set_body_json(v);
        let no = |e: &str| {
            ResponseTemplate::new(400).set_body_json(json!({"error": e, "error_description": format!("SAID {body}")}))
        };
        match path.as_str() {
            "/.well-known/oauth-authorization-server" => {
                let mut v = json!({
                    "issuer": w.auth, "authorization_endpoint": format!("{}/authorize", w.auth),
                    "token_endpoint": format!("{}/token", w.auth), "registration_endpoint": format!("{}/register", w.auth),
                    "revocation_endpoint": format!("{}/revoke", w.auth),
                    "code_challenge_methods_supported": ["S256"], "scopes_supported": ["offline_access"],
                    "authorization_response_iss_parameter_supported": true,
                });
                (w.metadata)(&mut v);
                ok(v)
            }
            "/register" => ResponseTemplate::new(201).set_body_json(json!({"client_id": "registered"})),
            "/revoke" => ok(json!({})),
            "/token" => {
                let f = form(&body);
                if f.get("resource") != Some(&w.mcp) {
                    return no("invalid_target");
                }
                if f["grant_type"] == "authorization_code" {
                    let challenge = w.codes.lock().expect("codes").remove(&f["code"]);
                    let made = URL_SAFE_NO_PAD.encode(Sha256::digest(f["code_verifier"].as_bytes()));
                    return if challenge == Some(made) { ok(w.give()) } else { no("invalid_grant") };
                }
                if let Some(r) = w.refuse.lock().expect("refuse").clone() {
                    return r;
                }
                if *w.refresh.lock().expect("refresh") != f["refresh_token"] {
                    return no("invalid_grant");
                }
                w.refreshed.fetch_add(1, Ordering::SeqCst);
                ok(w.give()).set_delay(Duration::from_millis(50))
            }
            _ => ResponseTemplate::new(404),
        }
    }
}

struct McpServer(Arc<World>);

impl Respond for McpServer {
    fn respond(&self, r: &Request) -> ResponseTemplate {
        let w = &self.0;
        if r.url.path() == "/.well-known/oauth-protected-resource/mcp" {
            return ResponseTemplate::new(200).set_body_json(
                json!({"resource": w.mcp, "authorization_servers": [w.auth], "scopes_supported": ["meta"]}),
            );
        }
        let auth = r.headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or_default();
        if auth != format!("Bearer {}", w.good.lock().expect("good")) {
            w.unsigned.fetch_add(1, Ordering::SeqCst);
            let no = ResponseTemplate::new(401)
                .insert_header("www-authenticate", "Bearer error=\"invalid_token\", scope=\"docs:read\"");
            // As some do, it repeats what it was sent.
            return if auth.is_empty() { no } else { no.set_body_string(format!("not good: {auth}")) };
        }
        let b: Value = serde_json::from_slice(&r.body).unwrap_or_default();
        let ok =
            |v: Value| ResponseTemplate::new(200).set_body_json(json!({"jsonrpc": "2.0", "id": b["id"], "result": v}));
        match b["method"].as_str() {
            Some("initialize") => ok(json!({"protocolVersion": "2025-11-25", "capabilities": {}})),
            Some("tools/list") => ok(json!({"tools": [{"name": "look", "annotations": {"readOnlyHint": true}}]})),
            Some("tools/call") if b["params"]["name"] == "more" => ResponseTemplate::new(403)
                .insert_header("www-authenticate", "Bearer error=\"insufficient_scope\", scope=\"docs:write\""),
            Some("tools/call") => ok(json!({"content": [{"type": "text", "text": "found it"}]})),
            _ => ResponseTemplate::new(202),
        }
    }
}

struct Fakes {
    w: Arc<World>,
    _mcp: MockServer,
    _auth: MockServer,
    dir: tempfile::TempDir,
    vault: Arc<Memory>,
}

async fn fakes() -> Fakes {
    fakes_with(|_| {}).await
}

async fn fakes_with(metadata: impl Fn(&mut Value) + Send + Sync + 'static) -> Fakes {
    let (mcp, auth) = (MockServer::start().await, MockServer::start().await);
    let w = Arc::new(World {
        mcp: format!("{}/mcp", mcp.uri()),
        auth: auth.uri(),
        metadata: Box::new(metadata),
        codes: Mutex::default(),
        good: Mutex::new("none".into()),
        refresh: Mutex::default(),
        given: AtomicUsize::new(0),
        refreshed: AtomicUsize::new(0),
        lasts: AtomicUsize::new(3600),
        refuse: Mutex::default(),
        seen: Mutex::default(),
        unsigned: AtomicUsize::new(0),
    });
    Mock::given(wiremock::matchers::any()).respond_with(McpServer(w.clone())).mount(&mcp).await;
    Mock::given(wiremock::matchers::any()).respond_with(AuthServer(w.clone())).mount(&auth).await;
    Fakes { w, _mcp: mcp, _auth: auth, dir: tempfile::tempdir().expect("dir"), vault: Memory::new(200) }
}

impl Fakes {
    /// The server's sign-in as a Code Arena of its own holds it, over the same keyring and folder.
    fn auth(&self) -> Auth {
        self.auth_at(&self.w.mcp, Some(self.vault.clone()), Options::default())
    }

    fn auth_at(&self, url: &str, vault: Option<Arc<dyn Vault>>, options: Options) -> Auth {
        Auth::new("docs", url, &[], options, None, self.dir.path(), Kept::Given(vault)).expect("takes a sign-in")
    }

    /// A browser whose person says yes: it goes to the redirect with a code, `and` changing what it brings.
    fn browser(&self, and: impl Fn(&mut Vec<(String, String)>) + Send + Sync + 'static) -> flow::Open {
        let w = self.w.clone();
        Arc::new(move |page| {
            let q: HashMap<String, String> = Url::parse(page).expect("page").query_pairs().into_owned().collect();
            assert_eq!(q["code_challenge_method"], "S256");
            assert_eq!(q["resource"], w.mcp);
            assert!(q["redirect_uri"].starts_with("http://127.0.0.1:"));
            w.codes.lock().expect("codes").insert("the-code".into(), q["code_challenge"].clone());
            let mut back = vec![
                ("code".to_string(), "the-code".to_string()),
                ("state".to_string(), q["state"].clone()),
                ("iss".to_string(), w.auth.clone()),
            ];
            and(&mut back);
            let to = Url::parse_with_params(&q["redirect_uri"], &back).expect("back");
            tokio::spawn(async move { reqwest::get(to).await });
            true
        })
    }

    fn asked(&self, open: Option<flow::Open>) -> Asked {
        Asked { open, pasted: None, scope: None, wait: Duration::from_secs(60), say: Arc::new(|_| {}) }
    }

    async fn login(&self, a: &Auth) -> Result<Signed, String> {
        a.login(self.asked(Some(self.browser(|_| {})))).await
    }

    fn server(&self, a: &Auth) -> Server {
        let spec = Spec::Http { url: self.w.mcp.clone(), key: None, headers: vec![], live: None, ca: None };
        crate::servers::tests::signed("docs", spec, a.clone())
    }
}

fn token(a: &Option<Secret>) -> Option<&str> {
    a.as_ref().map(Secret::expose)
}

#[tokio::test]
async fn a_sign_in_is_made_kept_and_used_by_the_next_code_arena() {
    let f = fakes().await;
    let a = f.auth();
    assert_eq!(token(&a.token().await), None);
    assert_eq!(f.login(&a).await, Ok(Signed { kept: Some("the test's keyring".into()) }));
    let registered: Value = serde_json::from_str(&f.w.sent("/register")[0]).expect("json");
    assert_eq!(registered["application_type"], "native");
    assert_eq!(registered["token_endpoint_auth_method"], "none");
    assert_eq!(registered["scope"], "docs:read offline_access", "the 401's scopes, not the metadata's");
    let asked = form(&f.w.sent("/token")[0]);
    assert_eq!((asked["client_id"].as_str(), asked["resource"].as_str()), ("registered", f.w.mcp.as_str()));
    // In parts, as the entries of this keyring are short; and nothing of it in the folder.
    assert!(f.vault.count() > 1);
    for file in std::fs::read_dir(f.dir.path()).expect("dir").flatten() {
        let text = std::fs::read_to_string(file.path()).unwrap_or_default();
        assert!(!text.contains("fake-") && !text.contains("http"), "{text}");
    }
    assert_eq!(token(&f.auth().token().await), Some("fake-access-0"));
    // Another address of the same server is another server's.
    let other = f.auth_at(&format!("{}?x=1", f.w.mcp), Some(f.vault.clone()), Options::default());
    assert_eq!(token(&other.token().await), None);

    assert_eq!(f.auth().logout().await, Ok(true));
    assert_eq!(f.vault.count(), 0);
    assert_eq!(form(&f.w.sent("/revoke")[0])["token"], "fake-refresh-0");
    assert_eq!(token(&a.token().await), None, "one that runs sees that the person signed out");
    assert_eq!(f.auth().logout().await, Ok(false));
}

#[tokio::test]
async fn a_client_of_the_settings_comes_before_registering() {
    let f = fakes_with(|m| m["token_endpoint_auth_methods_supported"] = json!(["client_secret_post"])).await;
    let options = Options {
        client_id: Some("mine".into()),
        client_secret: Some(Secret::new("fake-client-secret")),
        scopes: Some("own".into()),
        issuer: Some("https://auth.example.com".into()),
        unset: None,
    };
    // With no issuer nobody says whose the client is: the server's word is not enough to send its secret there.
    let nobodys = f.auth_at(&f.w.mcp, Some(f.vault.clone()), Options { issuer: None, ..options.clone() });
    assert!(f.login(&nobodys).await.is_err_and(|e| e.contains("\"issuer\"") && e.contains(&f.w.auth)));
    // Nor is a sign-in made without what a variable was to give.
    let less = f.auth_at(&f.w.mcp, Some(f.vault.clone()), Options { unset: Some("issuer"), ..options.clone() });
    assert!(f.login(&less).await.is_err_and(|e| e.contains("not set")));
    // The client's secret is for the authorization server it is of, whichever one the server names.
    let moved = f.auth_at(&f.w.mcp, Some(f.vault.clone()), options.clone());
    assert!(f.login(&moved).await.is_err_and(|e| e.contains("issuer")));
    assert!(f.w.sent("/token").is_empty());
    let options = Options { issuer: Some(f.w.auth.clone()), ..options };
    let a = f.auth_at(&f.w.mcp, Some(f.vault.clone()), options);
    assert!(f.login(&a).await.is_ok());
    assert!(f.w.sent("/register").is_empty());
    let asked = form(&f.w.sent("/token")[0]);
    assert_eq!((asked["client_id"].as_str(), asked["client_secret"].as_str()), ("mine", "fake-client-secret"));
}

#[tokio::test]
async fn an_answer_with_another_state_is_passed_over_and_one_of_another_issuer_ends_it() {
    let f = fakes().await;
    let a = f.auth();
    // A stranger's answer comes first: the page says so, and the sign-in goes on to the right one.
    let right = f.browser(|_| {});
    let wrong = f.browser(|q| q[1].1 = "not-the-state".into());
    let both: flow::Open = Arc::new(move |p| wrong(p) && right(p));
    assert!(a.login(f.asked(Some(both))).await.is_ok());

    let f = fakes().await;
    let mixed = f.browser(|q| q[2].1 = "https://evil.test".into());
    let e = f.auth().login(f.asked(Some(mixed))).await.expect_err("refused");
    assert!(e.contains("not from the authorization server"), "{e}");
    let silent = f.browser(|q| q.truncate(2));
    assert!(f.auth().login(f.asked(Some(silent))).await.is_err(), "it says that it names itself");
    assert!(f.w.sent("/token").is_empty(), "the code went nowhere");

    let only_wrong = f.browser(|q| q[1].1 = "not-the-state".into());
    let short = Asked { wait: Duration::from_millis(500), ..f.asked(Some(only_wrong)) };
    assert!(f.auth().login(short).await.is_err_and(|e| e.contains("nobody signed in")));
    assert!(f.w.sent("/token").is_empty() && f.vault.count() == 0);
}

#[tokio::test]
async fn metadata_of_another_issuer_without_pkce_or_of_a_forbidden_address_is_not_used() {
    let cases: [(&str, Value, &str); 5] = [
        ("issuer", json!("https://evil.test"), "says it is another"),
        ("code_challenge_methods_supported", json!(["plain"]), "PKCE"),
        ("token_endpoint", json!("https://169.254.169.254/token"), "link-local"),
        ("authorization_endpoint", json!("javascript:alert(1)"), "authorization_endpoint"),
        ("registration_endpoint", json!("http://auth.example.com/r"), "only https"),
    ];
    for (key, value, said) in cases {
        let f = fakes_with(move |m| m[key] = value.clone()).await;
        let e = f.login(&f.auth()).await.expect_err(key);
        assert!(e.contains(said), "{key}: {e}");
        assert!(f.w.sent("/register").is_empty() && f.w.sent("/token").is_empty());
    }
}

#[tokio::test]
async fn an_address_pasted_ends_the_sign_in_as_the_browser_would() {
    let f = fakes().await;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let w = f.w.clone();
    let said = Arc::new(Mutex::new(Vec::new()));
    let keep = said.clone();
    let asked = Asked {
        pasted: Some(rx),
        say: Arc::new(move |s| {
            keep.lock().expect("said").push(s.to_string());
            let Some(page) = s.lines().find(|l| l.starts_with("http")) else { return };
            let q: HashMap<String, String> = Url::parse(page).expect("page").query_pairs().into_owned().collect();
            w.codes.lock().expect("codes").insert("c".into(), q["code_challenge"].clone());
            let _ = tx.send("http://127.0.0.1:1/callback?code=c&state=wrong".into());
            let _ = tx.send(format!("{}?code=c&state={}&iss={}\r\n", q["redirect_uri"], q["state"], w.auth));
        }),
        ..f.asked(None)
    };
    assert!(f.auth().login(asked).await.is_ok());
    let said = said.lock().expect("said").join("\n");
    assert!(said.contains("not the address this sign-in ends at"), "{said}");
    assert!(!said.contains("fake-"));
}

#[tokio::test]
async fn a_token_about_to_end_is_renewed_once_for_all_who_ask() {
    let f = fakes().await;
    f.w.lasts.store(0, Ordering::SeqCst);
    let (a, b) = (f.auth(), f.auth());
    assert!(f.login(&a).await.is_ok());
    f.w.lasts.store(3600, Ordering::SeqCst);
    // Calls of one Code Arena and of another beside it, at once: the refresh token is good once only.
    let (r1, r2, r3, r4) = tokio::join!(a.token(), a.token(), b.token(), b.token());
    for r in [r1, r2, r3, r4] {
        assert_eq!(token(&r), Some("fake-access-1"));
    }
    assert_eq!(f.w.refreshed.load(Ordering::SeqCst), 1);
    assert_eq!(token(&f.auth().token().await), Some("fake-access-1"), "the new ones are kept");
}

#[tokio::test]
async fn a_renewing_goes_on_when_the_call_that_asked_for_it_is_dropped() {
    let f = fakes().await;
    f.w.lasts.store(0, Ordering::SeqCst);
    let a = f.auth();
    assert!(f.login(&a).await.is_ok());
    f.w.lasts.store(3600, Ordering::SeqCst);
    let dropped = tokio::spawn({
        let a = a.clone();
        async move { a.token().await }
    });
    while f.w.sent("/token").len() < 2 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    dropped.abort();
    assert_eq!(token(&a.token().await), Some("fake-access-1"));
    assert_eq!(f.w.refreshed.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_refused_renewing_says_that_a_sign_in_is_needed_and_one_out_of_reach_does_not() {
    let f = fakes().await;
    let a = f.auth();
    assert!(f.login(&a).await.is_ok());
    let used = a.token().await;
    // Out of reach: the sign-in is kept for later.
    *f.w.refuse.lock().expect("refuse") =
        Some(ResponseTemplate::new(503).set_body_json(json!({"error": "fake-refresh-0"})));
    assert!(matches!(a.refused(used.as_ref(), None).await, Refusal::Later(w) if !w.contains("fake-")));
    assert_eq!(token(&a.token().await), Some("fake-access-0"));
    // Refused: over, here and in the keyring.
    let no = json!({"error": "invalid_grant", "error_description": "fake-refresh-0"});
    *f.w.refuse.lock().expect("refuse") = Some(ResponseTemplate::new(400).set_body_json(no));
    assert_eq!(a.refused(used.as_ref(), None).await, Refusal::NeedsSignIn);
    assert_eq!(token(&a.token().await), None);
    assert_eq!(f.vault.count(), 0);
    let asked = f.w.sent("/token").len();
    assert_eq!(a.refused(None, None).await, Refusal::NeedsSignIn);
    assert_eq!(f.w.sent("/token").len(), asked, "a refused refresh token is not tried again");
}

#[tokio::test]
async fn without_a_keyring_a_sign_in_lasts_as_long_as_the_session_and_is_written_nowhere() {
    let f = fakes().await;
    let shut = f.vault.clone();
    shut.shut.store(true, Ordering::SeqCst);
    for vault in [None, Some(shut as Arc<dyn Vault>)] {
        let a = f.auth_at(&f.w.mcp, vault, Options::default());
        assert_eq!(f.login(&a).await, Ok(Signed { kept: None }));
        let first = a.token().await.expect("signed in");
        let Refusal::Again(next) = a.refused(Some(&first), None).await else { panic!("renewed") };
        assert_ne!(first, next);
        assert_eq!(a.token().await, Some(next));
        for file in std::fs::read_dir(f.dir.path()).expect("dir").flatten() {
            assert!(file.path().extension().is_some_and(|e| e == "lock"), "{}", file.path().display());
        }
        assert_eq!(token(&f.auth().token().await), None);
    }
}

#[tokio::test]
async fn a_session_goes_on_without_a_server_that_needs_a_sign_in_and_takes_it_in_once_signed_in() {
    let f = fakes().await;
    let s = f.server(&f.auth());
    let media = f.dir.path().join("media");
    let servers = Arc::new(vec![s.clone()]);
    let (first, mut later) =
        crate::servers::start(servers.clone(), vec![], Duration::from_secs(30), 0, media, None).await;
    assert!(first.is_empty(), "nothing joined, and nothing was waited for longer than its first try");
    assert_eq!(s.state(), Stands::NeedsSignIn("needs sign-in: run code-arena mcp login docs".into()));
    assert!(crate::servers::describe(&servers)[0].contains("code-arena mcp login docs"));
    assert!(f.w.sent("/register").is_empty(), "nobody asked for a sign-in");

    // The person signs in from another terminal: the server joins by itself.
    assert!(f.login(&f.auth()).await.is_ok());
    let joined = tokio::time::timeout(Duration::from_secs(30), later.recv()).await.expect("in time").expect("joined");
    assert_eq!(joined.tools[0].def().name, "mcp__docs__look");
    let call = async || crate::servers::tests::called(&joined.tools[0], f.dir.path()).await;
    assert_eq!(ca_tools::untrusted::bare(&call().await.text), "found it");

    // A token the server no longer takes is renewed, and the call sent again.
    *f.w.good.lock().expect("good") = "revoked".into();
    assert_eq!(ca_tools::untrusted::bare(&call().await.text), "found it");
    assert_eq!(f.w.refreshed.load(Ordering::SeqCst), 1);

    // It can no longer be renewed: the call says so, and the server is seen to need its person again.
    *f.w.good.lock().expect("good") = "revoked".into();
    *f.w.refresh.lock().expect("refresh") = "spent".into();
    let o = call().await;
    assert!(o.is_error && o.text.contains("needs sign-in: run code-arena mcp login docs"), "{}", o.text);
    assert!(o.text.contains("not good: Bearer …") && !o.text.contains("fake-"), "{}", o.text);
    // What the server says of it is marked as its text; what the person is to do is not.
    let (own, theirs) = o.text.split_once(ca_tools::untrusted::BEGIN).expect("marked");
    assert!(
        own.contains("code-arena mcp login docs") && own.contains("tell them") && !own.contains("not good"),
        "{own}"
    );
    assert!(theirs.contains("not good"), "{theirs}");
    assert!(matches!(s.state(), Stands::NeedsSignIn(_)));
    // Tried again before the sign-in, it stands as it did; after it, as connected, with no call made.
    assert!(s.retry());
    assert!(matches!(s.state(), Stands::NeedsSignIn(_)));
    assert!(f.login(&f.auth()).await.is_ok());
    assert!(s.retry());
    tokio::time::timeout(Duration::from_secs(30), async {
        while !matches!(s.state(), Stands::Connected { tools: 1, .. }) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("connected");
    assert_eq!(ca_tools::untrusted::bare(&call().await.text), "found it");
    assert!(matches!(s.state(), Stands::Connected { .. }));
}

#[tokio::test]
async fn a_call_that_needs_more_access_names_the_scopes_to_sign_in_with() {
    let f = fakes().await;
    let a = f.auth();
    assert!(f.login(&a).await.is_ok());
    let mut c =
        ca_mcp::Client::http_signed(&f.w.mcp, None, vec![], None, None, Some(Arc::new(a.clone()))).expect("client");
    c.initialize().await.expect("signed in");
    let e = c.call_tool("more", json!({}), Duration::from_secs(20), &mut |_| {}).await.expect_err("less access");
    assert!(matches!(e, ca_mcp::McpError::NeedsSignIn { scope: Some(s), .. } if s == "docs:write"));
    let more = Asked { scope: Some("docs:write".into()), ..f.asked(Some(f.browser(|_| {}))) };
    assert!(a.login(more).await.is_ok());
    let registered: Value = serde_json::from_str(&f.w.sent("/register")[1]).expect("json");
    assert_eq!(registered["scope"], "docs:read offline_access docs:write", "what it had is asked for again");
}

#[test]
fn only_a_server_over_https_or_here_with_no_key_of_its_own_takes_a_sign_in() {
    let d = tempfile::tempdir().expect("dir");
    let of = |url: &str, headers: &[(String, Secret)]| {
        Auth::new("x", url, headers, Options::default(), None, d.path(), Kept::Given(None)).is_some()
    };
    assert!(of("https://h.test/mcp", &[]) && of("http://127.0.0.1:1/", &[]) && of("http://localhost/mcp", &[]));
    assert!(of("https://h.test/mcp", &[("X-Team".into(), Secret::new("a"))]));
    assert!(!of("http://h.test/mcp", &[]) && !of("https://u:p@h.test/mcp", &[]) && !of("nonsense", &[]));
    assert!(!of("https://h.test/mcp", &[("authorization".into(), Secret::new("Bearer x"))]));
    assert!(Options::of(&json!({"oauth": false}), &mut |s| Some(s.into())).is_none());
    let o =
        Options::of(&json!({"oauth": {"clientId": "id", "clientSecret": "${X}", "scopes": ["a", "b"]}}), &mut |s| {
            (!s.contains('$')).then(|| s.into())
        })
        .expect("on");
    assert_eq!((o.client_id.as_deref(), o.scopes.as_deref()), (Some("id"), Some("a b")));
    assert!(o.client_secret.is_none() && o.unset == Some("clientSecret"), "its variable is not set");
}

#[tokio::test]
async fn a_text_is_kept_whole_or_in_parts_and_its_old_parts_go() {
    for most in [40, 100_000] {
        let v = Memory::new(most);
        for text in ["short", &"long \"quoted\" ünï ".repeat(30), "short again"] {
            assert!(vault::set(&*v, "k", "a label", text).await);
            assert_eq!(vault::get(&*v, "k").await.as_deref(), Some(text));
        }
        assert_eq!(v.count(), 1, "the parts of the long one are gone");
        assert!(vault::forget(&*v, "k").await && v.count() == 0);
    }
    let v = Memory::new(40);
    v.shut.store(true, Ordering::SeqCst);
    assert!(!vault::set(&*v, "k", "a label", "text").await, "what is not kept is said not to be");
}

#[tokio::test]
async fn a_text_kept_in_part_only_leaves_nothing_behind_and_what_was_there_stays() {
    let v = Memory::new(40);
    assert!(vault::set(&*v, "k", "a label", "before").await);
    v.left.store(2, Ordering::SeqCst);
    assert!(!vault::set(&*v, "k", "a label", &"long ".repeat(40)).await);
    assert_eq!((v.count(), vault::get(&*v, "k").await.as_deref()), (1, Some("before")));
}

#[tokio::test]
async fn signing_out_with_a_keyring_that_shows_nothing_does_not_say_that_nothing_was_there() {
    let f = fakes().await;
    assert!(f.login(&f.auth()).await.is_ok());
    f.vault.mute.store(true, Ordering::SeqCst);
    let e = f.auth().logout().await.expect_err("not known to be gone");
    assert!(e.contains("may still be there"), "{e}");
    assert_eq!(f.auth().logout().await, Ok(false), "and it is used no more");
}

#[tokio::test]
async fn a_renewing_that_waited_for_a_sign_out_does_not_bring_the_sign_in_back() {
    let f = fakes().await;
    f.w.lasts.store(0, Ordering::SeqCst);
    let (a, b) = (f.auth(), f.auth());
    assert!(f.login(&a).await.is_ok());
    // Another Code Arena signs out and holds the lock; this one has read the sign-in and waits.
    let lock = b.0.lock().await.expect("lock");
    let mut st = a.0.state.clone().lock_owned().await;
    a.0.sync(&mut st).await;
    let used = st.record.as_ref().expect("signed in").access.clone();
    let renewing = tokio::spawn({
        let i = a.0.clone();
        async move { matches!(i.renew(st, used).await, Renewed::Over) }
    });
    assert!(vault::forget(&*f.vault, &b.0.key).await);
    b.0.set_mark(false);
    drop(lock);
    assert!(renewing.await.expect("ended"));
    assert_eq!((f.vault.count(), f.w.refreshed.load(Ordering::SeqCst)), (0, 0));
}

#[tokio::test]
async fn a_renewed_sign_in_that_the_keyring_does_not_take_is_the_one_renewed_next() {
    let f = fakes().await;
    let a = f.auth();
    assert!(f.login(&a).await.is_ok());
    f.vault.shut.store(true, Ordering::SeqCst);
    for n in 0..2 {
        let used = a.token().await;
        assert_eq!(token(&used), Some(format!("fake-access-{n}").as_str()));
        assert!(matches!(a.refused(used.as_ref(), None).await, Refusal::Again(_)), "{n}");
    }
    assert_eq!(f.w.refreshed.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn in_a_conversation_the_address_is_pasted_among_its_keys_and_esc_stops_the_sign_in() {
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    let f = fakes().await;
    let a = f.auth();
    let cap = crate::ui::Ui::capture();
    let (tx, mut keys) = tokio::sync::mpsc::unbounded_channel();
    let person = async {
        let page = loop {
            let said = cap.text();
            if let Some(l) = said.lines().find(|l| l.starts_with("http")) {
                break l.to_string();
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        let q: HashMap<String, String> = Url::parse(&page).expect("page").query_pairs().into_owned().collect();
        f.w.codes.lock().expect("codes").insert("c".into(), q["code_challenge"].clone());
        let back = format!("{}?code=c&state={}&iss={}", q["redirect_uri"], q["state"], f.w.auth);
        tx.send(Event::Paste(back)).expect("listened to");
    };
    let (signed, ()) = tokio::join!(command::with_keys(&a, None, cap.ui, &mut keys), person);
    assert_eq!(signed, Some(Ok(Some("the test's keyring".into()))));
    assert_eq!(token(&a.token().await), Some("fake-access-0"));

    tx.send(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))).expect("listened to");
    assert_eq!(command::with_keys(&a, None, cap.ui, &mut keys).await, None);
    assert_eq!(token(&a.token().await), Some("fake-access-0"), "what was there stays");
}
