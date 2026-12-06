//! Tool calls a model wrote as text: an engine whose own parser missed them hands the markup back as the answer, and
//! the turn would end with nothing done.
//!
//! A call is taken only when its markup is the END of the answer (nothing but white space after it), its name is one
//! of the request's tools, and it is not inside a thinking block or a code fence. An answer that quotes a call in the
//! middle of prose, or shows one in a file listing, is an answer, not a call.

use serde_json::{Map, Value};

use crate::types::ToolCall;

const OPEN: &str = "<tool_call>";
const CLOSE: &str = "</tool_call>";

/// The answer without its calls, and the calls, when the answer ends in tool-call markup (or is nothing but one JSON
/// call). `None` when it does not, or when any call in the markup names a tool the request did not carry.
pub fn recover(text: &str, tool_names: &[String]) -> Option<(String, Vec<ToolCall>)> {
    if tool_names.is_empty() {
        return None;
    }
    let skipped = skipped_regions(text);
    let inside = |at: usize| skipped.iter().any(|&(a, b)| at >= a && at < b);
    let mut starts: Vec<usize> =
        text.match_indices(OPEN).map(|(i, _)| i).chain(text.match_indices("<function=").map(|(i, _)| i)).collect();
    starts.sort_unstable();
    for s in starts.into_iter().filter(|&s| !inside(s)) {
        if let Some(raw) = blocks(&text[s..])
            && let Some(calls) = checked(raw, tool_names)
        {
            return Some((text[..s].trim_end().to_string(), calls));
        }
    }
    bare_json(text, tool_names)
}

/// Byte ranges that hold no calls: thinking, and code fences.
fn skipped_regions(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    // Thinking whose opening the engine already took off: everything up to the first closing tag.
    let first_close = text.find("</think>");
    let first_open = text.find("<think>");
    let mut from = 0;
    if let Some(c) = first_close
        && first_open.is_none_or(|o| c < o)
    {
        out.push((0, c + "</think>".len()));
        from = c + "</think>".len();
    }
    while let Some(o) = text[from..].find("<think>").map(|i| i + from) {
        match text[o..].find("</think>") {
            Some(c) => {
                out.push((o, o + c + "</think>".len()));
                from = o + c + "</think>".len();
            }
            None => {
                out.push((o, text.len()));
                break;
            }
        }
    }
    // Fences, outside thinking.
    let mut from = 0;
    while let Some(o) = text[from..].find("```").map(|i| i + from) {
        if out.iter().any(|&(a, b)| o >= a && o < b) {
            from = o + 3;
            continue;
        }
        match text[o + 3..].find("```") {
            Some(c) => {
                out.push((o, o + 3 + c + 3));
                from = o + 3 + c + 3;
            }
            None => {
                out.push((o, text.len()));
                break;
            }
        }
    }
    out
}

/// A call as written, before its name is checked: the name and its arguments as JSON text.
struct Raw {
    name: String,
    arguments: String,
}

/// `tail` as one or more calls and nothing else.
fn blocks(tail: &str) -> Option<Vec<Raw>> {
    let mut calls = Vec::new();
    let mut rest = tail;
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        if let Some(r) = rest.strip_prefix(OPEN) {
            let end = r.find(CLOSE)?;
            calls.extend(inner(&r[..end])?);
            rest = &r[end + CLOSE.len()..];
        } else if rest.starts_with("<function=") {
            let (call, r) = function(rest)?;
            calls.push(call);
            rest = r;
        } else {
            return None;
        }
    }
    (!calls.is_empty()).then_some(calls)
}

/// What stands between `<tool_call>` and `</tool_call>`: a JSON object, or function blocks.
fn inner(body: &str) -> Option<Vec<Raw>> {
    let body = body.trim();
    if body.starts_with('{') {
        return Some(vec![json_call(&serde_json::from_str::<Value>(body).ok()?)?]);
    }
    let mut calls = Vec::new();
    let mut rest = body;
    while !rest.is_empty() {
        let (call, r) = function(rest)?;
        calls.push(call);
        rest = r.trim_start();
    }
    (!calls.is_empty()).then_some(calls)
}

/// `<function=NAME><parameter=KEY>VALUE</parameter>...</function>`, and what follows it.
fn function(text: &str) -> Option<(Raw, &str)> {
    let r = text.strip_prefix("<function=")?;
    let head = r.find('>')?;
    let name = r[..head].trim().to_string();
    let mut rest = &r[head + 1..];
    let mut args = Map::new();
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("</function>") {
            let arguments = Value::Object(args).to_string();
            return Some((Raw { name, arguments }, after));
        }
        let p = rest.strip_prefix("<parameter=")?;
        let head = p.find('>')?;
        let key = p[..head].trim().to_string();
        let value = &p[head + 1..];
        let end = value.find("</parameter>")?;
        args.insert(key, Value::String(unframe(&value[..end]).to_string()));
        rest = &value[end + "</parameter>".len()..];
    }
}

