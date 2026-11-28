//! launch.json from the Run and Debug view: the gear opens it (made first, with the configuration of the debugger
//! picked, when the folder has none), and Add Configuration… puts a configuration at the end of its
//! `configurations`, in the editor, its comments and its own way of writing left as they are (VS Code's). The
//! configurations offered are the ones detected in the project (what the session said of them) and one of each
//! debugger's to start from.
//!
//! Whether the file is there is asked of the session (`stat`); a file not there is written with `modified: 0`, so
//! one made meanwhile is never written over. What every part has (`register`, `take`) is said in `ext.rs`.

use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith};
use serde_json::{Value, json};

use crate::state::{Send, Ui};
use crate::widgets::quick;

/// The file, from the folder's top.
pub const LAUNCH: &str = ".vscode/launch.json";

/// What VS Code writes in a launch.json it makes.
pub const SKELETON: &str = "{\n    // Use IntelliSense to learn about possible attributes.\n    // Hover to view descriptions of existing attributes.\n    \"version\": \"0.2.0\",\n    \"configurations\": []\n}\n";

/// What was asked, waiting for the session to say whether the file is there.
#[derive(Clone, Debug, PartialEq)]
enum Asked {
    Open,
    Add(Value),
}

/// This part's state in a window.
#[derive(Clone, Copy)]
struct Launch {
    asked: RwSignal<Option<Asked>>,
    /// A configuration waiting for the file's text to come, to be put in.
    waiting: RwSignal<Option<Value>>,
    /// The configurations detected in the project, as the session last listed them.
    detected: RwSignal<Vec<Value>>,
}

impl crate::ext::State for Launch {
    fn new(ui: Ui) -> Self {
        Launch {
            asked: ui.scope.create_rw_signal(None),
            waiting: ui.scope.create_rw_signal(None),
            detected: ui.scope.create_rw_signal(Vec::new()),
        }
    }
}

/// One configuration of each debugger, to start from (VS Code's debuggers' first configurations).
pub fn templates() -> Vec<(&'static str, Value)> {
    vec![
        (
            "C/C++: (gdb) Launch",
            json!({"name": "(gdb) Launch", "type": "cppdbg", "request": "launch", "program": "${workspaceFolder}/a.out", "args": [], "stopAtEntry": false, "cwd": "${workspaceFolder}", "environment": [], "externalConsole": false, "MIMode": "gdb"}),
        ),
        (
            "C/C++: (lldb) Launch",
            json!({"name": "(lldb) Launch", "type": "lldb", "request": "launch", "program": "${workspaceFolder}/a.out", "args": [], "cwd": "${workspaceFolder}"}),
        ),
        (
            ".NET: Launch Console App",
            json!({"name": ".NET Core Launch (console)", "type": "coreclr", "request": "launch", "preLaunchTask": "build", "program": "${workspaceFolder}/bin/Debug/<target-framework>/<project-name.dll>", "args": [], "cwd": "${workspaceFolder}", "stopAtEntry": false, "console": "internalConsole"}),
        ),
        (
            "Python Debugger: Current File",
            json!({"name": "Python Debugger: Current File", "type": "debugpy", "request": "launch", "program": "${file}", "console": "integratedTerminal"}),
        ),
        (
            "Go: Launch Package",
            json!({"name": "Launch Package", "type": "go", "request": "launch", "mode": "auto", "program": "${fileDirname}"}),
        ),
        (
            "Node.js: Launch Program",
            json!({"name": "Launch Program", "type": "node", "request": "launch", "skipFiles": ["<node_internals>/**"], "program": "${workspaceFolder}/index.js"}),
        ),
        ("Node.js: Attach", json!({"name": "Attach", "type": "node", "request": "attach", "port": 9229})),
    ]
}

/// What the text has where a configuration goes.
#[derive(Debug, PartialEq)]
enum Spot {
    /// The `configurations` array: the last thing in it before it closes (its `[` when it is empty).
    Array { last: (usize, u8) },
    /// No `configurations`: the last thing in the top object before it closes.
    Object { last: (usize, u8) },
}

