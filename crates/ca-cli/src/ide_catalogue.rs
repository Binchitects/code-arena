//! Catalogues of plugins and skills in the IDE: added, searched, an entry read, installed and updated, as
//! `code-arena plugin catalogue …` does it (`catalogue`, which says what each step is).
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver. All of it is answered while a turn runs too, off
//! the driver's loop (a catalogue may take a while to fetch). Nothing is fetched but by `catalogue_add`,
//! `catalogue_refresh`, and `catalogue_show` of an entry in a repository of its own.
//!
//! - `catalogue{key?}` → `catalogue{sources: [{name, address, commit, read, entries, error}], items: [{name, catalogue,
//!   kind: "plugin"|"skill", description, version, from, installed, newer}], more, error?}`: as last read. `newer`: what
//!   is said when it is installed and the catalogue has another one (null: it is not so).
//! - `catalogue_add{address, name?, ref?}` (a git address or a folder), `catalogue_refresh{name?}`,
//!   `catalogue_remove{name}` → a `notice{of}`, then `catalogue`.
//! - `catalogue_show{name, catalogue, key?}` → `catalogue_entry{name, catalogue, text, sha256, commit, warnings, runs,
//!   changes, on}` or `{name, catalogue, error}`: all it holds, as text to read. `runs`: it has hooks, servers or programs;
//!   `changes`: null when it is not installed, else whether this is another than the one installed; `on`: the person has
//!   the plugin on, so that installing this trusts it too.
//! - `catalogue_install{name, catalogue, sha256}` → a `notice{of}`, then `plugins` and `catalogue`. `sha256` is the one
//!   `catalogue_entry` said: nothing else is installed. A new plugin is off; one that is on is
//!   replaced by it and trusted as it was shown.
//! - `plugin_line{line}`: the chat's `/plugin LINE` → a `notice`, then `plugins` and `catalogue`.

use serde_json::{Value, json};

use crate::catalogue::command::{Here as Command, run, words};
use crate::ide_ext::{Area, Rule, Shared, kind, say, send};

/// This area in the driver.
pub struct Here;

/// The most entries the faces are sent: they search among them themselves.
const MOST: usize = 3_000;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("catalogue", Rule::Turn),
        ("catalogue_add", Rule::Turn),
        ("catalogue_refresh", Rule::Turn),
        ("catalogue_remove", Rule::Turn),
        ("catalogue_show", Rule::Turn),
        ("catalogue_install", Rule::Turn),
        ("plugin_line", Rule::Turn),
    ];

    fn shared(sh: &Shared, m: &Value) -> bool {
        let (sh, m) = (sh.clone(), m.clone());
        tokio::task::spawn_blocking(move || answer(&sh, &m));
        true
    }
}

fn answer(sh: &Shared, m: &Value) {
    let here = Command::new(&sh.paths, &sh.settings, sh.home.clone(), sh.workspace.cwd());
    let (place, data) = (&here.place, &here.place.data);
    let text = |k: &str| m[k].as_str().map(str::trim).filter(|t| !t.is_empty());
    let name = text("name").unwrap_or("");
    let spec = format!("{name}@{}", text("catalogue").unwrap_or(""));
    let said = match kind(m) {
        "catalogue" => {
            list(sh, &m["key"]);
            return;
        }
        "catalogue_show" => {
            let mut v = match crate::catalogue::show(place, &spec, true, None) {
                Ok(v) => json!({"text": v.text, "sha256": v.shown.sha256, "commit": v.shown.commit,
                                "warnings": v.warnings, "runs": v.runs, "changes": v.changes,
                                "on": here.yours().contains(&v.shown.name)}),
                Err(e) => json!({"error": e}),
            };
            (v["type"], v["name"], v["catalogue"]) = (json!("catalogue_entry"), json!(name), m["catalogue"].clone());
            if !m["key"].is_null() {
                v["key"] = m["key"].clone();
            }
            send(&sh.out, v);
            return;
        }
        "plugin_line" => {
            let said = match run(&here, &words(m["line"].as_str().unwrap_or(""))) {
                Ok((t, _)) => t,
                Err(e) => format!("{e:#}"),
            };
            say(&sh.out, &said);
            send(&sh.out, crate::ide_harness::plugins_reply(sh));
            list(sh, &Value::Null);
            return;
        }
        "catalogue_add" => crate::catalogue::add(place, text("address").unwrap_or(""), text("name"), text("ref")),
        "catalogue_refresh" => crate::catalogue::refresh(place, text("name")).map(|l| l.join("\n")),
        "catalogue_remove" => crate::catalogue::remove(data, name),
        _ => crate::catalogue::install(place, &spec, text("sha256").unwrap_or(""), here.yours()),
    };
    let of = kind(m);
    send(
        &sh.out,
        match said {
            Ok(t) => json!({"type": "notice", "text": t, "of": of}),
            Err(t) => json!({"type": "notice", "text": t, "of": of, "error": true}),
        },
    );
    // An update found, or something installed, is said in the plugins' list too.
    send(&sh.out, crate::ide_harness::plugins_reply(sh));
    list(sh, &Value::Null);
}

fn list(sh: &Shared, key: &Value) {
    let mut v = crate::catalogue::told(&sh.paths.data, MOST);
    v["type"] = json!("catalogue");
    if !key.is_null() {
        v["key"] = key.clone();
    }
    send(&sh.out, v);
}
