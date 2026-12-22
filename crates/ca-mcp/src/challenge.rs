//! What a server's `WWW-Authenticate` says of the sign-in it wants (RFC 6750 and RFC 9728): the one place it is read.

/// A `Bearer` challenge's words, those Code Arena acts on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Challenge {
    /// Where the server's protected-resource metadata is.
    pub resource_metadata: Option<String>,
    /// The scopes the request needed, as the server wrote them.
    pub scope: Option<String>,
    pub error: Option<String>,
}

impl Challenge {
    /// The `Bearer` challenge among those of the header's values; none when there is none.
    pub fn of<'a>(values: impl IntoIterator<Item = &'a str>) -> Option<Challenge> {
        let mut found: Option<Challenge> = None;
        for value in values {
            let mut bearer = false;
            let mut rest = value.trim_start_matches([' ', '\t', ',']);
            while !rest.is_empty() {
                let end = rest.find([' ', '\t', ',', '=']).unwrap_or(rest.len());
                let (name, after) = rest.split_at(end);
                match after.trim_start_matches([' ', '\t']).strip_prefix('=') {
                    // A name with a value is a parameter of the scheme before it.
                    Some(v) => {
                        let (text, after) = value_of(v.trim_start_matches([' ', '\t']));
                        if bearer && let Some(c) = &mut found {
                            let slot = match name.to_ascii_lowercase().as_str() {
                                "resource_metadata" => Some(&mut c.resource_metadata),
                                "scope" => Some(&mut c.scope),
                                "error" => Some(&mut c.error),
                                _ => None,
                            };
                            if let Some(slot) = slot {
                                slot.get_or_insert(text);
                            }
                        }
                        rest = after;
                    }
                    None => {
                        bearer = name.eq_ignore_ascii_case("bearer");
                        if bearer {
                            found.get_or_insert_default();
                        }
                        rest = after;
                    }
                }
                rest = rest.trim_start_matches([' ', '\t', ',']);
            }
        }
        found
    }

    /// The token was good, and allows less than the request needed.
    pub fn wants_more(&self) -> bool {
        self.error.as_deref() == Some("insufficient_scope")
    }
}

/// A parameter's value, quoted or not, and what follows it.
fn value_of(s: &str) -> (String, &str) {
    let Some(quoted) = s.strip_prefix('"') else {
        let end = s.find([' ', '\t', ',']).unwrap_or(s.len());
        return (s[..end].to_string(), &s[end..]);
    };
    let mut out = String::new();
    let mut escaped = false;
    for (i, c) in quoted.char_indices() {
        match c {
            _ if escaped => {
                out.push(c);
                escaped = false;
            }
            '\\' => escaped = true,
            '"' => return (out, &quoted[i + 1..]),
            c => out.push(c),
        }
    }
    (out, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bearer_challenge_is_read_among_others() {
        let c = Challenge::of([
            r#"Basic realm="scope=no, error=no""#,
            r#"Bearer realm="a, \"b\"", error="invalid_token" , resource_metadata="https://h.test/.well-known/x?a=b", scope="files:read files:write", DPoP algs="ES256", scope="other""#,
        ])
        .expect("bearer");
        assert_eq!(c.resource_metadata.as_deref(), Some("https://h.test/.well-known/x?a=b"));
        assert_eq!(c.scope.as_deref(), Some("files:read files:write"));
        assert!(!c.wants_more());
        assert_eq!(Challenge::of(["Basic realm=x"]), None);
        assert_eq!(Challenge::of(["bearer"]), Some(Challenge::default()));
        assert!(Challenge::of(["Bearer error=insufficient_scope, scope=a"]).is_some_and(|c| c.wants_more()));
    }

    #[test]
    fn a_broken_challenge_ends_the_reading_and_nothing_else() {
        for bad in ["Bearer scope=\"never closed", "=", "Bearer =,=,\"", ",,,", "Bearer scope=\"a\\", "é=ü, Bearer"] {
            let _ = Challenge::of([bad]);
        }
        assert_eq!(Challenge::of(["Bearer scope=\"open"]).and_then(|c| c.scope).as_deref(), Some("open"));
    }
}
