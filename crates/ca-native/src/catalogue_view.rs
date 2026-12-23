//! Catalogues of plugins and skills in the window: a section of the Extensions view, and a tab that shows an entry.
//!
//! The section lists the catalogues the person added (none at first, and nothing is fetched until they add one), each
//! with Refresh and Remove, and the entries the search finds. Show… opens the entry's tab: all it holds, as the driver
//! says it (what it runs, what to look out for, what is another than the one installed, the text of its files), and
//! over it Install, or Update. That sends the hash of what the tab shows, so nothing else is installed. An installed
//! plugin is off; its switch in the Plugins section trusts it.
//!
//! The driver's side is `ca-cli/src/ide_catalogue.rs`. What every part has (`register`, `take`) is said in `ext.rs`.

use std::rc::Rc;

use floem::prelude::*;
use floem::reactive::create_memo;
use floem::style::CursorStyle;
use floem::views::{VirtualDirection, VirtualItemSize};
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use crate::editor::kinds;
use crate::extensions_view::{Card, card, small_button};
use crate::icons::icon;
use crate::layout::View;
use crate::state::{Send, Tab, Ui};
use crate::widgets::tip::tooltip;
use crate::widgets::{MONO_FONT, action, bold, dialog, quick, toast};

/// The tab's kind: `catalogue:NAME@CATALOGUE`.
const KIND: &str = "catalogue";

pub const ADD: &str = "codeArena.catalogue.add";
pub const REFRESH: &str = "codeArena.catalogue.refresh";

/// The most entries drawn at once: more are found by more words.
const MOST: usize = 60;
/// A line's height in the tab.
const ROW: f64 = 18.0;

/// A catalogue the person added.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Source {
    pub name: String,
    pub address: String,
    pub commit: String,
    pub entries: usize,
    pub error: String,
}

/// An entry of one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Item {
    pub name: String,
    pub catalogue: String,
    pub skill: bool,
    pub version: String,
    pub description: String,
    /// The repository or folder its files are from.
    pub from: String,
    pub installed: bool,
    /// What is said when it is installed and the catalogue has another one.
    pub newer: String,
}

/// A row of the section.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Line {
    Source(Source),
    Item(Item),
    /// So many more were found.
    More(usize),
}

/// What the driver said last.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Known {
    pub sources: Vec<Source>,
    pub items: Vec<Item>,
    pub error: String,
}

/// An entry as it was shown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub catalogue: String,
    pub lines: Vec<String>,
    pub sha256: String,
    pub error: bool,
    /// Whether it has hooks, servers or programs.
    pub runs: bool,
    /// Whether another is installed (`Some(false)`: this very one).
    pub changes: Option<bool>,
    /// The plugin is on, so that an update of it is trusted as it is shown.
    pub on: bool,
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").trim().to_string()
}

/// What a `catalogue` says.
pub fn known_of(m: &Value) -> Known {
    let source = |v: &Value| Source {
        name: text(&v["name"]),
        address: text(&v["address"]),
        commit: text(&v["commit"]),
        entries: v["entries"].as_u64().unwrap_or(0) as usize,
        error: text(&v["error"]),
    };
    let item = |v: &Value| Item {
        name: text(&v["name"]),
        catalogue: text(&v["catalogue"]),
        skill: v["kind"] == "skill",
        version: text(&v["version"]),
        description: text(&v["description"]),
        from: text(&v["from"]),
        installed: v["installed"] == true,
        newer: text(&v["newer"]),
    };
    Known {
        sources: m["sources"].as_array().into_iter().flatten().map(source).filter(|s| !s.name.is_empty()).collect(),
        items: m["items"].as_array().into_iter().flatten().map(item).filter(|i| !i.name.is_empty()).collect(),
        error: text(&m["error"]),
    }
}

