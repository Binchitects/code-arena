//! Import Setup: the person's setup brought over from another editor on this computer (VS Code, Code - OSS,
//! VSCodium, Cursor, ZCode), in a tab of its own. Each editor found is listed with what it has, item by item: whether
//! it will come across and why, and what of it is left (a secret, a setting Code Arena does not read). Only the items
//! ticked are copied (none is ticked at first). Asked once, at the first start, by a notification; again at any
//! time from the palette (Import Setup from VS Code or ZCode…).
//!
//! The driver's side is `ca-cli/src/ide_import.rs` (`import_scan` answered with `import_plan`, `import_apply` with
//! `import_done`); the rules it keeps (read-only, nothing overwritten, no secret) are said in `ca-cli/src/import.rs`.

use std::collections::BTreeSet;
use std::rc::Rc;

use floem::IntoView;
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo};
use floem::style::{CursorStyle, TextOverflow};
use floem::views::{Decorators, container, dyn_container, empty, h_stack, label, scroll, v_stack, v_stack_from_iter};
use serde_json::{Value, json};

use crate::editor::kinds;
use crate::icons::icon;
use crate::state::{Send, Tab, Ui};
use crate::widgets::{Theme, bold, toast};

/// The tab's kind, and its one path.
pub const KIND: &str = "import";
pub const PATH: &str = "import:editors";

/// The palette's command.
pub const OPEN: &str = "codeArena.importSetup";

/// One thing an editor has, as the driver lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub will: bool,
    pub why: String,
    pub left: Vec<String>,
}

