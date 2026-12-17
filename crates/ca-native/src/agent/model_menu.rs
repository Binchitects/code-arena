//! What the model menu holds, as a plain list of rows, apart from how it is drawn.
//!
//! The menu is a compact popover over the model's button: the models, one row each (the name, and a muted line under
//! it when there is a word to say of the model), a check by the one in force; and nothing else. Past five models the
//! first five are the ones used last (then Arena's own order) and the rest are under "More models". The levels of
//! thinking the model in force offers are one section under a divider, there only while the model thinks. A search
//! field is there only for a list longer than twelve. The providers, the account and Team Mode are not in it.
//!
//! This part has no window in it, so the rows can be tested whole.

/// How many models are listed before "More models" holds the rest.
pub const FIRST: usize = 5;
/// A list longer than this has a search field.
pub const SEARCH_ABOVE: usize = 12;
/// The most characters of a name a row shows; past it the name is cut with an ellipsis (its row has it whole as its
/// tooltip).
pub const NAME_MOST: usize = 34;
/// The least characters of the model's name the button always shows.
pub const BUTTON_LEAST: usize = 8;

/// What the menu is given of a model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    pub id: String,
    /// One line to say under the name (none: no line).
    pub note: String,
    /// Whether it may be chosen.
    pub enabled: bool,
}

/// The levels of the model in force, Default first, each with the words said under it, and the one in force.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Levels {
    pub rows: Vec<Level>,
    pub now: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Level {
    pub value: String,
    pub name: String,
    pub note: String,
}

/// One row of the menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    /// The search field (a list of more than twelve).
    Search,
    Model {
        id: String,
        name: String,
        tip: String,
        note: String,
        checked: bool,
        enabled: bool,
    },
    /// The row that opens the models past the first five, and how many they are.
    More {
        count: usize,
    },
    Line,
    Heading(String),
    Level {
        value: String,
        name: String,
        note: String,
        checked: bool,
    },
    /// What an empty list says.
    Empty(String),
}

/// The menu: its own rows, and the models "More models" opens.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Menu {
    pub top: Vec<Row>,
    pub more: Vec<Row>,
}

/// What an empty list says.
pub const NO_MODELS: &str = "No models";

/// A name as a row shows it: whole, or cut to `NAME_MOST` characters with an ellipsis.
pub fn clip(name: &str) -> String {
    if name.chars().count() <= NAME_MOST {
        return name.to_string();
    }
    let mut cut: String = name.chars().take(NAME_MOST - 1).collect();
    cut.push('\u{2026}');
    cut
}

/// The model's name as its button says it: the name, and "Model" while there is none.
pub fn button_words(model: &str) -> String {
    if model.is_empty() { "Model".to_string() } else { model.to_string() }
}

/// The order the models are listed in: the one in force first, then those used last (the most recent first), then
/// the rest in the order the gateway gave them.
pub fn ordered(models: &[Model], now: &str, recent: &[String]) -> Vec<Model> {
    let mut out: Vec<Model> = Vec::with_capacity(models.len());
    let take = |id: &str, out: &mut Vec<Model>| {
        if !out.iter().any(|m| m.id == id)
            && let Some(m) = models.iter().find(|m| m.id == id)
        {
            out.push(m.clone());
        }
    };
    take(now, &mut out);
    for id in recent {
        take(id, &mut out);
    }
    for m in models {
        take(&m.id, &mut out);
    }
    out
}

/// Notes that `id` was used last: first in the list, once, and no more than the menu has room to show are kept.
pub fn remember(recent: &mut Vec<String>, id: &str) {
    recent.retain(|r| r != id);
    recent.insert(0, id.to_string());
    recent.truncate(FIRST * 2);
}

fn model_row(m: &Model, now: &str) -> Row {
    let name = clip(&m.id);
    Row::Model {
        tip: if name == m.id { String::new() } else { m.id.clone() },
        name,
        id: m.id.clone(),
        note: m.note.clone(),
        checked: m.id == now,
        enabled: m.enabled,
    }
}