/// What a `catalogue_entry` says.
pub fn entry_of(m: &Value) -> Entry {
    let error = m["error"].as_str();
    Entry {
        name: text(&m["name"]),
        catalogue: text(&m["catalogue"]),
        lines: error.or(m["text"].as_str()).unwrap_or("").lines().map(|l| l.replace('\t', "    ")).collect(),
        sha256: text(&m["sha256"]),
        error: error.is_some(),
        runs: m["runs"] == true,
        changes: m["changes"].as_bool(),
        on: m["on"] == true,
    }
}

/// The section's rows: the catalogues (while nothing is searched for), then the entries that have every word, those
/// with it in their names first.
pub fn lines(known: &Known, words: &str) -> Vec<Line> {
    let words: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
    let mut out: Vec<Line> = Vec::new();
    if words.is_empty() {
        out.extend(known.sources.iter().cloned().map(Line::Source));
    }
    let mut found: Vec<(bool, &Item)> = known
        .items
        .iter()
        .filter_map(|i| {
            let name = i.name.to_lowercase();
            let rest = format!("{} {}", i.description, i.catalogue).to_lowercase();
            let all = words.iter().all(|w| name.contains(w.as_str()) || rest.contains(w.as_str()));
            all.then(|| (!words.iter().any(|w| name.contains(w.as_str())), i))
        })
        .collect();
    found.sort_by_key(|(far, i)| (*far, i.newer.is_empty()));
    let more = found.len().saturating_sub(MOST);
    out.extend(found.into_iter().take(MOST).map(|(_, i)| Line::Item(i.clone())));
    if more > 0 {
        out.push(Line::More(more));
    }
    out
}

/// The part's own state.
#[derive(Clone, Copy)]
pub struct Cat {
    pub known: RwSignal<Option<Rc<Known>>>,
    entry: RwSignal<Option<Rc<Entry>>>,
    /// Something was asked for and is not answered yet.
    pub busy: RwSignal<bool>,
}

impl crate::ext::State for Cat {
    fn new(ui: Ui) -> Self {
        let s = ui.scope;
        Cat { known: s.create_rw_signal(None), entry: s.create_rw_signal(None), busy: s.create_rw_signal(false) }
    }
}

pub fn state(ui: Ui) -> Cat {
    ui.state::<Cat>()
}

fn ask(ui: Ui, send: &Send, m: Value) {
    state(ui).busy.set(true);
    send(m);
}

/// Add Catalogue…: its address, then it is read.
pub fn add(ui: Ui, send: &Send) {
    let send = send.clone();
    quick::input("Add Catalogue")
        .placeholder("https://example.com/team/plugins.git")
        .prompt("A git address or a folder that lists plugins and skills. It is read, and nothing of it is installed or run")
        .validate(|v| v.trim().is_empty().then(|| "An address is needed.".into()))
        .open(ui, move |a| {
            if let Some(a) = a.map(|a| a.trim().to_string()).filter(|a| !a.is_empty()) {
                ask(ui, &send, json!({"type": "catalogue_add", "address": a}));
            }
        });
}

fn refresh(ui: Ui, send: &Send) {
    ask(ui, send, json!({"type": "catalogue_refresh"}));
}

/// Opens an entry's tab, and has it shown there.
pub fn show(ui: Ui, send: &Send, name: &str, catalogue: &str) {
    let st = state(ui);
    st.entry.set(None);
    ask(ui, send, json!({"type": "catalogue_show", "name": name, "catalogue": catalogue}));
    kinds::open(ui, &format!("{KIND}:{name}@{catalogue}"));
}

