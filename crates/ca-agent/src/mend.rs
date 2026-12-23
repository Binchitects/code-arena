//! Calls mended before they run: a tool named as another harness names it, arguments that are not quite JSON, and
//! arguments named or typed not as the tool says. The result says what was mended, so the model learns.

use serde_json::{Map, Value};

/// Another harness's name for one of ours.
const ALIASES: &[(&str, &str)] = &[
    ("bash", "run_shell"),
    ("shell", "run_shell"),
    ("run_command", "run_shell"),
    ("execute_command", "run_shell"),
    ("exec", "run_shell"),
    ("read", "read_file"),
    ("view", "read_file"),
    ("cat", "read_file"),
    ("write", "write_file"),
    ("create_file", "write_file"),
    ("edit", "edit_file"),
    ("str_replace", "edit_file"),
    ("str_replace_editor", "edit_file"),
    ("replace", "edit_file"),
    ("ls", "list_dir"),
    ("list_directory", "list_dir"),
    ("list_files", "list_dir"),
    ("find_files", "glob"),
    ("search", "grep"),
    ("search_files", "grep"),
    ("ripgrep", "grep"),
];

/// Another harness's name for an argument.
const ARG_ALIASES: &[(&str, &str)] = &[
    ("file_path", "path"),
    ("filepath", "path"),
    ("filename", "path"),
    ("file", "path"),
    ("dir", "path"),
    ("directory", "path"),
    ("cmd", "command"),
    ("old_str", "old_string"),
    ("old", "old_string"),
    ("new_str", "new_string"),
    ("new", "new_string"),
    ("text", "content"),
    ("contents", "content"),
    ("query", "pattern"),
    ("regex", "pattern"),
    ("start_line", "offset"),
];

/// Another harness's name for what an edit by line number is given: for edit_file alone, where it takes lines (a read's
/// `line` and `range` are not its).
const LINE_ALIASES: &[(&str, &str)] = &[("lines", "at"), ("range", "at"), ("line", "at"), ("hash", "tag")];

/// A call as it will run, and what was mended to get there.
#[derive(Debug, Clone, PartialEq)]
pub struct Mended {
    pub name: String,
    pub args: Value,
    pub notes: Vec<String>,
}

/// Why a call cannot run, with what the tool takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unmendable(pub String);

/// Mends a call against the tools there are (`name` → its schema).
pub fn mend(name: &str, arguments: &str, tools: &[(String, Value)]) -> Result<Mended, Unmendable> {
    let mut notes = Vec::new();
    let (tool, schema) = find_tool(name, tools, &mut notes).ok_or_else(|| {
        let names: Vec<&str> = tools.iter().map(|(n, _)| n.as_str()).collect();
        Unmendable(format!("There is no tool named {name}. The tools are: {}.", names.join(", ")))
    })?;
    let mut args = parse_args(arguments, &mut notes)
        .map_err(|why| Unmendable(format!("{tool}'s arguments are not JSON ({why}). {}", describe(&tool, schema))))?;
    if let Value::Object(map) = &mut args {
        if tool == "edit_file" {
            edit_names(map, schema, &mut notes);
        }
        rename_and_type(map, schema, &mut notes);
        // A string that ended at a quote inside the code leaves the rest of the code as arguments of its own: the call
        // would run with a cut value, so it is refused with where it went wrong.
        if notes.iter().any(|n| n == QUOTED)
            && let Some(props) = schema.get("properties").and_then(Value::as_object)
            && let Some(stray) = map.keys().find(|k| !props.contains_key(*k))
        {
            let at = arguments.find(&format!("\"{stray}\"")).unwrap_or(0);
            return Err(Unmendable(format!(
                "{tool}'s arguments are not JSON (a quote inside a string, which should be written \\\", ended it, and the rest was read as an argument named {stray}, which {tool} does not take; around: {}). {}",
                around_at(arguments, at, 100),
                describe(&tool, schema)
            )));
        }
        let missing: Vec<&str> = schema
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|r| !map.contains_key(*r))
            .collect();
        if !missing.is_empty() {
            return Err(Unmendable(format!("{tool} needs {}. {}", missing.join(" and "), describe(&tool, schema))));
        }
    } else {
        return Err(Unmendable(format!("{tool}'s arguments must be a JSON object. {}", describe(&tool, schema))));
    }
    Ok(Mended { name: tool, args, notes })
}

