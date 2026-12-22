//! One sign-in: the browser is sent to the authorization server with a PKCE challenge and a state of this sign-in's
//! own, comes back to a page on 127.0.0.1 (or the person pastes the address it came to), and the code it brings is
//! changed for tokens.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ca_core::Secret;
use ca_mcp::Challenge;
use ca_net::guarded::{Guarded, knock};
use reqwest::Url;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

use super::back::{Ended, Listener};
use super::discover::{Found, clean, discover};
use super::{Options, Record, now, random};

/// What one request of a sign-in may take in all, and the bytes of its answer.
const TIME: Duration = Duration::from_secs(15);
const MOST: usize = 256 << 10;

/// Opens an address in the person's browser; false when it could not.
pub type Open = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// How a sign-in reaches the person.
pub struct Asked {
    /// Opens their browser; none where there is none (the address is only said).
    pub open: Option<Open>,
    /// The addresses they paste, line after line.
    pub pasted: Option<mpsc::UnboundedReceiver<String>>,
    /// Scopes to ask for besides those the server names (`--scope`).
    pub scope: Option<String>,
    /// How long the browser is waited for.
    pub wait: Duration,
    pub say: Arc<dyn Fn(&str) + Send + Sync>,
}

/// The server a sign-in is for.
pub struct To<'a> {
    pub name: &'a str,
    pub server: &'a Url,
    pub headers: &'a [(String, Secret)],
    pub options: &'a Options,
    pub ca: Option<PathBuf>,
    /// The scopes it was given before, asked for again when more are.
    pub had: Option<String>,
}

pub fn net(ca: Option<&std::path::Path>, near: Option<std::net::IpAddr>) -> Result<Guarded, String> {
    Guarded::new(ca, near, TIME, MOST).map_err(|e| e.to_string())
}

/// The PKCE challenge of a verifier (S256).
fn challenge_of(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// The scopes to ask for, by the specification: those the server's 401 names, else those its metadata does, else
/// none; the person's own settings come before both, and what was asked for besides is added. A refresh token has a
/// scope of its own where the authorization server knows one.
fn scopes(asked: &Asked, to: &To<'_>, challenge: Option<&Challenge>, f: &Found) -> Vec<String> {
    let words = |s: &str| s.split_whitespace().map(str::to_string).collect::<Vec<_>>();
    let named = || challenge.and_then(|c| c.scope.as_deref()).map(words).filter(|s| !s.is_empty());
    let mut all = match (&to.options.scopes, named()) {
        (Some(s), _) => words(s),
        (None, Some(s)) => s,
        (None, None) => f.scopes.clone(),
    };
    if let Some(more) = &asked.scope {
        all.extend(words(to.had.as_deref().unwrap_or_default()));
        all.extend(words(more));
    }
    if !all.is_empty() && f.refreshes && f.known_scopes.iter().any(|s| s == "offline_access") {
        all.push("offline_access".into());
    }
    let mut seen = std::collections::HashSet::new();
    // What a scope may be written with (RFC 6749): anything else is no scope.
    let written = |s: &String| s.bytes().all(|b| matches!(b, 0x21 | 0x23..=0x5b | 0x5d..=0x7e));
    all.retain(|s| written(s) && seen.insert(s.clone()));
    all
}

/// Who Code Arena is to the authorization server.
#[derive(Clone, PartialEq)]
pub struct Client {
    pub id: String,
    pub secret: Option<Secret>,
    /// How it says so at the token endpoint: `none`, `client_secret_basic` or `client_secret_post`.
    pub method: String,
}

/// The way of saying a client's secret that the authorization server takes.
fn method_for_secret(f: &Found) -> &'static str {
    let takes = |m: &str| f.methods.as_ref().is_some_and(|all| all.iter().any(|a| a == m));
    if takes("client_secret_post") && !takes("client_secret_basic") {
        "client_secret_post"
    } else {
        "client_secret_basic"
    }
}

