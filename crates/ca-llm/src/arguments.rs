//! A tool call's arguments as a model wrote them: read as JSON, mending what models get wrong, and as they are sent back
//! with the history.

use std::borrow::Cow;

use serde_json::{Map, Value, json};

/// The arguments of a call the model made earlier, as a server is sent them: always a JSON object. Some servers read
/// them again with every request and refuse the whole request for one that does not parse, so a single cut or broken call
/// would end the session. What reads as an object goes as it was written, byte for byte (the server's cache holds);
/// what can be mended goes mended; the rest as the one text it is, so that the model still sees what it wrote.
pub fn as_sent(text: &str) -> Cow<'_, str> {
    if text.trim().is_empty() {
        return "{}".into();
    }
    if serde_json::from_str::<Map<String, Value>>(text).is_ok() {
        return text.into();
    }
    match parse_args(text, &mut vec![]) {
        Ok(v @ Value::Object(_)) => v.to_string().into(),
        _ => json!({"not_json": text}).to_string().into(),
    }
}

/// The arguments as JSON, mending what models get wrong: a code fence, trailing commas, single quotes, Python's
/// `True`/`False`/`None`, a raw line break in a string, closing braces missing, the object sent as a string.
pub fn parse_args(text: &str, notes: &mut Vec<String>) -> Result<Value, String> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        return Ok(unwrap_string(v, notes));
    }
    let mut s = t.to_string();
    if let Some(inner) =
        s.strip_prefix("```json").or_else(|| s.strip_prefix("```")).and_then(|r| r.trim_end().strip_suffix("```"))
    {
        s = inner.trim().to_string();
        notes.push("a code fence around the arguments".into());
        if let Ok(v) = serde_json::from_str::<Value>(&s) {
            return Ok(unwrap_string(v, notes));
        }
    }
    let (repaired, quoted) = repair(&s);
    match serde_json::from_str::<Value>(&repaired) {
        Ok(v) => {
            notes.push("arguments that were not quite JSON".into());
            if quoted {
                notes.push(QUOTED.into());
            }
            Ok(unwrap_string(v, notes))
        }
        Err(e) => {
            // Where it went wrong in what the model wrote, not in what was mended of it.
            let e = serde_json::from_str::<Value>(&s).err().unwrap_or(e);
            Err(format!("{e}, around: {}", around(&s, e.line(), e.column(), 100)))
        }
    }
}

/// `"{\"path\": \"a\"}"`: the object sent as a string.
fn unwrap_string(v: Value, notes: &mut Vec<String>) -> Value {
    if let Value::String(s) = &v
        && let Ok(inner @ Value::Object(_)) = serde_json::from_str::<Value>(s)
    {
        notes.push("the arguments sent as a string".into());
        return inner;
    }
    v
}

/// The note of a repair that kept a `"` inside a string, where a string that ends there and one that goes on read the
/// same to a parser: `mend` checks the result against the tool's parameters before it runs.
pub const QUOTED: &str = "a quote inside a string";

/// The text as JSON, and whether a `"` inside a double-quoted string was kept in it.
fn repair(s: &str) -> (String, bool) {
    let mut out = String::with_capacity(s.len() + 8);
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut in_str: Option<char> = None;
    // Whether the string being read is a key of an object.
    let mut key_pos = false;
    let mut quoted = false;
    let mut stack: Vec<char> = Vec::new();
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = in_str {
            if c == '\\' && i + 1 < chars.len() {
                out.push(c);
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if c == q && (q == '\'' || continues(&chars, i, stack.last().copied(), key_pos)) {
                in_str = None;
                out.push('"');
            } else if c == '"' {
                quoted |= q == '"';
                out.push_str("\\\"");
            } else if c == '\n' {
                out.push_str("\\n");
            } else if c == '\r' {
                out.push_str("\\r");
            } else if c == '\t' {
                out.push_str("\\t");
            } else {
                out.push(c);
            }
            i += 1;
            continue;
        }
        match c {
            '"' | '\'' => {
                in_str = Some(c);
                // A key opens after `{` or `,` inside an object.
                key_pos = stack.last() == Some(&'}') && matches!(out.trim_end().chars().last(), Some('{' | ','));
                out.push('"');
            }
            '{' => {
                stack.push('}');
                out.push(c);
            }
            '[' => {
                stack.push(']');
                out.push(c);
            }
            '}' | ']' => {
                // A trailing comma before it goes.
                let trimmed = out.trim_end().len();
                if out[..trimmed].ends_with(',') {
                    out.truncate(trimmed - 1);
                }
                stack.pop();
                out.push(c);
            }
            _ if c.is_alphabetic() => {
                let word: String = chars[i..].iter().take_while(|c| c.is_alphanumeric() || **c == '_').collect();
                let mapped = match word.as_str() {
                    "True" => "true",
                    "False" => "false",
                    "None" => "null",
                    w => w,
                };
                out.push_str(mapped);
                i += word.chars().count();
                continue;
            }
            _ => out.push(c),
        }
        i += 1;
    }
    if in_str.is_some() {
        out.push('"');
    }
    let trimmed = out.trim_end().len();
    if out[..trimmed].ends_with(',') {
        out.truncate(trimmed - 1);
    }
    while let Some(close) = stack.pop() {
        out.push(close);
    }
    (out, quoted)
}