/// The note that ends a mended call's result.
pub fn note(m: &Mended) -> Option<String> {
    (!m.notes.is_empty())
        .then(|| format!("This call was mended before it ran: {}. Call {} so next time.", m.notes.join("; "), m.name))
}

fn find_tool<'a>(name: &str, tools: &'a [(String, Value)], notes: &mut Vec<String>) -> Option<(String, &'a Value)> {
    let exact = |n: &str| tools.iter().find(|(t, _)| t == n).map(|(t, s)| (t.clone(), s));
    if let Some(t) = exact(name) {
        return Some(t);
    }
    // functions.read_file, default_api:read_file, tools/read_file
    let bare = name.rsplit(['.', ':', '/']).next().unwrap_or(name);
    let lower = bare.to_ascii_lowercase().replace('-', "_");
    let found = exact(&lower)
        .or_else(|| ALIASES.iter().find(|(a, _)| *a == lower).and_then(|(_, t)| exact(t)))
        .or_else(|| {
            // A letter off: the one tool within one edit of it.
            let near: Vec<_> = tools.iter().filter(|(t, _)| edit_distance(t, &lower) <= 1).collect();
            (near.len() == 1).then(|| (near[0].0.clone(), &near[0].1))
        })?;
    notes.push(format!("{name} → {}", found.0));
    Some(found)
}

/// Letters added, dropped, changed or swapped with the next (optimal string alignment).
fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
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
const QUOTED: &str = "a quote inside a string";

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
fn around_at(text: &str, at: usize, limit: usize) -> String {
    let at = at.min(text.len());
    let before: Vec<char> = text[..at].chars().rev().take(limit).collect();
    let before: String = before.into_iter().rev().collect();
    let after: String = text[at..].chars().take(limit).collect();
    format!("{before}⟨here⟩{after}")
}

/// The names of an edit's own arguments, in the call and in each of its `edits`, where edit_file takes lines.
fn edit_names(map: &mut Map<String, Value>, schema: &Value, notes: &mut Vec<String>) {
    let item = &schema["properties"]["edits"]["items"];
    if item["properties"].get("at").is_none() {
        return;
    }
    let rename = |map: &mut Map<String, Value>, notes: &mut Vec<String>| {
        for (from, to) in LINE_ALIASES {
            if !map.contains_key(*to)
                && let Some(v) = map.remove(*from)
            {
                map.insert(to.to_string(), v);
                let note = format!("{from} → {to}");
                if !notes.contains(&note) {
                    notes.push(note);
                }
            }
        }
    };
    rename(map, notes);
    for e in map.get_mut("edits").and_then(Value::as_array_mut).into_iter().flatten() {
        if let Value::Object(e) = e {
            rename(e, notes);
            // A tag given with an edit is the call's; its other names (old_str) are mended as the call's own are.
            let mut own = Vec::new();
            rename_and_type(e, item, &mut own);
            own.retain(|n| !notes.contains(n));
            notes.append(&mut own);
        }
    }
    if !map.contains_key("tag") {
        let tags: Vec<Value> = map
            .get_mut("edits")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
            .filter_map(|e| e.as_object_mut().and_then(|e| e.remove("tag")))
            .collect();
        if let Some(tag) = tags.first().filter(|t| tags.iter().all(|o| o == *t)) {
            notes.push("tag given with an edit → tag of the call".into());
            map.insert("tag".into(), tag.clone());
        }
    }
}