/// The client of the settings, else one registered for this sign-in.
async fn client(net: &Guarded, to: &To<'_>, f: &Found, redirect: &str, scope: &str) -> Result<Client, String> {
    if let Some(id) = &to.options.client_id {
        let secret = to.options.client_secret.clone();
        // A client is of one authorization server, and the server names whichever it likes. (An id that is the address
        // of its own metadata document is the same everywhere.)
        if to.options.issuer.is_none() && (secret.is_some() || !id.starts_with("https://")) {
            return Err(format!(
                "its settings give a client and not whose it is: the server names {}. If that is where the client was \
                 registered, add it to \"oauth\" as \"issuer\"",
                clean(&f.issuer, 200)
            ));
        }
        let method = if secret.is_some() { method_for_secret(f) } else { "none" };
        return Ok(Client { id: id.clone(), secret, method: method.into() });
    }
    let Some(register) = &f.register else {
        return Err(format!(
            "{} takes only clients it knows: register one there (its redirect address is http://127.0.0.1/callback, \
             on any port) and give its id as \"oauth\": {{\"clientId\": …}} of the server in mcpServers",
            clean(&f.issuer, 200)
        ));
    };
    let secretless = f.methods.as_ref().is_none_or(|m| m.iter().any(|m| m == "none"));
    let grants: &[&str] = if f.refreshes { &["authorization_code", "refresh_token"] } else { &["authorization_code"] };
    let mut asked = json!({
        "client_name": ca_core::PRODUCT,
        "client_uri": ca_core::SOURCE,
        "redirect_uris": [redirect],
        "grant_types": grants,
        "response_types": ["code"],
        "token_endpoint_auth_method": if secretless { "none" } else { method_for_secret(f) },
        "application_type": "native",
    });
    if !scope.is_empty() {
        asked["scope"] = json!(scope);
    }
    let a = net.post(register, |r| r.json(&asked)).await.map_err(|e| format!("the registration failed: {e}"))?;
    let v: Value = serde_json::from_slice(&a.body).unwrap_or_default();
    let text = |k: &str| v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
    let Some(id) = text("client_id").filter(|_| matches!(a.status, 200 | 201)) else {
        return Err(format!("the registration was refused ({}{})", a.status, error_code(&v)));
    };
    let secret = text("client_secret").map(Secret::new);
    let method = match (text("token_endpoint_auth_method"), &secret) {
        (_, None) => "none",
        (Some("client_secret_post"), _) => "client_secret_post",
        (Some("none"), _) => "none",
        _ => "client_secret_basic",
    };
    Ok(Client { id: id.to_string(), secret, method: method.into() })
}

/// The `error` of an OAuth answer, fit to be shown: a code only, as its other words are the server's own, and one
/// written as codes are, as a server may repeat there what it was sent.
fn error_code(v: &Value) -> String {
    let code = v.get("error").and_then(Value::as_str).unwrap_or_default();
    let written = code.len() <= 60 && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
    if code.is_empty() || !written { String::new() } else { format!(", {code}") }
}

/// What came of asking the token endpoint.
pub enum Tokens {
    Given(Given),
    /// It refused, with this OAuth error code (none: it gave none).
    Refused(Option<String>, String),
    /// It could not answer now.
    Later(String),
}

pub struct Given {
    pub access: Secret,
    pub refresh: Option<Secret>,
    pub lasts: Option<u64>,
    pub scope: Option<String>,
}

