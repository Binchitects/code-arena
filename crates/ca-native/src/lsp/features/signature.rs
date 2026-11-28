//! A language server's signature help, as VS Code's parameter hints: a box over the line of the caret with the
//! signature of the call typed in, its active parameter bold in `editorHoverWidget.highlightForeground`, that
//! parameter's documentation and the signature's under it (Markdown). It opens when one of the server's trigger
//! characters is typed (`(`, `,`), by Trigger Parameter Hints (Ctrl+Shift+Space), or by a suggestion's command; open,
//! it is asked again as the caret moves or the text changes (a retrigger, with the help shown), and closes when the
//! server has none, on Escape, or when the editor goes. With more than one signature, "1/3" and Up and Down (or
//! Alt+Up and Alt+Down) go through them. `editor.parameterHints.enabled` turns it off.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use floem::keyboard::{Key, Modifiers, NamedKey};
use floem::reactive::{RwSignal, SignalGet, SignalTrack, SignalUpdate, SignalWith, create_memo};
use floem::text::{Attrs, AttrsList, FamilyOwned, TextLayout, Weight};
use floem::views::editor::core::cursor::CursorAffinity;
use floem::views::{Decorators, dyn_container, empty, h_stack, label, rich_text, scroll, v_stack};
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use super::super::{client, sync};
use super::{markdown, server_with};
use crate::state::{Send, Ui};
use crate::widgets::MONO_FONT;

/// VS Code's box: at most 440 px wide; its documentation scrolls past 250 px.
const WIDTH: f64 = 440.0;
const DOCS_HEIGHT: f64 = 250.0;
/// The wait before asking, so a burst of keys asks once.
const DELAY: Duration = Duration::from_millis(40);

/// A signature, read: its label, its parameters' places in it, the active one, and the documentation.
#[derive(Clone, Debug, PartialEq)]
struct Signature {
    label: String,
    params: Vec<Range<usize>>,
    active: Option<usize>,
    docs: Vec<String>,
    param_docs: Vec<Vec<String>>,
}

/// A server's signature help, read, and as it was sent (told back on a retrigger).
#[derive(Clone, Debug, PartialEq)]
struct Help {
    signatures: Vec<Signature>,
    active: usize,
    raw: Value,
}

/// Where the box goes, in the window: the caret's left, its line's top and bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    x: f64,
    top: f64,
    bottom: f64,
}

#[derive(Clone, Copy)]
struct Hints {
    shown: RwSignal<Option<Rc<Help>>>,
    place: RwSignal<Option<Place>>,
    /// The box's height as laid out, to put it over the line.
    height: RwSignal<f64>,
}

impl crate::ext::State for Hints {
    fn new(ui: Ui) -> Self {
        Hints {
            shown: ui.scope.create_rw_signal(None),
            place: ui.scope.create_rw_signal(None),
            height: ui.scope.create_rw_signal(0.0),
        }
    }
}

thread_local! {
    /// The character just typed and the offset before it.
    static TYPED: Cell<Option<(char, usize)>> = const { Cell::new(None) };
    /// Counted up for each asking: an answer to one before is dropped.
    static SEQ: Cell<u64> = const { Cell::new(0) };
    static ASKED: RefCell<Option<(String, i64)>> = const { RefCell::new(None) };
}

/// A parameter's label in its signature's: a text in it (its first place after the parameter before), or its
/// UTF-16 offsets; as bytes of the label.
fn param_range(label: &str, param: &Value, after: usize) -> Option<Range<usize>> {
    match param {
        Value::String(s) if !s.is_empty() => {
            let from = label.get(after..)?.find(s.as_str()).map(|i| after + i).or_else(|| label.find(s.as_str()))?;
            Some(from..from + s.len())
        }
        Value::Array(a) if a.len() == 2 => {
            let (start, end) = (a[0].as_u64()? as usize, a[1].as_u64()? as usize);
            let byte = |units: usize| {
                let mut n = 0;
                for (i, c) in label.char_indices() {
                    if n >= units {
                        return i;
                    }
                    n += c.len_utf16();
                }
                label.len()
            };
            let (a, b) = (byte(start), byte(end));
            (a <= b).then_some(a..b)
        }
        _ => None,
    }
}

