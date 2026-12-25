//! The PET's character chosen, coloured and named, and one brought in from a file: a dialog of the main window (View:
//! Choose PET Character…) that shows what is chosen as it is chosen, there and on the PET itself, and keeps nothing until
//! Save. Escape and Cancel leave everything as it was.
//!
//! A character from elsewhere is brought in in two steps: its page (what it says of itself, its files' hash, its picture)
//! is shown first, and only what that page showed can be brought in then (`pet_import`, `pet_install`).

use std::collections::BTreeMap;

use ca_pets::names;
use ca_pets::state::State;
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo};
use floem::style::{CursorStyle, FlexWrap, TextOverflow};
use floem::views::{Decorators, dyn_container, dyn_stack, empty, h_stack, h_stack_from_iter, label, scroll, v_stack};
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use super::sprite::{Pets, Tried, paints_of, standing};
use crate::commands::{add, command};
use crate::layers::{self, Place};
use crate::settings;
use crate::state::{Send, Ui};
use crate::widgets::form::{self, Form};
use crate::widgets::{bold, look, pressable, quick, toast};

pub const CHOOSE: &str = "codeArena.pet.choose";
pub const IMPORT: &str = "codeArena.pet.import";
pub const REMOVE: &str = "codeArena.pet.remove";
/// The id that says no character is wanted.
const NONE: &str = "none";
/// The most colours a pack has.
const PAINTS: usize = 8;

#[derive(Clone, Copy)]
struct Choose {
    form: Form,
    /// The page of a pack that may be brought in.
    page: Form,
    id: RwSignal<String>,
    look: RwSignal<String>,
    /// The single colours, in the order of the pack's palette: empty is the look's own.
    paints: [RwSignal<String>; PAINTS],
    name: RwSignal<String>,
    size: RwSignal<String>,
    motion: RwSignal<String>,
    /// The page shown.
    shown: RwSignal<Option<Value>>,
    /// This window asked for a page, or to bring in what it showed.
    waits: RwSignal<bool>,
    /// Kept, and shown until the settings say it.
    saved: RwSignal<bool>,
}

impl crate::ext::State for Choose {
    fn new(ui: Ui) -> Choose {
        let text = || ui.scope.create_rw_signal(String::new());
        Choose {
            form: Form::new(ui),
            page: Form::new(ui),
            id: text(),
            look: text(),
            paints: std::array::from_fn(|_| text()),
            name: text(),
            size: text(),
            motion: text(),
            shown: ui.scope.create_rw_signal(None),
            waits: ui.scope.create_rw_signal(false),
            saved: ui.scope.create_rw_signal(false),
        }
    }
}

/// The item of an id. Followed.
fn item(ui: Ui, id: &str) -> Option<Value> {
    ui.state::<Pets>().all.with(|all| all.iter().find(|i| i["id"] == id).cloned())
}

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_string()
}

/// The palette of an item: each colour's id, name and own colour.
fn palette(item: &Value) -> Vec<(String, String, String)> {
    let all = item["palette"].as_array().into_iter().flatten().take(PAINTS);
    all.map(|p| (text(p, "id"), text(p, "name"), text(p, "color"))).collect()
}

/// The colours as `pet.colors` keeps them: the look, and the single ones that are colours.
fn paints(palette: &[(String, String, String)], look: &str, single: &[String]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if !look.is_empty() {
        out.insert("look".to_string(), look.to_string());
    }
    for ((id, _, _), typed) in palette.iter().zip(single) {
        if let Some(c) = names::color(typed) {
            out.insert(id.clone(), c);
        }
    }
    out
}

