//! Where a server's sign-in is, by the MCP authorization specification: the server's 401 and its protected-resource
//! metadata (RFC 9728) name the authorization server, whose own metadata (RFC 8414, or OpenID Connect Discovery)
//! names its endpoints. All of it is the server's word, so every address is held to [`Guarded`], and the metadata is
//! taken only from the issuer it says it is of.

use ca_mcp::Challenge;
use ca_net::guarded::Guarded;
use reqwest::Url;
use serde_json::Value;

/// What a sign-in to a server needs to know.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// What the token is asked for: the server, as its metadata names it.
    pub resource: String,
    pub issuer: String,
    pub authorize: Url,
    pub token: String,
    pub register: Option<String>,
    pub revoke: Option<String>,
    /// The scopes the server takes, by its metadata.
    pub scopes: Vec<String>,
    /// Those the authorization server knows.
    pub known_scopes: Vec<String>,
    /// How a client may authenticate at the token endpoint; none: not said.
    pub methods: Option<Vec<String>>,
    /// It gives refresh tokens, or does not say.
    pub refreshes: bool,
    /// It says it names itself in what it answers the browser with (RFC 9207), so an answer without is not its own.
    pub names_itself: bool,
}

/// A text of a server's, fit to be shown: one line of plain characters, cut at `most`.
pub fn clean(text: &str, most: usize) -> String {
    let plain = |c: &char| {
        !c.is_control() && !matches!(*c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}')
    };
    text.chars().filter(plain).take(most).collect()
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
}

fn texts(v: &Value, key: &str) -> Option<Vec<String>> {
    Some(v.get(key)?.as_array()?.iter().filter_map(Value::as_str).map(str::to_string).collect())
}

/// `ORIGIN/.well-known/NAME` with the path after it.
fn well_known(at: &Url, name: &str, path: &str) -> String {
    format!("{}/.well-known/{name}{path}", at.origin().ascii_serialization())
}

/// Where the protected-resource metadata of a server may be, when its 401 does not say: at its path, then its root.
fn resource_places(server: &Url) -> Vec<String> {
    let path = server.path().trim_end_matches('/');
    let mut all = vec![well_known(server, "oauth-protected-resource", path)];
    if !path.is_empty() {
        all.push(well_known(server, "oauth-protected-resource", ""));
    }
    all
}

/// Where an issuer's metadata may be, in the order the specification gives.
fn issuer_places(issuer: &Url) -> Vec<String> {
    let path = issuer.path().trim_end_matches('/');
    let mut all =
        vec![well_known(issuer, "oauth-authorization-server", path), well_known(issuer, "openid-configuration", path)];
    if !path.is_empty() {
        all.push(format!("{}{path}/.well-known/openid-configuration", issuer.origin().ascii_serialization()));
    }
    all
}

/// The first of those places that answers with a JSON object; else the last failure, when there was one.
async fn first_of(net: &Guarded, places: &[String]) -> Result<Option<Value>, String> {
    let mut failed = None;
    for p in places {
        match net.get(p).await {
            Ok(a) if a.status == 200 => {
                if let Ok(v @ Value::Object(_)) = serde_json::from_slice::<Value>(&a.body) {
                    return Ok(Some(v));
                }
            }
            Ok(_) => {}
            Err(e) => failed = Some(e.0),
        }
    }
    failed.map_or(Ok(None), Err)
}

