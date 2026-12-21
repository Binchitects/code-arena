//! A skill's declared parameters and the filling of its body.
//!
//! The front matter may declare `parameters:` as a list, each entry an inline map
//! (`- { name: topic, description: "what", required: false, default: "this change" }`), a block map, or just a name.
//! The generic front-matter reader flattens nested keys, so parameters are read here from the raw lines.
//!
//! A body is filled from what the person (or the model) gave after the skill's name:
//! - `{{name}}` for a declared parameter. With one parameter it takes the whole argument text; with several, only
//!   `name=value` (a value with spaces in quotes) fills one. A parameter nothing filled takes its declared `default:`,
//!   else [`NOT_GIVEN`]. A `{{...}}` that is no declared parameter (a CI file's `${{ secrets.X }}`) is left alone.
//! - `$ARGUMENTS[N]` (0-based word), then `$ARGUMENTS` (all of it), `$1` .. `$9` (1-based words).
//! - `${SKILL_DIR}`: the skill's folder.
//! - A body that uses none of the argument placeholders gets the arguments after it.

use std::collections::BTreeMap;
use std::path::Path;

/// What a parameter nothing filled says, when it has no default.
pub const NOT_GIVEN: &str = "(not given: infer it or ask)";

/// One declared parameter.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Param {
    pub name: String,
    pub description: String,
    pub required: bool,
    pub default: Option<String>,
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The lines between the `---` fences at a file's start.
pub(crate) fn head_of(text: &str) -> Option<&str> {
    let t = text.trim_start_matches('\u{feff}');
    let rest = t.strip_prefix("---")?.trim_start_matches(['\r', '\n']);
    let end = rest.find("\n---")?;
    Some(&rest[..end])
}

/// The keys at the front matter's top level, in order (nested keys are not keys of the skill).
pub fn top_level_keys(text: &str) -> Vec<String> {
    let Some(head) = head_of(text) else { return Vec::new() };
    head.lines()
        .filter(|l| indent(l) == 0 && !l.starts_with('#') && !l.starts_with("- "))
        .filter_map(|l| l.split_once(':'))
        .map(|(k, _)| k.trim().to_string())
        .filter(|k| !k.is_empty() && !k.contains(char::is_whitespace))
        .collect()
}

fn unquote(v: &str) -> String {
    let v = v.trim();
    if let Some(inner) = v.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
        let mut out = String::new();
        let mut esc = false;
        for c in inner.chars() {
            if esc {
                out.push(match c {
                    'n' => '\n',
                    't' => '\t',
                    other => other,
                });
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else {
                out.push(c);
            }
        }
        return out;
    }
    if let Some(inner) = v.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')) {
        return inner.replace("''", "'");
    }
    v.to_string()
}

/// Splits at the commas that are outside quotes.
fn split_top(s: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut esc = false;
    for c in s.chars() {
        match quote {
            Some(q) => {
                cur.push(c);
                if esc {
                    esc = false;
                } else if c == '\\' && q == '"' {
                    esc = true;
                } else if c == q {
                    quote = None;
                }
            }
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                cur.push(c);
            }
            None if c == ',' => parts.push(std::mem::take(&mut cur)),
            None => cur.push(c),
        }
    }
    parts.push(cur);
    parts
}

fn apply(p: &mut Param, key: &str, value: &str) {
    let v = unquote(value);
    match key.trim() {
        "name" => p.name = v,
        "description" => p.description = v,
        "required" => p.required = v.eq_ignore_ascii_case("true"),
        "default" => p.default = Some(v),
        _ => {}
    }
}

fn inline_map(s: &str) -> Param {
    let inner = s.trim().trim_start_matches('{').trim_end_matches('}');
    let mut p = Param::default();
    for part in split_top(inner) {
        if let Some((k, v)) = part.split_once(':') {
            apply(&mut p, k, v);
        }
    }
    p
}