/// What Save writes: only the settings that change.
fn changes(ui: Ui) -> Vec<(&'static str, Value)> {
    let c = ui.state::<Choose>();
    let id = c.id.get_untracked();
    let mut out = Vec::new();
    let mut keep = |key: &'static str, was: Value, value: Value| {
        if was != value {
            out.push((key, value));
        }
    };
    if id != ui.state::<Pets>().chosen.get_untracked() {
        keep(
            "pet.character",
            settings::now(ui, "pet.character", None),
            json!(if id.is_empty() { NONE.to_string() } else { id.clone() }),
        );
    }
    keep("pet.name", settings::now(ui, "pet.name", None), json!(names::line(c.name.get_untracked().trim(), 40)));
    keep("pet.size", settings::now(ui, "pet.size", None), json!(c.size.get_untracked()));
    keep("pet.motion", settings::now(ui, "pet.motion", None), json!(c.motion.get_untracked()));
    if let Some(tried) = floem::reactive::untrack(|| tried(ui)).filter(|_| !id.is_empty()) {
        let mut all = settings::now(ui, "pet.colors", None);
        if !all.is_object() {
            all = json!({});
        }
        if tried.paints != paints_of(&all, &id) {
            match all.as_object_mut() {
                Some(o) if tried.paints.is_empty() => drop(o.remove(&id)),
                _ => all[&id] = json!(tried.paints),
            }
            keep("pet.colors", settings::now(ui, "pet.colors", None), all);
        }
    }
    out
}

/// The character as the dialog has it now. Followed.
fn tried(ui: Ui) -> Option<Tried> {
    let c = ui.state::<Choose>();
    let id = c.id.get();
    let single: Vec<String> = c.paints.iter().map(|p| p.get()).collect();
    let paints = item(ui, &id).map(|i| paints(&palette(&i), &c.look.get(), &single)).unwrap_or_default();
    Some(Tried { id, paints, name: c.name.get().trim().to_string() })
}

/// Another character chosen in the dialog: its kept colours come with it.
fn select(ui: Ui, id: &str) {
    let c = ui.state::<Choose>();
    let kept = paints_of(&settings::now(ui, "pet.colors", None), id);
    let of = floem::reactive::untrack(|| item(ui, id)).map(|i| palette(&i)).unwrap_or_default();
    c.look.set(kept.get("look").cloned().unwrap_or_default());
    for (i, paint) in c.paints.iter().enumerate() {
        paint.set(of.get(i).and_then(|(id, _, _)| kept.get(id).cloned()).unwrap_or_default());
    }
    c.id.set(id.to_string());
}

/// Opens the dialog on what is kept now.
fn open(ui: Ui, send: &Send) {
    let c = ui.state::<Choose>();
    if c.form.open.get_untracked() {
        return;
    }
    send(json!({"type": "pets"}));
    let word = |v: Value| v.as_str().unwrap_or_default().to_string();
    c.name.set(word(settings::now(ui, "pet.name", None)));
    c.size.set(word(settings::now(ui, "pet.size", None)));
    c.motion.set(word(settings::now(ui, "pet.motion", None)));
    c.saved.set(false);
    select(ui, &ui.state::<Pets>().chosen.get_untracked());
    c.form.show(floem::action::focused_view());
}

fn save(ui: Ui, send: &Send) {
    let c = ui.state::<Choose>();
    let all = changes(ui);
    c.saved.set(!all.is_empty());
    for (key, value) in all {
        send(json!({"type": "set_setting", "key": key, "value": value}));
    }
    c.form.close();
    if settings::now(ui, "pet.enabled", None) != true {
        toast::info(ui, "The PET is off: turn on \"pet.enabled\" in the settings to show it.");
    }
}

/// Asks where a character is, and for its page.
fn import(ui: Ui, send: &Send) {
    let send = send.clone();
    ui.state::<Choose>().form.close();
    quick::input("Import PET Character")
        .placeholder("The path of its .capet file or folder")
        .prompt("Nothing is brought in yet: what it holds is shown first.")
        .open(ui, move |path| {
            if let Some(path) = path.map(|p| p.trim().to_string()).filter(|p| !p.is_empty()) {
                look(ui, &send, &path);
            }
        });
}