/// A server's answer read; none when it has no signature.
fn read(v: &Value) -> Option<Help> {
    let all = v["signatures"].as_array().filter(|s| !s.is_empty())?;
    let top = v["activeParameter"].as_u64();
    let signatures: Vec<Signature> = all
        .iter()
        .map(|s| {
            let label = s["label"].as_str().unwrap_or("").to_string();
            let mut after = 0;
            let mut params = Vec::new();
            let mut param_docs = Vec::new();
            for p in s["parameters"].as_array().map_or(&[][..], Vec::as_slice) {
                let r = param_range(&label, &p["label"], after).unwrap_or(0..0);
                after = r.end.max(after);
                params.push(r);
                param_docs.push(markdown(&p["documentation"]));
            }
            let active = s["activeParameter"].as_u64().or(top).map(|n| n as usize).filter(|n| *n < params.len());
            Signature { label, params, active, docs: markdown(&s["documentation"]), param_docs }
        })
        .collect();
    let active = (v["activeSignature"].as_u64().unwrap_or(0) as usize).min(signatures.len() - 1);
    Some(Help { signatures, active, raw: v.clone() })
}

/// The next signature shown, by `by` (round the list).
fn turn(help: &Help, by: isize) -> Help {
    let n = help.signatures.len() as isize;
    Help { active: (help.active as isize + by).rem_euclid(n.max(1)) as usize, ..help.clone() }
}

fn close(ui: Ui) {
    SEQ.with(|s| s.set(s.get() + 1));
    let h = ui.state::<Hints>();
    if h.shown.with_untracked(Option::is_some) {
        h.shown.set(None);
    }
}

fn is_open(ui: Ui) -> bool {
    ui.state::<Hints>().shown.with_untracked(Option::is_some)
}

/// Where the box goes for the caret of the editor on screen; none when it is out of sight.
fn place_now(ui: Ui) -> Option<Place> {
    let (_, editor) = ui.live.get_untracked()?;
    let caret = editor.cursor.try_with_untracked(|c| c.map(|c| c.offset()))?;
    let (o, v) = (editor.window_origin.get_untracked(), editor.viewport.get_untracked());
    let (top, bottom) = editor.points_of_offset(caret, CursorAffinity::Forward);
    if bottom.y == 0.0 {
        return None;
    }
    let (top_y, bottom_y) = (o.y + top.y - v.y0, o.y + bottom.y - v.y0);
    if bottom_y <= o.y || top_y >= o.y + v.height() {
        return None;
    }
    Some(Place { x: (o.x + top.x - v.x0).max(0.0), top: top_y, bottom: bottom_y })
}

