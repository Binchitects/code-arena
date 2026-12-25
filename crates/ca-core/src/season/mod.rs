//! Which small scene belongs to a day where a person is (`docs/scenes.md` once there are any): the empty editor and
//! the empty chat ask it, each face for the machine its person sits at (a driver may be on a host in another country).
//! Worked out from tables, with no network and no clock: the caller says the day and the hour. No scene is known yet.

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
    &[]
}

/// The scene of `day` at `hour` (0 to 23, the person's own clock): at most one, none on a quiet day.
pub fn on(day: Day, hour: u8, at: &Where, choice: &Choice) -> Option<Today> {
    let _ = (day, hour, at);
    // One picked by hand is shown whatever the day.
    let scene = all().iter().find(|s| !choice.pick.is_empty() && s.id == choice.pick)?;
    Some(Today { scene, still: false })
}

/// The next day `scene` comes by itself, from `from` on; none within the tables.
pub fn next(scene: &Scene, from: Day, at: &Where) -> Option<Day> {
    let _ = (scene, from, at);
    None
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
}
