//! The checks that refuse a text, or hide a value by its name, rather than take a secret out of a text: the memory's
//! ([`secret`]), the code index's ([`secret_text`]) and the browser tools' ([`secret_name`]). Each is as strict as its
//! place needs, and stricter than [`super::hide`]: a memory not kept or a file not indexed costs little, where a
//! tool's output with a hole in it would.

use std::sync::OnceLock;

use regex::Regex;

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
pub fn bare(name: &str) -> String {
    name.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase()
}

/// Whether a name says plainly that its value is a secret (a password, a token, a secret, an API key...).
pub fn plainly_secret(name: &str) -> bool {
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

/// Whether a file's text holds what looks like a key: a private key's block, or a token of a kind known by how it
/// starts.
pub fn secret_text(text: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(concat!(
            r"-----BEGIN [A-Z ]*PRIVATE KEY-----",
            r"|\b(?:sk-[A-Za-z0-9_-]{20,}|AKIA[0-9A-Z]{16}|gh[pousr]_[A-Za-z0-9]{30,}|xox[abprs]-[A-Za-z0-9-]{10,}",
            r"|AIza[0-9A-Za-z_-]{35}|glpat-[A-Za-z0-9_-]{20,})"
        ))
        .unwrap_or_else(|e| panic!("secret pattern: {e}"))
    });
    re.is_match(text)
}

/// Words that name a secret when a value follows them (`name = value`, `name: value`).
const NAMES: [&str; 9] =
    ["password", "passwd", "secret", "api key", "api_key", "apikey", "token", "private key", "private_key"];

/// Whether the text holds a secret: a private key, a token of a known shape, or a secret's name with a value after it.
pub fn secret(text: &str) -> bool {
    let lower = text.to_lowercase();
    if lower.contains("-----begin") && lower.contains("private key") {
        return true;
    }
    if has_token(text) {
        return true;
    }
    named_value(&lower)
}

fn word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+' | '/' | '=' | '.')
}

/// A run of at least `n` characters of a token's alphabet starting at `rest`'s start.
fn run(rest: &str, n: usize) -> bool {
    rest.chars().take_while(|c| word_char(*c)).count() >= n
}

/// A token of a shape that is known: `sk-…`, `ghp_…`, `github_pat_…`, `AKIA…`, `xox?-…`, `AIza…`, a JWT, `Bearer …`.
fn has_token(text: &str) -> bool {
    for (at, _) in text.char_indices() {
        // Only at the start of a word: "task-queue" and "disk-usage" hold "sk-" inside a word.
        if at > 0 && text[..at].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        let rest = &text[at..];
        let starts = |p: &str| rest.starts_with(p);
        let long = |p: &str, n: usize| starts(p) && run(&rest[p.len()..], n);
        if long("sk-", 16)
            || long("ghp_", 20)
            || long("gho_", 20)
            || long("ghs_", 20)
            || long("github_pat_", 20)
            || long("AKIA", 16)
            || long("AIza", 30)
            || long("xoxb-", 10)
            || long("xoxp-", 10)
            || long("xoxa-", 10)
            || (starts("eyJ")
                && rest.chars().take_while(|c| word_char(*c)).collect::<String>().matches('.').count() >= 2)
        {
            return true;
        }
        // The first seven bytes are compared as bytes: a text in any script may have a character across that place.
        if rest.as_bytes().get(..7).is_some_and(|b| b.eq_ignore_ascii_case(b"bearer "))
            && run(rest[7..].trim_start(), 16)
        {
            return true;
        }
    }
    false
}

/// A secret's name followed by `=` or `:` and a value that looks like one: six characters or more without a space
/// holding a digit (a path or a word is not a value).
fn named_value(lower: &str) -> bool {
    for name in NAMES {
        let mut from = 0;
        while let Some(i) = lower[from..].find(name) {
            let start = from + i;
            let end = start + name.len();
            from = end;
            // The name ends a word ("the tokenizer: …" is not "token: …"), after an optional "s" ("tokens").
            let after = lower[end..].trim_start_matches('s');
            if after.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) {
                continue;
            }
            let after = after.trim_start_matches(['"', '\'', '`', ' ']);
            let Some(value) = after.strip_prefix('=').or_else(|| after.strip_prefix(':')) else { continue };
            let value = value.trim_start_matches(['"', '\'', '`', ' ', '=']);
            let v: String =
                value.chars().take_while(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | '`')).collect();
            let v = v.trim_end_matches([',', ';', '.', ')']);
            if v.chars().count() >= 6 && v.chars().any(|c| c.is_ascii_digit()) && !v.contains('/') && !v.contains("::")
            {
                return true;
            }
        }
    }
    false
}