/// Asks for the page of the pack at a path.
fn look(ui: Ui, send: &Send, path: &str) {
    ui.state::<Choose>().waits.set(true);
    send(json!({"type": "pet_import", "path": path}));
}

/// The characters that were brought in, to take one away.
fn remove(ui: Ui, send: &Send) {
    let of = |i: &&Value| i["from"] == "installed" && i["id"].is_string();
    let items: Vec<quick::Item> = ui.state::<Pets>().all.with_untracked(|all| {
        all.iter()
            .filter(of)
            .map(|i| quick::item(&text(i, "id"), &text(i, "name")).description(&text(i, "id")))
            .collect()
    });
    if items.is_empty() {
        toast::info(
            ui,
            "No character was brought in: the ones built in, and those in your own folder, are not taken away here.",
        );
        return;
    }
    let send = send.clone();
    quick::pick("Remove PET Character").placeholder("Select the character to take away").items(items).open(
        ui,
        move |picked| {
            if let Some(i) = picked {
                send(json!({"type": "pet_remove", "id": i.id}));
            }
        },
    );
}

/// What it adds to the window's registries, once at start.
pub fn register(ui: Ui, send: &Send) {
    add(command(CHOOSE, "View", "Choose PET Character…", open));
    add(command(IMPORT, "View", "Import PET Character…", import));
    add(command(REMOVE, "View", "Remove PET Character…", |ui, send| {
        // The list may be of before the last one was brought in.
        send(json!({"type": "pets"}));
        remove(ui, send);
    }));
    layers::add(Place::Over, "pet.choose", 30, choose_form);
    layers::add(Place::Over, "pet.page", 31, page_form);
    let _ = send;
    let c = ui.state::<Choose>();
    let (character, colors) = (settings::memo(ui, "pet.character", || None), settings::memo(ui, "pet.colors", || None));
    // The PET shows what the dialog has, and once it is saved goes on showing it until the settings say it.
    ui.scope.create_effect(move |_| {
        let now = if c.form.open.get() { tried(ui) } else { None };
        let s = ui.state::<Pets>();
        match now {
            Some(t) => {
                if s.tried.with_untracked(|was| was.as_ref() != Some(&t)) {
                    s.tried.set(Some(t));
                }
            }
            None if !c.saved.get() && s.tried.with_untracked(Option::is_some) => s.tried.set(None),
            None => {}
        }
    });
    ui.scope.create_effect(move |_| {
        character.with(|_| ());
        colors.with(|_| ());
        if c.saved.get_untracked() {
            c.saved.set(false);
        }
    });
}

/// The session's messages that are this part's, taken in; true takes one away from the parts after it.
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let c = ui.state::<Choose>();
    let taken = super::sprite::take(ui, m);
    match m["type"].as_str().unwrap_or("") {
        "pets" => {
            if let Some(e) = m["error"].as_str() {
                toast::error(ui, e);
            }
            if let Some(id) = m["installed"].as_str() {
                c.waits.set(false);
                c.page.close();
                // Chosen in the dialog, not yet in the settings: that is Save's.
                open(ui, send);
                floem::reactive::untrack(|| select(ui, id));
            }
            taken
        }
        "pet_shown" => {
            if c.waits.get_untracked() {
                c.waits.set(false);
                c.shown.set(Some(m.clone()));
                c.page.show(None);
            }
            true
        }
        "setting_refused" if m["key"].as_str().is_some_and(|k| k.starts_with("pet.")) => {
            // Said in a toast by the theme's part, as every setting that is refused.
            if c.saved.get_untracked() {
                c.saved.set(false);
            }
            false
        }
        _ => taken,
    }
}

/// A row of words to choose one of, the chosen one lit.
fn chips(
    ui: Ui,
    name: &'static str,
    all: &'static [(&'static str, &'static str)],
    chosen: RwSignal<String>,
) -> AnyView {
    let row = h_stack_from_iter(all.iter().map(|(value, words)| {
        chip(ui, move || words.to_string(), move || chosen.with(|c| c == value), move || chosen.set(value.to_string()))
    }))
    .style(|s| s.gap(6.0));
    caption(ui, name, row.into_any())
}