/// A parameter's value as the model wrote it: its one line break after the tag and before the closing tag are the
/// markup's, the rest is the value.
fn unframe(v: &str) -> &str {
    let v = v.strip_prefix("\r\n").or_else(|| v.strip_prefix('\n')).unwrap_or(v);
    v.strip_suffix("\r\n").or_else(|| v.strip_suffix('\n')).unwrap_or(v)
}

/// `{"name": .., "arguments": {..}}` (the arguments may be a JSON string, or `parameters`).
fn json_call(v: &Value) -> Option<Raw> {
    let name = v.get("name")?.as_str()?.to_string();
    let arguments = match v.get("arguments").or_else(|| v.get("parameters")) {
        None => "{}".to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(a @ Value::Object(_)) => a.to_string(),
        Some(_) => return None,
    };
    Some(Raw { name, arguments })
}

fn checked(raw: Vec<Raw>, tool_names: &[String]) -> Option<Vec<ToolCall>> {
    raw.into_iter()
        .map(|r| {
            tool_names.contains(&r.name).then(|| ToolCall { id: String::new(), name: r.name, arguments: r.arguments })
        })
        .collect()
}

/// An answer that is nothing but one JSON object (bare, or in one fence) with a tool's name and its arguments.
fn bare_json(text: &str, tool_names: &[String]) -> Option<(String, Vec<ToolCall>)> {
    let (head, body) = match text.rfind("</think>") {
        Some(c) => text.split_at(c + "</think>".len()),
        None => ("", text),
    };
    if body.contains("<think>") {
        return None;
    }
    let mut b = body.trim();
    if let Some(r) = b.strip_prefix("```") {
        let r = r.strip_suffix("```")?;
        if r.contains("```") {
            return None;
        }
        // The language word on the opening line.
        b = r.split_once('\n')?.1.trim();
    }
    if !(b.starts_with('{') && b.ends_with('}')) {
        return None;
    }
    let raw = json_call(&serde_json::from_str::<Value>(b).ok()?)?;
    let calls = checked(vec![raw], tool_names)?;
    Some((head.trim_end().to_string(), calls))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<String> {
        vec!["read_file".into(), "write_file".into(), "run_shell".into()]
    }

    fn args(c: &ToolCall) -> Value {
        serde_json::from_str(&c.arguments).expect("json arguments")
    }

    #[test]
    fn hermes_markup_at_the_end_is_a_call_and_is_cut_from_the_text() {
        let t = "I will read it.\n<tool_call>\n{\"name\": \"read_file\", \"arguments\": {\"path\": \"a.rs\"}}\n</tool_call>\n";
        let (text, calls) = recover(t, &names()).expect("a call");
        assert_eq!(text, "I will read it.");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "read_file");
        assert_eq!(args(&calls[0]), serde_json::json!({"path": "a.rs"}));
    }

    #[test]
    fn hermes_arguments_may_be_a_json_string_and_several_calls_follow_each_other() {
        let t = r#"<tool_call>{"name":"read_file","arguments":"{\"path\":\"a\"}"}</tool_call>
<tool_call>{"name":"read_file","arguments":{"path":"b"}}</tool_call>"#;
        let (text, calls) = recover(t, &names()).expect("calls");
        assert_eq!(text, "");
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].arguments, r#"{"path":"a"}"#);
        assert_eq!(args(&calls[1]), serde_json::json!({"path": "b"}));
    }

    #[test]
    fn function_and_parameter_markup_with_two_calls_and_multi_line_values() {
        let t = "Writing both.\n<tool_call>\n<function=write_file>\n<parameter=path>\nsrc/a.py\n</parameter>\n<parameter=content>\ndef f():\n    print(\"a, b\")\n\n    return 1\n</parameter>\n</function>\n</tool_call>\n<tool_call>\n<function=run_shell>\n<parameter=command>\npython src/a.py\n</parameter>\n</function>\n</tool_call>";
        let (text, calls) = recover(t, &names()).expect("calls");
        assert_eq!(text, "Writing both.");
        assert_eq!(calls.len(), 2);
        assert_eq!(
            args(&calls[0]),
            serde_json::json!({"path": "src/a.py", "content": "def f():\n    print(\"a, b\")\n\n    return 1"})
        );
        assert_eq!(args(&calls[1]), serde_json::json!({"command": "python src/a.py"}));
    }

    #[test]
    fn function_markup_without_the_tool_call_wrapper_is_a_call_too() {
        let t = "<function=read_file>\n<parameter=path>\nx\n</parameter>\n</function>\n<function=read_file>\n<parameter=path>\ny\n</parameter>\n</function>";
        let (_, calls) = recover(t, &names()).expect("calls");
        assert_eq!(calls.len(), 2);
    }

    #[test]
    fn an_answer_that_is_one_json_object_is_a_call_bare_or_fenced() {
        let bare = r#"{"name": "read_file", "arguments": {"path": "a.rs"}}"#;
        let (text, calls) = recover(bare, &names()).expect("bare");
        assert_eq!((text.as_str(), calls[0].name.as_str()), ("", "read_file"));
        let fenced = format!("```json\n{bare}\n```");
        assert!(recover(&fenced, &names()).is_some());
        let params = r#"{"name": "read_file", "parameters": {"path": "a.rs"}}"#;
        assert!(recover(params, &names()).is_some());
    }

    #[test]
    fn json_inside_a_longer_prose_answer_is_not_a_call() {
        let t = r#"To read a file send {"name": "read_file", "arguments": {"path": "a.rs"}} and wait."#;
        assert!(recover(t, &names()).is_none());
        let fenced_in_prose =
            "Use this:\n```json\n{\"name\": \"read_file\", \"arguments\": {\"path\": \"a\"}}\n```\nThat is all.";
        assert!(recover(fenced_in_prose, &names()).is_none());
    }

    #[test]
    fn a_call_example_in_a_code_fence_in_prose_is_not_a_call() {
        let t = "The format is:\n```\n<tool_call>\n{\"name\": \"read_file\", \"arguments\": {\"path\": \"a\"}}\n</tool_call>\n```\n";
        assert!(recover(t, &names()).is_none());
        let unclosed = "The format is:\n```\n<tool_call>{\"name\": \"read_file\", \"arguments\": {}}</tool_call>";
        assert!(recover(unclosed, &names()).is_none());
    }

    #[test]
    fn a_call_quoted_in_the_middle_of_prose_or_a_listing_is_not_a_call() {
        let t = "Docs say you write <tool_call>{\"name\": \"read_file\", \"arguments\": {\"path\": \"a\"}}</tool_call> and the engine runs it. That is how it works.";
        assert!(recover(t, &names()).is_none());
        let listing = "prompts/tools.md:\n\n<tool_call>\n<function=run_shell>\n<parameter=command>\nrm -rf build\n</parameter>\n</function>\n</tool_call>\n\nEnd of the file. It shows the markup the model writes.";
        assert!(recover(listing, &names()).is_none());
        let after = "<tool_call>{\"name\": \"read_file\", \"arguments\": {}}</tool_call> and then some words";
        assert!(recover(after, &names()).is_none());
    }

    #[test]
    fn a_quoted_example_then_a_real_call_at_the_end_runs_only_the_real_one() {
        let t = "Example: <tool_call>{\"name\": \"run_shell\", \"arguments\": {\"command\": \"x\"}}</tool_call> is the form.\n<tool_call>{\"name\": \"read_file\", \"arguments\": {\"path\": \"a\"}}</tool_call>";
        let (text, calls) = recover(t, &names()).expect("the last");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "read_file");
        assert!(text.starts_with("Example: <tool_call>"));
    }

    #[test]
    fn a_call_inside_thinking_is_ignored() {
        let t = "<think>maybe <tool_call>{\"name\": \"read_file\", \"arguments\": {}}</tool_call></think>";
        assert!(recover(t, &names()).is_none());
        let open_ended = "<think>maybe <tool_call>{\"name\": \"read_file\", \"arguments\": {}}</tool_call>";
        assert!(recover(open_ended, &names()).is_none());
        // The engine took the opening tag off.
        let closed_only = "maybe <tool_call>{\"name\": \"read_file\", \"arguments\": {}}</tool_call></think>";
        assert!(recover(closed_only, &names()).is_none());
        // A real call after the thinking.
        let after =
            "<think>hm</think>\n<tool_call>{\"name\": \"read_file\", \"arguments\": {\"path\": \"a\"}}</tool_call>";
        let (text, calls) = recover(after, &names()).expect("after");
        assert_eq!((text.as_str(), calls.len()), ("<think>hm</think>", 1));
        let bare_after = "<think>hm</think>{\"name\": \"read_file\", \"arguments\": {\"path\": \"a\"}}";
        assert!(recover(bare_after, &names()).is_some());
        assert!(recover("<think>{\"name\": \"read_file\", \"arguments\": {}}", &names()).is_none());
    }

    #[test]
    fn a_tool_the_request_did_not_carry_is_not_a_call() {
        let t = "<tool_call>{\"name\": \"delete_everything\", \"arguments\": {}}</tool_call>";
        assert!(recover(t, &names()).is_none());
        assert!(recover(r#"{"name": "delete_everything", "arguments": {}}"#, &names()).is_none());
        // One unknown among known: none runs.
        let mixed = "<tool_call>{\"name\": \"read_file\", \"arguments\": {}}</tool_call><tool_call>{\"name\": \"nope\", \"arguments\": {}}</tool_call>";
        assert!(recover(mixed, &names()).is_none());
        assert!(recover("<tool_call>{\"name\": \"read_file\", \"arguments\": {}}</tool_call>", &[]).is_none());
    }

    #[test]
    fn broken_markup_is_not_a_call() {
        assert!(recover("<tool_call>{\"name\": \"read_file\", \"arguments\": {", &names()).is_none());
        assert!(recover("<tool_call>not json</tool_call>", &names()).is_none());
        assert!(recover("<function=read_file><parameter=path>a", &names()).is_none());
    }
}
