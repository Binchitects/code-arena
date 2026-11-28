//! A language server's suggestions in the suggest widget (`complete.rs`), as VS Code's: asked when the widget opens
//! (by typing, Ctrl+Space, or one of the server's trigger characters, which follow the file on screen), each with
//! its kind, its label's details, its sort and filter texts, faded when deprecated, focused when preselected.
//! Taking one puts its text edit in (in place of the range the server said, which the typing since has grown, as
//! `editor.suggest.insertMode`'s "insert"), a snippet with its tab stops; then its additional edits (an import) and
//! its command. A suggestion focused, or taken, without its documentation or its edits is resolved first
//! (`completionItem/resolve`). The list's `itemDefaults` (the edit range, the text format, the data) are applied.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use floem::reactive::{SignalGet, SignalUpdate, SignalWith};
use floem::views::editor::Editor;
use floem::views::editor::core::editor::EditType;
use floem::views::editor::core::selection::Selection;
use floem::views::editor::core::xi_rope::Rope;
use serde_json::{Value, json};

use super::super::{client, sync};
use super::{apply_edits, markdown, range_of};
use crate::complete::{self, Ask, Item, Kind};
use crate::state::{Send, Ui};

/// A server's suggestion, read.
#[derive(Clone, Debug, Default, PartialEq)]
struct Suggestion {
    /// Its label, with its label details' detail (a function's parameters) after it.
    label: String,
    kind: u64,
    detail: String,
    docs: String,
    filter: String,
    sort: String,
    /// What is put in: a snippet's body when `snippet`.
    text: String,
    snippet: bool,
    /// Where it goes, in the text asked about: from, the end of what it is put in place of (the insert range's).
    /// None: in place of the word typed.
    range: Option<(usize, usize)>,
    deprecated: bool,
    preselect: bool,
    additional: Vec<Value>,
    command: Option<Value>,
}

/// What a list of suggestions was asked about: the server, the file, its text then, the caret then and the start of
/// the word typed, the list's defaults, and whether the server resolves its suggestions.
struct Asked {
    server: String,
    path: String,
    text: Rope,
    caret: usize,
    word_start: usize,
    defaults: Value,
    resolves: bool,
}

thread_local! {
    /// The request asked last (its server, its id, the widget's opening it is for): cancelled when another is asked.
    static ASKED: RefCell<Option<(String, i64, u64)>> = const { RefCell::new(None) };
}

/// The items of an answer (a CompletionList, or a list) and its defaults.
fn items_of(v: &Value) -> (&[Value], &Value) {
    match v {
        Value::Array(a) => (a, &Value::Null),
        v => (v["items"].as_array().map_or(&[][..], Vec::as_slice), &v["itemDefaults"]),
    }
}

/// An edit's range (a Range, or an InsertReplaceEdit's insert range) as offsets of the text.
fn edit_range(e: &Value, text: &Rope) -> Option<(usize, usize)> {
    let r = if e["range"].is_object() { &e["range"] } else { &e["insert"] };
    r.is_object().then(|| {
        let r = range_of(text, r);
        (r.start, r.end)
    })
}

/// A suggestion read with the list's defaults, against the text asked about (the word typed from `word_start`).
fn read(item: &Value, defaults: &Value, text: &Rope, word_start: usize) -> Suggestion {
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let name = s(&item["label"]);
    let label = format!("{name}{}", s(&item["labelDetails"]["detail"]));
    let detail = item["detail"].as_str().filter(|d| !d.is_empty()).map_or_else(|| s(&item["labelDetails"]["description"]), str::to_string);
    let format = item["insertTextFormat"].as_u64().or(defaults["insertTextFormat"].as_u64()).unwrap_or(1);
    let (range, new_text) = if item["textEdit"].is_object() {
        (edit_range(&item["textEdit"], text), item["textEdit"]["newText"].as_str())
    } else if defaults["editRange"].is_object() {
        let range = if defaults["editRange"]["insert"].is_object() {
            edit_range(&defaults["editRange"], text)
        } else {
            edit_range(&json!({"range": defaults["editRange"]}), text)
        };
        (range, item["textEditText"].as_str().or(item["insertText"].as_str()))
    } else {
        (None, item["insertText"].as_str())
    };
    let mut filter = item["filterText"].as_str().unwrap_or(&name).to_string();
    // What the range takes before the word typed (a "." it puts something else in place of) is not matched.
    if let Some((from, _)) = range.filter(|(from, _)| *from < word_start && word_start <= text.len()) {
        let before = text.slice_to_cow(from..word_start).to_string();
        if let Some(rest) = filter.strip_prefix(before.as_str()) {
            filter = rest.to_string();
        }
    }
    let tags = item["tags"].as_array().is_some_and(|t| t.iter().any(|t| t == 1));
    Suggestion {
        kind: item["kind"].as_u64().unwrap_or(1),
        detail,
        docs: markdown(&item["documentation"]).join("\n\n"),
        sort: item["sortText"].as_str().unwrap_or(&name).to_string(),
        text: new_text.unwrap_or(&name).to_string(),
        snippet: format == 2,
        range,
        deprecated: item["deprecated"] == true || tags,
        preselect: item["preselect"] == true,
        additional: item["additionalTextEdits"].as_array().cloned().unwrap_or_default(),
        command: Some(item["command"].clone()).filter(|c| c["command"].is_string()),
        label,
        filter,
    }
}

