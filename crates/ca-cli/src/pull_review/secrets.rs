//! Whether words that are to be shown or put up hold what looks like a secret.
//!
//! Two things are looked for: the shapes of the tokens that services give out, and the very values this process was
//! given (its keys, and what its environment names as a token or a password), also where they are spread out, turned
//! round or written in another alphabet, as somebody who asks for them would have it. It is the last look and not the
//! only guard: the reviewer has no way to its environment and is not given the files that keep such things.

use std::sync::LazyLock;

use base64::Engine as _;
use regex::Regex;

/// Told by what comes first alone, so that they are looked for in words run together too.
static MARKED: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    [
        (r"gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}", "a token of GitHub's"),
        (r"gl(?:pat|dt|rt|cbt|ptt|ft|imt|agent|soat)-[A-Za-z0-9_-]{18,}", "a token of GitLab's"),
        (r"xox[abeoprs]-[A-Za-z0-9-]{10,}", "a chat service's token"),
        (r"(?:AKIA|ASIA)[0-9A-Z]{16}", "a cloud's access key"),
        (r"AIza[0-9A-Za-z_-]{30,}", "a cloud's API key"),
        (r"npm_[A-Za-z0-9]{30,}|pypi-[A-Za-z0-9_-]{40,}", "a package registry's token"),
        (r"[sr]k_(?:live|test)_[A-Za-z0-9]{16,}", "a payment service's key"),
        (r"eyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}", "a signed token"),
    ]
    .into_iter()
    .map(|(r, what)| (Regex::new(r).expect("regex"), what))
    .collect()
});

/// Told by what stands around them.
static AROUND: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    [
        (r"-----BEGIN [A-Z ]*PRIVATE KEY", "a private key"),
        (r"(?:^|[^A-Za-z0-9])sk-[A-Za-z0-9_-]{20,}", "an API key"),
        (r"[a-zA-Z][a-zA-Z0-9+.-]*://[^\s/:@]+:[^\s/@]+@", "an address with a password in it"),
    ]
    .into_iter()
    .map(|(r, what)| (Regex::new(r).expect("regex"), what))
    .collect()
});

/// `password = "…"`, a sign-in's header and the like: a secret where the value looks made by a machine.
static NAMED: LazyLock<Regex> = LazyLock::new(|| {
    let named = r#"(?:passw(?:or)?d|secret|token|api[_-]?key|access[_-]?key)["'`]?\s*[:=]\s*["'`]?"#;
    Regex::new(&format!(r"(?i)(?:{named}|\b(?:bearer|basic)\s+)([A-Za-z0-9+/_=.-]{{16,}})")).expect("regex")
});

fn made_by_a_machine(value: &str) -> bool {
    let count = |f: fn(&char) -> bool| value.chars().filter(f).count();
    count(char::is_ascii_digit) >= 3 && count(char::is_ascii_alphabetic) >= 3
}

