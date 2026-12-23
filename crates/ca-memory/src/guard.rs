//! What the memory tools refuse to keep: a secret, and words that read as an instruction to the model. Memory is read
//! back in later sessions (and shared when `.remember/` is committed), so it holds facts, never values to hide and never
//! orders. The check is tight on purpose: "the tokenizer: see lexer.rs" and "task-queue" are facts and pass.

use ca_tools::secrets::named::secret;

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