/// The menu for these models. `levels` is none while the model in force does not think (or offers no level but
/// Default): no section then.
pub fn build(models: &[Model], now: &str, recent: &[String], levels: Option<&Levels>) -> Menu {
    let all = ordered(models, now, recent);
    let mut top = Vec::new();
    let mut more = Vec::new();
    if all.is_empty() {
        top.push(Row::Empty(NO_MODELS.to_string()));
        return Menu { top, more };
    }
    if all.len() > SEARCH_ABOVE {
        top.push(Row::Search);
    }
    top.extend(all.iter().take(FIRST).map(|m| model_row(m, now)));
    if all.len() > FIRST {
        top.push(Row::Line);
        top.push(Row::More { count: all.len() - FIRST });
        more.extend(all.iter().skip(FIRST).map(|m| model_row(m, now)));
    }
    if let Some(l) = levels.filter(|l| l.rows.len() > 1) {
        top.push(Row::Line);
        top.push(Row::Heading("Thinking".to_string()));
        top.extend(l.rows.iter().map(|r| Row::Level {
            value: r.value.clone(),
            name: r.name.clone(),
            note: r.note.clone(),
            checked: r.value == l.now || (l.now.is_empty() && r.value == "default"),
        }));
    }
    Menu { top, more }
}

/// The models that match the words typed in the search field, in the list's order; the search looks in every model,
/// not the first five alone. Each word must be in the name.
pub fn found(models: &[Model], now: &str, recent: &[String], typed: &str) -> Vec<Row> {
    let words: Vec<String> = typed.split_whitespace().map(str::to_lowercase).collect();
    let rows: Vec<Row> = ordered(models, now, recent)
        .iter()
        .filter(|m| {
            let id = m.id.to_lowercase();
            words.iter().all(|w| id.contains(w.as_str()))
        })
        .map(|m| model_row(m, now))
        .collect();
    if rows.is_empty() { vec![Row::Empty("No match".to_string())] } else { rows }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn models(n: usize) -> Vec<Model> {
        (1..=n).map(|i| Model { id: format!("m{i}"), note: String::new(), enabled: true }).collect()
    }

    fn said(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                Row::Search => "[search]".to_string(),
                Row::Model { name, checked, .. } => format!("{}{name}", if *checked { "\u{2713} " } else { "" }),
                Row::More { count } => format!("> More models ({count})"),
                Row::Line => "---".to_string(),
                Row::Heading(h) => format!("#{h}"),
                Row::Level { name, checked, .. } => format!("{}{name}", if *checked { "\u{2713} " } else { "" }),
                Row::Empty(w) => w.clone(),
            })
            .collect()
    }

    fn levels(now: &str) -> Levels {
        let row = |value: &str, name: &str| Level { value: value.into(), name: name.into(), note: String::new() };
        Levels { rows: vec![row("default", "Default"), row("low", "Low"), row("high", "High")], now: now.into() }
    }

    #[test]
    fn three_models_are_three_rows_and_the_one_in_force_is_checked() {
        let menu = build(&models(3), "m2", &[], None);
        assert_eq!(said(&menu.top), ["\u{2713} m2", "m1", "m3"]);
        assert!(menu.more.is_empty());
    }

    #[test]
    fn eight_models_are_five_rows_a_divider_and_more_models() {
        let menu = build(&models(8), "m1", &[], None);
        assert_eq!(said(&menu.top), ["\u{2713} m1", "m2", "m3", "m4", "m5", "---", "> More models (3)"]);
        assert_eq!(said(&menu.more), ["m6", "m7", "m8"]);
    }

    #[test]
    fn five_models_have_no_more_models_row() {
        let menu = build(&models(5), "m1", &[], None);
        assert_eq!(menu.top.len(), 5);
        assert!(menu.more.is_empty());
    }

    #[test]
    fn the_first_five_are_the_ones_used_last_then_the_gateways_order() {
        let recent = vec!["m7".to_string(), "m3".to_string(), "gone".to_string()];
        let menu = build(&models(8), "m1", &recent, None);
        assert_eq!(said(&menu.top)[..5], ["\u{2713} m1", "m7", "m3", "m2", "m4"]);
        assert_eq!(said(&menu.more), ["m5", "m6", "m8"]);
        let mut r = vec!["a".to_string(), "b".to_string()];
        remember(&mut r, "b");
        remember(&mut r, "c");
        assert_eq!(r, ["c", "b", "a"]);
    }

    #[test]
    fn the_model_in_force_is_listed_even_when_the_gateway_did_not_name_it() {
        let menu = build(&models(2), "own", &[], None);
        assert_eq!(said(&menu.top), ["m1", "m2"], "an unknown model is the caller's to add to the list");
        let mut all = models(2);
        all.insert(0, Model { id: "own".into(), note: String::new(), enabled: true });
        assert_eq!(said(&build(&all, "own", &[], None).top), ["\u{2713} own", "m1", "m2"]);
    }

    #[test]
    fn a_model_that_thinks_has_one_section_of_its_levels_under_a_divider() {
        let menu = build(&models(2), "m1", &[], Some(&levels("high")));
        assert_eq!(said(&menu.top), ["\u{2713} m1", "m2", "---", "#Thinking", "Default", "Low", "\u{2713} High"]);
        // Nothing said of the level is Default.
        let menu = build(&models(2), "m1", &[], Some(&levels("")));
        assert_eq!(said(&menu.top)[4], "\u{2713} Default");
    }

    #[test]
    fn a_model_with_no_level_to_choose_has_no_section() {
        let only_default = Levels { rows: levels("").rows[..1].to_vec(), now: String::new() };
        assert_eq!(said(&build(&models(2), "m1", &[], Some(&only_default)).top), ["\u{2713} m1", "m2"]);
        assert_eq!(said(&build(&models(2), "m1", &[], None).top), ["\u{2713} m1", "m2"]);
    }

    #[test]
    fn the_levels_follow_the_more_models_row() {
        let menu = build(&models(7), "m1", &[], Some(&levels("")));
        let said = said(&menu.top);
        assert_eq!(said[5..], ["---", "> More models (2)", "---", "#Thinking", "\u{2713} Default", "Low", "High"]);
    }

    #[test]
    fn an_empty_list_is_one_muted_row() {
        assert_eq!(said(&build(&[], "", &[], None).top), ["No models"]);
        assert_eq!(said(&build(&[], "", &[], Some(&levels(""))).top), ["No models"]);
    }

    #[test]
    fn a_long_name_is_cut_in_the_row_and_whole_in_the_tooltip() {
        let long = "x".repeat(60);
        let all = vec![Model { id: long.clone(), note: String::new(), enabled: true }];
        let Row::Model { name, tip, .. } = &build(&all, "", &[], None).top[0] else { panic!("a model") };
        assert_eq!(name.chars().count(), NAME_MOST);
        assert!(name.ends_with('\u{2026}'));
        assert_eq!(tip, &long);
        let Row::Model { name, tip, .. } = &build(&models(1), "", &[], None).top[0] else { panic!("a model") };
        assert_eq!((name.as_str(), tip.as_str()), ("m1", ""));
        assert_eq!(clip("m1"), "m1");
        assert_eq!(clip(&"y".repeat(NAME_MOST)), "y".repeat(NAME_MOST), "a name at the limit is whole");
    }

    #[test]
    fn a_list_of_more_than_twelve_has_a_search_field_and_a_shorter_one_has_none() {
        assert_eq!(
            build(&models(12), "m1", &[], None).top.first(),
            Some(&Row::Model {
                id: "m1".into(),
                name: "m1".into(),
                tip: String::new(),
                note: String::new(),
                checked: true,
                enabled: true
            })
        );
        assert_eq!(build(&models(13), "m1", &[], None).top[0], Row::Search);
    }

    #[test]
    fn the_search_looks_in_every_model_and_says_when_nothing_matches() {
        let all = models(20);
        assert_eq!(
            said(&found(&all, "m1", &[], "m1")),
            ["\u{2713} m1", "m10", "m11", "m12", "m13", "m14", "m15", "m16", "m17", "m18", "m19"]
        );
        assert_eq!(said(&found(&all, "m1", &[], "M2 0")), ["m20"].map(String::from));
        assert_eq!(said(&found(&all, "m1", &[], "zzz")), ["No match"]);
    }

    #[test]
    fn the_button_says_the_name_and_never_less_than_eight_characters_are_kept_for_it() {
        assert_eq!(button_words("qwen"), "qwen");
        assert_eq!(button_words(""), "Model");
        assert_eq!(BUTTON_LEAST, 8);
    }
}