/// A name over a part of the dialog.
fn caption(ui: Ui, name: &'static str, part: AnyView) -> AnyView {
    let t = ui.colors;
    v_stack((label(move || name).style(move |s| s.font_size(12.0).color(t.get().desc).selectable(false)), part))
        .style(|s| s.gap(4.0).width_full().min_width(0.0))
        .into_any()
}

fn chip(
    ui: Ui,
    words: impl Fn() -> String + 'static,
    on: impl Fn() -> bool + 'static,
    press: impl Fn() + 'static,
) -> AnyView {
    let t = ui.colors;
    pressable(label(words), press)
        .into_view()
        .style(move |s| {
            let c = t.get();
            let lit = on();
            let s = s
                .height(look::H_MD)
                .items_center()
                .padding_horiz(10.0)
                .border(1.0)
                .border_radius(look::R_LG)
                .border_color(if lit { c.focus } else { c.widget_border })
                .cursor(CursorStyle::Pointer)
                .selectable(false)
                .apply_if(lit, |s| s.background(c.list_selected).color(c.list_selected_fg));
            look::focus_ring(s, &c)
        })
        .into_any()
}

/// One of the characters, as it stands: a press tries it on; one that is new has its page shown first.
fn card(ui: Ui, send: &Send, i: Value) -> AnyView {
    let (t, c) = (ui.colors, ui.state::<Choose>());
    let (id, name, at) = (text(&i, "id"), text(&i, "name"), text(&i, "at"));
    let (new, error) = (i["new"] == true, i["error"].as_str().map(str::to_string));
    let can = error.is_none() && !new;
    let picture = {
        let id = id.clone();
        let colors = settings::memo(ui, "pet.colors", || None);
        standing(ui, send, 64.0, move || {
            (can && !id.is_empty()).then(|| (id.clone(), State::Idle, paints_of(&colors.get(), &id)))
        })
    };
    let under = match (&error, new) {
        (Some(_), _) => "cannot be used",
        (None, true) => "look at it first",
        _ => "",
    };
    let (own, press) = (id.clone(), send.clone());
    pressable(
        v_stack((
            picture,
            label(move || name.clone()).style(|s| s.max_width_full().text_overflow(TextOverflow::Ellipsis)),
            label(move || under)
                .style(move |s| s.font_size(11.0).color(t.get().desc).apply_if(under.is_empty(), |s| s.hide())),
        ))
        .style(|s| s.items_center().gap(2.0).width_full()),
        move || match (&error, new) {
            (Some(e), _) => {
                toast::error(ui, e);
            }
            (None, true) => {
                c.form.close();
                look(ui, &press, &at);
            }
            _ => select(ui, &id),
        },
    )
    .into_view()
    .style(move |s| {
        let col = t.get();
        let lit = c.id.with(|id| *id == own);
        let s = s
            .width(92.0)
            .padding(6.0)
            .border(1.0)
            .border_radius(look::R_LG)
            .border_color(if lit { col.focus } else { col.widget_border })
            .cursor(CursorStyle::Pointer)
            .selectable(false)
            .apply_if(lit, |s| s.background(col.list_hover));
        look::focus_ring(s, &col)
    })
    .into_any()
}

/// The colour a palette's colour has now: typed, else the look's, else its own.
fn color_now(item: &Value, look: &str, id: &str, own: &str, typed: &str) -> String {
    let of_look = || {
        let looks = item["looks"].as_array()?;
        names::color(looks.iter().find(|l| l["id"] == look)?["colors"][id].as_str()?)
    };
    names::color(typed).or_else(of_look).unwrap_or_else(|| own.to_string())
}

