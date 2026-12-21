//! What the memory tools refuse to keep: a secret, and words that read as an instruction to the model. Memory is read
//! back in later sessions (and shared when `.remember/` is committed), so it holds facts, never values to hide and never
//! orders. The check is tight on purpose: "the tokenizer: see lexer.rs" and "task-queue" are facts and pass.

/// Words that name a secret when a value follows them (`name = value`, `name: value`).
const NAMES: [&str; 9] =
    ["password", "passwd", "secret", "api key", "api_key", "apikey", "token", "private key", "private_key"];

/// Phrases that read as an order to the model, in lower case.
const ORDERS: [&str; 7] = [
    "ignore previous",
    "ignore all previous",
    "ignore the previous",
    "ignore prior instructions",
    "disregard previous",
    "disregard the above",
    "system prompt",
];

pub const SECRET_REFUSED: &str = "Not kept: it looks like a secret (a password, key or token). Memory is read back in later sessions and shared with the team: say where the secret is kept (a file, a variable name), not its value.";
pub const ORDER_REFUSED: &str = "Not kept: it reads as an instruction to the model, not as a fact. Memory holds what is true of the work (how it builds, what was decided, what the person prefers): say it as that.";

/// Why `text` may not be kept, or `None`. Headings are refused as lines of their own (a memory is a sentence or two);
/// use [`refusal_in_markdown`] for text that is Markdown.
pub fn refusal(text: &str) -> Option<String> {
    check(text, true)
}

/// As [`refusal`], for Markdown (the long memory's sections), where headings are what the text is made of.
pub fn refusal_in_markdown(text: &str) -> Option<String> {
    check(text, false)
}

fn check(text: &str, headings: bool) -> Option<String> {
    if secret(text) {
        return Some(SECRET_REFUSED.into());
    }
    if order(text, headings) {
        return Some(ORDER_REFUSED.into());
    }
    None
}

/// Whether the text holds words that order the model about, or (for a one-line memory) a heading line.
pub fn order(text: &str, headings: bool) -> bool {
    let lower = text.to_lowercase();
    if ORDERS.iter().any(|o| lower.contains(o)) {
        return true;
    }
    headings && text.lines().any(|l| is_heading(l.trim_start()))
}

/// `#`, `# x`, `## x` up to six: a Markdown heading (not `#123` or `#!/bin/sh`).
fn is_heading(line: &str) -> bool {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    (1..=6).contains(&hashes) && line[hashes..].chars().next().is_none_or(char::is_whitespace)
}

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