/// An editor found, and its items.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Editor {
    pub id: String,
    pub name: String,
    pub path: String,
    pub items: Vec<Item>,
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// The editors of an `import_plan`.
pub fn plan_of(m: &Value) -> Vec<Editor> {
    let item = |v: &Value| Item {
        id: text(&v["id"]),
        kind: text(&v["kind"]),
        label: text(&v["label"]),
        will: v["will"] == true,
        why: text(&v["why"]),
        left: v["left"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect(),
    };
    m["editors"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| Editor {
            id: text(&e["id"]),
            name: text(&e["name"]),
            path: text(&e["path"]),
            items: e["items"].as_array().into_iter().flatten().map(item).filter(|i| !i.id.is_empty()).collect(),
        })
        .filter(|e| !e.id.is_empty())
        .collect()
}

/// Whether anything of the editors found would come across.
pub fn worth_asking(plan: &[Editor]) -> bool {
    plan.iter().any(|e| e.items.iter().any(|i| i.will))
}

/// The messages that copy what is ticked: one per editor that has a ticked item, each item only if it will come.
pub fn applies(plan: &[Editor], ticked: &BTreeSet<(String, String)>) -> Vec<Value> {
    plan.iter()
        .filter_map(|e| {
            let items: Vec<&str> = e
                .items
                .iter()
                .filter(|i| i.will && ticked.contains(&(e.id.clone(), i.id.clone())))
                .map(|i| i.id.as_str())
                .collect();
            (!items.is_empty()).then(|| json!({"type": "import_apply", "editor": e.id, "items": items}))
        })
        .collect()
}

/// What an `import_done` says, in a line.
pub fn done_text(m: &Value) -> String {
    let n = |k: &str| m[k].as_array().map_or(0, Vec::len);
    let list = |k: &str| m[k].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join("; ");
    let mut s = format!("Brought over {} item{}.", n("done"), if n("done") == 1 { "" } else { "s" });
    if n("kept") > 0 {
        s.push_str(&format!(" Not copied: {}.", list("kept")));
    }
    if n("failed") > 0 {
        s.push_str(&format!(" Failed: {}.", list("failed")));
    }
    s
}

/// The part's own state.
#[derive(Clone, Copy)]
struct Imp {
    plan: RwSignal<Option<Rc<Vec<Editor>>>>,
    ticked: RwSignal<BTreeSet<(String, String)>>,
    /// Whether the first-run question was sent for (once a window).
    asked: RwSignal<bool>,
}

impl crate::ext::State for Imp {
    fn new(ui: Ui) -> Self {
        let s = ui.scope;
        Imp {
            plan: s.create_rw_signal(None),
            ticked: s.create_rw_signal(BTreeSet::new()),
            asked: s.create_rw_signal(false),
        }
    }
}

fn state(ui: Ui) -> Imp {
    ui.state::<Imp>()
}

/// The tab opened, and the editors looked at again.
fn open(ui: Ui, send: &Send) {
    send(json!({"type": "import_scan"}));
    kinds::open(ui, PATH);
}

/// A box to tick (none to tick when the item will not come).
fn tick(t: Theme, on: bool, can: bool) -> impl IntoView {
    let mark = icon("check", 14.0).style(move |s| s.apply_if(!on, |s| s.hide()));
    container(mark).style(move |s| {
        let c = t.get();
        s.width(18.0)
            .height(18.0)
            .flex_shrink(0.0_f32)
            .margin_top(1.0)
            .items_center()
            .justify_center()
            .border(1.0)
            .border_radius(crate::widgets::look::R_SM)
            .border_color(c.checkbox_border)
            .background(c.checkbox_bg)
            .color(c.checkbox_fg)
            .apply_if(!can, |s| s.hide())
    })
}

fn words(t: Theme, said: String, size: f32, dim: bool) -> impl IntoView {
    label(move || said.clone()).style(move |s| {
        let c = t.get();
        s.font_size(size)
            .line_height(1.4)
            .min_width(0.0)
            .width_full()
            .text_overflow(TextOverflow::Wrap)
            .apply_if(dim, |s| s.color(c.desc))
    })
}

/// One item's row: its box, its name, why it comes or not, and what of it is left.
fn item_row(ui: Ui, editor: String, i: Item) -> floem::AnyView {
    let (t, st) = (ui.colors, state(ui));
    let key = (editor, i.id.clone());
    let k = key.clone();
    let on = create_memo(move |_| st.ticked.with(|s| s.contains(&k)));
    let can = i.will;
    let mark = dyn_container(move || on.get(), move |on| tick(t, on, can).into_any());
    let mut lines: Vec<floem::AnyView> = vec![
        words(t, i.label.clone(), 13.0, !can).style(|s| s.font_bold()).into_any(),
        words(t, if can { i.why.clone() } else { format!("Will not come across: {}", i.why) }, 12.0, true).into_any(),
    ];
    for l in &i.left {
        lines.push(words(t, format!("Left: {l}"), 12.0, true).into_any());
    }
    h_stack((mark, v_stack_from_iter(lines).style(|s| s.gap(2.0).flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0))))
        .on_click_stop(move |_| {
            if can {
                st.ticked.update(|s| {
                    if !s.remove(&key) {
                        s.insert(key.clone());
                    }
                });
            }
        })
        .style(move |s| {
            s.gap(10.0)
                .width_full()
                .min_width(0.0)
                .items_start()
                .padding_vert(6.0)
                .padding_left(if can { 0.0 } else { 28.0 })
                .apply_if(can, |s| s.cursor(CursorStyle::Pointer))
        })
        .into_any()
}

fn button(t: Theme, said: impl Fn() -> String + 'static, primary: bool, on: impl Fn() + 'static) -> impl IntoView {
    label(said).on_click_stop(move |_| on()).style(move |s| {
        let c = t.get();
        let (bg, fg, hover) = if primary {
            (c.button_bg, c.button_fg, c.button_hover)
        } else {
            (c.button2_bg, c.button2_fg, c.button2_hover)
        };
        s.font_size(13.0)
            .padding_horiz(12.0)
            .height(28.0)
            .items_center()
            .border_radius(crate::widgets::look::R_SM)
            .background(bg)
            .color(fg)
            .cursor(CursorStyle::Pointer)
            .selectable(false)
            .hover(|s| s.background(hover))
    })
}

