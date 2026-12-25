//! The scenes, and the days each comes by itself: always a window of days, open late rather than early.

use super::day::number;
use super::place::{Country, language, winter};
use super::tables::{Moon, farvardin, lunar_new_year, mid_autumn};
use super::{Choice, Scene, Where};

pub(super) const SCENES: &[Scene] = &[
    Scene { id: "fire", name: "Fire (Chaharshanbe Suri)", group: "persian" },
    Scene { id: "nowruz", name: "Nowruz", group: "persian" },
    Scene { id: "kite", name: "Kite (Sizdah Bedar)", group: "persian" },
    Scene { id: "yalda", name: "Yalda", group: "persian" },
    Scene { id: "lunar", name: "Lunar New Year", group: "chinese" },
    Scene { id: "lanterns", name: "Lanterns and Moon", group: "chinese" },
    Scene { id: "newyear", name: "New Year", group: "newyear" },
    Scene { id: "winter", name: "Snowman", group: "winter" },
];

/// Whose days are kept: the names `codeArena.scenes.days` takes, beside a scene's own id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Keeps {
    /// Iran's: the fire of the last Tuesday evening, Nowruz, the thirteenth day outdoors, Yalda.
    Persian,
    /// Nowruz on its fixed days, and Yalda (Chilla) where `true`: the countries around Iran.
    Nowruz(bool),
    Chinese,
    Korean,
    Vietnamese,
    /// Japan's looking at the autumn moon.
    Japanese,
    NewYear,
    /// Winter, from the month it begins in.
    Winter(u8),
}

impl Keeps {
    fn group(self) -> &'static str {
        match self {
            Keeps::Persian | Keeps::Nowruz(_) => "persian",
            Keeps::Chinese => "chinese",
            Keeps::Korean => "korean",
            Keeps::Vietnamese => "vietnamese",
            Keeps::Japanese => "japanese",
            Keeps::NewYear => "newyear",
            Keeps::Winter(_) => "winter",
        }
    }
}

/// What a country keeps besides the new year and winter.
fn own(country: Country) -> Option<Keeps> {
    match country {
        c if c.is(&["IR"]) => Some(Keeps::Persian),
        c if c.is(&["AZ", "TJ"]) => Some(Keeps::Nowruz(true)),
        c if c.is(&["KG", "KZ", "TM", "UZ"]) => Some(Keeps::Nowruz(false)),
        c if c.is(&["CN", "HK", "MO", "MY", "SG", "TW"]) => Some(Keeps::Chinese),
        c if c.is(&["KR"]) => Some(Keeps::Korean),
        c if c.is(&["VN"]) => Some(Keeps::Vietnamese),
        c if c.is(&["JP"]) => Some(Keeps::Japanese),
        _ => None,
    }
}

/// What a language brings wherever the person lives: only one that belongs to one culture does.
fn of_language(tag: &str, country: Country) -> Option<Keeps> {
    match language(tag).0.as_str() {
        // The country's own rule goes first: where Nowruz has days of its own, and where it is not kept in the open.
        "fa" | "ku" | "ckb" | "kmr" if country.is(&["AF", "AZ", "IR", "KG", "KZ", "TJ", "TM", "UZ"]) => None,
        "fa" | "ku" | "ckb" | "kmr" => Some(Keeps::Persian),
        "zh" | "yue" => Some(Keeps::Chinese),
        "ko" => Some(Keeps::Korean),
        "vi" => Some(Keeps::Vietnamese),
        "ja" => Some(Keeps::Japanese),
        _ => None,
    }
}

/// Days somebody keeps, and how near to the person they are: the country's before the language's, those before the new
/// year, and winter last.
#[derive(Clone, Copy, Debug)]
pub(super) struct Kept {
    pub(super) keeps: Keeps,
    pub(super) rank: u8,
    /// This scene of theirs only.
    only: Option<&'static str>,
}