fn rename_and_type(map: &mut Map<String, Value>, schema: &Value, notes: &mut Vec<String>) {
    let props = schema.get("properties").and_then(Value::as_object).cloned().unwrap_or_default();
    let keys: Vec<String> = map.keys().cloned().collect();
    for key in keys {
        if props.contains_key(&key) {
            continue;
        }
        let lower = key.to_ascii_lowercase();
        let target = props.keys().find(|p| p.to_ascii_lowercase() == lower).cloned().or_else(|| {
            ARG_ALIASES.iter().find(|(a, t)| *a == lower && props.contains_key(*t)).map(|(_, t)| t.to_string())
        });
        if let Some(t) = target
            && !map.contains_key(&t)
            && let Some(v) = map.remove(&key)
        {
            notes.push(format!("{key} → {t}"));
            map.insert(t, v);
        }
    }
    for (name, prop) in &props {
        let Some(v) = map.get_mut(name) else { continue };
        let want = prop.get("type").and_then(Value::as_str).unwrap_or("");
        let fixed = match (want, &*v) {
            ("integer" | "number", Value::String(s)) => s.trim().parse::<i64>().ok().map(Value::from),
            ("boolean", Value::String(s)) => match s.to_ascii_lowercase().as_str() {
                "true" | "yes" | "1" => Some(Value::Bool(true)),
                "false" | "no" | "0" => Some(Value::Bool(false)),
                _ => None,
            },
            ("string", Value::Number(n)) => Some(Value::String(n.to_string())),
            ("array", Value::String(s)) => match serde_json::from_str::<Value>(s) {
                Ok(a @ Value::Array(_)) => Some(a),
                _ => Some(Value::Array(vec![Value::String(s.clone())])),
            },
            _ => None,
        };
        if let Some(f) = fixed {
            notes.push(format!("{name} as {want}"));
            *v = f;
        }
        // An option in another case: "Plan" for "plan".
        if let (Some(options), Value::String(s)) = (prop.get("enum").and_then(Value::as_array), &*v)
            && !options.iter().any(|o| o.as_str() == Some(s))
            && let Some(o) = options.iter().filter_map(Value::as_str).find(|o| o.eq_ignore_ascii_case(s))
        {
            notes.push(format!("{name}: {s} → {o}"));
            *v = Value::String(o.to_string());
        }
    }
}

