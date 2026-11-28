//! A language server's document highlights, as VS Code's: 250 ms after the caret stops, the other places of the
//! symbol at it are asked of the file's server (`textDocument/documentHighlight`) and lit, a write in
//! `editor.wordHighlightStrongBackground`, a read in `editor.wordHighlightBackground`, a textual one in
//! `editor.wordHighlightTextBackground`, each with its mark in the overview ruler. They stay while the caret is in
//! one of them and the text is as it was; else they go and are asked again. Where a server highlights, the word's
//! places found in the text (`editor/highlights.rs`) step aside. `editor.occurrencesHighlight` "off" turns both off.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::time::Duration;

use floem::reactive::{SignalGet, SignalTrack, SignalWith};
use floem::views::editor::core::xi_rope::Rope;
use serde_json::{Value, json};

use super::super::{client, sync};
use super::{range_of, server_with};
use crate::decor::{Look, Mark, Tint};
use crate::state::{Send, Ui};

/// The decorations' owner.
const OWNER: &str = "lsp.highlights";
/// VS Code's wait after the caret stops before the highlights are asked.
const DELAY: Duration = Duration::from_millis(250);

/// The highlights lit: of which file, as of which text, where and of what kind (1 text, 2 read, 3 write).
struct Lit {
    path: String,
    text: Rope,
    ranges: Vec<(Range<usize>, u64)>,
}

thread_local! {
    static LIT: RefCell<Option<Lit>> = const { RefCell::new(None) };
    /// Counted up each time the caret moves: an answer for an earlier caret is dropped.
    static SEQ: Cell<u64> = const { Cell::new(0) };
    static ASKED: RefCell<Option<(String, i64)>> = const { RefCell::new(None) };
}

/// The highlights of an answer, as ranges of the text and their kinds (a read when it says none).
fn ranges_of(v: &Value, text: &Rope) -> Vec<(Range<usize>, u64)> {
    let all = v.as_array().map_or(&[][..], Vec::as_slice);
    let mut out: Vec<_> = all.iter().map(|h| (range_of(text, &h["range"]), h["kind"].as_u64().unwrap_or(1))).collect();
    out.retain(|(r, _)| !r.is_empty());
    out.sort_by_key(|(r, _)| r.start);
    out
}

/// Whether the caret is in (or at an end of) one of the ranges.
fn inside(ranges: &[(Range<usize>, u64)], caret: usize) -> bool {
    ranges.iter().any(|(r, _)| r.start <= caret && caret <= r.end)
}

/// The decorations of the highlights.
fn marks(text: &Rope, ranges: &[(Range<usize>, u64)]) -> Vec<Mark> {
    let lc = |o: usize| {
        let line = text.line_of_offset(o);
        (line, o - text.offset_of_line(line))
    };
    let mut out = Vec::new();
    for (r, kind) in ranges {
        let (bg, ruler): (fn(&crate::colors::Colors) -> floem::peniko::Color, fn(&crate::colors::Colors) -> _) =
            match kind {
                3 => (|c| c.word_highlight_strong, |c| c.ruler_word_highlight_strong),
                2 => (|c| c.word_highlight, |c| c.ruler_word_highlight),
                _ => (|c| c.word_highlight_text, |c| c.ruler_word_highlight),
            };
        let look = Look { bg: Some(Tint::Theme(bg)), ..Look::default() };
        let from = lc(r.start);
        out.push(Mark::Range { from, to: lc(r.end), look, hover: None });
        out.push(Mark::Ruler { line: from.0, tint: Tint::Theme(ruler) });
    }
    out
}

fn clear(ui: Ui) {
    if let Some(lit) = LIT.with(|l| l.borrow_mut().take()) {
        crate::decor::clear(ui, OWNER, &lit.path);
    }
}

/// The caret moved (or the file on screen changed): the highlights kept, or taken away and asked again soon.
fn follow(ui: Ui, send: &Send) {
    SEQ.with(|s| s.set(s.get() + 1));
    let Some((path, editor)) = ui.live.get_untracked() else { return clear(ui) };
    let on = crate::settings::now(ui, "editor.occurrencesHighlight", None).as_str() != Some("off");
    if !on || server_with(ui, &path, "documentHighlightProvider").is_none() {
        return clear(ui);
    }
    let caret = editor.cursor.with_untracked(|c| c.offset());
    let text = editor.doc().text();
    let kept = LIT.with(|l| {
        l.borrow().as_ref().is_some_and(|l| l.path == path && l.text.ptr_eq(&text) && inside(&l.ranges, caret))
    });
    if kept {
        return;
    }
    clear(ui);
    let seq = SEQ.with(Cell::get);
    let send = send.clone();
    floem::action::exec_after(DELAY, move |_| {
        if SEQ.with(Cell::get) != seq || editor.cursor.try_get_untracked().is_none() {
            return;
        }
        let Some((server, uri)) = server_with(ui, &path, "documentHighlightProvider") else { return };
        if let Some((s, id)) = ASKED.with(|a| a.borrow_mut().take()) {
            client::cancel(ui, &send, &s, id);
        }
        sync::flush(ui, &send, &path);
        let text = editor.doc().text();
        let params = json!({"textDocument": {"uri": uri}, "position": sync::position(&text, caret)});
        let id = client::request(ui, &send, &server, "textDocument/documentHighlight", params, move |ui, _, r| {
            ASKED.with(|a| a.borrow_mut().take());
            let Ok(v) = r else { return };
            if SEQ.with(Cell::get) != seq || !editor.doc().text().ptr_eq(&text) {
                return;
            }
            let ranges = ranges_of(&v, &text);
            clear(ui);
            if ranges.is_empty() {
                return;
            }
            crate::decor::set(ui, OWNER, &path, marks(&text, &ranges));
            LIT.with(|l| *l.borrow_mut() = Some(Lit { path, text, ranges }));
        });
        if let Some(id) = id {
            ASKED.with(|a| *a.borrow_mut() = Some((server, id)));
        }
    });
}

/// The capabilities told, the word's places found in the text set aside where a server highlights, and the caret
/// followed.
pub fn register(ui: Ui, send: &Send) {
    client::add_capabilities(|caps| {
        caps["textDocument"]["documentHighlight"] = json!({"dynamicRegistration": false});
    });
    crate::editor::highlights::occurrences_aside(|ui, path| {
        server_with(ui, path, "documentHighlightProvider").is_some()
    });
    let send = send.clone();
    ui.scope.create_effect(move |_| {
        ui.caret.track();
        ui.live.track();
        follow(ui, &send);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_are_read_by_kind_and_kept_while_the_caret_is_in_one() {
        let text = Rope::from("let a = 1;\na += a;\n");
        let r = |l: u64, a: u64, b: u64| json!({"start": {"line": l, "character": a}, "end": {"line": l, "character": b}});
        let v = json!([{"range": r(1, 5, 6), "kind": 2}, {"range": r(0, 4, 5), "kind": 3}, {"range": r(1, 0, 1)}]);
        let ranges = ranges_of(&v, &text);
        assert_eq!(ranges, vec![(4..5, 3), (11..12, 1), (16..17, 2)]);
        assert!(inside(&ranges, 5) && inside(&ranges, 16) && !inside(&ranges, 8));
        assert_eq!(marks(&text, &ranges).len(), 6);
        assert!(ranges_of(&Value::Null, &text).is_empty());
    }
}