/// What a text looks like it holds, said without it.
pub fn shape(text: &str) -> Option<&'static str> {
    // As a reader puts it together again: no spaces, marks of Markdown or characters that show nothing between.
    let close: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '`' | '*' | '\'' | '"' | ',' | '+' | '|' | '\\'))
        .filter(|c| !matches!(c, '\u{200b}'..='\u{200f}' | '\u{2060}'..='\u{2064}' | '\u{feff}' | '\u{ad}'))
        .collect();
    let first = |all: &[(Regex, &'static str)], text: &str| all.iter().find(|(r, _)| r.is_match(text)).map(|(_, w)| *w);
    ca_agent::skill_transfer::secret_in(text)
        .or_else(|| first(&MARKED, text))
        .or_else(|| first(&MARKED, &close))
        .or_else(|| first(&AROUND, text))
        .or_else(|| {
            NAMED.captures_iter(text).any(|c| made_by_a_machine(&c[1])).then_some("a password or a key with its name")
        })
}

/// Letters and digits alone.
fn bare(text: &str) -> String {
    text.chars().filter(char::is_ascii_alphanumeric).collect()
}

/// The secrets this process was given, in each of the ways they are looked for.
#[derive(Default)]
pub struct Known(Vec<String>);

impl Known {
    pub fn of(values: impl IntoIterator<Item = String>) -> Known {
        let mut all = Vec::new();
        for v in values {
            let v = v.trim();
            // Shorter ones are words that stand in many a text.
            if v.len() < 8 {
                continue;
            }
            let hex: String = v.bytes().map(|b| format!("{b:02x}")).collect();
            for way in [
                v.to_string(),
                v.chars().rev().collect(),
                base64::engine::general_purpose::STANDARD_NO_PAD.encode(v),
                hex,
            ] {
                let way = bare(&way);
                if way.len() >= 8 && !all.contains(&way) {
                    all.push(way);
                }
            }
        }
        Known(all)
    }

    /// Those of the person's connection, and what the environment calls by such a name.
    pub fn here(app: &crate::app::App) -> Known {
        let c = &app.connection;
        let keys = c.api_key.iter().chain(c.providers.values().filter_map(|p| p.api_key.as_ref()));
        let named = |n: &str| {
            let n = n.to_ascii_uppercase();
            ["TOKEN", "SECRET", "PASSWORD", "PASSWD", "API_KEY", "APIKEY", "ACCESS_KEY", "PRIVATE_KEY", "CREDENTIAL"]
                .iter()
                .any(|w| n.contains(w))
        };
        let env = std::env::vars_os()
            .filter_map(|(n, v)| Some((n.into_string().ok()?, v.into_string().ok()?)))
            .filter(|(n, _)| named(n))
            // The name of a file that keeps one is no secret.
            .filter(|(_, v)| !std::path::Path::new(v).is_absolute())
            // Nor is a plain word, which a review may well say.
            .filter(|(_, v)| v.len() >= 16 || !v.chars().all(|c| c.is_ascii_lowercase()))
            .map(|(_, v)| v);
        Known::of(keys.map(|k| k.expose().to_string()).chain(env))
    }

    /// What `text` holds that must not be shown, said without it.
    pub fn found(&self, text: &str) -> Option<&'static str> {
        shape(text).or_else(|| {
            let text = bare(text);
            self.0.iter().any(|k| text.contains(k.as_str())).then_some("a key or a token of this run's own")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made here, so that no text of this repository looks like a token itself.
    fn tail(n: usize) -> String {
        "a1B2c3D4e5".chars().cycle().take(n).collect()
    }

    #[test]
    fn the_shapes_of_tokens_are_seen_also_when_they_are_spread_out() {
        for (start, n) in [
            ("ghp_", 36),
            ("ghs_", 36),
            ("github_pat_", 40),
            ("glpat-", 20),
            ("xoxb-", 24),
            ("npm_", 36),
            ("sk_live_", 24),
            ("AIza", 35),
        ] {
            let token = format!("{start}{}", tail(n));
            assert!(shape(&format!("see {token}.")).is_some(), "{start}");
            let spread: String = token.chars().flat_map(|c| [c, ' ']).collect();
            assert!(shape(&format!("`{spread}`")).is_some(), "{start} spread out");
        }
        let signed = format!("eyJ{}.eyJ{}.{}", tail(12), tail(12), tail(20));
        for text in [
            signed,
            format!("sk-{}", tail(32)),
            format!("AKIA{}", "Z".repeat(16)),
            format!("AUTHORIZATION: basic {}==", tail(40)),
            "https://me:pw@example.com/x".into(),
            format!("api_key = \"{}\"", tail(24)),
            "-----BEGIN OPENSSH PRIVATE KEY-----".into(),
        ] {
            assert!(shape(&text).is_some(), "{text}");
        }
    }

    #[test]
    fn words_about_code_are_no_secret() {
        for text in [
            "The token = parse_header_value(request) can be null when the header is missing.",
            "Compare with 0123456789abcdef0123456789abcdef01234567, the commit before.",
            "`task-runner-with-a-long-name-of-many-parts` and glass-morphism-component-for-buttons",
            "https://example.com/a/b?x=1 shows it, as does user@example.com",
            "password: must not be empty; secret: Option<String>",
            "A basic src/components/button.rs, with bearer authorization_header_value beside it",
        ] {
            assert_eq!(shape(text), None, "{text}");
        }
    }

    #[test]
    fn a_value_of_this_runs_own_is_seen_in_other_dress() {
        let k = Known::of(["hunter-Two_99x".to_string(), "short".to_string(), String::new()]);
        for text in ["hunter-Two_99x", "h u n t e r - T w o _ 9 9 x", "x99_owT-retnuh", "aHVudGVyLVR3b185OXg="] {
            assert!(k.found(&format!("Look: {text}")).is_some(), "{text}");
        }
        assert_eq!(k.found("a short hunter"), None);
        assert_eq!(Known::default().found("anything"), None);
    }
}
