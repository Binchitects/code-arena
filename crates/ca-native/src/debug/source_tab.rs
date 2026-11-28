//! A source outside the folder that a debug session named (a library's header, the runtime's file): shown
//! read-only in a tab of its own, "debug-source:PATH", its text as the driver read it, at the line asked for.

use std::rc::Rc;

use floem::reactive::{SignalGet, SignalUpdate, SignalWith};
use floem::views::Decorators;
use floem::views::editor::Editor;
use floem::views::editor::command::CommandExecuted;
use floem::views::editor::keypress::KeypressMap;
use floem::views::editor::keypress::key::KeyInput;
use floem::views::editor::text_document::TextDocument;
use floem::{AnyView, IntoView};

use crate::editor::{folding, kinds};
use crate::state::{Send, Tab, Ui};

/// The kind's name, what its tabs' paths begin with.
pub const KIND: &str = "debug-source";

/// What it adds to the window's registries, once at start.
pub fn register() {
    kinds::add(
        kinds::kind(KIND, |_ui, rest| format!("{} (read-only)", rest.rsplit(['/', '\\']).next().unwrap_or(rest)), view)
            .icon("file-code"),
    );
}

/// The source shown at a line (from 1): its tab made with its text, or the one open shown again.
pub fn show(ui: Ui, path: &str, text: &str, line: usize) {
    let tab_path = format!("{KIND}:{path}");
    match ui.tab(&tab_path) {
        Some(tab) => {
            if tab.text() != text {
                ui.replace(&tab, text);
            }
        }
        None => {
            let doc = Rc::new(TextDocument::new(ui.scope, text));
            let tab = Tab {
                path: tab_path.clone(),
                file: path.to_string(),
                colours: crate::highlight::Colours::new(doc.clone(), path),
                doc,
                dirty: ui.scope.create_rw_signal(false),
                diff: None,
                kind: Some(KIND),
            };
            ui.tabs.update(|t| t.push(tab));
        }
    }
    LINE.with(|l| l.borrow_mut().insert(tab_path.clone(), line));
    if ui.active.with_untracked(|a| a.as_deref() != Some(tab_path.as_str())) {
        ui.active.set(Some(tab_path));
    }
}

thread_local! {
    /// The line each source tab was asked to show.
    static LINE: std::cell::RefCell<std::collections::HashMap<String, usize>> = Default::default();
}

fn view(ui: Ui, _send: Send, tab: &Tab) -> AnyView {
    tab.colours.set_theme(crate::highlight::theme_of(&ui.theme_json()));
    let doc = crate::decor::doc(tab.doc.clone(), &tab.path);
    let editor = Editor::new(floem::reactive::Scope::current(), doc, tab.colours.clone(), false);
    editor.read_only.set(true);
    let map = Rc::new(KeypressMap::default());
    // The window's keys work here as in any editor (F5, Shift+F5, Ctrl+P); the editor's own move the caret.
    let ed = folding::view(ui, editor.clone(), &tab.doc, &tab.path, move |editor, press, mods| {
        if crate::commands::waiting().is_some()
            && let KeyInput::Keyboard(key, _) = &press.key
        {
            let mut ran = false;
            crate::editor::tell(ui, |send| {
                ran = crate::commands::press(ui, send, key, mods) != crate::commands::Pressed::Free;
            });
            if ran {
                return CommandExecuted::Yes;
            }
        }
        if crate::editor::keys::editor_key(ui, press, mods) {
            return CommandExecuted::Yes;
        }
        match crate::editor::keys::default_key(&map, editor, press, mods) {
            CommandExecuted::No => {
                if let KeyInput::Keyboard(key, _) = &press.key
                    && crate::keys_hook::editor(ui, key, mods)
                {
                    crate::editor::tell(ui, |send| crate::workbench::key(ui, send, key, mods));
                }
                CommandExecuted::No
            }
            done => done,
        }
    })
    .style(move |s| crate::editor::editor_look(s, &ui.colors.get(), true));
    if let Some(line) = LINE.with(|l| l.borrow().get(&tab.path).copied()) {
        crate::editor::go_to_line(&editor, &tab.path, line);
    }
    ed.into_any()
}