/// Whether the `"` at `at`, inside a double-quoted string, ends it: what follows reads as JSON going on. Code is the
/// usual argument with raw quotes (`print("a, b")`), and a quote that is not followed so is the string's own.
/// The quote ends the string when followed (white space aside) by the end of the text; by `}` or `]` which is itself
/// at the end or followed by a closer or a comma; by `:` when the string is a key; or by `,` and then the next
/// member (`"key":` in an object, a value in an array).
fn continues(chars: &[char], at: usize, container: Option<char>, key: bool) -> bool {
    let skip = |mut j: usize| {
        while chars.get(j).is_some_and(|c| c.is_whitespace()) {
            j += 1;
        }
        j
    };
    let j = skip(at + 1);
    match chars.get(j) {
        None => true,
        Some('}' | ']') => chars.get(skip(j + 1)).is_none_or(|c| matches!(c, '}' | ']' | ',')),
        Some(':') => key,
        Some(',') => {
            let k = skip(j + 1);
            match (container, chars.get(k)) {
                (_, None) => true,
                (Some('}'), Some('"')) => {
                    // `"key":` as a key is written: short, one line, then the colon.
                    let rest = &chars[k + 1..];
                    let end = rest.iter().take(65).position(|c| *c == '"' || *c == '\n');
                    end.is_some_and(|e| {
                        rest[e] == '"' && rest[e + 1..].iter().find(|c| !c.is_whitespace()) == Some(&':')
                    })
                }
                (Some(']'), Some(c)) => {
                    matches!(c, '"' | '{' | '[' | '-' | 't' | 'f' | 'n' | 'T' | 'F' | 'N') || c.is_ascii_digit()
                }
                _ => false,
            }
        }
        _ => false,
    }
}

/// `text`'s `limit` characters on each side of line `line`, column `column` (a JSON parser's position, 1-based).
fn around(text: &str, line: usize, column: usize, limit: usize) -> String {
    let mut at = 0;
    for (n, l) in text.split_inclusive('\n').enumerate() {
        if n + 1 == line {
            at += l.char_indices().nth(column.saturating_sub(1)).map_or(l.len(), |(b, _)| b);
            break;
        }
        at += l.len();
    }
    around_at(text, at, limit)
}

/// `text`'s `limit` characters on each side of the byte `at`, which is marked.
pub fn around_at(text: &str, at: usize, limit: usize) -> String {
    let at = at.min(text.len());
    let before: Vec<char> = text[..at].chars().rev().take(limit).collect();
    let before: String = before.into_iter().rev().collect();
    let after: String = text[at..].chars().take(limit).collect();
    format!("{before}⟨here⟩{after}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_sent_back_of_a_call_is_always_an_object() {
        for whole in [r#"{"path":"a"}"#, "{}", " { \"path\" : \"a\" } "] {
            assert!(matches!(as_sent(whole), Cow::Borrowed(t) if t == whole), "{whole}: as it was written");
        }
        assert_eq!(as_sent(""), "{}");
        assert_eq!(as_sent(" \n"), "{}");
        // Cut in the middle, a raw line break, the object sent as a string: mended.
        assert_eq!(as_sent(r#"{"path":"a","content":"one"#), r#"{"path":"a","content":"one"}"#);
        assert_eq!(as_sent("{\"content\":\"a\nb\"}"), r#"{"content":"a\nb"}"#);
        assert_eq!(as_sent(r#""{\"path\":\"a\"}""#), r#"{"path":"a"}"#);
        // What cannot be, and JSON that is no object.
        for text in ["{\"path\": <a>}", r#"{"a" "b"}"#, "[1,2]", "7", "null", "{\"a\":\"\\q\"}"] {
            let v: Value = serde_json::from_str(&as_sent(text)).expect("JSON");
            assert_eq!(v, json!({"not_json": text}));
        }
    }
}
