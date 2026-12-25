//! Which small scene belongs to a day where a person is (`docs/scenes.md`): the empty editor and the empty chat ask it,
//! each face for the machine its person sits at (a driver may be on a host in another country). Worked out from
//! tables, with no network and no clock: the caller says the day and the hour. The scenes' pictures are here too
//! ([`art`]), so the window and the page draw the same.

pub mod art;
mod day;
mod place;
mod rules;
mod tables;

/// A day of the common calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Day {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

impl Day {
    /// The day as a face says it (`2027-03-18`); none when there is no such day.
    pub fn parse(text: &str) -> Option<Day> {
        let mut parts = text.split('-');
        let mut part = |digits: usize| {
            let p = parts.next()?;
            (p.len() == digits && p.bytes().all(|b| b.is_ascii_digit())).then(|| p.parse::<i32>().ok())?
        };
        let (year, month, day) = (part(4)?, part(2)?, part(2)?);
        let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
        let long = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => return None,
        };
        let whole = parts.next().is_none() && (1..=long).contains(&day);
        whole.then_some(Day { year, month: month as u8, day: day as u8 })
    }
}

/// Where the person is, as far as their machine tells. None of it leaves the computer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Where {
    /// The time zone's name (`Asia/Tehran`), an old one too; empty: not known.
    pub zone: String,
    /// The country the system says, as two letters; empty: not known.
    pub country: String,
    /// The person's languages, the first of them first (`fa-IR`).
    pub languages: Vec<String>,
}

/// What the person chose (`codeArena.scenes.*`); `show` is the caller's to keep.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choice {
    /// Two letters; empty: as [`Where`] says.
    pub region: String,
    /// Groups added or taken away (`chinese`, `-newyear`).
    pub days: Vec<String>,
    /// One scene whatever the day; empty: by the day.
    pub pick: String,
}

/// A scene of our own.
#[derive(Debug, PartialEq, Eq)]
pub struct Scene {
    /// One word, in files and messages.
    pub id: &'static str,
    /// As the picker shows it. Never a greeting, and never said to be today's.
    pub name: &'static str,
    /// The group `codeArena.scenes.days` names it by.
    pub group: &'static str,
}

/// The scene of a day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Today {
    pub scene: &'static Scene,
    /// Its picture only, with no play (a smaller day of mourning).
    pub still: bool,
}

/// Every scene there is, in the picker's order.
pub fn all() -> &'static [Scene] {
    rules::SCENES
}

/// The scene of an id.
pub fn find(id: &str) -> Option<&'static Scene> {
    all().iter().find(|s| s.id == id)
}

/// The scene of `day` at `hour` (0 to 23, the person's own clock): at most one, none on a day of mourning, and none
/// before or after the years the tables hold.
pub fn on(day: Day, hour: u8, at: &Where, choice: &Choice) -> Option<Today> {
    // One picked by hand is shown whatever the day. An id that is not there is as none: by the day.
    if let Some(scene) = find(choice.pick.trim()) {
        return Some(Today { scene, still: false });
    }
    let country = place::country(&choice.region, at);
    let quiet = place::quiet(day.number(), country);
    if quiet == Some(place::Quiet::Nothing) || !known(day) {
        return None;
    }
    let now = day.number() * 24 + i32::from(hour.min(23));
    let kept = rules::kept(country, at, choice);
    let open = kept.iter().flat_map(|k| {
        // A window may have begun the year before (winter, the new year).
        [day.year - 1, day.year].into_iter().flat_map(|y| rules::windows(k, y, choice)).map(|w| (k.rank, w))
    });
    // The nearest to the person first, then the shorter one; of two alike the one that is first in the list.
    let best = open.filter(|(_, w)| (w.from..w.to).contains(&now)).min_by_key(|(rank, w)| (*rank, w.to - w.from))?;
    Some(Today { scene: find(best.1.scene)?, still: quiet.is_some() })
}