/// Asks the token endpoint: `form` with the client's own words added. Nothing of what it was sent is in an error.
pub async fn tokens(net: &Guarded, at: &str, client: &Client, form: &[(&str, &str)]) -> Tokens {
    let mut form: Vec<(&str, &str)> = form.to_vec();
    let secret = client.secret.as_ref().map(Secret::expose);
    let coded = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    let basic = secret.filter(|_| client.method == "client_secret_basic");
    if basic.is_none() {
        form.push(("client_id", &client.id));
    }
    if let Some(s) = secret.filter(|_| client.method == "client_secret_post") {
        form.push(("client_secret", s));
    }
    let asked = net.post(at, |r| match basic {
        Some(s) => r.basic_auth(coded(&client.id), Some(coded(s))).form(&form),
        None => r.form(&form),
    });
    let a = match asked.await {
        Ok(a) => a,
        Err(e) => return Tokens::Later(e.0),
    };
    let v: Value = serde_json::from_slice(&a.body).unwrap_or_default();
    let text = |k: &str| v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
    if a.status >= 500 || matches!(a.status, 408 | 429) {
        return Tokens::Later(format!("the authorization server answered {}{}", a.status, error_code(&v)));
    }
    if a.status != 200 || text("error").is_some() {
        let said = format!("the authorization server refused ({}{})", a.status, error_code(&v));
        return Tokens::Refused(text("error").map(str::to_string), said);
    }
    // A token goes in a header: one that could not is none.
    let sendable = |t: &&str| t.bytes().all(|b| b.is_ascii_graphic());
    let bearer = text("token_type").is_some_and(|t| t.eq_ignore_ascii_case("bearer"));
    match text("access_token").filter(sendable).filter(|_| bearer) {
        Some(access) => Tokens::Given(Given {
            access: Secret::new(access),
            refresh: text("refresh_token").map(Secret::new),
            lasts: v.get("expires_in").and_then(|n| n.as_u64().or_else(|| n.as_str()?.parse().ok())),
            scope: text("scope").map(str::to_string),
        }),
        None => Tokens::Refused(None, "the authorization server gave no bearer token".into()),
    }
}

/// What the browser came back with.
#[derive(Debug, PartialEq)]
enum Brought {
    Code(String),
    /// Not this sign-in's: whoever sent it, it changes nothing.
    Stranger,
    Failed(String),
}

/// Reads the words of the address the browser came back to. The state is looked at first, then who answered
/// (RFC 9207), and only then what it says: an answer that is another server's is not even repeated.
fn brought(query: &str, state: &str, f: &Found) -> Brought {
    let all: Vec<(String, String)> = url::form_urlencoded::parse(query.as_bytes()).into_owned().collect();
    let one = |k: &str| {
        let mut of = all.iter().filter(|(n, _)| n == k).map(|(_, v)| v.as_str());
        of.next().filter(|_| of.next().is_none())
    };
    if one("state") != Some(state) {
        return Brought::Stranger;
    }
    let named = all.iter().any(|(n, _)| n == "iss");
    if (named || f.names_itself) && one("iss") != Some(f.issuer.as_str()) {
        return Brought::Failed(
            "the answer is not from the authorization server that was asked, and was not used".into(),
        );
    }
    if let Some(e) = one("error") {
        let more = one("error_description").map(|d| format!(": {}", clean(d, 200))).unwrap_or_default();
        return Brought::Failed(format!("the authorization server said {}{more}", clean(e, 60)));
    }
    match one("code") {
        Some(c) if !c.is_empty() => Brought::Code(c.to_string()),
        _ => Brought::Failed("the browser came back without a code".into()),
    }
}

/// The words of an address the person pasted: the whole of it, or what follows its question mark.
fn query_of(pasted: &str) -> &str {
    let p = pasted.trim().trim_matches(['"', '\'', '<', '>']);
    let q = p.split_once('?').map_or(p, |(_, q)| q);
    q.split('#').next().unwrap_or(q)
}

