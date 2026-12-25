//! What no short rule gives, 2026 to 2050: the new moons that begin the lunar year and the full moon of its eighth
//! month, and the months of the Islamic calendar. Each date was worked out twice (by the moon's and the sun's places, and
//! against calendars that are published); `docs/scenes.md` says which. After the last year there is no scene: no guess.

use super::day::number;

/// The years the tables hold.
pub(super) const FIRST: i32 = 2026;
pub(super) const LAST: i32 = 2050;

/// 1 Farvardin, the first day of the Persian year that begins in `year`: the day of the equinox in Tehran when it
/// comes before noon, else the day after. So for the years of the tables only (2025 has another).
pub(super) fn farvardin(year: i32) -> i32 {
    number(year, 3, if year % 4 <= 1 { 20 } else { 21 })
}

/// Which land's clock says on which day a moon is new: the same moon can be new before midnight in one and after it in
/// another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Moon {
    China,
    Korea,
    Vietnam,
}

/// A year's first lunar day and its Mid-Autumn day in China, as month and day.
const LUNAR: [((u8, u8), (u8, u8)); 25] = [
    ((2, 17), (9, 25)),
    ((2, 6), (9, 15)),
    ((1, 26), (10, 3)),
    ((2, 13), (9, 22)),
    ((2, 3), (9, 12)),
    ((1, 23), (10, 1)),
    ((2, 11), (9, 19)),
    ((1, 31), (9, 8)),
    ((2, 19), (9, 27)),
    ((2, 8), (9, 16)),
    ((1, 28), (10, 4)),
    ((2, 15), (9, 24)),
    ((2, 4), (9, 13)),
    ((1, 24), (10, 2)),
    ((2, 12), (9, 20)),
    ((2, 1), (9, 10)),
    ((1, 22), (9, 28)),
    ((2, 10), (9, 17)),
    ((1, 30), (10, 5)),
    ((2, 17), (9, 25)),
    ((2, 6), (9, 15)),
    ((1, 26), (10, 4)),
    ((2, 14), (9, 22)),
    ((2, 2), (9, 11)),
    ((1, 23), (9, 30)),
];

/// The first day of the lunar year that begins in `year`.
pub(super) fn lunar_new_year(year: i32, moon: Moon) -> Option<i32> {
    let (month, day) = match (moon, year) {
        (Moon::Korea, 2027) => (2, 7),
        // The moon is new at 00:12 in Seoul on the 27th, still the 26th in China.
        (Moon::Korea, 2028) => (1, 27),
        (Moon::Vietnam, 2030) => (2, 2),
        _ => row(year)?.0,
    };
    Some(number(year, month, day))
}

/// The fifteenth day of the eighth lunar month.
pub(super) fn mid_autumn(year: i32, moon: Moon) -> Option<i32> {
    let (month, day) = match (moon, year) {
        (Moon::Korea, 2040) => (9, 21),
        (Moon::Vietnam, 2034) => (9, 26),
        (Moon::Vietnam, 2041) => (9, 9),
        _ => row(year)?.1,
    };
    Some(number(year, month, day))
}

fn row(year: i32) -> Option<((u8, u8), (u8, u8))> {
    LUNAR.get(usize::try_from(year - FIRST).ok()?).copied()
}

// The Islamic months named here, by their number.
pub(super) const MUHARRAM: u8 = 1;
pub(super) const SAFAR: u8 = 2;
pub(super) const RABI_I: u8 = 3;
pub(super) const JUMADA_II: u8 = 6;
pub(super) const RAMADAN: u8 = 9;
pub(super) const SHAWWAL: u8 = 10;

/// The Islamic years of the table below.
pub(super) const HIJRI: std::ops::RangeInclusive<i32> = 1447..=1473;
/// The months of 1447 to 1473 as the Umm al-Qura calendar expects them: a bit, from the lowest, for each month of 30 days.
const LONG: [u16; 27] = [
    0x55d, 0xada, 0x6d4, 0x6a5, 0xb27, 0xa4d, 0x4ad, 0x56d, 0xb5a, 0x754, 0xf49, 0xe92, 0xd26, 0xa56, 0x356, 0x6b5,
    0xbaa, 0xb92, 0xb25, 0x68b, 0xa9b, 0x55a, 0xada, 0x5b4, 0xda9, 0xb52, 0xa9a,
];

/// The first day of an Islamic month as Umm al-Qura expects it. Where the month begins when its moon is seen it may
/// be a day later or two.
pub(super) fn umm_al_qura(year: i32, month: u8) -> Option<i32> {
    let at = usize::try_from(year - HIJRI.start()).ok().filter(|at| *at < LONG.len())?;
    let days = |bits: u16, months: u32| 29 * months as i32 + (bits & ((1 << months) - 1)).count_ones() as i32;
    let before: i32 = LONG[..at].iter().map(|bits| days(*bits, 12)).sum();
    Some(number(2025, 6, 26) + before + days(LONG[at], u32::from(month) - 1))
}