/// The tab's page: the editors found and their items, and the buttons.
fn page(ui: Ui, send: Send, plan: Option<Rc<Vec<Editor>>>) -> floem::AnyView {
    let (t, st) = (ui.colors, state(ui));
    let Some(plan) = plan else {
        return words(t, "Looking for other editors on this computer\u{2026}".into(), 13.0, true).into_any();
    };
    if plan.is_empty() {
        return words(
            t,
            "No other editor was found on this computer (VS Code, Code - OSS, VSCodium, Cursor or ZCode).".into(),
            13.0,
            true,
        )
        .into_any();
    }
    let mut parts: Vec<floem::AnyView> = Vec::new();
    for e in plan.iter() {
        let (id, items) = (e.id.clone(), e.items.clone());
        let all = button(
            t,
            || "Tick All That Come".into(),
            false,
            move || {
                st.ticked.update(|s| {
                    for i in items.iter().filter(|i| i.will) {
                        s.insert((id.clone(), i.id.clone()));
                    }
                })
            },
        );
        let head = h_stack((
            label({
                let n = e.name.clone();
                move || n.clone()
            })
            .style(|s| bold(s.font_size(15.0))),
            label({
                let p = e.path.clone();
                move || p.clone()
            })
            .style(move |s| s.font_size(12.0).color(t.get().desc).text_ellipsis().min_width(0.0).flex_shrink(1.0_f32)),
            empty().style(|s| s.flex_grow(1.0_f32)),
            all,
        ))
        .style(move |s| {
            s.items_center()
                .gap(10.0)
                .width_full()
                .margin_top(18.0)
                .padding_bottom(6.0)
                .border_bottom(1.0)
                .border_color(t.get().panel_border)
        });
        parts.push(head.into_any());
        for i in &e.items {
            parts.push(item_row(ui, e.id.clone(), i.clone()));
        }
    }
    let count = create_memo(move |_| st.ticked.with(BTreeSet::len));
    let go_plan = plan.clone();
    let go_send = send.clone();
    let go = button(
        t,
        move || format!("Import Selected ({})", count.get()),
        true,
        move || {
            let sent = st.ticked.with_untracked(|s| applies(&go_plan, s));
            for m in sent {
                go_send(m);
            }
            st.ticked.set(BTreeSet::new());
        },
    );
    let again = button(t, || "Look Again".into(), false, move || send(json!({"type": "import_scan"})));
    parts.push(h_stack((go, again)).style(|s| s.gap(8.0).margin_top(20.0)).into_any());
    v_stack_from_iter(parts).style(|s| s.width_full().min_width(0.0)).into_any()
}

fn tab_view(ui: Ui, send: Send, _tab: &Tab) -> floem::AnyView {
    let (t, st) = (ui.colors, state(ui));
    let intro = words(
        t,
        "Bring your setup over from another editor on this computer. Tick what you want: only that is copied. \
         Nothing you have is replaced, no secret or token comes across (each one left is named), and the other \
         editor's files are only read. MCP servers come switched off until you turn them on."
            .into(),
        13.0,
        true,
    );
    let plan = create_memo(move |_| st.plan.get());
    let body =
        dyn_container(move || plan.get(), move |p| page(ui, send.clone(), p)).style(|s| s.width_full().min_width(0.0));
    let title = label(|| "Import Setup").style(|s| bold(s.font_size(20.0)).margin_bottom(8.0));
    let page = v_stack((title, intro, body)).style(|s| s.width_full().max_width(900.0).padding(24.0).min_width(0.0));
    scroll(container(page).style(|s| s.width_full().justify_center()))
        .style(move |s| s.size_full().background(t.get().editor_bg).color(t.get().editor_fg))
        .into_any()
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: Ui, _send: &Send) {
    use crate::commands::{add, command};
    kinds::add(kinds::kind(KIND, |_ui, _rest| "Import Setup".to_string(), tab_view).icon("cloud-download"));
    add(command(OPEN, "Preferences", "Import Setup from VS Code or ZCode...", open));
}

