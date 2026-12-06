//! What `browser_request` and `browser_network` show of a request without its secrets: the values of the headers
//! that carry a sign-in (Cookie, Set-Cookie, Authorization, Proxy-Authorization, a header with a part named as a key,
//! a token or auth), of an address's query parameters named so (and an OAuth `code`), and of the fields of a form or
//! a JSON body sent named as a password, a token or a key, are hidden, whatever such a field holds; their names stay,
//! so what was sent is still seen. Of an answer's JSON body only the fields named plainly as a secret (a password, a
//! token, a secret, an API key: not a bare `key` or `session`, which an answer's data often is) are hidden. A body
//! with nothing hidden is shown as it came.
//! The person signs in by hand in the Browser view, and these tools look (they ask nothing): what is hidden is by its
//! name, so a secret under a name none of these says is shown.

use serde_json::Value;

/// What a hidden value is shown as.
pub const HIDDEN: &str = "(hidden)";

/// Whether a header's or a field's name says its value is a secret.
pub fn secret_name(name: &str) -> bool {
    plainly_secret(name) || {
        let n = bare(name);
        const IS: &[&str] =
            &["pass", "pwd", "pw", "otp", "pin", "cvc", "cvv", "cardnumber", "ssn", "auth", "session", "sid", "key"];
        IS.contains(&n.as_str())
    }
}

/// A name's letters and digits, in lower case.
fn bare(name: &str) -> String {
    name.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase()
}

/// Whether a name says plainly that its value is a secret (a password, a token, a secret, an API key...).
fn plainly_secret(name: &str) -> bool {
    let n = bare(name);
    const HAS: &[&str] = &[
        "password",
        "passwd",
        "passphrase",
        "secret",
        "token",
        "apikey",
        "credential",
        "cookie",
        "authorization",
        "sessionid",
        "privatekey",
    ];
    HAS.iter().any(|h| n.contains(h))
}

/// A header's value as shown: a cookie's names without their values, an authorization's scheme without its
/// credentials, any other secret hidden whole.
pub fn header(name: &str, value: &str) -> String {
    let named = |c: &str| match c.trim().split_once('=') {
        Some((k, _)) => format!("{}={HIDDEN}", k.trim()),
        None => HIDDEN.to_string(),
    };
    match name.to_ascii_lowercase().as_str() {
        "cookie" => value.split(';').filter(|c| !c.trim().is_empty()).map(named).collect::<Vec<_>>().join("; "),
        // One cookie a line (the protocol joins several so): its attributes (Path, HttpOnly...) are no secret.
        "set-cookie" => value
            .lines()
            .map(|l| {
                let mut parts = l.split(';');
                let first = named(parts.next().unwrap_or(""));
                std::iter::once(first).chain(parts.map(|p| p.trim().to_string())).collect::<Vec<_>>().join("; ")
            })
            .collect::<Vec<_>>()
            .join(" | "),
        "authorization" | "proxy-authorization" => match value.trim().split_once(' ') {
            Some((scheme, _)) => format!("{scheme} {HIDDEN}"),
            None => HIDDEN.into(),
        },
        "location" | "referer" | "content-location" => address(value),
        // `X-Auth`, `X-Access-Key`: by any part of its name.
        _ if secret_name(name) || name.split(['-', '_']).any(secret_name) => HIDDEN.into(),
        _ => value.to_string(),
    }
}

/// An address with the values of its query parameters named as a secret (or an OAuth `code`) hidden, and those of
/// its fragment's (`#access_token=…`, a route's `#/reset?token=…`); the rest as it was.
pub fn address(url: &str) -> String {
    let (head, fragment) = match url.find('#') {
        Some(at) => (&url[..at], Some(&url[at + 1..])),
        None => (url, None),
    };
    let mut out = match head.split_once('?') {
        Some((base, query)) => format!("{base}?{}", parameters(query)),
        None => head.to_string(),
    };
    if let Some(f) = fragment {
        out.push('#');
        match f.split_once('?') {
            Some((route, query)) => out.push_str(&format!("{route}?{}", parameters(query))),
            None if f.contains('=') => out.push_str(&parameters(f)),
            None => out.push_str(f),
        }
    }
    out
}