/// Whether a resource's identifier is of this server: the same origin, and the server's path or one above it. A
/// token is never asked for another's.
fn is_of(resource: &str, server: &Url) -> bool {
    let Ok(r) = Url::parse(resource) else { return false };
    let (mine, theirs) = (server.path().trim_end_matches('/'), r.path().trim_end_matches('/'));
    r.origin() == server.origin()
        && r.fragment().is_none()
        && (r.query().is_none() || r.query() == server.query())
        && mine.strip_prefix(theirs).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Follows a server's word to its sign-in; `only`: the one authorization server the person's client is of.
pub async fn discover(
    net: &Guarded,
    server: &Url,
    challenge: Option<&Challenge>,
    only: Option<&str>,
) -> Result<Found, String> {
    let named = challenge.and_then(|c| c.resource_metadata.clone());
    let metadata = match &named {
        Some(at) => {
            let a = net.get(at).await.map_err(|e| format!("the server's metadata could not be read: {e}"))?;
            let v = serde_json::from_slice::<Value>(&a.body).ok().filter(|v| a.status == 200 && v.is_object());
            Some(v.ok_or_else(|| format!("the metadata the server names is not there (it answered {})", a.status))?)
        }
        None => first_of(net, &resource_places(server))
            .await
            .map_err(|e| format!("the server's metadata could not be read: {e}"))?,
    };
    let Some(metadata) = metadata else {
        // A server of the 2025-03-26 revision has no such metadata, and is its own authorization server.
        let issuer = server.origin().ascii_serialization();
        if only.is_some_and(|o| o.trim_end_matches('/') != issuer) {
            return Err("the server does not name the \"issuer\" of its settings".into());
        }
        let mut resource = server.clone();
        resource.set_query(None);
        resource.set_fragment(None);
        return match issued(net, &issuer, true).await? {
            Some(v) => {
                // A server at the root is named without the slash that an address ends with.
                let resource = if resource.path() == "/" { issuer.clone() } else { resource.to_string() };
                found(net, &v, issuer, resource, vec![]).await
            }
            None => {
                Err("the server does not say where to sign in: it may take a key in its \"headers\" instead".into())
            }
        };
    };
    let resource = text(&metadata, "resource").ok_or("the server's metadata does not name the server")?;
    if !is_of(&resource, server) {
        return Err(format!("the server's metadata is of another one ({})", clean(&resource, 200)));
    }
    let scopes = texts(&metadata, "scopes_supported").unwrap_or_default();
    let mut issuers = texts(&metadata, "authorization_servers").unwrap_or_default();
    if let Some(o) = only {
        let named = clean(&issuers.join(", "), 300);
        issuers.retain(|i| i == o);
        if issuers.is_empty() {
            return Err(format!(
                "the server names {named} to sign in at, not the \"issuer\" of its settings: its client is for no other"
            ));
        }
    }
    let mut why = "the server's metadata names no authorization server".to_string();
    // One that cannot be used leaves the next to be tried; a few, as each may take a while.
    for issuer in issuers.into_iter().take(3) {
        let r = match issued(net, &issuer, false).await {
            Ok(Some(v)) => found(net, &v, issuer, resource.clone(), scopes.clone()).await,
            Ok(None) => Err(format!("the authorization server {} publishes no metadata", clean(&issuer, 200))),
            Err(e) => Err(e),
        };
        match r {
            Ok(f) => return Ok(f),
            Err(e) => why = e,
        }
    }
    Err(why)
}

/// An issuer's metadata, that says it is of that issuer: any other's is not used, whatever it holds.
async fn issued(net: &Guarded, issuer: &str, its_own: bool) -> Result<Option<Value>, String> {
    let at = net.address(issuer).map_err(|e| format!("the authorization server cannot be used: {e}"))?;
    if at.query().is_some() || at.fragment().is_some() {
        return Err("the authorization server's name is not an issuer's (it has a query)".into());
    }
    let read = first_of(net, &issuer_places(&at)).await;
    let Some(v) = read.map_err(|e| format!("the authorization server's metadata could not be read: {e}"))? else {
        return Ok(None);
    };
    let says = text(&v, "issuer").unwrap_or_default();
    // An address made here from the server's own has no slash that the issuer could have given.
    let same = says == issuer || (its_own && says.strip_suffix('/') == Some(issuer));
    if !same {
        return Err(format!(
            "the authorization server {} says it is another ({}): not used",
            clean(issuer, 200),
            clean(&says, 200)
        ));
    }
    Ok(Some(v))
}

async fn found(
    net: &Guarded,
    v: &Value,
    issuer: String,
    resource: String,
    scopes: Vec<String>,
) -> Result<Found, String> {
    // What the metadata says, not what the server's address made of it: what the browser brings back is held to it.
    let issuer = text(v, "issuer").unwrap_or(issuer);
    if !texts(v, "code_challenge_methods_supported").is_some_and(|m| m.iter().any(|m| m == "S256")) {
        return Err("the authorization server does not say it takes PKCE with S256, which a sign-in needs".into());
    }
    let endpoint = |key: &str| -> Result<Option<String>, String> {
        let Some(at) = text(v, key) else { return Ok(None) };
        net.address(&at).map(|u| Some(u.to_string())).map_err(|e| format!("its {key} cannot be used: {e}"))
    };
    let authorize = text(v, "authorization_endpoint").ok_or("the authorization server names no page to sign in at")?;
    let authorize =
        net.address_to_open(&authorize).await.map_err(|e| format!("its authorization_endpoint cannot be used: {e}"))?;
    Ok(Found {
        resource,
        issuer,
        authorize,
        token: endpoint("token_endpoint")?.ok_or("the authorization server names no token endpoint")?,
        register: endpoint("registration_endpoint")?,
        // Not needed to sign in: one that cannot be used is as none.
        revoke: endpoint("revocation_endpoint").unwrap_or_default(),
        scopes,
        known_scopes: texts(v, "scopes_supported").unwrap_or_default(),
        methods: texts(v, "token_endpoint_auth_methods_supported"),
        refreshes: texts(v, "grant_types_supported").is_none_or(|g| g.iter().any(|g| g == "refresh_token")),
        names_itself: v.get("authorization_response_iss_parameter_supported").and_then(Value::as_bool) == Some(true),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).expect("url")
    }

    #[test]
    fn metadata_is_looked_for_where_the_specification_says_in_its_order() {
        assert_eq!(
            resource_places(&url("https://h.test/public/mcp?x=1")),
            [
                "https://h.test/.well-known/oauth-protected-resource/public/mcp",
                "https://h.test/.well-known/oauth-protected-resource"
            ]
        );
        assert_eq!(resource_places(&url("https://h.test")), ["https://h.test/.well-known/oauth-protected-resource"]);
        assert_eq!(
            issuer_places(&url("https://a.test/tenant1")),
            [
                "https://a.test/.well-known/oauth-authorization-server/tenant1",
                "https://a.test/.well-known/openid-configuration/tenant1",
                "https://a.test/tenant1/.well-known/openid-configuration"
            ]
        );
        assert_eq!(issuer_places(&url("https://a.test/")).len(), 2);
    }

    #[test]
    fn a_resource_is_the_server_or_a_path_above_it() {
        let s = url("https://h.test/a/mcp");
        for ok in [
            "https://h.test/a/mcp",
            "https://h.test/a/mcp/",
            "https://h.test/a",
            "https://h.test",
            "https://H.test:443/",
        ] {
            assert!(is_of(ok, &s), "{ok}");
        }
        for no in [
            "https://other.test/a/mcp",
            "http://h.test/a/mcp",
            "https://h.test/a/mc",
            "https://h.test/a/mcp/b",
            "https://h.test/#x",
            "https://h.test/?q",
            "x",
        ] {
            assert!(!is_of(no, &s), "{no}");
        }
    }

    #[test]
    fn a_servers_words_are_shown_on_one_line_without_what_moves_the_cursor() {
        assert_eq!(clean("a\u{1b}[2Jb\nc\u{202e}d", 6), "a[2Jbc");
    }
}