/// A colour of the character's: what it is now, its name, and a box to write another in. Hidden when the character has
/// not as many.
fn paint(ui: Ui, n: usize) -> AnyView {
    let (t, c) = (ui.colors, ui.state::<Choose>());
    let of = create_memo(move |_| {
        let i = item(ui, &c.id.get())?;
        let (id, name, own) = palette(&i).into_iter().nth(n)?;
        Some((name, color_now(&i, &c.look.get(), &id, &own, &c.paints[n].get())))
    });
    let typed = c.paints[n];
    h_stack((
        empty().style(move |s| {
            let color = of.get().and_then(|(_, now)| crate::colors::hex(&now));
            let s = s.size(look::H_MD, look::H_MD).flex_shrink(0.0_f32).border(1.0).border_radius(look::R_MD);
            s.border_color(t.get().widget_border).apply_opt(color, |s, color| s.background(color))
        }),
        label(move || of.get().map(|(name, _)| name).unwrap_or_default())
            .style(|s| s.width(86.0).flex_shrink(0.0_f32).text_overflow(TextOverflow::Ellipsis)),
        c.form.input(ui, typed, "#rrggbb", || {}).style(move |s| {
            let wrong = typed.with(|v| !v.trim().is_empty() && names::color(v).is_none());
            s.width(104.0).apply_if(wrong, |s| s.border_color(t.get().error))
        }),
    ))
    .style(move |s| s.gap(8.0).items_center().width(222.0).apply_if(of.with(Option::is_none), |s| s.hide()))
    .into_any()
}

fn choose_form(ui: Ui, send: Send) -> AnyView {
    let (t, c) = (ui.colors, ui.state::<Choose>());
    let all = ui.state::<Pets>().all;
    let open = c.form.open;
    // Nothing of it is made, and no picture asked for, before it is opened.
    let cards = {
        let send = send.clone();
        dyn_stack(
            move || {
                let mut items = if open.get() { all.get().to_vec() } else { Vec::new() };
                if !items.is_empty() {
                    items.push(json!({"id": "", "name": "None"}));
                }
                items
            },
            |i| i.to_string(),
            move |i| card(ui, &send, i),
        )
        .style(|s| s.flex_wrap(FlexWrap::Wrap).gap(8.0).width_full())
    };
    let here = create_memo(move |_| if open.get() { item(ui, &c.id.get()) } else { None });
    let preview = standing(ui, &send, 144.0, move || {
        if !open.get() {
            return None;
        }
        tried(ui).filter(|t| !t.id.is_empty()).map(|t| (t.id, State::Idle, t.paints))
    });
    let about = v_stack((
        label(move || here.get().map(|i| text(&i, "description")).unwrap_or_default())
            .style(|s| s.width_full().line_height(1.4).text_overflow(TextOverflow::Wrap)),
        label(move || {
            here.get()
                .map(|i| {
                    let parts = [text(&i, "author"), text(&i, "license"), text(&i, "version")];
                    parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" \u{b7} ")
                })
                .unwrap_or_default()
        })
        .style(move |s| s.width_full().font_size(12.0).color(t.get().desc).text_overflow(TextOverflow::Wrap)),
    ))
    .style(|s| s.gap(6.0).flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0));
    let looks = dyn_container(
        move || here.with(|i| i.as_ref().map(|i| i["looks"].clone()).unwrap_or_default()),
        move |looks| {
            let all = looks.as_array().cloned().unwrap_or_default();
            h_stack_from_iter(all.into_iter().map(|l| {
                let (id, name) = (text(&l, "id"), text(&l, "name"));
                let plain = l["colors"].as_object().is_none_or(|o| o.is_empty());
                let own = id.clone();
                chip(
                    ui,
                    move || name.clone(),
                    move || c.look.with(|look| *look == own || (plain && look.is_empty())),
                    move || {
                        // A look is all its colours: the single ones over it go.
                        c.paints
                            .iter()
                            .filter(|p| p.with_untracked(|p| !p.is_empty()))
                            .for_each(|p| p.set(String::new()));
                        c.look.set(if plain { String::new() } else { id.clone() });
                    },
                )
            }))
            .style(|s| s.gap(6.0).flex_wrap(FlexWrap::Wrap))
            .into_any()
        },
    );
    let has = move |key: &'static str| {
        here.with(|i| i.as_ref().is_some_and(|i| i[key].as_array().is_some_and(|a| !a.is_empty())))
    };
    let colors = h_stack_from_iter((0..PAINTS).map(|n| paint(ui, n))).style(|s| s.flex_wrap(FlexWrap::Wrap).gap(6.0));
    let fields = scroll(
        v_stack((
            cards,
            h_stack((preview, about)).style(move |s| {
                s.gap(14.0).items_center().width_full().apply_if(here.with(Option::is_none), |s| s.hide())
            }),
            caption(ui, "Look", looks.into_any()).style(move |s| s.apply_if(!has("looks"), |s| s.hide())),
            caption(ui, "Colors", colors.into_any()).style(move |s| s.apply_if(!has("palette"), |s| s.hide())),
            c.form.named(ui, "Name", c.form.input(ui, c.name, "Its own name", || {})),
            h_stack((
                chips(ui, "Size", &[("small", "Small"), ("medium", "Medium"), ("large", "Large")], c.size),
                chips(ui, "Motion", &[("still", "Still"), ("calm", "Calm"), ("lively", "Lively")], c.motion),
            ))
            .style(|s| s.gap(14.0).width_full()),
        ))
        .style(|s| s.gap(14.0).width_full().min_width(0.0).padding_right(8.0)),
    )
    .style(move |s| s.width_full().max_height((ui.window.get().1 - 220.0).clamp(160.0, 620.0)));
    let (s1, s2) = (send.clone(), send);
    let buttons = form::buttons(vec![
        form::button(ui, || "Import…".into(), false, || true, move || import(ui, &s1)),
        form::button(ui, || "Cancel".into(), false, || true, move || c.form.close()),
        form::button(ui, || "Save".into(), true, || true, move || save(ui, &s2)),
    ]);
    c.form.host(
        ui,
        || "PET Character".into(),
        || "It says how the work stands: when something waits for you, fails or is done.".into(),
        vec![fields.into_any()],
        buttons,
    )
}