/// Installs what the tab shows: the hash says which.
fn install(ui: Ui, send: &Send, e: &Entry) {
    let (send, e2) = (send.clone(), e.clone());
    let update = e.changes == Some(true);
    let (ask_words, detail) = if update {
        (
            format!("Update '{}' to what is shown here?", e.name),
            if e.on {
                "It takes the place of the one you have on, and you trust it as it is shown here: its hooks, servers and programs run on this computer as you."
            } else {
                "It takes the place of the one you have, and stays off."
            },
        )
    } else if e.runs {
        (
            format!("Install '{}'?", e.name),
            "It has hooks, servers or programs that would run on this computer as you. It is installed turned off: they run once you turn it on.",
        )
    } else {
        (format!("Install '{}'?", e.name), "It is installed turned off: turn it on in the Plugins section to use it.")
    };
    dialog::ask(&ask_words)
        .detail(detail)
        .kind(dialog::Kind::Warning)
        .button(match (update, e.on) {
            (true, true) => "Trust and Update",
            (true, false) => "Update",
            _ => "Install",
        })
        .open(ui, move |a| {
            if a.yes() {
                let m = json!({"type": "catalogue_install", "name": e2.name, "catalogue": e2.catalogue, "sha256": e2.sha256});
                ask(ui, &send, m);
            }
        });
}

fn remove(ui: Ui, send: &Send, name: &str) {
    let (send, name) = (send.clone(), name.to_string());
    dialog::ask(&format!("Remove the catalogue '{name}'?"))
        .detail("What you installed from it stays, and gets no more updates.")
        .button("Remove")
        .destructive()
        .open(ui, move |a| {
            if a.yes() {
                ask(ui, &send, json!({"type": "catalogue_remove", "name": name}));
            }
        });
}

/// A row of the section drawn.
pub fn row(ui: Ui, send: &Send, l: Line) -> AnyView {
    let t = ui.colors;
    let pic = |name: &'static str| {
        container(icon(name, 32.0).style(move |s| s.color(t.get().icon)))
            .style(|s| s.width(42.0).height(42.0).items_center().justify_center().flex_shrink(0.0_f32))
            .into_any()
    };
    match l {
        Line::Source(s) => {
            let (again, name) = (send.clone(), s.name.clone());
            let (gone, gone_name) = (send.clone(), s.name.clone());
            let actions = h_stack((
                tooltip(
                    action(t, "refresh", move || {
                        ask(ui, &again, json!({"type": "catalogue_refresh", "name": name}));
                    }),
                    || label(|| "Read It Again"),
                ),
                tooltip(action(t, "trash", move || remove(ui, &gone, &gone_name)), || label(|| "Remove Catalogue")),
            ))
            .style(|s| s.items_center().gap(4.0).flex_shrink(0.0_f32));
            let middle = if s.error.is_empty() { s.address.clone() } else { s.error.clone() };
            let commit: String = s.commit.chars().take(10).collect();
            let footer = match (s.entries, commit.is_empty()) {
                (1, true) => "1 entry".to_string(),
                (n, true) => format!("{n} entries"),
                (n, false) => format!("{n} at commit {commit}"),
            };
            let tip = format!("The catalogue {}\n{}\n{}", s.name, s.address, s.commit);
            let w = Card { name: s.name, version: String::new(), tag: Some("Catalogue"), middle, footer, tip };
            card(ui, pic("library"), w, actions.into_any(), false)
        }
        Line::Item(i) => {
            let (to, name, of) = (send.clone(), i.name.clone(), i.catalogue.clone());
            let words = if i.newer.is_empty() { "Show\u{2026}" } else { "Show Update\u{2026}" };
            let go = small_button(t, words, true, move || show(ui, &to, &name, &of));
            let tag = match (i.installed, i.skill) {
                (true, _) => Some("Installed"),
                (false, true) => Some("Skill"),
                _ => None,
            };
            let mut tip = format!("{} {}\n{}\nFrom {}", i.name, i.version, i.description, i.from);
            if !i.newer.is_empty() {
                tip.push_str(&format!("\n{}", i.newer));
            }
            let w = Card { name: i.name, version: i.version, tag, middle: i.description, footer: i.catalogue, tip };
            card(ui, pic(if i.skill { "lightbulb" } else { "package" }), w, go.into_any(), false)
        }
        Line::More(n) => label(move || format!("{n} more: search for one by its name or by what it does."))
            .style(move |s| s.font_size(12.0).color(t.get().desc).padding_horiz(20.0).padding_vert(8.0))
            .into_any(),
    }
}