/// An Islamic month's first day in the calendar Iran has printed for 1405 and 1406 (March 2026 to March 2028), and
/// how many days later it may be where the calendars seen do not agree.
pub(super) fn in_iran(year: i32, month: u8) -> Option<(i32, i32)> {
    let (day, late) = match (year, month) {
        (1447, SHAWWAL) => (number(2026, 3, 21), 0),
        (1448, MUHARRAM) => (number(2026, 6, 16), 0),
        (1448, SAFAR) => (number(2026, 7, 16), 0),
        (1448, RABI_I) => (number(2026, 8, 14), 0),
        (1448, JUMADA_II) => (number(2026, 11, 11), 0),
        (1448, RAMADAN) => (number(2027, 2, 8), 0),
        (1448, SHAWWAL) => (number(2027, 3, 10), 0),
        (1449, MUHARRAM) => (number(2027, 6, 6), 0),
        (1449, SAFAR) => (number(2027, 7, 6), 0),
        (1449, RABI_I) => (number(2027, 8, 4), 0),
        (1449, JUMADA_II) => (number(2027, 10, 31), 1),
        (1449, RAMADAN) => (number(2028, 1, 28), 1),
        (1449, SHAWWAL) => (number(2028, 2, 27), 0),
        _ => return None,
    };
    Some((day, late))
}

#[cfg(test)]
mod tests {
    use super::super::Day;
    use super::*;

    fn said(day: Option<i32>) -> String {
        day.map_or("none".into(), |d| Day::of_number(d).to_string())
    }

    /// The often used rule of 33 years, counted on from 21 March 2025, gives the same days as the short one.
    #[test]
    fn the_persian_new_year_is_the_rule_of_33_years_too() {
        let mut day = number(2025, 3, 21);
        for year in 1404..1429 {
            let leap = (25 * year + 11) % 33 < 8;
            day += if leap { 366 } else { 365 };
            assert_eq!(farvardin(year + 622), day, "{}", year + 1);
        }
    }

    #[test]
    fn the_lunar_days_are_those_of_the_published_calendars() {
        // China's as the Hong Kong Observatory prints them, the two years a browser's own calendar has wrong among them.
        for (year, new_year, autumn) in [
            (2026, "2026-02-17", "2026-09-25"),
            (2027, "2027-02-06", "2027-09-15"),
            (2028, "2028-01-26", "2028-10-03"),
            (2029, "2029-02-13", "2029-09-22"),
            (2030, "2030-02-03", "2030-09-12"),
            (2034, "2034-02-19", "2034-09-27"),
            (2038, "2038-02-04", "2038-09-13"),
            (2041, "2041-02-01", "2041-09-10"),
            (2042, "2042-01-22", "2042-09-28"),
            (2050, "2050-01-23", "2050-09-30"),
        ] {
            assert_eq!(said(lunar_new_year(year, Moon::China)), new_year);
            assert_eq!(said(mid_autumn(year, Moon::China)), autumn);
        }
        assert_eq!(said(lunar_new_year(2027, Moon::Korea)), "2027-02-07");
        assert_eq!(said(lunar_new_year(2028, Moon::Korea)), "2028-01-27");
        assert_eq!(said(lunar_new_year(2029, Moon::Korea)), "2029-02-13");
        assert_eq!(said(mid_autumn(2028, Moon::Korea)), "2028-10-03");
        assert_eq!(said(mid_autumn(2040, Moon::Korea)), "2040-09-21");
        assert_eq!(said(lunar_new_year(2030, Moon::Vietnam)), "2030-02-02");
        assert_eq!(said(mid_autumn(2034, Moon::Vietnam)), "2034-09-26");
        assert_eq!(said(mid_autumn(2041, Moon::Vietnam)), "2041-09-09");
        assert_eq!((lunar_new_year(2025, Moon::China), mid_autumn(2051, Moon::China)), (None, None));
        // Every lunar year has 12 or 13 months, and its eighth month's full moon is in it.
        for year in FIRST..LAST {
            let (this, next) = (lunar_new_year(year, Moon::China), lunar_new_year(year + 1, Moon::China));
            let long = next.zip(this).map(|(n, t)| n - t).expect("in the table");
            assert!((353..=355).contains(&long) || (383..=385).contains(&long), "{year}: {long} days");
            let autumn = mid_autumn(year, Moon::China).zip(this).map(|(a, t)| a - t).expect("in the table");
            assert!((219..=252).contains(&autumn), "{year}: {autumn} days");
        }
    }

    #[test]
    fn the_islamic_months_are_umm_al_qura_s_and_in_iran_as_printed_there() {
        for (year, month, day) in [
            (1447, 1, "2025-06-26"),
            (1447, SHAWWAL, "2026-03-20"),
            (1448, MUHARRAM, "2026-06-16"),
            (1448, SHAWWAL, "2027-03-09"),
            (1449, SHAWWAL, "2028-02-26"),
            (1456, 1, "2034-03-22"),
            (1473, 1, "2050-09-18"),
        ] {
            assert_eq!(said(umm_al_qura(year, month)), day, "{year}-{month}");
        }
        assert_eq!((umm_al_qura(1446, 1), umm_al_qura(1474, 1)), (None, None));
        // In the two years Iran has printed no month began before Umm al-Qura's, and none more than a day after it.
        let mut printed = 0;
        for year in HIJRI {
            for month in 1..=12 {
                let Some((day, late)) = in_iran(year, month) else { continue };
                let after = day - umm_al_qura(year, month).expect("in the table");
                assert!((0..=1).contains(&(after + late)) && after >= 0, "{year}-{month}: {after}, {late}");
                printed += 1;
            }
        }
        assert_eq!(printed, 13);
    }
}