/// Asks the file's server for the help at the caret: `kind` 1 invoked, 2 by a character typed, 3 the text or the
/// caret changed; a retrigger when it is shown.
fn ask(ui: Ui, send: &Send, kind: u8, trigger: Option<char>) {
    SEQ.with(|s| s.set(s.get() + 1));
    let seq = SEQ.with(Cell::get);
    let send = send.clone();
    floem::action::exec_after(DELAY, move |_| {
        if SEQ.with(Cell::get) != seq {
            return;
        }
        let Some((path, editor)) = ui.live.get_untracked() else { return close(ui) };
        let lang = crate::language::of(ui, &path);
        let enabled = crate::settings::now(ui, "editor.parameterHints.enabled", lang).as_bool() != Some(false);
        let Some((server, uri)) = server_with(ui, &path, "signatureHelpProvider").filter(|_| enabled) else {
            return close(ui);
        };
        let Some(caret) = editor.cursor.try_with_untracked(|c| c.map(|c| c.offset())) else { return close(ui) };
        if let Some((s, id)) = ASKED.with(|a| a.borrow_mut().take()) {
            client::cancel(ui, &send, &s, id);
        }
        sync::flush(ui, &send, &path);
        let text = editor.doc().text();
        let shown = ui.state::<Hints>().shown.get_untracked();
        let mut context = json!({"triggerKind": kind, "isRetrigger": shown.is_some()});
        if let Some(c) = trigger {
            context["triggerCharacter"] = json!(c.to_string());
        }
        if let Some(help) = &shown {
            let mut active = help.raw.clone();
            active["activeSignature"] = json!(help.active);
            context["activeSignatureHelp"] = active;
        }
        let params =
            json!({"textDocument": {"uri": uri}, "position": sync::position(&text, caret), "context": context});
        let id = client::request(ui, &send, &server, "textDocument/signatureHelp", params, move |ui, _, r| {
            ASKED.with(|a| a.borrow_mut().take());
            if SEQ.with(Cell::get) != seq {
                return;
            }
            let Ok(v) = r else { return };
            let Some(help) = read(&v) else { return close(ui) };
            let h = ui.state::<Hints>();
            let place = place_now(ui);
            if h.place.with_untracked(|p| *p != place) {
                h.place.set(place);
            }
            if h.shown.with_untracked(|s| s.as_deref() != Some(&help)) {
                h.shown.set(Some(Rc::new(help)));
            }
        });
        if let Some(id) = id {
            ASKED.with(|a| *a.borrow_mut() = Some((server, id)));
        }
    });
}

/// The server's characters (`triggerCharacters`, and `retriggerCharacters` while it is shown).
fn triggers_of(ui: Ui, path: &str, open: bool) -> Vec<char> {
    let Some(caps) = client::server_for(ui, path).and_then(|id| client::capabilities(ui, &id)) else {
        return Vec::new();
    };
    let p = &caps["signatureHelpProvider"];
    let mut keys = vec![&p["triggerCharacters"]];
    if open {
        keys.push(&p["retriggerCharacters"]);
    }
    keys.into_iter().filter_map(Value::as_array).flatten().filter_map(|c| c.as_str()?.chars().next()).collect()
}

/// The caret moved or the text changed: asked for a trigger character just typed, asked again while shown.
fn follow(ui: Ui, send: &Send) {
    let typed = TYPED.with(Cell::take);
    let Some((path, editor)) = ui.live.get_untracked() else { return close(ui) };
    let open = is_open(ui);
    let caret = editor.cursor.with_untracked(|c| c.offset());
    let typed = typed.filter(|(c, before)| before + c.len_utf8() == caret).map(|(c, _)| c);
    match typed {
        Some(c) if triggers_of(ui, &path, open).contains(&c) => ask(ui, send, 2, Some(c)),
        _ if open => ask(ui, send, 3, None),
        _ => {}
    }
}

/// A key in the editor: a character typed is kept for the caret's move; Escape closes the box; Up and Down (Alt+Up,
/// Alt+Down) go through the signatures when there are more than one.
pub fn key(ui: Ui, key: &Key, mods: Modifiers) -> bool {
    let plain = !mods.intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::META);
    if let Key::Character(c) = key {
        if let (true, Some(ch), Some((_, editor))) = (plain, c.chars().next(), ui.live.get_untracked()) {
            TYPED.with(|t| t.set(Some((ch, editor.cursor.with_untracked(|c| c.offset())))));
        }
        return false;
    }
    let h = ui.state::<Hints>();
    let Some(help) = h.shown.get_untracked() else { return false };
    let alt =
        mods.contains(Modifiers::ALT) && !mods.intersects(Modifiers::CONTROL | Modifiers::META | Modifiers::SHIFT);
    let bare = plain && !mods.contains(Modifiers::SHIFT);
    let many = help.signatures.len() > 1;
    match key {
        Key::Named(NamedKey::Escape) if plain => {
            close(ui);
            true
        }
        Key::Named(NamedKey::ArrowUp) if many && (bare || alt) => {
            h.shown.set(Some(Rc::new(turn(&help, -1))));
            true
        }
        Key::Named(NamedKey::ArrowDown) if many && (bare || alt) => {
            h.shown.set(Some(Rc::new(turn(&help, 1))));
            true
        }
        _ => false,
    }
}