/// Signs in: what is to be kept of it.
pub async fn sign_in(to: &To<'_>, mut asked: Asked) -> Result<Record, String> {
    // The server is asked as a session would, with no token: its 401 says where to go.
    let hello = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": ca_mcp::LATEST, "capabilities": {},
        "clientInfo": {"name": "code-arena", "version": ca_core::VERSION}}});
    let at = knock(to.ca.as_deref(), to.server, TIME, |mut r| {
        for (k, v) in to.headers {
            r = r.header(k.as_str(), v.expose());
        }
        r.header("Accept", "application/json, text/event-stream").json(&hello)
    })
    .await
    .map_err(|e| e.to_string())?;
    let challenge = Challenge::of(at.challenges.iter().map(String::as_str));
    let net = net(to.ca.as_deref(), at.near)?;
    let f = discover(&net, to.server, challenge.as_ref(), to.options.issuer.as_deref()).await.map_err(|e| {
        if (200..300).contains(&at.status) { "it takes requests without a sign-in, and names none".into() } else { e }
    })?;

    let mut back = Listener::open().await.map_err(|e| format!("no port of this machine could be listened on: {e}"))?;
    let redirect = back.redirect();
    let scope = scopes(&asked, to, challenge.as_ref(), &f).join(" ");
    let client = client(&net, to, &f, &redirect, &scope).await?;
    let (state, verifier) = (random(32), random(32));
    let mut page = f.authorize.clone();
    let mine = [
        "response_type",
        "client_id",
        "redirect_uri",
        "state",
        "code_challenge",
        "code_challenge_method",
        "resource",
        "scope",
    ];
    if page.query_pairs().any(|(k, _)| mine.contains(&k.as_ref())) {
        return Err("the authorization server's page already has words of a sign-in in its address".into());
    }
    {
        let mut q = page.query_pairs_mut();
        q.append_pair("response_type", "code")
            .append_pair("client_id", &client.id)
            .append_pair("redirect_uri", &redirect)
            .append_pair("state", &state)
            .append_pair("code_challenge", &challenge_of(&verifier))
            .append_pair("code_challenge_method", "S256")
            .append_pair("resource", &f.resource);
        if !scope.is_empty() {
            q.append_pair("scope", &scope);
        }
        // OpenID Connect gives a refresh token only to who was asked for it.
        if scope.split(' ').any(|s| s == "offline_access") {
            q.append_pair("prompt", "consent");
        }
    }
    let host = page.host_str().unwrap_or_default().to_string();
    let opened = asked.open.as_ref().is_some_and(|o| o(page.as_str()));
    let intro = if opened {
        format!("Your browser opens {host} to sign in to {}. If it does not, open this address:", to.name)
    } else {
        format!("Open this address in a browser to sign in to {} at {host}:", to.name)
    };
    (asked.say)(&format!("{intro}\n\n{page}\n"));
    if asked.pasted.is_some() {
        (asked.say)(
            "Where the browser is on another computer, its last page does not load: paste that page's whole address here, then Enter.",
        );
    }

    let deadline = tokio::time::Instant::now() + asked.wait;
    let (code, page) = loop {
        let (query, page) = tokio::select! {
            Some(b) = back.came.recv() => (b.query.clone(), Some(b)),
            line = async { match asked.pasted.as_mut() { Some(p) => p.recv().await, None => std::future::pending().await } } => match line {
                Some(l) if l.trim().is_empty() => continue,
                Some(l) => (query_of(&l).to_string(), None),
                // Nobody pastes any more: the browser may still come back.
                None => {
                    asked.pasted = None;
                    continue;
                }
            },
            () = tokio::time::sleep_until(deadline) => {
                return Err(format!("nobody signed in within {} minutes", asked.wait.as_secs().div_ceil(60)));
            }
        };
        match (brought(&query, &state, &f), page) {
            (Brought::Code(c), page) => break (Secret::new(c), page),
            (Brought::Stranger, Some(p)) => p.say(Ended::Stranger).await,
            (Brought::Stranger, None) => {
                (asked.say)(
                    "That is not the address this sign-in ends at: paste the whole address of the browser's last page.",
                );
            }
            (Brought::Failed(why), page) => {
                if let Some(p) = page {
                    p.say(Ended::Failed).await;
                }
                return Err(why);
            }
        }
    };
    let form = [
        ("grant_type", "authorization_code"),
        ("code", code.expose()),
        ("redirect_uri", redirect.as_str()),
        ("code_verifier", verifier.as_str()),
        ("resource", f.resource.as_str()),
    ];
    let given = match tokens(&net, &f.token, &client, &form).await {
        Tokens::Given(g) => Ok(g),
        Tokens::Refused(_, why) | Tokens::Later(why) => Err(why),
    };
    if let Some(p) = page {
        p.say(if given.is_ok() { Ended::Done } else { Ended::Failed }).await;
    }
    let given = given?;
    let mut r = Record {
        server: to.server.to_string(),
        near: at.near,
        issuer: f.issuer,
        resource: f.resource,
        token: f.token,
        revoke: f.revoke,
        client_id: client.id,
        client_secret: client.secret,
        method: client.method,
        access: Secret::default(),
        refresh: None,
        ends: None,
        renew_at: None,
        scope: (!scope.is_empty()).then_some(scope),
    };
    r.take(given, now());
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found() -> Found {
        Found {
            resource: "https://h.test/mcp".into(),
            issuer: "https://a.test".into(),
            authorize: Url::parse("https://a.test/authorize").expect("url"),
            token: "https://a.test/token".into(),
            register: None,
            revoke: None,
            scopes: vec!["meta".into()],
            known_scopes: vec!["offline_access".into()],
            methods: None,
            refreshes: true,
            names_itself: false,
        }
    }

    #[test]
    fn the_challenge_is_the_specifications_own_example() {
        // RFC 7636, appendix B.
        assert_eq!(
            challenge_of("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_eq!(random(32).len(), 43);
        assert_ne!(random(32), random(32));
    }

    #[test]
    fn what_the_browser_brings_is_taken_from_the_server_that_was_asked_only() {
        let f = found();
        let code = |c: &str| Brought::Code(c.into());
        assert_eq!(brought("code=c&state=s", "s", &f), code("c"));
        assert_eq!(brought("code=c&state=s&iss=https%3A%2F%2Fa.test", "s", &f), code("c"));
        for q in ["code=c&state=other", "code=c", "", "code=c&state=s&state=s", "error=x&state=other"] {
            assert_eq!(brought(q, "s", &f), Brought::Stranger, "{q}");
        }
        // Another issuer, or nearly this one: nothing of what it says is repeated.
        for iss in ["https://evil.test", "https://a.test/", "https://A.test", ""] {
            let q = format!("error=SAYS&error_description=THIS&code=c&state=s&iss={iss}");
            let Brought::Failed(why) = brought(&q, "s", &f) else { panic!("{iss}") };
            assert!(!why.contains("SAYS") && !why.contains("THIS"), "{why}");
        }
        let names = Found { names_itself: true, ..f.clone() };
        assert!(matches!(brought("code=c&state=s", "s", &names), Brought::Failed(_)), "it says it names itself");
        assert!(
            matches!(brought("error=access_denied&state=s", "s", &f), Brought::Failed(w) if w.contains("access_denied"))
        );
        assert!(matches!(brought("code=a&code=b&state=s", "s", &f), Brought::Failed(_)));
    }

    #[test]
    fn a_pasted_address_is_read_whole_or_by_its_words() {
        for p in [
            "http://127.0.0.1:9/callback?code=c&state=s",
            " \"http://127.0.0.1:9/callback?code=c&state=s#x\" ",
            "code=c&state=s",
        ] {
            assert_eq!(query_of(p), "code=c&state=s", "{p}");
        }
    }

    #[test]
    fn scopes_come_from_the_settings_then_the_401_then_the_metadata() {
        let server = Url::parse("https://h.test/mcp").expect("url");
        let ask = |scope: Option<&str>| Asked {
            open: None,
            pasted: None,
            scope: scope.map(str::to_string),
            wait: Duration::ZERO,
            say: Arc::new(|_| {}),
        };
        let get = |own: Option<&str>, named: Option<&str>, more: Option<&str>, f: &Found| {
            let options = Options { scopes: own.map(str::to_string), ..Options::default() };
            let to =
                To { name: "x", server: &server, headers: &[], options: &options, ca: None, had: Some("old".into()) };
            let c = Challenge { scope: named.map(str::to_string), ..Challenge::default() };
            scopes(&ask(more), &to, Some(&c), f).join(" ")
        };
        let f = found();
        assert_eq!(get(Some("mine"), Some("named"), None, &f), "mine offline_access");
        assert_eq!(get(None, Some("a b a"), None, &f), "a b offline_access");
        assert_eq!(get(None, None, None, &f), "meta offline_access");
        assert_eq!(get(None, Some("a"), Some("more \"bad\""), &f), "a old more offline_access");
        assert_eq!(get(None, None, None, &Found { scopes: vec![], ..f }), "", "none named: none asked for");
    }
}