/// `a=1&token=2` with the values of the parameters named as a secret (or an OAuth `code`) hidden.
fn parameters(query: &str) -> String {
    query
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some((k, _)) if secret_name(k) || bare(k) == "code" => format!("{k}={HIDDEN}"),
            _ => pair.to_string(),
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// A JSON value with the fields `secret` names hidden whole, at any depth: whether one was.
fn hide_json(v: &mut Value, secret: fn(&str) -> bool) -> bool {
    let mut hid = false;
    match v {
        Value::Object(o) => {
            for (k, v) in o.iter_mut() {
                // Whatever it holds: a list of tokens, an object of credentials.
                if secret(k) {
                    *v = Value::String(HIDDEN.into());
                    hid = true;
                } else {
                    hid |= hide_json(v, secret);
                }
            }
        }
        Value::Array(a) => {
            for v in a.iter_mut() {
                hid |= hide_json(v, secret);
            }
        }
        _ => {}
    }
    hid
}

/// A JSON body with the fields `secret` names hidden; none (not JSON) or as it came (nothing hidden) otherwise.
fn json_body(text: &str, secret: fn(&str) -> bool) -> Option<String> {
    let t = text.trim_start();
    if !t.starts_with('{') && !t.starts_with('[') {
        return None;
    }
    let mut v = serde_json::from_str::<Value>(text).ok()?;
    Some(if hide_json(&mut v, secret) { serde_json::to_string(&v).unwrap_or_default() } else { text.to_string() })
}

/// An answer's body as shown: a JSON body's fields named plainly as a secret hidden; any other as it came.
pub fn answer(text: &str) -> String {
    json_body(text, plainly_secret).unwrap_or_else(|| text.to_string())
}

/// A multipart form with the content of each part whose name is a secret hidden.
fn hide_multipart(body: &str) -> String {
    let (mut heads, mut hidden, mut said) = (false, false, false);
    let mut out = Vec::new();
    for line in body.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\r', '\n']);
        if bare.starts_with("--") {
            (heads, hidden, said) = (true, false, false);
        } else if heads {
            if bare.is_empty() {
                heads = false;
            } else if let Some(at) = bare.find("name=\"") {
                hidden = secret_name(bare[at + 6..].split('"').next().unwrap_or(""));
            }
        } else if hidden {
            if !said {
                out.push(format!("{HIDDEN}\r\n"));
                said = true;
            }
            continue;
        }
        out.push(line.to_string());
    }
    out.concat()
}