/// A parameter name may be written in `{{name}}`: letters, digits, `_`, `-`.
fn good_param_name(n: &str) -> bool {
    !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The parameters a skill's front matter declares (those without a usable name are left out).
pub fn parse_params(text: &str) -> Vec<Param> {
    let Some(head) = head_of(text) else { return Vec::new() };
    let lines: Vec<&str> = head.lines().collect();
    let Some(start) = lines.iter().position(|l| indent(l) == 0 && l.starts_with("parameters:")) else {
        return Vec::new();
    };
    let first = lines[start]["parameters:".len()..].trim();
    let mut out: Vec<Param> = Vec::new();
    if let Some(list) = first.strip_prefix('[').and_then(|x| x.strip_suffix(']')) {
        for n in split_top(list) {
            out.push(Param { name: unquote(&n), ..Param::default() });
        }
    } else {
        let mut cur: Option<Param> = None;
        for line in &lines[start + 1..] {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            if indent(line) == 0 && !t.starts_with("- ") && t != "-" {
                break;
            }
            if let Some(rest) = t.strip_prefix("- ").or(t.strip_prefix('-').filter(|r| r.is_empty())) {
                out.extend(cur.take());
                let rest = rest.trim();
                if rest.starts_with('{') {
                    out.push(inline_map(rest));
                } else if let Some((k, v)) = rest.split_once(':') {
                    let mut p = Param::default();
                    apply(&mut p, k, v);
                    cur = Some(p);
                } else if !rest.is_empty() {
                    out.push(Param { name: unquote(rest), ..Param::default() });
                }
            } else if let (Some(p), Some((k, v))) = (cur.as_mut(), t.split_once(':')) {
                apply(p, k, v);
            }
        }
        out.extend(cur.take());
    }
    out.retain(|p| good_param_name(&p.name));
    out
}

/// `name=value` words of `args` for the declared names (a value in quotes may hold spaces).
fn named_values(args: &str, params: &[Param]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut rest = args.trim_start();
    while !rest.is_empty() {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let token = &rest[..end];
        let mut consumed = end;
        if let Some((k, v)) = token.split_once('=')
            && params.iter().any(|p| p.name == k)
        {
            let value_start = k.len() + 1;
            let tail = &rest[value_start..];
            let quote = tail.chars().next().filter(|c| *c == '"' || *c == '\'');
            match quote.and_then(|q| tail[1..].find(q).map(|i| (q, i))) {
                Some((_, i)) => {
                    out.insert(k.to_string(), tail[1..1 + i].to_string());
                    consumed = value_start + 1 + i + 1;
                }
                None => {
                    out.insert(k.to_string(), v.to_string());
                }
            }
        }
        rest = rest[consumed.min(rest.len())..].trim_start();
    }
    out
}

/// Whether a body asks for the arguments by a placeholder (so they are not added after it).
pub fn asks_for_arguments(body: &str, params: &[Param]) -> bool {
    body.contains("$ARGUMENTS")
        || (1..=9).any(|i| body.contains(&format!("${i}")))
        || params
            .iter()
            .any(|p| body.contains(&format!("{{{{{}}}}}", p.name)) || body.contains(&format!("{{{{ {} }}}}", p.name)))
}

/// What a one-pass fill took from the arguments.
#[derive(Default)]
struct Took {
    used: bool,
    args_taken: bool,
}

/// `$ARGUMENTS[N]` (N from 0), `$ARGUMENTS`, `$1`..`$9` at the start of `s`: the text and the length it covers.
/// `$10` is no placeholder (it stays as it is), as `$ARGUMENTS` is not read inside a longer word of capitals.
fn dollar(s: &str, args: &str, words: &[&str]) -> Option<(String, usize)> {
    if let Some(after) = s.strip_prefix("$ARGUMENTS") {
        if let Some(inner) = after.strip_prefix('[') {
            let digits = inner.chars().take_while(char::is_ascii_digit).count();
            if digits > 0 && inner[digits..].starts_with(']') {
                let n: usize = inner[..digits].parse().unwrap_or(usize::MAX);
                let len = "$ARGUMENTS[".len() + digits + 1;
                return Some((words.get(n).copied().unwrap_or("").to_string(), len));
            }
        }
        return Some((args.to_string(), "$ARGUMENTS".len()));
    }
    let digit = s.strip_prefix('$')?.chars().next().filter(|c| ('1'..='9').contains(c))?;
    if s[2..].starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let i = digit as usize - '0' as usize;
    Some((words.get(i - 1).copied().unwrap_or("").to_string(), 2))
}

/// The skill's `body` filled from `args`; `dir` is its folder (`${SKILL_DIR}`).
///
/// One pass over the body: what is put in (the arguments, a parameter's value, the folder) is never read
/// again for placeholders, so a person's `$5` or `{{x}}` in their own words stays theirs. `$ARGUMENTS`
/// and `$1`..`$9` are filled only when there are arguments: with none, a shell `$1` of the skill stays.
pub fn expand_skill(body: &str, params: &[Param], args: &str, dir: &Path) -> String {
    let words: Vec<&str> = args.split_whitespace().collect();
    let dir_text = dir.to_string_lossy().replace('\\', "/");
    let mut values = BTreeMap::new();
    let mut took = Took::default();
    if !params.is_empty() {
        let named = if params.len() == 1 { BTreeMap::new() } else { named_values(args, params) };
        for p in params {
            let given = if params.len() == 1 {
                Some(args.trim().to_string()).filter(|a| !a.is_empty())
            } else {
                named.get(&p.name).cloned()
            };
            took.args_taken |= given.is_some();
            values.insert(p.name.clone(), given.or_else(|| p.default.clone()).unwrap_or_else(|| NOT_GIVEN.to_string()));
        }
    }
    let has_args = !args.trim().is_empty();
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(i) = rest.find(['$', '{']) {
        out.push_str(&rest[..i]);
        let here = &rest[i..];
        let prev_dollar = out.ends_with('$');
        if let Some(after) = here.strip_prefix("${SKILL_DIR}") {
            out.push_str(&dir_text);
            rest = after;
        } else if let Some(inner) = here.strip_prefix("{{") {
            if let Some(j) = inner.find("}}")
                && !prev_dollar
                && let Some(v) = values.get(inner[..j].trim())
            {
                out.push_str(v);
                took.used = true;
                rest = &inner[j + 2..];
            } else {
                out.push_str("{{");
                rest = inner;
            }
        } else if has_args && let Some((text, len)) = dollar(here, args.trim_end(), &words) {
            out.push_str(&text);
            took.used = true;
            took.args_taken = true;
            rest = &here[len..];
        } else {
            let c = here.chars().next().unwrap_or('$');
            out.push(c);
            rest = &here[c.len_utf8()..];
        }
    }
    out.push_str(rest);
    // Arguments nothing took (no placeholder at all, or several parameters and no `name=value`) follow the body.
    if (!took.used || !took.args_taken) && has_args {
        out.push_str("\n\n");
        out.push_str(args.trim());
    }
    out
}

#[cfg(test)]
mod one_pass_tests;
#[cfg(test)]
mod tests;