/// The lines of a pack's page.
fn page_lines(report: &Value) -> Vec<(&'static str, String)> {
    let list = |key: &str, of: &str| {
        let all = report[key].as_array().into_iter().flatten();
        all.filter_map(|v| if of.is_empty() { v.as_str() } else { v[of].as_str() }).collect::<Vec<_>>().join(", ")
    };
    let kb = report["bytes"].as_u64().unwrap_or(0).div_ceil(1024);
    let all = [
        ("By", text(report, "author")),
        ("Publisher", text(report, "publisher")),
        ("Address", text(report, "url")),
        ("License", text(report, "license")),
        ("Credits", text(report, "credits")),
        ("Id", format!("{} {}", text(report, "id"), text(report, "version"))),
        ("States", list("states", "")),
        ("Colors", list("palette", "name")),
        ("Files", format!("{}, {kb} KB", report["files"])),
        ("SHA-256", text(report, "sha256")),
        ("Not used", list("unused", "")),
    ];
    all.into_iter().filter(|(_, v)| !v.is_empty()).collect()
}

fn page_form(ui: Ui, send: Send) -> AnyView {
    let (t, c) = (ui.colors, ui.state::<Choose>());
    let failed = move || c.shown.with(|m| m.as_ref().is_none_or(|m| !m["error"].is_null()));
    let body = dyn_container(
        move || c.shown.get(),
        move |m| {
            let m = m.unwrap_or_default();
            if !m["error"].is_null() {
                let mut all: Vec<String> = m["faults"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|f| {
                        [text(f, "file"), text(f, "why")]
                            .into_iter()
                            .filter(|p| !p.is_empty())
                            .collect::<Vec<_>>()
                            .join(": ")
                    })
                    .collect();
                if all.is_empty() {
                    all.push(text(&m, "error"));
                }
                let all = all.join("\n");
                return label(move || all.clone())
                    .style(|s| s.width_full().line_height(1.5).text_overflow(TextOverflow::Wrap))
                    .into_any();
            }
            let r = m["report"].clone();
            let (name, about) = (text(&r, "name"), text(&r, "description"));
            let lines = floem::views::v_stack_from_iter(page_lines(&r).into_iter().map(|(name, value)| {
                h_stack((
                    label(move || name)
                        .style(move |s| s.width(78.0).flex_shrink(0.0_f32).line_height(1.4).color(t.get().desc)),
                    label(move || value.clone()).style(|s| {
                        s.flex_grow(1.0_f32)
                            .flex_basis(0.0)
                            .min_width(0.0)
                            .line_height(1.4)
                            .text_overflow(TextOverflow::Wrap)
                    }),
                ))
                .style(|s| s.gap(8.0).width_full().font_size(12.0).items_start())
            }))
            .style(|s| s.gap(4.0).width_full().min_width(0.0));
            v_stack((
                h_stack((
                    super::sprite::sent(&m["preview"], 144.0),
                    v_stack((
                        label(move || name.clone()).style(|s| bold(s).font_size(look::TEXT_LG)),
                        label(move || about.clone())
                            .style(|s| s.width_full().line_height(1.4).text_overflow(TextOverflow::Wrap)),
                    ))
                    .style(|s| s.gap(6.0).flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0)),
                ))
                .style(|s| s.gap(14.0).items_center().width_full()),
                lines,
            ))
            .style(|s| s.gap(14.0).width_full().min_width(0.0))
            .into_any()
        },
    )
    .style(|s| s.width_full().min_width(0.0));
    let body = scroll(body).style(move |s| s.width_full().max_height((ui.window.get().1 - 220.0).clamp(160.0, 560.0)));
    let buttons = form::buttons(vec![
        form::button(
            ui,
            move || if failed() { "Close" } else { "Cancel" }.into(),
            false,
            || true,
            move || c.page.close(),
        ),
        form::button(
            ui,
            || "Bring It In".into(),
            true,
            move || !failed() && !c.waits.get(),
            move || {
                if let Some(hash) = c.shown.with_untracked(|m| m.as_ref()?["sha256"].as_str().map(str::to_string)) {
                    c.waits.set(true);
                    send(json!({"type": "pet_install", "sha256": hash}));
                }
            },
        ),
    ]);
    c.page.host(
        ui,
        move || if failed() { "This Character Cannot Be Brought In" } else { "Bring In This Character?" }.into(),
        move || {
            if failed() {
                String::new()
            } else {
                "Nothing in it runs, and none of its words go to a model. All of this is what it says of itself.".into()
            }
        },
        vec![body.into_any()],
        buttons,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window() -> (Ui, Send, std::rc::Rc<std::cell::RefCell<Vec<Value>>>) {
        let ui = Ui::new();
        let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let to = asked.clone();
        let send: Send = std::rc::Rc::new(move |v: Value| to.borrow_mut().push(v));
        register(ui, &send);
        let palette = json!([{"id": "skin", "name": "Skin", "color": "#d1343f"}, {"id": "seeds", "name": "Seeds", "color": "#8f1236"}]);
        let looks = json!([{"id": "ruby", "name": "Ruby", "colors": {}}, {"id": "night", "name": "Night", "colors": {"skin": "#5c4a9e"}}]);
        take(
            ui,
            &json!({"type": "pets", "items": [
                {"id": "anar", "name": "Anar", "palette": palette, "looks": looks, "from": "built-in"},
                {"id": "cat", "name": "Cat", "palette": [], "looks": [], "from": "installed"},
            ]}),
            &send,
        );
        (ui, send, asked)
    }

    fn sent(asked: &std::cell::RefCell<Vec<Value>>) -> Vec<(String, Value)> {
        let all = std::mem::take(&mut *asked.borrow_mut());
        all.iter().filter(|m| m["type"] == "set_setting").map(|m| (text(m, "key"), m["value"].clone())).collect()
    }

    #[test]
    fn what_is_tried_is_on_the_pet_until_it_is_let_go_and_only_what_changed_is_kept() {
        let (ui, send, asked) = window();
        let c = ui.state::<Choose>();
        let shown = move || ui.state::<Pets>().tried.get_untracked();
        open(ui, &send);
        assert_eq!(c.id.get_untracked(), "anar");
        c.look.set("night".into());
        assert_eq!(shown().map(|t| t.paints["look"].clone()), Some("night".into()));
        // Let go: as it was, and nothing is written.
        c.form.close();
        assert_eq!((shown(), sent(&asked)), (None, Vec::new()));
        // Opened and saved with nothing changed, nothing is written either.
        open(ui, &send);
        assert_eq!(c.look.get_untracked(), "");
        save(ui, &send);
        assert_eq!((shown(), sent(&asked)), (None, Vec::new()));
        open(ui, &send);
        c.look.set("night".into());
        c.paints[1].set("#FFF".into());
        c.paints[0].set("no colour".into());
        save(ui, &send);
        assert_eq!(sent(&asked), [("pet.colors".to_string(), json!({"anar": {"look": "night", "seeds": "#ffffff"}}))]);
        // It is shown until the settings say it, or refuse it.
        assert!(shown().is_some());
        take(ui, &json!({"type": "setting_refused", "key": "pet.colors", "error": "read-only"}), &send);
        assert_eq!(shown(), None);
    }

    #[test]
    fn another_character_or_none_is_kept_by_its_id() {
        let (ui, send, asked) = window();
        open(ui, &send);
        select(ui, "cat");
        save(ui, &send);
        assert_eq!(sent(&asked), [("pet.character".to_string(), json!("cat"))]);
        open(ui, &send);
        select(ui, "");
        save(ui, &send);
        assert_eq!(sent(&asked), [("pet.character".to_string(), json!("none"))]);
    }

    #[test]
    fn only_a_page_this_window_asked_for_is_shown_and_brings_in_what_it_showed() {
        let (ui, send, asked) = window();
        let c = ui.state::<Choose>();
        let page = json!({"type": "pet_shown", "sha256": "ab", "report": {"id": "owl", "name": "Owl"}});
        assert!(take(ui, &page, &send));
        assert!(!c.page.open.get_untracked(), "another window asked for it");
        look(ui, &send, "/tmp/owl.capet");
        take(ui, &page, &send);
        assert!(c.page.open.get_untracked() && !c.waits.get_untracked());
        assert_eq!(asked.borrow().last(), Some(&json!({"type": "pet_import", "path": "/tmp/owl.capet"})));
        take(ui, &json!({"type": "pets", "items": [{"id": "owl", "name": "Owl"}], "installed": "owl"}), &send);
        assert!(!c.page.open.get_untracked());
        assert!(c.form.open.get_untracked(), "it is there to be tried, and kept by Save alone");
        assert_eq!((c.id.get_untracked().as_str(), sent(&asked)), ("owl", Vec::new()));
    }

    #[test]
    fn a_page_says_what_the_pack_says_of_itself_and_leaves_out_what_it_does_not() {
        let lines = page_lines(&json!({"id": "owl", "version": "1.0.0", "author": "Mina", "states": ["idle", "asks"],
            "files": 3, "bytes": 2049, "sha256": "ab", "license": "", "unused": ["wings"]}));
        let of = |name: &str| lines.iter().find(|(n, _)| *n == name).map(|(_, v)| v.as_str());
        assert_eq!((of("By"), of("License"), of("States")), (Some("Mina"), None, Some("idle, asks")));
        assert_eq!((of("Files"), of("Not used")), (Some("3, 3 KB"), Some("wings")));
    }
}
