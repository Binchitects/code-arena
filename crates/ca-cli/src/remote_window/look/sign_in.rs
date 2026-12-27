//! Signing in on this computer from a window on a host, whose session signs in there (`sign_in`): so that the host's
//! models can be asked through this computer.
//!
//! - `remote_here` → `remote_here{arena, signed_in}`: this computer's Arena, whose address a sign-in's box begins with.
//! - `remote_sign_in{url, user, password}`, `remote_sign_in_code{code}` → `remote_sign_in{status, error, url, user}`, as
//!   `sign_in` of a window on this computer (`ide_account.rs`): `2fa`, `error` with Arena's words, `ok` once a key was
//!   made for this computer and kept, after which `remote_here` is said again. The password goes to Arena alone: not to
//!   the host, and it is never said back.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ca_arena::ArenaClient;
use ca_arena::signin::{PasswordSignIn, Step};
use ca_core::Secret;
use ca_settings::connection::normalize_url;
use ca_settings::{Connection, Env};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use super::super::{lock, say};

#[derive(Clone, Default)]
pub(super) struct SignIn(Arc<Kept>);

#[derive(Default)]
struct Kept {
    /// Where this computer's sign-in is kept.
    file: PathBuf,
    /// This computer's Arena, and whether it is signed in to.
    here: Mutex<(Option<String>, bool)>,
    /// A sign-in that waits for its second factor, with its address and user.
    waiting: Mutex<Option<(PasswordSignIn, String, String)>>,
}

impl SignIn {
    pub fn of(app: &crate::app::App) -> SignIn {
        let c = &app.connection;
        SignIn::new(app.paths.credentials_file(), c.url.clone(), c.api_key.is_some())
    }

    fn new(file: PathBuf, arena: Option<String>, signed_in: bool) -> SignIn {
        SignIn(Arc::new(Kept { file, here: Mutex::new((arena, signed_in)), waiting: Mutex::default() }))
    }

    pub fn asked(&self, m: &Value, to_ui: &broadcast::Sender<String>) {
        let (me, m, to_ui) = (self.clone(), m.clone(), to_ui.clone());
        if m["type"] == "remote_here" {
            return say(&to_ui, me.here());
        }
        tokio::spawn(async move {
            let code = m["type"] == "remote_sign_in_code";
            let (reply, done) = if code { me.code(&m).await } else { me.password(&m).await };
            say(&to_ui, reply);
            if done {
                say(&to_ui, me.here());
            }
        });
    }

    fn here(&self) -> Value {
        let (arena, signed_in) = lock(&self.0.here).clone();
        json!({"type": "remote_here", "arena": arena, "signed_in": signed_in})
    }

    /// The reply, and whether this computer is signed in by it.
    async fn password(&self, m: &Value) -> (Value, bool) {
        lock(&self.0.waiting).take();
        let typed = m["url"].as_str().unwrap_or("").trim().to_string();
        let user = m["user"].as_str().unwrap_or("").trim().to_string();
        let url = match normalize_url(&typed) {
            Ok(u) => u,
            Err(e) => return refused(&typed, &user, &e.to_string()),
        };
        if user.is_empty() {
            return refused(&url, &user, "A user name is needed.");
        }
        // Looked at before the password is said, so that no key is made for a sign-in that cannot be kept.
        let ca = match self.kept_as(&url, Secret::new("")) {
            Ok(c) => c.ca,
            Err(e) => return refused(&url, &user, &e),
        };
        let arena = match PasswordSignIn::new(&url, ca.as_deref()) {
            Ok(s) => s,
            Err(e) => return refused(&url, &user, &e.to_string()),
        };
        let password = Secret::new(m["password"].as_str().unwrap_or(""));
        match arena.password(&user, &password).await {
            Err(e) => refused(&url, &user, &e.to_string()),
            Ok(Step::SignedIn) => self.signed_in(arena, url, user).await,
            Ok(Step::SecondFactor) => {
                let reply = said("2fa", None, &url, &user);
                *lock(&self.0.waiting) = Some((arena, url, user));
                (reply, false)
            }
        }
    }

    async fn code(&self, m: &Value) -> (Value, bool) {
        let Some((arena, url, user)) = lock(&self.0.waiting).take() else {
            return refused("", "", "No sign-in waits for a code: sign in again.");
        };
        match arena.code(&Secret::new(m["code"].as_str().unwrap_or("").trim())).await {
            Ok(()) => self.signed_in(arena, url, user).await,
            Err(e) => {
                // Another code may be tried.
                let reply = said("2fa", Some(&e.to_string()), &url, &user);
                *lock(&self.0.waiting) = Some((arena, url, user));
                (reply, false)
            }
        }
    }