/// A tool's parameters, each with its type and what it is, and an example.
fn describe(tool: &str, schema: &Value) -> String {
    let props = schema.get("properties").and_then(Value::as_object).cloned().unwrap_or_default();
    let required: Vec<&str> =
        schema.get("required").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    let mut lines = vec![format!("{tool} takes:")];
    let mut example = Map::new();
    for (name, p) in &props {
        let ty = p.get("type").and_then(Value::as_str).unwrap_or("any");
        let what = p.get("description").and_then(Value::as_str).unwrap_or("");
        let need = if required.contains(&name.as_str()) { "required" } else { "optional" };
        lines.push(format!("- {name} ({ty}, {need}): {what}"));
        if required.contains(&name.as_str()) {
            example.insert(
                name.clone(),
                match ty {
                    "integer" | "number" => Value::from(1),
                    "boolean" => Value::Bool(true),
                    "array" => Value::Array(vec![]),
                    _ => Value::String("…".into()),
                },
            );
        }
    }
    lines.push(format!("For example: {}", Value::Object(example)));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tools() -> Vec<(String, Value)> {
        vec![
            (
                "read_file".into(),
                json!({"type": "object", "properties": {"path": {"type": "string"}, "offset": {"type": "integer"}, "limit": {"type": "integer"}}, "required": ["path"]}),
            ),
            (
                "run_shell".into(),
                json!({"type": "object", "properties": {"command": {"type": "string"}, "timeout": {"type": "integer"}}, "required": ["command"]}),
            ),
            (
                "edit_file".into(),
                json!({"type": "object", "properties": {"path": {"type": "string"}, "old_string": {"type": "string"}, "new_string": {"type": "string"}, "replace_all": {"type": "boolean"}}, "required": ["path", "old_string", "new_string"]}),
            ),
        ]
    }

    #[test]
    fn other_harnesses_names() {
        let m = mend("Read", r#"{"file_path": "a.rs", "offset": "12"}"#, &tools()).expect("mended");
        assert_eq!(m.name, "read_file");
        assert_eq!(m.args, json!({"path": "a.rs", "offset": 12}));
        assert_eq!(
            note(&m).expect("note"),
            "This call was mended before it ran: Read → read_file; file_path → path; offset as integer. Call read_file so next time."
        );
        assert_eq!(
            mend("functions.run_shell", r#"{"cmd": "ls"}"#, &tools()).expect("m").args,
            json!({"command": "ls"})
        );
        assert_eq!(
            mend("str_replace", r#"{"path":"a","old_str":"x","new_str":"y","replace_all":"yes"}"#, &tools())
                .expect("m")
                .args["replace_all"],
            json!(true)
        );
        assert_eq!(mend("read_fiel", r#"{"path":"a"}"#, &tools()).expect("m").name, "read_file");
    }

    #[test]
    fn arguments_that_are_nearly_json() {
        let mut n = vec![];
        assert_eq!(parse_args("```json\n{\"path\": \"a\"}\n```", &mut n).expect("ok"), json!({"path": "a"}));
        assert_eq!(
            parse_args("{'path': 'a', 'all': True, 'x': None,}", &mut n).expect("ok"),
            json!({"path": "a", "all": true, "x": null})
        );
        assert_eq!(parse_args("{\"command\": \"echo a\nb\"", &mut n).expect("ok"), json!({"command": "echo a\nb"}));
        assert_eq!(parse_args(r#""{\"path\": \"a\"}""#, &mut n).expect("ok"), json!({"path": "a"}));
        assert_eq!(parse_args("", &mut n).expect("ok"), json!({}));
    }

    fn mended_args(text: &str) -> Value {
        parse_args(text, &mut vec![]).unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    #[test]
    fn quotes_inside_code_stay_inside_the_string() {
        // Python's print("a, b"), a quote followed by ', 1', a JS template.
        assert_eq!(
            mended_args(r#"{"path": "a.py", "content": "print("a, b")\nx = f("a", 1)\n"}"#),
            json!({"path": "a.py", "content": "print(\"a, b\")\nx = f(\"a\", 1)\n"})
        );
        assert_eq!(
            mended_args(r#"{"content": "const s = `<a href="${u}">${n}</a>`;"}"#),
            json!({"content": "const s = `<a href=\"${u}\">${n}</a>`;"})
        );
        assert_eq!(mended_args(r#"{"content": "say "hi" now"}"#), json!({"content": "say \"hi\" now"}));
        // Two arguments, the first holds quotes.
        assert_eq!(
            mended_args(r#"{"old_string": "x = "a"", "new_string": "x = "b""}"#),
            json!({"old_string": "x = \"a\"", "new_string": "x = \"b\""})
        );
        // Braces, a key shape and a closer in code.
        assert_eq!(
            mended_args(r#"{"content": "d = {"a": 1, "b": [1, 2]}\nif (x) { y("}") }"}"#),
            json!({"content": "d = {\"a\": 1, \"b\": [1, 2]}\nif (x) { y(\"}\") }"})
        );
        // Nested braces in code with no quotes at all.
        assert_eq!(
            mended_args(r#"{"content": "fn f() { if a { b() } }"}"#),
            json!({"content": "fn f() { if a { b() } }"})
        );
    }

    #[test]
    fn json_that_is_right_is_left_alone_by_the_quote_rule() {
        // Valid JSON never reaches the repair; the repair of a nearly valid one keeps its structure.
        assert_eq!(
            mended_args(r#"{"a": "x", "b": ["p", "q"], "c": {"d": "e"}, "f": 1, 'g': True}"#),
            json!({"a": "x", "b": ["p", "q"], "c": {"d": "e"}, "f": 1, "g": true})
        );
        assert_eq!(mended_args("{\"files\": [\"a\", \"b\"],}"), json!({"files": ["a", "b"]}));
        assert_eq!(mended_args("{\"a\": \"x\"\n,\n\"b\": \"y\"\n}"), json!({"a": "x", "b": "y"}));
        assert_eq!(mended_args("{\"a\": \"x\", \"b\": \"y\""), json!({"a": "x", "b": "y"}));
    }

    fn write_tool() -> Vec<(String, Value)> {
        vec![(
            "write_file".into(),
            json!({"type": "object", "properties": {"path": {"type": "string"}, "content": {"type": "string"}}, "required": ["path", "content"]}),
        )]
    }

    #[test]
    fn code_that_reads_as_more_arguments_is_refused_not_written_cut() {
        // JSON and a Python dict in the content: a quote followed by `, "key":` looks like the string's end.
        for content in [r#"{"name": "x", "version": "1"}"#, r#"d = {"a": "b", "c": "e"}"#] {
            let args = format!(r#"{{"path": "p.json", "content": "{content}"}}"#);
            let err = mend("write_file", &args, &write_tool()).expect_err("not run cut");
            assert!(err.0.starts_with("write_file's arguments are not JSON (a quote inside a string"), "{}", err.0);
            assert!(err.0.contains("⟨here⟩") && err.0.contains("write_file takes:"), "{}", err.0);
        }
        // Quotes that end nothing early run as written, with the note.
        let m = mend("write_file", r#"{"path": "a.py", "content": "print("a, b")"}"#, &write_tool()).expect("mended");
        assert_eq!(m.args, json!({"path": "a.py", "content": "print(\"a, b\")"}));
        assert!(note(&m).expect("note").contains("a quote inside a string"));
        // Valid JSON is never in question.
        let ok =
            mend("write_file", r#"{"path": "p.json", "content": "{\"name\": \"x\", \"v\": \"1\"}"}"#, &write_tool())
                .expect("valid");
        assert_eq!(ok.args["content"], "{\"name\": \"x\", \"v\": \"1\"}");
        assert_eq!(note(&ok), None);
    }

    #[test]
    fn a_string_never_closed_ends_where_the_text_does() {
        assert_eq!(mended_args(r#"{"content": "abc"#), json!({"content": "abc"}));
        assert_eq!(mended_args("{\"content\": \"if (a) {\n  b();"), json!({"content": "if (a) {\n  b();"}));
    }

    #[test]
    fn an_unparseable_call_says_what_the_tool_takes_and_where_it_went_wrong() {
        let args = format!("{{\"path\": \"a\", \"limit\": {}, \"x\" @@ {}}}", "1".repeat(150), "y".repeat(300));
        let err = mend("read_file", &args, &tools()).expect_err("not json");
        assert!(err.0.starts_with("read_file's arguments are not JSON ("), "{}", err.0);
        assert!(err.0.contains("read_file takes:") && err.0.contains("For example: {"));
        let window = err.0.split("around: ").nth(1).and_then(|w| w.split(")").next()).expect("a window");
        let (before, after) = window.split_once("⟨here⟩").expect("the position");
        assert!(before.chars().count() <= 100 && after.chars().count() <= 100 + 5, "{window}");
        assert!(before.ends_with(", \"x\" ") && after.starts_with("@@ yyy"), "{window}");
    }

    #[test]
    fn a_call_missing_what_it_needs_is_explained() {
        let err = mend("edit_file", r#"{"path": "a"}"#, &tools()).expect_err("refused");
        assert!(err.0.starts_with("edit_file needs old_string and new_string. edit_file takes:"), "{}", err.0);
        assert!(err.0.contains("For example: {"));
        assert!(mend("teleport", "{}", &tools()).expect_err("none").0.contains("There is no tool named teleport"));
    }

    #[test]
    fn an_edits_other_names_are_mended_only_where_it_takes_lines() {
        let lines = vec![("edit_file".to_string(), ca_tools::Tool::def(&ca_tools::LineEdit).parameters)];
        let m = mend(
            "edit",
            r#"{"file_path": "a.rs", "hash": "k7fd", "edits": [{"range": "2-3", "first": "x", "new_str": "y"}, {"line": 7, "first": "z", "new_string": ""}, {"old_str": "p", "new_str": "q"}]}"#,
            &lines,
        )
        .expect("mended");
        assert_eq!(
            m.args,
            json!({"path": "a.rs", "tag": "k7fd", "edits": [{"at": "2-3", "first": "x", "new_string": "y"}, {"at": "7", "first": "z", "new_string": ""}, {"old_string": "p", "new_string": "q"}]})
        );
        assert!(note(&m).expect("note").contains("hash → tag; range → at; new_str → new_string; line → at"), "{m:?}");
        let m = mend(
            "edit_file",
            r#"{"path": "a", "edits": [{"tag": "k7fd", "at": "1", "first": "x", "new_string": "y"}]}"#,
            &lines,
        );
        assert_eq!(m.expect("mended").args["tag"], "k7fd");
        // The text form has no such names, and a read's lines stay a read's.
        let m = mend("edit_file", r#"{"path": "a", "old_string": "x", "new_string": "y", "line": 3}"#, &tools())
            .expect("ok");
        assert_eq!((m.args["line"].as_i64(), note(&m)), (Some(3), None));
        let m = mend("read_file", r#"{"path": "a", "start_line": 3}"#, &tools()).expect("mended");
        assert_eq!(m.args, json!({"path": "a", "offset": 3}));
    }

    #[test]
    fn a_clean_call_has_no_note() {
        let m = mend("read_file", r#"{"path": "a"}"#, &tools()).expect("ok");
        assert_eq!(note(&m), None);
    }
}