/// The entry's tab: what may be done with it, over all it holds.
fn tab_view(ui: Ui, send: Send, tab: &Tab) -> AnyView {
    let (t, st) = (ui.colors, state(ui));
    let spec = kinds::split(&tab.path).map(|(_, rest)| rest.to_string()).unwrap_or_default();
    let mine = create_memo(move |_| {
        st.entry.get().filter(|e| format!("{}@{}", e.name, e.catalogue) == spec).unwrap_or_default()
    });
    let spec_of = mine;
    let title = label(move || {
        let e = mine.get();
        match (e.name.is_empty(), st.busy.get()) {
            (true, true) => "Reading what it holds\u{2026}".to_string(),
            (true, false) => "Show it again from the Extensions view.".to_string(),
            _ => format!("{}, from the catalogue {}", e.name, e.catalogue),
        }
    })
    .style(|s| bold(s.font_size(15.0)).min_width(0.0).flex_shrink(1.0_f32).text_ellipsis());
    let to = send.clone();
    let act = dyn_container(
        move || mine.with(|e| (!e.error && !e.sha256.is_empty(), e.changes)),
        move |(can, changes)| {
            let to = to.clone();
            let words = match changes {
                _ if !can => return empty().into_any(),
                Some(false) => {
                    return label(|| "This very one is installed")
                        .style(move |s| s.font_size(12.0).color(t.get().desc))
                        .into_any();
                }
                Some(true) => "Update\u{2026}",
                None => "Install\u{2026}",
            };
            small_button(t, words, true, move || {
                if !st.busy.get_untracked() {
                    install(ui, &to, &spec_of.get_untracked());
                }
            })
            .into_any()
        },
    );
    let top = h_stack((title, empty().style(|s| s.flex_grow(1.0_f32)), act)).style(move |s| {
        s.width_full()
            .items_center()
            .gap(12.0)
            .padding_horiz(16.0)
            .padding_vert(8.0)
            .border_bottom(1.0)
            .border_color(t.get().panel_border)
    });
    let list = virtual_stack(
        VirtualDirection::Vertical,
        VirtualItemSize::Fixed(Box::new(|| ROW)),
        move || mine.with(|e| e.lines.iter().cloned().enumerate().collect::<im::Vector<_>>()),
        |(n, l): &(usize, String)| (*n, l.clone()),
        move |(_, l)| {
            // What to look at stands out: the titles that say so, and in what changed what came and what went.
            let loud = l.starts_with("CHANGED") || l.starts_with("LOOK AT") || l == "Look out for:";
            label(move || l.clone()).style(move |s| {
                let c = t.get();
                s.height(ROW)
                    .items_center()
                    .flex_shrink(0.0_f32)
                    .padding_horiz(16.0)
                    .font_family(MONO_FONT.clone())
                    .font_size(12.0)
                    .color(if loud { c.warning } else { c.editor_fg })
            })
        },
    )
    .style(|s| s.flex_col().min_width_full().padding_vert(8.0));
    let body = scroll(list).style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).width_full().min_height(0.0));
    v_stack((top, body))
        .style(move |s| {
            s.size_full().background(t.get().editor_bg).color(t.get().editor_fg).cursor(CursorStyle::Default)
        })
        .into_any()
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: Ui, _send: &Send) {
    use crate::commands::{add as put, command};
    use crate::menus::{Menu, item};
    let title = |_ui: Ui, rest: &str| rest.split('@').next().unwrap_or(rest).to_string();
    kinds::add(kinds::kind(KIND, title, tab_view).icon("package"));
    put(command(ADD, "Extensions", "Add Catalogue of Plugins and Skills...", add));
    put(command(REFRESH, "Extensions", "Refresh Catalogues", refresh));
    let at = Menu::ViewTitle(View::Extensions);
    crate::menus::add(at, item(ADD).group("3_catalogue").order(1));
    crate::menus::add(at, item(REFRESH).group("3_catalogue").order(2));
}

