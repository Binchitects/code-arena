//! Signing in with a user name and password, as Arena's sign-in page does, so its lockout, its directory and its
//! second factor hold. A key of the person's own is then made for this machine and the web session signed out:
//! the key is what Code Arena keeps.

use std::path::Path;
use std::time::Duration;

use ca_core::Secret;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use crate::client::ArenaError;

pub struct PasswordSignIn {
    base: String,
    http: reqwest::Client,
}

/// What the password step said.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    SignedIn,
    /// The account has a second factor: [`PasswordSignIn::code`] next.
    SecondFactor,
}

/// What a key may do at most, taken by Arena as the key is made; none of them: as Arena makes one.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct KeyLimits {
    pub requests_per_minute: Option<u32>,
    /// Dollars a month.
    pub monthly_budget: Option<f64>,
}

impl PasswordSignIn {
    pub fn new(base: &str, ca: Option<&Path>) -> Result<Self, ArenaError> {
        Ok(Self::with_client(base, ca_net::client_with_cookies(ca)?))
    }

    /// One that asks through a client made by who calls, which keeps cookies (`ca_net::way::client_for_with_cookies`).
    pub fn with_client(base: &str, http: reqwest::Client) -> Self {
        Self { base: base.trim_end_matches('/').to_string(), http }
    }

    /// The name of the key made for this machine.
    pub fn key_name(machine: &str) -> String {
        format!("Code Arena on {machine}")
    }

    pub async fn password(&self, user: &str, password: &Secret) -> Result<Step, ArenaError> {
        let said = self
            .send(
                Method::POST,
                "/api/auth/login",
                Some(json!({"userName": user, "password": password.expose(), "remember": false})),
            )
            .await?;
        Ok(if said.get("status").and_then(Value::as_str) == Some("2fa") { Step::SecondFactor } else { Step::SignedIn })
    }

    /// The code from the authenticator app, or a recovery code (with its hyphen).
    pub async fn code(&self, code: &Secret) -> Result<(), ArenaError> {
        let c = code.expose().trim();
        self.send(
            Method::POST,
            "/api/auth/login/2fa",
            Some(json!({"code": c, "recovery": c.contains('-'), "remember": false})),
        )
        .await
        .map(|_| ())
    }

    /// Signed in: a key made for this machine (one of that name before is revoked first), then the web session
    /// signed out, whatever happened.
    pub async fn make_key(&self, machine: &str) -> Result<Secret, ArenaError> {
        self.make_key_with(machine, KeyLimits::default()).await
    }

    /// As [`PasswordSignIn::make_key`], the key held to `limits` from the start.
    pub async fn make_key_with(&self, machine: &str, limits: KeyLimits) -> Result<Secret, ArenaError> {
        let made = self.make_key_inner(machine, limits).await;
        let _ = self.send(Method::POST, "/api/auth/logout", Some(json!({}))).await;
        made
    }

    async fn make_key_inner(&self, machine: &str, limits: KeyLimits) -> Result<Secret, ArenaError> {
        let name = Self::key_name(machine);
        let mine = self.send(Method::GET, "/api/account/keys/own", None).await?;
        for old in mine.get("keys").and_then(Value::as_array).into_iter().flatten() {
            let own = old.get("kind").and_then(Value::as_str) == Some("own");
            if own
                && old.get("name").and_then(Value::as_str) == Some(name.as_str())
                && let Some(id) = old.get("id").and_then(Value::as_str)
            {
                self.send(Method::DELETE, &format!("/api/account/keys/own/{id}"), None).await?;
            }
        }
        let mut asked = json!({"name": name});
        if let Some(n) = limits.requests_per_minute {
            asked["requestsPerMinute"] = json!(n);
        }
        if let Some(n) = limits.monthly_budget {
            asked["monthlyBudget"] = json!(n);
        }
        let made = self.send(Method::POST, "/api/account/keys/own", Some(asked)).await?;
        match made.get("apiKey").and_then(Value::as_str) {
            Some(k) if !k.is_empty() => Ok(Secret::new(k)),
            _ => Err(ArenaError::Status { status: 200, code: None, message: "Arena made no key.".into() }),
        }
    }

