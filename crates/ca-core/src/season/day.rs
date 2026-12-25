//! Days as numbers, for the arithmetic of the tables: how many since 1 January 1970.

use super::Day;

impl Day {
    /// The days since 1 January 1970 (before it: negative).
    pub fn number(self) -> i32 {
        // Years begun in March, so that a leap day is a year's last.
        let (month, day) = (i32::from(self.month), i32::from(self.day));
        let year = if month <= 2 { self.year - 1 } else { self.year };
        let era = year.div_euclid(400);
        let of_era = year.rem_euclid(400);
        let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
        era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
    }

    /// The day `number` days after 1 January 1970.
    pub fn of_number(number: i32) -> Day {
        let days = number + 719_468;
        let of_era = days.rem_euclid(146_097);
        let year_of_era = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
        let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let from_march = (5 * of_year + 2) / 153;
        let day = of_year - (153 * from_march + 2) / 5 + 1;
        let month = if from_march < 10 { from_march + 3 } else { from_march - 9 };
        let year = days.div_euclid(146_097) * 400 + year_of_era + i32::from(month <= 2);
        Day { year, month: month as u8, day: day as u8 }
    }

    /// 0 for a Monday to 6 for a Sunday.
    pub fn weekday(self) -> u8 {
        // 1 January 1970 was a Thursday.
        (self.number() + 3).rem_euclid(7) as u8
    }
}

/// The number of a day named by its parts.
pub(super) fn number(year: i32, month: u8, day: u8) -> i32 {
    Day { year, month, day }.number()
}

impl std::fmt::Display for Day {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_and_its_number_are_each_other_s() {
        assert_eq!(number(1970, 1, 1), 0);
        assert_eq!(number(2000, 3, 1), 11_017);
        let mut before = number(2023, 12, 31);
        for year in 2024..=2052 {
            for month in 1..=12 {
                for day in 1..=31 {
                    let Some(d) = Day::parse(&format!("{year}-{month:02}-{day:02}")) else { continue };
                    assert_eq!(d.number(), before + 1, "{d}");
                    assert_eq!(Day::of_number(d.number()), d);
                    before = d.number();
                }
            }
        }
        assert_eq!(Day::parse("2027-03-16").map(Day::weekday), Some(1), "a Tuesday");
        assert_eq!(Day::parse("2026-12-25").map(Day::weekday), Some(4), "a Friday");
    }
}