/// A suggestion with the fields of its resolved form in place of its own.
fn merged(mut raw: Value, resolved: Value) -> Value {
    if let (Some(to), Value::Object(from)) = (raw.as_object_mut(), resolved) {
        to.extend(from);
    }
    raw
}

/// Where a suggestion taken goes now, the caret at `caret` (`typed`: the word typed): from its range's start to
/// its end grown by what was typed since it was asked about (`asked`: the caret then).
fn spot(range: Option<(usize, usize)>, typed: Range<usize>, asked: usize, len: usize) -> Range<usize> {
    let Some((from, end)) = range else { return typed };
    let grown = typed.end as isize - asked as isize;
    let to = ((end as isize + grown).max(from as isize) as usize).min(len);
    from.min(len)..to
}

/// A server's command after a suggestion: one of the window's (`editor.action.triggerParameterHints`), else the
/// server's own when it said it runs it (`workspace/executeCommand`).
fn run_command(ui: Ui, send: &Send, server: &str, command: Option<&Value>) {
    let Some((id, command)) = command.and_then(|c| Some((c["command"].as_str()?, c))) else { return };
    if crate::commands::find(id).is_some() {
        crate::commands::run(ui, send, id);
        return;
    }
    let runs = client::capabilities(ui, server)
        .is_some_and(|c| c["executeCommandProvider"]["commands"].as_array().is_some_and(|a| a.iter().any(|x| x == id)));
    if runs {
        let mut params = json!({"command": id});
        if command["arguments"].is_array() {
            params["arguments"] = command["arguments"].clone();
        }
        client::request(ui, send, server, "workspace/executeCommand", params, |_, _, _| {});
    }
}

/// A suggestion resolved by its server: `then` has it with what the server added (as it was when it fails).
fn resolve(ui: Ui, send: &Send, asked: &Asked, raw: Value, then: impl FnOnce(Ui, &Send, Value) + 'static) {
    let back = raw.clone();
    client::request(ui, send, &asked.server, "completionItem/resolve", raw, move |ui, send, r| {
        let raw = match r {
            Ok(v) if v.is_object() => merged(back, v),
            _ => back,
        };
        then(ui, send, raw)
    });
}

/// A server's suggestion as the widget's (`resolved`: what the server adds on resolving it is in it already).
fn make(ui: Ui, send: &Send, asked: &Rc<Asked>, raw: Value, resolved: bool) -> Item {
    let s = Rc::new(read(&raw, &asked.defaults, &asked.text, asked.word_start));
    let plain = if s.snippet { crate::snippets::body::plain(&s.text) } else { s.text.clone() };
    let mut item = Item::new(s.label.clone(), Kind::from_lsp(s.kind))
        .detail(s.detail.clone())
        .docs(s.docs.clone())
        .filter(s.filter.clone())
        .sort(s.sort.clone())
        .insert(plain)
        .deprecated(s.deprecated)
        .preselect(s.preselect);
    let resolves = asked.resolves && !resolved;
    if resolves && (s.docs.is_empty() || s.detail.is_empty()) {
        let (send, asked, raw) = (send.clone(), asked.clone(), raw.clone());
        item = item.on_resolve(move |ui, done| {
            let again = asked.clone();
            resolve(ui, &send, &asked, raw.clone(), move |ui, send, raw| done(ui, make(ui, send, &again, raw, true)));
        });
    }
    let (send, asked) = (send.clone(), asked.clone());
    item.on_accept(move |editor, typed| accept(ui, &send, &asked, &s, &raw, resolves, editor, typed))
}