/// The session's messages that are this part's, taken in. None is taken away.
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let st = state(ui);
    match m["type"].as_str().unwrap_or("") {
        // The first time the window hears from its session: the first-run question, which the driver asks once.
        "state" if !st.asked.get_untracked() => {
            st.asked.set(true);
            send(json!({"type": "import_scan", "first": true}));
        }
        "import_plan" => {
            let plan = plan_of(m);
            if m["first"] == true {
                if m["asked"] == true || !worth_asking(&plan) {
                    return false;
                }
                let names: Vec<&str> =
                    plan.iter().filter(|e| e.items.iter().any(|i| i.will)).map(|e| e.name.as_str()).collect();
                toast::info_of(&format!(
                    "Bring your setup over from {}? You choose what comes; nothing of yours is replaced.",
                    names.join(" and ")
                ))
                .action("Choose What Comes\u{2026}", |ui, _send| kinds::open(ui, PATH))
                .sticky()
                .show_in(ui);
            }
            let plan = Some(Rc::new(plan));
            if st.plan.with_untracked(|p| *p != plan) {
                st.plan.set(plan);
            }
        }
        "import_done" => {
            let said = done_text(m);
            if m["failed"].as_array().is_some_and(|f| !f.is_empty()) {
                toast::error(ui, &said);
            } else {
                toast::info(ui, &said);
            }
            send(json!({"type": "import_scan"}));
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> Value {
        json!({"type": "import_plan", "first": false, "editors": [
            {"id": "code", "name": "VS Code", "path": "/h/.config/Code", "items": [
                {"id": "settings", "kind": "settings", "label": "Settings", "will": true, "why": "2 settings", "left": ["x"]},
                {"id": "mcp:k", "kind": "mcp", "label": "MCP server: k", "will": false, "why": "a key", "left": []}
            ]},
            {"id": "zcode", "name": "ZCode", "path": "/h/.zcode", "items": [
                {"id": "skill:demo", "kind": "skill", "label": "Skill: demo", "will": true, "why": "copied", "left": []}
            ]}
        ]})
    }

    #[test]
    fn only_ticked_items_that_will_come_are_asked_for_one_message_an_editor() {
        let p = plan_of(&plan());
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].items[0].left, vec!["x".to_string()]);
        assert!(worth_asking(&p));
        let ticked = BTreeSet::from([("code".to_string(), "settings".to_string()), ("code".into(), "mcp:k".into())]);
        assert_eq!(
            applies(&p, &ticked),
            vec![json!({"type": "import_apply", "editor": "code", "items": ["settings"]})]
        );
        assert!(applies(&p, &BTreeSet::new()).is_empty(), "nothing ticked, nothing copied");
        assert!(!worth_asking(&plan_of(&json!({"editors": []}))));
    }

    #[test]
    fn what_was_done_is_said_in_a_line() {
        let m = json!({"done": ["Settings"], "kept": ["Snippets: go.json: kept"], "failed": []});
        assert_eq!(done_text(&m), "Brought over 1 item. Not copied: Snippets: go.json: kept.");
    }

    #[test]
    fn the_first_state_asks_once_and_a_plan_is_kept() {
        let ui = Ui::new();
        let said = Rc::new(std::cell::RefCell::new(Vec::<Value>::new()));
        let to = said.clone();
        let send: Send = Rc::new(move |v| to.borrow_mut().push(v));
        take(ui, &json!({"type": "state"}), &send);
        take(ui, &json!({"type": "state"}), &send);
        assert_eq!(*said.borrow(), vec![json!({"type": "import_scan", "first": true})]);
        take(ui, &plan(), &send);
        assert_eq!(state(ui).plan.get_untracked().map(|p| p.len()), Some(2));
        register(ui, &send);
        assert!(crate::commands::find(OPEN).is_some());
    }
}