/// The next day `scene` comes by itself where the person is, from `from` on (that day too); none when it does not come
/// there, or not within the tables.
pub fn next(scene: &Scene, from: Day, at: &Where) -> Option<Day> {
    next_for(scene, from, at, &Choice::default())
}

/// As [`next`], with what the person set (the country, days added and taken away).
pub fn next_for(scene: &Scene, from: Day, at: &Where, choice: &Choice) -> Option<Day> {
    let country = place::country(&choice.region, at);
    let first = from.number();
    let kept = rules::kept(country, at, choice);
    let days = kept.iter().flat_map(|k| (from.year - 1..=tables::LAST).flat_map(|y| rules::windows(k, y, choice)));
    let days = days.filter(|w| w.scene == scene.id).filter_map(|w| {
        let mut open = (w.from.div_euclid(24)..=(w.to - 1).div_euclid(24)).filter(|d| *d >= first);
        open.find(|d| known(Day::of_number(*d)) && place::quiet(*d, country) != Some(place::Quiet::Nothing))
    });
    days.min().map(Day::of_number)
}

/// Whether the tables hold a day's year.
fn known(day: Day) -> bool {
    (tables::FIRST..=tables::LAST).contains(&day.year)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_is_read_as_a_face_says_it_and_one_that_is_not_there_is_none() {
        assert_eq!(Day::parse("2027-03-18"), Some(Day { year: 2027, month: 3, day: 18 }));
        assert_eq!(Day::parse("2028-02-29"), Some(Day { year: 2028, month: 2, day: 29 }));
        for not in [
            "2027-02-29",
            "2100-02-29",
            "2027-13-01",
            "2027-04-31",
            "2027-00-10",
            "2027-1-1",
            "2027-01-01-01",
            "",
            "+027-01-01",
        ] {
            assert_eq!(Day::parse(not), None, "{not}");
        }
        assert!(Day::parse("2027-03-18") < Day::parse("2027-03-20"));
    }

    fn day(text: &str) -> Day {
        Day::parse(text).unwrap_or_else(|| panic!("{text} is no day"))
    }

    fn zone(name: &str) -> Where {
        Where { zone: name.into(), ..Where::default() }
    }

    /// The scene of a day at an hour, `-` for none, with a `.` after one that stands still.
    fn seen(text: &str, hour: u8, at: &Where, choice: &Choice) -> String {
        on(day(text), hour, at, choice)
            .map_or("-".into(), |t| format!("{}{}", t.scene.id, if t.still { "." } else { "" }))
    }

    /// The days of each scene, 2026 to 2030, as printed calendars have them (`docs/scenes.md`).
    #[test]
    fn the_days_of_2026_to_2030_are_the_calendars() {
        let none = Choice::default();
        let (iran, china, korea, vietnam) =
            (zone("Asia/Tehran"), zone("Asia/Shanghai"), zone("Asia/Seoul"), zone("Asia/Ho_Chi_Minh"));
        // The evening of the fire, 1 Farvardin, the thirteenth day, and the longest night.
        for (fire, new_year, thirteenth, night) in [
            ("2026-03-17", "2026-03-21", "2026-04-02", "2026-12-21"),
            ("2027-03-16", "2027-03-21", "2027-04-02", "2027-12-21"),
            ("2028-03-14", "2028-03-20", "2028-04-01", "2028-12-20"),
            ("2029-03-13", "2029-03-20", "2029-04-01", "2029-12-20"),
            ("2030-03-19", "2030-03-21", "2030-04-02", "2030-12-21"),
        ] {
            assert_eq!(seen(fire, 20, &iran, &none), "fire");
            assert_eq!(day(fire).weekday(), 1, "{fire} is a Tuesday");
            assert_ne!(seen(fire, 11, &iran, &none), "fire", "not before noon");
            assert_eq!(seen(new_year, 9, &iran, &none).trim_end_matches('.'), "nowruz");
            assert_eq!(seen(thirteenth, 9, &iran, &none).trim_end_matches('.'), "kite");
            assert_eq!(seen(night, 21, &iran, &none), "yalda");
            assert_eq!(seen(night, 11, &iran, &none), "winter");
            let after = Day::of_number(day(night).number() + 1).to_string();
            assert_eq!(
                (seen(&after, 3, &iran, &none), seen(&after, 4, &iran, &none)),
                ("yalda".into(), "winter".into())
            );
        }
        // A new year and the lanterns that end it, and Mid-Autumn; Korea's and Vietnam's new year.
        for (year, lanterns, autumn, seoul, hanoi) in [
            ("2026-02-17", "2026-03-03", "2026-09-25", "2026-02-17", "2026-02-17"),
            ("2027-02-06", "2027-02-20", "2027-09-15", "2027-02-07", "2027-02-06"),
            ("2028-01-26", "2028-02-09", "2028-10-03", "2028-01-27", "2028-01-26"),
            ("2029-02-13", "2029-02-27", "2029-09-22", "2029-02-13", "2029-02-13"),
            ("2030-02-03", "2030-02-17", "2030-09-12", "2030-02-03", "2030-02-02"),
        ] {
            assert_eq!(seen(year, 9, &china, &none), "lunar");
            assert_eq!(seen(lanterns, 9, &china, &none), "lanterns");
            for at in [&china, &korea, &vietnam] {
                assert_eq!(seen(autumn, 9, at, &none), "lanterns", "{autumn}");
            }
            for (first, at) in [(year, &china), (seoul, &korea), (hanoi, &vietnam)] {
                // From the eve, and no day before it.
                let before = |n: i32| Day::of_number(day(first).number() - n).to_string();
                assert_eq!(seen(&before(1), 0, at, &none), "lunar", "the eve of {first}");
                assert_ne!(seen(&before(2), 23, at, &none), "lunar", "two days before {first}");
            }
        }
        for year in 2026..=2030 {
            for at in [&iran, &china, &zone("Africa/Lagos"), &zone("")] {
                assert_eq!(seen(&format!("{year}-12-31"), 12, at, &none), "newyear");
            }
        }
    }

    #[test]
    fn the_nearest_to_the_person_comes_first() {
        let none = Choice::default();
        let speaks = |zone: &str, languages: &[&str]| Where {
            zone: zone.into(),
            languages: languages.iter().map(|l| l.to_string()).collect(),
            ..Where::default()
        };
        // A Persian speaker abroad has the Persian days; an English one there does not.
        assert_eq!(seen("2027-03-21", 9, &speaks("Europe/Berlin", &["fa-IR"]), &none), "nowruz");
        assert_eq!(seen("2027-03-21", 9, &speaks("Europe/Berlin", &["de-DE"]), &none), "-");
        // The country goes before the language: Afghanistan has none of its own accord, Azerbaijan its own days.
        assert_eq!(seen("2027-03-21", 9, &speaks("Asia/Kabul", &["fa-AF"]), &none), "-");
        assert_eq!(seen("2027-03-19", 9, &speaks("Asia/Baku", &["fa"]), &none), "-");
        assert_eq!(seen("2027-03-20", 9, &speaks("Asia/Baku", &["az"]), &none), "nowruz");
        // The longest night is kept there too, and in Kazakhstan not.
        assert_eq!(seen("2027-12-21", 20, &zone("Asia/Baku"), &none), "yalda");
        assert_eq!(seen("2027-12-21", 20, &zone("Asia/Almaty"), &none), "winter");
        // Winter is where there is snow, and in its own months; a place nobody knows has the north's.
        for (zone_of, in_january, in_july) in [
            ("Europe/Oslo", "winter", "-"),
            ("Australia/Sydney", "-", "winter"),
            ("America/Santiago", "-", "winter"),
            ("Asia/Dubai", "-", "-"),
            ("Asia/Singapore", "-", "-"),
            ("UTC", "winter", "-"),
        ] {
            assert_eq!(seen("2027-01-15", 9, &zone(zone_of), &none), in_january, "{zone_of}");
            assert_eq!(seen("2027-07-15", 9, &zone(zone_of), &none), in_july, "{zone_of}");
        }
    }

    #[test]
    fn what_the_person_set_goes_before_what_the_computer_says() {
        let berlin = Where { zone: "Europe/Berlin".into(), languages: vec!["fa-IR".into()], ..Where::default() };
        let days = |days: &[&str]| Choice { days: days.iter().map(|d| d.to_string()).collect(), ..Choice::default() };
        let set = |region: &str| Choice { region: region.into(), ..Choice::default() };
        // A country set by hand is the whole answer: the languages add nothing to it.
        assert_eq!(seen("2027-03-21", 9, &berlin, &set("de")), "-");
        assert_eq!(seen("2027-02-06", 9, &berlin, &set("CN")), "lunar");
        // Days added and taken away, by group or by scene.
        assert_eq!(seen("2027-02-06", 9, &berlin, &days(&["chinese"])), "lunar");
        assert_eq!(seen("2027-02-06", 9, &berlin, &days(&["lanterns"])), "winter");
        assert_eq!(seen("2027-02-20", 9, &berlin, &days(&["lanterns"])), "lanterns");
        assert_eq!(seen("2027-03-21", 9, &berlin, &days(&["-persian"])), "-");
        assert_eq!(seen("2027-04-02", 9, &berlin, &days(&["-kite"])), "-");
        assert_eq!(seen("2027-03-21", 9, &berlin, &days(&["-kite"])), "nowruz");
        assert_eq!(seen("2027-12-31", 20, &berlin, &days(&["-newyear"])), "winter");
        assert_eq!(seen("2027-12-31", 20, &berlin, &days(&["-newyear", "-winter", "what"])), "-");
        assert_eq!(seen("2027-01-15", 9, &zone("Asia/Dubai"), &days(&["winter"])), "winter");
        assert_eq!(seen("2027-01-15", 9, &zone("Australia/Sydney"), &days(&["winter"])), "-");
        // One picked is shown on any day, a day of mourning and a year of no table too; an id nobody knows is as none.
        let pick = |id: &str| Choice { pick: id.into(), ..Choice::default() };
        assert_eq!(seen("2026-06-25", 9, &zone("Asia/Tehran"), &pick("kite")), "kite");
        assert_eq!(seen("2061-06-25", 9, &zone("Asia/Tehran"), &pick("kite")), "kite");
        assert_eq!(seen("2027-03-21", 9, &zone("Asia/Tehran"), &pick("gone")), "nowruz");
    }

    #[test]
    fn nothing_comes_by_itself_on_a_day_of_mourning_nor_out_of_the_tables() {
        let none = Choice::default();
        let iran = zone("Asia/Tehran");
        // Sizdah Bedar 2027 is the day before a smaller day of mourning, as Iran prints it: it keeps its play.
        assert_eq!(seen("2027-04-02", 9, &iran, &none), "kite");
        // Nor does the day before 25 Shawwal of the next year; on it, the picture alone.
        assert_eq!(seen("2028-03-21", 9, &iran, &none), "nowruz");
        assert_eq!(seen("2028-03-22", 9, &iran, &none), "nowruz.");
        // Not printed yet: 25 Shawwal expected on 27 January 2033, or the day after.
        assert_eq!(seen("2033-01-26", 9, &iran, &none), "winter");
        assert_eq!(seen("2033-01-27", 9, &iran, &none), "winter.");
        assert_eq!(seen("2033-01-28", 9, &iran, &none), "winter.");
        assert_eq!(seen("2033-01-29", 9, &iran, &none), "winter");
        // Ashura of 2035 is expected on 20 March.
        assert_eq!(seen("2035-03-21", 9, &iran, &none), "-");
        assert_eq!(seen("2035-03-21", 9, &zone("Asia/Tashkent"), &none), "nowruz");
        assert_eq!(seen("2027-12-13", 9, &zone("Asia/Shanghai"), &none), "-");
        assert_eq!(seen("2027-12-13", 9, &zone("Asia/Seoul"), &none), "winter");
        for out in ["2025-12-31", "2051-01-01", "2100-01-01"] {
            assert_eq!(seen(out, 20, &iran, &none), "-", "{out}");
        }
        assert_eq!(seen("2050-12-31", 20, &iran, &none), "newyear");
    }

    #[test]
    fn the_next_day_of_a_scene_is_the_first_it_comes_by_itself() {
        let from = day("2026-12-24");
        let iran = zone("Asia/Tehran");
        let said = |id: &str, at: &Where| {
            next(find(id).expect("a scene"), from, at).map_or("-".to_string(), |d| d.to_string())
        };
        assert_eq!(said("winter", &iran), "2026-12-24", "that day too");
        assert_eq!(said("newyear", &iran), "2026-12-31");
        assert_eq!(said("fire", &iran), "2027-03-16");
        assert_eq!(said("nowruz", &iran), "2027-03-18");
        assert_eq!(said("kite", &iran), "2027-04-02");
        assert_eq!(said("yalda", &iran), "2027-12-21");
        assert_eq!(said("lunar", &iran), "-");
        assert_eq!(said("lunar", &zone("Asia/Shanghai")), "2027-02-05");
        assert_eq!(said("lanterns", &zone("Asia/Tokyo")), "2027-09-14");
        assert_eq!(said("winter", &zone("Australia/Sydney")), "2027-06-01");
        let last = day("2050-12-31");
        assert_eq!(next(find("lunar").expect("a scene"), last, &zone("Asia/Shanghai")), None);
    }

    /// Two years in each of these places, at the hours a scene can come or go: a change of a rule is a change of `years.txt`, seen by whoever
    /// reads the change.
    #[test]
    fn two_years_in_each_place_are_as_written_down() {
        let mut out = String::new();
        for (name, zone_of, language) in [
            ("Iran", "Asia/Tehran", "fa-IR"),
            ("Afghanistan", "Asia/Kabul", "fa-AF"),
            ("Azerbaijan", "Asia/Baku", "az-AZ"),
            ("Tajikistan", "Asia/Dushanbe", "tg-TJ"),
            ("Uzbekistan", "Asia/Tashkent", "uz-UZ"),
            ("Iraq", "Asia/Baghdad", "ar-IQ"),
            ("China", "Asia/Shanghai", "zh-CN"),
            ("Singapore", "Asia/Singapore", "en-SG"),
            ("Korea", "Asia/Seoul", "ko-KR"),
            ("Vietnam", "Asia/Ho_Chi_Minh", "vi-VN"),
            ("Japan", "Asia/Tokyo", "ja-JP"),
            ("Germany", "Europe/Berlin", "de-DE"),
            ("Germany, in Persian", "Europe/Berlin", "fa-IR"),
            ("United States", "America/New_York", "en-US"),
            ("Australia", "Australia/Sydney", "en-AU"),
            ("Nigeria", "Africa/Lagos", "en-NG"),
            ("Not known", "UTC", "en-US"),
        ] {
            let at = Where { zone: zone_of.into(), languages: vec![language.into()], ..Where::default() };
            out.push_str(&format!("{name}\n"));
            let (mut now, mut since) = ("-".to_string(), String::new());
            for n in day("2027-01-01").number()..=day("2029-01-01").number() {
                for hour in [0, 4, 12] {
                    let d = Day::of_number(n).to_string();
                    let is = if d == "2029-01-01" { "-".into() } else { seen(&d, hour, &at, &Choice::default()) };
                    if is != now {
                        if now != "-" {
                            out.push_str(&format!("  {since} to {d} {hour:02}h  {now}\n"));
                        }
                        (now, since) = (is, format!("{d} {hour:02}h"));
                    }
                }
            }
        }
        // A checkout may have written its lines with another ending.
        let kept: Vec<&str> = include_str!("years.txt").lines().collect();
        assert!(out.lines().eq(kept), "years.txt is not what the rules give now:\n{out}");
    }
}