/// Where in a JSON with comments a configuration goes; none when it is not an object.
fn spot(text: &str) -> Option<Spot> {
    let b = text.as_bytes();
    let (mut i, mut depth) = (0, 0usize);
    let mut key = String::new();
    let (mut wanted, mut array) = (false, None::<usize>);
    let mut last: Option<(usize, u8)> = None;
    while i < b.len() {
        let c = b[i];
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            i = text[i..].find('\n').map_or(b.len(), |n| i + n);
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i = text[i + 2..].find("*/").map_or(b.len(), |n| i + 2 + n + 2);
            continue;
        }
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c == b'"' {
            let mut j = i + 1;
            while j < b.len() && b[j] != b'"' {
                j += if b[j] == b'\\' { 2 } else { 1 };
            }
            if depth == 1 {
                key = text.get(i + 1..j.min(b.len())).unwrap_or("").to_string();
            }
            last = Some((j, b'"'));
            i = j + 1;
            continue;
        }
        match c {
            b'[' if depth == 1 && wanted && array.is_none() => {
                array = Some(depth + 1);
                depth += 1;
            }
            b'{' | b'[' => depth += 1,
            b']' if array == Some(depth) => return Some(Spot::Array { last: last? }),
            b'}' if depth == 1 => return Some(Spot::Object { last: last? }),
            b'}' | b']' => depth = depth.saturating_sub(1),
            b':' if depth == 1 => wanted = key == "configurations",
            b',' if depth == 1 => wanted = false,
            _ => {}
        }
        if depth == 0 && c != b'{' {
            return None;
        }
        last = Some((i, c));
        i += 1;
    }
    None
}

/// The text's indent: its first indented line's, else four spaces.
fn unit_of(text: &str) -> String {
    text.lines()
        .find_map(|l| {
            let ws: String = l.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
            (!ws.is_empty() && ws.len() < l.len()).then_some(ws)
        })
        .unwrap_or_else(|| "    ".into())
}