/// Whose days the person has: their country's, their languages' (not where they set the country by hand), and what
/// they added.
pub(super) fn kept(country: Country, at: &Where, choice: &Choice) -> Vec<Kept> {
    let whole = |keeps, rank| Kept { keeps, rank, only: None };
    let mut all: Vec<Kept> = own(country).map(|k| whole(k, 0)).into_iter().collect();
    if choice.region.trim().is_empty() {
        all.extend(at.languages.iter().filter_map(|l| of_language(l, country)).map(|k| whole(k, 1)));
    }
    let month = winter(country);
    for added in choice.days.iter().map(|d| d.trim()).filter(|d| !d.starts_with('-')) {
        let scene = SCENES.iter().find(|s| s.id == added);
        let keeps = match scene.map_or(added, |s| s.group) {
            "persian" => Keeps::Persian,
            "chinese" => Keeps::Chinese,
            "korean" => Keeps::Korean,
            "vietnamese" => Keeps::Vietnamese,
            "japanese" => Keeps::Japanese,
            // Everybody has the new year already; winter comes where there is no snow, in the south's own months.
            "winter" if month.is_none() => Keeps::Winter(12),
            _ => continue,
        };
        // "newyear" and "winter" are a scene's id and its group both.
        let only = scene.filter(|s| s.id != s.group).map(|s| s.id);
        let rank = if matches!(keeps, Keeps::Winter(_)) { 3 } else { 1 };
        all.push(Kept { keeps, rank, only });
    }
    all.push(whole(Keeps::NewYear, 2));
    all.extend(month.map(|m| whole(Keeps::Winter(m), 3)));
    all
}

/// Whether the person took a scene of these days away (`-chinese`, `-winter`, `-kite`).
fn taken_away(kept: &Kept, scene: &str, choice: &Choice) -> bool {
    let away = |name: &str| choice.days.iter().any(|d| d.trim().strip_prefix('-').is_some_and(|d| d.trim() == name));
    away(kept.keeps.group()) || away(scene) || kept.only.is_some_and(|only| only != scene)
}

/// A scene's window: hours since 1 January 1970 on the person's own clock, the last not in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Window {
    pub(super) scene: &'static str,
    pub(super) from: i32,
    pub(super) to: i32,
}

/// Whole days, the last in it.
fn days(scene: &'static str, first: i32, last: i32) -> Window {
    Window { scene, from: first * 24, to: (last + 1) * 24 }
}

/// The windows that begin in `year`, of the days `kept` says, less what the person took away.
pub(super) fn windows(kept: &Kept, year: i32, choice: &Choice) -> Vec<Window> {
    let moon = |moon: Moon, week: bool| {
        // From the eve to the sixth day.
        let new_year = lunar_new_year(year, moon).filter(|_| week);
        let autumn = mid_autumn(year, moon);
        let new_year = new_year.map(|n| days("lunar", n - 1, n + 5));
        [new_year, autumn.map(|a| days("lanterns", a - 1, a + 1))].into_iter().flatten().collect::<Vec<_>>()
    };
    // The longest night: from noon until four in the morning.
    let yalda = |f: i32| Window { scene: "yalda", from: (f + 275) * 24 + 12, to: (f + 276) * 24 + 4 };
    let mut all = match kept.keeps {
        Keeps::Persian => {
            let f = farvardin(year);
            // The evening before the last Wednesday of the year: from noon to midnight on that Tuesday. Numbered from
            // a Thursday, a Wednesday is 6 past a multiple of 7.
            let wednesday = f - 1 - (f - 1 - 6).rem_euclid(7);
            vec![
                Window { scene: "fire", from: (wednesday - 1) * 24 + 12, to: wednesday * 24 },
                days("nowruz", f - 3, f + 11),
                days("kite", f + 12, f + 12),
                yalda(f),
            ]
        }
        Keeps::Nowruz(chilla) => {
            let mut all = vec![days("nowruz", number(year, 3, 20), number(year, 3, 23))];
            all.extend(chilla.then(|| yalda(farvardin(year))));
            all
        }
        Keeps::Chinese => {
            let mut all = moon(Moon::China, true);
            // The fourteenth and fifteenth day: the lanterns that end the new year.
            all.extend(lunar_new_year(year, Moon::China).map(|n| days("lanterns", n + 13, n + 14)));
            all
        }
        Keeps::Korean => moon(Moon::Korea, true),
        Keeps::Vietnamese => moon(Moon::Vietnam, true),
        // The same clock as Korea's.
        Keeps::Japanese => moon(Moon::Korea, false),
        Keeps::NewYear => {
            let eve = number(year, 12, 31);
            vec![Window { scene: "newyear", from: eve * 24 + 12, to: (eve + 2) * 24 }]
        }
        Keeps::Winter(month) => {
            let (first, end) = (number(year, month, 1), number(year + i32::from(month == 12), (month + 2) % 12 + 1, 1));
            vec![days("winter", first, end - 1)]
        }
    };
    all.retain(|w| !taken_away(kept, w.scene, choice));
    all
}