/// The signature's label laid out in the editor's font, its active parameter bold and lit.
fn label_layout(sig: &Signature, c: &crate::colors::Colors, size: f32) -> TextLayout {
    let family: Vec<FamilyOwned> = FamilyOwned::parse_list(&MONO_FONT).collect();
    let base = Attrs::new().family(&family).font_size(size).color(c.hover_fg);
    let mut attrs = AttrsList::new(base);
    if let Some(r) = sig.active.and_then(|i| sig.params.get(i)).filter(|r| !r.is_empty() && r.end <= sig.label.len()) {
        attrs.add_span(r.clone(), base.color(c.hover_highlight).weight(Weight::BOLD));
    }
    let mut layout = TextLayout::new();
    layout.set_text(&sig.label, attrs);
    layout
}

/// The box's content for a signature of the help.
fn content(ui: Ui, help: Rc<Help>) -> AnyView {
    let t = ui.colors;
    let size = crate::settings::now(ui, "editor.fontSize", None).as_f64().unwrap_or(14.0) as f32;
    let sig = help.signatures[help.active].clone();
    let n = help.signatures.len();
    let count = format!("{}/{}", help.active + 1, n);
    let arrows: AnyView = if n > 1 {
        let step = move |by: isize| {
            move || {
                let h = ui.state::<Hints>();
                if let Some(help) = h.shown.get_untracked() {
                    h.shown.set(Some(Rc::new(turn(&help, by))));
                }
            }
        };
        let (up, down) = (step(-1), step(1));
        v_stack((
            crate::icons::icon("chevron-up", 16.0).on_click_stop(move |_| up()),
            label(move || count.clone()).style(|s| s.font_size(12.0)),
            crate::icons::icon("chevron-down", 16.0).on_click_stop(move |_| down()),
        ))
        .style(|s| s.items_center().padding_right(6.0).flex_shrink(0.0_f32).cursor(floem::style::CursorStyle::Pointer))
        .into_any()
    } else {
        empty().into_any()
    };
    let shown = sig.clone();
    let line = rich_text(move || label_layout(&shown, &t.get(), size)).style(|s| s.flex_grow(1.0_f32).min_width(0.0));
    let mut docs: Vec<String> = sig.active.and_then(|i| sig.param_docs.get(i)).cloned().unwrap_or_default();
    docs.extend(sig.docs.iter().cloned());
    let docs_view: AnyView = if docs.is_empty() {
        empty().into_any()
    } else {
        let md = docs.join("\n\n");
        scroll(crate::prose::answer(ui, floem::reactive::create_rw_signal(md)))
            .style(move |s| {
                s.max_height(DOCS_HEIGHT)
                    .width_full()
                    .padding_top(4.0)
                    .margin_top(4.0)
                    .border_top(1.0)
                    .border_color(t.get().hover_border)
            })
            .into_any()
    };
    v_stack((h_stack((arrows, line)).style(|s| s.items_center().width_full()), docs_view))
        .style(|s| s.width_full())
        .into_any()
}

/// The box, over the window above the caret's line (under it when there is no room above); hidden when closed.
fn widget(ui: Ui) -> AnyView {
    let h = ui.state::<Hints>();
    let t = ui.colors;
    let help = create_memo(move |_| h.shown.get());
    dyn_container(
        move || help.get(),
        move |help| match help {
            Some(help) => content(ui, help),
            None => empty().into_any(),
        },
    )
    .on_resize(move |r| {
        if (h.height.get_untracked() - r.height()).abs() > 0.5 {
            h.height.set(r.height());
        }
    })
    .style(move |s| {
        let c = t.get();
        let (shown, place, height) = (h.shown.with(Option::is_some), h.place.get(), h.height.get());
        match place.filter(|_| shown) {
            Some(p) => {
                let y = if p.top - height - 1.0 >= 0.0 { p.top - height - 1.0 } else { p.bottom + 1.0 };
                s.absolute()
                    .inset_left(p.x)
                    .inset_top(y)
                    .max_width(WIDTH)
                    .padding_vert(4.0)
                    .padding_horiz(8.0)
                    .font_size(13.0)
                    .color(c.hover_fg)
                    .background(c.hover_bg)
                    .border(1.0)
                    .border_color(c.hover_border)
                    .border_radius(3.0)
                    .box_shadow_blur(8.0)
                    .box_shadow_color(c.shadow)
            }
            None => s.hide(),
        }
    })
    .into_any()
}