/// A configuration written as the file writes, each line `depth` indents in.
fn written(config: &Value, unit: &str, depth: usize) -> String {
    let text = serde_json::to_string_pretty(config).unwrap_or_default();
    text.lines()
        .map(|l| {
            // serde_json indents by two spaces; a string never holds a line break.
            let n = l.len() - l.trim_start_matches(' ').len();
            format!("{}{}", unit.repeat(depth + n / 2), &l[n..])
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The text with the configuration at the end of its `configurations`, the rest as it was; and where the
/// configuration begins. A text that is not an object is replaced by VS Code's skeleton with it.
pub fn insert(text: &str, config: &Value) -> (String, usize) {
    let Some(at) = spot(text) else { return insert(SKELETON, config) };
    let unit = unit_of(text);
    let body = written(config, &unit, 2);
    let (pos, add) = match at {
        Spot::Array { last: (l, c) } => match c {
            b'[' => (l + 1, format!("\n{body}\n{unit}")),
            b',' => (l + 1, format!("\n{body}")),
            _ => (l + 1, format!(",\n{body}")),
        },
        Spot::Object { last: (l, c) } => {
            let block = format!("{unit}\"configurations\": [\n{body}\n{unit}]");
            match c {
                b'{' | b',' => (l + 1, format!("\n{block}\n")),
                _ => (l + 1, format!(",\n{block}")),
            }
        }
    };
    let begins = pos + add.find('{').unwrap_or(0);
    let mut out = String::with_capacity(text.len() + add.len());
    out.push_str(&text[..pos]);
    out.push_str(&add);
    out.push_str(&text[pos..]);
    (out, begins)
}

/// The line (from 1) of a place in a text.
fn line_at(text: &str, at: usize) -> usize {
    text[..at.min(text.len())].matches('\n').count() + 1
}

/// The configurations detected, as `run_configs` lists them, kept for Add Configuration.
pub fn listed(ui: Ui, m: &Value) {
    let detected: Vec<Value> = m["configurations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["source"] == "detected" && c["configuration"].is_object())
        .map(|c| c["configuration"].clone())
        .collect();
    let me = ui.state::<Launch>();
    if me.detected.with_untracked(|d| *d != detected) {
        me.detected.set(detected);
    }
}

/// The configurations to pick from: the detected ones, then each debugger's.
fn picks(ui: Ui) -> (Vec<quick::Item>, Vec<Value>) {
    let mut items = Vec::new();
    let mut configs = Vec::new();
    for c in ui.state::<Launch>().detected.get_untracked() {
        let name = c["name"].as_str().unwrap_or("").to_string();
        items.push(quick::item(&configs.len().to_string(), &name).icon("debug-alt").description("Detected"));
        configs.push(c);
    }
    for (label, c) in templates() {
        items.push(quick::item(&configs.len().to_string(), label).icon("debug-alt"));
        configs.push(c);
    }
    (items, configs)
}

/// A configuration picked, then `then` with it.
fn pick(ui: Ui, title: &str, then: impl FnOnce(Value) + 'static) {
    let (items, configs) = picks(ui);
    quick::pick(title).placeholder(title).items(items).open(ui, move |picked| {
        if let Some(c) = picked.and_then(|p| p.id.parse::<usize>().ok()).and_then(|i| configs.get(i).cloned()) {
            then(c);
        }
    });
}

fn ask(ui: Ui, send: &Send, asked: Asked) {
    ui.state::<Launch>().asked.set(Some(asked));
    send(json!({"type": "stat", "paths": [LAUNCH]}));
}

/// The gear: launch.json opened, made first when the folder has none.
pub fn open(ui: Ui, send: &Send) {
    ask(ui, send, Asked::Open);
}

/// Add Configuration…: one picked, put at the end of launch.json's configurations.
pub fn add_configuration(ui: Ui, send: &Send) {
    let send = send.clone();
    pick(ui, "Select a configuration to add", move |c| ask(ui, &send, Asked::Add(c)));
}

/// launch.json made with a configuration in it, and opened at it.
fn make(ui: Ui, send: &Send, config: &Value) {
    let (text, at) = insert(SKELETON, config);
    send(json!({"type": "save", "path": LAUNCH, "text": text, "modified": 0}));
    ui.open_at(LAUNCH, line_at(&text, at), send);
}

/// The configuration put in the open file's text (one undo, left to be saved), and shown.
fn put(ui: Ui, send: &Send, config: &Value) -> bool {
    let Some(tab) = ui.tab(LAUNCH).filter(|t| t.is_file()) else { return false };
    let (text, at) = insert(&tab.text(), config);
    ui.edit_to(&tab, &text);
    ui.open_at(LAUNCH, line_at(&text, at), send);
    true
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: Ui, _send: &Send) {}

/// The session's messages that are this part's, taken in: whether launch.json is there, its text come.
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let me = ui.state::<Launch>();
    match m["type"].as_str().unwrap_or("") {
        "stats" => {
            let Some(item) = m["items"].as_array().into_iter().flatten().find(|i| i["path"] == LAUNCH) else {
                return false;
            };
            let Some(asked) = me.asked.get_untracked() else { return false };
            me.asked.set(None);
            let gone = item["gone"] == true;
            match (asked, gone) {
                (Asked::Open, false) => ui.open(LAUNCH, send),
                (Asked::Open, true) => {
                    let send = send.clone();
                    pick(ui, "Select debugger", move |c| make(ui, &send, &c));
                }
                (Asked::Add(c), true) => make(ui, send, &c),
                (Asked::Add(c), false) => {
                    if !put(ui, send, &c) {
                        me.waiting.set(Some(c));
                        ui.open(LAUNCH, send);
                    }
                }
            }
        }
        "file" if m["path"] == LAUNCH => {
            if let Some(c) = me.waiting.get_untracked() {
                me.waiting.set(None);
                // The tab is made from the text once this message is taken in: put in a moment later.
                let send = send.clone();
                floem::action::exec_after(std::time::Duration::ZERO, move |_| {
                    put(ui, &send, &c);
                });
            }
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add(text: &str) -> String {
        insert(text, &json!({"name": "B", "type": "go"})).0
    }

    #[test]
    fn a_configuration_goes_at_the_end_keeping_comments() {
        let text = "{\n  // mine\n  \"version\": \"0.2.0\",\n  \"configurations\": [\n    {\"name\": \"A\"} // the first\n  ]\n}\n";
        let out = add(text);
        assert!(out.starts_with("{\n  // mine\n"));
        assert!(
            out.contains(
                "{\"name\": \"A\"},\n    {\n      \"name\": \"B\",\n      \"type\": \"go\"\n    } // the first\n  ]"
            ),
            "{out}"
        );
        // A trailing comma is kept, not doubled.
        let out = add("{\"configurations\": [{\"name\": \"A\"},\n]}");
        assert!(out.contains("{\"name\": \"A\"},\n        {") && !out.contains(",,"), "{out}");
        // An empty array, as VS Code's skeleton has it.
        let (out, at) = insert(SKELETON, &json!({"name": "B"}));
        assert!(
            out.contains("\"configurations\": [\n        {\n            \"name\": \"B\"\n        }\n    ]\n}"),
            "{out}"
        );
        assert_eq!(&out[at..at + 1], "{");
        assert_eq!(line_at(&out, at), 6);
        assert!(out.contains("// Use IntelliSense"));
    }

    #[test]
    fn brackets_in_strings_and_comments_and_other_keys_are_not_taken() {
        let text = "{\n\t\"inputs\": [ {\"id\": \"]\"} ],\n\t/* \"configurations\": [ */\n\t\"configurations\": [ ]\n}";
        let out = add(text);
        assert!(out.contains("\"inputs\": [ {\"id\": \"]\"} ],"), "{out}");
        assert!(out.contains("\"configurations\": [\n\t\t{\n\t\t\t\"name\": \"B\""), "{out}");
        // No configurations yet: they are added to the object.
        let out = add("{\n    \"version\": \"0.2.0\"\n}");
        assert!(out.contains("\"0.2.0\",\n    \"configurations\": [\n        {"), "{out}");
        let v: Value = serde_json::from_str(&out).expect("json");
        assert_eq!(v["configurations"][0]["name"], "B");
        // Not an object: the skeleton with it.
        assert!(add("").contains("\"version\": \"0.2.0\""));
    }
}