    async fn signed_in(&self, arena: PasswordSignIn, url: String, user: String) -> (Value, bool) {
        let key = match arena.make_key(&crate::account::machine_name()).await {
            Ok(k) => k,
            Err(e) => return refused(&url, &user, &format!("Signed in, but no key could be made: {e}")),
        };
        let mut conn = match self.kept_as(&url, key.clone()) {
            Ok(c) => c,
            Err(e) => return refused(&url, &user, &e),
        };
        if let Ok(client) = ArenaClient::new(&url, Some(key), conn.ca.as_deref())
            && let Ok(me) = client.me().await
        {
            conn.account = Some(me.display_name.clone().unwrap_or(me.user_name));
        }
        if let Err(e) = conn.save(&self.0.file) {
            return refused(&url, &user, &format!("Signed in, but the key could not be kept: {e}"));
        }
        *lock(&self.0.here) = (Some(url.clone()), true);
        (said("ok", None, &url, &user), true)
    }

    /// The connection to keep, as a window on this computer keeps it: the gateway named before stays only for the
    /// same Arena, the certificate and the person's own providers stay.
    fn kept_as(&self, url: &str, key: Secret) -> Result<Connection, String> {
        let before = Connection::load(&self.0.file, &Env::default()).map_err(|e| e.to_string())?;
        let same = before.url.as_deref() == Some(url);
        let conn = Connection {
            url: Some(url.to_string()),
            gateway: before.gateway.filter(|_| same),
            ca: before.ca,
            providers: before.providers,
            api_key: Some(key),
            ..Default::default()
        };
        match conn.gateway_url() {
            Some(_) => Ok(conn),
            None => Err(format!(
                "{url} is an address, so its gateway cannot be guessed: sign in with code-arena login --url {url} \
                 --gateway URL"
            )),
        }
    }
}

fn said(status: &str, error: Option<&str>, url: &str, user: &str) -> Value {
    json!({"type": "remote_sign_in", "status": status, "error": error, "url": url, "user": user})
}

fn refused(url: &str, user: &str, error: &str) -> (Value, bool) {
    (said("error", Some(error), url, user), false)
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{body_partial_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    /// An Arena that takes one made-up password, then a code, and makes a key.
    async fn arena() -> MockServer {
        let s = MockServer::start().await;
        let ok = |v: Value| ResponseTemplate::new(200).set_body_json(v);
        let login = Mock::given(method("POST")).and(path("/api/auth/login"));
        login
            .and(body_partial_json(json!({"password": "made up"})))
            .respond_with(ok(json!({"status": "2fa"})))
            .mount(&s)
            .await;
        let code = Mock::given(method("POST")).and(path("/api/auth/login/2fa"));
        code.and(body_partial_json(json!({"code": "123456"})))
            .respond_with(ok(json!({"status": "ok"})))
            .mount(&s)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/account/keys/own"))
            .respond_with(ok(json!({"keys": []})))
            .mount(&s)
            .await;
        let make = Mock::given(method("POST")).and(path("/api/account/keys/own"));
        make.respond_with(ok(json!({"apiKey": "sk-made-up"}))).mount(&s).await;
        s
    }

    #[tokio::test]
    async fn a_sign_in_here_with_a_code_is_kept_here_and_its_password_is_said_to_nobody() {
        let s = arena().await;
        let d = tempfile::tempdir().expect("temp");
        let file = d.path().join("credentials.json");
        // The gateway of an address is not guessed: it was named for this Arena before.
        let before = Connection { url: Some(s.uri()), gateway: Some(s.uri()), ..Default::default() };
        before.save(&file).expect("save");
        let me = SignIn::new(file.clone(), Some(s.uri()), false);
        assert_eq!(me.here(), json!({"type": "remote_here", "arena": s.uri(), "signed_in": false}));
        let sign =
            |password: &str| json!({"type": "remote_sign_in", "url": s.uri(), "user": "sara", "password": password});
        let (wrong, done) = me.password(&sign("no")).await;
        assert_eq!((&wrong["status"], done), (&json!("error"), false));
        let (asks, done) = me.password(&sign("made up")).await;
        assert_eq!((&asks["status"], done), (&json!("2fa"), false));
        assert!(!asks.to_string().contains("made up"));
        let code = |c: &str| json!({"type": "remote_sign_in_code", "code": c});
        let (again, _) = me.code(&code("000000")).await;
        assert_eq!(again["status"], "2fa", "another may be tried");
        let (ok, done) = me.code(&code("123456")).await;
        assert_eq!((&ok["status"], done), (&json!("ok"), true));
        assert!(!ok.to_string().contains("sk-made-up"), "the key is not said to the window");
        assert_eq!(me.here()["signed_in"], true);
        let kept = Connection::load(&file, &Env::default()).expect("load");
        assert_eq!(kept.api_key.as_ref().map(|k| k.expose()), Some("sk-made-up"));
        assert_eq!(kept.gateway, Some(s.uri()));
        // Nothing waits any more.
        assert_eq!(me.code(&code("123456")).await.0["status"], "error");
    }
}