/// The capabilities told, the box's layer, Trigger Parameter Hints, and the caret followed (the box with it as the
/// editor scrolls).
pub fn register(ui: Ui, send: &Send) {
    client::add_capabilities(|caps| {
        caps["textDocument"]["signatureHelp"] = json!({
            "dynamicRegistration": false,
            "contextSupport": true,
            "signatureInformation": {
                "documentationFormat": ["markdown", "plaintext"],
                "parameterInformation": {"labelOffsetSupport": true},
                "activeParameterSupport": true
            }
        });
    });
    let h = ui.state::<Hints>();
    crate::layers::add(crate::layers::Place::Over, "editor.parameterHints", 16, |ui, _| widget(ui));
    crate::commands::add(
        crate::commands::command("editor.action.triggerParameterHints", "", "Trigger Parameter Hints", |ui, send| {
            ask(ui, send, 1, None)
        })
        .keys("Ctrl+Shift+Space")
        .when(|ui| ui.live.with_untracked(Option::is_some)),
    );
    let send = send.clone();
    ui.scope.create_effect(move |before: Option<Option<String>>| {
        ui.caret.track();
        let now = ui.live.with(|l| l.as_ref().map(|(p, _)| p.clone()));
        // Another file on screen: the box goes.
        if before.as_ref().is_some_and(|b| *b != now) {
            close(ui);
        }
        follow(ui, &send);
        now
    });
    ui.scope.create_effect(move |_| {
        if let Some((_, editor)) = ui.live.get() {
            editor.viewport.track();
        }
        if h.shown.with_untracked(Option::is_some) {
            let place = place_now(ui);
            if h.place.with_untracked(|p| *p != place) {
                h.place.set(place);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signature_is_read_with_its_parameters_by_text_or_by_offsets() {
        let v = json!({"signatures": [
            {"label": "f(a: i32, b: &str) -> bool", "documentation": "Does f.",
                "parameters": [{"label": "a: i32", "documentation": {"kind": "markdown", "value": "The **a**."}}, {"label": [10, 17]}]},
            {"label": "g(é, x)", "parameters": [{"label": [2, 3]}, {"label": "x"}], "activeParameter": 1}
        ], "activeSignature": 0, "activeParameter": 1});
        let help = read(&v).expect("read");
        let f = &help.signatures[0];
        assert_eq!(&f.label[f.params[0].clone()], "a: i32");
        assert_eq!(&f.label[f.params[1].clone()], "b: &str");
        assert_eq!(f.active, Some(1));
        assert_eq!(
            (f.docs.clone(), f.param_docs[0].clone()),
            (vec!["Does f.".to_string()], vec!["The **a**.".to_string()])
        );
        let g = &help.signatures[1];
        assert_eq!(&g.label[g.params[0].clone()], "é");
        assert_eq!(&g.label[g.params[1].clone()], "x");
        assert_eq!(turn(&help, 1).active, 1);
        assert_eq!(turn(&help, -1).active, 1);
        assert_eq!(turn(&turn(&help, 1), 1).active, 0);
        assert!(read(&json!({"signatures": []})).is_none());
        assert!(read(&Value::Null).is_none());
    }

    #[test]
    fn a_parameter_text_is_found_after_the_one_before() {
        assert_eq!(param_range("f(x, x)", &json!("x"), 3), Some(5..6));
        assert_eq!(param_range("f(x)", &json!("y"), 0), None);
        assert_eq!(param_range("f(x)", &json!([2, 3]), 0), Some(2..3));
    }
}