/// The session's messages that are this part's, taken in. None is taken away.
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let st = state(ui);
    match m["type"].as_str().unwrap_or("") {
        "catalogue" => {
            let known = Some(Rc::new(known_of(m)));
            if st.known.with_untracked(|k| *k != known) {
                st.known.set(known);
            }
        }
        "catalogue_entry" => {
            st.busy.set(false);
            st.entry.set(Some(Rc::new(entry_of(m))));
        }
        // The chat's `/plugin …` changes what is here too: the driver sends the list after it.
        "notice" if m["of"].as_str().is_some_and(|o| o.starts_with("catalogue_")) => {
            st.busy.set(false);
            let said = m["text"].as_str().unwrap_or("");
            if m["error"] == true {
                toast::error(ui, said);
                return false;
            }
            toast::info(ui, said);
            // Its tab says what is so now: this very one is installed.
            if m["of"] == "catalogue_install"
                && let Some(e) = st.entry.get_untracked()
            {
                ask(ui, send, json!({"type": "catalogue_show", "name": e.name, "catalogue": e.catalogue}));
            }
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said() -> Value {
        json!({"type": "catalogue", "more": 0,
            "sources": [{"name": "team", "address": "https://example.com/t.git", "commit": "ab", "entries": 2}],
            "items": [
                {"name": "kit", "catalogue": "team", "kind": "plugin", "description": "Checks SQL", "installed": true, "newer": null},
                {"name": "sql", "catalogue": "team", "kind": "skill", "description": "Writes queries", "newer": "there is another"}]})
    }

    fn names(l: &[Line]) -> Vec<&str> {
        l.iter()
            .map(|l| match l {
                Line::Source(s) => s.name.as_str(),
                Line::Item(i) => i.name.as_str(),
                Line::More(_) => "more",
            })
            .collect()
    }

    #[test]
    fn the_catalogues_are_listed_then_what_a_search_finds_by_name_first() {
        let k = known_of(&said());
        assert_eq!(names(&lines(&k, "")), ["team", "sql", "kit"], "one with an update goes first");
        assert_eq!(names(&lines(&k, "SQL")), ["sql", "kit"]);
        assert_eq!(names(&lines(&k, "checks team")), ["kit"]);
        assert!(lines(&k, "none").is_empty() && lines(&Known::default(), "").is_empty());
        let many =
            Known { items: vec![Item { name: "x".into(), ..Default::default() }; MOST + 3], ..Default::default() };
        assert_eq!(lines(&many, "").last(), Some(&Line::More(3)));
    }

    #[test]
    fn what_an_entry_holds_is_kept_with_the_hash_that_installs_it() {
        let ui = Ui::new();
        let sent = Rc::new(std::cell::RefCell::new(Vec::<Value>::new()));
        let to = sent.clone();
        let send: Send = Rc::new(move |v| to.borrow_mut().push(v));
        show(ui, &send, "kit", "team");
        assert_eq!(sent.borrow()[0], json!({"type": "catalogue_show", "name": "kit", "catalogue": "team"}));
        assert!(state(ui).busy.get_untracked());
        take(
            ui,
            &json!({"type": "catalogue_entry", "name": "kit", "catalogue": "team", "text": "a\n\tb", "sha256": "12",
                         "runs": true, "changes": null}),
            &send,
        );
        let e = state(ui).entry.get_untracked().expect("kept");
        assert_eq!(
            (e.lines.as_slice(), e.sha256.as_str(), e.runs, e.changes),
            (&["a".to_string(), "    b".into()][..], "12", true, None)
        );
        assert!(!state(ui).busy.get_untracked());
        // Installed: it is shown again, as it is now.
        take(ui, &json!({"type": "notice", "of": "catalogue_install", "text": "Installed kit."}), &send);
        assert_eq!(sent.borrow().len(), 2);
        // An error is shown in the tab, with nothing to install.
        let e = entry_of(&json!({"name": "kit", "catalogue": "team", "error": "no"}));
        assert!(e.error && e.sha256.is_empty() && e.lines == ["no"]);
        register(ui, &send);
        assert!(crate::commands::find(ADD).is_some());
    }
}