    async fn send(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, ArenaError> {
        let mut r = self
            .http
            .request(method, format!("{}{path}", self.base))
            .header("X-Requested-With", "code-arena")
            .header("Accept", "application/json")
            .timeout(Duration::from_secs(30));
        if let Some(b) = &body {
            r = r.json(b);
        }
        let res = r.send().await.map_err(|e| ArenaError::Net(ca_net::explain(&e)))?;
        let status = res.status();
        let text = res.text().await.map_err(|e| ArenaError::Net(ca_net::explain(&e)))?;
        let said: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if status.is_success() {
            return Ok(said);
        }
        let error = said.get("error").and_then(Value::as_str).map(str::to_string);
        let code = said.get("status").and_then(Value::as_str).map(str::to_string);
        let message = match (status, error) {
            (StatusCode::NOT_FOUND, _) if path == "/api/auth/login" => {
                format!("{} is not an Arena that signs people in with a password: check the address", self.base)
            }
            (StatusCode::FORBIDDEN, None) => {
                "Arena refused: sign in on its web page once (to accept its notice or set up two-factor sign-in), then here".into()
            }
            (_, Some(e)) => e,
            (s, None) => format!("Arena answered {} {}", s.as_u16(), s.canonical_reason().unwrap_or("")),
        };
        Err(ArenaError::Status { status: status.as_u16(), code, message })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_partial_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn password_then_code_then_a_key_for_this_machine() {
        let server = MockServer::start().await;
        Mock::given(path("/api/auth/login"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"status": "2fa"})))
            .mount(&server)
            .await;
        Mock::given(path("/api/auth/login/2fa"))
            .and(body_partial_json(json!({"recovery": false})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"status": "ok"})))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/account/keys/own"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({"keys": [{"id": "k1", "kind": "own", "name": "Code Arena on box"}, {"id": "k2", "kind": "own", "name": "other"}]}),
            ))
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path("/api/account/keys/own/k1"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/account/keys/own"))
            .and(body_partial_json(json!({"name": "Code Arena on box"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"apiKey": "sk-made"})))
            .mount(&server)
            .await;
        Mock::given(path("/api/auth/logout")).respond_with(ResponseTemplate::new(204)).expect(1).mount(&server).await;

        let s = PasswordSignIn::new(&server.uri(), None).expect("client");
        assert_eq!(s.password("sara", &Secret::new("pw")).await.expect("password"), Step::SecondFactor);
        s.code(&Secret::new("123456")).await.expect("code");
        assert_eq!(s.make_key("box").await.expect("key").expose(), "sk-made");
    }

    /// The body of the request that makes the key, as Arena got it.
    async fn asked_for(limits: Option<KeyLimits>) -> Value {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"keys": []})))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"apiKey": "sk-made"})))
            .mount(&server)
            .await;
        let s = PasswordSignIn::with_client(&server.uri(), ca_net::client_with_cookies(None).expect("client"));
        match limits {
            Some(l) => s.make_key_with("box", l).await.expect("key"),
            None => s.make_key("box").await.expect("key"),
        };
        let all = server.received_requests().await.expect("requests");
        let made = all.iter().find(|r| r.method.as_str() == "POST" && r.url.path().ends_with("/keys/own"));
        serde_json::from_slice(&made.expect("asked").body).expect("json")
    }

    #[tokio::test]
    async fn a_key_is_made_with_the_limits_given_and_with_none_when_none_are() {
        assert_eq!(asked_for(None).await, json!({"name": "Code Arena on box"}));
        let limits = KeyLimits { requests_per_minute: Some(20), monthly_budget: Some(10.0) };
        assert_eq!(
            asked_for(Some(limits)).await,
            json!({"name": "Code Arena on box", "requestsPerMinute": 20, "monthlyBudget": 10.0})
        );
    }

    #[tokio::test]
    async fn a_wrong_password_in_arenas_words() {
        let server = MockServer::start().await;
        Mock::given(path("/api/auth/login"))
            .respond_with(
                ResponseTemplate::new(400)
                    .set_body_json(json!({"status": "invalid", "error": "Wrong user name or password."})),
            )
            .mount(&server)
            .await;
        let s = PasswordSignIn::new(&server.uri(), None).expect("client");
        let err = s.password("sara", &Secret::new("nope")).await.expect_err("refused");
        assert_eq!(err.to_string(), "Arena answered 400: Wrong user name or password.");
    }
}