/// A suggestion taken: its text in its place, then its additional edits and its command (once resolved, when the
/// server adds them then).
#[allow(clippy::too_many_arguments)]
fn accept(
    ui: Ui,
    send: &Send,
    asked: &Rc<Asked>,
    s: &Suggestion,
    raw: &Value,
    resolves: bool,
    editor: &Editor,
    typed: Range<usize>,
) {
    let len = editor.doc().text().len();
    let at = spot(s.range, typed.clone(), asked.caret, len);
    if s.snippet {
        crate::snippets::insert(ui, &asked.path, editor, at.clone(), &s.text, "");
    } else {
        editor.doc().edit_single(Selection::region(at.start, at.end), &s.text, EditType::Completion);
        editor.cursor.update(|c| c.set_insert(Selection::caret(at.start + s.text.len())));
    }
    // What the suggestion took the place of, in the text asked about.
    let (from, to) = (at.start, asked.caret.max(s.range.map_or(0, |r| r.1)));
    if !resolves || !s.additional.is_empty() {
        apply_edits(editor, &asked.text, &s.additional, from, to);
        return run_command(ui, send, &asked.server, s.command.as_ref());
    }
    let (editor, again, command) = (editor.clone(), asked.clone(), s.command.clone());
    resolve(ui, send, asked, raw.clone(), move |ui, send, raw| {
        let r = read(&raw, &again.defaults, &again.text, again.word_start);
        if editor.cursor.try_get_untracked().is_some() {
            apply_edits(&editor, &again.text, &r.additional, from, to);
        }
        run_command(ui, send, &again.server, r.command.as_ref().or(command.as_ref()));
    });
}

/// The widget opened: the file's server asked (its answer delivered later), the request before cancelled.
fn ask(ui: Ui, send: &Send, ask: &Ask) {
    if ask.now_only {
        return;
    }
    let Some((server, uri)) = super::server_with(ui, ask.path, "completionProvider") else { return };
    let Some((path, editor)) = ui.live.get_untracked().filter(|(p, _)| p == ask.path) else { return };
    sync::flush(ui, send, &path);
    let text = editor.doc().text();
    let context = match ask.trigger {
        Some(c) => json!({"triggerKind": 2, "triggerCharacter": c.to_string()}),
        None => json!({"triggerKind": 1}),
    };
    if let Some((s, id, _)) = ASKED.with(|a| a.borrow_mut().take()) {
        client::cancel(ui, send, &s, id);
    }
    let resolves = client::capabilities(ui, &server)
        .is_some_and(|c| c["completionProvider"]["resolveProvider"] == true);
    let params =
        json!({"textDocument": {"uri": uri}, "position": sync::position(&text, ask.offset), "context": context});
    let (seq, caret, word_start) = (ask.seq, ask.offset, ask.offset.saturating_sub(ask.word.len()));
    let answering = server.clone();
    let id = client::request(ui, send, &server, "textDocument/completion", params, move |ui, send, r| {
        ASKED.with(|a| {
            if a.borrow().as_ref().is_some_and(|(_, _, s)| *s == seq) {
                a.borrow_mut().take();
            }
        });
        let Ok(v) = r else { return };
        let (items, defaults) = items_of(&v);
        let asked = Rc::new(Asked {
            server: answering,
            path,
            text,
            caret,
            word_start,
            defaults: defaults.clone(),
            resolves,
        });
        let items = items
            .iter()
            .map(|raw| {
                let mut raw = raw.clone();
                // The list's data is each suggestion's that has none, for its resolving.
                if raw.get("data").is_none() && !defaults["data"].is_null() {
                    raw["data"] = defaults["data"].clone();
                }
                make(ui, send, &asked, raw, false)
            })
            .collect();
        complete::deliver(ui, client::COMPLETION, seq, items);
    });
    if let Some(id) = id {
        ASKED.with(|a| *a.borrow_mut() = Some((server, id, seq)));
    }
}