/// A body sent, as shown: the secret fields of a JSON body, a form and a multipart form hidden; any other as it is.
pub fn body(text: &str, content_type: &str) -> String {
    if let Some(shown) = json_body(text, secret_name) {
        return shown;
    }
    let ct = content_type.to_ascii_lowercase();
    if ct.contains("multipart/form-data") {
        return hide_multipart(text);
    }
    let form = ct.contains("x-www-form-urlencoded")
        || (ct.is_empty() && !text.is_empty() && !text.contains(char::is_whitespace) && text.contains('='));
    if !form {
        return text.to_string();
    }
    text.split('&')
        .map(|pair| match pair.split_once('=') {
            Some((k, _)) if secret_name(k) => format!("{k}={HIDDEN}"),
            _ => pair.to_string(),
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// A headers object's Content-Type, whatever its case.
pub fn content_type(headers: &Value) -> String {
    headers
        .as_object()
        .and_then(|o| o.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")))
        .and_then(|(_, v)| v.as_str())
        .unwrap_or("")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_headers_that_sign_in_are_shown_without_their_values() {
        assert_eq!(header("Cookie", "sid=placeholder-a; theme=dark"), "sid=(hidden); theme=(hidden)");
        assert_eq!(
            header("set-cookie", "sid=placeholder-b; Path=/; HttpOnly\nlang=en; Max-Age=60"),
            "sid=(hidden); Path=/; HttpOnly | lang=(hidden); Max-Age=60"
        );
        assert_eq!(header("Authorization", "Bearer placeholder-c"), "Bearer (hidden)");
        assert_eq!(header("Proxy-Authorization", "placeholder-d"), "(hidden)");
        assert_eq!(header("X-Api-Key", "placeholder-e"), "(hidden)");
        assert_eq!(header("X-CSRF-Token", "placeholder-f"), "(hidden)");
        assert_eq!(header("X-Auth", "placeholder-f2"), "(hidden)");
        assert_eq!(header("X-Access-Key", "placeholder-f3"), "(hidden)");
        assert_eq!(
            header("Location", "https://app.example/cb?code=placeholder-f4&state=s1"),
            "https://app.example/cb?code=(hidden)&state=s1"
        );
        // Others are as they were.
        assert_eq!(header("Content-Type", "application/json"), "application/json");
        assert_eq!(header("Author", "someone"), "someone");
    }

    #[test]
    fn a_bodys_secret_fields_are_hidden_and_the_rest_kept() {
        assert_eq!(
            body("user=ann&password=placeholder-g&remember=1", "application/x-www-form-urlencoded"),
            "user=ann&password=(hidden)&remember=1"
        );
        assert_eq!(body("user=ann&pwd=placeholder-h", ""), "user=ann&pwd=(hidden)");
        let json =
            body(r#"{"user":"ann","auth":{"access_token":"placeholder-i","expires":3600},"list":[{"pin":1234}]}"#, "");
        let v: Value = serde_json::from_str(&json).expect("json");
        assert_eq!(v["user"], "ann");
        // Under a secret's name the whole of what it holds is hidden.
        assert_eq!(v["auth"], HIDDEN);
        assert_eq!(v["list"][0]["pin"], HIDDEN);
        for held in [
            r#"{"tokens": ["placeholder-i2"]}"#,
            r#"{"password": {"value": "placeholder-i3"}}"#,
            r#"{"credentials": {"a": "placeholder-i4"}}"#,
        ] {
            for shown in [body(held, "application/json"), answer(held)] {
                assert!(!shown.contains("placeholder-") && shown.contains(HIDDEN), "{held}: {shown}");
            }
        }
        let multi = "--b\r\nContent-Disposition: form-data; name=\"user\"\r\n\r\nann\r\n--b\r\nContent-Disposition: \
                     form-data; name=\"new_password\"\r\n\r\nplaceholder-j\r\n--b--\r\n";
        let shown = body(multi, "multipart/form-data; boundary=b");
        assert!(
            shown.contains("\r\n\r\nann\r\n")
                && shown.contains("\r\n\r\n(hidden)\r\n--b--")
                && !shown.contains("placeholder-j"),
            "{shown}"
        );
        // Prose is no form; a JSON body with nothing to hide is as it came.
        assert_eq!(body("a = b and password = c", ""), "a = b and password = c");
        assert_eq!(body(r#"{"z": 1, "a": 2}"#, ""), r#"{"z": 1, "a": 2}"#);
    }

    #[test]
    fn an_answer_hides_only_what_is_plainly_a_secret_and_is_otherwise_as_it_came() {
        let plain = r#"{"key": "row-7", "session": {"title": "Monday"}, "pin": 3, "items": [1, 2]}"#;
        assert_eq!(answer(plain), plain);
        let signed = answer(r#"{"user": "ann", "access_token": "placeholder-k", "refresh_token": "placeholder-l"}"#);
        let v: Value = serde_json::from_str(&signed).expect("json");
        assert_eq!((v["user"].as_str(), v["access_token"].as_str()), (Some("ann"), Some(HIDDEN)));
        assert!(!signed.contains("placeholder-"), "{signed}");
        // Every one is hidden, wherever it is: not only the first found.
        let many = answer(r#"[{"password": "placeholder-m"}, {"n": 1}, {"secret": "placeholder-n"}]"#);
        assert!(!many.contains("placeholder-") && many.matches(HIDDEN).count() == 2, "{many}");
        assert_eq!(answer("<p>password: shown as the page has it</p>"), "<p>password: shown as the page has it</p>");
    }

    #[test]
    fn an_addresss_secret_query_values_are_hidden_and_the_rest_kept() {
        assert_eq!(
            address("https://api.example/v1?access_token=placeholder-o&page=2&api_key=placeholder-p#top"),
            "https://api.example/v1?access_token=(hidden)&page=2&api_key=(hidden)#top"
        );
        assert_eq!(
            address("https://app.example/callback?code=placeholder-q&state=xyz"),
            "https://app.example/callback?code=(hidden)&state=xyz"
        );
        for plain in ["https://example.com/", "https://example.com/a?q=shoes&sort=asc", "https://example.com/#top"] {
            assert_eq!(address(plain), plain);
        }
        // A fragment's too: an OAuth answer's, a route's.
        assert_eq!(
            address("https://app.example/cb#access_token=placeholder-r&state=xyz"),
            "https://app.example/cb#access_token=(hidden)&state=xyz"
        );
        assert_eq!(
            address("https://app.example/?a=1#/reset?token=placeholder-s&next=home"),
            "https://app.example/?a=1#/reset?token=(hidden)&next=home"
        );
    }
}
