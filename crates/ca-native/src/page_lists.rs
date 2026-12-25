//! What the page in a browser takes from the window, written out for it, so that the two cannot drift: the
//! colours (`colors.json`), the sizes and fonts (`look.css`) and the characters of the icons it draws (`icons.json`), and for the page's own tests the views and a sum of
//! each theme's colours (`native.json`), all in `web/src/generated/`. The test
//! fails when a file is not what the window has now; to write them again:
//!
//! ```sh
//! scripts/in-builder.sh env WRITE_PAGE_LISTS=1 cargo test -p ca-native page_lists
//! ```

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::colors::{Colors, TABLE};
use crate::widgets::look;
use crate::{layout, widgets, workbench};

fn view(v: layout::View) -> Value {
    json!({"id": v.id(), "title": v.title(), "icon": v.icon(), "keys": v.keys(), "home": match crate::dock::home_of(v).0 {
        crate::dock::Home::Side => "side",
        crate::dock::Home::Panel => "panel",
        crate::dock::Home::Secondary => "secondary",
    }})
}

/// A theme's colours in one number (FNV-1a, 32 bits, over `field=#rrggbbaa;` in the table's order): the page's own
/// reading of the same theme gives the same one.
fn sum(theme: &ca_themes::Theme) -> u32 {
    let hash = |h: u32, b: u8| (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
    Colors::of(theme).each().iter().fold(0x811C_9DC5, |h, (field, c)| {
        format!("{field}=#{:02x}{:02x}{:02x}{:02x};", c.r, c.g, c.b, c.a).bytes().fold(h, hash)
    })
}

/// Each colour's dark and light default, then its ids: one a line, so a change shows as its line.
fn colors() -> String {
    let rows: Vec<String> = TABLE
        .iter()
        .map(|(field, ids, dark, light)| {
            let row: Vec<&str> = [*dark, *light].into_iter().chain(ids.iter().copied()).collect();
            format!("  {}: {}", json!(field), json!(row))
        })
        .collect();
    format!("{{\n{}\n}}\n", rows.join(",\n"))
}

/// The character of each icon the page draws (`web/src/icons-used.json`, kept by hand; a test of the page's fails
/// for one it names that is not there) in the Codicons font (`assets/codicon.ttf`, the file the page draws them with
/// too). Only those: the page carries no name it has no use for.
fn icons() -> String {
    let used = std::fs::read_to_string(folder().join("../icons-used.json")).expect("web/src/icons-used.json");
    let used: Vec<String> = serde_json::from_str(&used).expect("a list of names");
    assert!(used.is_sorted() && used.windows(2).all(|w| w[0] != w[1]), "icons-used.json: in order, each once");
    let rows: Vec<String> = used
        .iter()
        .map(|name| {
            let code = crate::icons_table::CODICONS.iter().find(|(n, _)| n == name).map(|(_, code)| code);
            format!("  {}: {}", json!(name), code.unwrap_or_else(|| panic!("{name}: the font has no such icon")))
        })
        .collect();
    format!("{{\n{}\n}}\n", rows.join(",\n"))
}

fn native() -> String {
    let lines = |of: Vec<String>, (open, close): (char, char)| format!("{open}\n    {}\n  {close}", of.join(",\n    "));
    let views = layout::VIEWS.into_iter().map(|v| view(v).to_string()).collect();
    let sums = ca_themes::built_in().iter().map(|t| format!("{}: {}", json!(t.id), sum(t))).collect();
    format!("{{\n  \"views\": {},\n  \"themes\": {}\n}}\n", lines(views, ('[', ']')), lines(sums, ('{', '}')),)
}

fn look_css() -> String {
    let px = |n: f64| format!("{n}px");
    let families = |names: &[&str], or: &str| {
        names.iter().map(|n| format!("\"{n}\"")).chain([or.to_string()]).collect::<Vec<_>>().join(", ")
    };
    let sizes = [
        ("r-sm", px(look::R_SM)),
        ("r-md", px(look::R_MD)),
        ("r-lg", px(look::R_LG)),
        ("r-xl", px(look::R_XL)),
        ("h-sm", px(look::H_SM)),
        ("h-md", px(look::H_MD)),
        ("h-lg", px(look::H_LG)),
        ("row", px(look::ROW)),
        ("row-menu", px(look::ROW_MENU)),
        ("column", px(look::COLUMN)),
        ("gap-sm", px(look::GAP_SM)),
        ("gap", px(look::GAP)),
        ("gap-lg", px(look::GAP_LG)),
        ("pad-button", px(look::PAD_BUTTON)),
        ("text-xs", px(look::TEXT_XS.into())),
        ("text-sm", px(look::TEXT_SM.into())),
        ("text", px(look::TEXT.into())),
        ("text-lg", px(look::TEXT_LG.into())),
        ("icon", px(look::ICON.into())),
        ("ring", px(look::RING)),
        ("ring-strong", px(look::RING_STRONG)),
        ("scrollbar", px(workbench::SCROLLBAR)),
        ("scrollbar-inset", px(workbench::SCROLLBAR_INSET)),
        ("ui-font", families(widgets::UI_FONTS, "sans-serif")),
        ("mono-font", families(widgets::MONO_FONTS, "monospace")),
    ];
    let lines: String = sizes.iter().map(|(n, v)| format!("  --w-{n}: {v};\n")).collect();
    format!(
        "/* Written by crates/ca-native/src/page_lists.rs from the window's own sizes and fonts: do not edit. */\n\
         :root[data-host=\"browser\"] {{\n{lines}}}\n"
    )
}

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/src/generated")
}

#[test]
fn the_page_has_the_windows_views_colours_sizes_and_fonts_as_they_are_now() {
    // The views as the window itself has them (their icons go by which are there).
    layout::ready_as_written();
    let write = std::env::var_os("WRITE_PAGE_LISTS").is_some();
    let mut old = Vec::new();
    let files =
        [("native.json", native()), ("colors.json", colors()), ("icons.json", icons()), ("look.css", look_css())];
    for (name, now) in files {
        let file = folder().join(name);
        if write {
            std::fs::create_dir_all(folder()).expect("the folder");
            std::fs::write(&file, &now).expect("written");
        }
        // A checkout may have other line ends.
        let has = std::fs::read_to_string(&file).unwrap_or_default().replace('\r', "");
        if has != now {
            old.push(name);
        }
    }
    layout::also_ready(&[]);
    assert!(
        old.is_empty(),
        "web/src/generated/{old:?} is not what the window has now; write it again: \
         scripts/in-builder.sh env WRITE_PAGE_LISTS=1 cargo test -p ca-native page_lists"
    );
}