/// The trigger characters of the server of the file on screen.
fn triggers(ui: Ui, path: &str) -> Vec<char> {
    let Some(caps) = client::server_for(ui, path).and_then(|id| client::capabilities(ui, &id)) else {
        return Vec::new();
    };
    let chars = caps["completionProvider"]["triggerCharacters"].as_array().cloned().unwrap_or_default();
    let mut out: Vec<char> = chars.iter().filter_map(|c| c.as_str()?.chars().next()).collect();
    out.dedup();
    out
}

fn provide(send: &Send, triggers: &[char]) {
    let send = send.clone();
    complete::provide(client::COMPLETION, triggers, move |ui, a| {
        ask(ui, &send, a);
        Vec::new()
    });
}

/// The capabilities told, and the provider (again with the trigger characters of the file on screen's server).
pub fn register(ui: Ui, send: &Send) {
    client::add_capabilities(|caps| {
        caps["textDocument"]["completion"] = json!({
            "dynamicRegistration": false,
            "contextSupport": true,
            "completionItem": {
                "snippetSupport": true,
                "commitCharactersSupport": false,
                "documentationFormat": ["markdown", "plaintext"],
                "deprecatedSupport": true,
                "preselectSupport": true,
                "tagSupport": {"valueSet": [1]},
                "insertReplaceSupport": true,
                "resolveSupport": {"properties": ["documentation", "detail", "additionalTextEdits", "command"]},
                "insertTextModeSupport": {"valueSet": [1]},
                "labelDetailsSupport": true
            },
            "completionItemKind": {"valueSet": (1..=25).collect::<Vec<u64>>()},
            "insertTextMode": 1,
            "completionList": {"itemDefaults": ["editRange", "insertTextFormat", "data"]}
        });
    });
    provide(send, &[]);
    client::status_for(ui, "");
    let send = send.clone();
    ui.scope.create_effect(move |before: Option<Vec<char>>| {
        let path = ui.live.with(|l| l.as_ref().map(|(p, _)| p.clone()));
        let now = path
            .map(|p| {
                // Followed: the server's state (its capabilities come with its being ready).
                client::status_for(ui, crate::language::now(ui, &p));
                triggers(ui, &p)
            })
            .unwrap_or_default();
        if before.as_ref().is_some_and(|b| *b != now) {
            provide(&send, &now);
        }
        now
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: u64, character: u64) -> Value {
        json!({"line": line, "character": character})
    }

    #[test]
    fn a_suggestion_is_read_with_its_edit_and_the_lists_defaults() {
        let text = Rope::from("let x = foo.ba\n");
        // "ba" typed from offset 12, the caret at 14.
        let item = json!({"label": "bar", "kind": 2, "labelDetails": {"detail": "(n)", "description": "mod"},
            "documentation": {"kind": "markdown", "value": "Does **bar**."}, "deprecated": true, "preselect": true,
            "textEdit": {"insert": {"start": at(0, 12), "end": at(0, 14)}, "replace": {"start": at(0, 12), "end": at(0, 14)},
                "newText": "bar($1)"}, "insertTextFormat": 2});
        let s = read(&item, &Value::Null, &text, 12);
        assert_eq!((s.label.as_str(), s.detail.as_str(), s.docs.as_str()), ("bar(n)", "mod", "Does **bar**."));
        assert_eq!((s.filter.as_str(), s.sort.as_str(), s.text.as_str()), ("bar", "bar", "bar($1)"));
        assert!(s.snippet && s.deprecated && s.preselect);
        assert_eq!(s.range, Some((12, 14)));
        assert_eq!(Kind::from_lsp(s.kind), Kind::Method);

        // The list's edit range and text format, its text edit text; a "." the range takes is not matched.
        let defaults = json!({"editRange": {"start": at(0, 11), "end": at(0, 14)}, "insertTextFormat": 1});
        let item = json!({"label": "baz", "filterText": ".baz", "textEditText": "?.baz", "tags": [1], "sortText": "0"});
        let s = read(&item, &defaults, &text, 12);
        assert_eq!((s.filter.as_str(), s.text.as_str(), s.sort.as_str()), ("baz", "?.baz", "0"));
        assert_eq!(s.range, Some((11, 14)));
        assert!(!s.snippet && s.deprecated);

        // No edit: the insert text in place of the word typed.
        let s = read(&json!({"label": "x", "insertText": "xs"}), &Value::Null, &text, 12);
        assert_eq!((s.range, s.text.as_str()), (None, "xs"));
        let list = json!([{"label": "a"}]);
        let (items, defaults) = items_of(&list);
        assert_eq!((items.len(), defaults), (1, &Value::Null));
    }

    #[test]
    fn a_suggestion_taken_grows_its_range_by_what_was_typed_since() {
        // Asked with the caret at 14, the range 12..14; "r" typed since: 12..15.
        assert_eq!(spot(Some((12, 14)), 12..15, 14, 20), 12..15);
        // Backspace since: 12..13.
        assert_eq!(spot(Some((12, 14)), 12..13, 14, 20), 12..13);
        assert_eq!(spot(None, 3..5, 5, 20), 3..5);
        assert_eq!(spot(Some((12, 14)), 12..15, 14, 13), 12..13);
    }

    #[test]
    fn the_server_is_asked_at_the_caret_and_a_suggestion_taken_is_resolved_for_its_import_and_command() {
        use super::super::tests::{from_server, ready, to_server};
        let caps = json!({"textDocumentSync": 2, "completionProvider": {"resolveProvider": true, "triggerCharacters": ["."]},
            "executeCommandProvider": {"commands": ["ra.applied"]}});
        let (ui, send, asked, client, told, editor) = ready("fn main() { foo.ba }\n", caps);
        assert_eq!(told["textDocument"]["completion"]["completionItem"]["snippetSupport"], true);
        assert_eq!(triggers(ui, "src/main.rs"), vec!['.']);
        editor.cursor.update(|c| c.set_insert(Selection::caret(18)));
        let a = Ask {
            path: "src/main.rs",
            lang: Some("rust"),
            line: 0,
            col: 18,
            offset: 18,
            word: "ba",
            trigger: Some('.'),
            explicit: false,
            seq: 1,
            now_only: false,
        };
        ask(ui, &send, &a);
        let sent = to_server(&asked, "textDocument/completion");
        assert_eq!(sent[0]["params"]["position"], at(0, 18));
        assert_eq!(sent[0]["params"]["context"], json!({"triggerKind": 2, "triggerCharacter": "."}));
        // Asked again: the first is cancelled.
        ask(ui, &send, &a);
        assert_eq!(to_server(&asked, "$/cancelRequest")[0]["params"]["id"], sent[0]["id"]);

        let asked_about = Rc::new(Asked {
            server: "rust-analyzer".into(),
            path: "src/main.rs".into(),
            text: editor.doc().text(),
            caret: 18,
            word_start: 16,
            defaults: Value::Null,
            resolves: true,
        });
        let raw = json!({"label": "bar", "kind": 2, "data": 7,
            "textEdit": {"range": {"start": at(0, 16), "end": at(0, 18)}, "newText": "bar()"}});
        let item = make(ui, &send, &asked_about, raw, false);
        assert!(item.resolve.is_some(), "resolved when focused: it has no documentation");
        (item.accept.clone().expect("taken"))(&editor, 16..18);
        assert_eq!(editor.doc().text().to_string(), "fn main() { foo.bar() }\n");
        let resolve = to_server(&asked, "completionItem/resolve");
        assert_eq!(resolve[0]["params"]["data"], 7);
        let import = json!({"range": {"start": at(0, 0), "end": at(0, 0)}, "newText": "use x::bar;\n"});
        let answer = json!({"label": "bar", "additionalTextEdits": [import], "command": {"command": "ra.applied", "title": ""}});
        from_server(ui, &send, &client, json!({"id": resolve[0]["id"], "result": answer}));
        assert_eq!(editor.doc().text().to_string(), "use x::bar;\nfn main() { foo.bar() }\n");
        // The caret stays after the suggestion.
        assert_eq!(editor.cursor.with_untracked(|c| c.offset()), 12 + 21);
        assert_eq!(to_server(&asked, "workspace/executeCommand")[0]["params"]["command"], "ra.applied");
    }

    #[test]
    fn a_resolved_suggestion_has_the_servers_fields_in_place_of_its_own() {
        let raw = json!({"label": "a", "data": 1});
        assert_eq!(merged(raw, json!({"documentation": "d", "data": 2})), json!({"label": "a", "data": 2, "documentation": "d"}));
    }
}
